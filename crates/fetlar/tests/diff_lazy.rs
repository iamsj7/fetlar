//! Workbooks compared sheet by sheet: a sheet that is the same in both files is not read, and the report
//! is the one a full read gives. Edits leave the parts they did not touch byte for byte as they were.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::diff::{diff_bytes, ChangeKind, DiffOptions};
use fetlar::edit::{edit, CellValue, Edit, EditOptions};
use fetlar::write::xlsx::{SheetOptions, Style, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
use std::collections::BTreeMap;
use std::io::Read;

fn book(sheets: &[(&str, &[(&str, i64)])], fmt: &str) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    let st = w.add_style(&Style::new().num_format(fmt)).unwrap();
    for (name, rows) in sheets {
        w.add_sheet(name, SheetOptions::new()).unwrap();
        for (t, n) in *rows {
            w.write_styled_cells([
                (Cell::Text(t), fetlar::write::xlsx::StyleId::DEFAULT),
                (Cell::Int(*n), st),
            ])
            .unwrap();
        }
    }
    w.finish().unwrap()
}

fn parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        out.insert(f.name().unwrap().into_owned(), b);
    }
    out
}

const A: &[(&str, i64)] = &[("apple", 1), ("pear", 2), ("fig", 3)];
const B: &[(&str, i64)] = &[("rent", 10), ("power", 20)];

#[test]
fn an_unchanged_sheet_adds_nothing_and_a_changed_one_is_found() {
    let old = book(&[("One", A), ("Two", B)], "#,##0");
    let same = diff_bytes(old.clone(), old.clone(), &DiffOptions::default()).unwrap();
    assert!(same.is_identical());
    let changed: &[(&str, i64)] = &[("rent", 10), ("power", 21)];
    let new = book(&[("One", A), ("Two", changed)], "#,##0");
    let r = diff_bytes(old, new, &DiffOptions::default()).unwrap();
    assert_eq!(r.changes.len(), 1, "{r:?}");
    assert_eq!(r.changes[0].kind, ChangeKind::CellChanged);
    assert_eq!(r.changes[0].location.sheet.as_deref(), Some("Two"));
}

#[test]
fn a_style_change_shows_in_sheets_whose_own_bytes_are_the_same() {
    let old = book(&[("One", A), ("Two", B)], "0.00");
    let new = book(&[("One", A), ("Two", B)], "0.0");
    let r = diff_bytes(old, new, &DiffOptions::default()).unwrap();
    assert!(!r.is_identical(), "the displayed numbers changed");
    assert!(r
        .changes
        .iter()
        .any(|c| c.location.sheet.as_deref() == Some("One")));
}

#[test]
fn added_removed_and_renamed_sheets() {
    let old = book(&[("One", A), ("Two", B)], "0");
    let new = book(&[("Uno", A), ("Two", B), ("Three", B)], "0");
    let r = diff_bytes(old, new, &DiffOptions::default()).unwrap();
    let kinds: Vec<_> = r.changes.iter().map(|c| c.kind).collect();
    assert!(kinds.contains(&ChangeKind::SheetRenamed), "{kinds:?}");
    assert!(kinds.contains(&ChangeKind::SheetAdded), "{kinds:?}");
}

#[test]
fn an_edit_leaves_the_parts_it_did_not_touch_byte_for_byte() {
    let old = book(&[("One", A), ("Two", B)], "0");
    let e = Edit::Set {
        cell: "Two!B2".into(),
        value: CellValue::Number(99.0),
    };
    let (new, _) = edit(&old, None, &[e], &EditOptions::default()).unwrap();
    let (po, pn) = (parts(&old), parts(&new));
    let changed: Vec<&String> = po.keys().filter(|k| po[*k] != pn[*k]).collect();
    assert!(
        changed
            .iter()
            .all(|k| k.contains("sheet2") || k.contains("workbook.xml")),
        "{changed:?}"
    );
    assert!(po.keys().any(|k| k.contains("sheet1") && po[k] == pn[k]));
    let r = diff_bytes(old, new, &DiffOptions::default()).unwrap();
    assert_eq!(r.changes.len(), 1);
}
