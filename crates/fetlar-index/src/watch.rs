//! Keeping the index current while files change.
//!
//! A [`Watcher`] listens to the indexed folders (the operating system tells it when a file is created,
//! changed, renamed or deleted), waits until the burst of changes is over, then runs the ordinary
//! [`IndexStore::update`] for the folders that changed. Saving a big workbook or copying a folder produces
//! hundreds of events; they are coalesced into one update. The update runs on the watcher's own thread and
//! writes the index in commits, so searching, which only reads, is never held up.

use crate::error::{Error, Result};
use crate::extract::{kind_of_extension, KINDS};
use crate::location::MARKER_FILE;
use crate::settings::Settings;
use crate::store::{exclude_set, IndexStore, OpenMode, UpdateOptions, UpdateReport};
use globset::GlobSet;
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Events waiting for the watcher thread.
const CHANNEL_SIZE: usize = 4096;

/// True when `path` is inside a folder that holds an index (it carries our marker): such changes are the
/// index writing itself, whichever way the folder was reached.
fn inside_an_index(path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|a| a.join(MARKER_FILE).is_file())
}

/// How the watcher behaves.
#[derive(Clone, Debug)]
pub struct WatchOptions {
    /// Quiet time after the last change before the index is updated (default 1.5 s).
    pub debounce: Duration,
    /// A burst that never ends is still applied after this long (default 20 s).
    pub max_wait: Duration,
    /// How files are read by each update.
    pub update: UpdateOptions,
}

impl Default for WatchOptions {
    fn default() -> Self {
        WatchOptions {
            debounce: Duration::from_millis(1500),
            max_wait: Duration::from_secs(20),
            update: UpdateOptions::default(),
        }
    }
}

/// What the watcher reports, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// Listening to these folders (by name). Sent at the start and after [`Watcher::refresh`].
    Watching(Vec<String>),
    /// An update of this folder starts.
    Updating(String),
    /// An update of this folder finished: the number of files added, updated and removed.
    Updated {
        folder: String,
        added: usize,
        updated: usize,
        removed: usize,
    },
    /// Something went wrong (a folder cannot be watched, an update failed). Watching goes on.
    Problem(String),
    /// The watcher stopped.
    Stopped,
}

enum Cmd {
    Fs(notify::Result<notify::Event>),
    Refresh,
    UpdateAll,
    Stop,
}

/// A running watcher. Dropping it stops it.
pub struct Watcher {
    tx: SyncSender<Cmd>,
    handle: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Start watching the folders in the index at `dir`. `on_event` is called from the watcher's thread.
    pub fn start(
        dir: &Path,
        opts: WatchOptions,
        on_event: impl Fn(WatchEvent) + Send + 'static,
    ) -> Result<Watcher> {
        // Bounded: a flood of events never grows memory. What does not fit is remembered as one flag, and the
        // watcher then looks at every folder again.
        let (tx, rx) = mpsc::sync_channel(CHANNEL_SIZE);
        let overflow = Arc::new(AtomicBool::new(false));
        let (fs_tx, fs_overflow) = (tx.clone(), Arc::clone(&overflow));
        let notifier = RecommendedWatcher::new(
            move |ev| {
                if let Err(TrySendError::Full(_)) = fs_tx.try_send(Cmd::Fs(ev)) {
                    fs_overflow.store(true, Ordering::Relaxed);
                }
            },
            // Never follow symlinks: a link to / or a network share must not be watched.
            Config::default().with_follow_symlinks(false),
        )
        .map_err(|e| Error::Usage(format!("cannot watch for changes: {e}")))?;
        // The index folder as the system spells it, so events under it can be recognised however a watched
        // folder reaches it (/tmp or /private/tmp, \\?\C:\ or C:\).
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let handle = std::thread::Builder::new()
            .name("fetlar-watch".into())
            .spawn(move || run(&dir, &opts, notifier, &rx, &overflow, &on_event))
            .map_err(|e| Error::Usage(format!("cannot start the watcher: {e}")))?;
        Ok(Watcher {
            tx,
            handle: Some(handle),
        })
    }

    /// Read the folder list again (a folder was added or removed).
    pub fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
    }

    /// Update every folder now, without waiting for a change.
    pub fn update_now(&self) {
        let _ = self.tx.send(Cmd::UpdateAll);
    }

    /// Stop and wait for the thread (an update in progress finishes first).
    pub fn stop(mut self) {
        self.shutdown();
    }

    /// Ask the thread to stop and return at once; an update in progress finishes in the background.
    pub fn stop_nowait(mut self) {
        let tx = self.tx.clone();
        // Dropping the handle detaches the thread; `Drop` then has nothing to wait for.
        self.handle.take();
        std::thread::spawn(move || {
            let _ = tx.send(Cmd::Stop);
        });
    }

    fn shutdown(&mut self) {
        let Some(h) = self.handle.take() else {
            return;
        };
        let _ = self.tx.send(Cmd::Stop);
        let _ = h.join();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Which changed paths matter to which folder.
struct Route {
    name: String,
    root: PathBuf,
    excluded: GlobSet,
    wanted: Vec<String>,
}

impl Route {
    fn matches(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return false;
        };
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        // An excluded name anywhere along the path leaves the whole thing out.
        let hidden_by_exclude = self.excluded.is_match(&rel_s)
            || rel.components().any(|c| {
                self.excluded
                    .is_match(Path::new(c.as_os_str()).to_string_lossy().as_ref())
            });
        if hidden_by_exclude {
            return false;
        }
        match path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(kind_of_extension)
        {
            Some(kind) => self.wanted.iter().any(|w| w == kind),
            // A folder (created, renamed or deleted with its files) has no extension we know. A file of
            // another kind is not indexed, so it cannot matter.
            None => path.extension().is_none() || rel.as_os_str().is_empty(),
        }
    }
}

fn routes(settings: &Settings) -> Vec<Route> {
    settings
        .folders
        .iter()
        .filter_map(|f| {
            Some(Route {
                name: f.name.clone(),
                root: f.path.clone(),
                excluded: exclude_set(&settings.excludes_for(f)).ok()?,
                wanted: if f.types.is_empty() {
                    KINDS.iter().map(|k| (*k).to_string()).collect()
                } else {
                    f.types.clone()
                },
            })
        })
        .collect()
}

/// The folders a change to `path` concerns.
fn folders_for<'a>(routes: &'a [Route], path: &'a Path) -> impl Iterator<Item = &'a str> {
    routes
        .iter()
        .filter(|r| r.matches(path))
        .map(|r| r.name.as_str())
}

fn relevant(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) | EventKind::Any
    )
}

fn run(
    dir: &Path,
    opts: &WatchOptions,
    mut notifier: RecommendedWatcher,
    rx: &Receiver<Cmd>,
    overflow: &AtomicBool,
    on_event: &dyn Fn(WatchEvent),
) {
    let mut routes: Vec<Route> = Vec::new();
    let mut watched: Vec<PathBuf> = Vec::new();
    let mut pending: BTreeSet<String> = BTreeSet::new();
    let mut first_change: Option<Instant> = None;
    let mut last_change = Instant::now();

    let mut rewatch = |routes: &mut Vec<Route>, watched: &mut Vec<PathBuf>| {
        for p in watched.drain(..) {
            let _ = notifier.unwatch(&p);
        }
        let settings = Settings::load(dir).unwrap_or_default();
        *routes = self::routes(&settings);
        let mut names = Vec::new();
        for f in &settings.folders {
            if !f.path.is_dir() {
                on_event(WatchEvent::Problem(format!(
                    "{} was not found; it is not being watched",
                    f.name
                )));
                continue;
            }
            match notifier.watch(&f.path, RecursiveMode::Recursive) {
                Ok(()) => {
                    watched.push(f.path.clone());
                    names.push(f.name.clone());
                }
                Err(e) => on_event(WatchEvent::Problem(format!("cannot watch {}: {e}", f.name))),
            }
        }
        on_event(WatchEvent::Watching(names));
    };
    rewatch(&mut routes, &mut watched);

    loop {
        let wait = if pending.is_empty() {
            Duration::from_secs(3600)
        } else {
            let quiet = (last_change + opts.debounce).saturating_duration_since(Instant::now());
            let cap = first_change.map_or(opts.max_wait, |t| {
                (t + opts.max_wait).saturating_duration_since(Instant::now())
            });
            quiet.min(cap)
        };
        let rescan_all = |pending: &mut BTreeSet<String>,
                          routes: &[Route],
                          last: &mut Instant,
                          first: &mut Option<Instant>| {
            pending.extend(routes.iter().map(|r| r.name.clone()));
            *last = Instant::now();
            first.get_or_insert(*last);
        };
        if overflow.swap(false, Ordering::Relaxed) {
            rescan_all(&mut pending, &routes, &mut last_change, &mut first_change);
        }
        match rx.recv_timeout(wait) {
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Cmd::Refresh) => rewatch(&mut routes, &mut watched),
            Ok(Cmd::UpdateAll) => {
                pending.extend(routes.iter().map(|r| r.name.clone()));
                first_change.get_or_insert_with(Instant::now);
                // Right away: pretend the quiet time has passed.
                last_change = Instant::now()
                    .checked_sub(opts.debounce)
                    .unwrap_or_else(Instant::now);
            }
            Ok(Cmd::Fs(Ok(ev))) => {
                if ev.need_rescan() {
                    // The system lost track of changes: every folder may have changed.
                    rescan_all(&mut pending, &routes, &mut last_change, &mut first_change);
                    continue;
                }
                if !relevant(&ev.kind) {
                    continue;
                }
                for p in &ev.paths {
                    // Never react to the index writing itself (it may live under a watched folder).
                    if p.starts_with(dir) || inside_an_index(p) {
                        continue;
                    }
                    for name in folders_for(&routes, p) {
                        pending.insert(name.to_string());
                        last_change = Instant::now();
                        first_change.get_or_insert(last_change);
                    }
                }
                continue;
            }
            Ok(Cmd::Fs(Err(e))) => {
                on_event(WatchEvent::Problem(format!("watching: {e}")));
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if pending.is_empty() {
            continue;
        }
        let now = Instant::now();
        let quiet = now.duration_since(last_change) >= opts.debounce;
        let capped = first_change.is_some_and(|t| now.duration_since(t) >= opts.max_wait);
        if !(quiet || capped) {
            continue;
        }
        let batch: Vec<String> = std::mem::take(&mut pending).into_iter().collect();
        first_change = None;
        let mut busy = Vec::new();
        for name in batch {
            match apply(dir, &opts.update, &name, on_event) {
                Ok(()) => {}
                Err(Error::Busy(_)) => busy.push(name),
                Err(e) => on_event(WatchEvent::Problem(e.to_string())),
            }
        }
        if !busy.is_empty() {
            // Another process is writing the index: try again after another quiet time.
            pending.extend(busy);
            last_change = Instant::now();
            first_change = Some(last_change);
        }
    }
    drop(notifier);
    on_event(WatchEvent::Stopped);
}

fn apply(
    dir: &Path,
    update: &UpdateOptions,
    name: &str,
    on_event: &dyn Fn(WatchEvent),
) -> Result<()> {
    let mut store = IndexStore::open(dir, OpenMode::Existing)?;
    if store.settings.find(name).is_none() {
        return Ok(()); // removed while we waited
    }
    on_event(WatchEvent::Updating(name.to_string()));
    let r: UpdateReport = store.update(update, Some(name), None)?;
    on_event(WatchEvent::Updated {
        folder: name.to_string(),
        added: r.added,
        updated: r.updated,
        removed: r.removed,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::FolderSetting;

    fn route(types: &[&str]) -> Vec<Route> {
        let s = Settings {
            folders: vec![FolderSetting {
                name: "docs".into(),
                path: PathBuf::from("/w/docs"),
                types: types.iter().map(|t| (*t).to_string()).collect(),
                exclude: vec!["Archive".into()],
            }],
            ..Settings::default()
        };
        routes(&s)
    }

    fn hits(r: &[Route], p: &str) -> usize {
        folders_for(r, Path::new(p)).count()
    }

    #[test]
    fn routes_office_files_and_folders_but_not_others() {
        let r = route(&[]);
        assert_eq!(hits(&r, "/w/docs/a.docx"), 1);
        assert_eq!(hits(&r, "/w/docs/sub/b.XLSX"), 1);
        assert_eq!(hits(&r, "/w/docs/sub"), 1);
        assert_eq!(hits(&r, "/w/docs/notes.txt"), 0);
        assert_eq!(hits(&r, "/w/other/a.docx"), 0);
    }

    #[test]
    fn a_folder_with_our_marker_is_an_index() {
        let dir = std::env::temp_dir().join(format!("fetlar-watch-marker-{}", std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let idx = dir.join("idx");
        let _ = std::fs::create_dir_all(&idx);
        let _ = std::fs::write(idx.join(MARKER_FILE), "x");
        assert!(!inside_an_index(&dir.join("a.docx")));
    }

    /// The system says it lost events: every folder is looked at again.
    #[test]
    fn a_rescan_event_updates_every_folder() {
        let root = std::env::temp_dir().join(format!("fetlar-watch-rescan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let docs = root.join("docs");
        let _ = std::fs::create_dir_all(&docs);
        let idx = root.join("idx");
        let Ok(mut store) = IndexStore::open(&idx, OpenMode::Create) else {
            return;
        };
        let _ = store.add_folder(&docs, Some("docs"), &[]);
        drop(store);
        let (tx, rx) = mpsc::sync_channel(8);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let Ok(notifier) = RecommendedWatcher::new(|_| {}, Config::default()) else {
            return;
        };
        let overflow = AtomicBool::new(false);
        let opts = WatchOptions {
            debounce: Duration::from_millis(50),
            ..WatchOptions::default()
        };
        let idx2 = idx.clone();
        let t = std::thread::spawn(move || {
            run(&idx2, &opts, notifier, &rx, &overflow, &|e| {
                if let Ok(mut l) = log.lock() {
                    l.push(e);
                }
            });
        });
        let ev = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        let _ = tx.send(Cmd::Fs(Ok(ev)));
        std::thread::sleep(Duration::from_millis(1500));
        let _ = tx.send(Cmd::Stop);
        let _ = t.join();
        let updated = seen
            .lock()
            .map(|l| l.iter().any(|e| matches!(e, WatchEvent::Updated { .. })))
            .unwrap_or(false);
        let _ = std::fs::remove_dir_all(&root);
        assert!(updated, "a rescan must update the folder");
    }

    #[test]
    fn respects_excludes_and_types() {
        let r = route(&["xlsx"]);
        assert_eq!(hits(&r, "/w/docs/a.docx"), 0);
        assert_eq!(hits(&r, "/w/docs/a.xlsx"), 1);
        assert_eq!(hits(&r, "/w/docs/Archive/a.xlsx"), 0);
        assert_eq!(hits(&r, "/w/docs/~$a.xlsx"), 0);
        assert_eq!(hits(&r, "/w/docs/.git/x"), 0);
    }
}
