//! The board's sysfs outputs and inputs: LEDs (`/sys/class/leds`) and the
//! SARADC (an IIO device). Plain files, so they are tested on a made-up tree.

use std::path::{Path, PathBuf};

use lsm6ds3::iio::{list_devices, IioDevice};

use crate::{Error, Result};

/// One LED of `/sys/class/leds`, its trigger switched off so `brightness` sticks.
#[derive(Debug)]
pub struct Led {
    dir: PathBuf,
    max: u32,
}

impl Led {
    /// `name` under `sys_root/class/leds` (`red:status`).
    pub fn open(sys_root: &Path, name: &str) -> Result<Led> {
        let dir = sys_root.join("class/leds").join(name);
        if !dir.is_dir() {
            return Err(Error::new(format!("no LED `{name}` in {}", dir.parent().unwrap_or(&dir).display())));
        }
        let max = std::fs::read_to_string(dir.join("max_brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .filter(|&m: &u32| m > 0)
            .unwrap_or(1);
        // The status LED blinks a heartbeat until told otherwise.
        let trigger = dir.join("trigger");
        if trigger.exists() {
            std::fs::write(&trigger, "none").map_err(|e| Error::new(format!("{}: {e}", trigger.display())))?;
        }
        Ok(Led { dir, max })
    }

    /// Brightness 0..=1 as the LED's own steps (a GPIO LED has one: off or on).
    pub fn level(&self, v: f64) -> u32 {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        (v * f64::from(self.max)).round() as u32
    }

    pub fn set(&self, v: f64) -> Result<()> {
        let p = self.dir.join("brightness");
        std::fs::write(&p, self.level(v).to_string()).map_err(|e| Error::new(format!("{}: {e}", p.display())))
    }
}

/// The SARADC: `adc.N` is input N's voltage at the pin, volts
/// (`in_voltageN_raw × in_voltage_scale`, which is mV). On the Arc IN2 is
/// VBAT through 100k/10k (× 11) and IN3 is AIN through 47k/10k (× 5.7):
/// a program multiplies to get the battery or the AIN pin's voltage.
#[derive(Debug)]
pub struct Adc {
    dev: IioDevice,
}

impl Adc {
    /// The IIO device called `name`, or the one whose name ends in `.adc`
    /// or contains `saradc`.
    pub fn find(sys_root: &Path, name: Option<&str>) -> Result<Adc> {
        let devices = list_devices(sys_root).map_err(|e| Error::new(e.to_string()))?;
        let dev = devices.into_iter().find(|d| match name {
            Some(n) => d.name == n,
            None => d.name.ends_with(".adc") || d.name.contains("saradc"),
        });
        dev.map(|dev| Adc { dev }).ok_or_else(|| {
            Error::new(format!("no ADC `{}` in IIO (is the SARADC driver loaded?)", name.unwrap_or("*.adc")))
        })
    }

    pub fn volts(&self, input: u8) -> Result<f64> {
        let raw = format!("in_voltage{input}_raw");
        if !self.dev.has(&raw) {
            return Err(Error::new(format!("adc.{input}: the ADC has no input {input}")));
        }
        let read = |attr: &str| self.dev.read_number(attr).map_err(|e| Error::new(e.to_string()));
        let scale = if self.dev.has(&format!("in_voltage{input}_scale")) {
            read(&format!("in_voltage{input}_scale"))?
        } else {
            read("in_voltage_scale")?
        };
        Ok(read(&raw)? * scale / 1000.0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up root in a temporary directory, removed on drop.
    pub struct Tmp(pub PathBuf);

    impl Tmp {
        pub fn new(tag: &str) -> Tmp {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let p = std::env::temp_dir().join(format!(
                "arc-runtime-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }

        pub fn put(&self, rel: &str, text: &str) {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        pub fn get(&self, rel: &str) -> String {
            std::fs::read_to_string(self.0.join(rel)).unwrap()
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_led_turns_its_trigger_off_and_scales_brightness() {
        let t = Tmp::new("led");
        t.put("class/leds/red:status/trigger", "none [heartbeat] timer\n");
        t.put("class/leds/red:status/max_brightness", "1\n");
        t.put("class/leds/red:status/brightness", "0\n");
        let led = Led::open(&t.0, "red:status").unwrap();
        assert_eq!(t.get("class/leds/red:status/trigger"), "none");
        led.set(0.7).unwrap();
        assert_eq!(t.get("class/leds/red:status/brightness"), "1");
        led.set(0.2).unwrap();
        assert_eq!(t.get("class/leds/red:status/brightness"), "0");
        assert_eq!(led.level(f64::NAN), 0);
        assert!(Led::open(&t.0, "green:power").unwrap_err().to_string().contains("no LED `green:power`"));
    }

    #[test]
    fn the_adc_reads_volts_at_the_pin() {
        let t = Tmp::new("adc");
        t.put("bus/iio/devices/iio:device0/name", "lsm6ds3tr-c_accel\n");
        t.put("bus/iio/devices/iio:device2/name", "ff4e8000.adc\n");
        t.put("bus/iio/devices/iio:device2/in_voltage2_raw", "1000\n");
        t.put("bus/iio/devices/iio:device2/in_voltage_scale", "0.439453125\n");
        let adc = Adc::find(&t.0, None).unwrap();
        // 1000 counts of a 1.8 V / 4096 reference: 0.439 V at the pin, and
        // through the VBAT divider (x11) a 4.83 V battery.
        let v = adc.volts(2).unwrap();
        assert!((v - 0.439453125).abs() < 1e-9, "{v}");
        assert!(adc.volts(5).unwrap_err().to_string().contains("no input 5"));
        assert!(Adc::find(&t.0, Some("other")).is_err());
    }
}
