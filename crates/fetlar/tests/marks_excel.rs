//! `Options::marks` on Excel and PowerPoint files. Fixtures are built here (all content fictional).
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{read_bytes, Options};
use support::*;

/// A cell with text.
fn t(r: &str, text: &str, style: Option<usize>) -> String {
    let s = style.map(|s| format!(r#" s="{s}""#)).unwrap_or_default();
    format!(r#"<c r="{r}" t="inlineStr"{s}><is><t xml:space="preserve">{text}</t></is></c>"#)
}

/// A cell with a number.
fn n(r: &str, v: &str) -> String {
    format!(r#"<c r="{r}"><v>{v}</v></c>"#)
}

fn row(i: usize, cells: &[String]) -> String {
    format!(r#"<row r="{i}">{}</row>"#, cells.concat())
}

const STYLES: &str = r#"<fonts count="2"><font/><font><color rgb="FF9C0006"/></font></fonts>
<fills count="6"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
<fill><patternFill patternType="solid"><fgColor rgb="FFFF0000"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor rgb="FFFFC000"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor indexed="17"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor theme="4"/></patternFill></fill></fills>
<cellXfs count="6"><xf/><xf fillId="2"/><xf fillId="3"/><xf fillId="4" fontId="1"/><xf fillId="5"/><xf fontId="1"/></cellXfs>
<dxfs count="1"><dxf><font><color rgb="FF9C0006"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf></dxfs>"#;

const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme></a:themeElements></a:theme>"#;

/// A one-sheet workbook ("Data"): the rows, what follows the sheet data, extra parts and the sheet's
/// relationships.
fn xlsx(rows: &str, after: &str, sheet_rels: &[String], extra: &[(&str, String)]) -> Vec<u8> {
    xlsx_styled(STYLES, rows, after, sheet_rels, extra)
}

fn xlsx_styled(
    styles: &str,
    rows: &str,
    after: &str,
    sheet_rels: &[String],
    extra: &[(&str, String)],
) -> Vec<u8> {
    let mut wb_rels = vec![
        rel("r1", "worksheet", "worksheets/sheet1.xml"),
        rel("r2", "styles", "styles.xml"),
        rel("r3", "theme", "theme/theme1.xml"),
    ];
    if extra.iter().any(|(p, _)| p.contains("person")) {
        wb_rels.push(rel("r4", "person", "persons/person.xml"));
    }
    let mut parts = vec![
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
        ("xl/_rels/workbook.xml.rels", rels(&wb_rels)),
        (
            "xl/styles.xml",
            format!(r#"<styleSheet xmlns="{S}">{styles}</styleSheet>"#),
        ),
        ("xl/theme/theme1.xml", THEME.to_string()),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData>{rows}</sheetData>{after}</worksheet>"#
            ),
        ),
    ];
    if !sheet_rels.is_empty() {
        parts.push(("xl/worksheets/_rels/sheet1.xml.rels", rels(sheet_rels)));
    }
    for (p, c) in extra {
        parts.push((p, c.clone()));
    }
    package(&parts)
}

fn status_rows() -> String {
    [
        row(1, &[t("A1", "Task", None), t("B1", "Status", None)]),
        row(2, &[t("A2", "Pay", None), t("B2", "Late", Some(1))]),
        row(3, &[t("A3", "Ship", None), t("B3", "At risk", Some(2))]),
        row(4, &[t("A4", "Hire", None), t("B4", "Done", Some(3))]),
        row(5, &[t("A5", "Plan", None), t("B5", "Open", Some(4))]),
    ]
    .concat()
}

#[test]
fn cell_fills_and_font_colours_resolve_theme_and_indexed_colours() {
    let d = read_bytes(xlsx(&status_rows(), "", &[], &[]), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("| Pay | Late [fill:FF0000 red] |"), "{m}");
    assert!(m.contains("| Ship | At risk [fill:FFC000 amber] |"), "{m}");
    // Indexed colour 17 is 008000; the font colour is dark red.
    assert!(
        m.contains("| Hire | Done [fill:008000 dark green] [color:9C0006 red] |"),
        "{m}"
    );
    // Theme colour 4 is accent 1.
    assert!(m.contains("| Plan | Open [fill:4472C4 blue] |"), "{m}");
    let b = block(&d, 1);
    let marks = b["cell_marks"].as_array().unwrap();
    assert_eq!(marks.len(), 4);
    assert_eq!(marks[0]["row"], 1);
    assert_eq!(marks[0]["col"], 1);
    assert_eq!(marks[0]["fill"], "FF0000");
    assert_eq!(marks[0]["fill_name"], "red");
    assert_eq!(marks[2]["color"], "9C0006");
    // Without marks: the same table without any marker.
    let plain = read_bytes(xlsx(&status_rows(), "", &[], &[]), &Options::default()).unwrap();
    assert!(!md(&plain).contains("fill:"), "{}", md(&plain));
    assert!(block(&plain, 1).get("cell_marks").is_none());
}

#[test]
fn a_tint_lightens_a_theme_colour() {
    let styles = STYLES.replace(r#"theme="4""#, r#"theme="4" tint="0.7999""#);
    let data = xlsx_styled(&styles, &status_rows(), "", &[], &[]);
    let d = read_bytes(data, &marks()).unwrap();
    let b = block(&d, 1);
    let fill = b["cell_marks"][3]["fill"].as_str().unwrap().to_string();
    // Accent 1 (4472C4) lightened by 80% is a pale blue.
    assert_ne!(fill, "4472C4");
    assert_eq!(b["cell_marks"][3]["fill_name"], "light blue", "{fill}");
}

#[test]
fn legacy_notes_and_threaded_comments() {
    let rows = [
        row(1, &[t("A1", "Item", None), t("B1", "Cost", None)]),
        row(2, &[t("A2", "Desk", None), n("B2", "120")]),
        row(3, &[t("A3", "Chair", None), n("B3", "80")]),
    ]
    .concat();
    let notes = format!(
        r#"<comments xmlns="{S}"><authors><author>Ann Lee</author></authors><commentList><comment ref="B2" authorId="0"><text><r><t>Ann Lee:</t></r><r><t xml:space="preserve">
Price is a quote, not final</t></r></text></comment><comment ref="B3" authorId="0"><text><t>[Threaded comment] Your version of Excel allows you to read this threaded comment</t></text></comment></commentList></comments>"#
    );
    let tc = r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"><threadedComment ref="B3" dT="2026-03-02T09:30:00.00" personId="{P1}" id="{T1}"><text>Why so cheap?</text></threadedComment><threadedComment ref="B3" dT="2026-03-02T10:30:00.00" personId="{P2}" id="{T2}" parentId="{T1}"><text>Second hand</text></threadedComment></ThreadedComments>"#.to_string();
    let persons = r#"<personList xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"><person displayName="Bo Ng" id="{P1}"/><person displayName="Cy Ode" id="{P2}"/></personList>"#.to_string();
    let data = xlsx(
        &rows,
        "",
        &[
            rel("c1", "comments", "../comments1.xml"),
            rel(
                "c2",
                "threadedComment",
                "../threadedComments/threadedComment1.xml",
            ),
        ],
        &[
            ("xl/comments1.xml", notes),
            ("xl/threadedComments/threadedComment1.xml", tc),
            ("xl/persons/person.xml", persons),
        ],
    );
    let d = read_bytes(data.clone(), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("| Desk | 120 [^c3] |"), "{m}");
    assert!(
        m.contains("[^c1]: B3 Bo Ng (2026-03-02): Why so cheap?"),
        "{m}"
    );
    assert!(
        m.contains("[^c2]: B3 Cy Ode (2026-03-02): Second hand"),
        "{m}"
    );
    assert!(
        m.contains("[^c3]: B2 Ann Lee: Price is a quote, not final"),
        "{m}"
    );
    let j = json(&d);
    let comments = j["pages"][0]["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0]["cell"], "B3");
    assert_eq!(comments[0]["author"], "Bo Ng");
    assert_eq!(comments[1]["reply_to"], "c1");
    assert_eq!(comments[2]["text"], "Price is a quote, not final");
    // Not asked for: no comments.
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert!(!md(&plain).contains("[^"), "{}", md(&plain));
}

#[test]
fn data_validation_lists() {
    let rows = [
        row(
            1,
            &[
                t("A1", "Name", None),
                t("B1", "Answer", None),
                t("C1", "Pick", None),
                t("F1", "Red", None),
            ],
        ),
        row(
            2,
            &[
                t("A2", "Ann", None),
                t("B2", "x", None),
                t("C2", "y", None),
                t("F2", "Green", None),
            ],
        ),
        row(
            3,
            &[
                t("A3", "Bo", None),
                t("B3", "x", None),
                t("C3", "y", None),
                t("F3", "Blue", None),
            ],
        ),
    ]
    .concat();
    let after = r#"<dataValidations count="3"><dataValidation type="list" allowBlank="1" sqref="B2:B3"><formula1>"Yes,No, Maybe"</formula1></dataValidation><dataValidation type="list" sqref="C2:C3"><formula1>$F$1:$F$3</formula1></dataValidation><dataValidation type="whole" operator="between" sqref="A2"><formula1>1</formula1><formula2>10</formula2></dataValidation></dataValidations>"#;
    let d = read_bytes(xlsx(&rows, after, &[], &[]), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("> Dropdown B2:B3: Yes \\| No \\| Maybe"), "{m}");
    assert!(
        m.contains("> Dropdown C2:C3: Red \\| Green \\| Blue"),
        "{m}"
    );
    let blocks = json(&d)["pages"][0]["blocks"].clone();
    let v: Vec<&serde_json::Value> = blocks
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b.get("validation").is_some())
        .collect();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0]["validation"]["range"], "B2:B3");
    assert_eq!(
        v[0]["validation"]["options"],
        serde_json::json!(["Yes", "No", "Maybe"])
    );
    assert_eq!(
        v[1]["validation"]["options"],
        serde_json::json!(["Red", "Green", "Blue"])
    );
    assert_eq!(v[1]["validation"]["source"], "$F$1:$F$3");
    assert_eq!(v[2]["validation"]["kind"], "whole");
    let plain = read_bytes(xlsx(&rows, after, &[], &[]), &Options::default()).unwrap();
    assert!(!md(&plain).contains("Dropdown"));
}

#[test]
fn conditional_formatting_that_applies_and_rules_that_cannot_be_decided() {
    let rows = [
        row(
            1,
            &[
                t("A1", "Item", None),
                t("B1", "Cost", None),
                t("C1", "Score", None),
            ],
        ),
        row(2, &[t("A2", "Desk", None), n("B2", "120"), n("C2", "1")]),
        row(3, &[t("A3", "Chair", None), n("B3", "80"), n("C3", "5")]),
        row(4, &[t("A4", "Lamp", None), n("B4", "300"), n("C4", "9")]),
    ]
    .concat();
    let after = r#"<conditionalFormatting sqref="B2:B4"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>100</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="A2:A4"><cfRule type="expression" dxfId="0" priority="2"><formula>$C2&gt;8</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="C2:C4"><cfRule type="colorScale" priority="3"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFFF0000"/><color rgb="FF00FF00"/></colorScale></cfRule></conditionalFormatting>"#;
    let d = read_bytes(xlsx(&rows, after, &[], &[]), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("| Desk | 120 [fill:FFC7CE light red] [color:9C0006 red] [rule:cellIs greaterThan 100] | 1 |"), "{m}");
    // Chair costs 80: no rule applies. Lamp matches both rules.
    assert!(m.contains("| Chair | 80 | 5 |"), "{m}");
    assert!(m.contains("| Lamp [fill:FFC7CE"), "{m}");
    assert!(m.contains("[rule:expression $C2\\>8]"), "{m}");
    // The colour scale cannot be applied from cached values: it is listed.
    assert!(
        m.contains("Conditional formatting C2:C4: colorScale"),
        "{m}"
    );
    let blocks = json(&d)["pages"][0]["blocks"].clone();
    let listed = blocks
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["conditional_format"]["range"] == "C2:C4");
    assert!(listed);
}

#[test]
fn excel_hyperlinks_and_picture_alt_text() {
    let rows = [
        row(1, &[t("A1", "Doc", None), t("B1", "Link", None)]),
        row(2, &[t("A2", "Policy", None), t("B2", "open", None)]),
        row(3, &[t("A3", "Back", None), t("B3", "top", None)]),
    ]
    .concat();
    let after = r#"<hyperlinks><hyperlink ref="B2" r:id="h1"/><hyperlink ref="B3" location="Data!A1" display="top"/></hyperlinks><drawing r:id="d1"/>"#;
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="{A}"><xdr:twoCellAnchor><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Picture 1" descr="Site map of the plant"/></xdr:nvPicPr></xdr:pic></xdr:twoCellAnchor></xdr:wsDr>"#
    );
    let data = xlsx(
        &rows,
        after,
        &[
            r#"<Relationship Id="h1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/p" TargetMode="External"/>"#.to_string(),
            rel("d1", "drawing", "../drawings/drawing1.xml"),
        ],
        &[("xl/drawings/drawing1.xml", drawing)],
    );
    let d = read_bytes(data.clone(), &marks()).unwrap();
    let m = md(&d);
    assert!(
        m.contains("| Policy | [open](https://example.com/p) |"),
        "{m}"
    );
    assert!(m.contains("| Back | [top](#Data!A1) |"), "{m}");
    assert!(m.contains("![Site map of the plant]()"), "{m}");
    let b = block(&d, 1);
    assert_eq!(b["cell_marks"][0]["link"], "https://example.com/p");
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert!(!md(&plain).contains("example.com") && !md(&plain).contains("Site map"));
}

#[test]
fn a_hostile_hyperlink_location_cannot_break_out_of_the_link() {
    let rows = [
        row(1, &[t("A1", "Doc", None), t("B1", "Link", None)]),
        row(2, &[t("A2", "Policy", None), t("B2", "open", None)]),
    ]
    .concat();
    let after = r#"<hyperlinks><hyperlink ref="B2" location="x) &lt;img src=x&gt; [y](z \ "/></hyperlinks>"#;
    let d = read_bytes(xlsx(&rows, after, &[], &[]), &marks()).unwrap();
    let m = md(&d);
    assert!(
        m.contains("[open](#x%29%20%3Cimg%20src=x%3E%20%5By%5D%28z%20%5C%20)"),
        "{m}"
    );
    assert!(!m.contains("<img"), "{m}");
}

#[test]
fn many_large_validation_lists_are_bounded() {
    let rows = row(1, &[t("A1", "Name", None), t("B1", "Pick", None)]);
    let dv: String = (0..2000)
        .map(|_| r#"<dataValidation type="list" sqref="B2"><formula1>$A$1:$XFD$1048576</formula1></dataValidation>"#)
        .collect();
    let after = format!("<dataValidations>{dv}</dataValidations>");
    let t0 = std::time::Instant::now();
    read_bytes(xlsx(&rows, &after, &[], &[]), &marks()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        t0.elapsed()
    );
}

#[test]
fn powerpoint_picture_alt_text() {
    let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{p}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{p}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="1" name="T"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:p><a:r><a:t>Results</a:t></a:r></a:p></p:txBody></p:sp><p:pic><p:nvPicPr><p:cNvPr id="4" name="Picture 3" descr="Line chart of monthly revenue"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId5"/></p:blipFill><p:spPr/></p:pic></p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ]);
    let d = read_bytes(data.clone(), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("![Line chart of monthly revenue]()"), "{m}");
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert!(!md(&plain).contains("Line chart"));
}

#[test]
fn powerpoint_link_targets_are_filtered_with_marks() {
    let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let ext = |id: &str, target: &str| {
        format!(
            r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="{target}" TargetMode="External"/>"#
        )
    };
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{p}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&[
                ext("h1", "javascript:alert(1)"),
                ext("h2", "https://example.com/a|b"),
            ]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{p}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="1" name="T"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:p><a:r><a:rPr><a:hlinkClick r:id="h1"/></a:rPr><a:t>bad</a:t></a:r><a:r><a:t> and </a:t></a:r><a:r><a:rPr><a:hlinkClick r:id="h2"/></a:rPr><a:t>good</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ]);
    let m = md(&read_bytes(data, &marks()).unwrap());
    assert!(!m.contains("javascript"), "{m}");
    assert!(m.contains("[good](https://example.com/a%7Cb)"), "{m}");
}

/// Nothing a file says may start a heading or split a table row in the Markdown.
fn assert_sound(m: &str, cols: usize) {
    for line in m.lines() {
        assert!(
            !line.starts_with('#') || line == "## Data",
            "heading injected: {m}"
        );
        if line.starts_with('|') && !line.starts_with("| ---") {
            let unescaped = line.replace("\\|", "");
            assert_eq!(unescaped.matches('|').count(), cols + 1, "{line:?} in {m}");
        }
    }
}

#[test]
fn hostile_excel_marks_text_cannot_break_markdown() {
    let evil = "x | y&#10;&#10;# Injected heading&#10;| z ] [";
    let styles = format!(
        r#"<fonts count="2"><font/><font><color rgb="{evil}"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="{evil}"/></patternFill></fill></fills><cellXfs count="2"><xf/><xf fillId="2" fontId="1"/></cellXfs><dxfs count="1"><dxf><font><color rgb="FF9C0006"/></font></dxf></dxfs>"#
    );
    let rows = [
        row(1, &[t("A1", "Item", None), t("B1", "Cost", None)]),
        row(2, &[t("A2", "Desk", Some(1)), n("B2", "120")]),
    ]
    .concat();
    let after = format!(
        r#"<conditionalFormatting sqref="B2"><cfRule type="containsText" dxfId="0" priority="1" operator="containsText" text="{evil}"><formula>NOT(ISERROR(SEARCH("a",B2)))</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="A2"><cfRule type="cellIs" dxfId="0" priority="2" operator="equal"><formula>"{evil}"</formula></cfRule></conditionalFormatting><dataValidations><dataValidation type="list" sqref="B2"><formula1>"{evil},b"</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="A2" location="a|b&#10;# Injected"/></hyperlinks>"#
    );
    let notes = format!(
        r#"<comments xmlns="{S}"><authors><author>{evil}</author></authors><commentList><comment ref="B2" authorId="0"><text><t>{evil}</t></text></comment></commentList></comments>"#
    );
    let data = xlsx_styled(
        &styles,
        &rows,
        &after,
        &[rel("c1", "comments", "../comments1.xml")],
        &[("xl/comments1.xml", notes)],
    );
    let d = read_bytes(data, &marks()).unwrap();
    let m = md(&d);
    assert_sound(&m, 2);
    assert!(!m.contains("\n\n# "), "{m}");
    for line in m.lines() {
        assert!(!line.starts_with("| z"), "{m}");
    }
}

const XDR_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

fn chart_xml(fmt: &str, f: &str, vals: &[&str]) -> String {
    let pts: String = vals
        .iter()
        .enumerate()
        .map(|(i, v)| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#))
        .collect();
    format!(
        r#"<c:chartSpace xmlns:c="{C_NS}"><c:chart><c:plotArea><c:barChart><c:ser><c:tx><c:v>Sales</c:v></c:tx><c:val><c:numRef><c:f>{f}</c:f><c:numCache>{fmt}<c:ptCount val="{}"/>{pts}</c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
        vals.len()
    )
}

fn sheet_with_charts(frames: usize, chart: String) -> Vec<u8> {
    let rows = row(1, &[t("A1", "x", None)]);
    let gf = r#"<xdr:twoCellAnchor><xdr:graphicFrame><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData><c:chart xmlns:c="CNS" xmlns:r="RNS" r:id="c1"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor>"#
        .replace("CNS", C_NS)
        .replace("RNS", R);
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="{XDR_NS}">{}</xdr:wsDr>"#,
        gf.repeat(frames)
    );
    xlsx(
        &rows,
        r#"<drawing r:id="d1"/>"#,
        &[rel("d1", "drawing", "../drawings/drawing1.xml")],
        &[
            ("xl/drawings/drawing1.xml", drawing),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                rels(&[rel("c1", "chart", "../charts/chart1.xml")]),
            ),
            ("xl/charts/chart1.xml", chart),
        ],
    )
}

#[test]
fn charts_in_sheets_show_values_as_formatted() {
    let fmt = "<c:formatCode>#,##0.00</c:formatCode>";
    let d = read_bytes(
        sheet_with_charts(1, chart_xml(fmt, "Data!$B$2:$B$3", &["21696.94568", "5"])),
        &Options::default(),
    )
    .unwrap();
    let m = md(&d);
    assert!(m.contains("21,696.95") && m.contains("5.00"), "{m}");
    // No format code: General, as Excel shows it (no floating point noise).
    let d = read_bytes(
        sheet_with_charts(
            1,
            chart_xml("", "Data!$B$2:$B$3", &["21696.945680000002", "0.1"]),
        ),
        &Options::default(),
    )
    .unwrap();
    let m = md(&d);
    assert!(
        m.contains("21696.94568 ") || m.contains("21696.94568|"),
        "{m}"
    );
}

#[test]
fn a_chart_drawn_many_times_is_read_once() {
    let data = sheet_with_charts(60_000, chart_xml("", "Data!$B$2", &["1"]));
    let t0 = std::time::Instant::now();
    let d = read_bytes(data, &Options::default()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(md(&d).matches("Sales").count(), 1, "{}", md(&d));
}

#[test]
fn chart_data_labels_format_when_the_cache_says_general() {
    let c = chart_xml(
        "<c:formatCode>General</c:formatCode>",
        "Data!$B$2",
        &["1234.5"],
    )
    .replace(
        "<c:val>",
        r##"<c:dLbls><c:numFmt formatCode="#,##0.00" sourceLinked="0"/></c:dLbls><c:val>"##,
    );
    let m = md(&read_bytes(sheet_with_charts(1, c), &Options::default()).unwrap());
    assert!(m.contains("1,234.50"), "{m}");
}

#[test]
fn hostile_rule_text_stays_text_in_html_tables_and_the_preview() {
    let evil = "&lt;img src=x onerror=alert(1)&gt;&lt;script&gt;alert(2)&lt;/script&gt;";
    let rows = [
        row(1, &[t("A1", "Item", None), t("B1", "Cost", None)]),
        row(2, &[t("A2", "Desk", None), t("B2", evil, None)]),
        row(3, &[t("A3", "Merged", None), t("B3", "", None)]),
    ]
    .concat();
    let after = format!(
        r#"<mergeCells count="1"><mergeCell ref="A3:B3"/></mergeCells><conditionalFormatting sqref="B2"><cfRule type="containsText" dxfId="0" priority="1" operator="containsText" text="{evil}"><formula>NOT(ISERROR(SEARCH("a",B2)))</formula></cfRule></conditionalFormatting>"#
    );
    let d = read_bytes(xlsx(&rows, &after, &[], &[]), &marks()).unwrap();
    // The merged cell makes this an HTML table in the Markdown.
    let m = md(&d);
    assert!(m.contains("<table"), "{m}");
    assert!(m.contains("[rule:containsText"), "{m}");
    assert!(!m.contains("<img"), "{m}");
    assert!(!m.contains("<script"), "{m}");
    assert!(m.contains("&lt;img src=x onerror=alert(1)&gt;"), "{m}");
    let (html, _) = d.to_html("t", 1 << 20);
    assert!(!html.contains("<img"), "{html}");
    assert!(!html.contains("<script>alert"), "{html}");
}

#[test]
fn many_rules_over_many_cells_stay_bounded() {
    let mut rows = String::new();
    for r in 1..=20_000 {
        let cells: Vec<String> = ["A", "B", "C", "D", "E"]
            .iter()
            .map(|c| n(&format!("{c}{r}"), &r.to_string()))
            .collect();
        rows.push_str(&row(r, &cells));
    }
    let mut after = String::new();
    for p in 1..=2000 {
        after.push_str(&format!(
            r#"<conditionalFormatting sqref="A1:E20000"><cfRule type="cellIs" dxfId="0" priority="{p}" operator="greaterThan"><formula>{p}</formula></cfRule></conditionalFormatting>"#
        ));
    }
    let start = std::time::Instant::now();
    let d = read_bytes(xlsx(&rows, &after, &[], &[]), &marks()).unwrap();
    let m = md(&d);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
    assert!(
        m.contains("not applied: too much work"),
        "skipped rules are named"
    );
}

/// A workbook with a "Data" sheet whose dropdown column has the validation `dv`, a "Lists" sheet with
/// `list_rows` (column A) and optional defined names.
fn dropdown_book(dv: &str, list_rows: &[&str], names: &str, lists_name: &str) -> Vec<u8> {
    let data_rows = [
        row(1, &[t("A1", "Task", None), t("B1", "Status", None)]),
        row(2, &[t("A2", "Pay", None), t("B2", "Open", None)]),
    ]
    .concat();
    let lists: String = list_rows
        .iter()
        .enumerate()
        .map(|(i, v)| row(i + 1, &[t(&format!("A{}", i + 1), v, None)]))
        .collect();
    let after = format!(
        r#"<dataValidations count="1"><dataValidation type="list" sqref="B2:B9"><formula1>{dv}</formula1></dataValidation></dataValidations>"#
    );
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Data" r:id="r1"/><sheet name="{lists_name}" state="hidden" r:id="r2"/></sheets>{names}</workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                rel("r1", "worksheet", "worksheets/sheet1.xml"),
                rel("r2", "worksheet", "worksheets/sheet2.xml"),
            ]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData>{data_rows}</sheetData>{after}</worksheet>"#
            ),
        ),
        (
            "xl/worksheets/sheet2.xml",
            format!(r#"<worksheet xmlns="{S}"><sheetData>{lists}</sheetData></worksheet>"#),
        ),
    ])
}

fn validation(d: &fetlar::Document) -> serde_json::Value {
    json(d)["pages"][0]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|b| b.get("validation").cloned())
        .expect("a validation block")
}

#[test]
fn dropdown_other_sheet_expanded() {
    let d = read_bytes(
        dropdown_book(
            "Lists!$A$1:$A$3",
            &["Open", "Closed", "On hold"],
            "",
            "Lists",
        ),
        &marks(),
    )
    .unwrap();
    let v = validation(&d);
    assert_eq!(
        v["options"],
        serde_json::json!(["Open", "Closed", "On hold"])
    );
    assert_eq!(v["source"], "Lists!$A$1:$A$3");
    assert!(v.get("more").is_none());
    let m = md(&d);
    assert!(
        m.contains("Dropdown B2:B9: Open \\| Closed \\| On hold"),
        "{m}"
    );
    // A quoted sheet name works too.
    let q = read_bytes(
        dropdown_book("'My Lists'!$A$1:$A$2", &["Yes", "No"], "", "My Lists"),
        &marks(),
    )
    .unwrap();
    assert_eq!(validation(&q)["options"], serde_json::json!(["Yes", "No"]));
    // Without marks nothing is read or shown.
    let plain = read_bytes(
        dropdown_book(
            "Lists!$A$1:$A$3",
            &["Open", "Closed", "On hold"],
            "",
            "Lists",
        ),
        &Options::default(),
    )
    .unwrap();
    assert!(!md(&plain).contains("Dropdown"));
}

#[test]
fn dropdown_defined_name() {
    let names = r#"<definedNames><definedName name="Statuses">Lists!$A$1:$A$3</definedName></definedNames>"#;
    let d = read_bytes(
        dropdown_book("Statuses", &["Open", "Closed", "On hold"], names, "Lists"),
        &marks(),
    )
    .unwrap();
    let v = validation(&d);
    assert_eq!(
        v["options"],
        serde_json::json!(["Open", "Closed", "On hold"])
    );
    assert_eq!(v["source"], "Statuses");
}

#[test]
fn dropdown_capped_at_100() {
    let items: Vec<String> = (1..=150).map(|i| format!("Item {i}")).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let d = read_bytes(
        dropdown_book("Lists!$A$1:$A$150", &refs, "", "Lists"),
        &marks(),
    )
    .unwrap();
    let v = validation(&d);
    assert_eq!(v["options"].as_array().unwrap().len(), 100);
    assert_eq!(v["options"][0], "Item 1");
    assert_eq!(v["more"], 50);
    let m = md(&d);
    assert!(m.contains("Item 100 … (+50)"), "{m}");
    assert!(!m.contains("Item 101"), "{m}");
}

#[test]
fn dropdown_other_workbook_kept() {
    let d = read_bytes(
        dropdown_book(
            "[1]Lists!A1:A3",
            &["Open", "Closed", "On hold"],
            "",
            "Lists",
        ),
        &marks(),
    )
    .unwrap();
    let v = validation(&d);
    assert!(v.get("options").is_none(), "{v}");
    assert_eq!(v["source"], "[1]Lists!A1:A3");
    let m = md(&d);
    assert!(m.contains("Dropdown B2:B9: from "), "{m}");
}

#[test]
fn dropdown_range_scan_respects_cell_budget() {
    let items: Vec<String> = (1..=100).map(|i| format!("Item {i}")).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let mut o = marks();
    o.limits.max_cells = 30;
    let d = read_bytes(dropdown_book("Lists!$A$1:$A$100", &refs, "", "Lists"), &o).unwrap();
    let v = validation(&d);
    assert!(v["options"].as_array().unwrap().len() <= 30, "{v}");
    assert!(
        d.warnings.iter().any(|w| w.contains("dropdown")),
        "{:?}",
        d.warnings
    );
}

#[test]
fn many_sheets_share_one_list_cap() {
    // 40 sheets each with a dropdown on its own range of one list sheet: the cap is per workbook.
    let mut sheets = String::new();
    let mut wb_rels = vec![rel("l", "worksheet", "worksheets/lists.xml")];
    let mut parts: Vec<(String, String)> = Vec::new();
    for i in 1..=40 {
        sheets.push_str(&format!(r#"<sheet name="S{i}" r:id="s{i}"/>"#));
        wb_rels.push(rel(
            &format!("s{i}"),
            "worksheet",
            &format!("worksheets/s{i}.xml"),
        ));
        let rows = [
            row(1, &[t("A1", "Task", None), t("B1", "Status", None)]),
            row(2, &[t("A2", "Pay", None), t("B2", "Open", None)]),
        ]
        .concat();
        parts.push((
            format!("xl/worksheets/s{i}.xml"),
            format!(
                r#"<worksheet xmlns="{S}"><sheetData>{rows}</sheetData><dataValidations count="1"><dataValidation type="list" sqref="B2"><formula1>Lists!$A${i}:$A${i}</formula1></dataValidation></dataValidations></worksheet>"#
            ),
        ));
    }
    let lists: String = (1..=40)
        .map(|i| row(i, &[t(&format!("A{i}"), &format!("v{i}"), None)]))
        .collect();
    let mut all: Vec<(&str, String)> = vec![
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{sheets}<sheet name="Lists" state="hidden" r:id="l"/></sheets></workbook>"#
            ),
        ),
        ("xl/_rels/workbook.xml.rels", rels(&wb_rels)),
        (
            "xl/worksheets/lists.xml",
            format!(r#"<worksheet xmlns="{S}"><sheetData>{lists}</sheetData></worksheet>"#),
        ),
    ];
    for (n, c) in &parts {
        all.push((n.as_str(), c.clone()));
    }
    let d = read_bytes(package(&all), &marks()).unwrap();
    let j = json(&d);
    let with_options = j["pages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["blocks"].as_array().unwrap().iter())
        .filter(|b| {
            b.get("validation")
                .is_some_and(|v| v.get("options").is_some())
        })
        .count();
    assert_eq!(with_options, 32);
}
