//! The comparison as a Word document: a title with both file names and the date, the counts, then a
//! section per heading (Word) or sheet (Excel) with each change. Edited words are struck through (old) or
//! bold (new); moved items say where they came from. Arabic and other right-to-left text gets right-to-left
//! paragraphs and runs, so it reads in Word as written.

use super::render::{scope, section_ref};
use super::{Change, ChangeKind, DiffReport, Location, Part, SpanOp};
use crate::error::Result;
use crate::write::docx::DocProperties;
use crate::write::docx::{
    has_rtl, CellFormat, Color, Defaults, DocxOptions, DocxWriter, Fonts, Inline, Lang, ParaFormat,
    RowFormat, RunFormat, SectionProps, TableFormat,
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

/// The language of a report's fixed wording. Arabic reports are right to left throughout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReportLang {
    #[default]
    En,
    Ar,
}

impl ReportLang {
    /// `en` or `ar` (any case), as the command line and the MCP tools spell it.
    pub fn parse(s: &str) -> Option<ReportLang> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" => Some(ReportLang::En),
            "ar" => Some(ReportLang::Ar),
            _ => None,
        }
    }
}

/// Every fixed word of a report, in one table per language. `{x}` marks a place the report fills in.
// NOTE: the Arabic table (AR) needs native-speaker review before release.
struct Words {
    title: &'static str,
    subject: &'static str,
    old_file: &'static str,
    new_file: &'static str,
    date: &'static str,
    summary: &'static str,
    changes_heading: &'static str,
    identical: &'static str,
    found_one: &'static str,
    found_two: &'static str,
    found_few: &'static str,
    found_many: &'static str,
    kind_of_change: &'static str,
    count: &'static str,
    edited: &'static str,
    added: &'static str,
    removed: &'static str,
    moved: &'static str,
    formatting_changed: &'static str,
    sheets_renamed_or_hidden: &'static str,
    before_first_heading: &'static str,
    header: &'static str,
    footer: &'static str,
    footnotes: &'static str,
    cell_at: &'static str,
    was: &'static str,
    row_at: &'static str,
    table_n: &'static str,
    table_row: &'static str,
    table_column: &'static str,
    empty: &'static str,
    old: &'static str,
    new: &'static str,
    moved_from_to: &'static str,
    changed_cell: &'static str,
    formula_line: &'static str,
    formula_old: &'static str,
    formula_new: &'static str,
    no_formula: &'static str,
    row_added: &'static str,
    row_removed: &'static str,
    sheet_added: &'static str,
    sheet_removed: &'static str,
    sheet_renamed: &'static str,
    sheet_visibility_changed: &'static str,
    before_first_heading_ref: &'static str,
}

const EN: Words = Words {
    title: "Comparison report",
    subject: "{old} and {new}",
    old_file: "Old file: ",
    new_file: "New file: ",
    date: "Date: ",
    summary: "Summary",
    changes_heading: "Changes",
    identical: "The two files are identical: no differences found.",
    found_one: "{n} change found.",
    found_two: "{n} changes found.",
    found_few: "{n} changes found.",
    found_many: "{n} changes found.",
    kind_of_change: "Kind of change",
    count: "Count",
    edited: "Edited",
    added: "Added",
    removed: "Removed",
    moved: "Moved",
    formatting_changed: "Formatting changed",
    sheets_renamed_or_hidden: "Sheets renamed or hidden",
    before_first_heading: "Before the first heading",
    header: "Header",
    footer: "Footer",
    footnotes: "Footnotes",
    cell_at: "cell {cell}",
    was: "(was {cell})",
    row_at: "row {row}",
    table_n: "Table {n}",
    table_row: ", row {row}",
    table_column: ", column {column}",
    empty: "(empty)",
    old: "Old: ",
    new: "New: ",
    moved_from_to: "Moved from {from} to {to}; the text is unchanged.",
    changed_cell: "Changed cell",
    formula_line: "Formula: {old} \u{2192} {new}",
    formula_old: "Formula: ",
    formula_new: "Formula: ",
    no_formula: "(no formula)",
    row_added: "Row added",
    row_removed: "Row removed",
    sheet_added: "Sheet added",
    sheet_removed: "Sheet removed",
    sheet_renamed: "Sheet renamed",
    sheet_visibility_changed: "Sheet visibility changed",
    before_first_heading_ref: "before the first heading",
};

// The Arabic wording below needs native-speaker review. Numbers keep the digits of the source text.
const AR: Words = Words {
    title: "تقرير المقارنة",
    subject: "{old} و{new}",
    old_file: "الملف القديم: ",
    new_file: "الملف الجديد: ",
    date: "التاريخ: ",
    summary: "الملخص",
    changes_heading: "التغييرات",
    identical: "الملفان متطابقان: لم يتم العثور على أي اختلافات.",
    found_one: "تم العثور على تغيير واحد.",
    found_two: "تم العثور على تغييرين.",
    found_few: "تم العثور على {n} تغييرات.",
    found_many: "تم العثور على {n} تغييرًا.",
    kind_of_change: "نوع التغيير",
    count: "العدد",
    edited: "معدَّل",
    added: "مضاف",
    removed: "محذوف",
    moved: "منقول",
    formatting_changed: "تغيَّر التنسيق",
    sheets_renamed_or_hidden: "أوراق أُعيدت تسميتها أو أُخفيت",
    before_first_heading: "قبل أول عنوان",
    header: "رأس الصفحة",
    footer: "تذييل الصفحة",
    footnotes: "الحواشي السفلية",
    cell_at: "الخلية {cell}",
    was: "(كانت {cell})",
    row_at: "الصف {row}",
    table_n: "الجدول {n}",
    table_row: "، الصف {row}",
    table_column: "، العمود {column}",
    empty: "(فارغ)",
    old: "القديم: ",
    new: "الجديد: ",
    moved_from_to: "نُقل من {from} إلى {to}؛ النص لم يتغيَّر.",
    changed_cell: "خلية متغيِّرة",
    formula_line: "",
    formula_old: "الصيغة القديمة: ",
    formula_new: "الصيغة الجديدة: ",
    no_formula: "(لا توجد صيغة)",
    row_added: "أُضيف صف",
    row_removed: "حُذف صف",
    sheet_added: "أُضيفت ورقة",
    sheet_removed: "حُذفت ورقة",
    sheet_renamed: "أُعيدت تسمية الورقة",
    sheet_visibility_changed: "تغيَّرت حالة ظهور الورقة",
    before_first_heading_ref: "قبل أول عنوان",
};

impl ReportLang {
    fn words(self) -> &'static Words {
        match self {
            ReportLang::En => &EN,
            ReportLang::Ar => &AR,
        }
    }
}

/// What the writing functions share: the wording and the direction.
#[derive(Clone, Copy)]
struct Ctx {
    t: &'static Words,
    ar: bool,
}

impl Ctx {
    /// A paragraph format: right to left in an Arabic report.
    fn p(self) -> ParaFormat {
        if self.ar {
            ParaFormat::new().bidi(true)
        } else {
            ParaFormat::new()
        }
    }
}

impl DiffReport {
    /// A Word document of the comparison, in English. It opens in Word without a repair prompt.
    pub fn to_docx(&self, info: &ReportInfo) -> Result<Vec<u8>> {
        self.to_docx_in(info, ReportLang::En)
    }

    /// A Word document of the comparison in `lang`. An Arabic report is right to left throughout.
    pub fn to_docx_in(&self, info: &ReportInfo, lang: ReportLang) -> Result<Vec<u8>> {
        let cx = Ctx {
            t: lang.words(),
            ar: lang == ReportLang::Ar,
        };
        let mut props = DocProperties::default().title(cx.t.title);
        props = props.subject(
            &cx.t
                .subject
                .replace("{old}", &info.old_name)
                .replace("{new}", &info.new_name),
        );
        let mut opts = DocxOptions::safe().properties(props);
        if cx.ar {
            let mut d = Defaults::default();
            d.rtl = true;
            d.lang = Lang::of("en-US", "ar-SA");
            // Arabic text falls back to Arial, which every Windows and Mac install has.
            d.fonts = Fonts {
                cs: Some("Arial".into()),
                ..d.fonts
            };
            opts = opts.defaults(d);
        }
        let mut w = DocxWriter::new(Vec::new(), opts)?;
        if cx.ar {
            w.set_section(SectionProps::new().rtl())?;
        }
        write(cx, self, info, &mut w)?;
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

/// Paragraph direction from the text it holds (always right to left in an Arabic report).
fn para(cx: Ctx, texts: &[&str]) -> ParaFormat {
    if cx.ar || texts.iter().any(|t| has_rtl(t)) {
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
    cx: Ctx,
    w: &mut DocxWriter<W>,
    base: ParaFormat,
    parts: &[(String, RunFormat)],
) -> Result<()> {
    let texts: Vec<&str> = parts.iter().map(|(t, _)| t.as_str()).collect();
    let f = if cx.ar || texts.iter().any(|t| has_rtl(t)) {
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
/// its place at the start. In an Arabic report the paragraph runs right to left, the label first.
fn labeled<W: std::io::Write>(
    cx: Ctx,
    w: &mut DocxWriter<W>,
    label: &str,
    value: &str,
) -> Result<()> {
    let value = clean(value);
    let inl = [
        Inline::Text(label, run(&RunFormat::new().bold(true), label)),
        Inline::Text(value.as_str(), run(&plain(), &value)),
    ];
    w.paragraph(&cx.p(), &inl)
}

fn counts(cx: Ctx, r: &DiffReport) -> Vec<(&'static str, usize)> {
    let c = r.counts();
    [
        (cx.t.edited, c.edited),
        (cx.t.added, c.added),
        (cx.t.removed, c.removed),
        (cx.t.moved, c.moved),
        (cx.t.formatting_changed, c.formatting_changed),
        (cx.t.sheets_renamed_or_hidden, c.sheets_renamed_or_hidden),
    ]
    .into_iter()
    .filter(|(_, c)| *c > 0)
    .collect()
}

/// "N changes found." in the right number form.
fn found(cx: Ctx, n: usize) -> String {
    let t = if cx.ar {
        match n {
            1 => cx.t.found_one,
            2 => cx.t.found_two,
            3..=10 => cx.t.found_few,
            _ => cx.t.found_many,
        }
    } else if n == 1 {
        cx.t.found_one
    } else {
        cx.t.found_many
    };
    t.replace("{n}", &n.to_string())
}

/// The heading a change is listed under.
fn group(cx: Ctx, c: &Change) -> String {
    if let Some(s) = &c.location.sheet {
        return s.clone();
    }
    let part = match c.location.part {
        Some(Part::Header) => Some(cx.t.header),
        Some(Part::Footer) => Some(cx.t.footer),
        Some(Part::Footnote) => Some(cx.t.footnotes),
        _ => None,
    };
    match part {
        Some(p) if c.location.sheet.is_none() => p.to_string(),
        _ => scope(&c.location).unwrap_or_else(|| cx.t.before_first_heading.to_string()),
    }
}

/// "§4.2" or the quoted heading, as in the text output.
fn section_text(cx: Ctx, section: Option<&str>) -> String {
    match section {
        None => cx.t.before_first_heading_ref.to_string(),
        some => section_ref(some),
    }
}

fn table_where(cx: Ctx, l: &Location) -> String {
    let mut s =
        cx.t.table_n
            .replace("{n}", &l.table.unwrap_or(1).to_string());
    if let Some(r) = l.row {
        s.push_str(&cx.t.table_row.replace("{row}", &r.to_string()));
    }
    if let Some(c) = l.column {
        s.push_str(&cx.t.table_column.replace("{column}", &c.to_string()));
    }
    s
}

fn write<W: std::io::Write>(
    cx: Ctx,
    r: &DiffReport,
    info: &ReportInfo,
    w: &mut DocxWriter<W>,
) -> Result<()> {
    w.text_paragraph(
        &cx.p().style("Title"),
        cx.t.title,
        &run(&RunFormat::new(), cx.t.title),
    )?;
    for (label, name) in [
        (cx.t.old_file, &info.old_name),
        (cx.t.new_file, &info.new_name),
    ] {
        labeled(cx, w, label, name)?;
    }
    if let Some(d) = &info.date {
        labeled(cx, w, cx.t.date, d)?;
    }
    heading(cx, w, 1, cx.t.summary)?;
    if r.changes.is_empty() {
        pieces(
            cx,
            w,
            ParaFormat::new(),
            &[(cx.t.identical.to_string(), plain())],
        )?;
        return Ok(());
    }
    pieces(
        cx,
        w,
        ParaFormat::new(),
        &[(found(cx, r.changes.len()), plain())],
    )?;
    let mut table = TableFormat::with_columns(2).style("TableGrid");
    if cx.ar {
        table = table.rtl();
    }
    w.begin_table(&table)?;
    w.begin_row(&RowFormat::new().header())?;
    for text in [cx.t.kind_of_change, cx.t.count] {
        w.begin_cell(&CellFormat::new())?;
        w.text_paragraph(&cx.p(), text, &run(&RunFormat::new().bold(true), text))?;
        w.end_cell()?;
    }
    w.end_row()?;
    for (label, n) in counts(cx, r) {
        w.begin_row(&RowFormat::new())?;
        for text in [label.to_string(), n.to_string()] {
            w.begin_cell(&CellFormat::new())?;
            w.text_paragraph(&cx.p(), &text, &run(&plain(), &text))?;
            w.end_cell()?;
        }
        w.end_row()?;
    }
    w.end_table()?;
    w.paragraph(&cx.p(), &[])?;
    heading(cx, w, 1, cx.t.changes_heading)?;
    let mut last: Option<String> = None;
    for c in &r.changes {
        let g = group(cx, c);
        if last.as_deref() != Some(g.as_str()) {
            let t = clean(&g);
            w.paragraph(
                &para(cx, &[&t]).style("Heading2"),
                &[Inline::Text(&t, run(&plain(), &t))],
            )?;
            last = Some(g);
        }
        change(cx, w, c)?;
    }
    Ok(())
}

/// A heading; right to left (with a right-to-left run) in an Arabic report.
fn heading<W: std::io::Write>(cx: Ctx, w: &mut DocxWriter<W>, level: u8, text: &str) -> Result<()> {
    if !cx.ar {
        return w.heading(level, text);
    }
    w.paragraph(
        &cx.p().style(&format!("Heading{level}")),
        &[Inline::Text(text, run(&plain(), text))],
    )
}

/// A muted line saying where a change is.
fn where_line<W: std::io::Write>(
    cx: Ctx,
    w: &mut DocxWriter<W>,
    label: &str,
    c: &Change,
) -> Result<()> {
    let mut s = label.to_string();
    let l: &Location = &c.location;
    if l.table.is_some() {
        s = format!("{s} · {}", table_where(cx, l));
    } else if let Some(cell) = &l.cell {
        s = format!("{s} · {}", cx.t.cell_at.replace("{cell}", cell));
        if let Some(f) = c.from.as_ref().and_then(|f| f.cell.as_ref()) {
            s = format!("{s} {}", cx.t.was.replace("{cell}", f));
        }
    } else if let Some(row) = l.row {
        s = format!("{s} · {}", cx.t.row_at.replace("{row}", &row.to_string()));
    }
    let s = clean(&s);
    w.text_paragraph(&cx.p().keep_next(true), &s, &run(&muted(), &s))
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
/// right-to-left texts would point the wrong way) or the report is Arabic.
fn before_after<W: std::io::Write>(
    cx: Ctx,
    w: &mut DocxWriter<W>,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<()> {
    let show = |v: Option<&str>| match v {
        Some(s) if !s.is_empty() => clean(s),
        _ => cx.t.empty.to_string(),
    };
    let (o, n) = (show(old), show(new));
    if cx.ar || has_rtl(&o) || has_rtl(&n) {
        pieces(
            cx,
            w,
            ParaFormat::new(),
            &[(cx.t.old.to_string(), muted()), (o, old_run())],
        )?;
        pieces(
            cx,
            w,
            ParaFormat::new(),
            &[(cx.t.new.to_string(), muted()), (n, new_run())],
        )
    } else {
        pieces(
            cx,
            w,
            ParaFormat::new(),
            &[(o, old_run()), (" → ".to_string(), plain()), (n, new_run())],
        )
    }
}

fn change<W: std::io::Write>(cx: Ctx, w: &mut DocxWriter<W>, c: &Change) -> Result<()> {
    let old = c.old.as_deref();
    let new = c.new.as_deref();
    let text = |v: Option<&str>| clean(v.unwrap_or_default());
    let f = ParaFormat::new;
    match c.kind {
        ChangeKind::Added => {
            where_line(cx, w, cx.t.added, c)?;
            pieces(cx, w, f(), &[(text(new), new_run())])
        }
        ChangeKind::Removed => {
            where_line(cx, w, cx.t.removed, c)?;
            pieces(cx, w, f(), &[(text(old), old_run())])
        }
        ChangeKind::Edited => {
            where_line(cx, w, cx.t.edited, c)?;
            if c.spans.is_empty() {
                before_after(cx, w, old, new)
            } else {
                pieces(cx, w, f(), &spans(c))
            }
        }
        ChangeKind::Moved => {
            where_line(cx, w, cx.t.moved, c)?;
            pieces(cx, w, f(), &[(text(c.text.as_deref()), plain())])?;
            let from = section_text(cx, c.from.as_ref().and_then(|f| f.section.as_deref()));
            let to = section_text(cx, c.location.section.as_deref());
            let s = clean(
                &cx.t
                    .moved_from_to
                    .replace("{from}", &from)
                    .replace("{to}", &to),
            );
            let fm = if cx.ar { run(&muted(), &s) } else { muted() };
            w.text_paragraph(&cx.p(), &s, &fm)
        }
        ChangeKind::FormatChanged => {
            where_line(cx, w, cx.t.formatting_changed, c)?;
            pieces(cx, w, f(), &[(text(c.text.as_deref()), plain())])?;
            before_after(cx, w, old, new)
        }
        ChangeKind::CellChanged => {
            where_line(cx, w, cx.t.changed_cell, c)?;
            before_after(cx, w, old, new)?;
            if c.old_formula.is_some() || c.new_formula.is_some() {
                let g =
                    |v: &Option<String>| v.clone().unwrap_or_else(|| cx.t.no_formula.to_string());
                if cx.ar {
                    for (label, v) in [
                        (cx.t.formula_old, &c.old_formula),
                        (cx.t.formula_new, &c.new_formula),
                    ] {
                        let s = clean(&format!("{label}{}", g(v)));
                        w.text_paragraph(&cx.p(), &s, &run(&muted(), &s))?;
                    }
                } else {
                    let s = clean(
                        &cx.t
                            .formula_line
                            .replace("{old}", &g(&c.old_formula))
                            .replace("{new}", &g(&c.new_formula)),
                    );
                    w.text_paragraph(&ParaFormat::new(), &s, &muted())?;
                }
            }
            Ok(())
        }
        ChangeKind::RowAdded | ChangeKind::RowRemoved => {
            let added = c.kind == ChangeKind::RowAdded;
            where_line(
                cx,
                w,
                if added {
                    cx.t.row_added
                } else {
                    cx.t.row_removed
                },
                c,
            )?;
            let (t, fm) = if added {
                (new, new_run())
            } else {
                (old, old_run())
            };
            pieces(cx, w, f(), &[(text(t), fm)])
        }
        ChangeKind::SheetAdded => where_line(cx, w, cx.t.sheet_added, c),
        ChangeKind::SheetRemoved => where_line(cx, w, cx.t.sheet_removed, c),
        ChangeKind::SheetRenamed => {
            where_line(cx, w, cx.t.sheet_renamed, c)?;
            before_after(cx, w, old, new)
        }
        ChangeKind::SheetVisibilityChanged => {
            where_line(cx, w, cx.t.sheet_visibility_changed, c)?;
            before_after(cx, w, old, new)
        }
    }
}
