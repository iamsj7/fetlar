//! Saved searches: a query with its file-type filter, kept by name in `saved-searches.json` inside the
//! index folder, so the command line and the app see the same list. Reading takes no lock. Saving, renaming
//! and deleting take a short lock on the folder, read the file again and write it back whole and
//! atomically, so two programs saving at once both keep their change. A hand-edited entry that is not valid
//! is skipped (and reported by [`list_checked`]), not fatal, and is kept in the file as it was.

use crate::error::{io, Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const SAVED_FILE: &str = "saved-searches.json";
const LOCK_FILE: &str = "saved-searches.lock";
/// A lock this old belongs to a program that died.
const STALE_LOCK: Duration = Duration::from_secs(30);
/// How long to wait for another program's lock.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Most searches kept.
pub const MAX_SAVED: usize = 200;
const MAX_NAME_CHARS: usize = 80;
const MAX_QUERY_BYTES: usize = 1024;

/// One saved search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
    /// File kinds to search (`docx`, `xlsx`, ...); empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
}

/// An entry of the file that could not be used, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// Its place in the file (1 is the first).
    pub position: usize,
    /// Its name, when it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub reason: String,
}

/// The saved searches, and the entries of the file that were skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listing {
    pub searches: Vec<SavedSearch>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RawFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    searches: Vec<serde_json::Value>,
}

/// What `saved-searches.json` holds: the valid searches, and the entries that were not (kept as they are).
#[derive(Debug, Default)]
struct File {
    searches: Vec<SavedSearch>,
    invalid: Vec<serde_json::Value>,
    skipped: Vec<Skipped>,
}

fn require_index(dir: &Path) -> Result<()> {
    if crate::is_ours(dir) {
        Ok(())
    } else {
        Err(Error::NoIndex(format!(
            "there is no search index yet ({}); add a folder with `fetlar index add <folder>` first",
            dir.display()
        )))
    }
}

fn load(dir: &Path) -> Result<File> {
    let path = dir.join(SAVED_FILE);
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let raw: RawFile = serde_json::from_str(&s).map_err(|e| {
                Error::Config(format!(
                    "{}: {e}; fix or delete the file to start the list again",
                    path.display()
                ))
            })?;
            // A hand-edited entry is checked like a new one would be; a bad one is skipped and reported,
            // and stays in the file untouched.
            let mut f = File::default();
            for (i, v) in raw.searches.into_iter().enumerate() {
                let name = v
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let checked = serde_json::from_value::<SavedSearch>(v.clone())
                    .map_err(|e| Error::Config(format!("not a saved search ({e})")))
                    .and_then(|s| check(&s.name, &s.query, &s.types).map(|()| s));
                match checked {
                    Ok(s) => f.searches.push(s),
                    Err(e) => {
                        f.skipped.push(Skipped {
                            position: i + 1,
                            name,
                            reason: e.to_string(),
                        });
                        f.invalid.push(v);
                    }
                }
            }
            Ok(f)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
        Err(e) => Err(io(path.display(), &e)),
    }
}

fn store(dir: &Path, f: File) -> Result<()> {
    let path = dir.join(SAVED_FILE);
    let mut searches = Vec::with_capacity(f.searches.len() + f.invalid.len());
    for s in &f.searches {
        searches.push(
            serde_json::to_value(s)
                .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?,
        );
    }
    searches.extend(f.invalid);
    let body = serde_json::to_vec_pretty(&RawFile {
        version: 1,
        searches,
    })
    .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
    crate::fsutil::write_atomic_private(&path, &body)
}

/// A lock on the saved searches of an index folder, released when it is dropped.
struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn lock(dir: &Path) -> Result<Lock> {
    let path = dir.join(LOCK_FILE);
    let until = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(Lock(path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .is_some_and(|age| age > STALE_LOCK);
                if stale {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                if std::time::Instant::now() >= until {
                    return Err(Error::Busy(
                        "another Fetlar is changing the saved searches; try again in a moment"
                            .into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            // On Windows a lock file that another program is still deleting cannot be created again
            // for a moment ("Access is denied"): wait as for a held lock, up to the same limit.
            Err(e)
                if cfg!(windows)
                    && e.kind() == std::io::ErrorKind::PermissionDenied
                    && std::time::Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(io(path.display(), &e)),
        }
    }
}

/// A name is a short single line: 1 to 80 characters, no control characters.
fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Usage("a saved search needs a name".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Usage(format!(
            "the name is too long (at most {MAX_NAME_CHARS} characters)"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(Error::Usage(
            "the name must be one line of plain text".into(),
        ));
    }
    Ok(name.to_string())
}

fn check(name: &str, query: &str, types: &[String]) -> Result<()> {
    clean_name(name)?;
    if crate::analyzer::words(query).is_empty() {
        return Err(Error::Usage("nothing to search for".into()));
    }
    if query.len() > MAX_QUERY_BYTES {
        return Err(Error::Usage(format!(
            "the query is too long (at most {MAX_QUERY_BYTES} bytes)"
        )));
    }
    crate::parse_types(types)?;
    Ok(())
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Every saved search, in the order they were saved (entries of the file that are not valid are left out;
/// [`list_checked`] reports them).
pub fn list(dir: &Path) -> Result<Vec<SavedSearch>> {
    Ok(list_checked(dir)?.searches)
}

/// Like [`list`], with the entries that were skipped and why.
pub fn list_checked(dir: &Path) -> Result<Listing> {
    if !crate::is_ours(dir) {
        return Ok(Listing {
            searches: Vec::new(),
            skipped: Vec::new(),
        });
    }
    let f = load(dir)?;
    Ok(Listing {
        searches: f.searches,
        skipped: f.skipped,
    })
}

/// One saved search by name (case does not matter).
pub fn get(dir: &Path, name: &str) -> Result<SavedSearch> {
    list(dir)?
        .into_iter()
        .find(|s| same(&s.name, name))
        .ok_or_else(|| {
            Error::Usage(format!(
                "no saved search named `{}`; see `fetlar search --list-saved`",
                name.trim()
            ))
        })
}

/// Save a search; one with the same name (case aside) is replaced and keeps its place.
pub fn save(dir: &Path, name: &str, query: &str, types: &[String]) -> Result<SavedSearch> {
    require_index(dir)?;
    check(name, query, types)?;
    let entry = SavedSearch {
        name: clean_name(name)?,
        query: query.trim().to_string(),
        types: crate::parse_types(types)?,
    };
    let _lock = lock(dir)?;
    let mut f = load(dir)?;
    match f.searches.iter_mut().find(|s| same(&s.name, &entry.name)) {
        Some(existing) => *existing = entry.clone(),
        None => {
            if f.searches.len() >= MAX_SAVED {
                return Err(Error::Usage(format!(
                    "at most {MAX_SAVED} searches can be saved; delete one first"
                )));
            }
            f.searches.push(entry.clone());
        }
    }
    store(dir, f)?;
    Ok(entry)
}

/// Give a saved search another name. The new name must not belong to a different search.
pub fn rename(dir: &Path, old: &str, new: &str) -> Result<SavedSearch> {
    require_index(dir)?;
    let new = clean_name(new)?;
    let _lock = lock(dir)?;
    let mut f = load(dir)?;
    if f.searches
        .iter()
        .any(|s| same(&s.name, &new) && !same(&s.name, old))
    {
        return Err(Error::Usage(format!(
            "a saved search named `{new}` already exists"
        )));
    }
    let entry = f
        .searches
        .iter_mut()
        .find(|s| same(&s.name, old))
        .ok_or_else(|| Error::Usage(format!("no saved search named `{}`", old.trim())))?;
    entry.name = new;
    let out = entry.clone();
    store(dir, f)?;
    Ok(out)
}

/// Delete a saved search. `false` when there was none by that name.
pub fn delete(dir: &Path, name: &str) -> Result<bool> {
    require_index(dir)?;
    let _lock = lock(dir)?;
    let mut f = load(dir)?;
    let before = f.searches.len();
    f.searches.retain(|s| !same(&s.name, name));
    if f.searches.len() == before {
        return Ok(false);
    }
    store(dir, f)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::{IndexStore, OpenMode};

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn index(tag: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("fetlar-saved-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        let d = Dir(p);
        IndexStore::open(&d.0, OpenMode::Create).unwrap();
        d
    }

    fn t(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn save_list_get_replace_rename_delete() {
        let d = index("crud");
        assert!(list(&d.0).unwrap().is_empty());
        save(&d.0, "Open invoices", "invoice pending", &t(&["xlsx"])).unwrap();
        save(&d.0, " مدة العقد ", "مدة العقد", &[]).unwrap();
        let all = list(&d.0).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].name, "مدة العقد");
        assert_eq!(get(&d.0, "open INVOICES").unwrap().types, ["xlsx"]);
        // Same name again replaces it and keeps its place.
        save(&d.0, "open invoices", "invoice overdue", &[]).unwrap();
        let all = list(&d.0).unwrap();
        assert_eq!((all.len(), all[0].query.as_str()), (2, "invoice overdue"));
        rename(&d.0, "open invoices", "Overdue").unwrap();
        assert!(get(&d.0, "open invoices").is_err());
        assert_eq!(get(&d.0, "overdue").unwrap().name, "Overdue");
        assert!(rename(&d.0, "Overdue", "مدة العقد").is_err());
        assert!(rename(&d.0, "nope", "x").is_err());
        assert!(delete(&d.0, "OVERDUE").unwrap());
        assert!(!delete(&d.0, "Overdue").unwrap());
        assert_eq!(list(&d.0).unwrap().len(), 1);
    }

    #[test]
    fn bad_input_is_refused() {
        let d = index("bad");
        assert!(save(&d.0, "", "x", &[]).is_err());
        assert!(save(&d.0, "a\nb", "x", &[]).is_err());
        assert!(save(&d.0, &"n".repeat(81), "x", &[]).is_err());
        assert!(save(&d.0, "n", "   ", &[]).is_err());
        assert!(save(&d.0, "n", &"word ".repeat(300), &[]).is_err());
        assert!(save(&d.0, "n", "x", &t(&["exe"])).is_err());
        for i in 0..MAX_SAVED {
            save(&d.0, &format!("s{i}"), "x", &[]).unwrap();
        }
        assert!(save(&d.0, "one more", "x", &[]).is_err());
        assert!(
            save(&d.0, "s0", "y", &[]).is_ok(),
            "replacing is still fine"
        );
    }

    #[test]
    fn a_broken_or_hand_damaged_file_is_named_not_overwritten() {
        let d = index("broken");
        std::fs::write(d.0.join(SAVED_FILE), "{ nope").unwrap();
        assert!(matches!(list(&d.0), Err(Error::Config(_))));
        assert!(save(&d.0, "n", "x", &[]).is_err());
        assert_eq!(
            std::fs::read_to_string(d.0.join(SAVED_FILE)).unwrap(),
            "{ nope"
        );
    }

    #[test]
    fn an_invalid_entry_is_skipped_reported_and_kept() {
        let d = index("skip");
        std::fs::write(
            d.0.join(SAVED_FILE),
            r#"{"searches":[{"name":"","query":"x"},{"name":"Good","query":"invoice"},{"name":"Odd","query":"y","types":["exe"]},{"query":"no name"},42]}"#,
        )
        .unwrap();
        let l = list_checked(&d.0).unwrap();
        assert_eq!(l.searches.len(), 1);
        assert_eq!(l.searches[0].name, "Good");
        let places: Vec<usize> = l.skipped.iter().map(|s| s.position).collect();
        assert_eq!(places, [1, 3, 4, 5]);
        assert_eq!(l.skipped[1].name.as_deref(), Some("Odd"));
        assert_eq!(list(&d.0).unwrap().len(), 1);
        // The list works: a save adds to it, and the skipped entries are still in the file.
        save(&d.0, "More", "paid", &[]).unwrap();
        let again = list_checked(&d.0).unwrap();
        assert_eq!(again.searches.len(), 2);
        assert_eq!(again.skipped.len(), 4);
        let raw = std::fs::read_to_string(d.0.join(SAVED_FILE)).unwrap();
        assert!(raw.contains("no name") && raw.contains("\"exe\""), "{raw}");
    }

    #[test]
    fn saves_from_two_programs_at_once_are_both_kept() {
        let d = index("race");
        let dir = d.0.clone();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for j in 0..5 {
                        save(&dir, &format!("s{i}-{j}"), "word", &[]).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(list(&d.0).unwrap().len(), 40);
        assert!(!d.0.join(LOCK_FILE).exists());
    }

    #[test]
    fn a_lock_left_by_a_dead_program_is_cleared() {
        let d = index("stale");
        let lock_path = d.0.join(LOCK_FILE);
        let f = std::fs::File::create(&lock_path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(120))
            .unwrap();
        drop(f);
        save(&d.0, "n", "x", &[]).unwrap();
        assert!(!lock_path.exists());
    }

    #[test]
    fn no_index_means_no_saving_and_an_empty_list() {
        let p = std::env::temp_dir().join(format!("fetlar-saved-none-{}", std::process::id()));
        assert!(list(&p).unwrap().is_empty());
        assert!(matches!(save(&p, "n", "x", &[]), Err(Error::NoIndex(_))));
        assert!(!p.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = index("perm");
        save(&d.0, "n", "x", &[]).unwrap();
        let mode = std::fs::metadata(d.0.join(SAVED_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
