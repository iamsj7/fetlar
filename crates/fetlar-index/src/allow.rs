//! Which folders an AI tool may add to the index. The person lists the roots (`[mcp] allowed_roots` in
//! `fetlar-index.toml`); `index_add_folder` adds a folder only when, once every link in its path is
//! resolved, it is inside one of them. Nothing outside is reachable through `..` or a symbolic link, and
//! system folders, the person's whole home folder and the index itself are never allowed.

use crate::error::{io, Error, Result};
use crate::settings::Settings;
use std::path::{Component, Path, PathBuf};

/// Folders (and everything inside them) that are never allowed, as lowercase names below the root.
const UNIX_SYSTEM: [&[&str]; 22] = [
    &["system"],
    &["library"],
    &["usr"],
    &["bin"],
    &["sbin"],
    &["etc"],
    &["dev"],
    &["proc"],
    &["sys"],
    &["boot"],
    &["lib"],
    &["lib64"],
    &["root"],
    &["applications"],
    &["private", "etc"],
    &["private", "var", "db"],
    &["private", "var", "root"],
    &["var", "lib"],
    &["var", "db"],
    &["snap"],
    &["run"],
    &["cores"],
];
const WINDOWS_SYSTEM: [&[&str]; 4] = [
    &["windows"],
    &["program files"],
    &["program files (x86)"],
    &["programdata"],
];
/// Folders that hold other people's or the system's folders: allowed to be inside of, never to be a root.
const UNIX_CONTAINERS: [&[&str]; 8] = [
    &["users"],
    &["home"],
    &["volumes"],
    &["private"],
    &["var"],
    &["tmp"],
    &["opt"],
    &["mnt"],
];
const WINDOWS_CONTAINERS: [&[&str]; 1] = [&["users"]];
/// Places inside the person's home folder that hold secrets or the system's data for them.
const HOME_PRIVATE: [&str; 6] = ["library", ".ssh", ".gnupg", ".aws", ".config", ".kube"];

/// The lowercase folder names of a path, whichever separator it uses; drive letters and `\\?\` are dropped.
fn names(p: &Path) -> Vec<String> {
    p.to_string_lossy()
        .split(['/', '\\'])
        .filter(|n| !n.is_empty() && *n != "?" && *n != "." && !n.ends_with(':'))
        .map(str::to_lowercase)
        .collect()
}

fn starts(names: &[String], prefix: &[&str]) -> bool {
    names.len() >= prefix.len() && names.iter().zip(prefix).all(|(a, b)| a == b)
}

/// Why `canonical` (a resolved path) can never be a root or an added folder, or `None` when it can.
fn forbidden(canonical: &Path, home: Option<&Path>, windows: bool) -> Option<&'static str> {
    let n = names(canonical);
    if n.is_empty() {
        return Some("it is the top of a drive");
    }
    let (system, containers): (&[&[&str]], &[&[&str]]) = if windows {
        (&WINDOWS_SYSTEM, &WINDOWS_CONTAINERS)
    } else {
        (&UNIX_SYSTEM, &UNIX_CONTAINERS)
    };
    if system.iter().any(|s| starts(&n, s)) {
        return Some("it is a system folder");
    }
    if containers
        .iter()
        .any(|c| n.len() == c.len() && starts(&n, c))
    {
        return Some("it holds other people's folders");
    }
    if let Some(h) = home {
        if canonical == h {
            return Some("it is your whole home folder; choose a folder inside it");
        }
        if let Ok(rel) = canonical.strip_prefix(h) {
            let first = names(rel).into_iter().next().unwrap_or_default();
            if HOME_PRIVATE.contains(&first.as_str()) {
                return Some("it holds application data or keys");
            }
        }
    }
    None
}

fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .and_then(|h| std::fs::canonicalize(h).ok())
}

/// A path as the person typed it, resolved: no `..`, it exists, it is a folder.
fn resolve(path: &Path) -> Result<PathBuf> {
    // In a verbatim Windows path (`\\?\C:\...`) Rust reads `..` as a plain name, not `ParentDir`: refuse both.
    if path
        .components()
        .any(|c| c == Component::ParentDir || c.as_os_str() == "..")
    {
        return Err(Error::Usage(format!(
            "{} contains `..`; give the folder's full path",
            path.display()
        )));
    }
    let canonical = std::fs::canonicalize(path).map_err(|e| io(path.display(), &e))?;
    if !canonical.is_dir() {
        return Err(Error::Usage(format!("{} is not a folder", path.display())));
    }
    Ok(canonical)
}

fn index_conflict(canonical: &Path, index_dir: &Path) -> bool {
    let idx = std::fs::canonicalize(index_dir).unwrap_or_else(|_| index_dir.to_path_buf());
    canonical.starts_with(&idx) || idx.starts_with(canonical)
}

/// The folders AI tools may add to, as saved (not checked again).
pub fn roots(dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(Settings::load(dir)?.mcp.allowed_roots)
}

/// Allow AI tools to add folders inside `path`. Returns the folder as it is saved (links resolved).
pub fn add_root(dir: &Path, path: &Path) -> Result<PathBuf> {
    add_root_with(dir, path, home().as_deref(), cfg!(windows))
}

fn add_root_with(dir: &Path, path: &Path, home: Option<&Path>, windows: bool) -> Result<PathBuf> {
    let canonical = resolve(path)?;
    if let Some(why) = forbidden(&canonical, home, windows) {
        return Err(Error::Usage(format!(
            "{} cannot be allowed: {why}",
            canonical.display()
        )));
    }
    if index_conflict(&canonical, dir) {
        return Err(Error::Usage(format!(
            "{} cannot be allowed: it is the search index or holds it",
            canonical.display()
        )));
    }
    let mut settings = Settings::load(dir)?;
    if !settings.mcp.allowed_roots.contains(&canonical) {
        settings.mcp.allowed_roots.push(canonical.clone());
        settings.save(dir)?;
    }
    Ok(canonical)
}

/// Stop allowing `path` (given as typed, or as saved). `false` when it was not on the list.
pub fn remove_root(dir: &Path, path: &Path) -> Result<bool> {
    let mut settings = Settings::load(dir)?;
    let canonical = std::fs::canonicalize(path).ok();
    let before = settings.mcp.allowed_roots.len();
    settings
        .mcp
        .allowed_roots
        .retain(|r| r != path && canonical.as_ref() != Some(r));
    if settings.mcp.allowed_roots.len() == before {
        return Ok(false);
    }
    settings.save(dir)?;
    Ok(true)
}

/// The folder an AI tool asked to add, resolved, when it may be added; otherwise the reason it may not.
pub fn check_folder(dir: &Path, folder: &Path) -> Result<PathBuf> {
    check_folder_with(dir, folder, home().as_deref(), cfg!(windows))
}

fn check_folder_with(
    dir: &Path,
    folder: &Path,
    home: Option<&Path>,
    windows: bool,
) -> Result<PathBuf> {
    let settings = Settings::load(dir)?;
    if settings.mcp.allowed_roots.is_empty() {
        return Err(Error::Usage(
            "no folders are allowed for AI tools yet. The person can allow one in the Fetlar app \
             (Settings, Search) or with `fetlar index mcp-allow <folder>`"
                .into(),
        ));
    }
    // The roots are resolved again now: one that was moved, replaced by a link or removed counts for nothing.
    let roots: Vec<PathBuf> = settings
        .mcp
        .allowed_roots
        .iter()
        .filter(|r| std::fs::canonicalize(r).is_ok_and(|c| c == **r))
        .filter(|r| r.is_dir() && forbidden(r, home, windows).is_none())
        .cloned()
        .collect();
    let canonical = resolve(folder)?;
    if let Some(why) = forbidden(&canonical, home, windows) {
        return Err(Error::Usage(format!(
            "{} cannot be added: {why}",
            canonical.display()
        )));
    }
    if index_conflict(&canonical, dir) {
        return Err(Error::Usage(format!(
            "{} cannot be added: it is the search index or holds it",
            canonical.display()
        )));
    }
    if !roots.iter().any(|r| canonical.starts_with(r)) {
        return Err(Error::Usage(format!(
            "{} is not inside a folder the person allowed for AI tools (it may be a link that leads outside one)",
            canonical.display()
        )));
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    struct Env {
        root: PathBuf,
    }

    impl Env {
        fn new(tag: &str) -> Env {
            let p = std::env::temp_dir().join(format!("fetlar-allow-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("idx")).unwrap();
            Env {
                root: std::fs::canonicalize(&p).unwrap(),
            }
        }
        fn dir(&self, rel: &str) -> PathBuf {
            let p = self.root.join(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
        fn idx(&self) -> PathBuf {
            self.root.join("idx")
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn msg(r: Result<PathBuf>) -> String {
        r.unwrap_err().to_string()
    }

    #[test]
    fn nothing_is_allowed_until_a_root_is_listed() {
        let e = Env::new("none");
        let work = e.dir("work/q1");
        assert!(
            msg(check_folder_with(&e.idx(), &work, None, false)).contains("no folders are allowed")
        );
    }

    #[test]
    fn a_folder_inside_a_root_is_allowed_and_one_outside_is_not() {
        let e = Env::new("inside");
        let (work, other) = (e.dir("work"), e.dir("other"));
        let inside = e.dir("work/q1");
        add_root_with(&e.idx(), &work, None, false).unwrap();
        assert_eq!(roots(&e.idx()).unwrap(), std::slice::from_ref(&work));
        assert_eq!(
            check_folder_with(&e.idx(), &inside, None, false).unwrap(),
            inside
        );
        assert_eq!(
            check_folder_with(&e.idx(), &work, None, false).unwrap(),
            work
        );
        assert!(msg(check_folder_with(&e.idx(), &other, None, false)).contains("not inside"));
        // A sibling whose name starts like the root is not inside it.
        let sibling = e.dir("work-private");
        assert!(check_folder_with(&e.idx(), &sibling, None, false).is_err());
        // Adding the same root twice keeps one entry; removing it closes the door again.
        add_root_with(&e.idx(), &work, None, false).unwrap();
        assert_eq!(roots(&e.idx()).unwrap().len(), 1);
        assert!(remove_root(&e.idx(), &work).unwrap());
        assert!(!remove_root(&e.idx(), &work).unwrap());
        assert!(check_folder_with(&e.idx(), &inside, None, false).is_err());
    }

    #[test]
    fn dot_dot_is_refused_even_when_it_stays_inside() {
        let e = Env::new("dots");
        let work = e.dir("work");
        e.dir("work/a");
        e.dir("work/b");
        add_root_with(&e.idx(), &work, None, false).unwrap();
        // Built as text, the way a person types it: on Windows `join("..")` on a verbatim (`\\?\`) path pops
        // the last name at once, so the `..` would never reach the check.
        let typed = |p: &Path, rest: &[&str]| {
            let mut s = p.as_os_str().to_owned();
            for r in rest {
                s.push(std::path::MAIN_SEPARATOR_STR);
                s.push(r);
            }
            PathBuf::from(s)
        };
        let tricky = typed(&work, &["a", "..", "b"]);
        assert!(msg(check_folder_with(&e.idx(), &tricky, None, false)).contains(".."));
        let escape = typed(&work, &["..", "other"]);
        e.dir("other");
        assert!(msg(check_folder_with(&e.idx(), &escape, None, false)).contains(".."));
        assert!(add_root_with(&e.idx(), &escape, None, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_outside_a_root_is_refused() {
        let e = Env::new("link");
        let work = e.dir("work");
        let secret = e.dir("secret");
        add_root_with(&e.idx(), &work, None, false).unwrap();
        std::os::unix::fs::symlink(&secret, work.join("shortcut")).unwrap();
        assert!(msg(check_folder_with(
            &e.idx(),
            &work.join("shortcut"),
            None,
            false
        ))
        .contains("not inside"));
        // A link inside the root that stays inside it is fine.
        let real = e.dir("work/real");
        std::os::unix::fs::symlink(&real, work.join("alias")).unwrap();
        assert_eq!(
            check_folder_with(&e.idx(), &work.join("alias"), None, false).unwrap(),
            real
        );
        // A root that is a link is saved as where it leads.
        let via = e.root.join("via");
        std::os::unix::fs::symlink(&work, &via).unwrap();
        assert_eq!(add_root_with(&e.idx(), &via, None, false).unwrap(), work);
        // A root replaced by a link to somewhere else stops counting.
        let swapped = e.dir("swapped");
        add_root_with(&e.idx(), &swapped, None, false).unwrap();
        std::fs::remove_dir(&swapped).unwrap();
        std::os::unix::fs::symlink(&secret, &swapped).unwrap();
        assert!(check_folder_with(&e.idx(), &secret, None, false).is_err());
    }

    #[test]
    fn system_folders_and_whole_drives_are_never_allowed() {
        let e = Env::new("system");
        let any = |p: &str| forbidden(Path::new(p), None, false).is_some();
        for p in [
            "/",
            "/etc",
            "/etc/ssh",
            "/usr/local",
            "/System/Library",
            "/Library/Keychains",
            "/bin",
            "/private/etc/hosts",
            "/Users",
            "/home",
            "/var",
            "/Volumes",
            "/Applications/X.app",
        ] {
            assert!(any(p), "{p}");
        }
        assert!(!any("/Users/ann/Documents"));
        assert!(!any("/Volumes/Backup/Work"));
        assert!(!any("/private/var/folders/xy/T/work"));
        let win = |p: &str| forbidden(Path::new(p), None, true).is_some();
        for p in [
            "C:\\Windows\\System32",
            "C:\\Program Files\\App",
            "c:\\program files (x86)",
            "C:\\ProgramData\\x",
            "C:\\Users",
            "C:\\",
        ] {
            assert!(win(p), "{p}");
        }
        assert!(!win("C:\\Users\\ann\\Documents"));
        // Through the real entry points.
        assert!(
            msg(add_root_with(&e.idx(), Path::new("/"), None, false)).contains("top of a drive")
        );
        assert!(add_root_with(&e.idx(), Path::new("/etc"), None, false).is_err());
        assert!(add_root_with(
            &e.idx(),
            Path::new("/nonexistent-fetlar-folder"),
            None,
            false
        )
        .is_err());
    }

    #[test]
    fn the_home_folder_itself_and_its_secrets_are_refused() {
        let e = Env::new("home");
        let home = e.dir("home-ann");
        let docs = e.dir("home-ann/Documents");
        let ssh = e.dir("home-ann/.ssh");
        let lib = e.dir("home-ann/Library/Mail");
        assert!(msg(add_root_with(&e.idx(), &home, Some(&home), false)).contains("whole home"));
        assert!(add_root_with(&e.idx(), &ssh, Some(&home), false).is_err());
        assert!(add_root_with(&e.idx(), &lib, Some(&home), false).is_err());
        add_root_with(&e.idx(), &docs, Some(&home), false).unwrap();
        // A hand-edited root that is the home folder is ignored when a folder is checked.
        let mut s = Settings::load(&e.idx()).unwrap();
        s.mcp.allowed_roots.push(home.clone());
        s.save(&e.idx()).unwrap();
        assert!(check_folder_with(&e.idx(), &ssh, Some(&home), false).is_err());
        assert!(check_folder_with(&e.idx(), &docs, Some(&home), false).is_ok());
    }

    #[test]
    fn the_index_folder_is_never_added_or_allowed() {
        let e = Env::new("index");
        let idx = e.idx();
        let data = e.dir("idx/fetlar-tantivy");
        assert!(msg(add_root_with(&idx, &idx, None, false)).contains("search index"));
        assert!(add_root_with(&idx, &data, None, false).is_err());
        // A root that holds the index cannot be allowed, and an allowed root cannot lead to the index.
        assert!(add_root_with(&idx, &e.root, None, false).is_err());
        let work = e.dir("work");
        add_root_with(&idx, &work, None, false).unwrap();
        let mut s = Settings::load(&idx).unwrap();
        s.mcp.allowed_roots.push(e.root.clone());
        s.save(&idx).unwrap();
        assert!(msg(check_folder_with(&idx, &idx, None, false)).contains("search index"));
        assert!(msg(check_folder_with(&idx, &data, None, false)).contains("search index"));
    }

    #[test]
    fn a_file_is_not_a_folder() {
        let e = Env::new("file");
        let work = e.dir("work");
        let f = work.join("a.txt");
        std::fs::write(&f, "x").unwrap();
        assert!(msg(add_root_with(&e.idx(), &f, None, false)).contains("not a folder"));
        add_root_with(&e.idx(), &work, None, false).unwrap();
        assert!(msg(check_folder_with(&e.idx(), &f, None, false)).contains("not a folder"));
    }
}
