use std::fmt;

/// Why a file could not be read or written.
///
/// More kinds may be added in minor releases, so match with a wildcard arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Not usable: when reading, not a readable Office document (bad zip, missing parts, malformed XML,
    /// unsupported type); when writing, content or options that can't be written.
    Invalid(String),
    /// Over one of the safety limits (parts, expanded size, cells, pages).
    TooLarge(String),
    /// Reading the input or writing the output failed. `kind` is the operating system error's kind (for
    /// example [`BrokenPipe`](std::io::ErrorKind::BrokenPipe)).
    Io {
        kind: std::io::ErrorKind,
        message: String,
    },
    /// Reading took longer than the time budget ([`Options::deadline`](crate::Options::deadline)).
    Timeout(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid(m)
            | Error::TooLarge(m)
            | Error::Io { message: m, .. }
            | Error::Timeout(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// An I/O error with a message that starts with `context` (for example a path), keeping its kind.
pub(crate) fn io_error(context: impl fmt::Display, e: &std::io::Error) -> Error {
    Error::Io {
        kind: e.kind(),
        message: format!("{context}: {e}"),
    }
}

pub(crate) fn too_large(msg: impl Into<String>) -> Error {
    Error::TooLarge(msg.into())
}

pub(crate) fn timeout() -> Error {
    Error::Timeout("Reading the file took longer than the time limit".into())
}
