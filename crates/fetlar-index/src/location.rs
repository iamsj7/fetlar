//! Where the index lives, and creating it so only its owner can read it.

use crate::error::{io, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Environment variable that overrides the default index folder.
pub const INDEX_DIR_ENV: &str = "FETLAR_INDEX_DIR";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Other
        }
    }
}

/// The default index folder for a platform, from the environment `env` gives:
/// macOS `~/Library/Application Support/Fetlar/index`, Windows `%LOCALAPPDATA%\Fetlar\index`, elsewhere
/// `$XDG_DATA_HOME/fetlar/index` (default `~/.local/share/fetlar/index`).
pub fn default_dir_for(
    platform: Platform,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let var = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    match platform {
        Platform::MacOs => Some(
            var("HOME")?
                .join("Library")
                .join("Application Support")
                .join("Fetlar")
                .join("index"),
        ),
        Platform::Windows => Some(var("LOCALAPPDATA")?.join("Fetlar").join("index")),
        Platform::Other => {
            // The XDG spec ignores a relative XDG_DATA_HOME.
            let base = var("XDG_DATA_HOME")
                .filter(|p| p.is_absolute())
                .or_else(|| var("HOME").map(|h| h.join(".local").join("share")))?;
            Some(base.join("fetlar").join("index"))
        }
    }
}

/// The index folder: `explicit` (`--index-dir`), else `FETLAR_INDEX_DIR`, else the default for this system.
pub fn resolve_dir(explicit: Option<&Path>) -> Result<PathBuf> {
    resolve_dir_with(explicit, Platform::current(), &|k| std::env::var_os(k))
}

pub fn resolve_dir_with(
    explicit: Option<&Path>,
    platform: Platform,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    if let Some(p) = env(INDEX_DIR_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    default_dir_for(platform, env).ok_or_else(|| {
        crate::Error::Usage(format!(
            "cannot tell where to keep the index (no home folder); give --index-dir or set {INDEX_DIR_ENV}"
        ))
    })
}

/// A file that marks a folder as a Fetlar index. Only a folder that has it is ever restricted, written to
/// beyond its first files, or emptied: `--index-dir` pointed at a folder of documents must not harm them.
pub const MARKER_FILE: &str = ".fetlar-index";
const MARKER_MAGIC: &str = "fetlar-index";

/// Whether `dir` was made as an index folder by Fetlar.
pub fn is_ours(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(MARKER_FILE))
        .is_ok_and(|s| s.split_whitespace().next() == Some(MARKER_MAGIC))
}

/// The index format version written in the marker file, when `dir` is one of ours.
pub fn marker_version(dir: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(dir.join(MARKER_FILE)).ok()?;
    let mut words = text.split_whitespace();
    (words.next() == Some(MARKER_MAGIC)).then_some(())?;
    words.next()?.parse().ok()
}

/// A folder may become an index when it does not exist yet or is empty.
pub fn check_claimable(dir: &Path) -> Result<()> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(crate::Error::Usage(format!(
                    "{} is not empty and is not a Fetlar index; use a new or empty folder for the index (--index-dir)",
                    dir.display()
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(dir.display(), &e)),
    }
}

pub(crate) fn write_marker(dir: &Path) -> Result<()> {
    let text = format!("{MARKER_MAGIC} {}\n", crate::catalog::FORMAT_VERSION);
    let path = dir.join(MARKER_FILE);
    std::fs::write(&path, text).map_err(|e| io(path.display(), &e))
}

/// Create `dir` (and missing parents) readable by its owner only. A folder that exists is left as it is,
/// except by [`restrict`].
pub fn create_private(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| io(dir.display(), &e))
    }
    #[cfg(not(unix))]
    {
        // The per-user application data folder is private to the user by default on Windows.
        std::fs::create_dir_all(dir).map_err(|e| io(dir.display(), &e))
    }
}

/// Make an index folder of ours owner-only (0700 on Unix), including one made by an older version.
pub fn restrict(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| io(dir.display(), &e))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn default_folder_per_platform() {
        let e = env(&[
            ("HOME", "/Users/a"),
            ("LOCALAPPDATA", "C:\\Users\\a\\AppData\\Local"),
        ]);
        assert_eq!(
            default_dir_for(Platform::MacOs, &e).unwrap(),
            PathBuf::from("/Users/a/Library/Application Support/Fetlar/index")
        );
        assert_eq!(
            default_dir_for(Platform::Other, &e).unwrap(),
            PathBuf::from("/Users/a/.local/share/fetlar/index")
        );
        assert_eq!(
            default_dir_for(Platform::Windows, &e).unwrap(),
            PathBuf::from("C:\\Users\\a\\AppData\\Local")
                .join("Fetlar")
                .join("index")
        );
    }

    // Unix paths: on Windows `/data` is not absolute (no drive), so the rule cannot be shown there.
    #[cfg(unix)]
    #[test]
    fn xdg_data_home_wins_on_linux_when_absolute() {
        let e = env(&[("HOME", "/h"), ("XDG_DATA_HOME", "/data")]);
        assert_eq!(
            default_dir_for(Platform::Other, &e).unwrap(),
            PathBuf::from("/data/fetlar/index")
        );
        let e = env(&[("HOME", "/h"), ("XDG_DATA_HOME", "relative")]);
        assert_eq!(
            default_dir_for(Platform::Other, &e).unwrap(),
            PathBuf::from("/h/.local/share/fetlar/index")
        );
    }

    #[test]
    fn flag_beats_environment_beats_default() {
        let e = env(&[("HOME", "/h"), (INDEX_DIR_ENV, "/from-env")]);
        let flag = Path::new("/from-flag");
        assert_eq!(
            resolve_dir_with(Some(flag), Platform::Other, &e).unwrap(),
            flag
        );
        assert_eq!(
            resolve_dir_with(None, Platform::Other, &e).unwrap(),
            PathBuf::from("/from-env")
        );
        let e = env(&[("HOME", "/h")]);
        assert!(resolve_dir_with(None, Platform::Other, &e)
            .unwrap()
            .ends_with("fetlar/index"));
        let none = env(&[]);
        assert!(resolve_dir_with(None, Platform::Other, &none).is_err());
    }
}
