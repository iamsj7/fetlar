//! Word and Excel drawings: connector diagrams read as graphs; the text boxes they take are not read twice.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{read_bytes, Kind, Options};
use support::{docx, md, package, rel, rels, A, R, S};

const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const MCNS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

fn wsp_box(id: u32, text: &str, x: i64, y: i64) -> String {
    format!(
        r#"<wps:wsp><wps:cNvPr id="{id}" name="S{id}"/><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="1200000" cy="500000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp>"#
    )
}

fn wsp_cxn(id: u32, x: i64, y: i64, w: i64, h: i64, a: u32, b: u32) -> String {
    format!(
        r#"<wps:wsp><wps:cNvPr id="{id}" name="C{id}"/><wps:cNvCnPr><a:stCxn id="{a}" idx="3"/><a:endCxn id="{b}" idx="1"/></wps:cNvCnPr><wps:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp>"#
    )
}

fn group() -> String {
    let inner = wsp_box(2, "Start", 0, 0)
        + &wsp_box(3, "Review", 1_800_000, 0)
        + &wsp_box(4, "Done", 3_600_000, 0)
        + &wsp_cxn(5, 1_200_000, 250_000, 600_000, 0, 2, 3)
        + &wsp_cxn(6, 3_000_000, 250_000, 600_000, 0, 3, 4);
    format!(
        r#"<w:drawing><wp:inline><wp:docPr id="1" name="Group"/><a:graphic><a:graphicData uri="{WPG}"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4800000" cy="500000"/><a:chOff x="0" y="0"/><a:chExt cx="4800000" cy="500000"/></a:xfrm></wpg:grpSpPr>{inner}</wpg:wgp></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    )
}

const NS: &str = r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml""#;

#[test]
fn word_group_flow() {
    let _ = (WPS, MCNS);
    let body = format!(r#"<w:p {NS}><w:r>{}</w:r></w:p>"#, group());
    let doc = read_bytes(docx(&body), &Options::default()).unwrap();
    let blocks = &doc.pages[0].blocks;
    let d = blocks
        .iter()
        .find_map(|b| b.diagram.as_ref())
        .expect("a diagram block");
    assert_eq!(d.nodes.len(), 3);
    assert_eq!(d.edges.len(), 2);
    assert!(blocks
        .iter()
        .all(|b| b.kind != Kind::Paragraph
            || !["Start", "Review", "Done"].contains(&b.text.as_str())));
}

#[test]
fn word_altcontent_choice_only() {
    let fallback = r#"<w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Start</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"#;
    let body = format!(
        r#"<w:p {NS}><w:r><mc:AlternateContent><mc:Choice Requires="wpg">{}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent></w:r></w:p>"#,
        group()
    );
    let doc = read_bytes(docx(&body), &Options::default()).unwrap();
    let n = doc.pages[0]
        .blocks
        .iter()
        .filter(|b| b.kind == Kind::Diagram)
        .count();
    assert_eq!(n, 1);
    let text = md(&doc);
    assert_eq!(text.matches("Start").count(), 1, "{text}");
}

fn xsp(id: u32, text: &str, c0: u32, r0: u32) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>{c0}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{r0}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{id}" name="S{id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
        c0 + 2,
        r0 + 3
    )
}

fn xcxn(id: u32, c0: u32, c1: u32, row: u32, a: u32, b: u32) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>{c0}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{c1}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:cxnSp><xdr:nvCxnSpPr><xdr:cNvPr id="{id}" name="C{id}"/><xdr:cNvCxnSpPr><a:stCxn id="{a}" idx="3"/><a:endCxn id="{b}" idx="1"/></xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></xdr:spPr></xdr:cxnSp><xdr:clientData/></xdr:twoCellAnchor>"#
    )
}

#[test]
fn excel_sheet_flow() {
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="{A}">{}{}{}{}{}</xdr:wsDr>"#,
        xsp(2, "Intake", 0, 5),
        xsp(3, "Approve", 4, 5),
        xsp(4, "Archive", 8, 5),
        xcxn(5, 2, 4, 6, 2, 3),
        xcxn(6, 6, 8, 6, 3, 4),
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Flow" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Process</t></is></c></row></sheetData><drawing r:id="d1"/></worksheet>"#
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[rel("d1", "drawing", "../drawings/drawing1.xml")]),
        ),
        ("xl/drawings/drawing1.xml", drawing),
    ]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let blocks = &doc.pages[0].blocks;
    let pos = blocks
        .iter()
        .position(|b| b.kind == Kind::Diagram)
        .expect("diagram");
    assert!(blocks
        .iter()
        .take(pos)
        .any(|b| b.kind == Kind::Table || b.text.contains("Process")));
    let d = blocks[pos].diagram.as_ref().unwrap();
    assert_eq!(d.nodes.len(), 3);
    assert_eq!(d.edges.len(), 2);
    assert!(blocks
        .iter()
        .all(|b| b.kind != Kind::Paragraph || b.text != "Intake"));
}

/// A group whose shapes carry no `wps:cNvPr` ids at all, plus a text box the lines never touch.
fn group_without_ids(first_text_runs: &str) -> String {
    let nb = |text_runs: &str, x: i64, y: i64| {
        format!(
            r#"<wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="1200000" cy="500000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p>{text_runs}</w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp>"#
        )
    };
    let run = |t: &str| format!("<w:r><w:t>{t}</w:t></w:r>");
    let line = r#"<wps:wsp><wps:cNvCnPr/><wps:spPr><a:xfrm><a:off x="1200000" y="250000"/><a:ext cx="600000" cy="0"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp>"#;
    let inner = nb(first_text_runs, 0, 0)
        + &nb(&run("Second"), 1_800_000, 0)
        + line
        + &nb(&run("Stray note"), 0, 3_000_000);
    format!(
        r#"<w:drawing><wp:inline><wp:docPr id="1" name="Group"/><a:graphic><a:graphicData uri="{WPG}"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4800000" cy="3500000"/><a:chOff x="0" y="0"/><a:chExt cx="4800000" cy="3500000"/></a:xfrm></wpg:grpSpPr>{inner}</wpg:wgp></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    )
}

#[test]
fn empty_ids_never_match() {
    let body = format!(
        r#"<w:p {NS}><w:r>{}</w:r></w:p>"#,
        group_without_ids("<w:r><w:t>First</w:t></w:r>")
    );
    let doc = read_bytes(docx(&body), &Options::default()).unwrap();
    let d = doc.pages[0]
        .blocks
        .iter()
        .find_map(|b| b.diagram.as_ref())
        .expect("diagram by geometry");
    assert_eq!(d.nodes.len(), 2);
    // The text box no line touches keeps its text; nothing was dropped by an empty id.
    let text = md(&doc);
    assert!(text.contains("Stray note"), "{text}");
    assert_eq!(text.matches("First").count(), 1, "{text}");
}

#[test]
fn hidden_run_not_in_node_text() {
    let runs =
        r#"<w:r><w:t>Visible </w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>SECRET</w:t></w:r>"#;
    let body = format!(r#"<w:p {NS}><w:r>{}</w:r></w:p>"#, group_without_ids(runs));
    let data = docx(&body);
    let doc = read_bytes(data.clone(), &Options::default()).unwrap();
    let text = md(&doc);
    assert!(
        text.contains("Visible") && !text.contains("SECRET"),
        "{text}"
    );
    let shown = read_bytes(
        data,
        &Options {
            hidden: true,
            ..Options::default()
        },
    )
    .unwrap();
    assert!(md(&shown).contains("SECRET"));
}

#[test]
fn duplicate_shape_ids_do_not_drop_text_in_excel() {
    // A stray text box that shares its id with a diagram node must keep its text.
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="{A}">{}{}{}{}</xdr:wsDr>"#,
        xsp(2, "Intake", 0, 5),
        xsp(3, "Approve", 4, 5),
        xcxn(5, 2, 4, 6, 99, 98),
        xsp(2, "Stray words", 0, 30),
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Flow" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Process</t></is></c></row></sheetData><drawing r:id="d1"/></worksheet>"#
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[rel("d1", "drawing", "../drawings/drawing1.xml")]),
        ),
        ("xl/drawings/drawing1.xml", drawing),
    ]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let text = md(&doc);
    assert!(text.contains("Stray words"), "{text}");
}

/// One level of a chain of drawings: a group of two boxes joined by a connector, the second box holding the
/// next level in its text.
fn nested_level(k: usize, depth: usize) -> String {
    let inner = if k + 1 < depth {
        format!("<w:p><w:r>{}</w:r></w:p>", nested_level(k + 1, depth))
    } else {
        "<w:p><w:r><w:t>Bottom</w:t></w:r></w:p>".to_string()
    };
    format!(
        r#"<w:drawing><wp:inline><wp:docPr id="{k}" name="G"/><a:graphic><a:graphicData uri="{WPG}"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4800000" cy="500000"/><a:chOff x="0" y="0"/><a:chExt cx="4800000" cy="500000"/></a:xfrm></wpg:grpSpPr><wps:wsp><wps:cNvPr id="2" name="A"/><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1200000" cy="500000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Level {k}</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp><wps:wsp><wps:cNvPr id="3" name="B"/><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="1800000" y="0"/><a:ext cx="1200000" cy="500000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp><wps:wsp><wps:cNvPr id="4" name="C"/><wps:cNvCnPr><a:stCxn id="2" idx="3"/><a:endCxn id="3" idx="1"/></wps:cNvCnPr><wps:spPr><a:xfrm><a:off x="1200000" y="250000"/><a:ext cx="600000" cy="0"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp></wpg:wgp></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    )
}

#[test]
fn nested_textbox_groups_parse_each_once() {
    let depth = 40;
    let body = format!(r#"<w:p {NS}><w:r>{}</w:r></w:p>"#, nested_level(0, depth));
    let t = std::time::Instant::now();
    let doc = read_bytes(docx(&body), &Options::default()).unwrap();
    assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
    let text = md(&doc);
    assert!(text.contains("Level 0"));
    assert_eq!(
        text.matches("Level 1 ").count() + text.matches("Level 1\n").count(),
        1,
        "{text}"
    );
}
