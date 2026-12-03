//! `fetlar diff OLD NEW`: what changed between two Word or Excel files, as people see it.

use clap::{Parser, ValueEnum};
use fetlar::diff::{highlight_bytes_as, DiffOptions, ReportInfo};
use fetlar::InputFormat;
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Markdown,
    Md,
    Json,
}

/// Compare two Word (.docx), two Excel (.xlsx, .xls) or two CSV/TSV files by what people see, not by their XML.
///
/// Word: changed paragraphs with the changed words, table cells one by one, headers and footers, and
/// paragraphs that moved (reported as moved, not as deleted and added), each under the heading it is in.
/// Excel: cells by the value Excel displays and by formula; inserted or deleted rows do not make the rows
/// below them look changed; sheets added, removed, renamed or hidden.
/// CSV and TSV (any text encoding, Arabic included) and old .xls files compare cell by cell the same way.
/// Pairs that compare: .docx with .docx; .xlsx or .xls with .xlsx or .xls; .csv or .tsv with .csv or .tsv.
/// Any other pair is refused with a message that says so. PowerPoint is not supported yet.
///
/// --highlight-xlsx writes a copy of the new spreadsheet with changed cells filled blue, added rows green and a
/// "Changes" sheet that lists every change (a new .xlsx is patched in place, so formats and formulas stay; an
/// .xls, CSV or TSV is written anew from its cells: values, formulas and sheet names, no formats or widths).
/// --report writes the comparison as a Word document (works for every pair); --lang ar writes it in Arabic, right to left. Neither overwrites OLD or NEW.
///
/// Text is compared as stored: Arabic and other right-to-left text is never reordered or normalized.
#[derive(Parser)]
#[command(
    name = "fetlar diff",
    version,
    after_help = "Exit codes (like diff): 0 identical, 1 different, 2 error (unreadable file, a pair that does not compare, PowerPoint, over a safety limit, --timeout, or an output file that cannot be written)."
)]
struct Args {
    /// The old file
    old: String,

    /// The new file
    new: String,

    /// Output format
    #[arg(short = 'f', long, value_enum, default_value = "text")]
    format: Format,

    /// Also report formatting-only changes (a paragraph that became a heading, a changed heading level)
    #[arg(long)]
    formatting: bool,

    /// Include what the author hid: hidden slides, rows, columns and Word hidden text
    #[arg(long)]
    hidden: bool,

    /// Give up after this many seconds (exit code 2)
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,

    /// Compact JSON (one line)
    #[arg(long)]
    compact: bool,

    /// Write a copy of the NEW spreadsheet with changes marked (blue: changed, green: added rows) and a Changes sheet
    #[arg(long, value_name = "OUT.xlsx")]
    highlight_xlsx: Option<String>,

    /// Write the comparison as a Word report
    #[arg(long, value_name = "OUT.docx")]
    report: Option<String>,

    /// Language of the --report wording: en (default) or ar (a right-to-left Arabic report)
    #[arg(long, value_enum, default_value = "en", requires = "report")]
    lang: ReportLang,
}

/// The languages a report can be written in.
#[derive(Clone, Copy, clap::ValueEnum)]
enum ReportLang {
    En,
    Ar,
}

/// Whether the arguments after `diff` are meant for the comparer (used when a regular file named `diff`
/// exists): two or more non-option arguments.
pub(crate) fn is_diff_call(rest: &[OsString]) -> bool {
    rest.iter()
        .filter(|a| !a.to_string_lossy().starts_with('-'))
        .count()
        >= 2
        || rest.iter().any(|a| a == "--help" || a == "-h")
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("fetlar: {}", crate::safe(msg));
    ExitCode::from(2)
}

/// A random suffix for a temporary file name (std's hasher is seeded randomly for every process).
fn random_suffix(attempt: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(attempt);
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// Write `bytes` to `out` through a temporary file beside it, so a failure never leaves half a file. The
/// temporary file is created new (`O_EXCL`: an existing file or a planted symbolic link is never followed)
/// under a random name. The file is never one of the two inputs.
fn save(out: &str, bytes: &[u8], inputs: [&str; 2]) -> Result<(), String> {
    use std::io::Write as _;
    let dest = std::path::Path::new(out);
    for i in inputs {
        let p = std::path::Path::new(i);
        let same_canonical = matches!(
            (std::fs::canonicalize(dest), std::fs::canonicalize(p)),
            (Ok(a), Ok(b)) if a == b
        );
        if same_canonical || crate::same_file(dest, p) || dest == p {
            return Err(format!(
                "{out}: this would overwrite {i}, one of the files being compared; write to another file"
            ));
        }
    }
    if dest.is_dir() {
        return Err(format!("{out}: is a folder"));
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{out}: not a file name"))?;
    let mut attempt = 0u32;
    let (tmp, mut file) = loop {
        let tmp = dest.with_file_name(format!(".{name}.{}.tmp", random_suffix(attempt)));
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o666);
        }
        match open.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => attempt += 1,
            Err(e) => return Err(format!("{out}: {e}")),
        }
    };
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            std::fs::rename(&tmp, dest)
        });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{out}: {e}"));
    }
    Ok(())
}

fn has_extension(path: &str, ext: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Today's date as "28 November 2026" in the computer's time zone (UTC where it cannot be told).
fn today() -> Option<String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let secs = i64::try_from(secs).ok()?;
    let (year, month, day) = local_date(secs).or_else(|| utc_date(secs))?;
    date_text(year, month, day)
}

fn date_text(year: i64, month: u32, day: u32) -> Option<String> {
    let name = MONTHS.get(usize::try_from(month.checked_sub(1)?).ok()?)?;
    Some(format!("{day} {name} {year}"))
}

/// Year, month and day in the local time zone.
#[cfg(unix)]
fn local_date(secs: i64) -> Option<(i64, u32, u32)> {
    let t = libc::time_t::try_from(secs).ok()?;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; it reads `t` and writes only to `tm`, and
    // returns null on failure.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some((
        i64::from(tm.tm_year) + 1900,
        u32::try_from(tm.tm_mon + 1).ok()?,
        u32::try_from(tm.tm_mday).ok()?,
    ))
}

/// Year, month and day in the local time zone (the zone's offset from UTC as Windows reports it now).
#[cfg(windows)]
fn local_date(secs: i64) -> Option<(i64, u32, u32)> {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // SAFETY: `GetTimeZoneInformation` only writes into the plain-data struct it is given.
    let (id, tz) = unsafe {
        let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let id = GetTimeZoneInformation(&mut tz);
        (id, tz)
    };
    let minutes = windows_offset_minutes(id, tz.Bias, tz.StandardBias, tz.DaylightBias)?;
    Some(civil_from_days(
        secs.checked_add(minutes * 60)?.div_euclid(86_400),
    ))
}

/// Minutes to add to UTC for local time, from what `GetTimeZoneInformation` returns: the zone's bias
/// (UTC minus local, in minutes) and the extra bias of standard or daylight time. `None` when Windows
/// could not tell (the caller then uses UTC).
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_offset_minutes(id: u32, bias: i32, standard: i32, daylight: i32) -> Option<i64> {
    let extra = match id {
        0 | 1 => standard, // unknown (no daylight saving in this zone) or standard time
        2 => daylight,
        _ => return None, // TIME_ZONE_ID_INVALID
    };
    Some(-(i64::from(bias) + i64::from(extra)))
}

#[cfg(not(any(unix, windows)))]
fn local_date(_secs: i64) -> Option<(i64, u32, u32)> {
    None
}

fn utc_date(secs: i64) -> Option<(i64, u32, u32)> {
    Some(civil_from_days(secs.div_euclid(86_400)))
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's civil_from_days).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn file_name(p: &str) -> String {
    std::path::Path::new(p)
        .file_name()
        .map_or_else(|| p.to_string(), |n| n.to_string_lossy().into_owned())
}

pub(crate) fn run(args: Vec<OsString>) -> ExitCode {
    let a = Args::parse_from(std::iter::once(OsString::from("fetlar diff")).chain(args));
    let mut opts = DiffOptions {
        ignore_formatting: !a.formatting,
        ..DiffOptions::default()
    };
    opts.read = fetlar::Options {
        hidden: a.hidden,
        deadline: a
            .timeout
            .map(|secs| Instant::now() + Duration::from_secs(secs)),
        ..crate::base_options()
    };
    for (flag, path, ext) in [
        ("--highlight-xlsx", &a.highlight_xlsx, "xlsx"),
        ("--report", &a.report, "docx"),
    ] {
        if let Some(p) = path {
            if !has_extension(p, ext) {
                return fail(&format!(
                    "{flag} writes a .{ext} file; {p} does not end in .{ext}"
                ));
            }
            if p == &a.old || p == &a.new {
                return fail(&format!(
                    "{p}: this would overwrite one of the files being compared; write to another file"
                ));
            }
        }
    }
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("{p}: {e}"));
    let (old, new) = match (read(&a.old), read(&a.new)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) | (_, Err(e)) => return fail(&e),
    };
    let (old_format, new_format) = (
        InputFormat::from_path(&a.old),
        InputFormat::from_path(&a.new),
    );
    let report = if let Some(out) = &a.highlight_xlsx {
        let copy = match highlight_bytes_as(old, old_format, new, new_format, &opts) {
            Ok(c) => c,
            Err(e) => return fail(&e.to_string()),
        };
        if let Err(e) = save(out, &copy.bytes, [&a.old, &a.new]) {
            return fail(&e);
        }
        let note = match copy.mode {
            fetlar::diff::CopyMode::Patched => String::new(),
            fetlar::diff::CopyMode::Rebuilt => {
                " (written from the cell values and formulas: number formats, column widths, merged cells and charts are not carried)".to_string()
            }
        };
        eprintln!(
            "fetlar: wrote {}: {} cells marked, changes listed on the \"{}\" sheet{note}",
            crate::safe(out),
            copy.marked_cells,
            crate::safe(&copy.changes_sheet)
        );
        copy.report
    } else {
        match fetlar::diff::diff_bytes_as(old, old_format, new, new_format, &opts) {
            Ok(r) => r,
            Err(e) => return fail(&e.to_string()),
        }
    };
    if let Some(out) = &a.report {
        let info = ReportInfo {
            old_name: file_name(&a.old),
            new_name: file_name(&a.new),
            date: today(),
        };
        let lang = match a.lang {
            ReportLang::En => fetlar::diff::ReportLang::En,
            ReportLang::Ar => fetlar::diff::ReportLang::Ar,
        };
        let bytes = match report.to_docx_in(&info, lang) {
            Ok(b) => b,
            Err(e) => return fail(&e.to_string()),
        };
        if let Err(e) = save(out, &bytes, [&a.old, &a.new]) {
            return fail(&e);
        }
        eprintln!("fetlar: wrote {}", crate::safe(out));
    }
    let with_summary = |mut body: String| {
        if !report.is_identical() {
            body.push_str(&format!("\n{}\n", report.summary()));
        }
        body
    };
    let out = match a.format {
        Format::Text => with_summary(report.to_text()),
        Format::Markdown | Format::Md => with_summary(report.to_markdown()),
        Format::Json => {
            let mut j = report.to_json_with_summary(!a.compact, report.counts());
            j.push('\n');
            j
        }
    };
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = stdout
        .write_all(out.as_bytes())
        .and_then(|()| stdout.flush())
    {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            return fail(&e.to_string());
        }
    }
    if report.is_identical() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn dates_are_read_from_days_and_written_in_english() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_785), (2026, 11, 28));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(date_text(2026, 11, 28).as_deref(), Some("28 November 2026"));
        assert_eq!(date_text(2026, 13, 1), None);
    }

    #[test]
    fn windows_offsets_follow_the_bias_and_daylight_saving() {
        // UTC+1 (bias -60) in standard time, UTC+2 in daylight time; US Eastern (bias 300) in daylight time.
        assert_eq!(windows_offset_minutes(1, -60, 0, -60), Some(60));
        assert_eq!(windows_offset_minutes(2, -60, 0, -60), Some(120));
        assert_eq!(windows_offset_minutes(2, 300, 0, -60), Some(-240));
        assert_eq!(windows_offset_minutes(0, 0, 0, 0), Some(0));
        assert_eq!(windows_offset_minutes(0xFFFF_FFFF, 0, 0, 0), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_local_date_is_within_a_day_of_utc() {
        // Whatever the time zone is, the local date is the UTC date or a neighbour of it.
        let secs = 1_795_824_000 + 3_600;
        let (_, _, utc) = utc_date(secs).unwrap();
        let (y, m, d) = local_date(secs).unwrap();
        assert_eq!((y, m), (2026, 11));
        assert!(d.abs_diff(utc) <= 1, "{d} vs {utc}");
    }
}
