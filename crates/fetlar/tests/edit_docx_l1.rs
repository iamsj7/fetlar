//! Edit in place: Word text-box fallbacks, property-change and move markup, macro warning input.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, Edit, EditOptions};
use support::*;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

fn doc(body: &str) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#),
        ),
    ])
}

fn opts(track: bool) -> EditOptions {
    EditOptions {
        track,
        date: Some("2026-12-03T10:00:00Z".into()),
        ..EditOptions::default()
    }
}

fn replace(find: &str, with: &str) -> Edit {
    Edit::Replace {
        find: find.into(),
        with: with.into(),
        expect: None,
        slide: None,
        notes: false,
    }
}

const BOX: &str = r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Pay in 30 days</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Pay in 30 days</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#;

#[test]
fn fallback_copy_of_a_text_box_is_edited_too() {
    for track in [true, false] {
        let d = doc(BOX);
        let (out, rep) = edit(&d, None, &[replace("30 days", "60 days")], &opts(track)).unwrap();
        // The count is of the real text box, not of its second copy.
        assert_eq!(rep.applied[0].count, 1, "{:?}", rep.applied);
        let xml = part(&out, "word/document.xml");
        roxmltree::Document::parse(&xml).unwrap();
        let choice = xml.split("<mc:Fallback>").next().unwrap();
        let fallback = xml.split("<mc:Fallback>").nth(1).unwrap();
        for copy in [choice, fallback] {
            assert!(copy.contains("60 days"), "{copy}");
            assert_eq!(copy.contains("<w:del "), track, "{copy}");
        }
        if !track {
            assert!(!xml.contains("30 days"), "{xml}");
        }
    }
}

const AU: &str = r#"w:id="__ID__" w:author="A" w:date="2026-01-01T00:00:00Z""#;

fn au(id: u32) -> String {
    AU.replace("__ID__", &id.to_string())
}

fn resolve(body: &str, accept: bool) -> String {
    let e = if accept {
        Edit::AcceptChanges
    } else {
        Edit::RejectChanges
    };
    let (out, _) = edit(&doc(body), None, &[e], &opts(true)).unwrap();
    let xml = part(&out, "word/document.xml");
    roxmltree::Document::parse(&xml).unwrap();
    xml
}

fn none_of(xml: &str, bad: &[&str]) {
    for b in bad {
        assert!(!xml.contains(b), "{b} left in {xml}");
    }
}

#[test]
fn run_and_paragraph_property_changes() {
    let body = format!(
        r#"<w:p><w:pPr><w:jc w:val="center"/><w:pPrChange {}><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:rPr><w:b/><w:rPrChange {}><w:rPr><w:i/></w:rPr></w:rPrChange></w:rPr><w:t>X</w:t></w:r></w:p>"#,
        au(1),
        au(2)
    );
    let acc = resolve(&body, true);
    none_of(&acc, &["pPrChange", "rPrChange"]);
    assert!(acc.contains(r#"<w:jc w:val="center"/>"#) && acc.contains("<w:b/>"));
    let rej = resolve(&body, false);
    none_of(&rej, &["pPrChange", "rPrChange", "center", "<w:b/>"]);
    assert!(
        rej.contains(r#"<w:jc w:val="left"/>"#) && rej.contains("<w:i/>"),
        "{rej}"
    );
}

#[test]
fn section_property_change() {
    let body = format!(
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="12240"/><w:sectPrChange {0}><w:sectPr><w:pgSz w:w="11906"/></w:sectPr></w:sectPrChange></w:sectPr></w:pPr><w:r><w:t>A</w:t></w:r></w:p><w:sectPr><w:pgSz w:orient="landscape"/><w:sectPrChange {1}><w:sectPr><w:pgSz w:orient="portrait"/></w:sectPr></w:sectPrChange></w:sectPr>"#,
        au(1),
        au(2)
    );
    let acc = resolve(&body, true);
    none_of(&acc, &["sectPrChange"]);
    assert!(
        acc.contains(r#"w:w="12240""#) && acc.contains("landscape"),
        "{acc}"
    );
    let rej = resolve(&body, false);
    none_of(&rej, &["sectPrChange", "12240", "landscape"]);
    assert!(
        rej.contains(r#"w:w="11906""#) && rej.contains("portrait"),
        "{rej}"
    );
}

#[test]
fn table_property_changes() {
    let body = format!(
        r#"<w:tbl><w:tblPr><w:jc w:val="center"/><w:tblPrChange {0}><w:tblPr><w:jc w:val="left"/></w:tblPr></w:tblPrChange></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:tblGridChange {1}><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid></w:tblGridChange></w:tblGrid><w:tr><w:trPr><w:cantSplit/><w:trPrChange {2}><w:trPr/></w:trPrChange></w:trPr><w:tc><w:tcPr><w:tcW w:w="2000"/><w:tcPrChange {3}><w:tcPr><w:tcW w:w="3000"/></w:tcPr></w:tcPrChange></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        au(1),
        au(2),
        au(3),
        au(4)
    );
    let acc = resolve(&body, true);
    none_of(
        &acc,
        &["tblPrChange", "tblGridChange", "trPrChange", "tcPrChange"],
    );
    assert!(
        acc.contains("center") && acc.contains(r#"w:w="2000""#) && acc.contains("cantSplit"),
        "{acc}"
    );
    let rej = resolve(&body, false);
    none_of(
        &rej,
        &[
            "tblPrChange",
            "tblGridChange",
            "trPrChange",
            "tcPrChange",
            "center",
            "cantSplit",
            "2000",
        ],
    );
    assert!(
        rej.contains(r#"w:val="left""#) && rej.contains(r#"w:w="3000""#),
        "{rej}"
    );
}

#[test]
fn numbering_change() {
    // A paragraph whose numbering was added while tracking, and one whose numbering label changed.
    let body = format!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/><w:numberingChange {0} w:original="%1."/><w:ins {1}/></w:numPr></w:pPr><w:r><w:t>One</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/><w:numberingChange {2} w:original="1)"/></w:numPr></w:pPr><w:r><w:t>Two</w:t></w:r></w:p>"#,
        au(1),
        au(2),
        au(3)
    );
    let acc = resolve(&body, true);
    none_of(&acc, &["numberingChange", "<w:ins"]);
    assert!(
        acc.contains(r#"w:numId w:val="3""#) && acc.contains(r#"w:numId w:val="4""#),
        "{acc}"
    );
    let rej = resolve(&body, false);
    none_of(&rej, &["numberingChange", "<w:ins"]);
    // Inserted numbering goes away; the text stays.
    assert!(!rej.contains(r#"w:numId w:val="3""#), "{rej}");
    assert!(rej.contains("One") && rej.contains("Two"));
}

#[test]
fn move_range_markers() {
    let body = format!(
        r#"<w:p><w:moveFromRangeStart w:id="1" w:name="m1" w:author="A" w:date="2026-01-01T00:00:00Z"/><w:moveFrom {0}><w:r><w:delText>gone</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="1"/></w:p><w:p><w:moveToRangeStart w:id="2" w:name="m1" w:author="A" w:date="2026-01-01T00:00:00Z"/><w:moveTo {1}><w:r><w:t>came</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="2"/></w:p>"#,
        au(5),
        au(6)
    );
    for accept in [true, false] {
        let xml = resolve(&body, accept);
        none_of(
            &xml,
            &["RangeStart", "RangeEnd", "moveFrom", "moveTo", "delText"],
        );
        let (kept, lost) = if accept {
            ("came", "gone")
        } else {
            ("gone", "came")
        };
        assert!(xml.contains(kept) && !xml.contains(lost), "{xml}");
    }
}

#[test]
fn cell_insert_and_delete() {
    let cell = |t: &str, mark: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="1000"/>{mark}</w:tcPr><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>"#
        )
    };
    let body = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr>{}{}{}</w:tr></w:tbl>"#,
        cell("Plain", ""),
        cell("Added", &format!("<w:cellIns {}/>", au(1))),
        cell("Removed", &format!("<w:cellDel {}/>", au(2)))
    );
    let acc = resolve(&body, true);
    none_of(&acc, &["cellIns", "cellDel", "Removed"]);
    assert!(acc.contains("Plain") && acc.contains("Added"), "{acc}");
    let rej = resolve(&body, false);
    none_of(&rej, &["cellIns", "cellDel", "Added"]);
    assert!(rej.contains("Plain") && rej.contains("Removed"), "{rej}");
}
