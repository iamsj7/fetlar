//! Old (VML) text boxes and header watermarks in Word files. Fixtures are built here (all content fictional).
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

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;

/// A Word file with `body` in the document and `header` as its header part.
fn docx_with_header(body: &str, header: &str) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[rel("h1", "header", "header1.xml")]),
        ),
        (
            "word/header1.xml",
            format!(r#"<w:hdr {NS}>{header}</w:hdr>"#),
        ),
    ])
}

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

fn para(t: &str) -> String {
    format!(r#"<w:p><w:r><w:t>{t}</w:t></w:r></w:p>"#)
}

const VML_WATERMARK: &str = r##"<w:p><w:r><w:rPr><w:noProof/></w:rPr><w:pict><v:shapetype id="_x0000_t136" coordsize="21600,21600" o:spt="136" path="m@7,l@8,m@5,21600l@6,21600e"/><v:shape id="PowerPlusWaterMarkObject357476642" o:spid="_x0000_s2049" type="#_x0000_t136" style="position:absolute;width:412pt;height:247pt;rotation:315" o:allowincell="f" fillcolor="silver" stroked="f"><v:fill opacity=".5"/><v:textpath style="font-family:&quot;Calibri&quot;;font-size:1pt" string="CONFIDENTIAL"/></v:shape></w:pict></w:r></w:p>""##;

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

#[test]
fn watermark_text_with_marks() {
    let data = docx_with_header(&para("Body text."), VML_WATERMARK);
    let d = read_bytes(data.clone(), &marks()).unwrap();
    let m = md(&d);
    assert_eq!(count(&m, "CONFIDENTIAL"), 1, "{m}");
    assert!(m.contains("[watermark: CONFIDENTIAL]"), "{m}");
    let j = json(&d)["pages"][0]["blocks"].clone();
    let w = j
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b.get("watermark").is_some())
        .unwrap();
    assert_eq!(w["type"], "header");
    assert_eq!(w["watermark"]["text"], "CONFIDENTIAL");
    assert_eq!(w["watermark"]["picture"], false);
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert!(!md(&plain).contains("CONFIDENTIAL"));
    assert!(md(&plain).contains("Body text."));
}

#[test]
fn watermark_once_per_section() {
    // Two headers (first page, default) with the same watermark give one annotation.
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document {NS}><w:body>{}</w:body></w:document>"#,
                para("Hi")
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[
                rel("h1", "header", "header1.xml"),
                rel("h2", "header", "header2.xml"),
            ]),
        ),
        (
            "word/header1.xml",
            format!(r#"<w:hdr {NS}>{VML_WATERMARK}</w:hdr>"#),
        ),
        (
            "word/header2.xml",
            format!(r#"<w:hdr {NS}>{VML_WATERMARK}</w:hdr>"#),
        ),
    ]);
    let d = read_bytes(data, &marks()).unwrap();
    assert_eq!(count(&md(&d), "CONFIDENTIAL"), 1);
}

#[test]
fn picture_watermark_alt() {
    let header = r##"<w:p><w:r><w:pict><v:shape id="WordPictureWatermark1" o:spid="_x0000_s2050" type="#_x0000_t75" alt="Draft stamp" style="position:absolute;width:300pt;height:200pt"><v:imagedata r:id="rId9" o:title="stamp"/></v:shape></w:pict></w:r></w:p>""##;
    let data = docx_with_header(&para("Body text."), header);
    let d = read_bytes(data.clone(), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("[watermark: Draft stamp]"), "{m}");
    let j = json(&d)["pages"][0]["blocks"].clone();
    let w = j
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b.get("watermark").is_some())
        .unwrap();
    assert_eq!(w["watermark"]["picture"], true);
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert!(!md(&plain).contains("Draft stamp"));
}

#[test]
fn drawingml_wordart_watermark_text_once() {
    let header = r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:docPr id="1" name="PowerPlusWaterMarkObject1"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="textPlain"/></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>SECRET</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r></w:p>"#;
    let data = docx_with_header(&para("Body text."), header);
    let d = read_bytes(data, &marks()).unwrap();
    let m = md(&d);
    assert_eq!(count(&m, "SECRET"), 1, "{m}");
    assert!(m.contains("[watermark: SECRET]"), "{m}");
}

#[test]
fn vml_only_textbox_read() {
    let body = r##"<w:p><w:r><w:pict><v:shape id="Text Box 1" type="#_x0000_t202"><v:textbox><w:txbxContent><w:p><w:r><w:t>Boxed words</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>""##;
    let d = read_bytes(doc(body), &Options::default()).unwrap();
    let m = md(&d);
    assert_eq!(count(&m, "Boxed words"), 1, "{m}");
}

#[test]
fn altcontent_textbox_once() {
    let body = r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Same words</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Same words</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#;
    for o in [Options::default(), marks()] {
        let d = read_bytes(doc(body), &o).unwrap();
        let m = md(&d);
        assert_eq!(count(&m, "Same words"), 1, "{m}");
    }
}

#[test]
fn nested_anchors_watermark_scan_is_linear() {
    // An anchor inside a text box inside an anchor ... 400 deep, each a WordArt watermark with words.
    let depth = 400;
    let mut x = String::from("<w:p><w:r><w:t>deep</w:t></w:r></w:p>");
    for i in 0..depth {
        x = format!(
            r#"<w:p><w:r><w:drawing><wp:anchor><wp:docPr id="{i}" name="PowerPlusWaterMarkObject{i}"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="textPlain"/></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>W{i}</w:t></w:r></w:p>{x}</w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>"#
        );
    }
    let data = docx_with_header(&para("Body text."), &x);
    let t0 = std::time::Instant::now();
    let d = read_bytes(data, &marks()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t0.elapsed()
    );
    let n = json(&d)["pages"][0]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b.get("watermark").is_some())
        .count();
    assert!(n > 0 && n <= 16, "{n}");
}

#[test]
fn many_flagged_empty_anchors_are_capped() {
    // Thousands of watermark-named anchors with no words: each still counts towards the cap.
    let one = r#"<w:p><w:r><w:drawing><wp:anchor><wp:docPr id="1" name="PowerPlusWaterMarkObject1"/></wp:anchor></w:drawing></w:r></w:p>"#;
    let header = one.repeat(20_000);
    let data = docx_with_header(&para("Body text."), &header);
    let t0 = std::time::Instant::now();
    let d = read_bytes(data, &marks()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t0.elapsed()
    );
    assert!(!md(&d).contains("watermark"));
}

#[test]
fn wordart_watermark_skips_hidden_runs() {
    // Word does not show a run with w:vanish, so it is not part of the watermark (unless --hidden).
    let header = r#"<w:p><w:r><w:drawing><wp:anchor><wp:docPr id="1" name="PowerPlusWaterMarkObject1"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="textPlain"/></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>DRAFT</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>PLANTED</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>"#;
    let data = docx_with_header(&para("Body text."), header);
    let m = md(&read_bytes(data.clone(), &marks()).unwrap());
    assert!(m.contains("[watermark: DRAFT]"), "{m}");
    assert!(!m.contains("PLANTED"), "{m}");
    let all = Options {
        hidden: true,
        ..marks()
    };
    let m = md(&read_bytes(data, &all).unwrap());
    assert!(m.contains("[watermark: DRAFTPLANTED]"), "{m}");
}
