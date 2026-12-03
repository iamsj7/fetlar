//! Edit in place: Excel.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, CellValue, Edit, EditOptions};
use fetlar::{Options, RenderOptions};
use support::*;

fn set(cell: &str, value: CellValue) -> Edit {
    Edit::Set {
        cell: cell.into(),
        value,
    }
}

fn num(cell: &str, n: f64) -> Edit {
    set(cell, CellValue::Number(n))
}

fn read_md(bytes: &[u8]) -> String {
    fetlar::read_bytes(bytes.to_vec(), &Options::default())
        .unwrap()
        .to_markdown(&RenderOptions::default())
}

const SHEET1: &str = r#"<sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="E1"><f t="array" ref="E1:E2">B2:B3</f><v>100</v></c></row>
<row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2" s="1"><v>100</v></c><c r="E2"><v>100</v></c></row>
<row r="3"><c r="B3" s="1"><f>SUM(B2:B2)</f><v>100</v></c></row>
<row r="5"/>
<row r="7"><c r="B7"><v>1</v></c><c r="C7"><f t="shared" ref="C7:C9" si="0">B7*2</f><v>2</v></c></row>
<row r="8"><c r="B8"><v>2</v></c><c r="C8"><f t="shared" si="0"/><v>4</v></c></row>
<row r="9"><c r="B9"><v>3</v></c><c r="C9"><f t="shared" si="0"/><v>6</v></c></row>
<row r="14"><c r="C14" s="1"><v>5</v></c></row>
</sheetData>"#;

fn workbook() -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/><sheet name="My Notes" sheetId="2" r:id="rId2"/></sheets><calcPr calcId="191029"/></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                rel("rId1", "worksheet", "worksheets/sheet1.xml"),
                rel("rId2", "worksheet", "worksheets/sheet2.xml"),
                rel("rId3", "styles", "styles.xml"),
                rel("rId4", "sharedStrings", "sharedStrings.xml"),
                rel("rId5", "calcChain", "calcChain.xml"),
            ]),
        ),
        (
            "xl/styles.xml",
            format!(
                r##"<styleSheet xmlns="{S}"><numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="164" applyNumberFormat="1"/></cellXfs></styleSheet>"##
            ),
        ),
        (
            "xl/sharedStrings.xml",
            format!(
                r#"<sst xmlns="{S}" count="3" uniqueCount="3"><si><t>Item</t></si><si><t>Amount</t></si><si><t>Rent</t></si></sst>"#
            ),
        ),
        (
            "xl/calcChain.xml",
            format!(
                r#"<calcChain xmlns="{S}"><c r="B3" i="1"/><c r="C7"/><c r="C8"/><c r="C9"/></calcChain>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{S}"><dimension ref="A1:E14"/>{SHEET1}</worksheet>"#),
        ),
        (
            "xl/worksheets/sheet2.xml",
            format!(r#"<worksheet xmlns="{S}"><sheetData/></worksheet>"#),
        ),
    ])
}

fn sheet(bytes: &[u8]) -> String {
    part(bytes, "xl/worksheets/sheet1.xml")
}

#[test]
fn set_number_keeps_style() {
    let d = workbook();
    let (out, rep) = edit(
        &d,
        None,
        &[num("Budget!C14", 125000.0)],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(rep.applied[0].location, "Budget!C14");
    assert!(!rep.tracked);
    assert!(
        sheet(&out).contains(r#"<c r="C14" s="1"><v>125000</v></c>"#),
        "{}",
        sheet(&out)
    );
    assert!(read_md(&out).contains("125,000.00"), "{}", read_md(&out));
    same_entries_except(&d, &out, &["xl/worksheets/sheet1.xml", "xl/workbook.xml"]);
    // The first sheet is the default; $ signs and lower case are fine.
    let (out, _) = edit(&d, None, &[num("$c$14", 1.5)], &EditOptions::default()).unwrap();
    assert!(sheet(&out).contains(r#"<c r="C14" s="1"><v>1.5</v></c>"#));
}

#[test]
fn set_text_inline_string() {
    let d = workbook();
    let e = [
        set("'My Notes'!A1", CellValue::Text("007".into())),
        set("Budget!A2", CellValue::Text("Rent & <tax>".into())),
        set("Budget!B2", CellValue::Bool(true)),
    ];
    let (out, _) = edit(&d, None, &e, &EditOptions::default()).unwrap();
    let s2 = part(&out, "xl/worksheets/sheet2.xml");
    assert!(
        s2.contains(r#"<row r="1"><c r="A1" t="inlineStr"><is><t xml:space="preserve">007</t></is></c></row>"#),
        "{s2}"
    );
    let s1 = sheet(&out);
    assert!(s1.contains(r#"<c r="A2" t="inlineStr"><is><t xml:space="preserve">Rent &amp; &lt;tax&gt;</t></is></c>"#), "{s1}");
    assert!(s1.contains(r#"<c r="B2" s="1" t="b"><v>1</v></c>"#), "{s1}");
    let md = read_md(&out);
    assert!(md.contains("007") && md.contains(r"Rent & \<tax\>"), "{md}");
    same_entries_except(
        &d,
        &out,
        &[
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
            "xl/workbook.xml",
        ],
    );
}

#[test]
fn set_formula_marks_recalc() {
    let d = workbook();
    let (out, _) = edit(
        &d,
        None,
        &[set("Budget!B4", CellValue::Formula("SUM(B2:B3)".into()))],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(
        sheet(&out).contains(r#"<c r="B4"><f>SUM(B2:B3)</f><v></v></c>"#),
        "{}",
        sheet(&out)
    );
    assert!(
        part(&out, "xl/workbook.xml").contains(r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#)
    );
    // A new formula needs no calc chain entry: the chain is untouched.
    same_entries_except(&d, &out, &["xl/worksheets/sheet1.xml", "xl/workbook.xml"]);
    // A formula cell set to a value leaves the chain.
    let (out, _) = edit(&d, None, &[num("Budget!B3", 5.0)], &EditOptions::default()).unwrap();
    let chain = part(&out, "xl/calcChain.xml");
    assert!(!chain.contains(r#"r="B3""#), "{chain}");
    assert!(chain.contains(r#"r="C7""#), "{chain}");
    roxmltree::Document::parse(&chain).unwrap();
    // A workbook without calcPr gets one, in its place (after the sheets).
    let nocalc = {
        let mut z = entries(&d);
        let wb = String::from_utf8(z.remove("xl/workbook.xml").unwrap()).unwrap();
        let wb = wb.replace(r#"<calcPr calcId="191029"/>"#, "");
        let parts: Vec<(String, String)> = z
            .into_iter()
            .filter(|(k, _)| k != "[Content_Types].xml")
            .map(|(k, v)| (k, String::from_utf8(v).unwrap()))
            .chain(std::iter::once(("xl/workbook.xml".to_string(), wb)))
            .collect();
        let refs: Vec<(&str, String)> =
            parts.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        package(&refs)
    };
    let (out, _) = edit(
        &nocalc,
        None,
        &[num("Budget!B2", 1.0)],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(part(&out, "xl/workbook.xml")
        .ends_with(r#"</sheets><calcPr fullCalcOnLoad="1"/></workbook>"#));
}

#[test]
fn set_creates_missing_cell_and_row_in_order() {
    let d = workbook();
    let e = [
        num("Budget!A3", 1.0),
        num("Budget!D2", 2.0),
        num("Budget!A4", 3.0),
        num("Budget!A20", 4.0),
        num("Budget!C5", 5.0),
        num("Budget!G1", 6.0),
    ];
    let (out, _) = edit(&d, None, &e, &EditOptions::default()).unwrap();
    let xml = sheet(&out);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let mut last_row = 0u32;
    for r in doc.descendants().filter(|n| n.tag_name().name() == "row") {
        let rn: u32 = r.attribute("r").unwrap().parse().unwrap();
        assert!(rn > last_row, "rows out of order: {xml}");
        last_row = rn;
        let mut last_col = 0u32;
        for c in r.children().filter(|n| n.is_element()) {
            let cn = c.attribute("r").unwrap();
            let col = cn.trim_end_matches(|c: char| c.is_ascii_digit());
            let col = col
                .bytes()
                .fold(0u32, |a, b| a * 26 + u32::from(b - b'A') + 1);
            assert!(col > last_col, "cells out of order in {cn}: {xml}");
            last_col = col;
        }
    }
    assert!(xml.contains(r#"<dimension ref="A1:G20"/>"#), "{xml}");
    assert!(
        xml.contains(r#"<row r="5"><c r="C5"><v>5</v></c></row>"#),
        "{xml}"
    );
    // The same on an empty sheet.
    let (out, _) = edit(
        &d,
        None,
        &[num("'My Notes'!B2", 9.0)],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(part(&out, "xl/worksheets/sheet2.xml")
        .contains(r#"<sheetData><row r="2"><c r="B2"><v>9</v></c></row></sheetData>"#));
}

#[test]
fn set_cell_in_shared_range() {
    let d = workbook();
    // The master: the others get their own formulas.
    let (out, _) = edit(&d, None, &[num("Budget!C7", 99.0)], &EditOptions::default()).unwrap();
    let xml = sheet(&out);
    assert!(xml.contains(r#"<c r="C7"><v>99</v></c>"#), "{xml}");
    assert!(
        xml.contains("<f>B8*2</f>") && xml.contains("<f>B9*2</f>"),
        "{xml}"
    );
    assert!(!xml.contains("shared"), "{xml}");
    let chain = part(&out, "xl/calcChain.xml");
    assert!(!chain.contains("C7") && chain.contains("C8"), "{chain}");
    // A cell that uses the share: the rest stays shared.
    let (out, _) = edit(&d, None, &[num("Budget!C8", 7.0)], &EditOptions::default()).unwrap();
    let xml = sheet(&out);
    assert!(
        xml.contains(r#"<f t="shared" ref="C7:C9" si="0">B7*2</f>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<c r="C9"><f t="shared" si="0"/>"#), "{xml}");
    assert!(xml.contains(r#"<c r="C8"><v>7</v></c>"#), "{xml}");
    // Setting a formula in the master moves nothing else either.
    let (out, _) = edit(
        &d,
        None,
        &[set("Budget!C7", CellValue::Formula("B7*3".into()))],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(sheet(&out).contains("<f>B8*2</f>"));
}

#[test]
fn set_cell_in_array_refused() {
    let d = workbook();
    for cell in ["Budget!E1", "Budget!E2"] {
        let e = edit(&d, None, &[num(cell, 1.0)], &EditOptions::default())
            .unwrap_err()
            .to_string();
        assert!(e.contains("array formula") && e.contains("E1:E2"), "{e}");
    }
}

#[test]
fn unknown_sheet_and_bad_address_fail() {
    let d = workbook();
    let e = edit(&d, None, &[num("Nope!A1", 1.0)], &EditOptions::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("no sheet") && e.contains("Budget"), "{e}");
    assert!(edit(&d, None, &[num("A0", 1.0)], &EditOptions::default()).is_err());
    assert!(edit(&d, None, &[num("hello", 1.0)], &EditOptions::default()).is_err());
    assert!(edit(&d, None, &[num("A1", f64::NAN)], &EditOptions::default()).is_err());
    // A failure after a good edit writes nothing.
    assert!(edit(
        &d,
        None,
        &[num("A1", 1.0), num("Nope!A1", 1.0)],
        &EditOptions::default()
    )
    .is_err());
}

#[test]
fn real_fixtures_stay_well_formed() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("xlsx") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let before = entries(&bytes);
        let e = [
            set("ZZ99", CellValue::Text("edited".into())),
            set("A1", CellValue::Formula("1+1".into())),
        ];
        let (out, _) = edit(&bytes, None, &e, &EditOptions::default()).unwrap();
        let after = entries(&out);
        let changed: Vec<&String> = after
            .iter()
            .filter(|(k, v)| before.get(*k) != Some(*v))
            .map(|(k, _)| k)
            .collect();
        assert!(changed.len() <= 3, "{}: {changed:?}", path.display());
        for k in &changed {
            roxmltree::Document::parse(&String::from_utf8(after[*k].clone()).unwrap()).unwrap();
        }
        let md = read_md(&out);
        assert!(md.contains("edited"), "{}", path.display());
        n += 1;
    }
    assert!(n >= 2, "{n}");
}

#[test]
fn cell_text_xml_cannot_hold_is_refused() {
    let wb = workbook();
    for bad in ["a\u{FFFE}", "\u{FFFF}"] {
        let e = edit(
            &wb,
            None,
            &[set("B2", CellValue::Text(bad.into()))],
            &EditOptions::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("cannot hold"), "{e}");
        assert!(edit(
            &wb,
            None,
            &[set("B2", CellValue::Formula(format!("\"{bad}\"")))],
            &EditOptions::default(),
        )
        .is_err());
    }
}

fn one_sheet(sheet: &str) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("rId1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        ("xl/worksheets/sheet1.xml", sheet.to_string()),
    ])
}

#[test]
fn prefixed_attributes_keep_their_prefix() {
    const XR: &str = "http://schemas.microsoft.com/office/spreadsheetml/2014/revision";
    let sheet = format!(
        r#"<worksheet xmlns="{S}" xmlns:xr="{XR}"><sheetData><row r="1"><c r="A1" s="1" xr:uid="{{A}}" cm="1"><v>1</v></c><c r="B1" xmlns:x="urn:x" x:k="v" t="n"><v>2</v></c><c r="C1"><f t="shared" ref="C1:C2" si="0" xr:uid="{{F}}">A1*2</f><v>2</v></c></row><row r="2"><c r="C2"><f t="shared" si="0" xr:uid="{{G}}"/><v>2</v></c></row></sheetData></worksheet>"#
    );
    let wb = one_sheet(&sheet);
    let (out, _) = edit(
        &wb,
        None,
        &[
            num("A1", 5.0),
            set("B1", CellValue::Formula("A1+1".into())),
            num("C1", 7.0),
        ],
        &EditOptions::default(),
    )
    .unwrap();
    let xml = part(&out, "xl/worksheets/sheet1.xml");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    // Prefixes and the declaration on the cell itself stay; cell metadata goes with a plain value.
    assert!(
        xml.contains(r#"<c r="A1" s="1" xr:uid="{A}"><v>5</v></c>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<c r="B1" xmlns:x="urn:x" x:k="v"><f>A1+1</f>"#),
        "{xml}"
    );
    // The cell that shared C1's formula gets its own, with its attributes as written.
    assert!(xml.contains(r#"<f xr:uid="{G}">A2*2</f>"#), "{xml}");
    assert!(!xml.contains(" uid="), "{xml}");
    assert!(doc
        .descendants()
        .filter(|n| n.tag_name().name() == "c")
        .all(|c| c
            .attributes()
            .all(|a| a.name() != "uid" || a.namespace() == Some(XR))));
}
