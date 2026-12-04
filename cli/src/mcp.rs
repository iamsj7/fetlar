//! `fetlar mcp`: a Model Context Protocol server on stdin/stdout, so AI agents (Claude, Codex, Cursor and
//! others) can read Word, Excel and PowerPoint files through tools instead of a shell.
//!
//! Messages are JSON-RPC 2.0, one per line. stdout carries protocol messages only; diagnostics go to stderr.
//!
//! Each `tools/call` runs in a child process (this binary with the internal argument [`CHILD_ARG`]), so a file
//! that crashes the reader, runs it out of memory or keeps it busy too long costs one error result, not the
//! server. The child gets the call on stdin and writes the tool result on stdout.

use fetlar::{Document, MdTables, Normalize, Options, RenderOptions};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Internal, undocumented argument: `fetlar __mcp-call` runs one tool call (params JSON on stdin, result JSON
/// on stdout).
pub const CHILD_ARG: &str = "__mcp-call";
/// Seconds a tool call may take (default [`DEFAULT_TIMEOUT_SECS`]); fractions are allowed.
pub(crate) const TIMEOUT_ENV: &str = "FETLAR_MCP_TIMEOUT_SECS";
const DEFAULT_TIMEOUT_SECS: f64 = 60.0;
/// Address-space limit for the child in MB (default [`DEFAULT_MAX_MEMORY_MB`]; 0 = none). Unix only.
const MEMORY_ENV: &str = "FETLAR_MCP_MAX_MEMORY_MB";
const DEFAULT_MAX_MEMORY_MB: u64 = 4096;
/// After the time limit the child gets this long to report its own timeout before it is killed.
const KILL_GRACE: Duration = Duration::from_secs(2);

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Characters returned per call unless the agent asks for another amount.
const DEFAULT_MAX_CHARS: usize = 60_000;
const MAX_CHARS_CEILING: usize = 1_000_000;

const INSTRUCTIONS: &str = "Fetlar reads and writes Word, Excel and CSV files, with Arabic and right-to-left text handled correctly.\n\n\
READING (.docx .xlsx .xls .pptx and macro/template variants; also .csv .tsv .html, read into the same structure): exactly as their authors see them: headings, real list numbers, \
tables with merged cells, numbers formatted as Excel shows them, footnotes, charts as data and speaker notes. Flowcharts, connector diagrams and SmartArt come back as numbered steps with links (`→ n`; `◇` marks a decision, `≈` a link found by position); `diagrams: \"all\"` also keeps links found by position even when unsure. Hidden text, \
hidden sheets, rows, columns and slides are left out unless `hidden` is true; deleted tracked changes and comments are left out too, unless `marks` is true: then highlights, text and cell colours (a status shown by a fill), bold, comments and notes, tracked insertions and deletions, dropdown lists, link targets and picture alt text are shown. Use `marks` when the user asks about colours, highlights, status, comments or edits. Use `formulas` when the user asks how an Excel number is calculated. \
For a large file, call describe_office_file first, then read_office_file with `pages` (sheets or slides) and follow `offset` \
when the output says it was cut. Old Excel (.xls) is read; .doc and .ppt (not yet) and password-protected files are refused.\n\n\
WRITING (.csv .tsv .xlsx .docx): call describe_write_format once for the kind you need, then write_office_file with `path` \
and `content` (JSON). Prefer xlsx over csv for Arabic or other non-Latin text, leading zeros, long digit strings, dates, \
formulas and several sheets; use docx for documents. Files are written only inside the allowed folder (the server's working \
directory unless FETLAR_MCP_WRITE_ROOTS says otherwise), an existing file is replaced only with `overwrite: true`, Word files \
are written in safe mode (no active fields, only http, https and mailto links) and CSV cells that start with = + - @ are \
guarded. The reply shows what Fetlar reads back from the new file; check it against what you meant.\n\n\
TEMPLATES (.docx .xlsx .dotx .xltx with {{placeholders}}): for a letter, certificate, invoice or report that already exists as a \
designed file, call describe_write_format with kind \"template\" for the syntax, then fill_office_template with `template`, `data` and \
`path`; it keeps the file's own styles, headers and numbering. One output per call: for a mail merge, call it once per record. \
To make a new template, write it with write_office_file and put the {{tags}} in its text. Links to anything outside the template \
are removed, pictures come only as data: URIs, and the reply lists warnings.\n\n\
EDITING: edit_office_file changes text in a Word or PowerPoint file, or cells in an Excel file, in place and offline (`path`, `output`, `edits`): everything else stays byte for byte. Word edits are tracked changes (author \"AI (Fetlar)\") unless `track` is false, so a person can review them; PowerPoint has no tracked changes; edits are all-or-nothing, and the reply shows what changed. Use it instead of regenerating a document to change one thing.\n\n\
COMPARING: compare_office_files says what changed between two Word files, two workbooks (.xlsx or .xls) or two CSV/TSV files (old_path, new_path): changed words, cells, moved paragraphs, inserted rows, with where each is; it returns a summary and the JSON of `fetlar diff -f json`, in parts when long. Other pairs are refused with the list of what compares. It writes nothing.\n\n\
SEARCH: when the user has indexed folders (`fetlar index add`), search_office_files finds a word or phrase across all of them at once, \
with Arabic spelling variants and digits folded, and says which sheet, slide or section matched; then read that file with read_office_file. \
index_status says what is indexed. Hidden sheets and text are not indexed. index_add_folder adds a folder to the index, but only inside a folder \
the user allowed for AI tools; if it refuses, tell the user how to allow one (Fetlar app: Settings, Search; or `fetlar index mcp-allow`) rather than trying another path.\n\n\
It works on local files only and never sends them anywhere.";

/// `fetlar mcp --help`.
pub fn help() -> ExitCode {
    println!(
        "fetlar mcp: a Model Context Protocol server on stdin and stdout for AI agents (Claude, Codex, Cursor).

Tools:
  describe_office_file   overview of a .docx, .xlsx, .xls or .pptx file
  read_office_file       read it as Markdown, text or JSON
  compare_office_files  what changed between two Word, Excel, .xls, CSV or TSV files (the same JSON as `fetlar diff -f json`)
  write_office_file      write a .csv, .tsv, .xlsx or .docx file from JSON content
  describe_write_format  the JSON content format of each kind, and the placeholder syntax of templates, with examples
  fill_office_template   fill a .docx or .xlsx template that has {{placeholders}} with JSON data (one output per call)
  edit_office_file       change text in a .docx or .pptx, or cells in an .xlsx, in place (Word edits are tracked changes)
  search_office_files    search the files indexed with `fetlar index add` (sheet, slide or section and the matching line)
  index_status           folders indexed, files searchable or skipped, last update
  index_add_folder       add a folder to the index; only inside a folder the user allowed (`fetlar index mcp-allow`)

Writing is limited to the working directory, or to the folders named in FETLAR_MCP_WRITE_ROOTS;
it never replaces an existing file unless the call says overwrite, and Word files are written in safe mode.
Templates are read from the same folders, or from FETLAR_MCP_TEMPLATE_ROOTS if set; a template is filled with
links to anything outside the file removed or refused, and pictures only as data: URIs.

Environment:
  FETLAR_MCP_TIMEOUT_SECS       seconds a call may take (default 60)
  FETLAR_MCP_MAX_MEMORY_MB      address-space limit of the call process, 0 for none (default 4096, Unix)
  FETLAR_MCP_WRITE_ROOTS        folders write_office_file may write under, separated by : (; on Windows; default: the working directory)
  FETLAR_MCP_TEMPLATE_ROOTS     folders fill_office_template may read templates from (default: the write folders)
  FETLAR_MCP_MAX_TEMPLATE_MB    largest template file (default 25)
  FETLAR_MCP_FILL_MAX_ITERATIONS  most loop iterations in one fill (default 1000000)
  FETLAR_MCP_FILL_MAX_OUTPUT_MB   largest filled file (default 100)
  FETLAR_MCP_FILL_MAX_UNCOMPRESSED_MB  largest filled file once uncompressed (default 256)
  FETLAR_MCP_MAX_INPUT_MB       largest content or data of one call (default 50)
  FETLAR_MCP_MAX_PICTURE_MB     largest picture of one write (default 20)
  FETLAR_MCP_MAX_TEXT_CHARS     most characters in one cell or paragraph (default 1000000; 200000 per value when filling)
  FETLAR_MCP_CSV_GUARD          off: turn the CSV formula guard off for all writes (default on)

Add it to a client, e.g. Claude Code: claude mcp add --scope user fetlar -- fetlar mcp"
    );
    ExitCode::SUCCESS
}

pub fn serve() -> ExitCode {
    // Remember which program file this server is, before anything can replace it.
    let _ = server_exe();
    crate::mcp_cache::session_init();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(e) => Some(error(Value::Null, -32700, &format!("Parse error: {e}"))),
        };
        if let Some(r) = reply {
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    release_program();
    crate::mcp_cache::session_cleanup();
    ExitCode::SUCCESS
}

/// The time limit for one tool call: a positive number of seconds, or the default.
fn timeout_from(v: Option<&str>) -> Duration {
    let secs = v
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(DEFAULT_TIMEOUT_SECS);
    Duration::from_secs_f64(secs.min(1e7))
}

/// The child's memory limit in MB: a whole number (0 turns it off), or the default.
fn memory_from(v: Option<&str>) -> u64 {
    v.and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MAX_MEMORY_MB)
}

pub(crate) fn timeout() -> Duration {
    timeout_from(std::env::var(TIMEOUT_ENV).ok().as_deref())
}

/// "60" or "0.5".
pub(crate) fn secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s.fract() == 0.0 {
        format!("{}", d.as_secs())
    } else {
        format!("{s}")
    }
}

/// Said when the program file is gone and there is no kept copy to start instead.
const GONE: &str = "The Fetlar program file was removed or moved while this server was running. Restart your AI tool.";
/// Added once to a reply after the program file was replaced by an update.
const UPDATED_NOTE: &str = "\n\nNote: Fetlar was updated after this server started. This session keeps working; restart your AI tool to use the new version.";

/// What identifies a program file: it changes when `fetlar update` (or an installer) replaces it.
fn file_id(p: &std::path::Path) -> Option<(u64, u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino(), m.len()))
    }
    #[cfg(not(unix))]
    {
        let t = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some((0, t.as_nanos() as u64, m.len()))
    }
}

type FileId = Option<(u64, u64, u64)>;

/// The program this server started as. Each tool call starts a child from it. An update replaces the file at
/// `path`, so on Unix the server keeps its own link to (or copy of) the running program in a private folder
/// and starts children from that: the whole session keeps one version, whose server and readers always
/// agree. Where no kept copy exists (Windows, or no room for a copy) a replaced file is started in its new
/// version: the child interface (the call as JSON on stdin, the result as JSON on stdout) is the same for
/// every version.
struct Program {
    path: PathBuf,
    id: FileId,
    /// A kept copy of the program as it was at start, and the private folder holding it.
    kept: Option<(PathBuf, PathBuf)>,
}

static PROGRAM: std::sync::OnceLock<Option<Program>> = std::sync::OnceLock::new();
/// Set when the kept copy could not be started (deleted by a temporary-folder cleaner, or on a `noexec` mount):
/// the rest of the session starts the original program file instead.
static KEPT_DEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static UPDATE_NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
const KEPT_PREFIX: &str = "fetlar-mcp-exe-";

#[cfg(unix)]
fn pid_is_gone(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Remove the kept programs of servers that no longer run (killed before they could clean up). Only a folder
/// that is surely ours is touched: the name is the prefix and plain decimal digits, it is a real directory
/// (not a link) owned by this user with mode 0700, its process is gone, and nothing in it changed for an
/// hour (a server in another process namespace that shares this folder shows up as "gone" but keeps using it).
#[cfg(unix)]
fn remove_stale_kept(tmp: &std::path::Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(dir) = std::fs::read_dir(tmp) else {
        return;
    };
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(digits) = name.strip_prefix(KEPT_PREFIX) else {
            continue;
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = digits.parse::<u32>() else {
            continue;
        };
        if pid == std::process::id() || !pid_is_gone(pid) {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        if !m.is_dir() || m.uid() != me || m.permissions().mode() & 0o7777 != 0o700 {
            continue;
        }
        let newest = [
            Some(&m),
            std::fs::symlink_metadata(e.path().join("fetlar"))
                .ok()
                .as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|m| m.modified().ok())
        .max();
        let recent = newest
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(3600));
        if !recent {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Keep the running program: a hard link when the temporary folder is on the same disk (no extra space,
/// the old file stays alive under the link), else a copy (it keeps the file's mode and code signature).
#[cfg(unix)]
fn keep_program(exe: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    use std::os::unix::fs::DirBuilderExt;
    let tmp = std::env::temp_dir();
    remove_stale_kept(&tmp);
    let dir = tmp.join(format!("{KEPT_PREFIX}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    let target = dir.join("fetlar");
    if std::fs::hard_link(exe, &target).is_ok() || std::fs::copy(exe, &target).is_ok() {
        remove_kept_on_signal(&target, &dir);
        Some((target, dir))
    } else {
        let _ = std::fs::remove_dir_all(&dir);
        None
    }
}

/// The kept program and its folder as C strings, for the signal handler below.
#[cfg(unix)]
static KEPT_C: std::sync::OnceLock<(std::ffi::CString, std::ffi::CString)> =
    std::sync::OnceLock::new();

/// AI tools usually stop a server with SIGTERM (or SIGHUP when the terminal goes, SIGINT on Ctrl-C) rather than
/// by closing its input, so the kept program is removed on those signals too. The handler only calls `unlink`
/// and `rmdir`, which are async-signal-safe, then re-raises the signal with its default action so the server
/// still ends the way it was asked to. A SIGKILL cannot be caught: `remove_stale_kept` tidies up after that.
#[cfg(unix)]
fn remove_kept_on_signal(file: &std::path::Path, dir: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(f), Ok(d)) = (
        std::ffi::CString::new(file.as_os_str().as_bytes()),
        std::ffi::CString::new(dir.as_os_str().as_bytes()),
    ) else {
        return;
    };
    if KEPT_C.set((f, d)).is_err() {
        return;
    }
    extern "C" fn on_signal(sig: libc::c_int) {
        if let Some((f, d)) = KEPT_C.get() {
            // SAFETY: unlink, rmdir, signal and raise are async-signal-safe; the strings live for the process.
            unsafe {
                libc::unlink(f.as_ptr());
                libc::rmdir(d.as_ptr());
            }
        }
        crate::mcp_cache::signal_cleanup();
        // SAFETY: restoring the default action and re-raising ends the process as the signal intended.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: installs a handler that only uses async-signal-safe calls. A signal that was ignored when the
        // server started (nohup) stays ignored.
        unsafe {
            let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            if libc::signal(sig, handler) == libc::SIG_IGN {
                libc::signal(sig, libc::SIG_IGN);
            }
        }
    }
}

#[cfg(not(unix))]
fn keep_program(_exe: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    None
}

/// Remove the kept program when the server ends.
fn release_program() {
    if let Some(Some(Program {
        kept: Some((_, dir)),
        ..
    })) = PROGRAM.get()
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The program file to start for each tool call, and whether an update has replaced the server's own file.
fn server_exe() -> Result<(PathBuf, bool), String> {
    let known = PROGRAM.get_or_init(|| {
        let path = std::env::current_exe().ok()?;
        let id = file_id(&path);
        let kept = keep_program(&path);
        Some(Program { path, id, kept })
    });
    let Some(p) = known else {
        return Err("Could not find the Fetlar program to start the reader process.".to_string());
    };
    let updated = file_id(&p.path) != p.id;
    if let Some((kept, _)) = &p.kept {
        if !KEPT_DEAD.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok((kept.clone(), updated));
        }
    }
    if p.path.exists() {
        Ok((p.path.clone(), updated))
    } else {
        Err(GONE.to_string())
    }
}

/// The original program file, to start when the kept copy cannot be.
fn original_exe() -> Option<PathBuf> {
    match PROGRAM.get() {
        Some(Some(p)) if p.path.exists() => Some(p.path.clone()),
        _ => None,
    }
}

fn is_kept(exe: &std::path::Path) -> bool {
    matches!(PROGRAM.get(), Some(Some(Program { kept: Some((k, _)), .. })) if k == exe)
}

/// After an update, say once in a tool reply that a restart picks up the new version.
fn note_update(mut result: Value) -> Value {
    if !UPDATE_NOTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        if let Some(Value::String(t)) = result.pointer_mut("/content/0/text") {
            t.push_str(UPDATED_NOTE);
        }
    }
    result
}

enum Outcome {
    /// It exited (successfully or not) and wrote this to stdout.
    Finished(ExitStatus, Vec<u8>),
    /// It ran past the limit and was killed.
    TimedOut,
    /// It could not be started or waited for.
    Failed(std::io::Error),
}

/// Run `cmd` with `input` on stdin; kill it if it has not finished within `limit`.
#[cfg(test)]
fn run_child(cmd: Command, input: Vec<u8>, limit: Duration) -> Outcome {
    run_child_pid(cmd, input, limit).0
}

/// [`run_child`], and the child's process id (0 if it did not start).
fn run_child_pid(mut cmd: Command, input: Vec<u8>, limit: Duration) -> (Outcome, u32) {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (Outcome::Failed(e), 0),
    };
    let pid = child.id();
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let (tx, rx) = mpsc::channel();
    // Feed and drain the child on another thread, so a child that never reads or never exits cannot block us.
    std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&input);
        }
        let mut out = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut out);
        }
        let _ = tx.send(out);
    });
    let outcome = match rx.recv_timeout(limit) {
        Ok(out) => match child.wait() {
            Ok(status) => Outcome::Finished(status, out),
            Err(e) => Outcome::Failed(e),
        },
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Outcome::TimedOut
        }
    };
    (outcome, pid)
}

/// `tools/call` in a child process, with a time limit.
fn isolated_call(params: &Value) -> Value {
    let limit = timeout();
    let what = params
        .get("arguments")
        .and_then(|a| a.get("path").or_else(|| a.get("old_path")))
        .and_then(Value::as_str)
        .unwrap_or("the file")
        .to_string();
    let (exe, updated) = match server_exe() {
        Ok(x) => x,
        Err(msg) => return content(msg, true),
    };
    let result = run_isolated(params, exe, &what, limit);
    if updated {
        note_update(result)
    } else {
        result
    }
}

fn run_isolated(params: &Value, exe: PathBuf, what: &str, limit: Duration) -> Value {
    let writing = params.get("name").and_then(Value::as_str).is_some_and(|n| {
        n.starts_with("write_") || n.starts_with("fill_") || n.starts_with("edit_")
    });
    let input = params.to_string().into_bytes();
    let start = |exe: &PathBuf| {
        let mut cmd = Command::new(exe);
        cmd.arg(CHILD_ARG);
        match crate::mcp_cache::session_dir() {
            Some(d) => cmd.env(crate::mcp_cache::DIR_ENV, d),
            None => cmd.env_remove(crate::mcp_cache::DIR_ENV),
        };
        run_child_pid(cmd, input.clone(), limit + KILL_GRACE)
    };
    let (mut outcome, mut pid) = start(&exe);
    // The kept copy is gone (a cleaner removed it) or cannot run (`noexec` mount): use the original file from
    // now on, as when no kept copy exists.
    let kept_failed = matches!(&outcome, Outcome::Failed(e)
        if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied));
    if kept_failed && is_kept(&exe) {
        KEPT_DEAD.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(orig) = original_exe() {
            (outcome, pid) = start(&orig);
        }
    }
    if !matches!(&outcome, Outcome::Finished(s, _) if s.success()) {
        // A child that was killed or crashed cannot clean up after itself.
        remove_scratch(pid);
    }
    let (verb, doing) = if writing {
        ("writer", "writing")
    } else {
        ("reader", "reading")
    };
    match outcome {
        Outcome::Finished(status, out) => {
            match serde_json::from_slice::<Value>(&out) {
                // A child that ended its own call after the time limit exits with a signal status but has reported.
                Ok(v) if v.get("content").is_some() => v,
                _ => content(
                    format!(
                        "{what}: the {verb} stopped unexpectedly ({status}). The file may be damaged, or need more \
                         memory than {MEMORY_ENV} allows. The server is still running."
                    ),
                    true,
                ),
            }
        }
        Outcome::TimedOut => content(
            format!(
                "{what}: {doing} took longer than {} s and was stopped. Set {TIMEOUT_ENV} to allow more time.",
                secs(limit)
            ),
            true,
        ),
        Outcome::Failed(e) if e.kind() == std::io::ErrorKind::NotFound => {
            content(GONE.to_string(), true)
        }
        Outcome::Failed(e) => content(format!("Could not run the {verb} process: {e}"), true),
    }
}

/// Remove the scratch folders (`fetlar-mcp-<pid>-*` in the temporary folder) of a child that was killed.
fn remove_scratch(pid: u32) {
    if pid == 0 {
        return;
    }
    let prefix = format!("fetlar-mcp-{pid}-");
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in dir.flatten() {
        if e.file_name().to_string_lossy().starts_with(&prefix)
            && e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Tools that run without the address-space cap: only the two that never read a document. `index_add_folder`
/// reads untrusted files (it indexes the folder), so it runs capped like the reading tools; its index
/// threads are limited in `index_ext` so their stacks fit under the cap.
fn uncapped_tool(name: &str) -> bool {
    matches!(name, "search_office_files" | "index_status")
}

/// `fetlar __mcp-call`: one tool call, isolated from the server.
pub fn child() -> ExitCode {
    let limit = timeout();
    let deadline = Instant::now() + limit;
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::from(66);
    }
    let params = serde_json::from_slice::<Value>(&input).unwrap_or(Value::Null);
    // The index tools map the index file into memory, which an address-space cap would count: they read no
    // documents and their queries are bounded, so they run without it.
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    if !uncapped_tool(name) {
        limit_memory(memory_from(std::env::var(MEMORY_ENV).ok().as_deref()));
    }
    let result = call(&params, &Budget { deadline, limit });
    if !crate::mcp_write::claim_output() {
        // The watchdog of a write is reporting the timeout and will end the process.
        std::thread::sleep(Duration::from_secs(30));
        return ExitCode::from(75);
    }
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{result}").and_then(|_| out.flush()).is_err() {
        return ExitCode::from(74);
    }
    ExitCode::SUCCESS
}

/// Cap the address space of this process at `mb` megabytes (0: no cap). Allocations past it fail, which
/// stops the child; the server reports that as an error. Not every system enforces the limit.
#[cfg(unix)]
fn limit_memory(mb: u64) {
    if mb == 0 {
        return;
    }
    let bytes = mb.saturating_mul(1024 * 1024);
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit and setrlimit only read or write the struct passed to them. On failure the
    // current limit stays in place.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_AS, &mut lim) != 0 {
            return;
        }
        lim.rlim_cur = (bytes as libc::rlim_t).min(lim.rlim_max);
        libc::setrlimit(libc::RLIMIT_AS, &lim);
    }
}

#[cfg(not(unix))]
fn limit_memory(_mb: u64) {}

/// The time budget of one call in the child.
pub(crate) struct Budget {
    pub(crate) deadline: Instant,
    pub(crate) limit: Duration,
}

/// Handle one message; notifications (no `id`) get no reply.
fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    // Notifications (notifications/initialized, notifications/cancelled, ...) have no id and get no reply.
    let id = id?;
    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "fetlar", "title": "Fetlar", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            let mut all = tools();
            if let Some(list) = all.as_array_mut() {
                list.extend(crate::mcp_write::tools());
                list.extend(crate::index::mcp_tools());
                list.extend(crate::mcp_diff::tools());
                list.push(crate::mcp_edit::tool());
            }
            json!({ "tools": all })
        }
        "tools/call" => isolated_call(&params),
        _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tools() -> Value {
    let path = json!({
        "type": "string",
        "description": "Path to the .docx, .xlsx, .xls, .pptx, .csv, .tsv or .html file. Absolute, relative to the server's working directory, or starting with ~/."
    });
    let hidden = json!({
        "type": "boolean", "default": false,
        "description": "Include what the author hid: hidden slides, hidden sheets, rows and columns, and hidden text in Word."
    });
    let marks = json!({
        "type": "boolean", "default": false,
        "description": "Show what formatting and annotations say, which plain text loses: Word highlight, text colour, bold and italic; cell fills and font colours in Word tables and Excel (theme colours resolved, with a colour name such as red or green); comments and notes with author, date and the text or cell they are on; tracked insertions and deletions with author and date; conditional formatting that applies; dropdown lists of allowed values; hyperlink targets; picture alt text; equations as text. Markdown gets inline HTML (<mark data-color=\"yellow\">, <ins>, <del>) and markers such as [fill:FF0000 red] after a cell; JSON adds marks (character offsets into the block text), cell_marks and comments. Use it when the user asks about colours, highlights, status, comments, edits or dropdowns."
    });
    let diagrams = json!({
        "type": "string", "enum": ["on", "strict", "all", "off"], "default": "on",
        "description": "Flowcharts, connector diagrams and SmartArt read as numbered steps and links (on). strict keeps only links the file states or that touch; all also keeps links found by position even when unsure; off gives the scattered text as before."
    });
    json!([
        {
            "name": "describe_office_file",
            "title": "Describe an Office file",
            "description": "Quick overview of a Word, Excel, PowerPoint, CSV/TSV or HTML file without its full text: the kind, the pages (the document, each visible sheet or each visible slide) with their titles, how many tables and characters each has, and any warnings. Use it first on a large file to choose which pages to read.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": path, "hidden": hidden, "marks": marks },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "read_office_file",
            "title": "Read an Office file",
            "description": "Read a Word, Excel, PowerPoint, CSV/TSV or HTML file as Markdown (default), plain text or JSON, exactly as its author sees it: headings, real list numbers, tables, numbers as Excel displays them, footnotes, charts as data, speaker notes. Long output is returned in parts: when the text says it was cut, call again with the given offset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": path,
                    "format": {
                        "type": "string", "enum": ["markdown", "text", "json"], "default": "markdown",
                        "description": "markdown keeps headings and tables; text is plain; json gives pages and typed blocks with table rows."
                    },
                    "pages": {
                        "type": "string",
                        "description": "Only these pages, e.g. \"2\" or \"1-3,7\". Pages are sheets in Excel and slides in PowerPoint; a Word document is one page."
                    },
                    "notes": { "type": "boolean", "default": true, "description": "Include PowerPoint speaker notes." },
                    "slide_numbers": { "type": "boolean", "default": true, "description": "Include the slide numbers and dates PowerPoint slides show (on by default; footers are always read)." },
                    "hidden": hidden,
                    "marks": marks,
                    "formulas": {
                        "type": "boolean", "default": false,
                        "description": "Excel: show each cell's formula after its value, as the formula bar shows it (`3 ⟨=SUM(A1:B1)⟩`); json adds a formulas list to each table. Use it when the user asks how a number is calculated. Old .xls formulas are not read."
                    },
                    "diagrams": diagrams,
                    "normalize": {
                        "type": "string", "enum": ["none", "llm", "search"], "default": "none",
                        "description": "llm removes Arabic diacritics, tatweel and invisible characters; search also folds letter variants and digits."
                    },
                    "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Character offset to continue from after a cut." },
                    "max_chars": {
                        "type": "integer", "minimum": 1000, "maximum": MAX_CHARS_CEILING, "default": DEFAULT_MAX_CHARS,
                        "description": "Most characters to return in this call."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }
    ])
}

/// A tool result: text content, flagged as an error when the call failed.
fn content(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn call(params: &Value, budget: &Budget) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let res = match name {
        "describe_office_file" => describe(&args, budget),
        "read_office_file" => read(&args, budget),
        "compare_office_files" => crate::mcp_diff::call(&args, budget),
        "edit_office_file" => crate::mcp_edit::call(&args, budget),
        _ => crate::index::mcp_call(name, &args)
            .or_else(|| crate::mcp_write::call(name, &args, budget))
            .unwrap_or_else(|| Err(format!("Unknown tool: {name}"))),
    };
    match res {
        Ok(text) => content(text, false),
        Err(e) => content(e, true),
    }
}

fn path_arg(args: &Value) -> Result<PathBuf, String> {
    let p = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("`path` is required")?;
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return Ok(PathBuf::from(home).join(rest));
        }
    }
    Ok(PathBuf::from(p))
}

fn open(args: &Value, budget: &Budget) -> Result<(PathBuf, Document), String> {
    open_pages(args, budget, None)
}

/// Like [`open`]; a PowerPoint file is read only for the slides in `slides` (see `fetlar::read_bytes_pages`).
fn open_pages(
    args: &Value,
    budget: &Budget,
    slides: Option<&[(usize, usize)]>,
) -> Result<(PathBuf, Document), String> {
    let path = path_arg(args)?;
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let flag =
        |name: &str, default: bool| args.get(name).and_then(Value::as_bool).unwrap_or(default);
    let opts = Options {
        notes: flag("notes", true),
        slide_numbers: flag("slide_numbers", true),
        hidden: flag("hidden", false),
        marks: flag("marks", false),
        formulas: flag("formulas", false),
        diagrams: match args.get("diagrams").and_then(Value::as_str) {
            Some("off") => fetlar::DiagramMode::Off,
            Some("strict") => fetlar::DiagramMode::Strict,
            Some("all") => fetlar::DiagramMode::All,
            _ => fetlar::DiagramMode::On,
        },
        deadline: Some(budget.deadline),
        ..crate::base_options()
    };
    let format = fetlar::InputFormat::from_path(&path);
    let read = match (slides, format) {
        (Some(r), f) => fetlar::read_bytes_pages(data, f, &opts, r),
        (None, Some(f)) => fetlar::read_bytes_as(data, f, &opts),
        (None, None) => fetlar::read_bytes(data, &opts),
    };
    let doc = read.map_err(|e| match e {
        fetlar::Error::Timeout(_) => format!(
            "{}: reading took longer than {} s and was stopped. Set {TIMEOUT_ENV} to allow more time.",
            path.display(),
            secs(budget.limit)
        ),
        e => format!("{}: {e}", path.display()),
    })?;
    Ok((path, doc))
}

pub(crate) fn describe(args: &Value, budget: &Budget) -> Result<String, String> {
    let (path, doc) = open(args, budget)?;
    let opts_marks = args.get("marks").and_then(Value::as_bool).unwrap_or(false);
    let ro = RenderOptions::default();
    let unit = match doc.kind.as_str() {
        "xlsx" => "sheet",
        "pptx" => "slide",
        _ => "page",
    };
    let mut s = format!(
        "{} ({}), {} {}(s)\n",
        path.display(),
        doc.kind.as_str(),
        doc.pages.len(),
        unit
    );
    for p in &doc.pages {
        let one = Document {
            kind: doc.kind,
            pages: vec![p.clone()],
            warnings: Vec::new(),
        };
        let chars = one.to_markdown(&ro).chars().count();
        let tables = p.blocks.iter().filter(|b| b.is_table()).count();
        let diagrams = p
            .blocks
            .iter()
            .filter(|b| b.kind == fetlar::Kind::Diagram)
            .count();
        let diagrams = if diagrams > 0 {
            format!(", {diagrams} diagrams")
        } else {
            String::new()
        };
        let marked = if opts_marks {
            mark_summary(p)
        } else {
            String::new()
        };
        let title = p.title.clone().or_else(|| {
            p.blocks
                .iter()
                .find(|b| b.kind.as_str() == "heading" && !b.text.trim().is_empty())
                .map(|b| b.text.trim().chars().take(80).collect())
        });
        s.push_str(&format!(
            "- {unit} {}: {} ({} tables{diagrams}, {} chars{marked})\n",
            p.number,
            title.unwrap_or_else(|| "(untitled)".into()),
            tables,
            chars
        ));
    }
    for w in &doc.warnings {
        s.push_str(&format!("Warning: {w}\n"));
    }
    Ok(s)
}

/// What a page's formatting and annotations hold, for `describe_office_file` with `marks`: ", 3 highlighted, 2 comments".
fn mark_summary(p: &fetlar::Page) -> String {
    use fetlar::{ChangeKind, Extra};
    let (mut hl, mut col, mut ins, mut del, mut fills, mut colours, mut comments) =
        (0, 0, 0, 0, 0, 0, 0);
    let (mut lists, mut rules) = (0, 0);
    let mut text_marks = |ms: &[fetlar::TextMark]| {
        for m in ms {
            hl += usize::from(m.highlight.is_some());
            col += usize::from(m.color.is_some());
            match m.change.as_ref().map(|c| c.kind) {
                Some(ChangeKind::Ins) => ins += 1,
                Some(ChangeKind::Del) => del += 1,
                None => {}
            }
        }
    };
    for b in &p.blocks {
        text_marks(&b.marks);
        for c in &b.cell_marks {
            text_marks(c.marks());
            fills += usize::from(c.fill.is_some());
            colours += usize::from(c.color.is_some());
            rules += usize::from(c.rule().is_some());
        }
        match b.extra.as_deref() {
            Some(Extra::Comment(_)) => comments += 1,
            Some(Extra::Validation { .. }) => lists += 1,
            _ => {}
        }
    }
    let mut s = String::new();
    for (n, what) in [
        (hl, "highlighted"),
        (col, "coloured text"),
        (ins, "insertions"),
        (del, "deletions"),
        (fills, "filled cells"),
        (colours, "cells with coloured text"),
        (rules, "cells formatted by a rule"),
        (comments, "comments"),
        (lists, "validations"),
    ] {
        if n > 0 {
            s.push_str(&format!(", {n} {what}"));
        }
    }
    s
}

/// "1-3,7" -> pages to keep. Invalid input is an error the agent can fix.
fn page_filter(spec: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut v = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let a: usize = a.parse().map_err(|_| format!("bad page range: {part}"))?;
        let b: usize = b.parse().map_err(|_| format!("bad page range: {part}"))?;
        if a == 0 || b < a {
            return Err(format!("bad page range: {part}"));
        }
        v.push((a, b));
    }
    if v.is_empty() {
        return Err("`pages` is empty".into());
    }
    Ok(v)
}

/// The options of a `read_office_file` call that change its output, as the cache key sees them.
fn read_options_key(args: &Value) -> String {
    let mut s = format!("{:?}", crate::base_options());
    for name in [
        "pages",
        "normalize",
        "formulas",
        "format",
        "notes",
        "slide_numbers",
        "hidden",
        "marks",
        "diagrams",
    ] {
        s.push_str(&format!(
            "\n{name}={}",
            args.get(name).unwrap_or(&Value::Null)
        ));
    }
    s
}

pub(crate) fn read(args: &Value, budget: &Budget) -> Result<String, String> {
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let max = (args
        .get("max_chars")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_MAX_CHARS as u64) as usize)
        .clamp(1000, MAX_CHARS_CEILING);
    // The rendered text of an earlier call of this session, when the file and the options are the same.
    let options = read_options_key(args);
    let key = path_arg(args)
        .ok()
        .and_then(|p| crate::mcp_cache::key(&p, &options));
    if let Some(mut entry) = key.as_ref().and_then(crate::mcp_cache::open) {
        let total = entry.total();
        if let Some(out) = window_with(total, offset, max, |a, b| entry.chars(a, b)) {
            return Ok(out);
        }
    }
    let ranges = args
        .get("pages")
        .and_then(Value::as_str)
        .and_then(|spec| page_filter(spec).ok());
    let mut doc = match ranges.as_deref() {
        Some(r) => match open_pages(args, budget, Some(r)) {
            // Nothing matched: read it whole, for the error that lists the pages there are.
            Ok((_, d)) if d.pages.iter().any(|p| selected(r, p.number)) => d,
            Ok(_) => open(args, budget)?.1,
            Err(e) => return Err(e),
        },
        None => open(args, budget)?.1,
    };
    if let Some(spec) = args.get("pages").and_then(Value::as_str) {
        let ranges = page_filter(spec)?;
        let numbers: Vec<usize> = doc.pages.iter().map(|p| p.number).collect();
        doc.pages.retain(|p| selected(&ranges, p.number));
        if doc.pages.is_empty() {
            return Err(format!(
                "no pages match \"{spec}\". Pages are numbered by slide or sheet position, and slides or sheets \
                 without content are skipped; this file has {} pages: {}",
                numbers.len(),
                page_list(&numbers)
            ));
        }
    }
    let normalize = match args
        .get("normalize")
        .and_then(Value::as_str)
        .unwrap_or("none")
    {
        "none" => Normalize::None,
        "llm" => Normalize::Llm,
        "search" => Normalize::Search,
        other => return Err(format!("unknown normalize value: {other}")),
    };
    let ro = RenderOptions {
        normalize,
        md_tables: MdTables::Auto,
        formulas: args
            .get("formulas")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let text = match args
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("markdown")
    {
        "markdown" | "md" => doc.to_markdown(&ro),
        "text" | "txt" => doc.to_text(&ro),
        "json" => doc.to_json(false),
        other => return Err(format!("unknown format: {other}")),
    };
    drop(doc);
    let total = text.chars().count();
    if total > max {
        // Keep it for the next page, unless the file changed while it was read.
        if let Some(k) = &key {
            let again = path_arg(args)
                .ok()
                .and_then(|p| crate::mcp_cache::key(&p, &options));
            if again.is_some_and(|a| a.same(k)) {
                crate::mcp_cache::store(k, &text, total);
            }
        }
    }
    Ok(window_total(&text, total, offset, max))
}

fn selected(ranges: &[(usize, usize)], number: usize) -> bool {
    ranges.iter().any(|&(a, b)| (a..=b).contains(&number))
}

/// Characters [offset, offset + max) of `text`, with a note telling the agent how to continue.
#[cfg(test)]
fn window(text: &str, offset: usize, max: usize) -> String {
    window_total(text, text.chars().count(), offset, max)
}

fn window_total(text: &str, total: usize, offset: usize, max: usize) -> String {
    window_with(total, offset, max, |a, b| {
        Some(if a == 0 && b == total {
            text.to_string()
        } else {
            text.chars().skip(a).take(b - a).collect()
        })
    })
    .unwrap_or_default()
}

/// The reply for characters [offset, offset + max) of a text of `total` characters; `get(a, b)` gives
/// characters `[a, b)`. `None` when `get` cannot.
fn window_with(
    total: usize,
    offset: usize,
    max: usize,
    get: impl FnOnce(usize, usize) -> Option<String>,
) -> Option<String> {
    if offset == 0 && total <= max {
        return get(0, total);
    }
    if offset >= total {
        return Some(format!(
            "[Nothing left: the output has {total} characters.]"
        ));
    }
    let end = (offset + max).min(total);
    let part = get(offset, end)?;
    let mut s = String::new();
    if offset > 0 {
        s.push_str(&format!(
            "[Continuing from character {offset} of {total}.]\n\n"
        ));
    }
    s.push_str(&part);
    if end < total {
        s.push_str(&format!(
            "\n\n[Cut at character {end} of {total}. Call read_office_file again with offset={end} to continue, or use `pages` to read only some sheets or slides.]"
        ));
    }
    Some(s)
}

/// "1, 4-8, 10" for a sorted list of page numbers.
fn page_list(numbers: &[usize]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while let Some(&a) = numbers.get(i) {
        let mut j = i;
        while numbers
            .get(j + 1)
            .is_some_and(|&n| n == numbers.get(j).copied().unwrap_or(0) + 1)
        {
            j += 1;
        }
        let b = numbers.get(j).copied().unwrap_or(a);
        parts.push(if a == b {
            a.to_string()
        } else {
            format!("{a}-{b}")
        });
        i = j + 1;
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tools_that_read_no_document_skip_the_memory_cap() {
        assert!(uncapped_tool("search_office_files") && uncapped_tool("index_status"));
        for t in [
            "index_add_folder",
            "read_office_file",
            "describe_office_file",
            "write_office_file",
        ] {
            assert!(!uncapped_tool(t), "{t}");
        }
    }

    #[test]
    fn pages_parse() {
        assert_eq!(page_filter("1-3, 7").unwrap(), vec![(1, 3), (7, 7)]);
        assert!(page_filter("0").is_err());
        assert!(page_filter("3-1").is_err());
        assert!(page_filter("x").is_err());
    }

    #[test]
    fn window_cuts_and_continues() {
        let t = "é".repeat(2500);
        let a = window(&t, 0, 1000);
        assert!(a.contains("offset=1000"));
        let b = window(&t, 2000, 1000);
        assert!(b.starts_with("[Continuing from character 2000 of 2500.]"));
        assert!(!b.contains("Cut at"));
        assert_eq!(window("short", 0, 1000), "short");
    }

    #[test]
    fn limits_from_env_values() {
        assert_eq!(timeout_from(None), Duration::from_secs(60));
        assert_eq!(timeout_from(Some("5")), Duration::from_secs(5));
        assert_eq!(timeout_from(Some(" 0.5 ")), Duration::from_millis(500));
        for bad in ["0", "-3", "abc", "", "NaN", "inf"] {
            assert_eq!(timeout_from(Some(bad)), Duration::from_secs(60), "{bad}");
        }
        assert_eq!(memory_from(None), 4096);
        assert_eq!(memory_from(Some("512")), 512);
        assert_eq!(memory_from(Some("0")), 0);
        assert_eq!(memory_from(Some("lots")), 4096);
        assert_eq!(secs(Duration::from_secs(60)), "60");
        assert_eq!(secs(Duration::from_millis(1500)), "1.5");
    }

    #[cfg(unix)]
    #[test]
    fn child_past_its_limit_is_killed() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let t0 = Instant::now();
        assert!(matches!(
            run_child(cmd, Vec::new(), Duration::from_millis(200)),
            Outcome::TimedOut
        ));
        assert!(t0.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn crashed_child_is_reported_not_fatal() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf partial; kill -ABRT $$"]);
        match run_child(cmd, Vec::new(), Duration::from_secs(10)) {
            Outcome::Finished(status, out) => {
                assert!(!status.success());
                assert_eq!(out, b"partial");
            }
            _ => panic!("expected the child to finish"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn child_output_and_input_pass_through() {
        let cmd = Command::new("cat");
        match run_child(cmd, b"{\"x\":1}".to_vec(), Duration::from_secs(10)) {
            Outcome::Finished(status, out) => {
                assert!(status.success());
                assert_eq!(out, b"{\"x\":1}");
            }
            _ => panic!("expected the child to finish"),
        }
    }

    #[test]
    fn scratch_folders_of_a_killed_child_are_removed() {
        let tmp = std::env::temp_dir();
        let mine = tmp.join("fetlar-mcp-4000000001-abc");
        let other = tmp.join("fetlar-mcp-4000000002-abc");
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _c1 = Cleanup(mine.clone());
        let _c2 = Cleanup(other.clone());
        std::fs::create_dir_all(mine.join("x")).unwrap();
        std::fs::write(mine.join("x/picture-0"), b"p").unwrap();
        std::fs::create_dir_all(&other).unwrap();
        remove_scratch(4_000_000_001);
        remove_scratch(0);
        assert!(!mine.exists());
        assert!(other.exists(), "another child's folder stays");
    }

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_error() {
        assert!(handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = handle(&json!({"jsonrpc":"2.0","id":7,"method":"nope"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }
}
