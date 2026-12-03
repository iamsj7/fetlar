//! The parts of `fetlar index` and `fetlar search` that go beyond the index itself: saved searches, the
//! nightly update schedule, and the folders an AI tool may add. The logic is in `fetlar-index`; this is the
//! command line, its text and JSON output, and the `index_add_folder` MCP tool.

use crate::index::{fail, print_json, Failure};
use clap::Subcommand;
use fetlar_index::allow;
use fetlar_index::schedule::{self, Host, Mechanism, Spec, SystemRunner, TimeOfDay};
use fetlar_index::{IndexStore, OpenMode, UpdateOptions};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Subcommand)]
pub enum ScheduleCmd {
    /// Update the index by itself every night (installs a task for you only)
    On {
        /// The time of day, 24-hour clock
        #[arg(long, value_name = "HH:MM", default_value = "02:30")]
        at: String,
        /// For tests: another name for the task
        #[arg(long, hide = true, default_value = schedule::LABEL)]
        label: String,
    },
    /// Stop the nightly update and remove its task
    Off {
        #[arg(long, hide = true, default_value = schedule::LABEL)]
        label: String,
    },
    /// Whether it is on, and when it runs
    Status {
        #[arg(long)]
        json: bool,
        #[arg(long, hide = true, default_value = schedule::LABEL)]
        label: String,
    },
}

pub fn schedule_cmd(dir: &Path, cmd: ScheduleCmd) -> Result<(), Failure> {
    let runner = SystemRunner;
    let host = Host::detect(&runner).map_err(fail)?;
    match cmd {
        ScheduleCmd::On { at, label } => {
            let at = TimeOfDay::parse(&at).map_err(fail)?;
            let exe = std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .map_err(|e| (74, format!("cannot find the fetlar program: {e}")))?;
            let index_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            let mut spec = Spec::new(exe, index_dir, at);
            spec.label = label;
            let st = schedule::install(&host, &spec).map_err(fail)?;
            match st.crontab_line {
                Some(line) => println!(
                    "This computer has no systemd user timer, so nothing was installed. To update every night at {at}, add this line with `crontab -e`:\n{line}"
                ),
                None => println!("{}", status_line(&st)),
            }
        }
        ScheduleCmd::Off { label } => {
            if schedule::remove(&host, &label).map_err(fail)? {
                println!("The nightly update is off. Its task was removed.");
            } else {
                println!("The nightly update was not on.");
            }
        }
        ScheduleCmd::Status { json, label } => {
            let st = schedule::status(&host, &label).map_err(fail)?;
            if json {
                print_json(&st);
            } else {
                println!("{}", status_line(&st));
            }
        }
    }
    Ok(())
}

fn status_line(st: &schedule::Status) -> String {
    if !st.installed {
        return if st.mechanism == Mechanism::Cron {
            "Nightly update: off (this computer has no systemd user timer; use a crontab line, see `fetlar index schedule on`)".into()
        } else {
            "Nightly update: off".into()
        };
    }
    let mut s = format!(
        "Nightly update: on, every night at {} ({}",
        st.at.as_deref().unwrap_or("?"),
        st.mechanism.name()
    );
    if st.active == Some(false) {
        s.push_str(", but not switched on: run `fetlar index schedule on` again");
    }
    s.push(')');
    if let Some(d) = &st.index_dir {
        s.push_str(&format!(
            "\nIndex: {}",
            crate::safe(&d.display().to_string())
        ));
    }
    s
}

/// `fetlar index mcp-allow`.
pub fn mcp_allow_cmd(
    dir: &Path,
    path: Option<PathBuf>,
    list: bool,
    remove: Option<PathBuf>,
    json: bool,
) -> Result<(), Failure> {
    let actions = usize::from(path.is_some()) + usize::from(list) + usize::from(remove.is_some());
    if actions > 1 {
        return Err((
            2,
            "give one of: a folder to allow, --list or --remove".into(),
        ));
    }
    if let Some(p) = remove {
        // Removing never creates an index.
        let gone = allow::remove_root(dir, &p).map_err(fail)?;
        println!(
            "{}",
            if gone {
                "AI tools can no longer add folders inside it."
            } else {
                "That folder was not on the list."
            }
        );
        return Ok(());
    }
    if let Some(p) = path {
        // The settings live in the index folder, which is made (empty) if it does not exist yet.
        IndexStore::open(dir, OpenMode::Create).map_err(fail)?;
        let root = allow::add_root(dir, &p).map_err(fail)?;
        println!(
            "AI tools may now add folders inside {} to the index.",
            crate::safe(&root.display().to_string())
        );
        return Ok(());
    }
    let roots = allow::roots(dir).map_err(fail)?;
    if json {
        print_json(&json!({ "allowed_roots": roots }));
    } else if roots.is_empty() {
        println!("No folders are allowed: AI tools cannot add folders. Allow one with `fetlar index mcp-allow <folder>`.");
    } else {
        for r in roots {
            println!("{}", crate::safe(&r.display().to_string()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------- MCP

pub fn mcp_tool() -> Value {
    json!({
        "name": "index_add_folder",
        "title": "Add a folder to the search index",
        "description": "Add a folder to the user's search index and index it, so search_office_files finds its Word, Excel, PowerPoint, CSV and HTML files. Works only for a folder inside one the user has allowed for AI tools (in the Fetlar app: Settings, Search; or `fetlar index mcp-allow`); anything else is refused with the reason. Give the full path. Links that lead outside an allowed folder, `..`, system folders and the index itself are refused. Nothing is changed in the files.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Full path of the folder to add." },
                "name": { "type": "string", "description": "A short name for it (default: the folder's name)." }
            },
            "required": ["path"],
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
    })
}

/// The most of the call's time the indexing may take; a bigger folder is added and finished later.
const INDEX_BUDGET: Duration = Duration::from_secs(40);

/// How long the indexing works, and how long to wait for it to report, inside a call that is stopped after
/// `call_limit`: always a margin short of the limit, so the answer gets out before the call is killed.
fn index_times(call_limit: Duration) -> (Duration, Duration) {
    let margin = (call_limit / 5)
        .max(Duration::from_secs(5))
        .min(call_limit / 2);
    let work = INDEX_BUDGET.min(call_limit.saturating_sub(margin));
    (work, work + margin / 2)
}

pub fn mcp_add_folder(args: &Value) -> Result<String, String> {
    add_folder(args).map_err(memory_hint)
}

/// Opening the index or starting its threads under the server's address-space cap fails with a bare
/// system error ("Resource temporarily unavailable", "Cannot allocate memory"); say what to change.
fn memory_hint(e: String) -> String {
    let low = e.to_lowercase();
    if [
        "resource temporarily unavailable",
        "cannot allocate memory",
        "out of memory",
        "os error 11",
        "os error 12",
    ]
    .iter()
    .any(|s| low.contains(s))
    {
        format!(
            "Indexing needs more memory than this server allows ({e}). Raise FETLAR_MCP_MAX_MEMORY_MB, or run \
             `fetlar index update` in a terminal."
        )
    } else {
        e
    }
}

fn add_folder(args: &Value) -> Result<String, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| !p.trim().is_empty())
        .ok_or("`path` is required")?;
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.trim().is_empty());
    let dir = fetlar_index::resolve_dir(None).map_err(|e| e.to_string())?;
    let folder = allow::check_folder(&dir, Path::new(path)).map_err(|e| e.to_string())?;
    let mut store = IndexStore::open(&dir, OpenMode::Existing).map_err(|e| e.to_string())?;
    let f = store
        .add_folder(&folder, name, &[])
        .map_err(|e| e.to_string())?;
    let (work, wait) = index_times(crate::mcp::timeout());
    let stop_at = std::time::Instant::now() + work;
    let (tx, rx) = std::sync::mpsc::channel();
    let only = f.name.clone();
    let worker = std::thread::Builder::new()
        .stack_size(crate::STACK_SIZE)
        .spawn(move || {
            let opts = UpdateOptions {
                // The call runs under the server's memory cap, which counts every thread's stack.
                threads: 2,
                stack_bytes: crate::STACK_SIZE,
                // Files started before the cut are kept; the rest wait for the next call or update. A file
                // that cannot be read in the time is left out until a longer limit allows it.
                stop_at: Some(stop_at),
                timeout: work,
                max_inflight_bytes: crate::index::memory(),
                ..UpdateOptions::default()
            };
            let _ = tx.send(store.update(&opts, Some(&only), None));
        })
        .map_err(|e| e.to_string())?;
    let _ = &worker;
    match rx.recv_timeout(wait) {
        Ok(Ok(r)) if r.deferred > 0 => Ok(format!(
            "Added {} ({}). {} files indexed so far, {} skipped; {} more are left. Call index_add_folder again with the same folder to go on (what is done is kept), or they are read at the next update (`fetlar index update`, or the Fetlar app).",
            f.name,
            f.path.display(),
            r.added + r.updated + r.unchanged,
            r.skipped,
            r.deferred
        )),
        Ok(Ok(r)) => Ok(format!(
            "Added {} ({}). {} files indexed, {} skipped.",
            f.name,
            f.path.display(),
            r.added + r.updated + r.unchanged,
            r.skipped
        )),
        Ok(Err(e)) => Ok(format!(
            "Added {} ({}), but indexing it stopped: {e}. It will be read at the next update.",
            f.name,
            f.path.display()
        )),
        Err(_) => Ok(format!(
            "Added {} ({}). It is large: indexing did not finish in {} seconds and will continue at the next update (`fetlar index update`, or the Fetlar app).",
            f.name,
            f.path.display(),
            work.as_secs()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_out_of_memory_says_which_setting_to_raise() {
        let m = memory_hint("Resource temporarily unavailable (os error 11)".into());
        assert!(
            m.contains("FETLAR_MCP_MAX_MEMORY_MB") && m.contains("memory"),
            "{m}"
        );
        assert_eq!(memory_hint("no such folder".into()), "no such folder");
    }

    #[test]
    fn indexing_stops_a_margin_before_the_call_is_killed() {
        let secs = Duration::from_secs;
        // The default 60 s: the usual 40 s of work, answered well before 60.
        let (work, wait) = index_times(secs(60));
        assert_eq!(work, secs(40));
        assert!(wait <= secs(60) - Duration::from_secs(5));
        // A shorter limit gives less work, always with room left.
        for limit in [secs(10), secs(20), Duration::from_millis(1500), secs(1)] {
            let (work, wait) = index_times(limit);
            assert!(work < limit && wait < limit, "{limit:?}: {work:?} {wait:?}");
            assert!(work >= Duration::from_millis(1), "{limit:?}");
        }
        // A long limit does not make the work longer than its own cap.
        assert_eq!(index_times(secs(3600)).0, INDEX_BUDGET);
    }
}
