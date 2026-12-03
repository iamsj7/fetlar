//! `fetlar index ...` and `fetlar search ...`: a local full-text index of Word, Excel, PowerPoint, CSV and
//! HTML files, searched offline. The work is in the `fetlar-index` crate; this file is the command line, the
//! text and JSON output, and the two MCP tools.

use clap::{Args, Parser, Subcommand};
use fetlar_index::{
    FileHit, IndexStore, OpenMode, SearchOptions, SearchResults, Status, UpdateOptions,
    UpdateReport,
};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// The subcommands of `fetlar index`.
const SUBCOMMANDS: [&str; 14] = [
    "add",
    "remove",
    "list",
    "update",
    "watch",
    "status",
    "skipped",
    "exclude",
    "forget",
    "rebuild",
    "schedule",
    "mcp-allow",
    "help",
    "--help",
];

/// `fetlar index ...` when the first argument is one of its subcommands (a file named `index` is still read).
pub fn is_index_call(rest: &[OsString]) -> bool {
    rest.first()
        .and_then(|a| a.to_str())
        .is_some_and(|a| SUBCOMMANDS.contains(&a) || a == "-h" || a == "--index-dir")
}

/// `fetlar search ...` unless the arguments are those of reading a file named `search`.
pub fn is_search_call(rest: &[OsString]) -> bool {
    !rest.is_empty()
        && !rest
            .iter()
            .filter_map(|a| a.to_str())
            .any(|a| a == "-o" || a == "--output" || a.starts_with("--output="))
}

/// Keep your Word, Excel, PowerPoint, CSV and HTML files searchable: every word, found in an instant, offline.
///
/// The index lives in your user data folder (macOS: ~/Library/Application Support/Fetlar/index; Linux:
/// $XDG_DATA_HOME/fetlar/index; Windows: %LOCALAPPDATA%\Fetlar\index), readable by you only. Change it with
/// --index-dir or FETLAR_INDEX_DIR. Settings are in fetlar-index.toml inside it.
#[derive(Parser)]
#[command(name = "fetlar index", version)]
struct IndexCli {
    /// Where the index is kept (default: your user data folder, or FETLAR_INDEX_DIR)
    #[arg(long, global = true, value_name = "DIR")]
    index_dir: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Index a folder (and keep it in the list for `update`)
    Add {
        folder: PathBuf,
        /// A short name for the folder (default: the folder's name)
        #[arg(long)]
        name: Option<String>,
        /// Only these file types, e.g. docx,xlsx,pptx,csv,html (default: all)
        #[arg(long, value_delimiter = ',', value_name = "TYPES")]
        types: Vec<String>,
        /// Only add the folder to the list; index it with `fetlar index update`
        #[arg(long)]
        no_update: bool,
        #[command(flatten)]
        read: ReadArgs,
    },
    /// Stop indexing a folder and delete its entries (the files themselves are never touched)
    Remove {
        /// The folder's name or path
        folder: String,
    },
    /// The folders being indexed
    List {
        #[arg(long)]
        json: bool,
    },
    /// Read new and changed files, forget deleted ones
    Update {
        /// Only this folder (name or path)
        folder: Option<String>,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        read: ReadArgs,
    },
    /// Keep the index current while you work: update it a moment after files change (Ctrl-C stops)
    Watch {
        /// Seconds to wait after the last change before updating
        #[arg(long, value_name = "SECS", default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=600))]
        wait: u64,
        #[command(flatten)]
        read: ReadArgs,
    },
    /// Folders, files indexed and skipped, last update, index size and location
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Files that could not be indexed, and why
    Skipped {
        #[arg(long)]
        json: bool,
    },
    /// Leave files out: globs such as `*.bak` or `Archive/2019`; with none, show the current list
    Exclude {
        globs: Vec<String>,
        /// Take these globs off the list instead
        #[arg(long)]
        remove: bool,
        /// Apply to this folder only (name or path)
        #[arg(long, value_name = "FOLDER")]
        folder: Option<String>,
    },
    /// Delete everything in the index, or one folder's entries (the folder list stays)
    Forget {
        /// Only this folder (name or path)
        folder: Option<String>,
    },
    /// Throw the index away and read every file again
    Rebuild {
        #[command(flatten)]
        read: ReadArgs,
    },
    /// Update the index by itself every night: `schedule on --at 02:30`, `schedule off`, `schedule status`
    Schedule {
        #[command(subcommand)]
        action: crate::index_ext::ScheduleCmd,
    },
    /// Folders AI tools (the MCP server) may add to the index: a folder to allow, --list, or --remove
    McpAllow {
        /// Allow AI tools to add folders inside this one
        path: Option<PathBuf>,
        /// Show the allowed folders
        #[arg(long)]
        list: bool,
        /// Stop allowing this folder
        #[arg(long, value_name = "PATH")]
        remove: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Clone)]
struct ReadArgs {
    /// Also index what the author hid: hidden sheets, slides, rows and text
    #[arg(long)]
    hidden: bool,
    /// Give up on one file after this many seconds
    #[arg(long, value_name = "SECS", default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..))]
    timeout: u64,
    /// Skip files larger than this many megabytes
    #[arg(long, value_name = "MB", default_value_t = 200, value_parser = clap::value_parser!(u64).range(1..))]
    max_mb: u64,
    /// Memory for reading files at once, in megabytes, by an estimate of each file's peak (default 512, or
    /// FETLAR_INDEX_MEMORY_MB); big files wait for room, a file bigger than this runs alone
    #[arg(long, value_name = "MB", value_parser = clap::value_parser!(u64).range(1..))]
    memory_mb: Option<u64>,
}

impl ReadArgs {
    fn options(&self) -> UpdateOptions {
        UpdateOptions {
            max_file_bytes: self.max_mb.saturating_mul(1 << 20),
            timeout: Duration::from_secs(self.timeout),
            hidden: self.hidden,
            threads: threads(),
            stack_bytes: crate::STACK_SIZE,
            max_inflight_bytes: self
                .memory_mb
                .map_or_else(memory, |mb| mb.saturating_mul(1 << 20)),
            ..UpdateOptions::default()
        }
    }
}

/// Environment variable: the memory for reading files at once while indexing, in megabytes.
pub(crate) const MEMORY_ENV: &str = "FETLAR_INDEX_MEMORY_MB";

/// `FETLAR_INDEX_MEMORY_MB` in bytes, or the default (512 MB). Ignored unless it is a whole number of at least 1.
pub(crate) fn memory() -> u64 {
    std::env::var(MEMORY_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n >= 1)
        .map_or(fetlar_index::DEFAULT_INFLIGHT_BYTES, |mb| {
            mb.saturating_mul(1 << 20)
        })
}

/// Reader threads: `FETLAR_THREADS`, or every core (0).
fn threads() -> usize {
    std::env::var(crate::THREADS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(0)
}

/// Search your indexed files.
#[derive(Parser)]
#[command(name = "fetlar search", version)]
struct SearchCli {
    /// Words to find; all of them must be in the same sheet, slide or section. "quotes" match a phrase.
    /// Arabic spellings are folded: احمد finds أحمد, ٦٠ finds 60, المدة finds مدة
    #[arg(
        required_unless_present_any = ["saved", "list_saved", "delete_saved"],
        value_name = "QUERY"
    )]
    query: Vec<String>,
    /// Only these file types, e.g. docx,xlsx
    #[arg(long = "type", value_delimiter = ',', value_name = "TYPES")]
    types: Vec<String>,
    /// Most files to show
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u64).range(1..=1000))]
    limit: u64,
    /// Most places to show per file
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(1..=50))]
    per_file: u64,
    /// JSON for tools: files with their locations, snippets and highlight ranges
    #[arg(long)]
    json: bool,
    /// Save this query (and --type) under NAME, then run it. Saving again under a name replaces it
    #[arg(long, value_name = "NAME", conflicts_with_all = ["saved", "list_saved", "delete_saved"])]
    save: Option<String>,
    /// Run the search saved as NAME
    #[arg(long, value_name = "NAME", conflicts_with_all = ["list_saved", "delete_saved"])]
    saved: Option<String>,
    /// Show the saved searches
    #[arg(long, conflicts_with = "delete_saved")]
    list_saved: bool,
    /// Delete the search saved as NAME
    #[arg(long, value_name = "NAME")]
    delete_saved: Option<String>,
    /// Where the index is kept (default: your user data folder, or FETLAR_INDEX_DIR)
    #[arg(long, value_name = "DIR")]
    index_dir: Option<PathBuf>,
}

pub(crate) type Failure = (u8, String);

fn code_of(e: &fetlar_index::Error) -> u8 {
    use fetlar_index::Error as E;
    match e {
        E::Usage(_) => 2,
        E::NoIndex(_) => 66,
        E::Io(_) => 74,
        E::Busy(_) => 75,
        _ => 70,
    }
}

pub(crate) fn fail(e: fetlar_index::Error) -> Failure {
    (code_of(&e), e.to_string())
}

fn finish(r: Result<(), Failure>) -> ExitCode {
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            eprintln!("fetlar: {}", crate::safe(&msg));
            ExitCode::from(code)
        }
    }
}

pub fn run_index(args: Vec<OsString>) -> ExitCode {
    let cli = IndexCli::parse_from(std::iter::once(OsString::from("fetlar index")).chain(args));
    finish(index_cmd(cli))
}

pub fn run_search(args: Vec<OsString>) -> ExitCode {
    let cli = SearchCli::parse_from(std::iter::once(OsString::from("fetlar search")).chain(args));
    finish(search_cmd(&cli))
}

fn dir_of(explicit: &Option<PathBuf>) -> Result<PathBuf, Failure> {
    fetlar_index::resolve_dir(explicit.as_deref()).map_err(fail)
}

fn open(dir: &Path, create: bool) -> Result<IndexStore, Failure> {
    let mode = if create {
        OpenMode::Create
    } else {
        OpenMode::Existing
    };
    IndexStore::open(dir, mode).map_err(fail)
}

/// Print how far an update is, on a terminal only.
fn with_progress<T>(f: impl FnOnce(Option<&(dyn Fn(usize, usize) + Sync)>) -> T) -> T {
    if std::io::stderr().is_terminal() {
        let show = |done: usize, total: usize| {
            eprint!("\rReading files: {done} of {total}   ");
        };
        let r = f(Some(&show));
        eprint!("\r{:40}\r", "");
        r
    } else {
        f(None)
    }
}

fn index_cmd(cli: IndexCli) -> Result<(), Failure> {
    let dir = dir_of(&cli.index_dir)?;
    match cli.cmd {
        Cmd::Add {
            folder,
            name,
            types,
            no_update,
            read,
        } => {
            let mut store = open(&dir, true)?;
            let f = store
                .add_folder(&folder, name.as_deref(), &types)
                .map_err(fail)?;
            println!(
                "Added {} ({})",
                f.name,
                crate::safe(&f.path.display().to_string())
            );
            if !no_update {
                let r = with_progress(|p| store.update(&read.options(), Some(&f.name), p))
                    .map_err(fail)?;
                print_report(&r);
            }
        }
        Cmd::Remove { folder } => {
            let mut store = open(&dir, false)?;
            let name = store.remove_folder(&folder).map_err(fail)?;
            println!("Removed {name} from the index. Its files were not touched.");
        }
        Cmd::Watch { wait, read } => {
            open(&dir, false)?;
            let opts = fetlar_index::WatchOptions {
                debounce: Duration::from_secs(wait),
                update: read.options(),
                ..fetlar_index::WatchOptions::default()
            };
            let _watcher =
                fetlar_index::Watcher::start(&dir, opts, |e| println!("{}", watch_line(&e)))
                    .map_err(fail)?;
            // Ctrl-C ends the process; every update is committed on its own, so nothing is lost.
            loop {
                std::thread::park();
            }
        }
        Cmd::List { json } => {
            let store = open(&dir, false)?;
            let st = store.status();
            if json {
                print_json(&json!({ "folders": st.folders }));
            } else if st.folders.is_empty() {
                println!("No folders yet. Add one with `fetlar index add <folder>`.");
            } else {
                for f in &st.folders {
                    let types = if f.types.is_empty() {
                        "all types".to_string()
                    } else {
                        f.types.join(",")
                    };
                    let gone = if f.exists { "" } else { "  [folder not found]" };
                    println!(
                        "{}  {}  ({types}; {} files, {} skipped){gone}",
                        crate::safe(&f.name),
                        crate::safe(&f.path.display().to_string()),
                        f.files,
                        f.skipped
                    );
                }
            }
        }
        Cmd::Update { folder, json, read } => {
            let mut store = open(&dir, false)?;
            let r = with_progress(|p| store.update(&read.options(), folder.as_deref(), p))
                .map_err(fail)?;
            if json {
                print_json(&r);
            } else {
                print_report(&r);
            }
        }
        Cmd::Status { json } => {
            let store = open(&dir, false)?;
            let st = store.status();
            if json {
                print_json(&st);
            } else {
                print!("{}", status_text(&st));
            }
        }
        Cmd::Skipped { json } => {
            let store = open(&dir, false)?;
            let skipped = store.skipped();
            if json {
                print_json(&json!({ "skipped": skipped }));
            } else if skipped.is_empty() {
                println!("No files were skipped.");
            } else {
                for s in &skipped {
                    println!(
                        "{}\n    {}: {}",
                        crate::safe(&s.path),
                        s.reason,
                        crate::safe(&s.detail)
                    );
                }
                println!("{} files skipped.", skipped.len());
            }
        }
        Cmd::Exclude {
            globs,
            remove,
            folder,
        } => exclude(&dir, &globs, remove, folder.as_deref())?,
        Cmd::Forget { folder } => {
            let mut store = open(&dir, false)?;
            let n = store.forget(folder.as_deref()).map_err(fail)?;
            println!("Forgot {n} files. The folder list is unchanged; `fetlar index update` reads them again.");
        }
        Cmd::Schedule { action } => crate::index_ext::schedule_cmd(&dir, action)?,
        Cmd::McpAllow {
            path,
            list,
            remove,
            json,
        } => crate::index_ext::mcp_allow_cmd(&dir, path, list, remove, json)?,
        Cmd::Rebuild { read } => {
            // Make sure there is something to rebuild, and that its folder list is readable.
            open(&dir, false)?;
            let (_, r) =
                with_progress(|p| IndexStore::rebuild(&dir, &read.options(), p)).map_err(fail)?;
            print_report(&r);
        }
    }
    Ok(())
}

fn exclude(
    dir: &Path,
    globs: &[String],
    remove: bool,
    folder: Option<&str>,
) -> Result<(), Failure> {
    let mut store = open(dir, !globs.is_empty())?;
    if globs.is_empty() {
        println!("Left out of every folder (built in):");
        for g in fetlar_index::DEFAULT_EXCLUDES {
            println!("  {g}");
        }
        for g in &store.settings.exclude {
            println!("  {}   (yours)", crate::safe(g));
        }
        for f in &store.settings.folders {
            for g in &f.exclude {
                println!("  {}   (only in {})", crate::safe(g), crate::safe(&f.name));
            }
        }
        return Ok(());
    }
    // A bad pattern is reported before anything is saved.
    fetlar_index::check_globs(globs).map_err(fail)?;
    let list = match folder {
        Some(name) => {
            &mut store
                .settings
                .find_mut(name)
                .ok_or_else(|| (2, format!("no indexed folder `{name}`")))?
                .exclude
        }
        None => &mut store.settings.exclude,
    };
    for g in globs {
        if remove {
            list.retain(|x| x != g);
        } else if !list.contains(g) {
            list.push(g.clone());
        }
    }
    store.save_settings().map_err(fail)?;
    let r = store
        .update(
            &UpdateOptions {
                threads: threads(),
                stack_bytes: crate::STACK_SIZE,
                max_inflight_bytes: memory(),
                ..UpdateOptions::default()
            },
            None,
            None,
        )
        .map_err(fail)?;
    println!(
        "Saved. {} files added, {} dropped from the index.",
        r.added, r.removed
    );
    Ok(())
}

pub(crate) fn print_json<T: serde::Serialize>(v: &T) {
    if let Ok(s) = serde_json::to_string_pretty(v) {
        println!("{s}");
    }
}

fn print_report(r: &UpdateReport) {
    println!(
        "{} new, {} changed, {} removed, {} unchanged, {} skipped ({:.1} s)",
        r.added,
        r.updated,
        r.removed,
        r.unchanged,
        r.skipped,
        r.elapsed_ms as f64 / 1000.0
    );
    for m in &r.missing_folders {
        eprintln!(
            "fetlar: folder `{}` was not found (is the drive connected?); its files stay in the index",
            crate::safe(m)
        );
    }
    for w in &r.warnings {
        eprintln!("fetlar: warning: {}", crate::safe(w));
    }
    if r.skipped > 0 {
        println!("See `fetlar index skipped` for the files that could not be read.");
    }
}

pub(crate) fn status_text(st: &Status) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "Index: {}\n",
        crate::safe(&st.index_dir.display().to_string())
    ));
    s.push_str(&format!(
        "{} files searchable in {} places, {} skipped, {} on disk\n",
        st.files_indexed,
        st.locations,
        st.files_skipped,
        human_bytes(st.size_bytes)
    ));
    s.push_str(&match st.last_update {
        Some(t) => format!("Last update: {}\n", date_time(t)),
        None => "Last update: never\n".to_string(),
    });
    if st.folders.is_empty() {
        s.push_str("No folders yet. Add one with `fetlar index add <folder>`.\n");
    }
    for f in &st.folders {
        let types = if f.types.is_empty() {
            "all types".to_string()
        } else {
            f.types.join(",")
        };
        s.push_str(&format!(
            "  {}  {}  ({types}; {} files, {} skipped){}\n",
            crate::safe(&f.name),
            crate::safe(&f.path.display().to_string()),
            f.files,
            f.skipped,
            if f.exists { "" } else { "  [folder not found]" }
        ));
    }
    s
}

pub(crate) fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let unit = UNITS.get(u).copied().unwrap_or("GB");
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {unit}")
    }
}

/// `2026-11-27` for a Unix time in seconds (UTC).
fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `2026-11-27 14:03 UTC`.
fn date_time(secs: i64) -> String {
    let t = secs.rem_euclid(86_400);
    format!("{} {:02}:{:02} UTC", date(secs), t / 3600, (t % 3600) / 60)
}

fn saved_cmd(cli: &SearchCli, dir: &Path) -> Result<bool, Failure> {
    use fetlar_index::saved;
    if cli.list_saved {
        let listing = saved::list_checked(dir).map_err(fail)?;
        let all = listing.searches;
        // Entries of the file that cannot be used are left out of the list and named.
        for s in &listing.skipped {
            eprintln!(
                "fetlar: skipped entry {} of the saved searches{}: {}",
                s.position,
                s.name
                    .as_deref()
                    .map(|n| format!(" ({})", crate::safe(n)))
                    .unwrap_or_default(),
                crate::safe(&s.reason)
            );
        }
        if cli.json {
            print_json(&json!({ "saved": all, "skipped": listing.skipped }));
        } else if all.is_empty() {
            println!("No saved searches. Save one with `fetlar search --save NAME WORDS`.");
        } else {
            for s in &all {
                let types = if s.types.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", s.types.join(","))
                };
                println!("{}: {}{types}", crate::safe(&s.name), crate::safe(&s.query));
            }
        }
        return Ok(true);
    }
    if let Some(name) = &cli.delete_saved {
        if saved::delete(dir, name).map_err(fail)? {
            println!("Deleted the saved search {}.", crate::safe(name));
            return Ok(true);
        }
        return Err((2, format!("no saved search named `{}`", crate::safe(name))));
    }
    Ok(false)
}

fn search_cmd(cli: &SearchCli) -> Result<(), Failure> {
    let dir = dir_of(&cli.index_dir)?;
    if saved_cmd(cli, &dir)? {
        return Ok(());
    }
    let (query, types) = match &cli.saved {
        Some(name) => {
            let s = fetlar_index::saved::get(&dir, name).map_err(fail)?;
            // --type given as well narrows nothing: the saved filter is the one that was meant.
            (s.query, s.types)
        }
        None => (cli.query.join(" "), cli.types.clone()),
    };
    if let Some(name) = &cli.save {
        let s = fetlar_index::saved::save(&dir, name, &query, &types).map_err(fail)?;
        eprintln!("Saved search {}.", crate::safe(&s.name));
    }
    let r = fetlar_index::search(&dir, &query, &options(&types, cli.limit, cli.per_file))
        .map_err(fail)?;
    if cli.json {
        print_json(&r);
    } else if r.files.is_empty() {
        eprintln!("No results for {}.", crate::safe(&query));
    } else {
        let style = if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
            Mark::Bold
        } else {
            Mark::Guillemets
        };
        print!("{}", results_text(&r, style, true));
    }
    Ok(())
}

fn options(types: &[String], limit: u64, per_file: u64) -> SearchOptions {
    SearchOptions {
        limit: usize::try_from(limit).unwrap_or(20),
        per_file: usize::try_from(per_file).unwrap_or(3),
        types: types.to_vec(),
    }
}

/// How matched words are marked in text.
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    /// Bold, for a terminal.
    Bold,
    /// «word», for pipes and agents.
    Guillemets,
}

fn marked(snippet: &str, ranges: &[[usize; 2]], mark: Mark) -> String {
    let (open, close) = match mark {
        Mark::Bold => ("\x1b[1m", "\x1b[0m"),
        Mark::Guillemets => ("«", "»"),
    };
    let mut out = String::new();
    let mut at = 0;
    for r in ranges {
        let (Some(before), Some(word)) = (snippet.get(at..r[0]), snippet.get(r[0]..r[1])) else {
            continue;
        };
        out.push_str(&crate::safe(before));
        out.push_str(open);
        out.push_str(&crate::safe(word));
        out.push_str(close);
        at = r[1];
    }
    out.push_str(&crate::safe(snippet.get(at..).unwrap_or("")));
    out
}

/// Results grouped by file: the path, then each location with its matching line.
pub(crate) fn results_text(r: &SearchResults, mark: Mark, detail: bool) -> String {
    let mut s = String::new();
    for (i, f) in r.files.iter().enumerate() {
        s.push_str(&file_line(f, i + 1, detail));
        for h in &f.hits {
            s.push_str(&format!(
                "    {}{}: {}\n",
                crate::safe(&h.location),
                cell_note(h),
                marked(&h.snippet, &h.highlights, mark)
            ));
        }
    }
    s
}

/// ` [Budget!C14, 2 more cells]` for a spreadsheet hit whose cell is known.
fn cell_note(h: &fetlar_index::LocationHit) -> String {
    match &h.cell {
        None => String::new(),
        Some(c) => match c.more {
            0 => format!(" [{}]", crate::safe(&c.reference)),
            1 => format!(" [{}, 1 more cell]", crate::safe(&c.reference)),
            n => format!(" [{}, {n} more cells]", crate::safe(&c.reference)),
        },
    }
}

fn file_line(f: &FileHit, n: usize, detail: bool) -> String {
    if detail {
        format!(
            "{}\n  {} · {} · modified {}\n",
            crate::safe(&f.path),
            f.kind,
            human_bytes(f.size),
            date(f.modified_ms.div_euclid(1000))
        )
    } else {
        format!("{n}. {} ({})\n", crate::safe(&f.path), f.kind)
    }
}

// ---------------------------------------------------------------------------------------------- MCP

/// The MCP tool definitions of the index.
pub(crate) fn mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "search_office_files",
            "title": "Search indexed Office files",
            "description": "Full-text search over the user's indexed Word, Excel, PowerPoint, CSV and HTML files. Returns files with the sheet, slide or section that matched and the matching line. Arabic spellings are folded (احمد finds أحمد, ٦٠ finds 60). Read a hit with read_office_file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words to find (all must match in one sheet, slide or section); \"quotes\" for a phrase." },
                    "types": { "type": "array", "items": { "type": "string" }, "description": "Only these kinds, e.g. [\"docx\", \"xlsx\"]." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10, "description": "Most files to return." }
                },
                "required": ["query"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }),
        json!({
            "name": "index_status",
            "title": "Search index status",
            "description": "Which folders are indexed, how many files are searchable or skipped, and when the index was last updated.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }),
        crate::index_ext::mcp_tool(),
    ]
}

/// A call to one of the index tools; `None` when `name` is not one.
pub(crate) fn mcp_call(name: &str, args: &Value) -> Option<Result<String, String>> {
    match name {
        "search_office_files" => Some(mcp_search(args)),
        "index_status" => Some(mcp_status()),
        "index_add_folder" => Some(crate::index_ext::mcp_add_folder(args)),
        _ => None,
    }
}

fn mcp_dir() -> Result<PathBuf, String> {
    fetlar_index::resolve_dir(None).map_err(|e| e.to_string())
}

fn mcp_search(args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .filter(|q| !q.trim().is_empty())
        .ok_or("`query` is required")?;
    let types: Vec<String> = match args.get("types") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        Some(Value::String(s)) => s.split(',').map(String::from).collect(),
        _ => Vec::new(),
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 50);
    let r = fetlar_index::search(&mcp_dir()?, query, &options(&types, limit, 3))
        .map_err(|e| e.to_string())?;
    if r.files.is_empty() {
        return Ok(format!("No indexed file matches \"{query}\"."));
    }
    Ok(format!(
        "{} files match \"{query}\" (matches in «»):\n{}",
        r.files.len(),
        results_text(&r, Mark::Guillemets, false)
    ))
}

fn mcp_status() -> Result<String, String> {
    let dir = mcp_dir()?;
    let store = IndexStore::open(&dir, OpenMode::Existing).map_err(|e| e.to_string())?;
    Ok(status_text(&store.status()))
}

/// One line for something the watcher reports.
fn watch_line(e: &fetlar_index::WatchEvent) -> String {
    use fetlar_index::WatchEvent as W;
    match e {
        W::Watching(f) if f.is_empty() => {
            "No folders to watch. Add one with `fetlar index add <folder>`.".into()
        }
        W::Watching(f) => format!("Watching {} (Ctrl-C to stop)", crate::safe(&f.join(", "))),
        W::Updating(f) => format!("Updating {}...", crate::safe(f)),
        W::Updated {
            folder,
            added,
            updated,
            removed,
        } => format!(
            "Updated {}: {added} added, {updated} changed, {removed} removed",
            crate::safe(folder)
        ),
        W::Problem(m) => format!("Problem: {}", crate::safe(m)),
        W::Stopped => "Stopped".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date_time(1_795_788_180), "2026-11-27 14:03 UTC");
        assert_eq!(date(-86_400), "1969-12-31");
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human_bytes(12), "12 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(5 << 20), "5.0 MB");
    }

    #[test]
    fn matches_are_marked_and_control_characters_escaped() {
        let r = marked("a\x1b[31m payable now", &[[7, 14]], Mark::Guillemets);
        assert_eq!(r, "a\\u{1b}[31m «payable» now");
    }

    #[test]
    fn index_calls_are_told_from_files_named_index() {
        let a = |s: &str| vec![OsString::from(s)];
        assert!(is_index_call(&a("status")));
        assert!(!is_index_call(&a("report.docx")));
        assert!(!is_index_call(&[]));
        assert!(is_search_call(&a("payment")));
        assert!(!is_search_call(&[
            OsString::from("-o"),
            OsString::from("x")
        ]));
    }
}
