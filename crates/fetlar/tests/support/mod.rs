//! Fixture builders shared by the marks tests: small Office packages written from XML in the test.
#![allow(dead_code, clippy::unwrap_used)]

use fetlar::{Document, Options, RenderOptions};
use serde_json::Value;
use std::io::Write;
use zip::write::SimpleFileOptions;

pub const CT: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#;
pub const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

pub fn rel(id: &str, typ: &str, target: &str) -> String {
    format!(
        r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}"/>"#
    )
}

pub fn rels(items: &[String]) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
        items.concat()
    )
}

pub fn package(parts: &[(&str, String)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(CT.as_bytes()).unwrap();
        for (name, body) in parts {
            z.start_file(*name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

/// A Word file: the body, and optionally a comments part.
pub fn docx_with(body: &str, comments: Option<&str>) -> Vec<u8> {
    let mut parts = vec![
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:w14="{W14}" xmlns:m="{M}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#
            ),
        ),
    ];
    if let Some(c) = comments {
        parts.push((
            "word/_rels/document.xml.rels",
            rels(&[rel("c1", "comments", "comments.xml")]),
        ));
        parts.push((
            "word/comments.xml",
            format!(r#"<w:comments xmlns:w="{W}">{c}</w:comments>"#),
        ));
    }
    package(&parts)
}

pub fn docx(body: &str) -> Vec<u8> {
    docx_with(body, None)
}

pub fn marks() -> Options {
    Options {
        marks: true,
        ..Options::default()
    }
}

pub fn md(doc: &Document) -> String {
    doc.to_markdown(&RenderOptions::default())
}

pub fn json(doc: &Document) -> Value {
    serde_json::from_str(&doc.to_json(false)).unwrap()
}

/// Block `i` of the first page, as JSON.
pub fn block(doc: &Document, i: usize) -> Value {
    json(doc)["pages"][0]["blocks"][i].clone()
}

/// A PowerPoint file with one slide per entry; each entry is the inside of the slide's `p:spTree`.
/// The slide is 12192000 x 6858000 EMU (16:9). Namespaces `p`, `a` and `r` are declared.
pub fn pptx(slides: &[&str]) -> Vec<u8> {
    const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let ids: String = (1..=slides.len())
        .map(|i| format!(r#"<p:sldId id="{}" r:id="s{i}"/>"#, 255 + i))
        .collect();
    let prels: Vec<String> = (1..=slides.len())
        .map(|i| rel(&format!("s{i}"), "slide", &format!("slides/slide{i}.xml")))
        .collect();
    let mut parts: Vec<(String, String)> = vec![
        (
            "_rels/.rels".into(),
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml".into(),
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#
            ),
        ),
        ("ppt/_rels/presentation.xml.rels".into(), rels(&prels)),
    ];
    for (i, body) in slides.iter().enumerate() {
        parts.push((
            format!("ppt/slides/slide{}.xml", i + 1),
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="0" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{body}</p:spTree></p:cSld></p:sld>"#
            ),
        ));
    }
    let refs: Vec<(&str, String)> = parts.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    package(&refs)
}

/// The parts of a zip: name and (uncompressed) bytes.
pub fn entries(zip_bytes: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut m = std::collections::BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        m.insert(f.name().unwrap().to_string(), b);
    }
    m
}

/// One part of a zip as text.
pub fn part(zip_bytes: &[u8], name: &str) -> String {
    String::from_utf8(entries(zip_bytes).remove(name).unwrap()).unwrap()
}

/// Asserts that every zip entry except those in `touched` is byte-identical in `a` and `b`, and that the
/// two files hold the same entries (apart from `touched`, which may be new in `b`).
pub fn same_entries_except(a: &[u8], b: &[u8], touched: &[&str]) {
    let (ea, eb) = (entries(a), entries(b));
    for (name, bytes) in &ea {
        if touched.contains(&name.as_str()) {
            continue;
        }
        assert_eq!(
            eb.get(name),
            Some(bytes),
            "part {name} changed but is not in the touched list {touched:?}"
        );
    }
    for name in eb.keys() {
        assert!(
            ea.contains_key(name) || touched.contains(&name.as_str()),
            "new part {name} is not in the touched list {touched:?}"
        );
    }
}
