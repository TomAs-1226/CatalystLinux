//! The one error type: what went wrong, said so a person at the board can act on it.

use std::fmt;
use std::io;
use std::path::Path;

/// A failure reading or setting up the IMU.
#[derive(Debug)]
pub enum Error {
    /// The IMU (or a file the driver should have made) is not there.
    NotFound(String),
    /// Something else holds it: another program streaming the IIO buffer, or
    /// the kernel driver owning the SPI device a raw read wanted.
    Busy(String),
    /// A value that makes no sense: a sysfs file that is not a number, a
    /// mounting string that is not a rotation, a rate the chip cannot do.
    Invalid(String),
    /// A system call failed.
    Io { what: String, source: io::Error },
}

impl Error {
    pub(crate) fn io(what: impl Into<String>, source: io::Error) -> Error {
        let what = what.into();
        match source.kind() {
            io::ErrorKind::NotFound => Error::NotFound(format!("{what}: {source}")),
            _ if source.raw_os_error() == Some(EBUSY) => Error::Busy(format!("{what}: {source}")),
            _ => Error::Io { what, source },
        }
    }

    pub(crate) fn path(path: &Path, source: io::Error) -> Error {
        Error::io(path.display().to_string(), source)
    }
}

/// Linux's EBUSY (the same number on every architecture the Arc builds for).
pub(crate) const EBUSY: i32 = 16;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(m) | Error::Busy(m) | Error::Invalid(m) => f.write_str(m),
            Error::Io { what, source } => write!(f, "{what}: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The result every call here returns.
pub type Result<T> = std::result::Result<T, Error>;
