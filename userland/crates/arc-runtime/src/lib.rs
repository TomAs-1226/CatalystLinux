//! Catalyst Arc's `.arc` robot programs.
//!
//! An `.arc` program is a small instruction script — the DSL in
//! `docs/instruction-set.md` — that the on-board runtime here parses and
//! steps, one instruction at a time, against a [`Hardware`] view of the
//! board (IMU, CAN FD, digital inputs, ADC, GPIO, LEDs, …).
//!
//! The same crate reads and writes the `.arc` **package** (a manifest, a
//! script and optional resources, gzipped tar, Ed25519-signed) described in
//! `docs/package-format.md`; the archive and signature code is the `appkg`
//! crate's, reused rather than rewritten.
//!
//! The quick tour: [`Program::parse`] reads a script, [`Engine::new`] runs it
//! on a [`Hardware`] (use [`MockHardware`] on a PC), and [`ArcPackage::load`] /
//! [`ArcPackage::pack`] handle the package format.
//!
//! On the board, `board::BoardHardware` (Linux) is the real [`Hardware`]:
//! CAN through `arc-can`, the IMU through `lsm6ds3`, GPIO through the
//! kernel's character device. [`trust::admit`] decides whether a program may
//! run there (signature policy) and [`perm`] holds it to the hardware its
//! manifest declares, before it starts ([`perm::check_program`]) and while
//! it runs ([`Gated`]).

pub mod board;
mod channel;
mod datalog;
mod engine;
mod instr;
mod lex;
pub mod perm;
mod pkg;
mod program;
pub mod trust;
mod value;

pub use channel::{Channel, Hardware, LogLevel, MockHardware};
pub use engine::{Engine, Step};
pub use instr::{Arg, Cmp, Instr};
pub use perm::Gated;
pub use pkg::{trusted_keys, ArcManifest, ArcPackage, HardwarePerm, statement};
pub use program::Program;
pub use value::Value;

/// The result every call here returns.
pub type Result<T> = std::result::Result<T, Error>;

/// One failure: a bad script, a bad package, or something the board refused.
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
}

impl Error {
    /// A plain error.
    pub fn new(msg: impl Into<String>) -> Error {
        Error { message: msg.into() }
    }

    /// An error in a script, at a source line (1-based).
    pub fn parse(line: usize, msg: impl Into<String>) -> Error {
        Error { message: format!("line {line}: {}", msg.into()) }
    }

    /// An error in a package.
    pub fn pkg(msg: impl Into<String>) -> Error {
        Error { message: format!("package: {}", msg.into()) }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
