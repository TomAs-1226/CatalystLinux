//! The package permission model, enforced.
//!
//! A package's manifest says which hardware it uses (`hardware = imu, can`).
//! That list is shown before it runs, so it has to be the truth: a program
//! that touches hardware it did not declare is refused **before it starts**
//! ([`check_program`], which names every offending line), and the
//! [`Gated`] wrapper refuses the same at run time too, for any host that
//! drives a [`Hardware`] directly.

use std::collections::BTreeSet;

use crate::channel::{Channel, Hardware, LogLevel};
use crate::instr::Instr;
use crate::pkg::HardwarePerm;
use crate::program::Program;
use crate::{Error, Result, Value};

/// The permission a channel needs. `millis` needs none.
pub fn perm_of_channel(ch: Channel) -> Option<HardwarePerm> {
    Some(match ch {
        Channel::ImuYaw | Channel::ImuPitch | Channel::ImuRoll => HardwarePerm::Imu,
        Channel::AccelX | Channel::AccelY | Channel::AccelZ => HardwarePerm::Imu,
        Channel::FlowDx | Channel::FlowDy => HardwarePerm::Flow,
        Channel::DigitalIn(_) | Channel::Gpio(_) => HardwarePerm::Gpio,
        Channel::Adc(_) => HardwarePerm::Adc,
        Channel::CanId | Channel::CanData => HardwarePerm::Can,
        Channel::UartRx => HardwarePerm::Uart,
        Channel::Led(_) => HardwarePerm::Led,
        Channel::Pwm(_) => HardwarePerm::Pwm,
        Channel::Millis => return None,
    })
}

/// The permission a board event needs to be delivered: `can` comes from
/// the CAN bus, `collision` from the IMU.
pub fn perm_of_event(event: &str) -> Option<HardwarePerm> {
    match event {
        "can" => Some(HardwarePerm::Can),
        "collision" => Some(HardwarePerm::Imu),
        _ => None,
    }
}

/// The permission an instruction needs, if any.
pub fn perm_of_instr(i: &Instr) -> Option<HardwarePerm> {
    match i {
        Instr::Read { chan, .. } | Instr::Write { chan, .. } => perm_of_channel(*chan),
        Instr::CanSend { .. } => Some(HardwarePerm::Can),
        Instr::UartWrite(_) => Some(HardwarePerm::Uart),
        Instr::RecordOpen(_) | Instr::RecordWrite(_) | Instr::RecordClose => Some(HardwarePerm::Record),
        Instr::On { event, .. } => perm_of_event(event),
        _ => None,
    }
}

/// Every channel the program reads or writes, each once, in a fixed order.
pub fn channels_used(program: &Program) -> Vec<Channel> {
    let mut out: Vec<Channel> = Vec::new();
    for i in &program.instrs {
        if let Instr::Read { chan, .. } | Instr::Write { chan, .. } = i {
            if !out.contains(chan) {
                out.push(*chan);
            }
        }
    }
    out
}

/// Every permission the program needs, sorted.
pub fn perms_used(program: &Program) -> Vec<HardwarePerm> {
    let set: BTreeSet<HardwarePerm> = program.instrs.iter().filter_map(perm_of_instr).collect();
    set.into_iter().collect()
}

fn names(perms: &[HardwarePerm]) -> String {
    if perms.is_empty() {
        "nothing".to_owned()
    } else {
        perms.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
    }
}

/// `Ok` when every instruction's hardware is in `granted`; otherwise one
/// error naming each line that reaches past it.
pub fn check_program(program: &Program, granted: &[HardwarePerm]) -> Result<()> {
    let mut problems = Vec::new();
    for (i, instr) in program.instrs.iter().enumerate() {
        if let Some(p) = perm_of_instr(instr) {
            if !granted.contains(&p) {
                let line = program.lines.get(i).copied().unwrap_or(0);
                problems.push(format!("line {line}: uses `{}`", p.name()));
            }
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(Error::pkg(format!(
        "the program uses hardware its manifest does not declare (hardware = {}): {}",
        names(granted),
        problems.join("; ")
    )))
}

/// A [`Hardware`] that only lets through what `granted` allows: the run-time
/// half of the permission model. Board events whose permission is missing
/// are dropped, not delivered.
pub struct Gated<H: Hardware> {
    pub inner: H,
    granted: Vec<HardwarePerm>,
}

impl<H: Hardware> Gated<H> {
    pub fn new(inner: H, granted: &[HardwarePerm]) -> Gated<H> {
        Gated { inner, granted: granted.to_vec() }
    }

    pub fn granted(&self) -> &[HardwarePerm] {
        &self.granted
    }

    fn allow(&self, p: Option<HardwarePerm>, what: &str) -> Result<()> {
        match p {
            Some(p) if !self.granted.contains(&p) => Err(Error::new(format!(
                "`{what}` needs the `{}` permission, which this program does not have",
                p.name()
            ))),
            _ => Ok(()),
        }
    }
}

impl<H: Hardware> Hardware for Gated<H> {
    fn read(&mut self, ch: Channel) -> Result<Value> {
        self.allow(perm_of_channel(ch), &ch.name())?;
        self.inner.read(ch)
    }

    fn write(&mut self, ch: Channel, v: &Value) -> Result<()> {
        self.allow(perm_of_channel(ch), &ch.name())?;
        self.inner.write(ch, v)
    }

    fn can_send(&mut self, id: u32, data: &[u8]) -> Result<()> {
        self.allow(Some(HardwarePerm::Can), "can_send")?;
        self.inner.can_send(id, data)
    }

    fn uart_write(&mut self, data: &[u8]) -> Result<()> {
        self.allow(Some(HardwarePerm::Uart), "uart_write")?;
        self.inner.uart_write(data)
    }

    fn log(&mut self, level: LogLevel, msg: &str) {
        self.inner.log(level, msg)
    }

    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }

    fn poll_events(&mut self) -> Vec<String> {
        let granted = &self.granted;
        self.inner
            .poll_events()
            .into_iter()
            .filter(|e| perm_of_event(e).is_none_or(|p| granted.contains(&p)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, MockHardware};

    const SCRIPT: &str = "\
read yaw imu.yaw
can_send 0x10 1
on can goto h
read d din.2
halt
h:
ret
";

    #[test]
    fn the_program_says_what_it_uses() {
        let p = Program::parse(SCRIPT).unwrap();
        assert_eq!(perms_used(&p), vec![HardwarePerm::Imu, HardwarePerm::Can, HardwarePerm::Gpio]);
        assert_eq!(channels_used(&p), vec![Channel::ImuYaw, Channel::DigitalIn(2)]);
        assert_eq!(perms_used(&Program::parse("read t millis\nhalt\n").unwrap()), vec![]);
    }

    #[test]
    fn undeclared_hardware_is_refused_with_its_lines() {
        let p = Program::parse(SCRIPT).unwrap();
        assert!(check_program(&p, &[HardwarePerm::Imu, HardwarePerm::Can, HardwarePerm::Gpio]).is_ok());
        let e = check_program(&p, &[HardwarePerm::Imu]).unwrap_err().to_string();
        assert!(e.contains("hardware = imu"), "{e}");
        assert!(e.contains("line 2: uses `can`") && e.contains("line 3: uses `can`"), "{e}");
        assert!(e.contains("line 4: uses `gpio`") && !e.contains("line 1"), "{e}");
        let e = check_program(&p, &[]).unwrap_err().to_string();
        assert!(e.contains("hardware = nothing"), "{e}");
        let rec = Program::parse("record open x\nrecord close\n").unwrap();
        assert!(check_program(&rec, &[]).unwrap_err().to_string().contains("`record`"));
    }

    #[test]
    fn the_gate_refuses_at_run_time_too() {
        let mut g = Gated::new(MockHardware::default(), &[HardwarePerm::Led]);
        assert!(g.write(Channel::Led(0), &Value::Number(1.0)).is_ok());
        let e = g.read(Channel::ImuYaw).unwrap_err().to_string();
        assert!(e.contains("`imu.yaw` needs the `imu` permission"), "{e}");
        assert!(g.can_send(1, &[]).is_err());
        assert!(g.uart_write(b"x").is_err());
        assert!(g.read(Channel::Millis).is_ok());
        assert!(g.inner.can_tx.is_empty());
    }

    #[test]
    fn board_events_need_their_permission() {
        let mut g = Gated::new(MockHardware::default(), &[HardwarePerm::Imu]);
        g.inner.events = vec!["can".into(), "collision".into(), "custom".into()];
        assert_eq!(g.poll_events(), vec!["collision".to_owned(), "custom".to_owned()]);
    }

    #[test]
    fn an_engine_on_a_gate_stops_at_the_first_refusal() {
        let p = Program::parse("can_send 0x10 1\nhalt\n").unwrap();
        let mut hw = MockHardware::default();
        hw.fixed_clock = Some(0);
        let mut eng = Engine::new(p, Gated::new(hw, &[]));
        let e = eng.run().unwrap_err().to_string();
        assert!(e.contains("line 1") && e.contains("`can` permission"), "{e}");
    }
}
