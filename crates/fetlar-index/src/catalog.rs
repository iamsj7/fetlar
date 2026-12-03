//! `catalog.json`: what is in the index, per file, so an update re-reads only what changed.

use crate::error::{io, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

pub const CATALOG_FILE: &str = "catalog.json";
/// Bump when the stored fields or the analyzer change, so older indexes are rebuilt rather than misread.
pub const FORMAT_VERSION: u32 = 3;

/// Why a file is not searchable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    PasswordProtected,
    Damaged,
    TooLarge,
    TimedOut,
    Unsupported,
    Unreadable,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            SkipReason::PasswordProtected => "password-protected",
            SkipReason::Damaged => "damaged",
            SkipReason::TooLarge => "too large",
            SkipReason::TimedOut => "timed out",
            SkipReason::Unsupported => "unsupported",
            SkipReason::Unreadable => "unreadable",
        }
    }
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A file that was left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub reason: SkipReason,
    /// The reader's message.
    pub detail: String,
}

/// What the index knows about one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Name of the folder it belongs to.
    pub folder: String,
    pub kind: String,
    pub size: u64,
    /// Modified time, milliseconds since the Unix epoch.
    pub mtime_ms: i64,
    /// Hash of the content (empty when the file could not be read).
    pub fingerprint: String,
    /// Searchable places stored for it.
    pub locations: u32,
    /// Whether hidden content was read when this entry was made.
    #[serde(default)]
    pub hidden: bool,
    /// The size cap and per-file time limit it was read under, so a raised limit retries the file.
    #[serde(default)]
    pub max_bytes: u64,
    #[serde(default)]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skip>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u32,
    /// Seconds since the Unix epoch of the last finished update.
    #[serde(default)]
    pub last_update: Option<i64>,
    #[serde(default)]
    pub files: BTreeMap<String, FileEntry>,
}

impl Default for Catalog {
    fn default() -> Self {
        Catalog {
            version: FORMAT_VERSION,
            last_update: None,
            files: BTreeMap::new(),
        }
    }
}

/// The format version a catalog in `dir` was written with, when there is a readable one.
pub(crate) fn stored_version(dir: &Path) -> Option<u32> {
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }
    let bytes = std::fs::read(dir.join(CATALOG_FILE)).ok()?;
    serde_json::from_slice::<Head>(&bytes)
        .ok()
        .map(|h| h.version)
}

impl Catalog {
    pub fn load(dir: &Path) -> Result<Catalog> {
        let path = dir.join(CATALOG_FILE);
        match std::fs::read(&path) {
            Ok(b) => {
                let c: Catalog = serde_json::from_slice(&b).map_err(|e| {
                    Error::Config(format!(
                        "{}: {e}; run `fetlar index rebuild` to start again",
                        path.display()
                    ))
                })?;
                if c.version > FORMAT_VERSION {
                    return Err(Error::Index(crate::store::newer_message(dir)));
                }
                if c.version != FORMAT_VERSION {
                    return Err(Error::Index(format!(
                        "the index was made by another version of Fetlar; run `fetlar index rebuild` ({})",
                        path.display()
                    )));
                }
                Ok(c)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Catalog::default()),
            Err(e) => Err(io(path.display(), &e)),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join(CATALOG_FILE);
        let body = serde_json::to_vec(self)
            .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
        crate::fsutil::write_atomic(&path, &body)
    }

    pub fn indexed(&self) -> impl Iterator<Item = (&String, &FileEntry)> {
        self.files.iter().filter(|(_, f)| f.skipped.is_none())
    }

    pub fn skipped(&self) -> impl Iterator<Item = (&String, &FileEntry)> {
        self.files.iter().filter(|(_, f)| f.skipped.is_some())
    }
}
