//! Write documents with `fetlar::write::docx` and read them back with Fetlar's own reader and the zip.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::write::docx::{
    Align, BreakKind, CellFormat, Color, DocxOptions, DocxWriter, Field, HeaderFooterRefs, Inline,
    Length, Link, ListDef, NumberFormat, PaperSize, ParaFormat, RowFormat, RunFormat, SectionProps,
    SectionStart, TableFormat, TocEntry, TocOptions, VMerge,
};
use fetlar::{Block, Document, Kind, Options};
use std::io::Read;

fn new() -> DocxWriter<Vec<u8>> {
    DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap()
}

fn read(bytes: Vec<u8>) -> Document {
    fetlar::read_bytes(bytes, &Options::default()).unwrap()
}

fn blocks(d: &Document) -> &[Block] {
    &d.pages[0].blocks
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn names(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    z.file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect()
}

fn p(w: &mut DocxWriter<Vec<u8>>, text: &str) {
    w.text_paragraph(&ParaFormat::new(), text, &RunFormat::new())
        .unwrap();
}

#[test]
fn arabic_rtl_paragraphs_and_headings_read_back() {
    let mut w = new();
    w.text_paragraph(
        &ParaFormat::new().style("Heading1").rtl(),
        "خطة الطوارئ",
        &RunFormat::new().rtl(true),
    )
    .unwrap();
    w.text_paragraph(
        &ParaFormat::new().rtl().align(Align::Both),
        "تهدف هذه الخطة إلى حماية الموظفين.",
        &RunFormat::new().rtl(true).bold(true),
    )
    .unwrap();
    p(&mut w, "English stays left to right.");
    let bytes = w.finish().unwrap();
    let doc = read(bytes.clone());
    let b = blocks(&doc);
    assert_eq!(b[0].kind, Kind::Heading);
    assert_eq!(b[0].text, "خطة الطوارئ");
    assert!(b[0].rtl);
    assert!(b[1].rtl);
    assert!(!b[2].rtl);
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("<w:bidi/>"));
    assert!(xml.contains("<w:rtl/>"));
    // Bold on an Arabic run needs the complex-script variant too.
    assert!(xml.contains("<w:b/><w:bCs/>"));
    let styles = part(&bytes, "word/styles.xml");
    assert!(styles.contains("w:bidi=\"ar-SA\""));
    assert!(styles.contains("w:cs=\"Arial\""));
}

#[test]
fn lists_have_real_numbers() {
    let mut w = new();
    let dec = w.add_list(ListDef::numbered()).unwrap();
    let abjad = w
        .add_list(ListDef::numbered_in(NumberFormat::ArabicAbjad))
        .unwrap();
    let hindi = w
        .add_list(ListDef::numbered_in(NumberFormat::HindiNumbers))
        .unwrap();
    let legal = w.add_list(ListDef::legal()).unwrap();
    let n1 = w.list_instance(dec).unwrap();
    let n2 = w.list_instance(dec).unwrap();
    let na = w.list_instance(abjad).unwrap();
    let nh = w.list_instance(hindi).unwrap();
    let nl = w.list_instance(legal).unwrap();
    let nr = w.restart_list(dec, &[(0, 5)]).unwrap();
    let item =
        |w: &mut DocxWriter<Vec<u8>>, n: fetlar::write::docx::ListInstance, l: u8, t: &str| {
            w.text_paragraph(
                &ParaFormat::new().style("ListParagraph").numbering(n, l),
                t,
                &RunFormat::new(),
            )
            .unwrap();
        };
    item(&mut w, n1, 0, "one");
    item(&mut w, n1, 1, "one-a");
    item(&mut w, n1, 0, "two");
    item(&mut w, n2, 0, "again one");
    item(&mut w, na, 0, "alef");
    item(&mut w, na, 0, "ba");
    item(&mut w, nh, 0, "arabic one");
    item(&mut w, nh, 0, "arabic two");
    item(&mut w, nl, 0, "L1");
    item(&mut w, nl, 1, "L1.1");
    item(&mut w, nl, 2, "L1.1.1");
    item(&mut w, nr, 0, "five");
    let doc = read(w.finish().unwrap());
    let labels: Vec<_> = blocks(&doc)
        .iter()
        .map(|b| (b.label.clone().unwrap_or_default(), b.level.unwrap_or(-1)))
        .collect();
    assert_eq!(
        labels,
        vec![
            ("1.".into(), 0),
            ("a.".into(), 1),
            ("2.".into(), 0),
            ("1.".into(), 0),
            ("أ.".into(), 0),
            ("ب.".into(), 0),
            ("١.".into(), 0),
            ("٢.".into(), 0),
            ("1".into(), 0),
            ("1.1".into(), 1),
            ("1.1.1".into(), 2),
            ("5.".into(), 0),
        ]
    );
}

#[test]
fn bullets_are_unordered() {
    let mut w = new();
    let b = w.add_list(ListDef::bullets()).unwrap();
    let n = w.list_instance(b).unwrap();
    w.text_paragraph(&ParaFormat::new().numbering(n, 0), "dot", &RunFormat::new())
        .unwrap();
    let doc = read(w.finish().unwrap());
    let b = &blocks(&doc)[0];
    assert_eq!(b.kind, Kind::ListItem);
    assert_eq!(b.ordered, Some(false));
}

#[test]
fn tables_with_merges_nested_and_padding() {
    let mut w = new();
    w.begin_table(&TableFormat::with_columns(3).style("TableGrid"))
        .unwrap();
    w.begin_row(&RowFormat::new().header()).unwrap();
    for t in ["A", "B", "C"] {
        w.begin_cell(&CellFormat::new()).unwrap();
        w.text_paragraph(&ParaFormat::new(), t, &RunFormat::new())
            .unwrap();
        w.end_cell().unwrap();
    }
    w.end_row().unwrap();
    w.begin_row(&RowFormat::new()).unwrap();
    w.begin_cell(&CellFormat::new().span(2)).unwrap();
    w.text_paragraph(&ParaFormat::new(), "wide", &RunFormat::new())
        .unwrap();
    w.end_cell().unwrap();
    // A nested table ending the cell, which must still end with a paragraph.
    w.begin_cell(&CellFormat::new().v_merge(VMerge::Restart))
        .unwrap();
    w.begin_table(&TableFormat::with_columns(1)).unwrap();
    w.begin_row(&RowFormat::new()).unwrap();
    w.begin_cell(&CellFormat::new()).unwrap();
    w.text_paragraph(&ParaFormat::new(), "inner", &RunFormat::new())
        .unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    // A short row is padded; the third cell continues the merge.
    w.begin_row(&RowFormat::new()).unwrap();
    w.begin_cell(&CellFormat::new()).unwrap();
    w.text_paragraph(&ParaFormat::new(), "x", &RunFormat::new())
        .unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    let bytes = w.finish().unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("<w:gridSpan w:val=\"2\"/>"));
    assert!(xml.contains("<w:vMerge w:val=\"restart\"/>"));
    assert!(xml.contains("<w:tblHeader/>"));
    // Every cell ends with a paragraph.
    assert!(!xml.contains("</w:tbl></w:tc>"));
    let doc = read(bytes);
    let t = blocks(&doc).iter().find(|b| b.kind == Kind::Table).unwrap();
    let rows = t.rows.as_ref().unwrap();
    assert_eq!(rows[0], ["A", "B", "C"]);
    assert_eq!(rows[1][0], "wide");
    assert_eq!(rows[2].len(), 3);
}

#[test]
fn table_errors_are_reported_before_anything_is_written() {
    let mut w = new();
    w.begin_table(&TableFormat::with_columns(2)).unwrap();
    assert!(w.text("x", &RunFormat::new()).is_err());
    assert!(w
        .begin_paragraph(&ParaFormat::new())
        .unwrap_err()
        .to_string()
        .contains("row"));
    w.begin_row(&RowFormat::new()).unwrap();
    // Three columns of span in a two column table.
    assert!(w.begin_cell(&CellFormat::new().span(3)).is_err());
    assert!(w.end_table().is_err());
    w.begin_cell(&CellFormat::new()).unwrap();
    assert!(w.end_row().is_err());
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    // The writer is still usable.
    p(&mut w, "after");
    assert!(w.finish().is_ok());
}

#[test]
fn footnotes_endnotes_headers_and_footers_read_back() {
    let mut w = new();
    let h = w
        .define_header(|w| w.text_paragraph(&ParaFormat::new(), "Annual Report", &RunFormat::new()))
        .unwrap();
    let f = w
        .define_footer(|w| {
            w.paragraph(
                &ParaFormat::new().align(Align::Center),
                &[
                    Inline::Text("Page ", RunFormat::new()),
                    Inline::Field(Field::page(), RunFormat::new()),
                    Inline::Text(" of ", RunFormat::new()),
                    Inline::Field(Field::num_pages(), RunFormat::new()),
                ],
            )
        })
        .unwrap();
    let first = w
        .define_header(|w| w.text_paragraph(&ParaFormat::new(), "Cover", &RunFormat::new()))
        .unwrap();
    w.set_section(
        SectionProps::new()
            .title_page()
            .headers(HeaderFooterRefs::new().default_page(h).first_page(first))
            .footers(HeaderFooterRefs::new().default_page(f)),
    )
    .unwrap();
    let note = w.footnote_text("Source: statistics.").unwrap();
    let end = w.endnote_text("An endnote.").unwrap();
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::Text("Claim", RunFormat::new()),
            Inline::Note(note, RunFormat::new()),
            Inline::Text(" and remark", RunFormat::new()),
            Inline::Note(end, RunFormat::new()),
        ],
    )
    .unwrap();
    let bytes = w.finish().unwrap();
    let n = names(&bytes);
    for p in [
        "word/footnotes.xml",
        "word/endnotes.xml",
        "word/header1.xml",
        "word/header2.xml",
        "word/footer1.xml",
    ] {
        assert!(n.iter().any(|x| x == p), "{p} missing in {n:?}");
    }
    let doc = read(bytes);
    let kinds: Vec<_> = blocks(&doc)
        .iter()
        .map(|b| (b.kind, b.text.clone()))
        .collect();
    assert!(kinds.contains(&(Kind::Header, "Annual Report".into())));
    assert!(kinds.contains(&(Kind::Header, "Cover".into())));
    assert!(kinds
        .iter()
        .any(|(k, t)| *k == Kind::Footer && t.starts_with("Page ")));
    assert!(kinds
        .iter()
        .any(|(k, t)| *k == Kind::Footnote && t == "Source: statistics."));
    assert!(kinds
        .iter()
        .any(|(k, t)| *k == Kind::Footnote && t == "An endnote."));
}

#[test]
fn section_break_attaches_to_the_last_paragraph() {
    let mut w = new();
    p(&mut w, "first");
    w.set_section(SectionProps::new().paper(PaperSize::A4).landscape())
        .unwrap();
    w.end_section().unwrap();
    p(&mut w, "second");
    w.set_section(SectionProps::new().start(SectionStart::Continuous).rtl())
        .unwrap();
    let bytes = w.finish().unwrap();
    let xml = part(&bytes, "word/document.xml");
    // The first section's properties are in the first paragraph: no empty paragraph in between.
    assert_eq!(
        xml.matches("<w:p>").count() + xml.matches("<w:p/>").count(),
        2
    );
    assert!(xml.contains("<w:pPr><w:sectPr>"));
    assert!(xml.contains("w:orient=\"landscape\""));
    assert!(xml.contains("<w:type w:val=\"continuous\"/>"));
    let doc = read(bytes);
    assert_eq!(blocks(&doc).len(), 2);
}

#[test]
fn section_break_after_a_table_adds_a_paragraph() {
    let mut w = new();
    w.begin_table(&TableFormat::with_columns(1)).unwrap();
    w.begin_row(&RowFormat::new()).unwrap();
    w.begin_cell(&CellFormat::new()).unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    w.end_section().unwrap();
    p(&mut w, "next");
    let bytes = w.finish().unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("</w:tbl><w:p><w:pPr><w:sectPr>"));
}

#[test]
fn escaping_and_hostile_text() {
    let mut w = new();
    p(&mut w, "a < b & c > d \"quoted\" 'single'");
    p(&mut w, "bell\u{7}char\u{0}nul\u{FFFE}\u{FFFF}");
    p(&mut w, "col1\tcol2");
    p(&mut w, "   leading and trailing   ");
    p(&mut w, "line one\nline two\r\nline three\rfour");
    p(&mut w, "emoji 👍🏽 and 𝑋 and ﷺ and \u{200F}rlm");
    p(&mut w, "</w:t><w:evil/>");
    p(&mut w, "]]> and &amp; and &#x41;");
    let bytes = w.finish().unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(!xml.contains("<w:evil/>"));
    assert!(xml.contains("xml:space=\"preserve\">   leading and trailing   </w:t>"));
    let doc = read(bytes);
    let t: Vec<_> = blocks(&doc).iter().map(|b| b.text.as_str()).collect();
    assert_eq!(t[0], "a < b & c > d \"quoted\" 'single'");
    assert_eq!(t[1], "bellcharnul");
    assert_eq!(t[2], "col1\tcol2");
    assert!(t[3].contains("leading and trailing"));
    assert!(t[4].starts_with("line one"));
    assert_eq!(t[5], "emoji 👍🏽 and 𝑋 and ﷺ and \u{200F}rlm");
    assert_eq!(t[6], "</w:t><w:evil/>");
    assert_eq!(t[7], "]]> and &amp; and &#x41;");
}

#[test]
fn a_very_long_paragraph_and_many_paragraphs() {
    let mut w = new();
    let long = "كلمة word ".repeat(300_000);
    w.begin_paragraph(&ParaFormat::new()).unwrap();
    w.text(&long, &RunFormat::new()).unwrap();
    w.end_paragraph().unwrap();
    for i in 0..5000 {
        p(&mut w, &format!("paragraph {i}"));
    }
    let bytes = w.finish().unwrap();
    let doc = read(bytes);
    assert_eq!(blocks(&doc).len(), 5001);
    assert!(blocks(&doc)[0].text.len() >= long.trim().len());
}

#[test]
fn output_is_deterministic() {
    let make = || {
        let mut w = new();
        w.heading(1, "Title").unwrap();
        let l = w.add_list(ListDef::bullets()).unwrap();
        let n = w.list_instance(l).unwrap();
        w.text_paragraph(&ParaFormat::new().numbering(n, 0), "x", &RunFormat::new())
            .unwrap();
        w.finish().unwrap()
    };
    assert_eq!(make(), make());
}

#[test]
fn links_bookmarks_and_missing_targets() {
    let mut w = new();
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::LinkStart(Link::external("https://example.com/a?b=1&c=2")),
            Inline::Text("site", RunFormat::new()),
            Inline::LinkEnd,
            Inline::LinkStart(Link::anchor("target")),
            Inline::Text("jump", RunFormat::new()),
            Inline::LinkEnd,
        ],
    )
    .unwrap();
    w.paragraph(
        &ParaFormat::new().style("Heading1"),
        &[
            Inline::BookmarkStart("target"),
            Inline::Text("Target", RunFormat::new()),
            Inline::BookmarkEnd("target"),
        ],
    )
    .unwrap();
    // The same bookmark twice, and a bad name, fail without breaking the writer.
    assert!(w
        .paragraph(&ParaFormat::new(), &[Inline::BookmarkStart("target")])
        .is_err());
    assert!(w
        .paragraph(&ParaFormat::new(), &[Inline::BookmarkStart("bad name")])
        .is_err());
    let bytes = w.finish().unwrap();
    let rels = part(&bytes, "word/_rels/document.xml.rels");
    assert!(rels.contains("Target=\"https://example.com/a?b=1&amp;c=2\" TargetMode=\"External\""));
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("w:anchor=\"target\""));
    assert_eq!(
        xml.matches("<w:p>").count(),
        2,
        "the failed paragraphs left nothing"
    );

    let mut w = new();
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::LinkStart(Link::anchor("nowhere")),
            Inline::Text("x", RunFormat::new()),
            Inline::LinkEnd,
        ],
    )
    .unwrap();
    assert!(w.finish().unwrap_err().to_string().contains("nowhere"));
}

#[test]
fn toc_page_breaks_and_fields() {
    let mut w = new();
    w.toc(
        &TocOptions::default(),
        &[
            TocEntry {
                level: 1,
                text: "Intro",
                page: "1",
                bookmark: Some("_Toc1"),
            },
            TocEntry {
                level: 2,
                text: "Scope",
                page: "2",
                bookmark: None,
            },
        ],
    )
    .unwrap();
    w.paragraph(
        &ParaFormat::new().style("Heading1"),
        &[
            Inline::BookmarkStart("_Toc1"),
            Inline::Text("Intro", RunFormat::new()),
            Inline::BookmarkEnd("_Toc1"),
        ],
    )
    .unwrap();
    w.page_break().unwrap();
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::Break(BreakKind::Column),
            Inline::Text("x", RunFormat::new()),
        ],
    )
    .unwrap();
    let bytes = w.finish().unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("TOC \\o \"1-3\" \\h \\z \\u"));
    assert!(xml.contains("<w:br w:type=\"page\"/>"));
    assert!(xml.contains("<w:br w:type=\"column\"/>"));
}

#[test]
fn styles_replace_builtins_and_duplicates_fail() {
    use fetlar::write::docx::StyleDef;
    let mut w = new();
    w.add_style(
        StyleDef::paragraph("Heading1", "heading 1")
            .based_on("Normal")
            .run(RunFormat::new().size(20.0).color(Color::rgb(0xC00000))),
    )
    .unwrap();
    assert!(w
        .add_style(StyleDef::paragraph("Heading1", "heading 1"))
        .is_err());
    assert!(w
        .add_style(StyleDef::paragraph("Self", "Self").based_on("Self"))
        .is_err());
    let bytes = w.finish().unwrap();
    let s = part(&bytes, "word/styles.xml");
    assert_eq!(s.matches("w:styleId=\"Heading1\"").count(), 1);
    assert!(s.contains("C00000"));
}

#[test]
fn bad_input_is_refused() {
    let mut w = new();
    assert!(w
        .text_paragraph(&ParaFormat::new(), "x", &RunFormat::new().size(f32::NAN))
        .is_err());
    assert!(w
        .text_paragraph(
            &ParaFormat::new().indent_start(Length(i32::MAX)),
            "x",
            &RunFormat::new()
        )
        .is_err());
    assert!(w.heading(0, "x").is_err());
    assert!(w
        .set_section(
            SectionProps::new().margins(fetlar::write::docx::PageMargins::all(Length(9000)))
        )
        .is_err());
    assert!(DocxWriter::new(Vec::new(), DocxOptions::default().compression(10)).is_err());
    // Finishing with an open paragraph fails.
    w.begin_paragraph(&ParaFormat::new()).unwrap();
    assert!(w.finish().is_err());
}

#[test]
fn io_errors_poison_the_writer() {
    struct Fail;
    impl std::io::Write for Fail {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut w = DocxWriter::new(Fail, DocxOptions::default().compression(0)).unwrap();
    let long = "x".repeat(1 << 20);
    let mut failed = None;
    for _ in 0..4 {
        w.begin_paragraph(&ParaFormat::new()).unwrap();
        w.text(&long, &RunFormat::new()).unwrap();
        if let Err(e) = w.end_paragraph() {
            failed = Some(e);
            break;
        }
    }
    match failed {
        Some(fetlar::Error::Io { kind, .. }) => assert_eq!(kind, std::io::ErrorKind::BrokenPipe),
        other => panic!("expected an I/O error, got {other:?}"),
    }
    assert!(w.begin_paragraph(&ParaFormat::new()).is_err());
    assert!(w.finish().is_err());
}

#[test]
fn properties_and_custom_properties() {
    use fetlar::write::docx::{CustomValue, DocProperties};
    let props = DocProperties::default()
        .title("تقرير")
        .author("Finance & Co")
        .custom("Project", CustomValue::Text("Ω".into()))
        .custom("Count", CustomValue::Int(3));
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default().properties(props)).unwrap();
    p(&mut w, "x");
    let bytes = w.finish().unwrap();
    let core = part(&bytes, "docProps/core.xml");
    assert!(core.contains("<dc:title>تقرير</dc:title>"));
    assert!(core.contains("<dc:creator>Finance &amp; Co</dc:creator>"));
    let custom = part(&bytes, "docProps/custom.xml");
    assert!(custom.contains("name=\"Project\""));
    assert!(custom.contains("<vt:i4>3</vt:i4>"));
}

/// Random hostile text and settings: the writer refuses or writes a file the reader opens, and nothing
/// the caller gives it appears as markup.
#[test]
fn random_input_never_breaks_the_package() {
    let pool: Vec<char> = "ab <>&\"'\t\n\r\u{0}\u{1}\u{7}\u{B}\u{1F}\u{7F}\u{FFFE}\u{FFFF}\u{200F}\u{202E}ء ب ت ﷺ שלום 👍🏽 𝑋 ]]> /w:t _x0041_ #"
        .chars()
        .collect();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..200 {
        let mut text = |n: u64| -> String {
            (0..next() % n)
                .map(|_| pool[(next() % pool.len() as u64) as usize])
                .collect()
        };
        let (a, b, c, link, mark) = (text(40), text(40), text(200), text(30), text(10));
        let mut w = DocxWriter::new(Vec::new(), DocxOptions::default().compression(1)).unwrap();
        let rf = RunFormat::new().rtl(round % 2 == 0).bold(round % 3 == 0);
        let _ = w.paragraph(
            &ParaFormat::new().bidi(round % 2 == 1),
            &[
                Inline::BookmarkStart(&mark),
                Inline::LinkStart(Link::external(&link)),
                Inline::Text(&a, rf.clone()),
                Inline::LinkEnd,
                Inline::BookmarkEnd(&mark),
                Inline::Text(&b, RunFormat::new()),
            ],
        );
        let _ = w.footnote_text(&c);
        let _ = w.text_paragraph(&ParaFormat::new().style(&a), &c, &rf);
        if let Ok(bytes) = w.finish() {
            for n in names(&bytes) {
                if n.ends_with(".xml") || n.ends_with(".rels") {
                    let x = part(&bytes, &n);
                    let doc = roxml(&x);
                    assert!(doc, "{n} is not well formed XML (round {round}): {x:.300}");
                }
            }
            let _ = read(bytes);
        }
    }
}

/// Whether `x` is well formed XML, by the same parser the reader uses.
fn roxml(x: &str) -> bool {
    // A small checker is enough here: balanced tags and no stray `<` or `&` in text.
    let mut depth = 0i64;
    let b = x.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'<' => {
                let end = match x[i..].find('>') {
                    Some(e) => i + e,
                    None => return false,
                };
                let tag = &x[i + 1..end];
                if tag.starts_with('?') || tag.starts_with('!') {
                } else if let Some(t) = tag.strip_prefix('/') {
                    depth -= 1;
                    if t.is_empty() || depth < 0 {
                        return false;
                    }
                } else if !tag.ends_with('/') {
                    depth += 1;
                }
                i = end + 1;
            }
            b'&' => {
                let end = match x[i..].find(';') {
                    Some(e) => i + e,
                    None => return false,
                };
                let ent = &x[i + 1..end];
                if !(matches!(ent, "amp" | "lt" | "gt" | "quot" | "apos") || ent.starts_with('#')) {
                    return false;
                }
                i = end + 1;
            }
            c if c < 0x20 && c != b'\t' && c != b'\n' && c != b'\r' => return false,
            _ => i += 1,
        }
    }
    depth == 0
}

#[test]
fn styles_that_are_not_defined_are_reported() {
    use fetlar::write::docx::StyleDef;
    let mut w = new();
    w.text_paragraph(
        &ParaFormat::new().style("Heading1"),
        "fine",
        &RunFormat::new(),
    )
    .unwrap();
    w.text_paragraph(
        &ParaFormat::new().style("Nope"),
        "x",
        &RunFormat::new().style("AlsoNope"),
    )
    .unwrap();
    let e = w.finish().unwrap_err().to_string();
    assert!(e.contains("\"AlsoNope\"") && e.contains("\"Nope\""), "{e}");
    // Defined after use is fine; a style based on a missing one is not.
    let mut w = new();
    w.text_paragraph(&ParaFormat::new().style("Late"), "x", &RunFormat::new())
        .unwrap();
    w.add_style(StyleDef::paragraph("Late", "Late").based_on("Missing"))
        .unwrap();
    assert!(w.finish().unwrap_err().to_string().contains("\"Missing\""));
    let mut w = new();
    w.text_paragraph(&ParaFormat::new().style("Late"), "x", &RunFormat::new())
        .unwrap();
    w.add_style(StyleDef::paragraph("Late", "Late").based_on("Heading2"))
        .unwrap();
    w.finish().unwrap();
}

/// Every feature the case files do not reach, in one document. Set `FETLAR_DOCX_OUT` to keep the file and
/// check it with the Open XML validator and Word (see `tools/writer-check`).
#[test]
fn kitchen_sink() {
    use fetlar::write::docx::{
        Border, BorderStyle, Columns, CommentId, Fonts, Highlight, Image, InlinePicture,
        LineNumbers, LineSpacing, Margins, PageBorders, Shading, ShadingPattern, TabKind,
        TabLeader, TabStop, TableBorders, TextDirection, Underline, VAlign, VertAlign, Width,
    };
    let props = fetlar::write::docx::DocProperties::default()
        .title("Kitchen sink")
        .language("ar-SA")
        .created(fetlar::write::DateTime::new(2026, 3, 1, 10, 20, 30).unwrap());
    let mut w = DocxWriter::new(
        Vec::new(),
        DocxOptions::default()
            .properties(props)
            .mirror_margins(true)
            .update_fields_on_open(false),
    )
    .unwrap();
    let rf = RunFormat::new()
        .border(Border::new(BorderStyle::Single, 1.0, Color::rgb(0xC00000)).space(1))
        .shading(
            Shading::fill(Color::rgb(0xFFF2CC))
                .pattern(ShadingPattern::Pct20, Color::rgb(0x808080)),
        )
        .highlight(Highlight::Cyan)
        .underline_color(Underline::DotDash, Color::rgb(0x00B050))
        .vert_align(VertAlign::Superscript)
        .fonts(Fonts::latin("Georgia").cs("Arial").east_asia("MS Mincho"))
        .spacing_pt(-0.5)
        .no_proof(true)
        .italic_cs(true);
    let mut rf2 = rf.clone();
    rf2.scale_pct = Some(150);
    rf2.kern_pt = Some(12.0);
    rf2.position_pt = Some(3.0);
    rf2.outline = Some(true);
    rf2.shadow = Some(true);
    rf2.emboss = Some(true);
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::Text("effects ", rf),
            Inline::Text("more effects", rf2),
            Inline::Symbol {
                font: "Wingdings",
                code: 0xF04A,
                format: RunFormat::new(),
            },
        ],
    )
    .unwrap();
    w.no_break_hyphen(&RunFormat::new()).unwrap_err();
    w.begin_paragraph(&ParaFormat::new()).unwrap();
    w.text("non", &RunFormat::new()).unwrap();
    w.no_break_hyphen(&RunFormat::new()).unwrap();
    w.text("breaking", &RunFormat::new()).unwrap();
    w.end_paragraph().unwrap();
    let mut pf = ParaFormat::new()
        .tab(TabStop::new(Length::inches(2.0), TabKind::Decimal).leader(TabLeader::MiddleDot))
        .line(LineSpacing::AtLeast(Length::pt(20.0)))
        .shading(Shading::fill(Color::rgb(0xE2EFD9)))
        .keep_next(true)
        .mark(RunFormat::new().bold(true));
    pf.borders = Some(fetlar::write::docx::ParaBorders::boxed(Border::single()));
    pf.space_before_lines = Some(50);
    pf.contextual_spacing = Some(true);
    w.text_paragraph(&pf, "para\t12.50", &RunFormat::new())
        .unwrap();
    // Comment with a date, a multi paragraph endnote, a footnote with a picture.
    let c: CommentId = w
        .comment(
            "Reviewer",
            "RV",
            Some(fetlar::write::DateTime::new(2026, 3, 2, 9, 0, 0).unwrap()),
            |w| {
                w.text_paragraph(&ParaFormat::new(), "First comment line", &RunFormat::new())?;
                w.text_paragraph(&ParaFormat::new(), "Second line", &RunFormat::new())
            },
        )
        .unwrap();
    let en = w
        .endnote(|w| {
            w.text_paragraph(&ParaFormat::new(), "Para one", &RunFormat::new())?;
            w.text_paragraph(&ParaFormat::new(), "Para two", &RunFormat::new())
        })
        .unwrap();
    let png: Vec<u8> = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat();
    let pic = InlinePicture::new(Image::from_bytes(png).unwrap()).width(Length::inches(0.3));
    let fnote = w
        .footnote(|w| {
            w.paragraph(
                &ParaFormat::new(),
                &[
                    Inline::Text("with a picture ", RunFormat::new()),
                    Inline::Picture(&pic, RunFormat::new()),
                ],
            )
        })
        .unwrap();
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::CommentStart(c),
            Inline::Text("commented", RunFormat::new()),
            Inline::CommentEnd(c),
            Inline::Note(fnote, RunFormat::new()),
            Inline::Note(en, RunFormat::new()),
        ],
    )
    .unwrap();
    // A table with spacing, cell borders, text direction, a row that cannot split and has an exact height.
    let mut tf = TableFormat::with_widths(&[
        Length::inches(1.5),
        Length::inches(1.5),
        Length::inches(2.0),
    ])
    .fixed_layout()
    .align(Align::Center)
    .caption("A table")
    .description("What it shows")
    .look(fetlar::write::docx::TableLook::default());
    tf.cell_spacing = Some(Length(40));
    tf.indent = Some(Length(100));
    tf.shading = Some(Shading::fill(Color::rgb(0xF2F2F2)));
    w.begin_table(&tf).unwrap();
    w.begin_row(
        &RowFormat::new()
            .cant_split()
            .height_exact(Length::inches(0.6)),
    )
    .unwrap();
    w.begin_cell(
        &CellFormat::new()
            .text_direction(TextDirection::BtLr)
            .v_align(VAlign::Bottom)
            .borders(TableBorders::grid(Border::new(
                BorderStyle::Double,
                1.5,
                Color::rgb(0x1F4E79),
            )))
            .margins(Margins::all(Length(60))),
    )
    .unwrap();
    w.text_paragraph(&ParaFormat::new(), "rotated", &RunFormat::new())
        .unwrap();
    w.end_cell().unwrap();
    w.begin_cell(&CellFormat::new().width(Width::Percent(30.0)))
        .unwrap();
    w.end_cell().unwrap();
    w.begin_cell(&CellFormat::new()).unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    // Sections: unequal columns, borders, a landscape letter section with line numbers.
    let mut s = SectionProps::new().paper(PaperSize::Letter).landscape();
    let mut cols = Columns::equal(2);
    cols.widths = vec![
        (Length::inches(3.0), Length::inches(0.5)),
        (Length::inches(5.0), Length(0)),
    ];
    s.columns = Some(cols);
    s.line_numbers = Some(LineNumbers::default());
    s.page_borders = Some(PageBorders::boxed(Border::new(
        BorderStyle::Wave,
        1.0,
        Color::Auto,
    )));
    s.page_size = None;
    w.set_section(s).unwrap();
    w.end_section().unwrap();
    w.set_section(SectionProps::new().start(SectionStart::OddPage))
        .unwrap();
    p(&mut w, "last");
    let bytes = w.finish().unwrap();
    read(bytes.clone());
    if let Ok(path) = std::env::var("FETLAR_DOCX_OUT") {
        std::fs::write(path, bytes).unwrap();
    }
}

// ------------------------------------------------------------------------------ review fixes

fn rel_ids(bytes: &[u8], name: &str) -> Vec<String> {
    let x = part(bytes, name);
    x.split("Id=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next().map(str::to_string))
        .collect()
}

fn png2() -> Vec<u8> {
    [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat()
}

#[test]
fn relationship_ids_are_unique_across_notes_and_comments() {
    use fetlar::write::docx::{Image, InlinePicture};
    let mut w = new();
    let pic = InlinePicture::new(Image::from_bytes(png2()).unwrap()).width(Length::inches(0.3));
    let mut notes = Vec::new();
    let mut ends = Vec::new();
    let mut coms = Vec::new();
    for i in 0..3 {
        let url = format!("https://example.com/{i}");
        notes.push(
            w.footnote(|w| {
                w.paragraph(
                    &ParaFormat::new(),
                    &[
                        Inline::LinkStart(Link::external(&url)),
                        Inline::Text("link", RunFormat::new()),
                        Inline::LinkEnd,
                        Inline::Picture(&pic, RunFormat::new()),
                    ],
                )
            })
            .unwrap(),
        );
        ends.push(
            w.endnote(|w| {
                w.paragraph(
                    &ParaFormat::new(),
                    &[
                        Inline::LinkStart(Link::external(&url)),
                        Inline::Text("link", RunFormat::new()),
                        Inline::LinkEnd,
                    ],
                )
            })
            .unwrap(),
        );
        coms.push(
            w.comment("A", "A", None, |w| {
                w.paragraph(
                    &ParaFormat::new(),
                    &[
                        Inline::LinkStart(Link::external(&url)),
                        Inline::Text("link", RunFormat::new()),
                        Inline::LinkEnd,
                        Inline::Picture(&pic, RunFormat::new()),
                    ],
                )
            })
            .unwrap(),
        );
    }
    let mut parts: Vec<Inline> = Vec::new();
    for ((n, e), c) in notes.iter().zip(&ends).zip(&coms) {
        parts.push(Inline::CommentStart(*c));
        parts.push(Inline::Note(*n, RunFormat::new()));
        parts.push(Inline::Note(*e, RunFormat::new()));
        parts.push(Inline::CommentEnd(*c));
    }
    w.paragraph(&ParaFormat::new(), &parts).unwrap();
    let bytes = w.finish().unwrap();
    for name in [
        "word/_rels/footnotes.xml.rels",
        "word/_rels/endnotes.xml.rels",
        "word/_rels/comments.xml.rels",
    ] {
        let ids = rel_ids(&bytes, name);
        let mut u = ids.clone();
        u.sort();
        u.dedup();
        assert_eq!(ids.len(), u.len(), "{name}: {ids:?}");
        assert!(ids.len() >= 3);
        // Every r:id / r:embed used in the part is declared.
        let xml = part(&bytes, name.replace("_rels/", "").trim_end_matches(".rels"));
        for s in xml
            .split("r:id=\"")
            .skip(1)
            .chain(xml.split("r:embed=\"").skip(1))
        {
            let id = s.split('"').next().unwrap();
            assert!(ids.iter().any(|i| i == id), "{name}: {id} undeclared");
        }
    }
}

#[test]
fn no_zip64_entries_by_default() {
    let mut w = new();
    p(&mut w, "plain");
    let bytes = w.finish().unwrap();
    // Readers such as pandoc cannot open ZIP64 records.
    assert!(!bytes
        .windows(4)
        .any(|w| w == b"PK\x06\x06" || w == b"PK\x06\x07"));
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    for i in 0..z.len() {
        let f = z.by_index(i).unwrap();
        let extra = f.extra_data().unwrap_or_default();
        assert!(
            !extra.windows(2).any(|w| w == [1, 0]),
            "{:?} has a zip64 extra",
            f.name()
        );
    }
    // The opt-in still gives a readable file.
    let mut o = DocxWriter::new(Vec::new(), DocxOptions::default().large_file(true)).unwrap();
    o.text_paragraph(&ParaFormat::new(), "big", &RunFormat::new())
        .unwrap();
    let b = o.finish().unwrap();
    assert_eq!(read(b).pages[0].blocks[0].text, "big");
}

fn t(s: &str) -> Inline<'_> {
    Inline::Text(s, RunFormat::new())
}

#[test]
fn a_note_can_be_referenced_once() {
    let mut w = new();
    let n = w.footnote_text("one note").unwrap();
    let e = w.endnote_text("one end").unwrap();
    let r = w.paragraph(
        &ParaFormat::new(),
        &[
            t("x"),
            Inline::Note(n, RunFormat::new()),
            Inline::Note(n, RunFormat::new()),
        ],
    );
    assert!(r.is_err());
    // The failed paragraph is gone, so the reference is free again.
    w.paragraph(
        &ParaFormat::new(),
        &[
            t("y"),
            Inline::Note(n, RunFormat::new()),
            Inline::Note(e, RunFormat::new()),
        ],
    )
    .unwrap();
    let r = w.paragraph(&ParaFormat::new(), &[Inline::Note(e, RunFormat::new())]);
    assert!(r.unwrap_err().to_string().contains("once"));
    let bytes = w.finish().unwrap();
    let x = part(&bytes, "word/document.xml");
    assert_eq!(x.matches("<w:footnoteReference").count(), 1);
    assert_eq!(x.matches("<w:endnoteReference").count(), 1);
}

#[test]
fn notes_and_comments_stay_out_of_headers_footers_and_comments() {
    let mut w = new();
    let n = w.footnote_text("n").unwrap();
    let c = w.comment("A", "A", None, p_ok).unwrap();
    assert!(w
        .define_header(|w| w.paragraph(&ParaFormat::new(), &[Inline::Note(n, RunFormat::new())]))
        .is_err());
    assert!(w
        .define_footer(|w| w.paragraph(
            &ParaFormat::new(),
            &[Inline::CommentStart(c), t("x"), Inline::CommentEnd(c)]
        ))
        .is_err());
    assert!(w
        .comment("B", "B", None, |w| w.paragraph(
            &ParaFormat::new(),
            &[Inline::Note(n, RunFormat::new())]
        ))
        .is_err());
    assert!(w
        .footnote(|w| w.paragraph(&ParaFormat::new(), &[Inline::Note(n, RunFormat::new())]))
        .is_err());
    // Still usable.
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::CommentStart(c),
            Inline::Note(n, RunFormat::new()),
            Inline::CommentEnd(c),
        ],
    )
    .unwrap();
    w.finish().unwrap();
}

fn p_ok(w: &mut DocxWriter<Vec<u8>>) -> fetlar::Result<()> {
    w.text_paragraph(&ParaFormat::new(), "c", &RunFormat::new())
}

#[test]
fn bookmark_names_are_unique_across_the_whole_document() {
    let mut w = new();
    let bm = |w: &mut DocxWriter<Vec<u8>>| {
        w.paragraph(
            &ParaFormat::new(),
            &[
                Inline::BookmarkStart("Dup"),
                t("x"),
                Inline::BookmarkEnd("Dup"),
            ],
        )
    };
    bm(&mut w).unwrap();
    assert!(w.footnote(|w| bm(w)).is_err());
    assert!(w
        .footnote(|w| w.paragraph(
            &ParaFormat::new(),
            &[Inline::BookmarkStart("dup"), Inline::BookmarkEnd("dup")]
        ))
        .is_err());
    // A note that works claims its name; the body cannot reuse it.
    w.footnote(|w| {
        w.paragraph(
            &ParaFormat::new(),
            &[
                Inline::BookmarkStart("InNote"),
                t("x"),
                Inline::BookmarkEnd("InNote"),
            ],
        )
    })
    .unwrap();
    let r = w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::BookmarkStart("InNote"),
            Inline::BookmarkEnd("InNote"),
        ],
    );
    assert!(r.is_err());
    // A failed note gives its names back.
    let r = w.footnote(|w| {
        w.paragraph(
            &ParaFormat::new(),
            &[
                Inline::BookmarkStart("Gone"),
                t("x"),
                Inline::BookmarkEnd("Gone"),
            ],
        )?;
        w.text_paragraph(&ParaFormat::new(), "bad", &RunFormat::new().size(0.0))
    });
    assert!(r.is_err());
    w.paragraph(
        &ParaFormat::new(),
        &[Inline::BookmarkStart("Gone"), Inline::BookmarkEnd("Gone")],
    )
    .unwrap();
    w.finish().unwrap();
}

#[test]
fn a_failed_paragraph_takes_back_links_pictures_and_bookmarks() {
    use fetlar::write::docx::{Image, InlinePicture};
    let mut w = new();
    let pic = InlinePicture::new(Image::from_bytes(png2()).unwrap()).width(Length::inches(0.3));
    let bad = RunFormat::new().size(0.0);
    let r = w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::BookmarkStart("B1"),
            Inline::LinkStart(Link::anchor("nowhere")),
            t("a"),
            Inline::LinkEnd,
            Inline::LinkStart(Link::external("https://gone.example/")),
            t("b"),
            Inline::LinkEnd,
            Inline::Picture(&pic, RunFormat::new()),
            Inline::Text("bad", bad),
        ],
    );
    assert!(r.is_err());
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::BookmarkStart("B1"),
            t("ok"),
            Inline::BookmarkEnd("B1"),
        ],
    )
    .unwrap();
    let bytes = w.finish().unwrap(); // no dangling link target
    assert!(!names(&bytes).iter().any(|n| n.contains("media")));
    assert!(!part(&bytes, "word/_rels/document.xml.rels").contains("gone.example"));
    // A paragraph that ends inside a link is dropped too.
    let mut w = new();
    let r = w.paragraph(
        &ParaFormat::new(),
        &[Inline::LinkStart(Link::anchor("zz")), t("a")],
    );
    assert!(r.is_err());
    w.paragraph(&ParaFormat::new(), &[t("fine")]).unwrap();
    w.finish().unwrap();
}

#[test]
fn toc_entries_are_checked_before_anything_is_written() {
    let mut w = new();
    let entries = [
        TocEntry {
            level: 1,
            text: "A",
            page: "1",
            bookmark: None,
        },
        TocEntry {
            level: 12,
            text: "B",
            page: "2",
            bookmark: None,
        },
    ];
    assert!(w.toc(&TocOptions::default(), &entries).is_err());
    let entries = [
        TocEntry {
            level: 1,
            text: "A",
            page: "1",
            bookmark: Some("ok"),
        },
        TocEntry {
            level: 1,
            text: "B",
            page: "2",
            bookmark: Some("not ok!"),
        },
    ];
    assert!(w.toc(&TocOptions::default(), &entries).is_err());
    p(&mut w, "after");
    let bytes = w.finish().unwrap();
    let x = part(&bytes, "word/document.xml");
    assert!(!x.contains("TOC1") && !x.contains("fldChar"));
}

#[test]
fn many_notes_and_comments_are_not_capped_like_parts() {
    let mut w = new();
    let mut ids = Vec::new();
    for i in 0..900 {
        ids.push(w.footnote_text(&format!("n{i}")).unwrap());
    }
    let mut parts: Vec<Inline> = Vec::new();
    for n in &ids {
        parts.push(Inline::Note(*n, RunFormat::new()));
    }
    w.paragraph(&ParaFormat::new(), &parts).unwrap();
    w.finish().unwrap();
}

#[test]
fn custom_float_properties_use_an_exponent_when_long() {
    use fetlar::write::docx::{CustomValue, DocProperties};
    for (v, want) in [
        (1e22, "1e22"),
        (1.5e30, "1.5e30"),
        (1e100, "1e100"),
        (1e-30, "1e-30"),
        (1234.5, "1234.5"),
        (0.0, "0"),
        (-2.5e20, "-2.5e20"),
        (1e14, "100000000000000"),
    ] {
        let o = DocxOptions::default()
            .properties(DocProperties::default().custom("F", CustomValue::Float(v)));
        let mut w = DocxWriter::new(Vec::new(), o).unwrap();
        p(&mut w, "x");
        let bytes = w.finish().unwrap();
        let c = part(&bytes, "docProps/custom.xml");
        assert!(c.contains(&format!("<vt:r8>{want}</vt:r8>")), "{v}: {c}");
    }
}

#[test]
fn a_default_header_also_serves_even_pages_of_its_section() {
    let mut w = new();
    let h_even = w
        .define_header(|w| w.text_paragraph(&ParaFormat::new(), "even", &RunFormat::new()))
        .unwrap();
    let h_def = w
        .define_header(|w| w.text_paragraph(&ParaFormat::new(), "default", &RunFormat::new()))
        .unwrap();
    let f_def = w
        .define_footer(|w| w.text_paragraph(&ParaFormat::new(), "foot", &RunFormat::new()))
        .unwrap();
    w.set_section(
        SectionProps::new()
            .headers(
                HeaderFooterRefs::new()
                    .default_page(h_def)
                    .even_pages(h_even),
            )
            .footers(HeaderFooterRefs::new().default_page(f_def)),
    )
    .unwrap();
    p(&mut w, "one");
    w.end_section().unwrap();
    w.set_section(
        SectionProps::new()
            .headers(HeaderFooterRefs::new().default_page(h_def))
            .footers(HeaderFooterRefs::new().default_page(f_def)),
    )
    .unwrap();
    p(&mut w, "two");
    let bytes = w.finish().unwrap();
    let x = part(&bytes, "word/document.xml");
    assert!(part(&bytes, "word/settings.xml").contains("evenAndOddHeaders"));
    // Second section: default and even point to the same part, for header and footer.
    let sect2 = x.rsplit("<w:sectPr>").next().unwrap();
    assert_eq!(sect2.matches("w:type=\"even\"").count(), 2, "{sect2}");
    // First section keeps its own even header.
    let sect1 = x.split("<w:sectPr>").nth(1).unwrap();
    assert!(sect1.contains("headerReference w:type=\"even\" r:id=\"rId100\""));
}

#[test]
fn negative_spacing_and_first_line_are_refused_but_negative_indents_are_not() {
    let mut w = new();
    for f in [
        ParaFormat::new().space_before(Length(-20)),
        ParaFormat::new().space_after(Length(-1)),
        ParaFormat::new().first_line(Length(-5)),
        ParaFormat::new().hanging(Length(-5)),
    ] {
        assert!(w.text_paragraph(&f, "x", &RunFormat::new()).is_err());
    }
    w.text_paragraph(
        &ParaFormat::new()
            .indent_start(Length(-200))
            .indent_end(Length(-100)),
        "x",
        &RunFormat::new(),
    )
    .unwrap();
    w.finish().unwrap();
}

#[test]
fn style_references_are_checked_for_cycles_kinds_and_names() {
    use fetlar::write::docx::StyleDef;
    let fin = |f: &dyn Fn(&mut DocxWriter<Vec<u8>>)| {
        let mut w = new();
        f(&mut w);
        w.finish()
    };
    // A cycle A -> B -> A.
    let r = fin(&|w| {
        w.add_style(StyleDef::paragraph("A", "A style").based_on("B"))
            .unwrap();
        w.add_style(StyleDef::paragraph("B", "B style").based_on("A"))
            .unwrap();
    });
    assert!(r.unwrap_err().to_string().contains("based on itself"));
    // Wrong kinds.
    let r = fin(&|w| {
        w.add_style(StyleDef::character("C", "C style")).unwrap();
        w.add_style(StyleDef::paragraph("P", "P style").based_on("C"))
            .unwrap();
    });
    assert!(r.unwrap_err().to_string().contains("based on"));
    let r = fin(&|w| {
        w.add_style(StyleDef::character("C", "C style")).unwrap();
        w.text_paragraph(&ParaFormat::new().style("C"), "x", &RunFormat::new())
            .unwrap();
    });
    assert!(r.unwrap_err().to_string().contains("used as a paragraph"));
    let r = fin(&|w| {
        w.text_paragraph(&ParaFormat::new(), "x", &RunFormat::new().style("Heading1"))
            .unwrap();
    });
    assert!(r.unwrap_err().to_string().contains("used as a character"));
    let r = fin(&|w| {
        w.begin_table(&TableFormat::with_columns(1).style("Heading1"))
            .unwrap();
        w.begin_row(&RowFormat::default()).unwrap();
        w.begin_cell(&CellFormat::default()).unwrap();
        w.end_cell().unwrap();
        w.end_row().unwrap();
        w.end_table().unwrap();
    });
    assert!(r.unwrap_err().to_string().contains("used as a table"));
    let r = fin(&|w| {
        w.add_style(StyleDef::paragraph("P", "P style").next("Hyperlink"))
            .unwrap();
    });
    assert!(r.is_err());
    // Names: case-insensitive, and built-in names on another id.
    let mut w = new();
    w.add_style(StyleDef::paragraph("Mine", "My Style"))
        .unwrap();
    assert!(w
        .add_style(StyleDef::paragraph("Mine2", "my style"))
        .is_err());
    assert!(w
        .add_style(StyleDef::paragraph("H1x", "Heading 1"))
        .is_err());
    assert!(w
        .add_style(StyleDef::paragraph("Normal2", "normal"))
        .is_err());
    // A well-formed chain is fine, and replacing a built-in keeps its name.
    w.add_style(StyleDef::paragraph("Heading1", "heading 1").based_on("Mine"))
        .unwrap();
    assert!(w
        .add_style(StyleDef::paragraph("Heading2", "Other"))
        .is_err());
    w.finish().unwrap();
}

#[test]
fn replacing_normal_keeps_it_the_default_paragraph_style() {
    use fetlar::write::docx::StyleDef;
    let mut w = new();
    w.add_style(
        StyleDef::paragraph("Normal", "Normal").para(ParaFormat::new().space_after(Length(0))),
    )
    .unwrap();
    assert!(w
        .add_style(StyleDef::paragraph("Other", "Other").tap_default())
        .is_err());
    p(&mut w, "x");
    let bytes = w.finish().unwrap();
    assert!(part(&bytes, "word/styles.xml").contains("w:default=\"1\" w:styleId=\"Normal\""));
}

trait TapDefault {
    fn tap_default(self) -> Self;
}
impl TapDefault for fetlar::write::docx::StyleDef {
    fn tap_default(mut self) -> Self {
        self.default = true;
        self
    }
}

#[test]
fn vertical_merge_continuations_need_a_cell_above_and_stay_empty() {
    let cell = |m: VMerge, span: u16| {
        let mut c = CellFormat::default().v_merge(m);
        c.span = span;
        c
    };
    let one =
        |w: &mut DocxWriter<Vec<u8>>, c: &CellFormat, text: Option<&str>| -> fetlar::Result<()> {
            w.begin_cell(c)?;
            if let Some(t) = text {
                w.text_paragraph(&ParaFormat::new(), t, &RunFormat::new())?;
            }
            w.end_cell()
        };
    // Continue in the first row.
    let mut w = new();
    w.begin_table(&TableFormat::with_columns(2)).unwrap();
    w.begin_row(&RowFormat::default()).unwrap();
    assert!(w.begin_cell(&cell(VMerge::Continue, 1)).is_err());
    // The writer is still usable: a normal row and a proper merge.
    one(&mut w, &cell(VMerge::Restart, 1), Some("a")).unwrap();
    one(&mut w, &cell(VMerge::None, 1), Some("b")).unwrap();
    w.end_row().unwrap();
    w.begin_row(&RowFormat::default()).unwrap();
    one(&mut w, &cell(VMerge::Continue, 1), None).unwrap();
    // A continued cell stays empty.
    w.begin_cell(&cell(VMerge::None, 1)).unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    // Above is not merged / spans differ / content in the continuation.
    w.begin_row(&RowFormat::default()).unwrap();
    assert!(w.begin_cell(&cell(VMerge::Continue, 2)).is_err());
    w.begin_cell(&cell(VMerge::Continue, 1)).unwrap();
    assert!(w
        .text_paragraph(&ParaFormat::new(), "x", &RunFormat::new())
        .is_err());
    w.end_cell().unwrap();
    one(&mut w, &cell(VMerge::None, 1), None).unwrap();
    w.end_row().unwrap();
    w.begin_row(&RowFormat::default()).unwrap();
    one(&mut w, &cell(VMerge::None, 1), None).unwrap();
    assert!(w.begin_cell(&cell(VMerge::Continue, 1)).is_err());
    w.begin_cell(&cell(VMerge::None, 1)).unwrap();
    w.end_cell().unwrap();
    w.end_row().unwrap();
    w.end_table().unwrap();
    w.finish().unwrap();
}

#[test]
fn numbering_needs_a_list_instance_of_this_writer_and_a_defined_level() {
    let mut a = new();
    let l = a.add_list(ListDef::numbered()).unwrap();
    let inst = a.list_instance(l).unwrap();
    let mut b = new();
    // Another writer's instance means nothing here.
    assert!(b
        .text_paragraph(
            &ParaFormat::new().numbering(inst, 0),
            "x",
            &RunFormat::new()
        )
        .is_err());
    // A level the list does not have.
    let one = b
        .add_list(ListDef::new(vec![fetlar::write::docx::ListLevel::new(
            NumberFormat::Decimal,
            "%1.",
        )]))
        .unwrap();
    let i1 = b.list_instance(one).unwrap();
    assert!(b
        .text_paragraph(&ParaFormat::new().numbering(i1, 1), "x", &RunFormat::new())
        .is_err());
    b.text_paragraph(&ParaFormat::new().numbering(i1, 0), "x", &RunFormat::new())
        .unwrap();
    b.finish().unwrap();
}

fn extent_of(bytes: &[u8]) -> (i64, i64) {
    let x = part(bytes, "word/document.xml");
    let e = x.split("<wp:extent cx=\"").nth(1).unwrap();
    let cx: i64 = e.split('"').next().unwrap().parse().unwrap();
    let cy: i64 = e
        .split("cy=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    (cx, cy)
}

fn one_picture(img: Vec<u8>, sect: Option<SectionProps>) -> (i64, i64) {
    use fetlar::write::docx::{Image, InlinePicture};
    let mut w = new();
    if let Some(s) = sect {
        w.set_section(s).unwrap();
    }
    let pic = InlinePicture::new(Image::from_bytes(img).unwrap());
    w.paragraph(
        &ParaFormat::new(),
        &[Inline::Picture(&pic, RunFormat::new())],
    )
    .unwrap();
    extent_of(&w.finish().unwrap())
}

fn jpeg(w: u16, h: u16, app: &[u8]) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8];
    v.extend_from_slice(app);
    v.extend_from_slice(&[
        0xFF,
        0xC0,
        0,
        11,
        8,
        (h >> 8) as u8,
        h as u8,
        (w >> 8) as u8,
        w as u8,
        1,
        1,
        0x11,
        0,
    ]);
    v.extend_from_slice(&[0xFF, 0xD9]);
    v
}

#[test]
fn pictures_without_a_size_use_their_dpi_and_fit_the_text_width() {
    // A phone photo: 4032 x 3024 at 72 dpi (JFIF) is 56 inches; it shrinks to the A4 text width (9026 twips).
    let jfif = [
        0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 1, 0, 72, 0, 72, 0, 0,
    ];
    let (cx, cy) = one_picture(jpeg(4032, 3024, &jfif), None);
    assert_eq!(cx, 9026 * 635);
    assert!((cy as f64 / cx as f64 - 0.75).abs() < 0.001);
    // Narrower text: landscape-free 3 inch text width.
    let mut m = fetlar::write::docx::PageMargins::all(Length(1440));
    m.left = Length(4000);
    m.right = Length(4000);
    let s = SectionProps::new().margins(m);
    let (cx, _) = one_picture(jpeg(4032, 3024, &jfif), Some(s));
    assert_eq!(cx, (11906 - 8000) * 635);
    // A small picture keeps its own size: 96 px at 96 dpi is 1 inch; at 192 dpi it is half an inch.
    let (cx, _) = one_picture(jpeg(96, 96, &[]), None);
    assert_eq!(cx, 914_400);
    let jfif192 = [
        0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 1, 0, 192, 0, 192, 0, 0,
    ];
    let (cx, _) = one_picture(jpeg(96, 96, &jfif192), None);
    assert_eq!(cx, 457_200);
    // EXIF resolution (little endian TIFF, 144 dpi, inches).
    let mut tiff = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
    tiff.extend_from_slice(&[3, 0]); // three entries
    for (tag, val_off) in [(0x011Au16, 50u32), (0x011B, 58)] {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&[5, 0, 1, 0, 0, 0]);
        tiff.extend_from_slice(&val_off.to_le_bytes());
    }
    tiff.extend_from_slice(&[0x28, 0x01, 3, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
    tiff.extend_from_slice(&[0, 0, 0, 0]);
    assert_eq!(tiff.len(), 50);
    for _ in 0..2 {
        tiff.extend_from_slice(&144u32.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
    }
    let mut seg = b"Exif\0\0".to_vec();
    seg.extend_from_slice(&tiff);
    let mut app = vec![0xFF, 0xE1, 0, 0];
    app.extend_from_slice(&seg);
    let l = (seg.len() + 2) as u16;
    app[2] = (l >> 8) as u8;
    app[3] = l as u8;
    let (cx, _) = one_picture(jpeg(144, 144, &app), None);
    assert_eq!(cx, 914_400);
    // PNG pHYs: 2835 pixels per metre is 72 dpi.
    let mut png = png2();
    png.truncate(33);
    png.extend_from_slice(&[0, 0, 0, 9]);
    png.extend_from_slice(b"pHYs");
    png.extend_from_slice(&2835u32.to_be_bytes());
    png.extend_from_slice(&2835u32.to_be_bytes());
    png.push(1);
    png.extend_from_slice(&[0, 0, 0, 0]);
    let (cx, _) = one_picture(png, None);
    assert!((cx - 2 * 914_400 / 72).abs() < 10, "{cx}");
}

#[test]
fn svg_size_skips_look_alike_attributes() {
    use fetlar::write::docx::{Image, InlinePicture};
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" stroke-width="3" data-width="9" width="200" height="100"></svg>"#.to_vec();
    let mut w = new();
    let pic = InlinePicture::new(Image::svg(svg, png2()).unwrap());
    w.paragraph(
        &ParaFormat::new(),
        &[Inline::Picture(&pic, RunFormat::new())],
    )
    .unwrap();
    assert_eq!(extent_of(&w.finish().unwrap()), (200 * 9525, 100 * 9525));
}

#[test]
fn toc_tab_and_table_widths_follow_the_section() {
    let mut w = new();
    w.set_section(SectionProps::new().paper(PaperSize::Letter))
        .unwrap();
    let e = [TocEntry {
        level: 1,
        text: "A",
        page: "1",
        bookmark: None,
    }];
    w.toc(&TocOptions::default(), &e).unwrap();
    w.begin_table(&TableFormat::with_columns(2)).unwrap();
    w.begin_row(&RowFormat::default()).unwrap();
    for _ in 0..2 {
        w.begin_cell(&CellFormat::default()).unwrap();
        w.end_cell().unwrap();
    }
    w.end_row().unwrap();
    w.end_table().unwrap();
    let x = part(&w.finish().unwrap(), "word/document.xml");
    // Letter: 12240 - 2880 = 9360 twips of text.
    assert!(x.contains("w:pos=\"9360\""), "{x}");
    assert!(x.contains("<w:gridCol w:w=\"4680\"/>"));
}

#[test]
fn decorative_pictures_say_so_and_drop_alt_text() {
    use fetlar::write::docx::{Image, InlinePicture};
    let mut w = new();
    let pic = InlinePicture::new(Image::from_bytes(png2()).unwrap())
        .alt("ignored")
        .decorative();
    w.paragraph(
        &ParaFormat::new(),
        &[Inline::Picture(&pic, RunFormat::new())],
    )
    .unwrap();
    let x = part(&w.finish().unwrap(), "word/document.xml");
    assert!(x.contains("adec:decorative"));
    assert!(!x.contains("descr="));
}

#[test]
fn a_byte_order_mark_is_not_right_to_left_text() {
    assert!(!fetlar::write::docx::has_rtl("\u{FEFF}abc"));
    assert!(fetlar::write::docx::has_rtl("\u{FEFF}\u{FE8D}"));
    assert!(fetlar::write::docx::has_rtl("ab\u{0627}"));
}

#[test]
fn safe_mode_allows_only_harmless_fields_and_web_links() {
    let safe = || DocxWriter::new(Vec::new(), DocxOptions::safe()).unwrap();
    let field = |w: &mut DocxWriter<Vec<u8>>, f: Field| {
        w.paragraph(&ParaFormat::new(), &[Inline::Field(f, RunFormat::new())])
    };
    for bad in [
        "DDEAUTO c:\\\\windows\\\\system32\\\\cmd.exe \"/k calc\"",
        "DDE \"x\" \"y\"",
        "INCLUDEPICTURE \"http://evil/x.png\"",
        "includetext \"file:///etc/passwd\"",
        "LINK Excel.Sheet.12 \"a.xlsx\" \"R1C1\"",
        "MACROBUTTON Run click",
        "IMPORT x.txt",
        "QUOTE { DDEAUTO }",
        "  DDEAUTO a b",
        "ddeauto a b",
        "DdeAuto\t\"a\"",
        "\\DDEAUTO a",
        "\"DDEAUTO\" a",
        "INCLUDEPICTURE\"a.png\"",
        "includePicture \\d \"a.png\"",
        "INCLUDETEXT\t\"a.docx\"",
        "iMpOrT a.txt",
        "link Excel.Sheet.8 a b",
        "HYPERLINK javascript:alert(1)",
        "hyperlink \"https://example.com\"",
        "HYPERLINK \"https://a.example\" \\m",
        "HYPERLINK \\l\"x\" \"javascript:alert(1)\"",
        "HYPERLINK \\t \"_blank\" \"file:///etc/passwd\"",
        "HYPERLINK  \"file:///etc/passwd\"",
        "HYPERLINK \"https://a.example\" \"file:///x\"",
        "HYPERLINK \\l \"a\" \\l \"javascript:1\"",
        "HYPERLINK\t\"javascript:alert(1)\"",
        "HYPERLINK \"x \\l y\"",
        "PAGE.DDEAUTO",
        "{ DDEAUTO }",
    ] {
        let mut w = safe();
        assert!(field(&mut w, Field::new(bad, "x")).is_err(), "{bad}");
        // The writer is still usable and the field left no trace.
        p(&mut w, "ok");
        let x = part(&w.finish().unwrap(), "word/document.xml");
        assert!(!x.contains("instrText"), "{bad}");
    }
    let mut w = safe();
    for good in [
        Field::page(),
        Field::num_pages(),
        Field::date("d MMMM yyyy", "1 May 2026"),
        Field::seq("Figure", "1"),
        Field::page_ref("a", "1"),
        Field::hyperlink("https://example.com/a", "link"),
        Field::hyperlink("mailto:a@example.com", "mail"),
        Field::new("HYPERLINK \\l \"bm\"", "inside"),
    ] {
        field(&mut w, good).unwrap();
    }
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "FILE://x",
        "docs/a.pdf",
        "\\\\server\\share",
        "data:text/html,x",
    ] {
        assert!(field(&mut w, Field::hyperlink(bad, "x")).is_err(), "{bad}");
        let r = w.paragraph(
            &ParaFormat::new(),
            &[
                Inline::LinkStart(Link::external(bad)),
                t("x"),
                Inline::LinkEnd,
            ],
        );
        assert!(r.is_err(), "{bad}");
    }
    w.paragraph(
        &ParaFormat::new(),
        &[
            Inline::LinkStart(Link::external("HTTPS://example.com")),
            t("x"),
            Inline::LinkEnd,
        ],
    )
    .unwrap();
    w.finish().unwrap();
    // The default options still allow everything, and safe mode refuses update_fields_on_open.
    let mut w = new();
    field(&mut w, Field::new("INCLUDEPICTURE \"a.png\"", "x")).unwrap();
    assert!(DocxWriter::new(Vec::new(), DocxOptions::safe().update_fields_on_open(true)).is_err());
}

#[test]
fn headings_are_numbered_through_their_styles() {
    use fetlar::write::docx::{ListLevel, NumberFormat};
    let mut w = new();
    let levels = (0..3)
        .map(|i| {
            let text = (1..=i + 1)
                .map(|n| format!("%{n}"))
                .collect::<Vec<_>>()
                .join(".");
            ListLevel::new(NumberFormat::Decimal, &text)
        })
        .collect();
    let def = ListDef::new(levels);
    assert_eq!(def.label(2, &[1, 2, 3]), "1.2.3");
    w.number_headings(def).unwrap();
    // Only once.
    assert!(w.number_headings(ListDef::legal()).is_err());
    w.heading(1, "One").unwrap();
    w.heading(2, "Sub").unwrap();
    w.text_paragraph(
        &ParaFormat::new().style("Heading1").no_numbering(),
        "Abstract",
        &RunFormat::new(),
    )
    .unwrap();
    let bytes = w.finish().unwrap();
    let styles = part(&bytes, "word/styles.xml");
    let h2 = &styles[styles.find("w:styleId=\"Heading2\"").unwrap()..];
    assert!(h2[..h2.find("</w:style>").unwrap()].contains("<w:ilvl w:val=\"1\"/>"));
    // Heading 4 has no level in a three level list.
    let h4 = &styles[styles.find("w:styleId=\"Heading4\"").unwrap()..];
    assert!(!h4[..h4.find("</w:style>").unwrap()].contains("numPr"));
    let doc = read(bytes);
    let texts: Vec<String> = blocks(&doc)
        .iter()
        .map(|b| format!("{} {}", b.label.clone().unwrap_or_default(), b.text))
        .collect();
    assert!(texts.iter().any(|t| t.contains("1 One")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("1.1 Sub")), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|t| t.ends_with("Abstract") && !t.contains("1 Abstract")),
        "{texts:?}"
    );
}

#[test]
fn watermark_goes_in_headers_only_and_text_boxes_do_not_nest() {
    use fetlar::write::docx::{TextBox, Watermark};
    let mut w = new();
    p(&mut w, "x");
    w.begin_paragraph(&ParaFormat::new()).unwrap();
    assert!(w.watermark(&Watermark::new("DRAFT")).is_err());
    w.end_paragraph().unwrap();
    assert!(w
        .define_header(|w| {
            w.begin_paragraph(&ParaFormat::new())?;
            w.watermark(&Watermark::new("").color(Color::rgb(0)))?;
            w.end_paragraph()
        })
        .is_err());
    let tb = TextBox::new(Length::inches(2.0), Length::inches(1.0));
    w.begin_text_box(&tb).unwrap();
    assert!(w.begin_text_box(&tb).is_err());
    assert!(w.finish().is_err(), "a text box is still open");
}
