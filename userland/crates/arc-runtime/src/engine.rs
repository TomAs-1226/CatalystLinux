//! The runtime: it steps a [`Program`] against a [`Hardware`], keeping the
//! variables, the call stack, the events and the timers.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::channel::{Channel, Hardware, LogLevel};
use crate::datalog::DataLogger;
use crate::instr::{Arg, Cmp, Instr};
use crate::program::Program;
use crate::value::Value;
use crate::{Error, Result};

/// What one step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// An instruction ran.
    Running,
    /// The program is inside a `wait`.
    Waiting,
    /// The program ended (halted, or ran past the last instruction).
    Halted,
}

/// A `every` timer waiting to fire.
#[derive(Debug)]
struct Timer {
    period_ms: u64,
    next_due: u64,
    label: String,
}

/// How control moved after one instruction.
enum Flow {
    Next,
    Jump(usize),
    Call(usize),
    Return,
    Halt,
}

/// A program being run.
pub struct Engine<H: Hardware = crate::MockHardware> {
    pub program: Program,
    /// The variables, by name.
    pub vars: HashMap<String, Value>,
    /// The hardware the program runs on (public so a host can set test state).
    pub hw: H,
    /// How many steps `run` will take before giving up.
    pub max_steps: usize,
    pc: usize,
    stack: Vec<usize>,
    wait_until: u64,
    events: HashMap<String, String>,
    pending: VecDeque<String>,
    timers: Vec<Timer>,
    recorder: Option<DataLogger>,
}

impl<H: Hardware> Engine<H> {
    /// A fresh engine, about to run `program` from its first instruction.
    pub fn new(program: Program, hw: H) -> Engine<H> {
        Engine {
            program,
            vars: HashMap::new(),
            hw,
            max_steps: 1_000_000,
            pc: 0,
            stack: Vec::new(),
            wait_until: 0,
            events: HashMap::new(),
            pending: VecDeque::new(),
            timers: Vec::new(),
            recorder: None,
        }
    }

    /// Whether the program has ended.
    pub fn is_halted(&self) -> bool {
        self.pc >= self.program.instrs.len()
    }

    /// One step. Drive this in a loop, or call [`Engine::run`].
    pub fn step(&mut self) -> Result<Step> {
        if self.is_halted() {
            return Ok(Step::Halted);
        }
        let now = self.hw.now_ms();
        if now < self.wait_until {
            return Ok(Step::Waiting);
        }

        // Board events first, then script `emit`s.
        for event in self.hw.poll_events() {
            self.pending.push_back(event);
        }
        if let Some(event) = self.pending.pop_front() {
            if let Some(label) = self.events.get(&event).cloned() {
                self.call(&label)?;
                return Ok(Step::Running);
            }
        }
        if let Some(label) = self.due_timer(now) {
            self.call(&label)?;
            return Ok(Step::Running);
        }

        let flow = self.execute()?;
        match flow {
            Flow::Next => self.pc += 1,
            Flow::Jump(i) => self.pc = i,
            Flow::Call(i) => {
                self.stack.push(self.pc + 1);
                self.pc = i;
            }
            Flow::Return => match self.stack.pop() {
                Some(i) => self.pc = i,
                None => self.pc = self.program.instrs.len(),
            },
            Flow::Halt => self.pc = self.program.instrs.len(),
        }
        Ok(Step::Running)
    }

    /// Run to the end, sleeping through `wait`s.
    pub fn run(&mut self) -> Result<()> {
        let mut steps = 0;
        while steps < self.max_steps {
            steps += 1;
            match self.step()? {
                Step::Halted => return Ok(()),
                Step::Waiting => std::thread::sleep(Duration::from_millis(1)),
                Step::Running => {}
            }
        }
        Err(Error::new(format!(
            "ran {steps} steps without halting; raise max_steps if that is intended"
        )))
    }

    /// An error at the current instruction, named by its source line.
    fn err(&self, msg: impl Into<String>) -> Error {
        let line = self.program.lines.get(self.pc).copied().unwrap_or(0);
        Error::parse(line, msg.into())
    }

    fn label_index(&self, label: &str) -> Result<usize> {
        self.program
            .labels
            .get(label)
            .copied()
            .ok_or_else(|| self.err(format!("no label `{label}`")))
    }

    /// Enter a label as a subroutine, returning to the current instruction.
    fn call(&mut self, label: &str) -> Result<()> {
        let i = self.label_index(label)?;
        self.stack.push(self.pc);
        self.pc = i;
        Ok(())
    }

    fn due_timer(&mut self, now: u64) -> Option<String> {
        let mut fired = None;
        for t in &mut self.timers {
            if now >= t.next_due {
                t.next_due = now + t.period_ms;
                fired = Some(t.label.clone());
                break;
            }
        }
        fired
    }

    fn resolve(&self, arg: &Arg) -> Result<Value> {
        match arg {
            Arg::Lit(v) => Ok(v.clone()),
            Arg::Var(name) => self
                .vars
                .get(name)
                .cloned()
                .ok_or_else(|| self.err(format!("`{name}` is not set"))),
        }
    }

    fn num(&self, arg: &Arg) -> Result<f64> {
        self.resolve(arg)?.as_number().map_err(|e| self.err(e.message))
    }

    fn arith(&mut self, dst: String, a: &Arg, b: &Arg, f: impl FnOnce(f64, f64) -> f64) -> Result<Flow> {
        let (x, y) = (self.num(a)?, self.num(b)?);
        self.vars.insert(dst, Value::Number(f(x, y)));
        Ok(Flow::Next)
    }

    fn compare(&self, a: &Arg, op: Cmp, b: &Arg) -> Result<bool> {
        let (va, vb) = (self.resolve(a)?, self.resolve(b)?);
        let ord = match (&va, &vb) {
            (Value::Number(x), Value::Number(y)) => x.partial_cmp(y),
            _ => va.as_text().partial_cmp(&vb.as_text()),
        };
        let ord = ord.unwrap_or(std::cmp::Ordering::Equal);
        Ok(match op {
            Cmp::Eq => ord == std::cmp::Ordering::Equal,
            Cmp::Ne => ord != std::cmp::Ordering::Equal,
            Cmp::Lt => ord == std::cmp::Ordering::Less,
            Cmp::Le => ord != std::cmp::Ordering::Greater,
            Cmp::Gt => ord == std::cmp::Ordering::Greater,
            Cmp::Ge => ord != std::cmp::Ordering::Less,
        })
    }

    /// Replace `{name}` in a log/record line with the variable's value.
    fn interpolate(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            match after.find('}') {
                Some(end) => {
                    let name = &after[..end];
                    let value = self
                        .vars
                        .get(name)
                        .map(|v| v.as_text())
                        .unwrap_or_else(|| format!("{{{name}}}"));
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push_str(after);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn execute(&mut self) -> Result<Flow> {
        let instr = self.program.instrs[self.pc].clone();
        match instr {
            Instr::Let { dst, src } => {
                let v = self.resolve(&src)?;
                self.vars.insert(dst, v);
                Ok(Flow::Next)
            }
            Instr::Read { dst, chan } => {
                let v = if chan == Channel::Millis {
                    Value::Number(self.hw.now_ms() as f64)
                } else {
                    match self.hw.read(chan) {
                        Ok(v) => v,
                        Err(e) => return Err(self.err(e.message)),
                    }
                };
                self.vars.insert(dst, v);
                Ok(Flow::Next)
            }
            Instr::Write { chan, value } => {
                if !chan.is_writable() {
                    return Err(self.err(format!("`{}` cannot be written", chan.name())));
                }
                let v = self.resolve(&value)?;
                if let Err(e) = self.hw.write(chan, &v) {
                    return Err(self.err(e.message));
                }
                Ok(Flow::Next)
            }
            Instr::Add { dst, a, b } => self.arith(dst, &a, &b, |x, y| x + y),
            Instr::Sub { dst, a, b } => self.arith(dst, &a, &b, |x, y| x - y),
            Instr::Mul { dst, a, b } => self.arith(dst, &a, &b, |x, y| x * y),
            Instr::Div { dst, a, b } => {
                let (x, y) = (self.num(&a)?, self.num(&b)?);
                if y == 0.0 {
                    return Err(self.err("division by zero"));
                }
                self.vars.insert(dst, Value::Number(x / y));
                Ok(Flow::Next)
            }
            Instr::Mod { dst, a, b } => {
                let (x, y) = (self.num(&a)?, self.num(&b)?);
                if y == 0.0 {
                    return Err(self.err("modulo by zero"));
                }
                self.vars.insert(dst, Value::Number(x % y));
                Ok(Flow::Next)
            }
            Instr::Neg { dst, a } => {
                let x = self.num(&a)?;
                self.vars.insert(dst, Value::Number(-x));
                Ok(Flow::Next)
            }
            Instr::Abs { dst, a } => {
                let x = self.num(&a)?;
                self.vars.insert(dst, Value::Number(x.abs()));
                Ok(Flow::Next)
            }
            Instr::Clamp { dst, v, lo, hi } => {
                let (v, lo, hi) = (self.num(&v)?, self.num(&lo)?, self.num(&hi)?);
                let (low, high) = if lo <= hi { (lo, hi) } else { (hi, lo) };
                self.vars.insert(dst, Value::Number(v.clamp(low, high)));
                Ok(Flow::Next)
            }
            Instr::Map { dst, v, in_lo, in_hi, out_lo, out_hi } => {
                let v = self.num(&v)?;
                let (in_lo, in_hi, out_lo, out_hi) = (
                    self.num(&in_lo)?,
                    self.num(&in_hi)?,
                    self.num(&out_lo)?,
                    self.num(&out_hi)?,
                );
                let r = if in_hi == in_lo {
                    out_lo
                } else {
                    out_lo + (v - in_lo) * (out_hi - out_lo) / (in_hi - in_lo)
                };
                self.vars.insert(dst, Value::Number(r));
                Ok(Flow::Next)
            }
            Instr::Goto(label) => Ok(Flow::Jump(self.label_index(&label)?)),
            Instr::If { a, op, b, label } => {
                if self.compare(&a, op, &b)? {
                    Ok(Flow::Jump(self.label_index(&label)?))
                } else {
                    Ok(Flow::Next)
                }
            }
            Instr::Call(label) => Ok(Flow::Call(self.label_index(&label)?)),
            Instr::Ret => Ok(Flow::Return),
            Instr::Halt => Ok(Flow::Halt),
            Instr::Wait(ms) => {
                let ms = self.num(&ms)?.max(0.0);
                self.wait_until = self.hw.now_ms() + ms as u64;
                Ok(Flow::Next)
            }
            Instr::On { event, label } => {
                self.events.insert(event, label);
                Ok(Flow::Next)
            }
            Instr::Emit(event) => {
                self.pending.push_back(event);
                Ok(Flow::Next)
            }
            Instr::Every { ms, label } => {
                let period = self.num(&ms)?.max(1.0) as u64;
                let next = self.hw.now_ms() + period;
                self.timers.push(Timer { period_ms: period, next_due: next, label });
                Ok(Flow::Next)
            }
            Instr::CanSend { id, data } => {
                let id = self.num(&id)? as u32;
                let mut bytes = Vec::with_capacity(data.len());
                for d in &data {
                    let b = self.num(d)?;
                    if b < 0.0 || b > 255.0 || b.fract() != 0.0 {
                        return Err(self.err("CAN bytes are whole numbers 0..=255"));
                    }
                    bytes.push(b as u8);
                }
                if let Err(e) = self.hw.can_send(id, &bytes) {
                    return Err(self.err(e.message));
                }
                Ok(Flow::Next)
            }
            Instr::UartWrite(value) => {
                let v = self.resolve(&value)?;
                if let Err(e) = self.hw.uart_write(v.as_text().as_bytes()) {
                    return Err(self.err(e.message));
                }
                Ok(Flow::Next)
            }
            Instr::Log { level, text } => {
                let line = self.interpolate(&text);
                self.hw.log(level, &line);
                Ok(Flow::Next)
            }
            Instr::RecordOpen(name) => {
                self.recorder = Some(DataLogger::new(name));
                Ok(Flow::Next)
            }
            Instr::RecordWrite(text) => {
                let line = self.interpolate(&text);
                if let Some(r) = &mut self.recorder {
                    r.write(&line);
                }
                Ok(Flow::Next)
            }
            Instr::RecordClose => {
                if let Some(r) = self.recorder.take() {
                    self.hw
                        .log(LogLevel::Info, &format!("record {}: {} lines", r.name, r.lines.len()));
                    for line in &r.lines {
                        self.hw.log(LogLevel::Info, &format!("rec {}: {line}", r.name));
                    }
                }
                Ok(Flow::Next)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockHardware;

    const EXAMPLE: &str = include_str!("../examples/imu_broadcast.arc");

    #[test]
    fn the_example_parses() {
        let p = Program::parse(EXAMPLE).unwrap();
        assert!(!p.instrs.is_empty());
    }

    #[test]
    fn the_example_runs_to_halt_and_broadcasts() {
        let mut hw = MockHardware::default();
        hw.fixed_clock = Some(0);
        let mut eng = Engine::new(Program::parse(EXAMPLE).unwrap(), hw);

        let mut guard = 0;
        loop {
            guard += 1;
            assert!(guard < 10_000, "did not halt");
            match eng.step().unwrap() {
                Step::Halted => break,
                Step::Waiting => {
                    let c = eng.hw.fixed_clock.unwrap();
                    eng.hw.fixed_clock = Some(c + 1000);
                }
                Step::Running => {}
            }
        }
        assert_eq!(eng.hw.can_tx.len(), 5);
        assert_eq!(eng.vars.get("count").unwrap(), &Value::Number(5.0));
        assert!(eng.hw.logs.iter().any(|(_, m)| m.contains("sent 5 frames")));
    }
}
