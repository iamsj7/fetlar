//! Local full-text search over Word, Excel, PowerPoint, CSV/TSV and HTML files.
//!
//! The index is a [Tantivy](https://github.com/quickwit-oss/tantivy) index with one document per place in a
//! file (a section, sheet or slide), read with [`fetlar`] exactly as the files' authors see them. Text is
//! analyzed the same way at index and query time ([`analyzer`]): Arabic spelling variants, diacritics and
//! digits are folded, so `احمد` finds `أحمد` and `٦٠` finds `60`. Nothing leaves the machine.
//!
//! This crate is separate from `fetlar` so the reader stays small and keeps building for wasm.
//!
//! ```no_run
//! use fetlar_index::{IndexStore, OpenMode, UpdateOptions, SearchOptions};
//! let dir = fetlar_index::resolve_dir(None)?;
//! let mut store = IndexStore::open(&dir, OpenMode::Create)?;
//! store.add_folder(std::path::Path::new("/work/contracts"), None, &[])?;
//! store.update(&UpdateOptions::default(), None, None)?;
//! let found = fetlar_index::search(&dir, "مدة العقد", &SearchOptions::default())?;
//! # Ok::<(), fetlar_index::Error>(())
//! ```

pub mod allow;
pub mod analyzer;
pub mod catalog;
mod error;
pub mod extract;
mod fsutil;
mod location;
pub mod saved;
pub mod schedule;
mod search;
mod section;
pub mod settings;
mod store;
pub mod watch;

pub use catalog::{SkipReason, FORMAT_VERSION};
pub use error::{Error, Result};
pub use location::{
    create_private, default_dir_for, is_ours, resolve_dir, resolve_dir_with, Platform,
    INDEX_DIR_ENV, MARKER_FILE,
};
pub use search::{
    quote_sheet, search, CellHit, FileHit, LocationHit, SearchOptions, SearchResults, TablePlace,
};
pub use section::{section_of, Section};
pub use settings::{FolderSetting, Settings, DEFAULT_EXCLUDES, SETTINGS_FILE};
pub use store::{
    check_globs, estimated_peak, made_by_newer, needs_rebuild, parse_types, FolderStatus,
    IndexStore, OpenMode, SkippedFile, Status, UpdateOptions, UpdateReport, DEFAULT_INFLIGHT_BYTES,
};
pub use watch::{WatchEvent, WatchOptions, Watcher};
