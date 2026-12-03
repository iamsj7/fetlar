//! The index on disk: a Tantivy index (one document per location in a file), the settings file and the
//! catalog. [`IndexStore::update`] is the one entry point that brings the index up to date with the folders;
//! a file watcher or a scheduler calls it too.

use crate::analyzer::{FetlarTokenizer, ANALYZER, ANALYZER_EXACT};
use crate::catalog::{Catalog, FileEntry, Skip, SkipReason, CATALOG_FILE, FORMAT_VERSION};
use crate::error::{io, Error, Result};
use crate::extract::{self, kind_of_extension, KINDS};
use crate::location;
use crate::settings::{FolderSetting, Settings};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tantivy::collector::TopDocs;
use tantivy::query::TermQuery;
use tantivy::schema::Value;
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, FAST, STORED, STRING,
};
use tantivy::{Index, IndexWriter, Searcher, TantivyDocument, Term};

/// The default of [`UpdateOptions::max_inflight_bytes`].
pub const DEFAULT_INFLIGHT_BYTES: u64 = 512 << 20;

/// The Tantivy files live here, inside the index folder.
pub(crate) const DATA_DIR: &str = "fetlar-tantivy";

#[derive(Clone, Copy)]
pub(crate) struct Fields {
    pub path: Field,
    pub folder: Field,
    pub kind: Field,
    pub mtime: Field,
    pub size: Field,
    pub fingerprint: Field,
    pub location: Field,
    pub ordinal: Field,
    pub text: Field,
    /// The same text without stemming (folded spelling only); indexed, not stored.
    pub text_exact: Field,
    pub location_exact: Field,
    /// Spreadsheets: the addresses of the cells of the text (see [`extract::CELLS_HELP`]); stored only.
    pub cells: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let analyzed = |name: &str, stored: bool| {
        let o = TextOptions::default().set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(name)
                .set_index_option(IndexRecordOption::WithFreqsAndPositions),
        );
        if stored {
            o.set_stored()
        } else {
            o
        }
    };
    let f = Fields {
        path: b.add_text_field("path", STRING | STORED),
        folder: b.add_text_field("folder", STRING | STORED),
        kind: b.add_text_field("kind", STRING | STORED),
        mtime: b.add_i64_field("mtime", STORED),
        size: b.add_u64_field("size", STORED),
        fingerprint: b.add_text_field("fingerprint", STORED),
        location: b.add_text_field("location", analyzed(ANALYZER, true)),
        location_exact: b.add_text_field("location_exact", analyzed(ANALYZER_EXACT, false)),
        ordinal: b.add_u64_field("ordinal", STORED | FAST),
        text: b.add_text_field("text", analyzed(ANALYZER, true)),
        text_exact: b.add_text_field("text_exact", analyzed(ANALYZER_EXACT, false)),
        cells: b.add_text_field("cells", STORED),
    };
    (b.build(), f)
}

pub(crate) fn register_analyzer(index: &Index) {
    index.tokenizers().register(
        ANALYZER,
        tantivy::tokenizer::TextAnalyzer::from(FetlarTokenizer::new(true)),
    );
    index.tokenizers().register(
        ANALYZER_EXACT,
        tantivy::tokenizer::TextAnalyzer::from(FetlarTokenizer::new(false)),
    );
}

/// Open the Tantivy index in `dir` (the index folder). `None` when there is none.
pub(crate) fn open_tantivy(dir: &Path) -> Result<Option<(Index, Fields)>> {
    if !location::is_ours(dir) {
        return Ok(None);
    }
    let data = dir.join(DATA_DIR);
    if !data.join("meta.json").is_file() {
        return Ok(None);
    }
    if made_by_newer(dir) {
        return Err(Error::Index(newer_message(dir)));
    }
    if location::marker_version(dir).is_some_and(|v| v != FORMAT_VERSION) {
        return Err(Error::Index(format!(
            "the index was made by another version of Fetlar; run `fetlar index rebuild` ({})",
            dir.display()
        )));
    }
    let index = Index::open_in_dir(&data)?;
    register_analyzer(&index);
    let (_, fields) = build_schema();
    Ok(Some((index, fields)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Create the index if there is none.
    Create,
    /// Fail with [`Error::NoIndex`] if there is none.
    Existing,
    /// Throw away the index and the catalog (not the settings) and start empty.
    Fresh,
}

pub struct IndexStore {
    dir: PathBuf,
    index: Index,
    fields: Fields,
    pub settings: Settings,
    pub catalog: Catalog,
}

/// What an update reads and how long it may spend on one file.
#[derive(Clone, Debug)]
pub struct UpdateOptions {
    /// Files larger than this are skipped (default 200 MB).
    pub max_file_bytes: u64,
    /// Reading one file may take this long (default 120 s).
    pub timeout: Duration,
    /// Threads reading files; 0 uses every core.
    pub threads: usize,
    /// Index hidden sheets, slides, rows and text too (default false).
    pub hidden: bool,
    /// Stack of each reading thread; deeply nested documents recurse (default 128 MB).
    pub stack_bytes: usize,
    /// Memory that the files read at once may take together, by an estimate of each file's peak (default
    /// 512 MB; see [`estimated_peak`]). The biggest files that fit start first and smaller ones fill the
    /// rest; a file whose estimate is bigger than the whole budget runs alone.
    pub max_inflight_bytes: u64,
    /// Stop starting new files at this time: what was read is kept (committed and catalogued), and the
    /// files left are read by the next update. `None` (the default) reads everything.
    pub stop_at: Option<Instant>,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        UpdateOptions {
            max_file_bytes: 200 << 20,
            timeout: Duration::from_secs(120),
            threads: 0,
            hidden: false,
            stack_bytes: 128 << 20,
            max_inflight_bytes: DEFAULT_INFLIGHT_BYTES,
            stop_at: None,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What an update did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UpdateReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    /// Files left out in this run (in addition to the ones that were already skipped).
    pub skipped: usize,
    /// Folders that could not be found    /// Files not started because `stop_at` came first; the next update reads them.
    #[serde(skip_serializing_if = "is_zero")]
    pub deferred: usize,
    /// Folders that could not be found (an unplugged drive): their files stay in the index.
    pub missing_folders: Vec<String>,
    /// Folders or files that could not be listed.
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderStatus {
    pub name: String,
    pub path: PathBuf,
    pub types: Vec<String>,
    pub exists: bool,
    pub files: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub index_dir: PathBuf,
    pub folders: Vec<FolderStatus>,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub locations: u64,
    /// Seconds since the Unix epoch.
    pub last_update: Option<i64>,
    pub size_bytes: u64,
    pub excludes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedFile {
    pub path: String,
    pub folder: String,
    pub kind: String,
    pub reason: SkipReason,
    pub detail: String,
}

/// A file found in a folder.
struct Candidate {
    key: String,
    path: PathBuf,
    folder: String,
    kind: &'static str,
    size: u64,
    mtime_ms: i64,
}

enum Outcome {
    Added(FileEntry),
    Updated(FileEntry),
    /// Touched but the same content: only the times are renewed.
    Refreshed(FileEntry),
    Skipped(FileEntry),
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Normalize a user's list of kinds (`docx,XLSX`); an unknown kind is an error.
pub fn parse_types(types: &[String]) -> Result<Vec<String>> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    for t in types.iter().flat_map(|s| s.split(',')) {
        let t = t.trim().trim_start_matches('.').to_ascii_lowercase();
        if t.is_empty() {
            continue;
        }
        // Names of the Office macro and template variants map to their kind.
        let kind = kind_of_extension(&t).ok_or_else(|| {
            Error::Usage(format!(
                "unknown file type `{t}`; use any of: {}",
                KINDS.join(", ")
            ))
        })?;
        out.insert(kind.to_string());
    }
    Ok(out.into_iter().collect())
}

pub(crate) fn exclude_set(patterns: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let g = GlobBuilder::new(p)
            .literal_separator(true)
            .build()
            .map_err(|e| Error::Usage(format!("bad exclude pattern `{p}`: {e}")))?;
        b.add(g);
    }
    b.build()
        .map_err(|e| Error::Usage(format!("bad exclude patterns: {e}")))
}

/// Whether `dir` is an index of ours made by an OLDER version of the format: opening it to write rebuilds
/// it (the folder list stays), and searching it is refused until then. One made by a newer Fetlar is never
/// rebuilt (see [`made_by_newer`]).
pub fn needs_rebuild(dir: &Path) -> bool {
    location::is_ours(dir)
        && (location::marker_version(dir).is_some_and(|v| v < FORMAT_VERSION)
            || crate::catalog::stored_version(dir).is_some_and(|v| v < FORMAT_VERSION))
}

/// Whether `dir` is an index of ours made by a NEWER Fetlar (a newer format): it is left exactly as it is
/// and every use of it says so, so an older Fetlar cannot wipe what a newer one built.
pub fn made_by_newer(dir: &Path) -> bool {
    location::is_ours(dir)
        && (location::marker_version(dir).is_some_and(|v| v > FORMAT_VERSION)
            || crate::catalog::stored_version(dir).is_some_and(|v| v > FORMAT_VERSION))
}

/// What is said of an index made by a newer Fetlar.
pub(crate) fn newer_message(dir: &Path) -> String {
    format!(
        "this index was made by a newer Fetlar; update Fetlar to use it, or choose another index folder. It has not been changed ({})",
        dir.display()
    )
}

impl IndexStore {
    pub fn open(dir: &Path, mode: OpenMode) -> Result<IndexStore> {
        let ours = location::is_ours(dir);
        if made_by_newer(dir) {
            return Err(Error::Index(newer_message(dir)));
        }
        if mode == OpenMode::Existing && !ours {
            return Err(Error::NoIndex(format!(
                "there is no search index yet ({}); add a folder with `fetlar index add <folder>`",
                dir.display()
            )));
        }
        if !ours {
            // Only a new or empty folder becomes an index. Anything else may be someone's documents: it is
            // neither changed nor deleted from.
            location::check_claimable(dir)?;
            location::create_private(dir)?;
            location::restrict(dir)?;
            location::write_marker(dir)?;
        } else {
            location::restrict(dir)?;
        }
        // An index of ours made by another format version is rebuilt when it is opened to be written to;
        // otherwise it is refused with the way out. Only our own folder (it has the marker) is touched.
        let stale = ours && needs_rebuild(dir);
        let mode = if stale && mode == OpenMode::Create {
            OpenMode::Fresh
        } else {
            mode
        };
        if mode == OpenMode::Fresh {
            if ours {
                location::write_marker(dir)?;
            }
            let data = dir.join(DATA_DIR);
            if data.exists() {
                std::fs::remove_dir_all(&data).map_err(|e| io(data.display(), &e))?;
            }
            let cat = dir.join(CATALOG_FILE);
            if cat.exists() {
                std::fs::remove_file(&cat).map_err(|e| io(cat.display(), &e))?;
            }
        }
        let settings = Settings::load(dir)?;
        let catalog = Catalog::load(dir)?;
        let (index, fields) = match open_tantivy(dir)? {
            Some(x) => x,
            None => {
                let data = dir.join(DATA_DIR);
                location::create_private(&data)?;
                let (schema, fields) = build_schema();
                let index = Index::create_in_dir(&data, schema)?;
                register_analyzer(&index);
                (index, fields)
            }
        };
        Ok(IndexStore {
            dir: dir.to_path_buf(),
            index,
            fields,
            settings,
            catalog,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn save_settings(&self) -> Result<()> {
        self.settings.save(&self.dir)
    }

    /// Register a folder (it is indexed by the next update). The name defaults to the folder's name.
    pub fn add_folder(
        &mut self,
        folder: &Path,
        name: Option<&str>,
        types: &[String],
    ) -> Result<FolderSetting> {
        let path = std::fs::canonicalize(folder).map_err(|e| io(folder.display(), &e))?;
        if !path.is_dir() {
            return Err(Error::Usage(format!("{} is not a folder", path.display())));
        }
        let types = parse_types(types)?;
        let name = match name {
            Some(n) if !n.trim().is_empty() => n.trim().to_string(),
            _ => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "folder".into()),
        };
        if let Some(existing) = self.settings.folders.iter_mut().find(|f| f.path == path) {
            // Adding a folder again only changes its types; its name stays (the index refers to it).
            existing.types = types;
            let f = existing.clone();
            self.save_settings()?;
            return Ok(f);
        }
        if self.settings.folders_has_name(&name) {
            return Err(Error::Usage(format!(
                "a folder named `{name}` is already indexed; choose another with --name"
            )));
        }
        let f = FolderSetting {
            name,
            path,
            types,
            exclude: Vec::new(),
        };
        self.settings.folders.push(f.clone());
        self.save_settings()?;
        Ok(f)
    }

    /// Stop indexing a folder (by name or path) and drop its files from the index.
    pub fn remove_folder(&mut self, name_or_path: &str) -> Result<String> {
        let f = self
            .settings
            .find(name_or_path)
            .cloned()
            .ok_or_else(|| Error::Usage(format!("no indexed folder `{name_or_path}`")))?;
        self.forget(Some(&f.name))?;
        self.settings.folders.retain(|x| x.name != f.name);
        self.save_settings()?;
        Ok(f.name)
    }

    /// Delete the index entries of one folder (by name or path), or of everything. Folder settings stay.
    pub fn forget(&mut self, folder: Option<&str>) -> Result<usize> {
        let mut writer = self.writer(1)?;
        let n;
        match folder {
            Some(f) => {
                let name = self
                    .settings
                    .find(f)
                    .map(|x| x.name.clone())
                    .unwrap_or_else(|| f.to_string());
                writer.delete_term(Term::from_field_text(self.fields.folder, &name));
                let before = self.catalog.files.len();
                self.catalog.files.retain(|_, e| e.folder != name);
                n = before - self.catalog.files.len();
            }
            None => {
                writer.delete_all_documents()?;
                n = self.catalog.files.len();
                self.catalog.files.clear();
                self.catalog.last_update = None;
            }
        }
        writer.commit()?;
        writer.wait_merging_threads()?;
        self.catalog.save(&self.dir)?;
        Ok(n)
    }

    /// Start from nothing and read every file again.
    pub fn rebuild(
        dir: &Path,
        opts: &UpdateOptions,
        progress: Option<&(dyn Fn(usize, usize) + Sync)>,
    ) -> Result<(IndexStore, UpdateReport)> {
        let mut store = IndexStore::open(dir, OpenMode::Fresh)?;
        let report = store.update(opts, None, progress)?;
        Ok((store, report))
    }

    fn writer(&self, producers: usize) -> Result<IndexWriter> {
        let threads = producers.clamp(1, 4);
        Ok(self
            .index
            .writer_with_num_threads(threads, threads * (48 << 20))?)
    }

    /// Bring the index up to date with the folders: read new and changed files, drop deleted, moved and
    /// newly excluded ones. Only one update runs at a time ([`Error::Busy`] otherwise). `only` limits it to
    /// one folder (by name). A watcher calls this too.
    pub fn update(
        &mut self,
        opts: &UpdateOptions,
        only: Option<&str>,
        progress: Option<&(dyn Fn(usize, usize) + Sync)>,
    ) -> Result<UpdateReport> {
        let t0 = Instant::now();
        let mut report = UpdateReport::default();
        let only = match only {
            Some(o) => Some(
                self.settings
                    .find(o)
                    .map(|f| f.name.clone())
                    .ok_or_else(|| Error::Usage(format!("no indexed folder `{o}`")))?,
            ),
            None => None,
        };
        let mut writer = self.writer(if opts.threads == 0 { 4 } else { opts.threads })?;

        // 1. What is on disk.
        let mut found: Vec<Candidate> = Vec::new();
        let mut walked: HashSet<String> = HashSet::new();
        let mut seen: HashSet<String> = HashSet::new();
        for folder in &self.settings.folders {
            if only.as_deref().is_some_and(|o| o != folder.name) {
                continue;
            }
            if !folder.path.is_dir() {
                report.missing_folders.push(folder.name.clone());
                continue;
            }
            walked.insert(folder.name.clone());
            let patterns = self.settings.excludes_for(folder);
            walk(
                folder,
                &patterns,
                &mut seen,
                &mut found,
                &mut report.warnings,
            )?;
        }

        // 2. Gone from disk, excluded, or in a folder that is no longer configured.
        let configured: HashSet<&str> = self
            .settings
            .folders
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        let found_keys: HashSet<&str> = found.iter().map(|c| c.key.as_str()).collect();
        let gone: Vec<String> = self
            .catalog
            .files
            .iter()
            .filter(|(k, e)| {
                let orphan = only.is_none() && !configured.contains(e.folder.as_str());
                (orphan || walked.contains(&e.folder)) && !found_keys.contains(String::as_str(k))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in &gone {
            writer.delete_term(Term::from_field_text(self.fields.path, key));
            self.catalog.files.remove(key);
        }
        report.removed = gone.len();

        // 3. Changed or new.
        let mut work: Vec<&Candidate> = Vec::new();
        for c in &found {
            let same = self.catalog.files.get(&c.key).is_some_and(|e| {
                e.mtime_ms == c.mtime_ms
                    && e.size == c.size
                    && e.folder == c.folder
                    && e.hidden == opts.hidden
                    && e.skipped.as_ref().is_none_or(|s| match s.reason {
                        SkipReason::Unreadable => false,
                        // Retried once the limit allows it.
                        SkipReason::TooLarge => c.size > opts.max_file_bytes,
                        SkipReason::TimedOut => opts.timeout.as_secs() <= e.timeout_secs,
                        _ => true,
                    })
            });
            if same {
                report.unchanged += 1;
            } else {
                work.push(c);
            }
        }

        // 4. Read them, several at a time.
        let total = work.len();
        let done = AtomicUsize::new(0);
        let fields = self.fields;
        let known: HashMap<&str, &FileEntry> = work
            .iter()
            .filter_map(|c| self.catalog.files.get(&c.key).map(|e| (c.key.as_str(), e)))
            .collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(opts.threads)
            .stack_size(opts.stack_bytes)
            .build()
            .map_err(|e| Error::Io(format!("cannot start threads: {e}")))?;
        let failure: Mutex<Option<Error>> = Mutex::new(None);
        let deferred = AtomicUsize::new(0);
        let reader = self.index.reader()?;
        let searcher = reader.searcher();
        let ctx = Ctx {
            writer: &writer,
            searcher: &searcher,
            f: &fields,
            opts,
        };
        let queue = Queue::new(&work, opts.max_inflight_bytes, &pool);
        let results: Mutex<Vec<(String, Outcome)>> = Mutex::new(Vec::with_capacity(total));
        let workers = pool.current_num_threads().max(1);
        pool.scope(|s| {
            for _ in 0..workers {
                s.spawn(|_| {
                    while let Some(job) = queue.next() {
                        let c = job.c;
                        if opts.stop_at.is_some_and(|t| Instant::now() >= t) {
                            deferred.fetch_add(1 + queue.drain(), Ordering::Relaxed);
                            continue;
                        }
                        let old = known.get(c.key.as_str()).copied();
                        let r = process(c, old, &ctx);
                        drop(job);
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(p) = progress {
                            p(n, total);
                        }
                        match r {
                            Ok(o) => results
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push((c.key.clone(), o)),
                            Err(e) => {
                                let mut f = failure.lock().unwrap_or_else(|p| p.into_inner());
                                f.get_or_insert(e);
                            }
                        }
                    }
                });
            }
        });
        let results = results.into_inner().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = failure.into_inner().unwrap_or_else(|p| p.into_inner()) {
            return Err(e);
        }
        report.deferred = deferred.load(Ordering::Relaxed);
        for (key, outcome) in results {
            let entry = match outcome {
                Outcome::Added(e) => {
                    report.added += 1;
                    e
                }
                Outcome::Updated(e) => {
                    report.updated += 1;
                    e
                }
                Outcome::Refreshed(e) => {
                    report.unchanged += 1;
                    e
                }
                Outcome::Skipped(e) => {
                    report.skipped += 1;
                    e
                }
            };
            self.catalog.files.insert(key, entry);
        }

        // 5. Make it durable: the index first, then the catalog that describes it.
        writer.commit()?;
        if only.is_none() || report.added + report.updated + report.removed > 0 {
            self.catalog.last_update = Some(now_secs());
        }
        self.catalog.version = FORMAT_VERSION;
        self.catalog.save(&self.dir)?;
        // Merging only tidies segments; a crash here loses nothing.
        writer.wait_merging_threads()?;
        report.elapsed_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(report)
    }

    pub fn status(&self) -> Status {
        let folders = self
            .settings
            .folders
            .iter()
            .map(|f| {
                let (mut files, mut skipped) = (0, 0);
                for e in self.catalog.files.values().filter(|e| e.folder == f.name) {
                    if e.skipped.is_some() {
                        skipped += 1;
                    } else {
                        files += 1;
                    }
                }
                FolderStatus {
                    name: f.name.clone(),
                    path: f.path.clone(),
                    types: f.types.clone(),
                    exists: f.path.is_dir(),
                    files,
                    skipped,
                }
            })
            .collect();
        Status {
            index_dir: self.dir.clone(),
            folders,
            files_indexed: self.catalog.indexed().count(),
            files_skipped: self.catalog.skipped().count(),
            locations: self
                .catalog
                .indexed()
                .map(|(_, e)| u64::from(e.locations))
                .sum(),
            last_update: self.catalog.last_update,
            size_bytes: dir_size(&self.dir),
            excludes: crate::settings::DEFAULT_EXCLUDES
                .iter()
                .map(|s| s.to_string())
                .chain(self.settings.exclude.iter().cloned())
                .collect(),
        }
    }

    pub fn skipped(&self) -> Vec<SkippedFile> {
        self.catalog
            .skipped()
            .filter_map(|(path, e)| {
                e.skipped.as_ref().map(|s| SkippedFile {
                    path: path.clone(),
                    folder: e.folder.clone(),
                    kind: e.kind.clone(),
                    reason: s.reason,
                    detail: s.detail.clone(),
                })
            })
            .collect()
    }

    pub(crate) fn index(&self) -> (&Index, Fields) {
        (&self.index, self.fields)
    }
}

impl Settings {
    fn folders_has_name(&self, name: &str) -> bool {
        self.folders.iter().any(|f| f.name == name)
    }
}

fn dir_size(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(std::result::Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .sum()
}

/// List a folder's files that should be indexed.
fn walk(
    folder: &FolderSetting,
    patterns: &[String],
    seen: &mut HashSet<String>,
    out: &mut Vec<Candidate>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let set = exclude_set(patterns)?;
    let wanted: Vec<&str> = if folder.types.is_empty() {
        KINDS.to_vec()
    } else {
        folder.types.iter().map(String::as_str).collect()
    };
    let root = &folder.path;
    let excluded = |p: &Path| -> bool {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
        let rel = p
            .strip_prefix(root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"));
        name.as_deref().is_some_and(|n| set.is_match(n))
            || rel.as_deref().is_some_and(|r| set.is_match(r))
    };
    let walker = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !excluded(e.path()));
    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                if warnings.len() < 20 {
                    warnings.push(e.to_string());
                }
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(kind) = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(kind_of_extension)
        else {
            continue;
        };
        if !wanted.contains(&kind) {
            continue;
        }
        let Some(key) = path.to_str().map(str::to_string) else {
            continue;
        };
        if !seen.insert(key.clone()) {
            // Reached through another folder that was added first.
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        out.push(Candidate {
            key,
            path: path.to_path_buf(),
            folder: folder.name.clone(),
            kind,
            size: meta.len(),
            mtime_ms: mtime_ms(&meta),
        });
    }
    Ok(())
}

fn skipped_entry(
    c: &Candidate,
    opts: &UpdateOptions,
    fingerprint: String,
    reason: SkipReason,
    detail: String,
) -> FileEntry {
    FileEntry {
        folder: c.folder.clone(),
        kind: c.kind.to_string(),
        size: c.size,
        mtime_ms: c.mtime_ms,
        fingerprint,
        locations: 0,
        skipped: Some(Skip { reason, detail }),
        hidden: opts.hidden,
        max_bytes: opts.max_file_bytes,
        timeout_secs: opts.timeout.as_secs(),
    }
}

/// A file's peak memory while it is indexed, estimated from its kind and size (for an Office file, the sizes of
/// its XML parts as its zip directory gives them, without reading it). Measured on large workbooks, documents
/// and decks: a workbook is read and indexed a sheet at a time, so its biggest sheet counts most, then its
/// text; a Word body is held whole while it is read; slides are small.
pub fn estimated_peak(path: &Path, kind: &str, size: u64) -> u64 {
    const BASE: u64 = 16 << 20;
    let whole = BASE.saturating_add(size.saturating_mul(4));
    let Some((xml, largest)) = matches!(kind, "xlsx" | "docx" | "pptx")
        .then(|| fetlar::unpacked_xml_sizes(path))
        .flatten()
    else {
        return whole;
    };
    let est = match kind {
        "xlsx" => largest.saturating_mul(6).saturating_add(xml / 2),
        "docx" => largest.saturating_mul(3).saturating_add(xml / 2),
        _ => xml.saturating_add(largest.saturating_mul(2)),
    };
    // The file's own bytes are held while it is read.
    BASE.saturating_add(size).saturating_add(est)
}

/// The files to read, handed out to the reading threads by their estimated peak memory: the biggest file that
/// fits in what is left of the budget goes first, so big files start early and small ones fill the gaps.
struct Queue<'w> {
    work: &'w [&'w Candidate],
    /// Each file's estimate, capped at the whole budget.
    est: Vec<u64>,
    total: u64,
    state: Mutex<QueueState>,
    freed: Condvar,
}

struct QueueState {
    /// Indexes into `work` not started yet, biggest estimate first.
    pending: std::collections::VecDeque<usize>,
    used: u64,
}

/// A file being read; its share of the budget is given back when it is dropped.
struct Job<'q, 'w> {
    c: &'w Candidate,
    queue: &'q Queue<'w>,
    charge: u64,
}

impl Drop for Job<'_, '_> {
    fn drop(&mut self) {
        let mut st = self.queue.lock();
        st.used = st.used.saturating_sub(self.charge);
        self.queue.freed.notify_all();
    }
}

impl<'w> Queue<'w> {
    fn new(work: &'w [&'w Candidate], total: u64, pool: &rayon::ThreadPool) -> Queue<'w> {
        let total = total.max(1);
        let est: Vec<u64> = pool.install(|| {
            work.par_iter()
                .map(|c| estimated_peak(&c.path, c.kind, c.size).min(total))
                .collect()
        });
        let mut order: Vec<usize> = (0..work.len()).collect();
        order.sort_by_key(|&i| {
            (
                std::cmp::Reverse(est.get(i).copied().unwrap_or(0)),
                std::cmp::Reverse(work.get(i).map_or(0, |c| c.size)),
            )
        });
        Queue {
            work,
            est,
            total,
            state: Mutex::new(QueueState {
                pending: order.into(),
                used: 0,
            }),
            freed: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The next file to read, waiting until one fits; `None` when every file has been handed out. A file whose
    /// estimate is the whole budget waits until nothing else runs, and nothing new starts before it.
    fn next(&self) -> Option<Job<'_, 'w>> {
        let mut st = self.lock();
        loop {
            let &head = st.pending.front()?;
            let est = |i: usize| self.est.get(i).copied().unwrap_or(0);
            let pick = if est(head) >= self.total {
                (st.used == 0).then_some(0)
            } else {
                let room = self.total - st.used.min(self.total);
                st.pending.iter().position(|&i| est(i) <= room)
            };
            if let Some(at) = pick {
                let i = st.pending.remove(at)?;
                let charge = est(i);
                st.used = st.used.saturating_add(charge);
                let c = self.work.get(i)?;
                return Some(Job {
                    c,
                    queue: self,
                    charge,
                });
            }
            st = self.freed.wait(st).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// Hand out nothing more (the run is out of time): how many files were still waiting.
    fn drain(&self) -> usize {
        let mut st = self.lock();
        let n = st.pending.len();
        st.pending.clear();
        self.freed.notify_all();
        n
    }
}

/// What every file read shares.
struct Ctx<'a> {
    writer: &'a IndexWriter,
    searcher: &'a Searcher,
    f: &'a Fields,
    opts: &'a UpdateOptions,
}

/// Map a reader error to the reason shown in the skipped list.
pub(crate) fn classify(e: &fetlar::Error) -> (SkipReason, String) {
    let msg = e.to_string();
    let lower = msg.to_ascii_lowercase();
    let reason = match e {
        fetlar::Error::TooLarge(_) => SkipReason::TooLarge,
        fetlar::Error::Timeout(_) => SkipReason::TimedOut,
        fetlar::Error::Io { .. } => SkipReason::Unreadable,
        _ if lower.contains("password") || lower.contains("encrypted") => {
            SkipReason::PasswordProtected
        }
        _ if lower.contains("not supported yet") || lower.contains("not a supported office") => {
            SkipReason::Unsupported
        }
        _ => SkipReason::Damaged,
    };
    (reason, msg)
}

/// Whether the bytes could be an Office package at all (a zip, possibly behind junk, or an OLE container).
fn looks_like_office(data: &[u8]) -> bool {
    data.starts_with(b"PK")
        || data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
        || data
            .get(..data.len().min(1 << 16))
            .is_some_and(|head| head.windows(4).any(|w| w == b"PK\x03\x04"))
}

fn add_docs(
    writer: &IndexWriter,
    f: &Fields,
    c: &Candidate,
    fingerprint: &str,
    locations: impl Iterator<Item = (String, String, Option<String>)>,
) -> Result<u32> {
    let mut n = 0u32;
    for (i, (label, text, cells)) in locations.enumerate() {
        let mut d = TantivyDocument::new();
        d.add_text(f.path, &c.key);
        d.add_text(f.folder, &c.folder);
        d.add_text(f.kind, c.kind);
        d.add_i64(f.mtime, c.mtime_ms);
        d.add_u64(f.size, c.size);
        d.add_text(f.fingerprint, fingerprint);
        d.add_text(f.location, &label);
        d.add_text(f.location_exact, &label);
        d.add_u64(f.ordinal, i as u64);
        d.add_text(f.text, &text);
        d.add_text(f.text_exact, &text);
        if let Some(c) = &cells {
            d.add_text(f.cells, c);
        }
        writer.add_document(d)?;
        n += 1;
    }
    Ok(n)
}

/// The content has not changed, only the file's time: store the new time with the same text, without
/// reading the file again. `false` when the stored documents are not all there (then it is read again).
fn renew_times(c: &Candidate, old: &FileEntry, ctx: &Ctx<'_>) -> Result<bool> {
    let f = ctx.f;
    let want = old.locations as usize;
    if want == 0 {
        return Ok(true);
    }
    let q = TermQuery::new(
        Term::from_field_text(f.path, &c.key),
        IndexRecordOption::Basic,
    );
    let top = ctx
        .searcher
        .search(&q, &TopDocs::with_limit(want).order_by_score())?;
    let mut parts: Vec<(u64, String, String, Option<String>)> = Vec::with_capacity(want);
    for (_, addr) in top {
        let doc: TantivyDocument = ctx.searcher.doc(addr)?;
        let s = |field| {
            doc.get_first(field)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        let (Some(label), Some(text)) = (s(f.location), s(f.text)) else {
            return Ok(false);
        };
        let ord = doc
            .get_first(f.ordinal)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        parts.push((ord, label, text, s(f.cells)));
    }
    if parts.len() != want {
        return Ok(false);
    }
    parts.sort_by_key(|p| p.0);
    ctx.writer
        .delete_term(Term::from_field_text(f.path, &c.key));
    add_docs(
        ctx.writer,
        f,
        c,
        &old.fingerprint,
        parts.into_iter().map(|(_, l, t, c)| (l, t, c)),
    )?;
    Ok(true)
}

/// The share of a file's time limit the cell addresses of a workbook get, on top of the text's own limit.
fn cells_budget(timeout: std::time::Duration) -> std::time::Duration {
    timeout / 2
}

/// Read one file and replace its documents in the index. The old documents are always deleted first, so a
/// run that was interrupted before the catalog was saved leaves no duplicates behind.
fn process(c: &Candidate, old: Option<&FileEntry>, ctx: &Ctx<'_>) -> Result<Outcome> {
    let (writer, f, opts) = (ctx.writer, ctx.f, ctx.opts);
    let drop_old = || {
        writer.delete_term(Term::from_field_text(f.path, &c.key));
    };
    let skip = |fp: String, reason: SkipReason, detail: String| {
        drop_old();
        Ok(Outcome::Skipped(skipped_entry(c, opts, fp, reason, detail)))
    };
    match c.kind {
        "doc" => {
            return skip(
                String::new(),
                SkipReason::Unsupported,
                "Word 97-2003 (.doc) files are not supported yet; save as .docx".into(),
            )
        }
        "ppt" => {
            return skip(
                String::new(),
                SkipReason::Unsupported,
                "PowerPoint 97-2003 (.ppt) files are not supported yet; save as .pptx".into(),
            )
        }
        _ => {}
    }
    if c.size > opts.max_file_bytes {
        return skip(
            String::new(),
            SkipReason::TooLarge,
            format!(
                "{} MB; the limit is {} MB",
                c.size >> 20,
                opts.max_file_bytes >> 20
            ),
        );
    }
    let data = match std::fs::read(&c.path) {
        Ok(d) => d,
        Err(e) => return skip(String::new(), SkipReason::Unreadable, e.to_string()),
    };
    let fingerprint = blake3::hash(&data).to_hex().to_string();
    if let Some(o) = old
        .filter(|o| o.skipped.is_none() && o.fingerprint == fingerprint && o.hidden == opts.hidden)
    {
        if renew_times(c, o, ctx)? {
            return Ok(Outcome::Refreshed(FileEntry {
                mtime_ms: c.mtime_ms,
                size: c.size,
                folder: c.folder.clone(),
                ..o.clone()
            }));
        }
    }
    let office = matches!(c.kind, "docx" | "xlsx" | "xls" | "pptx");
    if office && !looks_like_office(&data) {
        return skip(
            fingerprint,
            SkipReason::Damaged,
            "Not an Office document (it is not a zip package)".into(),
        );
    }
    let ropts = fetlar::Options {
        hidden: opts.hidden,
        parallel: false,
        deadline: Some(Instant::now() + opts.timeout),
        ..fetlar::Options::default()
    };
    let for_cells = matches!(c.kind, "xlsx" | "xls").then(|| data.clone());
    let format = fetlar::InputFormat::from_path(&c.path);
    // A workbook is cut into its locations a sheet at a time while it is read, so that the whole document,
    // its cells and its locations are never in memory together.
    let mut data = Some(data);
    let mut streamed = None;
    if c.kind == "xlsx" {
        match extract::workbook_locations(
            data.take().unwrap_or_default(),
            &ropts,
            cells_budget(opts.timeout),
        ) {
            Ok(l) => streamed = l,
            Err(e) => {
                let (reason, detail) = classify(&e);
                return skip(fingerprint, reason, detail);
            }
        }
    }
    let locations = match streamed {
        Some(l) => l,
        None => {
            // Read whole: the workbook's cell addresses come from the same pass as its text. Where that pass
            // cannot say what the addresses would be (a hidden sheet left out, the cell limit near), they are
            // read the long way, with a share of the time limit of their own, so that this can never make a
            // workbook that reads in time a skipped one; a failure there only means no addresses.
            let data = match data.take() {
                Some(d) => d,
                None => for_cells.clone().unwrap_or_default(),
            };
            let (read, mut sheets) = if c.kind == "xlsx" {
                match fetlar::cells::read_with_cells(data, format, &ropts) {
                    Ok((d, s)) => (Ok(d), s),
                    Err(e) => (Err(e), None),
                }
            } else {
                let r = match format {
                    Some(fmt) => fetlar::read_bytes_as(data, fmt, &ropts),
                    None => fetlar::read_bytes(data, &ropts),
                };
                (r, None)
            };
            let cells_deadline = Instant::now() + cells_budget(opts.timeout);
            if sheets.is_none() && read.is_ok() {
                sheets = for_cells.and_then(|d| {
                    let o = fetlar::Options {
                        deadline: Some(cells_deadline),
                        ..ropts
                    };
                    fetlar::cells::read_cells(d, &o).ok()
                });
            }
            let doc = match read {
                Ok(d) => d,
                Err(e) => {
                    let (reason, detail) = classify(&e);
                    return skip(fingerprint, reason, detail);
                }
            };
            extract::locations_with_cells(&doc, sheets.as_deref(), Some(cells_deadline))
        }
    };
    drop_old();
    let n = add_docs(
        writer,
        f,
        c,
        &fingerprint,
        locations.into_iter().map(|l| (l.label, l.text, l.cells)),
    )?;
    let entry = FileEntry {
        folder: c.folder.clone(),
        kind: c.kind.to_string(),
        size: c.size,
        mtime_ms: c.mtime_ms,
        fingerprint,
        locations: n,
        skipped: None,
        hidden: opts.hidden,
        max_bytes: opts.max_file_bytes,
        timeout_secs: opts.timeout.as_secs(),
    };
    Ok(if old.is_some() {
        Outcome::Updated(entry)
    } else {
        Outcome::Added(entry)
    })
}

impl IndexStore {
    /// Search this index (see [`crate::search`]).
    pub fn search(
        &self,
        query: &str,
        opts: &crate::search::SearchOptions,
    ) -> Result<crate::search::SearchResults> {
        let (index, fields) = self.index();
        crate::search::search_in(index, &fields, query, opts)
    }
}

/// Check that exclude globs are valid.
pub fn check_globs(globs: &[String]) -> Result<()> {
    exclude_set(globs).map(|_| ())
}
