//! `Options::formulas`: the formula text of Excel cells, in JSON and after the value in Markdown.
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{read_bytes, Document, Options, RenderOptions};
use serde_json::{json, Value};
use support::*;

fn num(r: &str, v: &str) -> String {
    format!(r#"<c r="{r}"><v>{v}</v></c>"#)
}

/// A formula cell with its cached value; `attrs` go on the `<f>` element, `cell` on the `<c>`.
fn f(r: &str, cell: &str, attrs: &str, text: &str, v: &str) -> String {
    format!(r#"<c r="{r}"{cell}><f{attrs}>{text}</f><v>{v}</v></c>"#)
}

fn row(i: usize, cells: &[String]) -> String {
    format!(r#"<row r="{i}">{}</row>"#, cells.concat())
}

/// A one-sheet workbook ("Data").
fn xlsx(rows: &[String]) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Data" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}"><sheetData>{}</sheetData></worksheet>"#,
                rows.concat()
            ),
        ),
    ])
}

fn with_formulas() -> Options {
    Options {
        formulas: true,
        ..Options::default()
    }
}

fn read(rows: &[String], opts: &Options) -> Document {
    read_bytes(xlsx(rows), opts).unwrap()
}

/// The first table block, as JSON.
fn table(d: &Document) -> Value {
    json(d)["pages"][0]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "table")
        .cloned()
        .unwrap()
}

fn sum_row() -> Vec<String> {
    vec![row(
        1,
        &[
            num("A1", "1"),
            num("B1", "2"),
            f("C1", "", "", "SUM(A1:B1)", "3"),
        ],
    )]
}

#[test]
fn simple_sum() {
    let d = read(&sum_row(), &with_formulas());
    assert_eq!(
        table(&d)["formulas"],
        json!([{"row": 0, "col": 2, "formula": "=SUM(A1:B1)"}])
    );
}

#[test]
fn shared_formula_expanded() {
    let rows: Vec<String> = (1..=3)
        .map(|i| {
            let c = if i == 1 {
                f("C1", "", r#" t="shared" ref="C1:C3" si="0""#, "A1*2", "2")
            } else {
                format!(r#"<c r="C{i}"><f t="shared" si="0"/><v>{}</v></c>"#, i * 2)
            };
            row(
                i,
                &[
                    num(&format!("A{i}"), &i.to_string()),
                    num(&format!("B{i}"), "9"),
                    c,
                ],
            )
        })
        .collect();
    let d = read(&rows, &with_formulas());
    assert_eq!(
        table(&d)["formulas"],
        json!([
            {"row": 0, "col": 2, "formula": "=A1*2"},
            {"row": 1, "col": 2, "formula": "=A2*2"},
            {"row": 2, "col": 2, "formula": "=A3*2"},
        ])
    );
}

#[test]
fn shared_formula_keeps_absolute_references() {
    let rows: Vec<String> = (1..=2)
        .map(|i| {
            let c = if i == 1 {
                f(
                    "C1",
                    "",
                    r#" t="shared" ref="C1:C2" si="3""#,
                    "A1*$B$1",
                    "2",
                )
            } else {
                r#"<c r="C2"><f t="shared" si="3"/><v>4</v></c>"#.to_string()
            };
            row(
                i,
                &[num(&format!("A{i}"), "1"), num(&format!("B{i}"), "2"), c],
            )
        })
        .collect();
    let d = read(&rows, &with_formulas());
    assert_eq!(table(&d)["formulas"][1]["formula"], "=A2*$B$1");
}

#[test]
fn xlfn_prefix_removed() {
    let rows = vec![row(
        1,
        &[
            num("A1", "1"),
            num("B1", "2"),
            f(
                "C1",
                "",
                "",
                "_xlfn.XLOOKUP(A1,A1:A1,B1)+_xlfn._xlws.SORT(A1)+\"_xlfn.x\"",
                "2",
            ),
        ],
    )];
    let d = read(&rows, &with_formulas());
    assert_eq!(
        table(&d)["formulas"][0]["formula"],
        "=XLOOKUP(A1,A1:A1,B1)+SORT(A1)+\"_xlfn.x\""
    );
}

#[test]
fn array_formula_in_braces_and_dynamic_bare() {
    let rows = vec![row(
        1,
        &[
            num("A1", "1"),
            f("B1", "", r#" t="array" ref="B1""#, "SUM(A1:A1*2)", "2"),
            f(
                "C1",
                r#" cm="1""#,
                r#" t="array" ref="C1""#,
                "SEQUENCE(1)",
                "1",
            ),
        ],
    )];
    let d = read(&rows, &with_formulas());
    let fs = table(&d)["formulas"].clone();
    assert_eq!(fs[0]["formula"], "{=SUM(A1:A1*2)}");
    assert_eq!(fs[1]["formula"], "=SEQUENCE(1)");
}

#[test]
fn external_reference_kept() {
    let rows = vec![row(
        1,
        &[
            num("A1", "1"),
            num("B1", "2"),
            f("C1", "", "", "[1]Sheet1!A1+1", "2"),
        ],
    )];
    let d = read(&rows, &with_formulas());
    assert_eq!(table(&d)["formulas"][0]["formula"], "=[1]Sheet1!A1+1");
}

#[test]
fn markdown_flag() {
    let d = read(&sum_row(), &with_formulas());
    let o = RenderOptions {
        formulas: true,
        ..RenderOptions::default()
    };
    assert!(
        d.to_markdown(&o).contains("3 ⟨=SUM(A1:B1)⟩"),
        "{}",
        d.to_markdown(&o)
    );
    assert!(d.to_text(&o).contains("3 ⟨=SUM(A1:B1)⟩"));
    // Without the render flag the words are the same as ever.
    assert!(!md(&d).contains('⟨'));
}

#[test]
fn default_unchanged() {
    let d = read(&sum_row(), &Options::default());
    assert!(table(&d).get("formulas").is_none());
    assert!(!md(&d).contains('⟨'));
    let plain = md(&d);
    let with = md(&read(&sum_row(), &with_formulas()));
    assert_eq!(plain, with);
}

#[test]
fn shared_formula_over_huge_range_is_capped() {
    // A long master shared by many cells: the expanded copies would be far bigger than the file.
    let master = format!("SUM({})", "A1,".repeat(1400));
    let rows: Vec<String> = (1..=300)
        .map(|i| {
            let c = if i == 1 {
                f(
                    "C1",
                    "",
                    r#" t="shared" ref="C1:C1048576" si="0""#,
                    &master,
                    "1",
                )
            } else {
                format!(r#"<c r="C{i}"><f t="shared" si="0"/><v>1</v></c>"#)
            };
            row(
                i,
                &[num(&format!("A{i}"), "1"), num(&format!("B{i}"), "2"), c],
            )
        })
        .collect();
    let mut opts = with_formulas();
    opts.limits.max_formula_mb = 1;
    let d = read(&rows, &opts);
    let n = table(&d)["formulas"].as_array().map_or(0, Vec::len);
    assert!(n > 0 && n < 300, "{n}");
    assert!(
        d.warnings.iter().any(|w| w.contains("formulas")),
        "{:?}",
        d.warnings
    );
    // The same file under the default limit keeps every formula.
    let all = read(&rows, &with_formulas());
    assert_eq!(table(&all)["formulas"].as_array().unwrap().len(), 300);
}

#[test]
fn a_formula_longer_than_excel_allows_is_left_out() {
    let long = format!("SUM({})", "A1,".repeat(3000));
    let rows = vec![row(
        1,
        &[num("A1", "1"), num("B1", "2"), f("C1", "", "", &long, "2")],
    )];
    let d = read(&rows, &with_formulas());
    assert!(table(&d).get("formulas").is_none());
    assert!(d.warnings.iter().any(|w| w.contains("formulas")));
}

#[test]
fn formula_only_cells_count_against_budget() {
    // Cells with a formula and no cached value used to bypass the cell limit.
    let mut cells = vec![num("A1", "1"), num("B1", "2")];
    for i in 1..=50 {
        cells.push(format!(r#"<c r="C{i}"><f>A1+{i}</f></c>"#));
    }
    let rows = vec![row(1, &cells)];
    let mut opts = with_formulas();
    opts.limits.max_cells = 10;
    let d = read(&rows, &opts);
    assert!(
        d.warnings.iter().any(|w| w.contains("non-empty cells")),
        "{:?}",
        d.warnings
    );
}

#[test]
fn formula_without_cached_value_listed() {
    // Written by a tool: no <v>, Excel calculates on opening.
    let rows = vec![
        row(
            1,
            &[
                num("A1", "1"),
                num("B1", "2"),
                r#"<c r="C1"><f>SUM(A1:B1)</f></c>"#.into(),
            ],
        ),
        row(
            2,
            &[
                num("A2", "3"),
                num("B2", "4"),
                r#"<c r="C2"><f>SUM(A2:B2)</f></c>"#.into(),
            ],
        ),
    ];
    let d = read(&rows, &with_formulas());
    let t = table(&d);
    assert_eq!(
        t["formulas"],
        json!([
            {"row": 0, "col": 2, "formula": "=SUM(A1:B1)"},
            {"row": 1, "col": 2, "formula": "=SUM(A2:B2)"},
        ])
    );
    assert_eq!(t["rows"][0].as_array().unwrap().len(), 3);
    let o = RenderOptions {
        formulas: true,
        ..RenderOptions::default()
    };
    assert!(
        d.to_markdown(&o).contains("⟨=SUM(A1:B1)⟩"),
        "{}",
        d.to_markdown(&o)
    );
    // Without the option the column is not there.
    let plain = read(&rows, &Options::default());
    assert_eq!(table(&plain)["rows"][0].as_array().unwrap().len(), 2);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "scale test: run with --release")]
fn many_formula_cells_trim_is_linear() {
    // 200,000 formula-only cells (500 rows by 400 columns): trimming must not scan every cell per row/column.
    let rows: Vec<String> = (1..=500)
        .map(|r| {
            let cells: Vec<String> = (1..=400)
                .map(|c| {
                    let mut name = String::new();
                    let mut n = c;
                    while n > 0 {
                        name.insert(0, char::from(b'A' + ((n - 1) % 26) as u8));
                        n = (n - 1) / 26;
                    }
                    format!(r#"<c r="{name}{r}"><f>1+{c}</f></c>"#)
                })
                .collect();
            row(r, &cells)
        })
        .collect();
    let t0 = std::time::Instant::now();
    let d = read(&rows, &with_formulas());
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(table(&d)["formulas"].as_array().unwrap().len(), 200_000);
}
