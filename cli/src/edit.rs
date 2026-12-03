//! `fetlar edit FILE ... -o OUT`: change text in a Word or PowerPoint file, or cells in an Excel file, in place.

use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser};
use fetlar::edit::{edit, parse_script, Applied, CellValue, Edit, EditOptions, EditReport};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

type Failure = crate::write::Failure;

/// Change one thing in a real document without breaking the rest: a date in a contract, a figure in a
/// budget, a word on a slide.
///
/// Word (.docx, .docm): replace text (formatting kept), insert a paragraph or a table row, delete a paragraph,
/// add a comment, accept or reject all tracked changes. Every text edit is a TRACKED CHANGE (with an author
/// and date) unless --no-track, so a person can review it in Word.
/// Excel (.xlsx, .xlsm): set a cell's value or formula; its style and number format stay. Excel recalculates
/// when it opens the file.
/// PowerPoint (.pptx, .pptm): replace text in slides, tables and speaker notes, formatting kept. PowerPoint has
/// no tracked changes, so the edit is direct (the report says so).
///
/// Everything outside the edit stays as it was: untouched parts of the file are copied byte for byte, and
/// inside a changed part only the changed paragraph, row or cell is written again. Matching is exact and
/// case-sensitive on the text people see (deleted text, field codes and hidden text are not matched), may
/// cross runs of different formatting, and never crosses a paragraph.
///
/// The edits apply one after the other and are all-or-nothing: if one can't be applied (no match, more than
/// one paragraph for --insert-after, a wrong --expect), nothing is written (exit 65). The report lists what
/// each edit did, then what `fetlar diff` finds between the old and the new file (Word and Excel).
///
///   fetlar edit contract.docx --replace "30 days" "45 days" -o contract-v2.docx
///   fetlar edit budget.xlsx --set "Budget!C14=125000" --set "B3==SUM(B1:B2)" --in-place
///   fetlar edit deck.pptx --replace 2025 2026 --slide 4 -o deck-2026.pptx
///   fetlar edit letter.docx --edits changes.json --author "Sara" -o letter-v2.docx
///
/// --edits takes a JSON list of edits (the same as the MCP tool): [{"op":"replace","find":"a","with":"b"},
/// {"op":"set","cell":"B3","value":125000}, {"op":"insert_paragraph_after","find":"x","text":"y"},
/// {"op":"delete_paragraph","find":"x"}, {"op":"insert_row_after","find":"x","cells":["a","b"]},
/// {"op":"comment","find":"x","text":"note"}, {"op":"accept_changes"}, {"op":"reject_changes"}]. Edits from
/// --edits come first, then the flags, in the order they are given.
///
/// The output is written to a temporary file next to OUT and renamed when complete, so a failed edit never
/// leaves a partial file or destroys an existing one.
#[derive(Parser)]
#[command(
    name = "fetlar edit",
    version,
    after_help = "Exit codes: 0 done, 2 bad command line, 65 an edit can't be applied (no match, ambiguous, wrong --expect, a kind of edit the file doesn't take, a signed file without --force), 66 the file can't be opened, 74 the output can't be written, 75 over a safety limit or --timeout."
)]
struct Args {
    /// The file to edit: .docx, .docm, .xlsx, .xlsm, .pptx or .pptm
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// Output file; `-` writes to stdout
    #[arg(short, long, value_name = "OUT")]
    output: Option<PathBuf>,

    /// Edit FILE itself: a temporary file is written next to it, then renamed over it
    #[arg(long, conflicts_with = "output")]
    in_place: bool,

    /// Replace every match of OLD with NEW (Word, PowerPoint)
    #[arg(long, num_args = 2, value_names = ["OLD", "NEW"], action = clap::ArgAction::Append)]
    replace: Vec<String>,

    /// With --replace (the one before it): fail unless there are exactly N matches
    #[arg(long, value_name = "N", action = clap::ArgAction::Append)]
    expect: Vec<usize>,

    /// Excel: set a cell, "Sheet!B3=125000", "B3==SUM(B1:B2)" (a formula), "B3='007" (text; a number is a
    /// number, TRUE and FALSE are booleans, anything else is text)
    #[arg(long, value_name = "REF=VALUE", action = clap::ArgAction::Append)]
    set: Vec<String>,

    /// Word: a new paragraph after the one paragraph that contains TEXT
    #[arg(long, num_args = 2, value_names = ["TEXT", "NEW"], action = clap::ArgAction::Append)]
    insert_after: Vec<String>,

    /// Word: delete the one paragraph that contains TEXT
    #[arg(long, value_name = "TEXT", action = clap::ArgAction::Append)]
    delete_paragraph: Vec<String>,

    /// Word: a table row after the one row that contains TEXT; CELLS are separated by | (write \| for a bar)
    #[arg(long, num_args = 2, value_names = ["TEXT", "CELLS"], action = clap::ArgAction::Append)]
    insert_row_after: Vec<String>,

    /// Word: a comment on the first match of TEXT
    #[arg(long, num_args = 2, value_names = ["TEXT", "NOTE"], action = clap::ArgAction::Append)]
    comment: Vec<String>,

    /// Word: accept every tracked change
    #[arg(long)]
    accept_changes: bool,

    /// Word: reject every tracked change
    #[arg(long)]
    reject_changes: bool,

    /// PowerPoint: limit --replace to slide N (from 1)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(usize))]
    slide: Option<usize>,

    /// PowerPoint: limit --replace to speaker notes
    #[arg(long)]
    notes: bool,

    /// A JSON file with a list of edits (`-` reads stdin)
    #[arg(long, value_name = "EDITS.json")]
    edits: Option<PathBuf>,

    /// Word: make plain edits instead of tracked changes
    #[arg(long)]
    no_track: bool,

    /// The author of tracked changes and comments
    #[arg(long, value_name = "NAME", default_value = "Fetlar")]
    author: String,

    /// Say what would change; write nothing
    #[arg(long)]
    dry_run: bool,

    /// Edit a digitally signed file anyway (its signature will no longer be valid)
    #[arg(long)]
    force: bool,

    /// Report format: text (on stderr) or json (on stdout, or on stderr when the file goes to stdout)
    #[arg(short = 'f', long, value_parser = ["text", "json"], default_value = "text")]
    format: String,

    /// Give up after this many seconds (exit code 75)
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,
}

/// Whether the arguments after `edit` are meant for the editor (used when a regular file named `edit`
/// exists).
pub(crate) fn is_edit_call(rest: &[OsString]) -> bool {
    rest.iter().any(|a| {
        let Some(a) = a.to_str() else { return false };
        a.starts_with("-o")
            || a.starts_with("--output")
            || a == "--in-place"
            || a == "--dry-run"
            || a == "--replace"
            || a.starts_with("--set")
            || a == "--insert-after"
            || a == "--delete-paragraph"
            || a == "--insert-row-after"
            || a == "--comment"
            || a == "--accept-changes"
            || a == "--reject-changes"
            || a.starts_with("--edits")
    })
}

pub(crate) fn run(args: Vec<OsString>) -> ExitCode {
    let matches = Args::command()
        .get_matches_from(std::iter::once(OsString::from("fetlar edit")).chain(args));
    let a = match Args::from_arg_matches(&matches) {
        Ok(a) => a,
        Err(e) => e.exit(),
    };
    match go(&a, &matches) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            let shown: Vec<String> = msg.lines().map(crate::safe).collect();
            eprintln!("fetlar: {}", shown.join("\n"));
            ExitCode::from(code)
        }
    }
}

fn code_of(e: &fetlar::Error) -> u8 {
    match e {
        fetlar::Error::TooLarge(_) | fetlar::Error::Timeout(_) => 75,
        fetlar::Error::Io { .. } => 74,
        _ => 65,
    }
}

/// `a|b|c` into cells; `\|` is a bar in a cell.
fn split_cells(s: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                if let Some(last) = cells.last_mut() {
                    last.push('|');
                }
            }
            '|' => cells.push(String::new()),
            _ => {
                if let Some(last) = cells.last_mut() {
                    last.push(c);
                }
            }
        }
    }
    cells
}

/// `REF=VALUE` into a cell and its value.
pub(crate) fn parse_set(s: &str) -> Result<Edit, String> {
    // The first `=` (or `:'`) outside a quoted sheet name splits the address from the value.
    let mut in_quote = false;
    let mut at = None;
    for (i, c) in s.char_indices() {
        match c {
            '\'' => in_quote = !in_quote,
            '=' if !in_quote => {
                at = Some((i, 1, false));
                break;
            }
            ':' if !in_quote && s.get(i + 1..).is_some_and(|r| r.starts_with('\'')) => {
                at = Some((i, 1, true));
                break;
            }
            _ => {}
        }
    }
    let Some((i, skip, text_marker)) = at else {
        return Err(format!(
            "--set \"{s}\": write it as REF=VALUE, for example \"Budget!C14=125000\""
        ));
    };
    let cell = s.get(..i).unwrap_or("").trim().to_string();
    let rest = s.get(i + skip..).unwrap_or("");
    let value = if text_marker {
        CellValue::Text(rest.strip_prefix('\'').unwrap_or(rest).to_string())
    } else if let Some(f) = rest.strip_prefix('=') {
        CellValue::Formula(f.to_string())
    } else if let Some(t) = rest.strip_prefix('\'') {
        CellValue::Text(t.to_string())
    } else if rest.eq_ignore_ascii_case("true") {
        CellValue::Bool(true)
    } else if rest.eq_ignore_ascii_case("false") {
        CellValue::Bool(false)
    } else if let Some(n) = rest.trim().parse::<f64>().ok().filter(|n| n.is_finite()) {
        CellValue::Number(n)
    } else {
        CellValue::Text(rest.to_string())
    };
    Ok(Edit::Set { cell, value })
}

/// The values of a flag with their position on the command line (a flag with two values counts at its first).
fn at(m: &ArgMatches, id: &str, per: usize) -> Vec<usize> {
    m.indices_of(id)
        .map(|v| v.step_by(per).collect())
        .unwrap_or_default()
}

fn build_edits(a: &Args, m: &ArgMatches) -> Result<Vec<Edit>, Failure> {
    let mut out: Vec<Edit> = Vec::new();
    if let Some(p) = &a.edits {
        let raw = if p.as_os_str() == "-" {
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin(), &mut b)
                .map_err(|e| (66, format!("stdin: {e}")))?;
            b
        } else {
            std::fs::read(p).map_err(|e| (66, format!("edits {}: {e}", p.display())))?
        };
        let raw = crate::write::json_bytes(&raw, &p.to_string_lossy())?;
        let text = std::str::from_utf8(raw)
            .map_err(|_| (65, "the edits file is not UTF-8".to_string()))?;
        out = parse_script(text).map_err(|e| (65, e.to_string()))?;
    }
    // The edits of the flags, in the order of the command line.
    let mut flagged: Vec<(usize, Edit)> = Vec::new();
    let replace_at = at(m, "replace", 2);
    let expect_at = at(m, "expect", 1);
    for (k, pair) in a.replace.chunks(2).enumerate() {
        let (Some(find), Some(with)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let pos = replace_at.get(k).copied().unwrap_or(0);
        let next = replace_at.get(k + 1).copied().unwrap_or(usize::MAX);
        // --expect belongs to the --replace before it.
        let expect = expect_at
            .iter()
            .position(|e| *e > pos && *e < next)
            .and_then(|i| a.expect.get(i).copied());
        flagged.push((
            pos,
            Edit::Replace {
                find: find.clone(),
                with: with.clone(),
                expect,
                slide: a.slide,
                notes: a.notes,
            },
        ));
    }
    if a.expect.len() > a.replace.len() / 2 {
        return Err((2, "--expect needs a --replace before it".into()));
    }
    for (k, s) in a.set.iter().enumerate() {
        let pos = at(m, "set", 1).get(k).copied().unwrap_or(0);
        flagged.push((pos, parse_set(s).map_err(|e| (2, e))?));
    }
    for (k, pair) in a.insert_after.chunks(2).enumerate() {
        let pos = at(m, "insert_after", 2).get(k).copied().unwrap_or(0);
        if let (Some(f), Some(t)) = (pair.first(), pair.get(1)) {
            flagged.push((
                pos,
                Edit::InsertParagraphAfter {
                    find: f.clone(),
                    text: t.clone(),
                },
            ));
        }
    }
    for (k, f) in a.delete_paragraph.iter().enumerate() {
        let pos = at(m, "delete_paragraph", 1).get(k).copied().unwrap_or(0);
        flagged.push((pos, Edit::DeleteParagraph { find: f.clone() }));
    }
    for (k, pair) in a.insert_row_after.chunks(2).enumerate() {
        let pos = at(m, "insert_row_after", 2).get(k).copied().unwrap_or(0);
        if let (Some(f), Some(c)) = (pair.first(), pair.get(1)) {
            flagged.push((
                pos,
                Edit::InsertRowAfter {
                    find: f.clone(),
                    cells: split_cells(c),
                },
            ));
        }
    }
    for (k, pair) in a.comment.chunks(2).enumerate() {
        let pos = at(m, "comment", 2).get(k).copied().unwrap_or(0);
        if let (Some(f), Some(t)) = (pair.first(), pair.get(1)) {
            flagged.push((
                pos,
                Edit::Comment {
                    find: f.clone(),
                    text: t.clone(),
                },
            ));
        }
    }
    if a.accept_changes {
        flagged.push((
            at(m, "accept_changes", 1).first().copied().unwrap_or(0),
            Edit::AcceptChanges,
        ));
    }
    if a.reject_changes {
        flagged.push((
            at(m, "reject_changes", 1).first().copied().unwrap_or(0),
            Edit::RejectChanges,
        ));
    }
    flagged.sort_by_key(|(p, _)| *p);
    out.extend(flagged.into_iter().map(|(_, e)| e));
    if out.is_empty() {
        return Err((
            2,
            "nothing to edit: give --replace, --set, --insert-after, --delete-paragraph, --insert-row-after, --comment, --accept-changes, --reject-changes or --edits (see `fetlar edit --help`)".into(),
        ));
    }
    Ok(out)
}

fn op_name(e: &Edit) -> &'static str {
    match e {
        Edit::Replace { .. } => "replace",
        Edit::Set { .. } => "set",
        Edit::InsertParagraphAfter { .. } => "insert_paragraph_after",
        Edit::DeleteParagraph { .. } => "delete_paragraph",
        Edit::InsertRowAfter { .. } => "insert_row_after",
        Edit::Comment { .. } => "comment",
        Edit::AcceptChanges => "accept_changes",
        Edit::RejectChanges => "reject_changes",
        _ => "edit",
    }
}

/// One line for what an edit did.
pub(crate) fn describe(e: Option<&Edit>, a: &Applied) -> String {
    let what = match e {
        Some(Edit::Replace { .. }) => format!("{} replaced in {}", a.count, a.location),
        Some(Edit::Set { .. }) => format!("set {}", a.location),
        Some(Edit::InsertParagraphAfter { .. }) => format!("inserted a paragraph {}", a.location),
        Some(Edit::DeleteParagraph { .. }) => format!("deleted {}", a.location),
        Some(Edit::InsertRowAfter { .. }) => format!("inserted a table row {}", a.location),
        Some(Edit::Comment { .. }) => format!("commented on {}", a.location),
        Some(Edit::AcceptChanges) => format!(
            "accepted {} tracked change{}",
            a.count,
            if a.count == 1 { "" } else { "s" }
        ),
        Some(Edit::RejectChanges) => format!(
            "rejected {} tracked change{}",
            a.count,
            if a.count == 1 { "" } else { "s" }
        ),
        _ => format!("{} ({})", a.location, a.count),
    };
    format!("edit {}: {what}", a.edit)
}

/// What `fetlar diff` finds between the old and the new file (Word and Excel); `None` for the rest.
pub(crate) fn compare(
    old: &[u8],
    new: &[u8],
    deadline: Option<Instant>,
) -> Option<fetlar::diff::DiffReport> {
    let opts = fetlar::diff::DiffOptions {
        read: fetlar::Options {
            deadline,
            ..fetlar::Options::default()
        },
        ..fetlar::diff::DiffOptions::default()
    };
    fetlar::diff::diff_bytes(old.to_vec(), new.to_vec(), &opts).ok()
}

fn go(a: &Args, m: &ArgMatches) -> Result<(), Failure> {
    let name = a.file.to_string_lossy().into_owned();
    let edits = build_edits(a, m)?;
    let out = match (&a.output, a.in_place) {
        (Some(o), _) => Some(o.clone()),
        (None, true) => Some(a.file.clone()),
        (None, false) => None,
    };
    if out.is_none() && !a.dry_run {
        return Err((
            2,
            "give -o OUT (where the edited file goes) or --in-place; --dry-run only reports".into(),
        ));
    }
    let bytes = std::fs::read(&a.file).map_err(|e| (66, format!("{name}: {e}")))?;
    let ext = a
        .file
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase());
    if matches!(ext.as_deref(), Some("docm" | "xlsm" | "pptm")) {
        eprintln!("fetlar: this file can hold macros; they are kept unchanged and not checked.");
    }
    let deadline = a.timeout.map(|s| Instant::now() + Duration::from_secs(s));
    let opts = EditOptions {
        track: !a.no_track,
        author: a.author.clone(),
        date: None,
        force: a.force,
        limits: fetlar::Limits::default(),
        deadline,
    };
    let (new, report) =
        edit(&bytes, None, &edits, &opts).map_err(|e| (code_of(&e), format!("{name}: {e}")))?;
    let diff = compare(&bytes, &new, deadline);
    print_report(
        a,
        &edits,
        &report,
        diff.as_ref(),
        out.as_deref().map(|o| o.as_os_str() == "-"),
    );
    if a.dry_run {
        return Ok(());
    }
    let Some(out) = out else { return Ok(()) };
    let out_name = out.to_string_lossy().into_owned();
    let crate::write::Output { mut sink, temp } = crate::write::open_output(&out, &out_name)?;
    let result = sink
        .write_all(&new)
        .and_then(|()| sink.flush())
        .map_err(|e| (74, format!("{out_name}: {e}")));
    drop(sink);
    crate::write::finish_output(result, false, temp, &out_name)
}

fn print_report(
    a: &Args,
    edits: &[Edit],
    r: &EditReport,
    diff: Option<&fetlar::diff::DiffReport>,
    to_stdout: Option<bool>,
) {
    let lines: Vec<String> = r
        .applied
        .iter()
        .map(|ap| describe(edits.get(ap.edit.saturating_sub(1)), ap))
        .collect();
    if a.format == "json" {
        let items: Vec<Value> = r
            .applied
            .iter()
            .map(|ap| {
                json!({
                    "edit": ap.edit,
                    "op": edits.get(ap.edit.saturating_sub(1)).map_or("edit", op_name),
                    "location": ap.location,
                    "count": ap.count,
                })
            })
            .collect();
        let diff_json: Value = diff
            .and_then(|d| serde_json::from_str(&d.to_json(false)).ok())
            .unwrap_or(Value::Null);
        let v = json!({
            "file": a.file.to_string_lossy(),
            "dry_run": a.dry_run,
            "tracked": r.tracked,
            "author": a.author,
            "edits": items,
            "notes": r.notes,
            "summary": diff.map(|d| d.summary()),
            "diff": diff_json,
        });
        let text = serde_json::to_string_pretty(&v).unwrap_or_default();
        if to_stdout == Some(true) {
            eprintln!("{text}");
        } else {
            println!("{text}");
        }
        return;
    }
    for l in &lines {
        eprintln!("{}", crate::safe(l));
    }
    if r.tracked {
        eprintln!(
            "The edits are tracked changes by {}: review them in Word, or run `fetlar edit FILE --accept-changes`.",
            crate::safe(&a.author)
        );
    }
    for n in &r.notes {
        eprintln!("{}", crate::safe(n));
    }
    if let Some(d) = diff {
        eprintln!("Compared with the original: {}", d.summary());
    }
    if a.dry_run {
        eprintln!("Dry run: nothing was written.");
    }
}
