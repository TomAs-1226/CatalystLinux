//! The board's channels: the sensors a program reads and the actuators it
//! writes, plus the [`Hardware`] trait the runtime talks to them through and
//! a [`MockHardware`] simulator for running a program on a PC.

use crate::{Error, Result, Value};

/// One channel: a reading or an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// IMU attitude, degrees.
    ImuYaw,
    ImuPitch,
    ImuRoll,
    /// Accelerometer, m/s².
    AccelX,
    AccelY,
    AccelZ,
    /// Optical-flow displacement since the last read.
    FlowDx,
    FlowDy,
    /// The 8 digital inputs, `din.0`..`din.7`, on/off.
    DigitalIn(u8),
    /// The ADC channels, `adc.0`..`adc.7`, volts.
    Adc(u8),
    /// The last CAN frame received: its id, or its data as hex text.
    CanId,
    CanData,
    /// Bytes received on the UART, as text.
    UartRx,
    /// The board's millisecond clock (read-only: `read x millis`).
    Millis,
    /// LED brightness, `led.0`..`led.7`, 0..=1.
    Led(u8),
    /// PWM duty, `pwm.0`..`pwm.7`, 0..=1.
    Pwm(u8),
    /// A GPIO pin, `gpio.0`..`gpio.7`, on/off.
    Gpio(u8),
}

impl Channel {
    /// Parse a channel name such as `imu.yaw`, `din.3` or `led.0`.
    pub fn parse(word: &str) -> Result<Channel> {
        let w = word.trim().to_ascii_lowercase();
        let (head, tail) = match w.split_once('.') {
            Some((h, t)) => (h, Some(t)),
            None => (w.as_str(), None),
        };

        // `din.3`, `adc.0`, …: the numbered channels take an index.
        let index = |head: &str, t: Option<&str>, max: u8| -> Result<u8> {
            let t = t.ok_or_else(|| Error::new(format!("`{word}` needs an index, as `{head}.0`")))?;
            let n: u8 = t
                .parse()
                .map_err(|_| Error::new(format!("`{word}`: index `{t}` is not a number")))?;
            if n > max {
                return Err(Error::new(format!(
                    "`{word}`: index {n} is out of range (0..={max})"
                )));
            }
            Ok(n)
        };

        Ok(match head {
            "imu" => match tail {
                Some("yaw") => Channel::ImuYaw,
                Some("pitch") => Channel::ImuPitch,
                Some("roll") => Channel::ImuRoll,
                _ => {
                    return Err(Error::new(format!(
                        "`{word}`: imu channels are imu.yaw, imu.pitch, imu.roll"
                    )))
                }
            },
            "accel" => match tail {
                Some("x") => Channel::AccelX,
                Some("y") => Channel::AccelY,
                Some("z") => Channel::AccelZ,
                _ => {
                    return Err(Error::new(format!(
                        "`{word}`: accel channels are accel.x, accel.y, accel.z"
                    )))
                }
            },
            "flow" => match tail {
                Some("dx") => Channel::FlowDx,
                Some("dy") => Channel::FlowDy,
                _ => return Err(Error::new(format!("`{word}`: flow channels are flow.dx, flow.dy"))),
            },
            "din" => Channel::DigitalIn(index(head, tail, 7)?),
            "adc" => Channel::Adc(index(head, tail, 7)?),
            "led" => Channel::Led(index(head, tail, 7)?),
            "pwm" => Channel::Pwm(index(head, tail, 7)?),
            "gpio" => Channel::Gpio(index(head, tail, 7)?),
            "uart" => match tail {
                Some("rx") => Channel::UartRx,
                _ => return Err(Error::new(format!("`{word}`: uart channels are uart.rx"))),
            },
            "can" => match tail {
                Some("id") => Channel::CanId,
                Some("data") => Channel::CanData,
                _ => return Err(Error::new(format!("`{word}`: can channels are can.id, can.data"))),
            },
            "millis" if tail.is_none() => Channel::Millis,
            _ => return Err(Error::new(format!("`{word}`: not a channel Catalyst Arc knows"))),
        })
    }

    /// The channel's canonical name, for errors and logs.
    pub fn name(&self) -> String {
        match self {
            Channel::ImuYaw => "imu.yaw".into(),
            Channel::ImuPitch => "imu.pitch".into(),
            Channel::ImuRoll => "imu.roll".into(),
            Channel::AccelX => "accel.x".into(),
            Channel::AccelY => "accel.y".into(),
            Channel::AccelZ => "accel.z".into(),
            Channel::FlowDx => "flow.dx".into(),
            Channel::FlowDy => "flow.dy".into(),
            Channel::DigitalIn(i) => format!("din.{i}"),
            Channel::Adc(i) => format!("adc.{i}"),
            Channel::CanId => "can.id".into(),
            Channel::CanData => "can.data".into(),
            Channel::UartRx => "uart.rx".into(),
            Channel::Millis => "millis".into(),
            Channel::Led(i) => format!("led.{i}"),
            Channel::Pwm(i) => format!("pwm.{i}"),
            Channel::Gpio(i) => format!("gpio.{i}"),
        }
    }

    /// Whether `write` may target this channel.
    pub fn is_writable(&self) -> bool {
        matches!(self, Channel::Led(_) | Channel::Pwm(_) | Channel::Gpio(_))
    }
}

/// Log severity for `log`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Parse `debug`, `info`, `warn` or `error`.
    pub fn parse(word: &str) -> Option<LogLevel> {
        match word.to_ascii_lowercase().as_str() {
            "debug" => Some(LogLevel::Debug),
            "info" => Some(LogLevel::Info),
            "warn" => Some(LogLevel::Warn),
            "error" => Some(LogLevel::Error),
            _ => None,
        }
    }
}

/// The board as the runtime sees it. The real board implements this over its
/// /dev nodes, CAN FD and I²C; [`MockHardware`] is the PC simulator.
pub trait Hardware {
    /// Read a sensor channel.
    fn read(&mut self, ch: Channel) -> Result<Value>;
    /// Drive an actuator channel (LED, PWM, GPIO).
    fn write(&mut self, ch: Channel, v: &Value) -> Result<()>;
    /// Send one CAN frame.
    fn can_send(&mut self, id: u32, data: &[u8]) -> Result<()>;
    /// Write bytes to the UART.
    fn uart_write(&mut self, data: &[u8]) -> Result<()>;
    /// Record one log line.
    fn log(&mut self, level: LogLevel, msg: &str);
    /// The millisecond clock `wait`, `every` and `millis` use.
    fn now_ms(&self) -> u64;
    /// Events the board raises itself (a tap detect saying "collision", a
    /// frame arriving saying "can"). The engine polls this each step.
    fn poll_events(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// A simulator for the board: enough to run and check a program on a PC. The
/// IMU values move a little with the clock so demos look alive, but stay
/// deterministic (they are a pure function of the time).
#[derive(Debug)]
pub struct MockHardware {
    /// When `Some(ms)`, `now_ms` returns exactly this (tests step it by hand).
    /// When `None`, the real clock is used (demos and `arc-run`).
    pub fixed_clock: Option<u64>,
    start: std::time::Instant,
    /// IMU attitude offsets (degrees), added to the gentle motion.
    pub imu: [f64; 3],
    /// Accelerometer offsets (m/s²).
    pub accel: [f64; 3],
    /// Optical-flow offsets.
    pub flow: [f64; 2],
    /// The 8 digital inputs.
    pub din: [bool; 8],
    /// The 8 ADC channels (volts).
    pub adc: [f64; 8],
    /// LED brightness as last written.
    pub leds: [f64; 8],
    /// PWM duty as last written.
    pub pwm: [f64; 8],
    /// GPIO pins as last written.
    pub gpio: [bool; 8],
    /// UART bytes waiting to be read.
    pub uart_rx: Vec<u8>,
    /// The last CAN frame received.
    pub last_can: Option<(u32, Vec<u8>)>,
    /// Every CAN frame sent.
    pub can_tx: Vec<(u32, Vec<u8>)>,
    /// Every byte written to the UART.
    pub uart_tx: Vec<u8>,
    /// Every log line.
    pub logs: Vec<(LogLevel, String)>,
    /// Events queued for the engine.
    pub events: Vec<String>,
}

impl Default for MockHardware {
    fn default() -> MockHardware {
        MockHardware {
            fixed_clock: None,
            start: std::time::Instant::now(),
            imu: [0.0; 3],
            accel: [0.0, 0.0, 9.81],
            flow: [0.0; 2],
            din: [false; 8],
            adc: [0.0; 8],
            leds: [0.0; 8],
            pwm: [0.0; 8],
            gpio: [false; 8],
            uart_rx: Vec::new(),
            last_can: None,
            can_tx: Vec::new(),
            uart_tx: Vec::new(),
            logs: Vec::new(),
            events: Vec::new(),
        }
    }
}

impl MockHardware {
    /// Present an incoming CAN frame; the next steps see it on `can.id` /
    /// `can.data`, and a `can` event is raised.
    pub fn inject_can(&mut self, id: u32, data: &[u8]) {
        self.last_can = Some((id, data.to_vec()));
        self.events.push("can".to_owned());
    }
}

/// `Channel` is a public enum, so a host can build `Channel::Led(200)` without
/// going through `Channel::parse`: an out-of-range index is an error, not a panic.
fn index<T>(slots: &[T], i: u8, ch: Channel) -> Result<&T> {
    slots.get(i as usize).ok_or_else(|| Error::new(format!("`{}` does not exist", ch.name())))
}

fn index_mut<T>(slots: &mut [T], i: u8, ch: Channel) -> Result<&mut T> {
    slots.get_mut(i as usize).ok_or_else(|| Error::new(format!("`{}` does not exist", ch.name())))
}

impl Hardware for MockHardware {
    fn now_ms(&self) -> u64 {
        match self.fixed_clock {
            Some(ms) => ms,
            None => self.start.elapsed().as_millis() as u64,
        }
    }

    fn read(&mut self, ch: Channel) -> Result<Value> {
        let t = self.now_ms() as f64;
        Ok(match ch {
            Channel::ImuYaw => Value::Number(self.imu[0] + 45.0 * (t / 1000.0).sin()),
            Channel::ImuPitch => Value::Number(self.imu[1] + 10.0 * (t / 700.0).cos()),
            Channel::ImuRoll => Value::Number(self.imu[2]),
            Channel::AccelX => Value::Number(self.accel[0]),
            Channel::AccelY => Value::Number(self.accel[1]),
            Channel::AccelZ => Value::Number(self.accel[2]),
            Channel::FlowDx => Value::Number(self.flow[0]),
            Channel::FlowDy => Value::Number(self.flow[1]),
            Channel::DigitalIn(i) => Value::Bool(*index(&self.din, i, ch)?),
            Channel::Adc(i) => Value::Number(*index(&self.adc, i, ch)?),
            Channel::CanId => match &self.last_can {
                Some((id, _)) => Value::Number(*id as f64),
                None => return Err(Error::new("no CAN frame received yet")),
            },
            Channel::CanData => match &self.last_can {
                Some((_, d)) => Value::Text(
                    d.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
                ),
                None => return Err(Error::new("no CAN frame received yet")),
            },
            Channel::UartRx => Value::Text(String::from_utf8_lossy(&self.uart_rx).into_owned()),
            Channel::Millis => Value::Number(t),
            Channel::Led(_) | Channel::Pwm(_) | Channel::Gpio(_) => {
                return Err(Error::new(format!("`{}` is write-only", ch.name())))
            }
        })
    }

    fn write(&mut self, ch: Channel, v: &Value) -> Result<()> {
        let n = v.as_number()?;
        match ch {
            Channel::Led(i) => *index_mut(&mut self.leds, i, ch)? = n,
            Channel::Pwm(i) => *index_mut(&mut self.pwm, i, ch)? = n,
            Channel::Gpio(i) => *index_mut(&mut self.gpio, i, ch)? = n != 0.0,
            _ => return Err(Error::new(format!("`{}` cannot be written", ch.name()))),
        }
        Ok(())
    }

    fn can_send(&mut self, id: u32, data: &[u8]) -> Result<()> {
        self.can_tx.push((id, data.to_vec()));
        Ok(())
    }

    fn uart_write(&mut self, data: &[u8]) -> Result<()> {
        self.uart_tx.extend_from_slice(data);
        Ok(())
    }

    fn log(&mut self, level: LogLevel, msg: &str) {
        self.logs.push((level, msg.to_owned()));
    }

    fn poll_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_parse_and_name_round_trip() {
        for name in ["imu.yaw", "accel.z", "flow.dx", "din.7", "adc.0", "can.id", "uart.rx", "millis", "led.3", "pwm.7", "gpio.0"] {
            assert_eq!(Channel::parse(name).unwrap().name(), name);
        }
        assert!(Channel::parse("din.8").is_err());
        assert!(Channel::parse("led").is_err());
        assert!(Channel::parse("millis.1").is_err());
    }

    #[test]
    fn an_out_of_range_index_is_an_error_not_a_panic() {
        let mut hw = MockHardware::default();
        assert!(hw.read(Channel::DigitalIn(200)).is_err());
        assert!(hw.write(Channel::Led(8), &Value::Number(1.0)).is_err());
    }
}
