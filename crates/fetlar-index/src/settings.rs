//! `fetlar-index.toml`: the folders to index and what to leave out. The file is meant to be edited by hand
//! as well as by `fetlar index`.

use crate::error::{io, Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "fetlar-index.toml";

/// Left out of every folder unless it is removed from the list by hand: Office lock files, version control
/// and package folders, temporary files, system files.
pub const DEFAULT_EXCLUDES: [&str; 12] = [
    "~$*",
    ".~lock.*#",
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "*.tmp",
    "~*.tmp",
    ".DS_Store",
    "Thumbs.db",
    ".Trash",
    "$RECYCLE.BIN",
];

/// One folder to index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSetting {
    pub name: String,
    pub path: PathBuf,
    /// File kinds to index (`docx`, `xlsx`, ...); empty means every supported kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// Globs left out of this folder only, on top of the shared list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

/// When to update by itself. Not used yet: a later version will read it (manual means never).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_minutes: Option<u32>,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            mode: "manual".into(),
            interval_minutes: None,
        }
    }
}

/// What AI tools talking to `fetlar mcp` may do to the index. Off until the person allows a folder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpSettings {
    /// `index_add_folder` may add a folder only when it is inside one of these. Empty: it adds nothing.
    #[serde(default)]
    pub allowed_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Globs left out of every folder, in addition to [`DEFAULT_EXCLUDES`].
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(default)]
    pub mcp: McpSettings,
    #[serde(default, rename = "folder")]
    pub folders: Vec<FolderSetting>,
}

impl Settings {
    pub fn load(dir: &Path) -> Result<Settings> {
        let path = dir.join(SETTINGS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(s) => {
                toml::from_str(&s).map_err(|e| Error::Config(format!("{}: {e}", path.display())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(io(path.display(), &e)),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join(SETTINGS_FILE);
        let body = toml::to_string_pretty(self)
            .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
        let text = format!(
            "# Fetlar search index settings. Edit by hand or with `fetlar index`.\n\
             # `exclude` adds to the built-in list (Office lock files, .git, node_modules, temp files).\n\
             # [schedule] is reserved: a nightly update is set with `fetlar index schedule`, not here.\n\
             # [mcp] allowed_roots: folders AI tools may add to the index; change with `fetlar index mcp-allow`.\n\n{body}"
        );
        crate::fsutil::write_atomic(&path, text.as_bytes())
    }

    /// All globs that apply to a folder.
    pub fn excludes_for(&self, folder: &FolderSetting) -> Vec<String> {
        DEFAULT_EXCLUDES
            .iter()
            .map(|s| s.to_string())
            .chain(self.exclude.iter().cloned())
            .chain(folder.exclude.iter().cloned())
            .collect()
    }

    /// A folder by its name or its path.
    pub fn find(&self, name_or_path: &str) -> Option<&FolderSetting> {
        let wanted = std::fs::canonicalize(name_or_path).ok();
        self.folders.iter().find(|f| {
            f.name == name_or_path
                || f.path == Path::new(name_or_path)
                || wanted.as_ref().is_some_and(|w| *w == f.path)
        })
    }

    /// A folder by its name or its path, to change.
    pub fn find_mut(&mut self, name_or_path: &str) -> Option<&mut FolderSetting> {
        let name = self.find(name_or_path)?.name.clone();
        self.folders.iter_mut().find(|f| f.name == name)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let mut s = Settings::default();
        s.exclude.push("*.bak".into());
        s.folders.push(FolderSetting {
            name: "work".into(),
            path: "/x/work".into(),
            types: vec!["docx".into()],
            exclude: vec!["old".into()],
        });
        let dir = std::env::temp_dir().join(format!("fetlar-settings-{}", std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        s.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(
            text.contains("[[folder]]") && text.contains("[schedule]") && text.contains("[mcp]"),
            "{text}"
        );
        assert_eq!(Settings::load(&dir).unwrap(), s);
        std::fs::write(dir.join(SETTINGS_FILE), "exclude = [").unwrap();
        assert!(matches!(Settings::load(&dir), Err(Error::Config(_))));
    }

    #[test]
    fn missing_file_is_empty_settings() {
        let dir = std::env::temp_dir().join("fetlar-no-such-settings-dir");
        assert_eq!(Settings::load(&dir).unwrap(), Settings::default());
    }
}
