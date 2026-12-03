//! The comparison as a Word document: a title with both file names and the date, the counts, then a
//! section per heading (Word) or sheet (Excel) with each change. Edited words are struck through (old) or
//! bold (new); moved items say where they came from. Arabic and other right-to-left text gets right-to-left
//! paragraphs and runs, so it reads in Word as written.

use super::render::{scope, section_ref, table_where};
use super::{Change, ChangeKind, DiffReport, Location, SpanOp};
use crate::error::Result;
use crate::write::docx::DocProperties;
use crate::write::docx::{
    has_rtl, CellFormat, Color, DocxOptions, DocxWriter, Inline, ParaFormat, RowFormat, RunFormat,
    TableFormat,
};

/// Red: text that is only in the old file.
const OLD: Color = Color::rgb(0x00C0_0000);
/// Dark green: text that is only in the new file.
const NEW: Color = Color::rgb(0x0000_6100);
/// Grey: locations and labels.
const MUTED: Color = Color::rgb(0x0059_5959);

/// Which files were compared and when. The library never reads the clock: the date is yours to give.
#[derive(Clone, Debug, Default)]
pub struct ReportInfo {
    /// The old file's name (as people know it, not a full path).
    pub old_name: String,
    /// The new file's name.
    pub new_name: String,
    /// The date to print, such as "28 November 2026". Left off the report when `None`.
    pub date: Option<String>,
}

impl DiffReport {
    /// A Word document of the comparison. It opens in Word without a repair prompt.
    pub fn to_docx(&self, info: &ReportInfo) -> Result<Vec<u8>> {
        let mut props = DocProperties::default().title("Comparison report");
        props = props.subject(&format!("{} and {}", info.old_name, info.new_name));
        let mut w = DocxWriter::new(Vec::new(), DocxOptions::safe().properties(props))?;
        write(self, info, &mut w)?;
        w.finish()
    }
}

fn clean(s: &str) -> String {
    // Control characters other than tab and line break cannot be written to Word.
    s.chars()
        .filter(|c| matches!(c, '\t' | '\n') || !c.is_control())
        .collect()
}

fn run(base: &RunFormat, t: &str) -> RunFormat {
    if has_rtl(t) {
        base.clone().rtl(true)
    } else {
        base.clone()
    }
}

/// Paragraph direction from the text it holds.
fn para(texts: &[&str]) -> ParaFormat {
    if texts.iter().any(|t| has_rtl(t)) {
        ParaFormat::new().bidi(true)
    } else {
        ParaFormat::new()
    }
}

fn plain() -> RunFormat {
    RunFormat::new()
}
fn old_run() -> RunFormat {
    RunFormat::new().strike(true).color(OLD)
}
fn new_run() -> RunFormat {
    RunFormat::new().bold(true).color(NEW)
}
fn muted() -> RunFormat {
    RunFormat::new().color(MUTED).size(9.5)
}

/// A paragraph made of pieces, direction taken from the text in them.
fn pieces<W: std::io::Write>(
    w: &mut DocxWriter<W>,
    base: ParaFormat,
    parts: &[(String, RunFormat)],
) -> Result<()> {
    let texts: Vec<&str> = parts.iter().map(|(t, _)| t.as_str()).collect();
    let f = if texts.iter().any(|t| has_rtl(t)) {
        base.bidi(true)
    } else {
        base
    };
    let inl: Vec<Inline<'_>> = parts
        .iter()
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, r)| Inline::Text(t.as_str(), run(r, t)))
        .collect();
    w.paragraph(&f, &inl)
}

/// A paragraph that always runs left to right (a label and a value, such as a file name), with a right-to-left
/// run for each piece of text that is Arabic or Hebrew, so a name in Arabic reads right and the label keeps
/// its place at the start.
fn labeled<W: std::io::Write>(w: &mut DocxWriter<W>, label: &str, value: &str) -> Result<()> {
    let value = clean(value);
    let inl = [
        Inline::Text(label, RunFormat::new().bold(true)),
        Inline::Text(value.as_str(), run(&plain(), &value)),
    ];
    w.paragraph(&ParaFormat::new(), &inl)
}

fn counts(r: &DiffReport) -> Vec<(&'static str, usize)> {
    let c = r.counts();
    [
        ("Edited", c.edited),
        ("Added", c.added),
        ("Removed", c.removed),
        ("Moved", c.moved),
        ("Formatting changed", c.formatting_changed),
        ("Sheets renamed or hidden", c.sheets_renamed_or_hidden),
    ]
    .into_iter()
    .filter(|(_, c)| *c > 0)
    .collect()
}

/// The heading a change is listed under.
fn group(c: &Change) -> String {
    if let Some(s) = &c.location.sheet {
        return s.clone();
    }
    scope(&c.location).unwrap_or_else(|| "Before the first heading".to_string())
}

fn write<W: std::io::Write>(
    r: &DiffReport,
    info: &ReportInfo,
    w: &mut DocxWriter<W>,
) -> Result<()> {
    w.text_paragraph(
        &ParaFormat::new().style("Title"),
        "Comparison report",
        &RunFormat::new(),
    )?;
    for (label, name) in [
        ("Old file: ", &info.old_name),
        ("New file: ", &info.new_name),
    ] {
        labeled(w, label, name)?;
    }
    if let Some(d) = &info.date {
        labeled(w, "Date: ", d)?;
    }
    w.heading(1, "Summary")?;
    if r.changes.is_empty() {
        w.text_paragraph(
            &ParaFormat::new(),
            "The two files are identical: no differences found.",
            &plain(),
        )?;
        return Ok(());
    }
    pieces(
        w,
        ParaFormat::new(),
        &[(
            format!(
                "{} {} found.",
                r.changes.len(),
                if r.changes.len() == 1 {
                    "change"
                } else {
                    "changes"
                }
            ),
            plain(),
        )],
    )?;
    w.begin_table(&TableFormat::with_columns(2).style("TableGrid"))?;
    w.begin_row(&RowFormat::new().header())?;
    for text in ["Kind of change", "Count"] {
        w.begin_cell(&CellFormat::new())?;
        w.text_paragraph(&ParaFormat::new(), text, &RunFormat::new().bold(true))?;
        w.end_cell()?;
    }
    w.end_row()?;
    for (label, n) in counts(r) {
        w.begin_row(&RowFormat::new())?;
        for text in [label.to_string(), n.to_string()] {
            w.begin_cell(&CellFormat::new())?;
            w.text_paragraph(&ParaFormat::new(), &text, &plain())?;
            w.end_cell()?;
        }
        w.end_row()?;
    }
    w.end_table()?;
    w.paragraph(&ParaFormat::new(), &[])?;
    w.heading(1, "Changes")?;
    let mut last: Option<String> = None;
    for c in &r.changes {
        let g = group(c);
        if last.as_deref() != Some(g.as_str()) {
            let t = clean(&g);
            w.paragraph(
                &para(&[&t]).style("Heading2"),
                &[Inline::Text(&t, run(&plain(), &t))],
            )?;
            last = Some(g);
        }
        change(w, c)?;
    }
    Ok(())
}

/// A muted line saying where a change is.
fn where_line<W: std::io::Write>(w: &mut DocxWriter<W>, label: &str, c: &Change) -> Result<()> {
    let mut s = label.to_string();
    let l: &Location = &c.location;
    if l.table.is_some() {
        s = format!("{s} · {}", table_where(l));
    } else if let Some(cell) = &l.cell {
        s = format!("{s} · cell {cell}");
        if let Some(f) = c.from.as_ref().and_then(|f| f.cell.as_ref()) {
            s = format!("{s} (was {f})");
        }
    } else if let Some(row) = l.row {
        s = format!("{s} · row {row}");
    }
    w.text_paragraph(&ParaFormat::new().keep_next(true), &clean(&s), &muted())
}

/// The words of an edited text: unchanged as they are, old struck through, new in bold.
fn spans(c: &Change) -> Vec<(String, RunFormat)> {
    c.spans
        .iter()
        .map(|s| {
            let f = match s.op {
                SpanOp::Equal => plain(),
                SpanOp::Delete => old_run(),
                SpanOp::Insert => new_run(),
            };
            (clean(&s.text), f)
        })
        .collect()
}

/// "old → new" as pieces, or on two lines when the text reads right to left (an arrow between two
/// right-to-left texts would point the wrong way).
fn before_after<W: std::io::Write>(
    w: &mut DocxWriter<W>,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<()> {
    let show = |v: Option<&str>| match v {
        Some(s) if !s.is_empty() => clean(s),
        _ => "(empty)".to_string(),
    };
    let (o, n) = (show(old), show(new));
    if has_rtl(&o) || has_rtl(&n) {
        pieces(
            w,
            ParaFormat::new(),
            &[("Old: ".to_string(), muted()), (o, old_run())],
        )?;
        pieces(
            w,
            ParaFormat::new(),
            &[("New: ".to_string(), muted()), (n, new_run())],
        )
    } else {
        pieces(
            w,
            ParaFormat::new(),
            &[(o, old_run()), (" → ".to_string(), plain()), (n, new_run())],
        )
    }
}

fn change<W: std::io::Write>(w: &mut DocxWriter<W>, c: &Change) -> Result<()> {
    let old = c.old.as_deref();
    let new = c.new.as_deref();
    let text = |v: Option<&str>| clean(v.unwrap_or_default());
    match c.kind {
        ChangeKind::Added => {
            where_line(w, "Added", c)?;
            pieces(w, ParaFormat::new(), &[(text(new), new_run())])
        }
        ChangeKind::Removed => {
            where_line(w, "Removed", c)?;
            pieces(w, ParaFormat::new(), &[(text(old), old_run())])
        }
        ChangeKind::Edited => {
            where_line(w, "Edited", c)?;
            if c.spans.is_empty() {
                before_after(w, old, new)
            } else {
                pieces(w, ParaFormat::new(), &spans(c))
            }
        }
        ChangeKind::Moved => {
            where_line(w, "Moved", c)?;
            pieces(w, ParaFormat::new(), &[(text(c.text.as_deref()), plain())])?;
            let from = section_ref(c.from.as_ref().and_then(|f| f.section.as_deref()));
            let to = section_ref(c.location.section.as_deref());
            w.text_paragraph(
                &ParaFormat::new(),
                &clean(&format!(
                    "Moved from {from} to {to}; the text is unchanged."
                )),
                &muted(),
            )
        }
        ChangeKind::FormatChanged => {
            where_line(w, "Formatting changed", c)?;
            pieces(w, ParaFormat::new(), &[(text(c.text.as_deref()), plain())])?;
            before_after(w, old, new)
        }
        ChangeKind::CellChanged => {
            where_line(w, "Changed cell", c)?;
            before_after(w, old, new)?;
            if c.old_formula.is_some() || c.new_formula.is_some() {
                let f = |v: &Option<String>| v.clone().unwrap_or_else(|| "(no formula)".into());
                w.text_paragraph(
                    &ParaFormat::new(),
                    &clean(&format!(
                        "Formula: {} → {}",
                        f(&c.old_formula),
                        f(&c.new_formula)
                    )),
                    &muted(),
                )?;
            }
            Ok(())
        }
        ChangeKind::RowAdded | ChangeKind::RowRemoved => {
            let added = c.kind == ChangeKind::RowAdded;
            where_line(w, if added { "Row added" } else { "Row removed" }, c)?;
            let (t, f) = if added {
                (new, new_run())
            } else {
                (old, old_run())
            };
            pieces(w, ParaFormat::new(), &[(text(t), f)])
        }
        ChangeKind::SheetAdded => {
            where_line(w, "Sheet added", c)?;
            Ok(())
        }
        ChangeKind::SheetRemoved => {
            where_line(w, "Sheet removed", c)?;
            Ok(())
        }
        ChangeKind::SheetRenamed => {
            where_line(w, "Sheet renamed", c)?;
            before_after(w, old, new)
        }
        ChangeKind::SheetVisibilityChanged => {
            where_line(w, "Sheet visibility changed", c)?;
            before_after(w, old, new)
        }
    }
}
