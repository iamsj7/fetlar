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
