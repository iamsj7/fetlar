//! The text of one place in a file (a section, sheet or slide), for a preview: only that place, never the
//! whole document, and never more than a byte cap.

use crate::error::{io, Error, Result};
use crate::extract;
use std::path::Path;
use std::time::{Duration, Instant};

/// One place in a file, as lines (a paragraph or a table row with its cells joined by ` | `).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Section {
    pub location: String,
    pub lines: Vec<String>,
    /// True when the cap cut the text short.
    pub truncated: bool,
}

/// Read `path` and return the place the index called `location`. `max_bytes` caps the lines returned.
pub fn section_of(
    path: &Path,
    location: &str,
    hidden: bool,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Section> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if extract::kind_of_extension(ext).is_none() {
        return Err(Error::Usage("That is not a file Fetlar can read.".into()));
    }
    let data = std::fs::read(path).map_err(|e| io(path.display(), &e))?;
    let opts = fetlar::Options {
        hidden,
        parallel: false,
        deadline: Some(Instant::now() + timeout),
        ..fetlar::Options::default()
    };
    let read = match fetlar::InputFormat::from_path(path) {
        Some(fmt) => fetlar::read_bytes_as(data, fmt, &opts),
        None => fetlar::read_bytes(data, &opts),
    };
    let doc = read.map_err(|e| Error::Usage(e.to_string()))?;
    let found = extract::locations(&doc)
        .into_iter()
        .find(|l| l.label == location)
        .ok_or_else(|| Error::Usage("That place is no longer in the file.".into()))?;
    let mut lines = Vec::new();
    let mut used = 0usize;
    let mut truncated = false;
    for line in found.text.lines() {
        if used + line.len() > max_bytes {
            truncated = true;
            break;
        }
        used += line.len() + 1;
        lines.push(line.to_string());
    }
    Ok(Section {
        location: found.label,
        lines,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_only_the_asked_place_and_respects_the_cap() {
        let dir = std::env::temp_dir().join(format!("fetlar-section-{}", std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let p = dir.join("a.html");
        std::fs::write(
            &p,
            "<h1>One</h1><p>alpha one</p><h1>Two</h1><p>beta two</p><p>gamma two</p>",
        )
        .unwrap_or_default();
        let s = section_of(&p, "Two", false, 1000, Duration::from_secs(5)).unwrap_or_else(|e| {
            Section {
                location: e.to_string(),
                lines: vec![],
                truncated: false,
            }
        });
        assert_eq!(s.location, "Two");
        assert!(s.lines.iter().any(|l| l.contains("beta")));
        assert!(!s.lines.iter().any(|l| l.contains("alpha")));
        let cut = section_of(&p, "Two", false, 8, Duration::from_secs(5));
        assert!(cut.is_ok_and(|s| s.truncated));
        assert!(section_of(&p, "Nope", false, 100, Duration::from_secs(5)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
