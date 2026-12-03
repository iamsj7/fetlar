//! Filling Excel templates.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::template::{fill_xlsx, FillOptions, Template};
use fetlar::write::xlsx::{
    Compare, CondRule, Highlight, Range, SheetOptions, StringMode, Validation, ValidationKind,
    XlsxOptions, XlsxWriter,
};
use fetlar::write::{Cached, Cell};
use fetlar::{Document, Options};
use serde_json::json;
use std::io::Read;

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn read(b: &[u8]) -> Document {
    fetlar::read_bytes(b.to_vec(), &Options::default()).unwrap()
}

fn rows(doc: &Document, page: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for b in &doc.pages[page].blocks {
        if b.kind == fetlar::Kind::Heading {
            continue;
        }
        match &b.rows {
            Some(r) => out.extend(
                r.iter()
                    .map(|r| r.iter().filter(|c| !c.is_empty()).cloned().collect()),
            ),
            None => out.push(vec![b.text.clone()]),
        }
    }
    out
}

/// The report template: a merged title, headers, one row to repeat, a total, with the things that must move.
fn report(mode: StringMode) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default().strings(mode)).unwrap();
    w.add_sheet("Report", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("{{title}}")]).unwrap();
    w.write_cells([
        Cell::Text("Item"),
        Cell::Text("Qty"),
        Cell::Text("Price"),
        Cell::Text("Amount"),
    ])
    .unwrap();
    w.write_cells([
        Cell::Text("{{#items}}{{name}}"),
        Cell::Text("{{qty}}"),
        Cell::Text("{{price}}"),
        Cell::Formula {
            formula: "B3*C3",
            cached: Cached::None,
        },
        Cell::Text("{{/items}}"),
    ])
    .unwrap();
    w.write_cells([
        Cell::Text("Total"),
        Cell::Empty,
        Cell::Empty,
        Cell::Formula {
            formula: "SUM(D3:D3)",
            cached: Cached::None,
        },
    ])
    .unwrap();
    w.write_cells([
        Cell::Text("Prepared by {{who}}"),
        Cell::Empty,
        Cell::Empty,
        Cell::Formula {
            formula: "D4*2",
            cached: Cached::None,
        },
    ])
    .unwrap();
    w.merge(Range::new(0, 0, 0, 3).unwrap()).unwrap();
    w.add_validation(Validation::new(
        Range::new(2, 1, 2, 1).unwrap(),
        ValidationKind::Whole { min: 0, max: 100 },
    ))
    .unwrap();
    w.add_conditional_format(
        Range::new(2, 3, 2, 3).unwrap(),
        CondRule::Cell {
            compare: Compare::Greater,
            value: "100".into(),
            value2: None,
            highlight: Highlight::new().bold(),
        },
    )
    .unwrap();
    w.define_name("Amounts", "Report!$D$3:$D$3").unwrap();
    w.define_name("TotalCell", "Report!$D$4").unwrap();
    w.finish().unwrap()
}

fn data() -> serde_json::Value {
    json!({"title": "Sales", "who": "Sara", "items": [
        {"name": "Pen", "qty": 2, "price": 1.5},
        {"name": "قلم", "qty": 4, "price": 2},
        {"name": "=HYPERLINK(\"http://x\")", "qty": 1, "price": 10},
    ]})
}

#[test]
fn a_row_loop_moves_everything_below_it() {
    for mode in [StringMode::Inline, StringMode::Shared] {
        let out = fill_xlsx(&report(mode), &data(), &FillOptions::default()).unwrap();
        let sheet = part(&out, "xl/worksheets/sheet1.xml");
        // Typed values: numbers are numbers, an `=` value is text.
        assert!(
            sheet.contains("<c r=\"B3\"><v>2</v></c>") || sheet.contains("<v>2</v>"),
            "{sheet}"
        );
        assert!(
            sheet.contains("t=\"inlineStr\"><is><t xml:space=\"preserve\">=HYPERLINK"),
            "{sheet}"
        );
        assert!(!sheet.contains("<f>HYPERLINK"));
        // Formulas follow their rows; the total's range grows over the three copies.
        assert!(
            sheet.contains("<f>B3*C3</f>")
                && sheet.contains("<f>B4*C4</f>")
                && sheet.contains("<f>B5*C5</f>"),
            "{sheet}"
        );
        assert!(sheet.contains("<f>SUM(D3:D5)</f>"), "{sheet}");
        assert!(sheet.contains("<f>D6*2</f>"), "{sheet}");
        assert!(
            sheet.contains("<row r=\"6\"") && sheet.contains("<row r=\"7\""),
            "{sheet}"
        );
        // Things after the rows.
        assert!(sheet.contains("<mergeCell ref=\"A1:D1\"/>"), "{sheet}");
        assert!(sheet.contains("sqref=\"B3:B5\""), "{sheet}");
        assert!(sheet.contains("sqref=\"D3:D5\""), "{sheet}");
        let wb = part(&out, "xl/workbook.xml");
        assert!(
            wb.contains("Report!$D$3:$D$5") && wb.contains("Report!$D$6"),
            "{wb}"
        );
        assert!(wb.contains("fullCalcOnLoad=\"1\""), "{wb}");
        // The data, read back.
        let r = rows(&read(&out), 0);
        assert_eq!(r[0], ["Sales"]);
        assert_eq!(r[2], ["Pen", "2", "1.5"]);
        assert_eq!(r[3], ["قلم", "4", "2"]);
        assert_eq!(r[4][0], "=HYPERLINK(\"http://x\")");
        assert_eq!(r[6], ["Prepared by Sara"]);
    }
}

#[test]
fn an_empty_list_keeps_one_empty_row_so_ranges_stay_valid() {
    let out = fill_xlsx(
        &report(StringMode::Inline),
        &json!({"title": "t", "who": "w", "items": []}),
        &FillOptions::default(),
    )
    .unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<f>SUM(D3:D3)</f>"), "{sheet}");
    assert!(sheet.contains("<row r=\"4\""));
    assert!(!sheet.contains("<f>B3*C3</f>"));
}

#[test]
fn dates_become_serials_with_a_date_format() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("D", SheetOptions::new()).unwrap();
    w.write_cells([
        Cell::Text("{{d}}"),
        Cell::Text("{{t}}"),
        Cell::Text("{{n}}"),
        Cell::Text("{{id}}"),
        Cell::Text("{{flag}}"),
    ])
    .unwrap();
    let out = fill_xlsx(
        &w.finish().unwrap(),
        &json!({"d": "2026-03-01", "t": "2026-03-01T12:00:00", "n": 12.5, "id": "00123", "flag": true}),
        &FillOptions::default(),
    )
    .unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<v>46082</v>"), "{sheet}");
    assert!(sheet.contains("<v>46082.5</v>"), "{sheet}");
    assert!(sheet.contains("<v>12.5</v>"));
    assert!(sheet.contains("<t xml:space=\"preserve\">00123</t>"));
    assert!(sheet.contains("t=\"b\"><v>1</v>"));
    let styles = part(&out, "xl/styles.xml");
    assert!(styles.contains("yyyy\\-mm\\-dd"), "{styles}");
    assert_eq!(
        rows(&read(&out), 0)[0],
        ["2026-03-01", "2026-03-01 12:00:00", "12.5", "00123", "TRUE"]
    );
}

#[test]
fn placeholders_in_formulas_and_pictures_are_refused() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("D", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Formula {
        formula: "\"{{x}}\"&A2",
        cached: Cached::None,
    }])
    .unwrap();
    let e = Template::open(w.finish().unwrap()).unwrap_err().to_string();
    assert!(e.contains("formula") && e.contains("D!A1"), "{e}");
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("D", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("{{%logo}}")]).unwrap();
    assert!(Template::open(w.finish().unwrap())
        .unwrap_err()
        .to_string()
        .contains("Word"));
}

#[test]
fn unbalanced_blocks_say_where() {
    for (cells, needle) in [
        (["{{#a}}", "x"], "never closed"),
        (["x", "{{/a}}"], "closes nothing"),
    ] {
        let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
        w.add_sheet("S", SheetOptions::new()).unwrap();
        w.write_cells(cells.map(Cell::Text)).unwrap();
        let e = Template::open(w.finish().unwrap()).unwrap_err().to_string();
        assert!(e.contains(needle) && e.contains("S!"), "{e}");
    }
}

#[test]
fn missing_values_are_reported_together() {
    let e = fill_xlsx(
        &report(StringMode::Inline),
        &json!({"items": [{"name": "a"}]}),
        &FillOptions::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("{{title}}")
            && e.contains("{{who}}")
            && e.contains("{{qty}}")
            && e.contains("{{price}}"),
        "{e}"
    );
}

#[test]
fn a_thousand_rows_with_formulas() {
    let items: Vec<_> = (0..1000)
        .map(|i| json!({"name": format!("n{i}"), "qty": i, "price": 2}))
        .collect();
    let t = Template::open(report(StringMode::Shared)).unwrap();
    let out = t
        .fill(
            &json!({"title": "T", "who": "w", "items": items}),
            &FillOptions::default(),
        )
        .unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<f>SUM(D3:D1002)</f>"),
        "{}",
        &sheet[sheet.len() - 900..]
    );
    assert!(sheet.contains("<f>B1002*C1002</f>"));
    assert!(!t
        .fill(
            &json!({"title": "T", "who": "w", "items": []}),
            &FillOptions::default()
        )
        .unwrap()
        .is_empty());
    // The same fill twice is the same file.
    let d = json!({"title": "T", "who": "w", "items": [{"name": "a", "qty": 1, "price": 2}]});
    assert_eq!(
        t.fill(&d, &FillOptions::default()).unwrap(),
        t.fill(&d, &FillOptions::default()).unwrap()
    );
}
