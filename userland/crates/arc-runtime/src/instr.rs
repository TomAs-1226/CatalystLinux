//! Instructions: the opcodes a `.arc` script is made of. One instruction per
//! line, `LABEL:` to name a place. The full set is in `docs/instruction-set.md`.

use crate::channel::{Channel, LogLevel};
use crate::lex::unquote;
use crate::value::Value;
use crate::{Error, Result};

/// A comparison for `if`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    /// Parse `==`, `!=`, `<`, `<=`, `>` or `>=`.
    pub fn parse(word: &str) -> Option<Cmp> {
        match word {
            "==" => Some(Cmp::Eq),
            "!=" => Some(Cmp::Ne),
            "<" => Some(Cmp::Lt),
            "<=" => Some(Cmp::Le),
            ">" => Some(Cmp::Gt),
            ">=" => Some(Cmp::Ge),
            _ => None,
        }
    }
}

/// An operand: a literal, or a variable read when the instruction runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Lit(Value),
    Var(String),
}

impl Arg {
    /// Parse an operand: a quoted string, `true`/`false`, a number (decimal
    /// or `0x` hex), or otherwise a variable name.
    pub fn parse(word: &str) -> Arg {
        if let Some(s) = unquote(word) {
            return Arg::Lit(Value::Text(s));
        }
        match word {
            "true" => Arg::Lit(Value::Bool(true)),
            "false" => Arg::Lit(Value::Bool(false)),
            _ => match number(word) {
                Some(n) => Arg::Lit(Value::Number(n)),
                None => Arg::Var(word.to_owned()),
            },
        }
    }
}

/// A number literal: decimal, or `0x` hex (CAN bytes, and CAN ids up to the
/// 29-bit extended range). Only words that start like a number count, so a
/// variable called `inf` or `nan` stays a variable, and `1e999` (infinite) is
/// not a literal.
fn number(word: &str) -> Option<f64> {
    if let Some(hex) = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok().map(f64::from)
    } else {
        let starts_numeric = word
            .trim_start_matches(['-', '+'])
            .starts_with(|c: char| c.is_ascii_digit() || c == '.');
        if !starts_numeric {
            return None;
        }
        word.parse::<f64>().ok().filter(|n| n.is_finite())
    }
}

/// One instruction.
#[derive(Clone, Debug, PartialEq)]
pub enum Instr {
    /// `let VAR VALUE` (or `set`): assign a literal or copy a variable.
    Let { dst: String, src: Arg },
    /// `read VAR CHANNEL`: read a sensor channel into a variable.
    Read { dst: String, chan: Channel },
    /// `write CHANNEL VALUE`: drive an LED, PWM or GPIO.
    Write { chan: Channel, value: Arg },
    Add { dst: String, a: Arg, b: Arg },
    Sub { dst: String, a: Arg, b: Arg },
    Mul { dst: String, a: Arg, b: Arg },
    Div { dst: String, a: Arg, b: Arg },
    Mod { dst: String, a: Arg, b: Arg },
    Neg { dst: String, a: Arg },
    Abs { dst: String, a: Arg },
    Clamp { dst: String, v: Arg, lo: Arg, hi: Arg },
    Map { dst: String, v: Arg, in_lo: Arg, in_hi: Arg, out_lo: Arg, out_hi: Arg },
    /// `goto LABEL`.
    Goto(String),
    /// `if A OP B goto LABEL`.
    If { a: Arg, op: Cmp, b: Arg, label: String },
    /// `call LABEL` / `ret`: a subroutine.
    Call(String),
    Ret,
    /// `halt`: end the program.
    Halt,
    /// `wait MS`: sleep MS milliseconds.
    Wait(Arg),
    /// `on EVENT goto LABEL`: run LABEL when EVENT is emitted.
    On { event: String, label: String },
    /// `emit EVENT`: raise EVENT from the script.
    Emit(String),
    /// `every MS goto LABEL`: run LABEL every MS milliseconds.
    Every { ms: Arg, label: String },
    /// `can_send ID BYTE...`: send a CAN frame.
    CanSend { id: Arg, data: Vec<Arg> },
    /// `uart_write TEXT`: write text to the UART.
    UartWrite(Arg),
    /// `log LEVEL TEXT`: a log line (with `{var}` interpolation).
    Log { level: LogLevel, text: String },
    /// `record open FILE` / `record write TEXT` / `record close`.
    RecordOpen(String),
    RecordWrite(String),
    RecordClose,
}

/// A variable an instruction writes: it must be a name, or it could never be
/// read back (`let 5 3` would set a variable no operand can name).
fn var(tokens: &[String], line: usize, i: usize) -> Result<String> {
    let t = need(tokens, line, i, "variable")?;
    if !crate::lex::is_ident(&t) {
        return Err(Error::parse(line, format!("`{t}` is not a variable name")));
    }
    Ok(t)
}

fn need(tokens: &[String], line: usize, i: usize, what: &str) -> Result<String> {
    tokens
        .get(i)
        .cloned()
        .ok_or_else(|| Error::parse(line, format!("`{}` is missing its {what}", tokens[0])))
}

fn arg(tokens: &[String], line: usize, i: usize, what: &str) -> Result<Arg> {
    Ok(Arg::parse(&need(tokens, line, i, what)?))
}

fn channel(tokens: &[String], line: usize, i: usize) -> Result<Channel> {
    Channel::parse(&need(tokens, line, i, "channel")?)
}

fn label(tokens: &[String], line: usize, i: usize) -> Result<String> {
    let t = need(tokens, line, i, "label")?;
    if !crate::lex::is_ident(&t) {
        return Err(Error::parse(line, format!("`{t}` is not a label")));
    }
    Ok(t)
}

/// Join the tokens from `i` on, one space apart, unquoting quoted ones.
fn text(tokens: &[String], i: usize) -> String {
    tokens[i..]
        .iter()
        .map(|t| unquote(t).unwrap_or_else(|| t.clone()))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Instr {
    /// Parse one instruction from a tokenised line (the opcode first).
    pub fn parse(tokens: &[String], line: usize) -> Result<Instr> {
        let Some(first) = tokens.first() else {
            return Err(Error::parse(line, "an empty instruction"));
        };
        let m = first.to_ascii_lowercase();
        let v = |i: usize| var(tokens, line, i);
        let n = |i: usize, what: &str| need(tokens, line, i, what);
        let a = |i: usize, what: &str| arg(tokens, line, i, what);
        let l = |i: usize| label(tokens, line, i);
        let ch = |i: usize| channel(tokens, line, i);

        Ok(match m.as_str() {
            "let" | "set" => Instr::Let { dst: v(1)?, src: a(2, "value")? },
            "read" => Instr::Read { dst: v(1)?, chan: ch(2)? },
            "write" => Instr::Write { chan: ch(1)?, value: a(2, "value")? },
            "add" => Instr::Add { dst: v(1)?, a: a(2, "left")?, b: a(3, "right")? },
            "sub" => Instr::Sub { dst: v(1)?, a: a(2, "left")?, b: a(3, "right")? },
            "mul" => Instr::Mul { dst: v(1)?, a: a(2, "left")?, b: a(3, "right")? },
            "div" => Instr::Div { dst: v(1)?, a: a(2, "left")?, b: a(3, "right")? },
            "mod" => Instr::Mod { dst: v(1)?, a: a(2, "left")?, b: a(3, "right")? },
            "neg" => Instr::Neg { dst: v(1)?, a: a(2, "value")? },
            "abs" => Instr::Abs { dst: v(1)?, a: a(2, "value")? },
            "clamp" => Instr::Clamp {
                dst: v(1)?,
                v: a(2, "value")?,
                lo: a(3, "low")?,
                hi: a(4, "high")?,
            },
            "map" => Instr::Map {
                dst: v(1)?,
                v: a(2, "value")?,
                in_lo: a(3, "in low")?,
                in_hi: a(4, "in high")?,
                out_lo: a(5, "out low")?,
                out_hi: a(6, "out high")?,
            },
            "goto" | "jump" => Instr::Goto(l(1)?),
            "if" => {
                let av = a(1, "left")?;
                let op = Cmp::parse(&n(2, "comparison")?)
                    .ok_or_else(|| Error::parse(line, "if wants ==, !=, <, <=, > or >="))?;
                let bv = a(3, "right")?;
                let mut li = 4;
                if tokens.get(li).map(String::as_str) == Some("goto") {
                    li += 1;
                }
                Instr::If { a: av, op, b: bv, label: l(li)? }
            }
            "call" => Instr::Call(l(1)?),
            "ret" | "return" => Instr::Ret,
            "halt" | "stop" | "end" => Instr::Halt,
            "wait" | "sleep" => Instr::Wait(a(1, "milliseconds")?),
            "on" => {
                let event = n(1, "event")?.to_ascii_lowercase();
                let mut li = 2;
                if tokens.get(li).map(String::as_str) == Some("goto") {
                    li += 1;
                }
                Instr::On { event, label: l(li)? }
            }
            "emit" => Instr::Emit(n(1, "event")?.to_ascii_lowercase()),
            "every" => {
                let ms = a(1, "milliseconds")?;
                let mut li = 2;
                if tokens.get(li).map(String::as_str) == Some("goto") {
                    li += 1;
                }
                Instr::Every { ms, label: l(li)? }
            }
            "can_send" | "cansend" => {
                let id = a(1, "CAN id")?;
                let mut data = Vec::new();
                for i in 2..tokens.len() {
                    data.push(a(i, "byte")?);
                }
                Instr::CanSend { id, data }
            }
            "uart_write" | "uartwrite" => Instr::UartWrite(a(1, "text")?),
            "log" => {
                let level = LogLevel::parse(&n(1, "level")?)
                    .ok_or_else(|| Error::parse(line, "log wants debug, info, warn or error"))?;
                Instr::Log { level, text: text(tokens, 2) }
            }
            "record" | "rec" => match n(1, "open, write or close")?.to_ascii_lowercase().as_str() {
                "open" => {
                    let f = n(2, "file")?;
                    Instr::RecordOpen(unquote(&f).unwrap_or(f))
                }
                "write" => Instr::RecordWrite(text(tokens, 2)),
                "close" => Instr::RecordClose,
                other => {
                    return Err(Error::parse(
                        line,
                        format!("record has no `{other}`; it takes open, write or close"),
                    ))
                }
            },
            other => {
                return Err(Error::parse(
                    line,
                    format!("`{other}` is not an instruction Catalyst Arc knows"),
                ))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lex::tokenize;

    fn parse(line: &str) -> Result<Instr> {
        Instr::parse(&tokenize(line), 1)
    }

    #[test]
    fn literals() {
        assert_eq!(Arg::parse("0xA5"), Arg::Lit(Value::Number(165.0)));
        assert_eq!(Arg::parse("0x123"), Arg::Lit(Value::Number(291.0)));
        assert_eq!(Arg::parse("-1.5"), Arg::Lit(Value::Number(-1.5)));
        assert_eq!(Arg::parse(".5"), Arg::Lit(Value::Number(0.5)));
        assert_eq!(Arg::parse("\"hi there\""), Arg::Lit(Value::Text("hi there".into())));
        // Words Rust's float parser would take are variables here.
        assert_eq!(Arg::parse("inf"), Arg::Var("inf".into()));
        assert_eq!(Arg::parse("nan"), Arg::Var("nan".into()));
        assert_eq!(Arg::parse("infinity"), Arg::Var("infinity".into()));
        // Out of range, so not a literal: an unset variable at run time.
        assert_eq!(Arg::parse("1e999"), Arg::Var("1e999".into()));
    }

    #[test]
    fn an_empty_token_list_is_an_error_not_a_panic() {
        assert!(Instr::parse(&[], 3).is_err());
    }

    #[test]
    fn a_destination_must_be_a_name() {
        assert!(parse("let 5 3").is_err());
        assert!(parse("add 0x10 a b").is_err());
        assert!(parse("let speed 3").is_ok());
    }

    #[test]
    fn missing_operands_are_errors() {
        for line in ["let", "let x", "read x", "read x nope.y", "if a <> b goto l", "log loud hi", "record seek", "frob"] {
            assert!(parse(line).is_err(), "{line}");
        }
    }

    #[test]
    fn if_and_on_accept_an_optional_goto() {
        assert_eq!(parse("if a > 1 goto out").unwrap(), parse("if a > 1 out").unwrap());
        assert_eq!(parse("on can goto rx").unwrap(), parse("on CAN rx").unwrap());
    }
}
