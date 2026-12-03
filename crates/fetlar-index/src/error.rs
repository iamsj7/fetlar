use std::fmt;

/// Why an index operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A file or folder could not be read or written.
    Io(String),
    /// The search engine failed, or the index on disk is damaged or made by another version.
    Index(String),
    /// `fetlar-index.toml` or the catalog could not be read.
    Config(String),
    /// Another process is updating the index.
    Busy(String),
    /// A folder, name or type that does not exist or is not valid.
    Usage(String),
    /// There is no index yet.
    NoIndex(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(m)
            | Error::Index(m)
            | Error::Config(m)
            | Error::Busy(m)
            | Error::Usage(m)
            | Error::NoIndex(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn io(context: impl fmt::Display, e: &std::io::Error) -> Error {
    Error::Io(format!("{context}: {e}"))
}

impl From<tantivy::TantivyError> for Error {
    fn from(e: tantivy::TantivyError) -> Self {
        match e {
            tantivy::TantivyError::LockFailure(..) => Error::Busy(
                "another fetlar process is updating the index; try again when it has finished"
                    .into(),
            ),
            e => Error::Index(format!("the search index failed: {e}")),
        }
    }
}
