//! A read document written back as Word and Excel. Every input is made here, with the crate's own writers
//! or as text, so the tests need no files.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use fetlar::write::docx::{
    from_document, DocxOptions, DocxWriter, Inline, ListDef, ListInstance, NumberFormat,
    ParaFormat, RowFormat, RunFormat, TableFormat,
};
use fetlar::write::xlsx::{self, SheetOptions, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
use fetlar::{Document, InputFormat, Kind, Options, RenderOptions};
use std::io::Read;

fn read(bytes: Vec<u8>) -> Document {
    fetlar::read_bytes(bytes, &Options::default()).unwrap()
}

fn md(d: &Document) -> String {
    d.to_markdown(&RenderOptions::default())
}

fn docx(d: &Document) -> Vec<u8> {
    from_document(d, &DocxOptions::default()).unwrap()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// Every XML part of the package is well-formed.
fn well_formed(bytes: &[u8]) {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut n = 0;
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            roxmltree::Document::parse(&s).unwrap_or_else(|e| panic!("{name}: {e}"));
            n += 1;
        }
    }
    assert!(n >= 5, "only {n} xml parts");
}

fn para(w: &mut DocxWriter<Vec<u8>>, f: ParaFormat, text: &str, rtl: bool) {
    w.paragraph(&f, &[Inline::Text(text, RunFormat::new().rtl(rtl))])
        .unwrap();
}

fn item(w: &mut DocxWriter<Vec<u8>>, n: ListInstance, level: u8, text: &str) {
    para(
        w,
        ParaFormat::new().style("ListParagraph").numbering(n, level),
        text,
        false,
    );
}

fn table(w: &mut DocxWriter<Vec<u8>>, rows: &[&[&str]], rtl: bool) {
    let mut tf = TableFormat::with_columns(rows[0].len()).style("TableGrid");
    if rtl {
        tf = tf.rtl();
    }
    w.begin_table(&tf).unwrap();
    for (i, r) in rows.iter().enumerate() {
        w.begin_row(&if i == 0 {
            RowFormat::new().header()
        } else {
            RowFormat::new()
        })
        .unwrap();
        for c in *r {
            w.begin_cell(&Default::default()).unwrap();
            let mut pf = ParaFormat::new();
            if rtl {
                pf = pf.rtl();
            }
            w.paragraph(&pf, &[Inline::Text(c, RunFormat::new().rtl(rtl))])
                .unwrap();
            w.end_cell().unwrap();
        }
        w.end_row().unwrap();
    }
    w.end_table().unwrap();
}

/// A Word file with most of what the model can carry.
fn sample_docx() -> Vec<u8> {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    para(
        &mut w,
        ParaFormat::new().style("Heading1").rtl(),
        "خطة الطوارئ",
        true,
    );
    para(
        &mut w,
        ParaFormat::new().rtl(),
        "الملخص: نص عربي مع English داخل الجملة",
        true,
    );
    para(
        &mut w,
        ParaFormat::new().style("Heading2"),
        "Second level",
        false,
    );
    para(&mut w, ParaFormat::new(), "Plain text.", false);
    let bullets = w.add_list(ListDef::bullets()).unwrap();
    let b = w.list_instance(bullets).unwrap();
    item(&mut w, b, 0, "bullet one");
    item(&mut w, b, 1, "nested bullet");
    item(&mut w, b, 0, "bullet two");
    para(&mut w, ParaFormat::new(), "Between lists.", false);
    let dec = w.add_list(ListDef::numbered()).unwrap();
    let n = w.list_instance(dec).unwrap();
    item(&mut w, n, 0, "one");
    item(&mut w, n, 1, "one-a");
    item(&mut w, n, 1, "one-b");
    item(&mut w, n, 0, "two");
    let n2 = w.restart_list(dec, &[(0, 3)]).unwrap();
    item(&mut w, n2, 0, "three, carried on");
    item(&mut w, n2, 0, "four");
    let abjad = w
        .add_list(ListDef::numbered_in(NumberFormat::ArabicAbjad))
        .unwrap();
    let a = w.list_instance(abjad).unwrap();
    para(
        &mut w,
        ParaFormat::new()
            .style("ListParagraph")
            .numbering(a, 0)
            .rtl(),
        "البند الأول",
        true,
    );
    para(
        &mut w,
        ParaFormat::new()
            .style("ListParagraph")
            .numbering(a, 0)
            .rtl(),
        "البند الثاني",
        true,
    );
    let legal = w.add_list(ListDef::legal()).unwrap();
    let l = w.list_instance(legal).unwrap();
    item(&mut w, l, 0, "Scope");
    item(&mut w, l, 1, "Sub scope");
    item(&mut w, l, 2, "Detail");
    item(&mut w, l, 1, "Another sub scope");
    let roman = w
        .add_list(ListDef::numbered_in(NumberFormat::LowerRoman))
        .unwrap();
    let r = w.list_instance(roman).unwrap();
    item(&mut w, r, 0, "first");
    item(&mut w, r, 0, "second");
    item(&mut w, r, 0, "third");
    table(
        &mut w,
        &[&["Name", "Qty"], &["apples", "12"], &["pears", "1,250.50"]],
        false,
    );
    para(&mut w, ParaFormat::new(), "After the table.", false);
    table(
        &mut w,
        &[&["المسؤول", "الهاتف"], &["مدير الأمن", "0112345678"]],
        true,
    );
    w.finish().unwrap()
}

#[test]
fn word_to_word_gives_the_same_markdown() {
    let first = read(sample_docx());
    let again = read(docx(&first));
    assert_eq!(md(&first), md(&again));
    // And the parts that matter are what they should be.
    let labels: Vec<String> = again.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::ListItem)
        .map(|b| b.label.clone().unwrap_or_else(|| "•".into()))
        .collect();
    assert_eq!(
        labels,
        [
            "•", "•", "•", "1.", "a.", "b.", "2.", "3.", "4.", "أ.", "ب.", "1", "1.1", "1.1.1",
            "1.2", "i.", "ii.", "iii."
        ]
    );
    let rtl_table = again.pages[0]
        .blocks
        .iter()
        .rev()
        .find(|b| b.kind == Kind::Table)
        .unwrap();
    assert!(rtl_table.rtl);
}

#[test]
fn the_export_is_valid_and_the_same_every_time() {
    let doc = read(sample_docx());
    let a = docx(&doc);
    assert_eq!(a, docx(&doc));
    well_formed(&a);
    let body = part(&a, "word/document.xml");
    assert!(body.contains("<w:bidiVisual/>"), "{body}");
    assert!(body.contains("<w:bidi/>"));
    assert!(part(&a, "word/numbering.xml").contains("arabicAbjad"));
    // Complex-script fonts are the writer's: Arabic runs are marked.
    assert!(body.contains("<w:rtl/>"));
    assert!(part(&a, "word/styles.xml").contains("w:cs=\"Arial\""));
}

#[test]
fn workbook_to_word_tables() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Budget", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("Item"), Cell::Text("Amount")])
        .unwrap();
    w.write_cells([Cell::Text("Rent"), Cell::Float(1250.5)])
        .unwrap();
    w.write_cells([Cell::Text("Tea"), Cell::Int(3)]).unwrap();
    w.add_sheet("ورقة", SheetOptions::new().rtl()).unwrap();
    w.write_cells([Cell::Text("اسم"), Cell::Text("قيمة")])
        .unwrap();
    w.write_cells([Cell::Text("علي"), Cell::Int(5)]).unwrap();
    let book = read(w.finish().unwrap());
    let out = docx(&book);
    well_formed(&out);
    let again = read(out.clone());
    // Sheets are one after the other, each under its name, as tables; the right-to-left sheet stays so.
    let tables: Vec<_> = again.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::Table)
        .collect();
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].rows.as_ref().unwrap()[1], ["Rent", "1250.5"]);
    assert_eq!(tables[0].header_rows, 1);
    // The number column is right-aligned in Word.
    assert!(part(&out, "word/document.xml").contains("<w:jc w:val=\"right\"/>"));
    assert!(!tables[0].rtl && tables[1].rtl);
    let heads: Vec<_> = again.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::Heading)
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(heads, ["Budget", "ورقة"]);
    // A sheet starts on a new page, on a landscape page.
    let body = part(&out, "word/document.xml");
    assert!(body.contains("w:type=\"page\""));
    assert!(body.contains("w:orient=\"landscape\""));
}

#[test]
fn arabic_csv_to_a_right_to_left_table() {
    let csv = "الاسم,المدينة,المبلغ\nعلي,مسقط,١٢٠\nفاطمة,صلالة,95\n";
    let doc = fetlar::read_bytes_as(
        csv.as_bytes().to_vec(),
        InputFormat::Csv,
        &Options::default(),
    )
    .unwrap();
    let out = docx(&doc);
    well_formed(&out);
    let body = part(&out, "word/document.xml");
    assert!(body.contains("<w:bidiVisual/>"));
    assert!(body.contains("<w:tblHeader/>") || body.contains("<w:tblHeader "));
    let again = read(out);
    assert_eq!(md(&again), md(&doc));
    let t = &again.pages[0].blocks[0];
    assert!(t.rtl);
    assert_eq!(t.rows.as_ref().unwrap()[2], ["فاطمة", "صلالة", "95"]);
}

#[test]
fn html_nested_lists_become_word_lists() {
    let html =
        "<html><body><h1>Plan</h1><ul><li>alpha<ul><li>alpha one</li><li>alpha two</li></ul></li>\
        <li>beta</li></ul><ol><li>first<ol><li>inner</li></ol></li><li>second</li></ol>\
        <ol start=\"4\"><li>fourth</li><li>fifth</li></ol></body></html>";
    let doc = fetlar::read_bytes_as(
        html.as_bytes().to_vec(),
        InputFormat::Html,
        &Options::default(),
    )
    .unwrap();
    let out = docx(&doc);
    well_formed(&out);
    let again = read(out.clone());
    assert_eq!(md(&again), md(&doc));
    let items: Vec<(i64, Option<String>)> = again.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::ListItem)
        .map(|b| (b.level.unwrap(), b.label.clone()))
        .collect();
    assert_eq!(items[0], (0, None));
    assert_eq!(items[1], (1, None));
    assert!(items.contains(&(0, Some("4.".into()))) && items.contains(&(0, Some("5.".into()))));
    // Real Word numbering, not typed numbers.
    assert!(part(&out, "word/document.xml").contains("<w:numPr>"));
    assert!(!part(&out, "word/document.xml").contains(">1. first"));
}

#[test]
fn links_are_kept_when_safe_and_dropped_when_not() {
    let html = "<p>See <a href=\"https://example.com/x\">the site</a> and <a href=\"javascript:alert(1)\">this</a>.</p>";
    let doc = fetlar::read_bytes_as(
        html.as_bytes().to_vec(),
        InputFormat::Html,
        &Options::default(),
    )
    .unwrap();
    let out = docx(&doc);
    let rels = part(&out, "word/_rels/document.xml.rels");
    assert!(rels.contains("https://example.com/x"));
    assert!(!rels.contains("javascript"));
    let again = read(out);
    assert!(md(&again).contains("[the site](https://example.com/x)"));
    assert!(md(&again).contains("this"));
}

#[test]
fn headers_and_footers_stay_headers_and_footers() {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    let h = w
        .define_header(|w| w.text_paragraph(&ParaFormat::new(), "Confidential", &RunFormat::new()))
        .unwrap();
    let f = w
        .define_footer(|w| w.text_paragraph(&ParaFormat::new(), "Page footer", &RunFormat::new()))
        .unwrap();
    let mut s = w.section().clone();
    s.headers.default = Some(h);
    s.footers.default = Some(f);
    w.set_section(s).unwrap();
    para(&mut w, ParaFormat::new(), "Body", false);
    let doc = read(w.finish().unwrap());
    let out = docx(&doc);
    let again = read(out.clone());
    assert_eq!(md(&again), md(&doc));
    assert_eq!(again.pages[0].blocks[0].kind, Kind::Header);
    assert!(part(&out, "word/document.xml").contains("w:headerReference"));
}

#[test]
fn a_table_wider_than_word_allows_is_split() {
    let head: Vec<String> = (0..70).map(|i| format!("c{i}")).collect();
    let row: Vec<String> = (0..70).map(|i| i.to_string()).collect();
    let csv = format!("{}\n{}\n", head.join(","), row.join(","));
    let doc =
        fetlar::read_bytes_as(csv.into_bytes(), InputFormat::Csv, &Options::default()).unwrap();
    let out = docx(&doc);
    well_formed(&out);
    let again = read(out);
    let tables: Vec<_> = again.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::Table)
        .collect();
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].rows.as_ref().unwrap()[0].len(), 63);
    assert_eq!(tables[1].rows.as_ref().unwrap()[0].len(), 7);
}

#[test]
fn word_to_excel_and_excel_to_excel() {
    let doc = read(sample_docx());
    let book = xlsx::from_document(&doc, &XlsxOptions::default()).unwrap();
    well_formed(&book);
    assert_eq!(
        book,
        xlsx::from_document(&doc, &XlsxOptions::default()).unwrap()
    );
    let back = read(book);
    let text = md(&back);
    assert!(text.contains("| Name | Qty |"), "{text}");
    assert!(text.contains("خطة الطوارئ"));

    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("Item"), Cell::Text("Amount"), Cell::Text("Code")])
        .unwrap();
    w.write_cells([Cell::Text("A"), Cell::Float(1250.5), Cell::Text("007")])
        .unwrap();
    w.write_cells([Cell::Text("B"), Cell::Int(3), Cell::Text("x")])
        .unwrap();
    w.add_sheet("ورقة", SheetOptions::new().rtl()).unwrap();
    w.write_cells([Cell::Text("اسم"), Cell::Text("قيمة")])
        .unwrap();
    w.write_cells([Cell::Text("علي"), Cell::Int(5)]).unwrap();
    let src = read(w.finish().unwrap());
    let again = read(xlsx::from_document(&src, &XlsxOptions::default()).unwrap());
    assert_eq!(md(&src), md(&again));
    assert_eq!(again.pages.len(), 2);
    assert_eq!(again.pages[1].title.as_deref(), Some("ورقة"));
}

#[test]
fn long_digit_strings_stay_text_in_excel() {
    let csv = "id,n\n966501234567,12345678901\n123456789012345,00968501234567\n".to_string();
    let doc =
        fetlar::read_bytes_as(csv.into_bytes(), InputFormat::Csv, &Options::default()).unwrap();
    let book = xlsx::from_document(&doc, &XlsxOptions::default()).unwrap();
    let sheet = part(&book, "xl/worksheets/sheet1.xml");
    // 11 digits is a number; 12 and 15 digits and a leading zero stay text.
    assert!(sheet.contains("<v>12345678901</v>"), "{sheet}");
    for t in ["966501234567", "123456789012345", "00968501234567"] {
        assert!(sheet.contains(&format!(">{t}</t>")), "{t}: {sheet}");
    }
    assert!(!sheet.contains("<v>966501234567</v>"));
}

#[test]
fn outline_numbers_under_a_roman_level_show_digits() {
    use fetlar::Block;
    let item = |label: &str, level: i64, text: &str| {
        Block::text(Kind::ListItem, text, Some(false)).list(level, true, Some(label.into()))
    };
    let doc = Document {
        kind: fetlar::DocKind::Docx,
        pages: vec![fetlar::Page {
            number: 1,
            title: None,
            blocks: vec![item("I.", 0, "Part"), item("1.1", 1, "Clause")],
        }],
        warnings: vec![],
    };
    let out = docx(&doc);
    assert!(part(&out, "word/numbering.xml").contains("<w:isLgl/>"));
    let again = read(out);
    let labels: Vec<_> = again.pages[0]
        .blocks
        .iter()
        .map(|b| b.label.clone().unwrap())
        .collect();
    assert_eq!(labels, ["I.", "1.1"]);
}
