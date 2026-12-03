//! Styles: document defaults, the built-in styles Word expects, and your own.

use super::format::{check_id, ParaFormat, RunFormat};
use super::table::{Margins, TableBorders, TableConditionFormat};
use super::types::{str_el, Align, Border, BorderStyle, Color, Fonts, Lang, Length, Underline};
use super::xml::{attr, num_i, DECL};
use crate::error::{invalid, Result};

/// What a style applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum StyleKind {
    Paragraph,
    Character,
    Table,
    Numbering,
}

impl StyleKind {
    fn xml(self) -> &'static str {
        match self {
            StyleKind::Paragraph => "paragraph",
            StyleKind::Character => "character",
            StyleKind::Table => "table",
            StyleKind::Numbering => "numbering",
        }
    }
    pub fn from_name(s: &str) -> Option<StyleKind> {
        Some(match s {
            "paragraph" => StyleKind::Paragraph,
            "character" => StyleKind::Character,
            "table" => StyleKind::Table,
            "numbering" => StyleKind::Numbering,
            _ => return None,
        })
    }
}

/// The look of a table style.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct TableStyleDef {
    pub borders: Option<TableBorders>,
    pub cell_margins: Option<Margins>,
    /// Rows in a band (1 by default).
    pub row_band_size: Option<u32>,
    pub col_band_size: Option<u32>,
    pub conditions: Vec<TableConditionFormat>,
}

/// A style.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StyleDef {
    /// The id used to refer to it (`Heading1`, `NoteText`).
    pub id: String,
    /// The name Word shows (`heading 1`, `Note Text`). Word's built-in names are lower case for headings
    /// and a few others; [`builtin_name`] gives them.
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    /// The style the next paragraph gets after pressing Enter.
    pub next: Option<String>,
    /// The character style a paragraph style is linked to (and the reverse).
    pub link: Option<String>,
    pub ui_priority: Option<u32>,
    /// Show it in the Styles gallery.
    pub quick_format: bool,
    pub semi_hidden: bool,
    pub unhide_when_used: bool,
    /// The default style of its kind (one per kind).
    pub default: bool,
    /// Do not let the user change it.
    pub locked: bool,
    pub para: ParaFormat,
    pub run: RunFormat,
    pub table: Option<TableStyleDef>,
}

impl StyleDef {
    pub fn new(kind: StyleKind, id: &str, name: &str) -> StyleDef {
        StyleDef {
            id: id.into(),
            name: name.into(),
            kind,
            based_on: None,
            next: None,
            link: None,
            ui_priority: None,
            quick_format: false,
            semi_hidden: false,
            unhide_when_used: false,
            default: false,
            locked: false,
            para: ParaFormat::default(),
            run: RunFormat::default(),
            table: None,
        }
    }
    pub fn paragraph(id: &str, name: &str) -> StyleDef {
        StyleDef::new(StyleKind::Paragraph, id, name)
    }
    pub fn character(id: &str, name: &str) -> StyleDef {
        StyleDef::new(StyleKind::Character, id, name)
    }
    pub fn table(id: &str, name: &str) -> StyleDef {
        let mut s = StyleDef::new(StyleKind::Table, id, name);
        s.table = Some(TableStyleDef::default());
        s
    }
    #[must_use]
    pub fn based_on(mut self, id: &str) -> Self {
        self.based_on = Some(id.into());
        self
    }
    #[must_use]
    pub fn next(mut self, id: &str) -> Self {
        self.next = Some(id.into());
        self
    }
    #[must_use]
    pub fn link(mut self, id: &str) -> Self {
        self.link = Some(id.into());
        self
    }
    #[must_use]
    pub fn quick(mut self) -> Self {
        self.quick_format = true;
        self
    }
    #[must_use]
    pub fn priority(mut self, n: u32) -> Self {
        self.ui_priority = Some(n);
        self
    }
    #[must_use]
    pub fn para(mut self, p: ParaFormat) -> Self {
        self.para = p;
        self
    }
    #[must_use]
    pub fn run(mut self, r: RunFormat) -> Self {
        self.run = r;
        self
    }
    #[must_use]
    pub fn table_def(mut self, t: TableStyleDef) -> Self {
        self.table = Some(t);
        self
    }

    pub(super) fn check(&self) -> Result<()> {
        check_id(&self.id)?;
        if self.name.is_empty() || self.name.len() > 200 {
            return Err(invalid(format!("Style \"{}\" needs a name", self.id)));
        }
        for r in [&self.based_on, &self.next, &self.link]
            .into_iter()
            .flatten()
        {
            check_id(r)?;
        }
        if self.based_on.as_deref() == Some(self.id.as_str()) {
            return Err(invalid(format!("Style \"{}\" is based on itself", self.id)));
        }
        if self.kind != StyleKind::Paragraph && !self.para.is_empty() {
            // Table styles may carry paragraph formatting; character styles may not.
            if self.kind == StyleKind::Character {
                return Err(invalid(format!(
                    "Style \"{}\" is a character style and cannot have paragraph formatting",
                    self.id
                )));
            }
        }
        if self.kind != StyleKind::Table && self.table.is_some() {
            return Err(invalid(format!(
                "Style \"{}\" has table formatting but is not a table style",
                self.id
            )));
        }
        self.para.check()?;
        self.run.check()?;
        if let Some(t) = &self.table {
            if let Some(b) = &t.borders {
                b.check()?;
            }
        }
        Ok(())
    }

    pub(super) fn write(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(b"<w:style w:type=\"");
        o.extend_from_slice(self.kind.xml().as_bytes());
        o.push(b'"');
        if self.default {
            o.extend_from_slice(b" w:default=\"1\"");
        }
        o.extend_from_slice(b" w:styleId=\"");
        attr(o, &self.id);
        o.extend_from_slice(b"\"><w:name w:val=\"");
        attr(o, &self.name);
        o.extend_from_slice(b"\"/>");
        if let Some(b) = &self.based_on {
            str_el(o, "basedOn", b);
        }
        if let Some(n) = &self.next {
            str_el(o, "next", n);
        }
        if let Some(l) = &self.link {
            str_el(o, "link", l);
        }
        if let Some(p) = self.ui_priority {
            super::types::val_el(o, "uiPriority", i64::from(p));
        }
        if self.semi_hidden {
            o.extend_from_slice(b"<w:semiHidden/>");
        }
        if self.unhide_when_used {
            o.extend_from_slice(b"<w:unhideWhenUsed/>");
        }
        if self.quick_format {
            o.extend_from_slice(b"<w:qFormat/>");
        }
        if self.locked {
            o.extend_from_slice(b"<w:locked/>");
        }
        if !self.para.is_empty() {
            o.extend_from_slice(b"<w:pPr>");
            self.para.write_props(o);
            o.extend_from_slice(b"</w:pPr>");
        }
        self.run.write_rpr(o);
        if let Some(t) = &self.table {
            o.extend_from_slice(b"<w:tblPr>");
            if let Some(n) = t.row_band_size {
                super::types::val_el(o, "tblStyleRowBandSize", i64::from(n));
            }
            if let Some(n) = t.col_band_size {
                super::types::val_el(o, "tblStyleColBandSize", i64::from(n));
            }
            if let Some(b) = &t.borders {
                b.write(o, "tblBorders");
            }
            if let Some(m) = &t.cell_margins {
                m.write(o, "tblCellMar");
            }
            o.extend_from_slice(b"</w:tblPr>");
            for c in &t.conditions {
                c.write(o);
            }
        }
        o.extend_from_slice(b"</w:style>");
    }
}

/// The document defaults: what a run and a paragraph are before any style is applied.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Defaults {
    pub fonts: Fonts,
    /// Font size in points.
    pub size: f32,
    pub lang: Lang,
    /// Every paragraph is right to left unless it says otherwise.
    pub rtl: bool,
    /// Space after a paragraph, in points (Word's own default is 8).
    pub space_after_pt: f32,
    /// Line spacing as a multiple of a single line (Word's own default is 1.08).
    pub line_spacing: f32,
}

impl Default for Defaults {
    fn default() -> Self {
        Defaults {
            fonts: Fonts {
                ascii: Some("Calibri".into()),
                h_ansi: Some("Calibri".into()),
                east_asia: Some("Calibri".into()),
                // Arabic and other complex scripts: a font every Windows and Mac install has.
                cs: Some("Arial".into()),
            },
            size: 11.0,
            lang: Lang {
                val: Some("en-US".into()),
                east_asia: Some("en-US".into()),
                bidi: Some("ar-SA".into()),
            },
            rtl: false,
            space_after_pt: 8.0,
            line_spacing: 1.08,
        }
    }
}

impl Defaults {
    /// Defaults for Arabic documents: Arabic is the language, text is right to left and the complex-script
    /// font is Arial (change it with [`Fonts::cs`]).
    pub fn arabic() -> Defaults {
        Defaults {
            lang: Lang {
                val: Some("ar-SA".into()),
                east_asia: Some("en-US".into()),
                bidi: Some("ar-SA".into()),
            },
            rtl: true,
            ..Defaults::default()
        }
    }
    pub(super) fn check(&self) -> Result<()> {
        if !(self.size.is_finite() && (1.0..=400.0).contains(&self.size)) {
            return Err(invalid("The default font size is 1 to 400 points"));
        }
        if !(self.space_after_pt.is_finite() && (0.0..=1584.0).contains(&self.space_after_pt)) {
            return Err(invalid("The default space after is 0 to 1584 points"));
        }
        if !(self.line_spacing.is_finite() && (0.1..=132.0).contains(&self.line_spacing)) {
            return Err(invalid("The default line spacing is 0.1 to 132 lines"));
        }
        self.lang.check()
    }
}

/// The name Word shows for a built-in style id (`Heading1` is `heading 1`), when `id` is one.
pub fn builtin_name(id: &str) -> Option<&'static str> {
    builtin_ids()
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, n)| *n)
}

fn builtin_ids() -> &'static [(&'static str, &'static str)] {
    &[
        ("Normal", "Normal"),
        ("Heading1", "heading 1"),
        ("Heading2", "heading 2"),
        ("Heading3", "heading 3"),
        ("Heading4", "heading 4"),
        ("Heading5", "heading 5"),
        ("Heading6", "heading 6"),
        ("Heading7", "heading 7"),
        ("Heading8", "heading 8"),
        ("Heading9", "heading 9"),
        ("Title", "Title"),
        ("Subtitle", "Subtitle"),
        ("Caption", "caption"),
        ("FootnoteText", "footnote text"),
        ("FootnoteReference", "footnote reference"),
        ("EndnoteText", "endnote text"),
        ("EndnoteReference", "endnote reference"),
        ("Header", "header"),
        ("Footer", "footer"),
        ("Hyperlink", "Hyperlink"),
        ("FollowedHyperlink", "FollowedHyperlink"),
        ("TOCHeading", "TOC Heading"),
        ("TOC1", "toc 1"),
        ("TOC2", "toc 2"),
        ("TOC3", "toc 3"),
        ("TOC4", "toc 4"),
        ("TOC5", "toc 5"),
        ("TOC6", "toc 6"),
        ("TOC7", "toc 7"),
        ("TOC8", "toc 8"),
        ("TOC9", "toc 9"),
        ("ListParagraph", "List Paragraph"),
        ("Quote", "Quote"),
        ("IntenseQuote", "Intense Quote"),
        ("Strong", "Strong"),
        ("Emphasis", "Emphasis"),
        ("CommentText", "annotation text"),
        ("CommentReference", "annotation reference"),
        ("TableGrid", "Table Grid"),
        ("PlaceholderText", "Placeholder Text"),
        ("NoSpacing", "No Spacing"),
        ("ListBullet", "List Bullet"),
        ("ListNumber", "List Number"),
    ]
}

/// The built-in styles, in the look of Word's own default template (with complex-script sizes kept in step,
/// so Arabic headings are as large and bold as Latin ones).
pub(super) fn builtin_styles(d: &Defaults) -> Vec<StyleDef> {
    let _ = d;
    let blue = Color::rgb(0x2F5496);
    let dark = Color::rgb(0x1F3763);
    let head_font = Fonts {
        ascii: Some("Calibri Light".into()),
        h_ansi: Some("Calibri Light".into()),
        east_asia: Some("Calibri Light".into()),
        cs: Some("Arial".into()),
    };
    let mut v: Vec<StyleDef> = Vec::new();
    let mut normal = StyleDef::paragraph("Normal", "Normal").quick();
    normal.default = true;
    v.push(normal);
    let mut dpf = StyleDef::character("DefaultParagraphFont", "Default Paragraph Font").priority(1);
    dpf.default = true;
    dpf.semi_hidden = true;
    dpf.unhide_when_used = true;
    v.push(dpf);
    let mut tn = StyleDef::table("TableNormal", "Normal Table").priority(99);
    tn.default = true;
    tn.semi_hidden = true;
    tn.unhide_when_used = true;
    tn.table = Some(TableStyleDef {
        cell_margins: Some(Margins::new(Length(0), Length(108), Length(0), Length(108))),
        ..TableStyleDef::default()
    });
    v.push(tn);
    let mut nl = StyleDef::new(StyleKind::Numbering, "NoList", "No List").priority(99);
    nl.default = true;
    nl.semi_hidden = true;
    nl.unhide_when_used = true;
    v.push(nl);

    // Headings: (size, color, italic, space before)
    let heads: [(f32, Color, bool, f32); 9] = [
        (16.0, blue, false, 12.0),
        (13.0, blue, false, 2.0),
        (12.0, dark, false, 2.0),
        (11.0, blue, true, 2.0),
        (11.0, blue, false, 2.0),
        (11.0, dark, false, 2.0),
        (11.0, dark, true, 2.0),
        (10.5, Color::rgb(0x272727), true, 2.0),
        (10.5, Color::rgb(0x272727), false, 2.0),
    ];
    for (i, (size, color, italic, before)) in heads.iter().enumerate() {
        let n = i + 1;
        let mut s = StyleDef::paragraph(&format!("Heading{n}"), &format!("heading {n}"))
            .based_on("Normal")
            .next("Normal")
            .priority(9)
            .run(
                RunFormat::default()
                    .fonts(head_font.clone())
                    .size(*size)
                    .color(*color)
                    .italic(*italic),
            );
        s.quick_format = n <= 3;
        s.unhide_when_used = true;
        s.para = ParaFormat::default()
            .keep_next(true)
            .keep_lines(true)
            .space_before(Length::pt(f64::from(*before)))
            .space_after(Length::pt(0.0))
            .outline_level(i as u8);
        v.push(s);
    }
    let mut title = StyleDef::paragraph("Title", "Title")
        .based_on("Normal")
        .next("Normal")
        .priority(10)
        .quick()
        .run(
            RunFormat::default()
                .fonts(head_font.clone())
                .size(28.0)
                .spacing_pt(-0.5)
                .no_proof(false),
        );
    title.run.no_proof = None;
    title.run.spacing_pt = Some(-0.5);
    title.para = ParaFormat::default()
        .contextual_spacing(true)
        .space_after(Length::pt(0.0));
    v.push(title);
    v.push(
        StyleDef::paragraph("Subtitle", "Subtitle")
            .based_on("Normal")
            .next("Normal")
            .priority(11)
            .quick()
            .run(
                RunFormat::default()
                    .size(14.0)
                    .color(Color::rgb(0x5A5A5A))
                    .spacing_pt(0.75),
            ),
    );
    v.push(
        StyleDef::paragraph("Caption", "caption")
            .based_on("Normal")
            .next("Normal")
            .priority(35)
            .quick()
            .run(
                RunFormat::default()
                    .italic(true)
                    .size(9.0)
                    .color(Color::rgb(0x44546A)),
            )
            .para(ParaFormat::default().space_after(Length::pt(10.0))),
    );
    v.push(
        StyleDef::paragraph("FootnoteText", "footnote text")
            .based_on("Normal")
            .link("FootnoteTextChar")
            .priority(99)
            .run(RunFormat::default().size(10.0))
            .para(
                ParaFormat::default()
                    .space_after(Length::pt(0.0))
                    .line(super::format::LineSpacing::Multiple(1.0)),
            ),
    );
    let mut fnc = StyleDef::character("FootnoteTextChar", "Footnote Text Char")
        .based_on("DefaultParagraphFont")
        .link("FootnoteText")
        .priority(99)
        .run(RunFormat::default().size(10.0));
    fnc.unhide_when_used = false;
    v.push(fnc);
    let mut fnr = StyleDef::character("FootnoteReference", "footnote reference")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(RunFormat::default().vert_align(super::types::VertAlign::Superscript));
    fnr.unhide_when_used = true;
    v.push(fnr);
    v.push(
        StyleDef::paragraph("EndnoteText", "endnote text")
            .based_on("Normal")
            .link("EndnoteTextChar")
            .priority(99)
            .run(RunFormat::default().size(10.0))
            .para(
                ParaFormat::default()
                    .space_after(Length::pt(0.0))
                    .line(super::format::LineSpacing::Multiple(1.0)),
            ),
    );
    v.push(
        StyleDef::character("EndnoteTextChar", "Endnote Text Char")
            .based_on("DefaultParagraphFont")
            .link("EndnoteText")
            .priority(99)
            .run(RunFormat::default().size(10.0)),
    );
    let mut enr = StyleDef::character("EndnoteReference", "endnote reference")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(RunFormat::default().vert_align(super::types::VertAlign::Superscript));
    enr.unhide_when_used = true;
    v.push(enr);
    let centre_right = |a: i32, b: i32| {
        ParaFormat::default()
            .space_after(Length::pt(0.0))
            .line(super::format::LineSpacing::Multiple(1.0))
            .tab(super::format::TabStop::new(
                Length(a),
                super::types::TabKind::Center,
            ))
            .tab(super::format::TabStop::new(
                Length(b),
                super::types::TabKind::Right,
            ))
    };
    let mut h = StyleDef::paragraph("Header", "header")
        .based_on("Normal")
        .priority(99)
        .para(centre_right(4513, 9026));
    h.unhide_when_used = true;
    v.push(h);
    let mut f = StyleDef::paragraph("Footer", "footer")
        .based_on("Normal")
        .priority(99)
        .para(centre_right(4513, 9026));
    f.unhide_when_used = true;
    v.push(f);
    let mut hl = StyleDef::character("Hyperlink", "Hyperlink")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(
            RunFormat::default()
                .color(Color::rgb(0x0563C1))
                .underline(Underline::Single),
        );
    hl.unhide_when_used = true;
    v.push(hl);
    let mut fh = StyleDef::character("FollowedHyperlink", "FollowedHyperlink")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(
            RunFormat::default()
                .color(Color::rgb(0x954F72))
                .underline(Underline::Single),
        );
    fh.unhide_when_used = true;
    v.push(fh);
    let mut th = StyleDef::paragraph("TOCHeading", "TOC Heading")
        .based_on("Heading1")
        .next("Normal")
        .priority(39);
    th.unhide_when_used = true;
    th.quick_format = true;
    th.para = ParaFormat::default().outline_level(9);
    v.push(th);
    for n in 1..=9u32 {
        let mut s = StyleDef::paragraph(&format!("TOC{n}"), &format!("toc {n}"))
            .based_on("Normal")
            .next("Normal")
            .priority(39)
            .para(
                ParaFormat::default()
                    .space_after(Length::pt(5.0))
                    .indent_start(Length(220 * (n as i32 - 1))),
            );
        s.unhide_when_used = true;
        v.push(s);
    }
    v.push(
        StyleDef::paragraph("ListParagraph", "List Paragraph")
            .based_on("Normal")
            .priority(34)
            .quick()
            .para(
                ParaFormat::default()
                    .indent_start(Length(720))
                    .contextual_spacing(true),
            ),
    );
    v.push(
        StyleDef::paragraph("Quote", "Quote")
            .based_on("Normal")
            .next("Normal")
            .priority(29)
            .quick()
            .run(
                RunFormat::default()
                    .italic(true)
                    .color(Color::rgb(0x404040)),
            )
            .para(
                ParaFormat::default()
                    .align(Align::Center)
                    .space_before(Length::pt(10.0))
                    .space_after(Length::pt(8.0))
                    .indent_start(Length(864))
                    .indent_end(Length(864)),
            ),
    );
    v.push(
        StyleDef::paragraph("IntenseQuote", "Intense Quote")
            .based_on("Normal")
            .next("Normal")
            .priority(30)
            .quick()
            .run(RunFormat::default().italic(true).color(blue))
            .para(
                ParaFormat::default()
                    .align(Align::Center)
                    .space_before(Length::pt(18.0))
                    .space_after(Length::pt(18.0))
                    .indent_start(Length(864))
                    .indent_end(Length(864))
                    .borders(super::format::ParaBorders {
                        top: Some(Border::new(BorderStyle::Single, 0.5, blue).space(10)),
                        bottom: Some(Border::new(BorderStyle::Single, 0.5, blue).space(10)),
                        ..super::format::ParaBorders::default()
                    }),
            ),
    );
    v.push(
        StyleDef::character("Strong", "Strong")
            .based_on("DefaultParagraphFont")
            .priority(22)
            .quick()
            .run(RunFormat::default().bold(true)),
    );
    v.push(
        StyleDef::character("Emphasis", "Emphasis")
            .based_on("DefaultParagraphFont")
            .priority(20)
            .quick()
            .run(RunFormat::default().italic(true)),
    );
    let mut ct = StyleDef::paragraph("CommentText", "annotation text")
        .based_on("Normal")
        .link("CommentTextChar")
        .priority(99)
        .run(RunFormat::default().size(10.0))
        .para(
            ParaFormat::default()
                .line(super::format::LineSpacing::Multiple(1.0))
                .space_after(Length::pt(0.0)),
        );
    ct.unhide_when_used = true;
    v.push(ct);
    v.push(
        StyleDef::character("CommentTextChar", "Comment Text Char")
            .based_on("DefaultParagraphFont")
            .link("CommentText")
            .priority(99)
            .run(RunFormat::default().size(10.0)),
    );
    let mut cr = StyleDef::character("CommentReference", "annotation reference")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(RunFormat::default().size(8.0));
    cr.unhide_when_used = true;
    cr.semi_hidden = true;
    v.push(cr);
    let mut tg = StyleDef::table("TableGrid", "Table Grid")
        .based_on("TableNormal")
        .priority(39)
        .para(
            ParaFormat::default()
                .space_after(Length::pt(0.0))
                .line(super::format::LineSpacing::Multiple(1.0)),
        );
    tg.table = Some(TableStyleDef {
        borders: Some(TableBorders::grid(Border::single())),
        ..TableStyleDef::default()
    });
    v.push(tg);
    let mut ph = StyleDef::character("PlaceholderText", "Placeholder Text")
        .based_on("DefaultParagraphFont")
        .priority(99)
        .run(RunFormat::default().color(Color::rgb(0x808080)));
    ph.semi_hidden = true;
    v.push(ph);
    v.push(
        StyleDef::paragraph("NoSpacing", "No Spacing")
            .based_on("Normal")
            .priority(1)
            .quick()
            .para(
                ParaFormat::default()
                    .space_after(Length::pt(0.0))
                    .line(super::format::LineSpacing::Multiple(1.0)),
            ),
    );
    for (id, name) in [("ListBullet", "List Bullet"), ("ListNumber", "List Number")] {
        let mut s = StyleDef::paragraph(id, name)
            .based_on("Normal")
            .priority(99)
            .para(ParaFormat::default().contextual_spacing(true));
        s.unhide_when_used = true;
        v.push(s);
    }
    v
}

pub(super) fn write_styles(d: &Defaults, styles: &[StyleDef]) -> Vec<u8> {
    let mut o = Vec::with_capacity(32 * 1024);
    o.extend_from_slice(DECL);
    o.extend_from_slice(b"<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:docDefaults><w:rPrDefault><w:rPr>");
    d.fonts.write(&mut o);
    let sz = (f64::from(d.size) * 2.0).round() as i64;
    super::types::val_el(&mut o, "sz", sz);
    super::types::val_el(&mut o, "szCs", sz);
    d.lang.write(&mut o);
    o.extend_from_slice(b"</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>");
    if d.rtl {
        o.extend_from_slice(b"<w:bidi/>");
    }
    o.extend_from_slice(b"<w:spacing w:after=\"");
    num_i(&mut o, (f64::from(d.space_after_pt) * 20.0).round() as i64);
    o.extend_from_slice(b"\" w:line=\"");
    num_i(&mut o, (f64::from(d.line_spacing) * 240.0).round() as i64);
    o.extend_from_slice(b"\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>");
    for s in styles {
        s.write(&mut o);
    }
    o.extend_from_slice(b"</w:styles>");
    o
}
