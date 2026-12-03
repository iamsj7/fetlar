//! The highlighted Excel copy and the Word report of a comparison: built from files made in the tests,
//! read back with Fetlar's own reader.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::diff::{
    diff_bytes, highlight_bytes_as, ChangeKind, CopyMode, DiffOptions, ReportInfo, ReportLang,
};
use fetlar::write::docx::{DocxOptions, DocxWriter, ParaFormat, RunFormat};
use fetlar::write::xlsx::{SheetOptions, Style, XlsxOptions, XlsxWriter};
use fetlar::write::{Cached, Cell};
use fetlar::{InputFormat, Options};
use std::io::Read;

/// A workbook: sheet "Budget" with a formatted number, a formula and Arabic text.
fn book(rows: &[(&str, i64, i64)], extra_sheet: Option<&str>) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    let money = w.add_style(&Style::new().num_format("#,##0")).unwrap();
    w.add_sheet("Budget", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("Item"), Cell::Text("Qty"), Cell::Text("Cost")])
        .unwrap();
    for (name, qty, cost) in rows {
        w.write_styled_cells([
            (Cell::Text(name), fetlar::write::xlsx::StyleId::DEFAULT),
            (Cell::Int(*qty), fetlar::write::xlsx::StyleId::DEFAULT),
            (Cell::Int(*cost), money),
        ])
        .unwrap();
    }
    let total: i64 = rows.iter().map(|r| r.1).sum();
    w.write_cells([
        Cell::Text("Total"),
        Cell::Formula {
            formula: &format!("SUM(B2:B{})", rows.len() + 1),
            cached: Cached::Int(total),
        },
    ])
    .unwrap();
    if let Some(name) = extra_sheet {
        w.add_sheet(name, SheetOptions::new()).unwrap();
        w.write_cells([Cell::Text("mine")]).unwrap();
    }
    w.finish().unwrap()
}

fn part(zip_bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn opts() -> DiffOptions {
    DiffOptions::default()
}

fn first_page_text(bytes: &[u8]) -> String {
    let d = fetlar::read_bytes(bytes.to_vec(), &Options::default()).unwrap();
    d.to_markdown(&fetlar::RenderOptions::default())
}

#[test]
fn highlighted_copy_keeps_the_workbook_and_adds_marks_and_a_changes_sheet() {
    let old = book(&[("Pens", 10, 2500), ("الورق", 5, 7000)], None);
    let new = book(
        &[("Pens", 12, 2500), ("Cups", 1, 100), ("الورق", 5, 9000)],
        None,
    );
    let copy = highlight_bytes_as(old, None, new.clone(), None, &opts()).unwrap();
    assert_eq!(copy.mode, CopyMode::Patched);
    assert_eq!(copy.changes_sheet, "Changes");
    // B2 (qty), the three cells of the added row, C4 (cost) and the total formula's cell.
    assert!(copy.marked_cells >= 5, "{}", copy.marked_cells);

    // Everything that was in the new workbook still reads the same: number formats, formulas, Arabic.
    let original = first_page_text(&new);
    let marked = first_page_text(&copy.bytes);
    assert!(marked.starts_with(original.trim_end()), "{marked}");
    assert!(
        marked.contains("2,500") && marked.contains("9,000"),
        "{marked}"
    );

    // The Changes sheet lists every change.
    let rows = fetlar::diff::diff_bytes(new.clone(), copy.bytes.clone(), &opts()).unwrap();
    assert!(rows
        .changes
        .iter()
        .any(|c| c.kind == ChangeKind::SheetAdded && c.new.as_deref() == Some("Changes")));
    assert!(
        marked.contains("Changed cell") && marked.contains("Added row"),
        "{marked}"
    );
    assert!(marked.contains("10") && marked.contains("12"), "{marked}");

    // Blue and green fills exist, and the marked cell uses a style with one.
    let styles = part(&copy.bytes, "xl/styles.xml");
    assert!(
        styles.contains("FFBDD7EE") && styles.contains("FFC6EFCE"),
        "{styles}"
    );
    let sheet = part(&copy.bytes, "xl/worksheets/sheet1.xml");
    let b2 = sheet.split("<c r=\"B2\"").nth(1).unwrap();
    assert!(b2.split('>').next().unwrap().contains(" s=\""), "{sheet}");
    // The untouched part is the same bytes as in the new file.
    assert_eq!(
        part(&new, "docProps/app.xml"),
        part(&copy.bytes, "docProps/app.xml")
    );
}

#[test]
fn a_sheet_already_called_changes_gets_a_free_name() {
    let old = book(&[("a", 1, 1)], Some("Changes"));
    let new = book(&[("a", 2, 1)], Some("Changes"));
    let copy = highlight_bytes_as(old, None, new, None, &opts()).unwrap();
    assert_eq!(copy.changes_sheet, "Changes 2");
    let wb = part(&copy.bytes, "xl/workbook.xml");
    assert!(
        wb.contains("name=\"Changes 2\"") && wb.contains("name=\"Changes\""),
        "{wb}"
    );
}

#[test]
fn removed_rows_are_listed_but_not_marked() {
    let old = book(&[("Pens", 10, 1), ("Gone", 3, 1)], None);
    let new = book(&[("Pens", 10, 1)], None);
    let copy = highlight_bytes_as(old, None, new, None, &opts()).unwrap();
    let text = first_page_text(&copy.bytes);
    assert!(
        text.contains("Removed row") && text.contains("Gone"),
        "{text}"
    );
}

#[test]
fn identical_files_still_give_a_copy_with_an_empty_changes_sheet() {
    let a = book(&[("a", 1, 1)], None);
    let copy = highlight_bytes_as(a.clone(), None, a, None, &opts()).unwrap();
    assert!(copy.report.is_identical());
    assert_eq!(copy.marked_cells, 0);
    assert!(first_page_text(&copy.bytes).contains("Changes"));
}

#[test]
fn csv_and_old_excel_are_written_anew_with_the_marks() {
    let c = highlight_bytes_as(
        b"name,qty\napple,3\npear,4\n".to_vec(),
        Some(InputFormat::Csv),
        b"name,qty\napple,3\npear,5\nkiwi,9\n".to_vec(),
        Some(InputFormat::Csv),
        &opts(),
    )
    .unwrap();
    assert_eq!(c.mode, CopyMode::Rebuilt);
    let text = first_page_text(&c.bytes);
    assert!(
        text.contains("kiwi") && text.contains("Changed cell"),
        "{text}"
    );
    // Numbers stay numbers.
    let sheet = part(&c.bytes, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<v>5</v>") && !sheet.contains("t=\"s\"><v>5"),
        "{sheet}"
    );
    assert!(part(&c.bytes, "xl/styles.xml").contains("FFC6EFCE"));

    let xls = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/xls/basic.xls"
    ))
    .unwrap();
    let x = highlight_bytes_as(xls.clone(), None, xls, None, &opts()).unwrap();
    assert_eq!(x.mode, CopyMode::Rebuilt);
    assert!(first_page_text(&x.bytes).contains("Salalah"));
}

#[test]
fn a_highlighted_copy_needs_spreadsheets() {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    w.text_paragraph(&ParaFormat::new(), "hello", &RunFormat::new())
        .unwrap();
    let d = w.finish().unwrap();
    let e = highlight_bytes_as(d.clone(), None, d, None, &opts()).unwrap_err();
    assert!(e.to_string().contains("spreadsheets"), "{e}");
    // A workbook and a CSV do not compare: the message names what does.
    let e = highlight_bytes_as(
        book(&[("a", 1, 1)], None),
        None,
        b"a,b\n1,2\n".to_vec(),
        Some(InputFormat::Csv),
        &opts(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("Files that compare"), "{e}");
}

fn docx(paras: &[&str], arabic: bool) -> Vec<u8> {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    w.heading(1, "4.2 Payment terms").unwrap();
    for p in paras {
        let f = if arabic {
            ParaFormat::new().rtl()
        } else {
            ParaFormat::new()
        };
        w.text_paragraph(&f, p, &RunFormat::new()).unwrap();
    }
    w.finish().unwrap()
}

fn info() -> ReportInfo {
    ReportInfo {
        old_name: "contract v1.docx".into(),
        new_name: "contract v2.docx".into(),
        date: Some("28 November 2026".into()),
    }
}

#[test]
fn the_word_report_has_title_names_date_counts_and_the_changes() {
    let r = diff_bytes(
        docx(
            &["Payment within 30 days of invoice.", "Gone paragraph."],
            false,
        ),
        docx(&["Payment within 60 days of invoice."], false),
        &opts(),
    )
    .unwrap();
    let bytes = r.to_docx(&info()).unwrap();
    let text = first_page_text(&bytes);
    for want in [
        "Comparison report",
        "contract v1.docx",
        "contract v2.docx",
        "28 November 2026",
        "Summary",
        "4.2 Payment terms",
        "30",
        "60",
    ] {
        assert!(text.contains(want), "missing {want}: {text}");
    }
    let xml = part(&bytes, "word/document.xml");
    // Old words struck through, new words bold.
    assert!(xml.contains("<w:strike"), "{xml}");
    assert!(xml.contains("<w:b/>") || xml.contains("<w:b "), "{xml}");
}

#[test]
fn an_identical_pair_gives_a_report_that_says_so() {
    let d = docx(&["same"], false);
    let r = diff_bytes(d.clone(), d, &opts()).unwrap();
    let text = first_page_text(&r.to_docx(&info()).unwrap());
    assert!(text.contains("identical"), "{text}");
}

#[test]
fn arabic_changes_are_right_to_left_paragraphs() {
    let r = diff_bytes(
        docx(&["الدفع خلال 30 يوما من تاريخ الفاتورة."], true),
        docx(&["الدفع خلال 60 يوما من تاريخ الفاتورة."], true),
        &opts(),
    )
    .unwrap();
    let bytes = r.to_docx(&info()).unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains("<w:bidi/>"), "{xml}");
    assert!(xml.contains("<w:rtl/>"), "{xml}");
    assert!(first_page_text(&bytes).contains("الدفع خلال"));
}

#[test]
fn spreadsheet_and_csv_comparisons_also_make_reports() {
    let r = diff_bytes(
        book(&[("a", 1, 1)], None),
        book(&[("a", 2, 1), ("b", 3, 1)], None),
        &opts(),
    )
    .unwrap();
    let text = first_page_text(&r.to_docx(&info()).unwrap());
    assert!(
        text.contains("Budget") && text.contains("Changed cell"),
        "{text}"
    );
    assert!(text.contains("Row added"), "{text}");
}

/// The Sales sheet of tests/fixtures/xls/basic.xls as an .xlsx, the total as a formula (or not).
fn sales_xlsx(with_formula: bool) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Sales", SheetOptions::new()).unwrap();
    let t = |s: &'static str| Cell::Text(s);
    w.write_cells([t("Item"), t("Qty"), t("Price OMR"), t("Share"), t("Date")])
        .unwrap();
    w.write_cells([
        t("Dates"),
        t("1,234,567.89"),
        t("12.500"),
        t("25.6%"),
        t("10/03/2024"),
    ])
    .unwrap();
    w.write_cells([
        t("مسقط"),
        t("42.00"),
        t("0.375"),
        t("50.0%"),
        t("11/03/2024"),
    ])
    .unwrap();
    w.write_cells([
        t("Salalah"),
        t("7.00"),
        t("1000.000"),
        t("100.0%"),
        t("12/03/2024"),
    ])
    .unwrap();
    let total = if with_formula {
        Cell::Formula {
            formula: "SUM(B2:B4)",
            cached: Cached::Text("1,234,616.89"),
        }
    } else {
        t("1,234,616.89")
    };
    w.write_cells([t("Total"), total]).unwrap();
    w.write_cells([t("xy"), t("TRUE"), t("#DIV/0!")]).unwrap();
    w.finish().unwrap()
}

#[test]
fn an_old_excel_file_has_no_formulas_to_differ_in() {
    let xls = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/xls/basic.xls"
    ))
    .unwrap();
    let cells = |new: Vec<u8>, flip: bool| {
        let (a, b) = if flip {
            (new, xls.clone())
        } else {
            (xls.clone(), new)
        };
        diff_bytes(a, b, &opts())
            .unwrap()
            .changes
            .into_iter()
            .filter(|c| c.kind == ChangeKind::CellChanged)
            .collect::<Vec<_>>()
    };
    // Without formulas in the .xlsx the sheet is the same ...
    assert!(cells(sales_xlsx(false), false).is_empty());
    // ... and a formula there (the .xls keeps none) is not a difference, in either direction.
    assert!(cells(sales_xlsx(true), false).is_empty());
    assert!(cells(sales_xlsx(true), true).is_empty());
    // Two .xlsx files still tell formulas apart.
    let d = diff_bytes(sales_xlsx(false), sales_xlsx(true), &opts()).unwrap();
    assert!(d.changes.iter().any(|c| c.new_formula.is_some()));
}

#[test]
fn an_arabic_file_name_is_a_right_to_left_run_in_a_left_to_right_paragraph() {
    let r = diff_bytes(docx(&["one"], false), docx(&["two"], false), &opts()).unwrap();
    let bytes = r
        .to_docx(&ReportInfo {
            old_name: "عقد-١.docx".into(),
            new_name: "contract v2.docx".into(),
            date: Some("28 November 2026".into()),
        })
        .unwrap();
    let xml = part(&bytes, "word/document.xml");
    // The paragraph that carries the Arabic name: no paragraph-level right-to-left, a right-to-left run.
    let para = xml
        .split("<w:p>")
        .chain(xml.split("<w:p "))
        .find(|p| p.contains("Old file: "))
        .unwrap();
    let para = para.split("</w:p>").next().unwrap();
    assert!(para.contains("عقد"), "{para}");
    assert!(!para.contains("<w:bidi"), "{para}");
    assert!(para.contains("<w:rtl/>"), "{para}");
    // Nothing else changed: the English names stay plain.
    assert!(xml.contains("contract v2.docx"));
}

fn names(bytes: &[u8]) -> Vec<String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| z.by_index(i).unwrap().name().unwrap().to_string())
        .collect()
}

/// A sheet comparison and a Word comparison, to report in Arabic.
fn arabic_reports() -> Vec<Vec<u8>> {
    let word = diff_bytes(
        docx(
            &["الدفع خلال 30 يوما من تاريخ الفاتورة.", "Gone paragraph."],
            true,
        ),
        docx(&["الدفع خلال 60 يوما من تاريخ الفاتورة."], true),
        &opts(),
    )
    .unwrap();
    let sheet = diff_bytes(
        book(&[("a", 1, 1)], None),
        book(&[("a", 2, 1), ("b", 3, 1)], None),
        &opts(),
    )
    .unwrap();
    [word, sheet]
        .iter()
        .map(|r| r.to_docx_in(&info(), ReportLang::Ar).unwrap())
        .collect()
}

#[test]
fn the_arabic_report_opens_and_is_well_formed() {
    for bytes in arabic_reports() {
        for n in names(&bytes) {
            if n.ends_with(".xml") || n.ends_with(".rels") {
                let xml = part(&bytes, &n);
                roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{n}: {e}"));
            }
        }
        // And it reads back as a Word file.
        assert!(!first_page_text(&bytes).is_empty());
    }
}

#[test]
fn the_arabic_report_is_right_to_left_with_arabic_wording() {
    for bytes in arabic_reports() {
        let xml = part(&bytes, "word/document.xml");
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let paras: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((w, "p")))
            .collect();
        assert!(paras.len() > 5);
        for p in &paras {
            let ppr = p.children().find(|n| n.has_tag_name((w, "pPr")));
            let bidi = ppr.is_some_and(|x| x.children().any(|n| n.has_tag_name((w, "bidi"))));
            assert!(bidi, "every paragraph is right to left: {xml}");
        }
        // The section and the defaults are right to left, with an Arabic font.
        assert!(xml.contains("<w:bidi/>"), "{xml}");
        assert!(xml.contains("<w:rtl/>"), "{xml}");
        let styles = part(&bytes, "word/styles.xml");
        assert!(styles.contains("w:cs=\"Arial\""), "{styles}");
        assert!(
            styles.contains("<w:bidi/>"),
            "every paragraph defaults to right to left: {styles}"
        );
        let text = first_page_text(&bytes);
        for want in ["تقرير المقارنة", "الملخص", "التغييرات", "الملف القديم"]
        {
            assert!(text.contains(want), "missing {want}: {text}");
        }
        for english in ["Comparison report", "Summary", "Old file", "Changes"] {
            assert!(!text.contains(english), "{english} left in English: {text}");
        }
    }
}

#[test]
fn the_arabic_report_keeps_the_digits_of_the_source() {
    let bytes = &arabic_reports()[0];
    let text = first_page_text(bytes);
    assert!(text.contains("30") && text.contains("60"), "{text}");
    assert!(
        text.contains("28 November 2026"),
        "the date is given as is: {text}"
    );
    assert!(
        !text.chars().any(|c| ('\u{0660}'..='\u{0669}').contains(&c)),
        "{text}"
    );
}

#[test]
fn the_english_report_does_not_change() {
    let r = diff_bytes(
        docx(
            &["Payment within 30 days of invoice.", "Gone paragraph."],
            false,
        ),
        docx(&["Payment within 60 days of invoice."], false),
        &opts(),
    )
    .unwrap();
    let a = r.to_docx(&info()).unwrap();
    let b = r.to_docx_in(&info(), ReportLang::En).unwrap();
    assert_eq!(a, b);
    let xml = part(&a, "word/document.xml");
    assert!(!xml.contains("<w:bidi/>"), "{xml}");
    assert!(!part(&a, "word/styles.xml").contains("<w:bidi/>"));
}

#[test]
fn the_report_language_is_named_en_or_ar() {
    assert_eq!(ReportLang::parse("AR"), Some(ReportLang::Ar));
    assert_eq!(ReportLang::parse("en"), Some(ReportLang::En));
    assert_eq!(ReportLang::parse("fr"), None);
}
