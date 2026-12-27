//! A whole script: its instructions and labels.

use std::collections::HashMap;

use crate::instr::Instr;
use crate::lex::{is_ident, tokenize};
use crate::{Error, Result};

/// A parsed program: the instructions in order, and where its labels point.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub instrs: Vec<Instr>,
    pub labels: HashMap<String, usize>,
    /// The source line (1-based) each instruction came from, for errors.
    pub lines: Vec<usize>,
}

impl Program {
    /// Parse a whole script. Labels are `name:` on their own line (or before
    /// an instruction on the same line); `#` starts a comment.
    pub fn parse(source: &str) -> Result<Program> {
        let mut p = Program::default();
        for (i, raw) in source.lines().enumerate() {
            let line = i + 1;
            let tokens = tokenize(raw);
            if tokens.is_empty() {
                continue;
            }
            let mut at = 0;
            if tokens[0].ends_with(':') {
                let name = tokens[0].trim_end_matches(':').to_owned();
                if !is_ident(&name) {
                    return Err(Error::parse(line, format!("`{name}` is not a label")));
                }
                if p.labels.insert(name.clone(), p.instrs.len()).is_some() {
                    return Err(Error::parse(line, format!("label `{name}` is declared twice")));
                }
                at = 1;
            }
            if at < tokens.len() {
                let instr = Instr::parse(&tokens[at..], line)?;
                p.instrs.push(instr);
                p.lines.push(line);
            }
        }
        p.check_jumps()?;
        Ok(p)
    }

    /// Every jump must land on a label.
    fn check_jumps(&self) -> Result<()> {
        for (i, instr) in self.instrs.iter().enumerate() {
            let target = match instr {
                Instr::Goto(l) | Instr::Call(l) => Some(l),
                Instr::If { label, .. } | Instr::On { label, .. } | Instr::Every { label, .. } => {
                    Some(label)
                }
                _ => None,
            };
            if let Some(l) = target {
                if !self.labels.contains_key(l) {
                    return Err(Error::parse(
                        self.lines[i],
                        format!("jumps to `{l}`, which is not a label"),
                    ));
                }
            }
        }
        Ok(())
    }
}
