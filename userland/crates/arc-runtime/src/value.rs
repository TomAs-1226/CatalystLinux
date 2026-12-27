//! Values: what a variable, a channel reading or a literal can hold.

use std::fmt;

use crate::{Error, Result};

/// A value a variable, a channel reading or a literal can hold.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Bool(bool),
}

impl Value {
    /// The value as a number; text is parsed, `true` is 1 and `false` is 0.
    pub fn as_number(&self) -> Result<f64> {
        match self {
            Value::Number(n) => Ok(*n),
            Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Value::Text(t) => t
                .trim()
                .parse::<f64>()
                .map_err(|_| Error::new(format!("`{t}` is not a number"))),
        }
    }

    /// Whether the value counts as true.
    pub fn as_bool(&self) -> bool {
        match self {
            Value::Number(n) => *n != 0.0,
            Value::Text(t) => !t.trim().is_empty() && t != "false" && t != "0",
            Value::Bool(b) => *b,
        }
    }

    /// The value as text, for logs and CAN text frames.
    pub fn as_text(&self) -> String {
        match self {
            Value::Number(n) => trim_number(*n),
            Value::Text(t) => t.clone(),
            Value::Bool(b) => b.to_string(),
        }
    }
}

/// A whole number prints without its `.0`.
fn trim_number(n: f64) -> String {
    if n == n.trunc() && n.is_finite() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_text())
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Value {
        Value::Number(n)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Text(s.to_owned())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Text(s)
    }
}
