//! What the board backend maps the program's channels to, read from
//! `/etc/catalyst/arc-board.conf` and then `/data/catalyst/arc-board.conf`
//! (later lines win). Pure: parsing only. Every key is optional; the
//! defaults are the Catalyst Arc as built.
//!
//! ```text
//! can = can0                 # the CAN interface (catalyst-can brings it up)
//! imu = on                   # off: imu.*/accel.* and `collision` are errors
//! imu.part = lsm6ds3tr-c     # the IIO name prefix (default: any lsm6ds*)
//! imu.mount = x,y,z          # chip axes -> robot (x forward, y left, z up)
//! imu.rate = 208             # Hz, the chip's output data rate
//! imu.bias_ms = 1000         # gyro bias averaged over the first ms, if still
//! collision = 18             # m/s² of planar acceleration that raises `collision`
//! din.0 = DI1                # din.N -> a GPIO line name (default DI1..DI8)
//! gpio.0 = SOME_LINE         # gpio.N -> an output line (none by default)
//! led.0 = red:status         # led.N -> /sys/class/leds/<name> (led.0 by default)
//! adc = ff4e8000.adc         # the SARADC's IIO name (default: the one named *.adc)
//! ```
//!
//! An unknown key is an error, not ignored: a misspelt `imu.mout` would
//! otherwise leave the IMU mounted wrong without a word.

use lsm6ds3::Mount;

use crate::{Error, Result};

/// The 8 numbered channels of a kind.
pub const SLOTS: usize = 8;

/// Lines that are never outputs: the sensor ports are inputs behind a
/// 74LVC245 (driving them would fight the buffer), and the rest belong to a
/// kernel driver or to the board's own wiring.
const NOT_OUTPUTS: [&str; 9] = ["DI", "CAN", "SPI", "IMU_", "UART", "FLOW_", "QWIIC", "STATUS_LED", "SD_DET"];

#[derive(Clone, Debug, PartialEq)]
pub struct BoardConfig {
    pub can: String,
    pub imu: bool,
    pub imu_part: Option<String>,
    pub imu_mount: Mount,
    pub imu_rate_hz: f64,
    pub imu_bias_ms: u64,
    pub collision_mps2: f32,
    pub din: [String; SLOTS],
    pub gpio: [Option<String>; SLOTS],
    pub led: [Option<String>; SLOTS],
    pub adc: Option<String>,
}

impl Default for BoardConfig {
    fn default() -> BoardConfig {
        let mut led: [Option<String>; SLOTS] = Default::default();
        led[0] = Some("red:status".to_owned());
        BoardConfig {
            can: "can0".to_owned(),
            imu: true,
            imu_part: None,
            imu_mount: Mount::IDENTITY,
            imu_rate_hz: 208.0,
            imu_bias_ms: 1000,
            collision_mps2: 18.0,
            din: std::array::from_fn(|i| format!("DI{}", i + 1)),
            gpio: Default::default(),
            led,
            adc: None,
        }
    }
}

/// `din.3` -> 3, checked against the slot count.
fn slot(key: &str, word: &str) -> std::result::Result<usize, String> {
    let n: usize = word.parse().map_err(|_| format!("`{key}`: `{word}` is not a number"))?;
    if n >= SLOTS {
        return Err(format!("`{key}`: index {n} is out of range (0..={})", SLOTS - 1));
    }
    Ok(n)
}

impl BoardConfig {
    /// Apply one file's `key = value` lines on top of `self`. All problems
    /// are reported at once, each with its line.
    pub fn apply(&mut self, text: &str, source: &str) -> Result<()> {
        let mut problems = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let at = format!("{source}:{}", i + 1);
            let Some((key, value)) = line.split_once('=') else {
                problems.push(format!("{at}: expected `key = value`"));
                continue;
            };
            if let Err(e) = self.set(key.trim(), value.trim()) {
                problems.push(format!("{at}: {e}"));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::new(format!("board config: {}", problems.join("; "))))
        }
    }

    fn set(&mut self, key: &str, value: &str) -> std::result::Result<(), String> {
        let number = |v: &str| -> std::result::Result<f64, String> {
            v.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).ok_or(format!("`{key}`: `{v}` is not a positive number"))
        };
        let name = |v: &str| -> std::result::Result<String, String> {
            if v.is_empty() || v.contains(['/', ' ']) {
                Err(format!("`{key}`: `{v}` is not a name"))
            } else {
                Ok(v.to_owned())
            }
        };
        match key.split_once('.') {
            Some(("din", n)) => self.din[slot(key, n)?] = name(value)?,
            Some(("gpio", n)) => {
                let i = slot(key, n)?;
                let line = name(value)?;
                if let Some(p) = NOT_OUTPUTS.iter().find(|p| line.starts_with(*p)) {
                    return Err(format!("`{key}`: {line} cannot be an output ({p}* lines are the board's own)"));
                }
                self.gpio[i] = Some(line);
            }
            Some(("led", n)) => self.led[slot(key, n)?] = if value == "none" { None } else { Some(name(value)?) },
            _ => match key {
                "can" => self.can = name(value)?,
                "imu" => {
                    self.imu = match value {
                        "on" | "yes" | "true" => true,
                        "off" | "no" | "false" => false,
                        _ => return Err(format!("`imu`: `{value}` is not on/off")),
                    }
                }
                "imu.part" => self.imu_part = Some(name(value)?),
                "imu.mount" => self.imu_mount = Mount::parse(value).map_err(|e| e.to_string())?,
                "imu.rate" => self.imu_rate_hz = number(value)?,
                "imu.bias_ms" => {
                    self.imu_bias_ms = value.parse().map_err(|_| format!("`{key}`: `{value}` is not whole milliseconds"))?
                }
                "collision" => self.collision_mps2 = number(value)? as f32,
                "adc" => self.adc = Some(name(value)?),
                _ => return Err(format!("unknown key `{key}`")),
            },
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_board_as_built() {
        let c = BoardConfig::default();
        assert_eq!(c.can, "can0");
        assert_eq!(c.din[0], "DI1");
        assert_eq!(c.din[7], "DI8");
        assert!(c.gpio.iter().all(Option::is_none));
        assert_eq!(c.led[0].as_deref(), Some("red:status"));
        assert_eq!(c.imu_mount, Mount::IDENTITY);
    }

    #[test]
    fn a_file_overrides_what_it_names() {
        let mut c = BoardConfig::default();
        c.apply(
            "# the Arc on the 2027 robot\ncan = can1\nimu.mount = -y,x,z  # turned 90°\n\
             imu.rate = 416\ncollision = 25\ndin.0 = LIMIT\ngpio.3 = EXT_OUT\nled.0 = none\nimu = off\n",
            "test",
        )
        .unwrap();
        assert_eq!(c.can, "can1");
        assert_eq!(c.imu_mount.to_string(), "-y,x,z");
        assert_eq!((c.imu_rate_hz, c.collision_mps2, c.imu), (416.0, 25.0, false));
        assert_eq!(c.din[0], "LIMIT");
        assert_eq!(c.gpio[3].as_deref(), Some("EXT_OUT"));
        assert_eq!(c.led[0], None);
    }

    #[test]
    fn the_shipped_example_parses_and_states_the_defaults() {
        let example = include_str!("../../examples/arc-board.conf.example");
        let mut c = BoardConfig::default();
        c.apply(example, "example").unwrap();
        assert_eq!(c, BoardConfig::default(), "all commented out: nothing changes");
        // Uncommented, every line is the default it documents (gpio.0 aside,
        // which has none).
        let live: String = example
            .lines()
            .map(|l| match l.strip_prefix('#') {
                Some(rest) if rest.starts_with(|ch: char| ch.is_ascii_lowercase()) => rest,
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut c = BoardConfig::default();
        c.apply(&live, "example").unwrap();
        let want = BoardConfig {
            imu_part: Some("lsm6ds3tr-c".into()),
            adc: Some("ff4e8000.adc".into()),
            gpio: std::array::from_fn(|i| (i == 0).then(|| "SOME_LINE".to_owned())),
            ..BoardConfig::default()
        };
        assert_eq!(c, want);
    }

    #[test]
    fn mistakes_are_all_reported_with_their_lines() {
        let mut c = BoardConfig::default();
        let e = c
            .apply("imu.mout = x,y,z\ngpio.0 = DI3\ndin.9 = X\nimu.rate = -4\nimu.mount = y,x,z\nnonsense\n", "f")
            .unwrap_err()
            .to_string();
        for want in ["f:1: unknown key `imu.mout`", "f:2: `gpio.0`: DI3 cannot be an output", "f:3:", "f:4:", "f:5:", "f:6:"] {
            assert!(e.contains(want), "missing {want}: {e}");
        }
    }
}
