//! `fetlar fill TEMPLATE DATA.json -o OUT`: fill a Word or Excel template with data.

use clap::{Parser, ValueEnum};
use fetlar::template::{FillOptions, FillReport, ImageAccess, Missing, Template};
use rayon::prelude::*;
use serde_json::Value;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Clone, Copy, ValueEnum)]
enum Miss {
    Error,
    Leave,
    Empty,
}

/// Fill a Word (.docx) or Excel (.xlsx) template with data from JSON.
///
/// The template is an ordinary file with {{placeholders}} typed where the data goes:
///
///   {{name}}  {{customer.address.city}}  {{items.0.name}}  {{.}} (the current item)  {{$.company}} (the data)
///   {{@index}} {{@number}} {{@first}} {{@last}} {{@count}} {{@today}}      loop numbers and today's date
///   {{amount | number:"#,##0.00"}}   {{date | date:"dd/mm/yyyy"}}   {{date | hijri:"d mmmm yyyy"}}
///   {{n | digits:"arabic"}}   {{x | upper}}   {{x | default:"-"}}   {{tags | join:", "}}   {{paid | yesno:"yes":"no"}}
///   {{#items}} ... {{/items}}          repeat a row, a block of rows or paragraphs, or text
///   {{?paid}} ... {{else}} ... {{/paid}}   {{^paid}} ... {{/paid}}   {{?total > 1000}} ...      show or skip
///   {{%logo | width:"4cm"}}            a picture (Word only)
///   {{! comment }}    \{{ a literal {{
///
/// Word: a placeholder may be split over runs by Word; it takes the formatting of its first run. Tags work in
/// the body, tables (also nested), headers, footers, footnotes and text boxes. Put {{#items}} and {{/items}}
/// in a table row (one cell each, or both in one cell) to repeat the row, or in paragraphs of their own to
/// repeat what is between them. Excel: put {{#items}} in a cell of the first row to repeat and {{/items}} in
/// a cell of the last; everything below moves down and the formulas, merged cells, conditional formats,
/// validations, defined names, tables, charts and print areas that point at moved rows follow. A cell that is
/// only {{value}} gets a number, a boolean or a date (an ISO text such as 2026-03-01), not text.
///
/// Warnings (a {{ in a header, note or sheet name, which is not filled; references to files outside the
/// template) are printed on stderr; --strip-external removes or refuses the external references.
///
/// Excel formulas in a repeated row follow Excel's fill-down rule: a relative row reference moves down with each
/// copy (a running balance `=C2+B3` becomes `=C3+B4` in the next copy), a $-absolute row never moves.
///
/// Data is never executed: a value is escaped, never read as markup, a formula or a placeholder.
///
/// --each: with `--each items` the data's `items` array makes one file per item (a mail merge); OUT is the
/// folder, files are named by --name (default `{index}`, 1-based and zero-padded; `{field}` is any field of the
/// item). The rest of the data is available to every file; the item's fields come first. Files are written to a
/// hidden folder inside OUT and moved in place when every one succeeded.
///
/// The output is written to a temporary file next to OUT and renamed when complete, so a failed fill never
/// leaves a partial file or destroys an existing one.
#[derive(Parser)]
#[command(
    name = "fetlar fill",
    version,
    after_help = "Exit codes: 0 success, 2 bad command line, 3 the template uses something not supported (macros, Strict XML), 65 the template or data is not valid or has a placeholder without data, 66 an input can't be opened, 74 the output can't be written, 75 over a safety limit or --timeout."
)]
struct Args {
    /// The template: a .docx or .xlsx file
    #[arg(value_name = "TEMPLATE")]
    template: PathBuf,

    /// The data: a JSON file (`-` reads stdin)
    #[arg(value_name = "DATA.json", required_unless_present = "names")]
    data: Option<PathBuf>,

    /// Output file; `-` writes to stdout. With --each: the folder
    #[arg(short, long, value_name = "OUT", required_unless_present = "names")]
    output: Option<PathBuf>,

    /// One file per item of the array at this path of the data (`items`, `report.rows`; `.` is the data itself)
    #[arg(long, value_name = "PATH")]
    each: Option<String>,

    /// With --each: the file names, with {index} and {field}s of the item (the extension is added)
    #[arg(long, value_name = "PATTERN", default_value = "{index}")]
    name: String,

    /// A placeholder the data has no value for: fail naming all of them (default), keep it, or leave it empty
    #[arg(long, value_enum, default_value = "error")]
    missing: Miss,

    /// The date {{@today}} stands for, YYYY-MM-DD (default: today, UTC)
    #[arg(long, value_name = "DATE")]
    today: Option<String>,

    /// Allow pictures ({{%logo}}) from files in this folder: the data names them relative to it. Pictures given
    /// as data:image/...;base64 URIs in the data are always allowed unless --no-data-uris
    #[arg(long, value_name = "DIR")]
    images: Option<PathBuf>,

    /// Refuse pictures given as data: URIs
    #[arg(long)]
    no_data_uris: bool,

    /// Deflate level 0 to 9 for the rewritten parts
    #[arg(long, value_name = "0-9", default_value_t = 4, value_parser = clap::value_parser!(u8).range(0..=9))]
    compression: u8,

    /// Give up after this many seconds (exit code 75)
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,

    /// Do not keep references to anything outside the file: an attached template is removed; remote pictures,
    /// embedded objects, ActiveX, fields that read files (DDE, INCLUDETEXT ...) and links to other workbooks
    /// make the fill fail (exit 3)
    #[arg(long)]
    strip_external: bool,

    /// With --each: replace files that are already in OUT (default: stop, writing nothing)
    #[arg(long)]
    overwrite: bool,

    /// Print the names the template reads from the data, one per line, and stop
    #[arg(long)]
    names: bool,
}

/// Whether the arguments after `fill` are meant for the filler (used when a regular file named `fill` exists).
pub(crate) fn is_fill_call(rest: &[OsString]) -> bool {
    rest.iter().any(|a| {
        let Some(a) = a.to_str() else { return false };
        let l = a.to_ascii_lowercase();
        a.starts_with("-o")
            || a.starts_with("--output")
            || a.starts_with("--each")
            || a == "--names"
            || l.ends_with(".json")
            || l.ends_with(".docx")
            || l.ends_with(".xlsx")
    })
}

type Failure = crate::write::Failure;

pub(crate) fn run(args: Vec<OsString>) -> ExitCode {
    let a = Args::parse_from(std::iter::once(OsString::from("fetlar fill")).chain(args));
    match go(&a) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            let shown: Vec<String> = msg.lines().map(crate::safe).collect();
            eprintln!("fetlar: {}", shown.join("\n"));
            ExitCode::from(code)
        }
    }
}

fn code_of(e: &fetlar::Error) -> u8 {
    let m = e.to_string();
    match e {
        fetlar::Error::TooLarge(_) | fetlar::Error::Timeout(_) => 75,
        fetlar::Error::Io { .. } => 74,
        _ if m.contains("Macro-enabled")
            || m.contains("Strict Open XML")
            || m.contains("External references:") =>
        {
            3
        }
        _ => 65,
    }
}

fn read_input(p: &Path, what: &str) -> Result<Vec<u8>, Failure> {
    if p.as_os_str() == "-" {
        let mut b = Vec::new();
        std::io::stdin()
            .read_to_end(&mut b)
            .map_err(|e| (66, format!("stdin: {e}")))?;
        return Ok(b);
    }
    std::fs::read(p).map_err(|e| (66, format!("{what} {}: {e}", p.display())))
}

pub(crate) fn parse_today(s: &Option<String>) -> Result<fetlar::write::DateTime, Failure> {
    match s {
        Some(t) => fetlar::write::DateTime::parse(t)
            .map_err(|_| (2, format!("--today: \"{t}\" is not a date (YYYY-MM-DD)"))),
        None => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (y, m, d) = civil(secs / 86_400);
            fetlar::write::DateTime::date(y, m, d).map_err(|e| (70, e.to_string()))
        }
    }
}

/// Year, month, day of a day count since 1970-01-01.
fn civil(days: u64) -> (u16, u8, u8) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((y + i64::from(m <= 2)) as u16, m as u8, d as u8)
}

fn options(a: &Args) -> Result<FillOptions, Failure> {
    let mut o = FillOptions::default()
        .today(parse_today(&a.today)?)
        .missing(match a.missing {
            Miss::Error => Missing::Error,
            Miss::Leave => Missing::Leave,
            Miss::Empty => Missing::Empty,
        });
    let mut img = ImageAccess::new().data_uris(!a.no_data_uris);
    if let Some(d) = &a.images {
        img = img.dir(d);
    }
    o = o.images(img);
    o.compression = a.compression;
    o.strip_external = a.strip_external;
    o.deadline = a
        .timeout
        .map(|s| std::time::Instant::now() + std::time::Duration::from_secs(s));
    Ok(o)
}

fn go(a: &Args) -> Result<(), Failure> {
    let tname = a.template.to_string_lossy().into_owned();
    let tbytes = read_input(&a.template, "template")?;
    let template = Template::open(tbytes).map_err(|e| (code_of(&e), format!("{tname}: {e}")))?;
    if a.names {
        for n in template.names() {
            println!("{n}");
        }
        return Ok(());
    }
    let (Some(dpath), Some(out)) = (&a.data, &a.output) else {
        return Err((2, "DATA.json and -o OUT are required".into()));
    };
    let dname = dpath.to_string_lossy().into_owned();
    let raw = read_input(dpath, "data")?;
    let raw = crate::write::json_bytes(&raw, &dname)?;
    let data: Value =
        serde_json::from_slice(raw).map_err(|e| (65, crate::write::json_msg(&dname, &e)))?;
    let opts = options(a)?;
    if let Some(path) = &a.each {
        return each(a, &template, &data, path, out, &opts, &tname);
    }
    let out_name = out.to_string_lossy().into_owned();
    let crate::write::Output { sink, temp } = crate::write::open_output(out, &out_name)?;
    let mut report = FillReport::default();
    let result = template
        .fill_to_report(&data, &opts, sink)
        .map(|(mut s, r)| {
            report = r;
            s.flush()
        })
        .map_err(|e| (code_of(&e), format!("{tname}: {e}")))
        .and_then(|r| r.map_err(|e| (74, format!("{out_name}: {e}"))));
    let broken = false;
    let done = crate::write::finish_output(result, broken, temp, &out_name);
    if done.is_ok() {
        print_warnings(&report, &tname, None);
    }
    done
}

/// The warnings of a fill on stderr, one line each.
fn print_warnings(report: &FillReport, tname: &str, item: Option<&str>) {
    for w in &report.warnings {
        let who = item.map_or(String::new(), |i| format!(" [{i}]"));
        eprintln!(
            "fetlar: warning: {tname}{who}: {}",
            crate::safe(&w.to_string())
        );
    }
}

/// The list a path of the data names removed, nothing else: the rest of the data is what every file shares.
fn without_path(v: &mut Value, path: &str) {
    let mut segs: Vec<&str> = path.split('.').collect();
    let Some(last) = segs.pop() else { return };
    let mut cur = v;
    for s in segs {
        let next = match cur {
            Value::Object(o) => o.get_mut(s),
            Value::Array(a) => s.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        };
        match next {
            Some(n) => cur = n,
            None => return,
        }
    }
    match cur {
        Value::Object(o) => {
            o.remove(last);
        }
        Value::Array(a) => {
            if let Ok(i) = last.parse::<usize>() {
                if i < a.len() {
                    a[i] = Value::Null;
                }
            }
        }
        _ => {}
    }
}

fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    if path == "." || path.is_empty() {
        return Some(cur);
    }
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(o) => o.get(seg)?,
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn sanitize(s: &str) -> String {
    use unicode_general_category::{get_general_category, GeneralCategory};
    use unicode_normalization::UnicodeNormalization;
    // Format characters (bidi controls such as U+202E, zero-width marks) can disguise a name: they go.
    let t: String = s
        .nfc()
        .filter(|c| get_general_category(*c) != GeneralCategory::Format)
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = t
        .trim()
        .trim_start_matches('.')
        .chars()
        .take(100)
        .collect::<String>();
    if t.is_empty() {
        "_".into()
    } else {
        t
    }
}

/// What a file system may treat as the same name: normalized and case folded.
fn same_name_key(n: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    n.nfc().collect::<String>().to_lowercase()
}

fn file_name(
    pattern: &str,
    item: &Value,
    index: usize,
    width: usize,
    ext: &str,
) -> Result<String, Failure> {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        out.push_str(rest.get(..i).unwrap_or(""));
        let tail = rest.get(i + 1..).unwrap_or("");
        let Some(e) = tail.find('}') else {
            out.push('{');
            rest = tail;
            continue;
        };
        let key = tail.get(..e).unwrap_or("");
        if key == "index" {
            out.push_str(&format!("{index:0width$}"));
        } else {
            let v = get_path(item, key)
                .ok_or_else(|| (65, format!("--name: item {index} has no \"{key}\"")))?;
            match v {
                Value::String(s) => out.push_str(s),
                Value::Number(n) => out.push_str(&n.to_string()),
                Value::Bool(b) => out.push_str(&b.to_string()),
                _ => {
                    return Err((
                        65,
                        format!("--name: \"{key}\" of item {index} is not text or a number"),
                    ))
                }
            }
        }
        rest = tail.get(e + 1..).unwrap_or("");
    }
    out.push_str(rest);
    let s = sanitize(&out);
    Ok(if s.to_lowercase().ends_with(&format!(".{ext}")) {
        s
    } else {
        format!("{s}.{ext}")
    })
}

fn each(
    a: &Args,
    template: &Template,
    data: &Value,
    path: &str,
    out: &Path,
    opts: &FillOptions,
    tname: &str,
) -> Result<(), Failure> {
    let items = match get_path(data, path) {
        Some(Value::Array(v)) => v,
        _ => return Err((65, format!("--each {path}: the data has no list there"))),
    };
    let ext = match template.kind() {
        fetlar::template::TemplateKind::Docx => "docx",
        _ => "xlsx",
    };
    // The data every file shares: everything but the list itself.
    let base: serde_json::Map<String, Value> = if path == "." {
        serde_json::Map::new()
    } else {
        let mut shared = data.clone();
        without_path(&mut shared, path);
        match shared {
            Value::Object(o) => o,
            _ => serde_json::Map::new(),
        }
    };
    let width = items.len().to_string().len();
    let mut names = Vec::with_capacity(items.len());
    let mut seen = std::collections::HashSet::new();
    for (i, item) in items.iter().enumerate() {
        let n = file_name(&a.name, item, i + 1, width, ext)?;
        if !seen.insert(same_name_key(&n)) {
            return Err((
                65,
                format!("two items would be written to the same file name \"{n}\" (change --name)"),
            ));
        }
        names.push(n);
    }
    std::fs::create_dir_all(out).map_err(|e| (74, format!("{}: {e}", out.display())))?;
    if !a.overwrite {
        let taken: Vec<&String> = names
            .iter()
            .filter(|n| std::fs::symlink_metadata(out.join(n)).is_ok())
            .collect();
        if !taken.is_empty() {
            return Err((
                74,
                format!(
                    "{} of the files already exist in {} (first: {}); nothing was written (use --overwrite to replace them)",
                    taken.len(),
                    out.display(),
                    taken.first().map_or("", |s| s.as_str())
                ),
            ));
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let stage = out.join(format!(".fetlar-fill-{}-{nanos:x}", std::process::id()));
    std::fs::create_dir(&stage).map_err(|e| (74, format!("{}: {e}", stage.display())))?;
    let failed = std::sync::atomic::AtomicBool::new(false);
    let reports: std::sync::Mutex<Vec<(usize, FillReport)>> = std::sync::Mutex::new(Vec::new());
    let results: Vec<Result<(), Failure>> = items
        .par_iter()
        .zip(names.par_iter())
        .enumerate()
        .map(|(i, (item, name))| {
            // After the first failure the rest is not started.
            if failed.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            let r = (|| {
                let mut m = base.clone();
                match item {
                    Value::Object(o) => m.extend(o.iter().map(|(k, v)| (k.clone(), v.clone()))),
                    other => {
                        m.insert("item".into(), other.clone());
                    }
                }
                let root = Value::Object(m);
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(stage.join(name))
                    .map_err(|e| (74, format!("{name}: {e}")))?;
                let mut w = std::io::BufWriter::new(file);
                let (_, rep) = template.fill_to_report(&root, opts, &mut w).map_err(|e| {
                    (
                        code_of(&e),
                        format!("{tname}: item {} ({name}): {e}", i + 1),
                    )
                })?;
                w.flush().map_err(|e| (74, format!("{name}: {e}")))?;
                if !rep.warnings.is_empty() {
                    if let Ok(mut g) = reports.lock() {
                        g.push((i, rep));
                    }
                }
                Ok(())
            })();
            if r.is_err() {
                failed.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            r
        })
        .collect();
    if let Some(Err((code, _))) = results.iter().find(|r| r.is_err()) {
        let code = *code;
        let msgs: Vec<String> = results
            .iter()
            .filter_map(|r| r.as_ref().err().map(|e| e.1.clone()))
            .take(20)
            .collect();
        let _ = std::fs::remove_dir_all(&stage);
        return Err((
            code,
            format!(
                "a file failed, none written (the rest were not started):\n{}",
                msgs.join("\n")
            ),
        ));
    }
    // Move into place; on a failure put everything back as it was.
    let old = stage.join("replaced");
    let mut placed: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut fail: Option<Failure> = None;
    for n in &names {
        let (from, to) = (stage.join(n), out.join(n));
        let mut backup = None;
        if std::fs::symlink_metadata(&to).is_ok() {
            // Only with --overwrite (checked above): keep the old file until everything is in place.
            let b = old.join(n);
            if std::fs::create_dir_all(&old)
                .and_then(|()| std::fs::rename(&to, &b))
                .is_err()
            {
                fail = Some((
                    74,
                    format!("{}: could not replace the existing file", to.display()),
                ));
                break;
            }
            backup = Some(b);
        }
        if let Err(e) = std::fs::rename(&from, &to) {
            if let Some(b) = backup {
                let _ = std::fs::rename(&b, &to);
            }
            fail = Some((74, format!("{}: {e}", to.display())));
            break;
        }
        placed.push((to, backup));
    }
    if let Some(f) = fail {
        for (to, backup) in placed.into_iter().rev() {
            let _ = std::fs::remove_file(&to);
            if let Some(b) = backup {
                let _ = std::fs::rename(&b, &to);
            }
        }
        let _ = std::fs::remove_dir_all(&stage);
        return Err(f);
    }
    let _ = std::fs::remove_dir_all(&stage);
    if let Ok(mut g) = reports.lock() {
        g.sort_by_key(|r| r.0);
        for (i, rep) in g.iter() {
            let label = names.get(*i).map_or(String::new(), Clone::clone);
            print_warnings(rep, tname, Some(&label));
        }
    }
    Ok(())
}
