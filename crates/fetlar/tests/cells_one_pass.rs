//! `cells::read_with_cells` gives the text and the cell addresses in one pass over the sheets, and the cells
//! are exactly those of `cells::read_cells` (which reads the workbook a second time), or `None`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{cells, read_bytes, Options};
use support::*;

fn workbook(sheets: &[(&str, &str, &str)]) -> Vec<u8> {
    // (name, state attribute, sheet XML body)
    let list: String = sheets
        .iter()
        .enumerate()
        .map(|(i, (n, st, _))| format!(r#"<sheet name="{n}"{st} r:id="r{}"/>"#, i + 1))
        .collect();
    let wb_rels: Vec<String> = (0..sheets.len())
        .map(|i| {
            rel(
                &format!("r{}", i + 1),
                "worksheet",
                &format!("worksheets/sheet{}.xml", i + 1),
            )
        })
        .collect();
    let mut parts: Vec<(String, String)> = vec![
        (
            "_rels/.rels".into(),
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml".into(),
            format!(r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{list}</sheets></workbook>"#),
        ),
        ("xl/_rels/workbook.xml.rels".into(), rels(&wb_rels)),
    ];
    for (i, (_, _, body)) in sheets.iter().enumerate() {
        parts.push((
            format!("xl/worksheets/sheet{}.xml", i + 1),
            format!(r#"<worksheet xmlns="{S}">{body}</worksheet>"#),
        ));
    }
    let refs: Vec<(&str, String)> = parts.iter().map(|(n, c)| (n.as_str(), c.clone())).collect();
    package(&refs)
}

const BODY: &str = r#"<cols><col min="3" max="3" hidden="1"/></cols><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Total</t></is></c><c r="C1" t="inlineStr"><is><t>Secret</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><f>SUM(1,2)</f><v>3</v></c><c r="C2"><v>9</v></c></row>
<row r="3" hidden="1"><c r="A3" t="inlineStr"><is><t>Hidden row</t></is></c></row>
<row r="4"><c r="A4" t="inlineStr"><is><t>Beta</t></is></c><c r="B4"><f>A4</f></c><c r="D4"><f>B2</f><v></v></c></row>
<row r="5"><c r="A5" t="inlineStr"><is><t>Dup</t></is></c><c r="A5" t="inlineStr"><is><t>Dup2</t></is></c></row>
</sheetData>"#;

fn both(data: Vec<u8>, opts: &Options) -> (Option<Vec<cells::SheetCells>>, Vec<cells::SheetCells>) {
    let (doc, one) = cells::read_with_cells(data.clone(), None, opts).unwrap();
    let plain = read_bytes(data.clone(), opts).unwrap();
    assert_eq!(
        doc.to_json(false),
        plain.to_json(false),
        "the text is the same"
    );
    let two = cells::read_cells(data, opts).unwrap();
    (one, two)
}

fn off() -> Options {
    Options {
        parallel: false,
        ..Options::default()
    }
}

#[test]
fn same_cells_as_the_second_read() {
    let data = workbook(&[("Data", "", BODY), ("More", "", BODY)]);
    let (one, two) = both(data, &off());
    assert_eq!(one.as_ref(), Some(&two));
}

#[test]
fn hidden_sheets_fall_back_to_the_second_read() {
    let data = workbook(&[("Data", "", BODY), ("Old", r#" state="hidden""#, BODY)]);
    let (one, _) = both(data.clone(), &off());
    assert!(one.is_none());
    // Reading hidden sheets too: every sheet is read, so the one pass has them all.
    let all = Options {
        hidden: true,
        ..off()
    };
    let (one, two) = both(data, &all);
    assert_eq!(one.as_ref(), Some(&two));
}

#[test]
fn the_cell_limit_falls_back() {
    let mut o = off();
    o.limits.max_cells = 5;
    let data = workbook(&[("Data", "", BODY)]);
    let (doc, one) = cells::read_with_cells(data, None, &o).unwrap();
    assert!(!doc.pages.is_empty());
    assert!(one.is_none());
}

/// Every workbook in a folder (`FETLAR_ONE_PASS_DIR`), when it is set.
#[test]
fn folder_of_workbooks() {
    let Some(dir) = std::env::var_os("FETLAR_ONE_PASS_DIR") else {
        return;
    };
    let mut checked = 0;
    let mut fell_back = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("xlsx") {
            continue;
        }
        let data = std::fs::read(&p).unwrap();
        let o = off();
        let Ok(two) = cells::read_cells(data.clone(), &o) else {
            continue;
        };
        let (doc, one) = cells::read_with_cells(data.clone(), None, &o).unwrap();
        let plain = read_bytes(data, &o).unwrap();
        assert_eq!(doc.to_json(false), plain.to_json(false), "{}", p.display());
        match one {
            Some(one) => assert_eq!(one, two, "{}", p.display()),
            None => fell_back += 1,
        }
        checked += 1;
    }
    eprintln!("{checked} workbooks compared, {fell_back} fell back");
}
