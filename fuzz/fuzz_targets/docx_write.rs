//! The DOCX writer: whatever text and settings it is given, it either refuses with an error or writes a
//! file Fetlar's reader opens, and the file keeps its structural invariants: relationship ids are unique in
//! each part's relationships and every id a part uses is declared, fields are balanced, no note is
//! referenced twice, bookmark names are unique.
#![no_main]

use arbitrary::Arbitrary;
use fetlar::write::docx::{
    CellFormat, DocxOptions, DocxWriter, Field, HeaderFooterRefs, Image, Inline, InlinePicture,
    Link, ParaFormat, RowFormat, RunFormat, SectionProps, TableFormat,
};
use libfuzzer_sys::fuzz_target;
use std::collections::HashSet;
use std::io::Read;

#[derive(Arbitrary, Debug)]
enum Kind {
    Header,
    Footer,
    Footnote,
    Endnote,
    Comment,
}

#[derive(Arbitrary, Debug)]
struct Part<'a> {
    kind: Kind,
    /// Index into the url pool; a part with a link and/or a picture, a field, a bookmark.
    link: Option<u8>,
    picture: bool,
    field: bool,
    bookmark: Option<&'a str>,
    text: &'a str,
    /// Put the part's mark in the body this many times (a second time must be refused).
    refs: u8,
}

#[derive(Arbitrary, Debug)]
struct Input<'a> {
    texts: Vec<&'a str>,
    link: &'a str,
    bookmark: &'a str,
    style: &'a str,
    bold: bool,
    rtl: bool,
    size: f32,
    columns: u8,
    spans: Vec<u8>,
    parts: Vec<Part<'a>>,
    safe: bool,
}

const URLS: [&str; 4] = [
    "https://example.com/a",
    "https://example.com/b",
    "mailto:a@example.com",
    "https://example.com/c",
];

fn png() -> Vec<u8> {
    [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat()
}

fn read_part(z: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str) -> Option<String> {
    let mut s = String::new();
    z.by_name(name).ok()?.read_to_string(&mut s).ok()?;
    Some(s)
}

/// The values of `attr="..."` in an XML text.
fn values<'a>(xml: &'a str, attr: &str) -> Vec<&'a str> {
    let key = format!("{attr}=\"");
    xml.split(key.as_str())
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .collect()
}

fn check_package(bytes: Vec<u8>) {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let names: Vec<String> = z
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect();
    for name in names.iter().filter(|n| {
        n.ends_with(".xml")
            && n.starts_with("word/")
            && !n.contains("styles")
            && !n.contains("settings")
            && !n.contains("numbering")
    }) {
        let Some(xml) = read_part(&mut z, name) else {
            continue;
        };
        // Fields are balanced.
        let begin = xml.matches("fldCharType=\"begin\"").count();
        let sep = xml.matches("fldCharType=\"separate\"").count();
        let end = xml.matches("fldCharType=\"end\"").count();
        assert!(
            begin == end && sep <= begin,
            "{name}: fields {begin}/{sep}/{end}"
        );
        // Relationship ids are unique and declared.
        let rels_name = format!("word/_rels/{}.rels", name.trim_start_matches("word/"));
        let rels = read_part(&mut z, &rels_name).unwrap_or_default();
        let declared = values(&rels, "Id");
        let set: HashSet<&&str> = declared.iter().collect();
        assert_eq!(
            set.len(),
            declared.len(),
            "{rels_name}: duplicate ids {declared:?}"
        );
        for id in values(&xml, "r:id")
            .into_iter()
            .chain(values(&xml, "r:embed"))
        {
            assert!(
                declared.contains(&id),
                "{name}: {id} is not declared in {rels_name}"
            );
        }
        // Each note and comment is referenced at most once; bookmark names are unique.
        if name == "word/document.xml" {
            for tag in [
                "footnoteReference",
                "endnoteReference",
                "commentReference",
                "commentRangeStart",
            ] {
                let ids = values(&xml, &format!("<w:{tag} w:id"));
                let set: HashSet<&&str> = ids.iter().collect();
                assert_eq!(set.len(), ids.len(), "{tag} used twice");
            }
        }
    }
    // Bookmark names are unique across the document's parts.
    let mut all = Vec::new();
    for name in names
        .iter()
        .filter(|n| n.ends_with(".xml") && n.starts_with("word/"))
    {
        if let Some(xml) = read_part(&mut z, name) {
            for chunk in xml.split("<w:bookmarkStart ").skip(1) {
                if let Some(n) = chunk
                    .split("w:name=\"")
                    .nth(1)
                    .and_then(|s| s.split('"').next())
                {
                    all.push(n.to_lowercase());
                }
            }
        }
    }
    all.retain(|n| !n.is_empty());
    all.sort();
    let before = all.len();
    all.dedup();
    assert_eq!(before, all.len(), "duplicate bookmark names");
}

fuzz_target!(|i: Input| {
    let opts = if i.safe {
        DocxOptions::safe()
    } else {
        DocxOptions::default()
    };
    let Ok(mut w) = DocxWriter::new(Vec::new(), opts.compression(1)) else {
        return;
    };
    let run = RunFormat::new().bold(i.bold).rtl(i.rtl).size(i.size);
    let para = ParaFormat::new().style(i.style).bidi(i.rtl);
    let Ok(img) = Image::from_bytes(png()) else {
        return;
    };
    let pic = InlinePicture::new(img).width(fetlar::write::docx::Length::inches(0.2));

    // Headers, footers, notes and comments with links, pictures, fields and bookmarks.
    let (mut headers, mut footers) = (Vec::new(), Vec::new());
    let mut marks: Vec<(char, fetlar::write::docx::NoteId)> = Vec::new();
    let mut comments = Vec::new();
    for p in i.parts.iter().take(12) {
        let url = p.link.map(|n| URLS[usize::from(n) % URLS.len()]);
        let build = |w: &mut DocxWriter<Vec<u8>>| -> fetlar::Result<()> {
            let mut parts = vec![Inline::Text(p.text, RunFormat::new())];
            if let Some(u) = url {
                parts.push(Inline::LinkStart(Link::external(u)));
                parts.push(Inline::Text("link", RunFormat::new()));
                parts.push(Inline::LinkEnd);
            }
            if p.picture {
                parts.push(Inline::Picture(&pic, RunFormat::new()));
            }
            if p.field {
                parts.push(Inline::Field(Field::page(), RunFormat::new()));
            }
            if let Some(b) = p.bookmark {
                parts.insert(0, Inline::BookmarkStart(b));
                parts.push(Inline::BookmarkEnd(b));
            }
            w.paragraph(&ParaFormat::new(), &parts)
        };
        match p.kind {
            Kind::Header => {
                if let Ok(id) = w.define_header(build) {
                    headers.push(id);
                }
            }
            Kind::Footer => {
                if let Ok(id) = w.define_footer(build) {
                    footers.push(id);
                }
            }
            Kind::Footnote => {
                if let Ok(id) = w.footnote(build) {
                    marks.push(('f', id));
                }
            }
            Kind::Endnote => {
                if let Ok(id) = w.endnote(build) {
                    marks.push(('e', id));
                }
            }
            Kind::Comment => {
                if let Ok(id) = w.comment("A", "A", None, build) {
                    comments.push(id);
                }
            }
        }
    }
    let mut section = SectionProps::new();
    let mut refs = HeaderFooterRefs::new();
    if let Some(h) = headers.first() {
        refs = refs.default_page(*h);
        if let Some(e) = headers.get(1) {
            refs = refs.even_pages(*e);
        }
        section = section.headers(refs);
    }
    if let Some(f) = footers.first() {
        section = section.footers(HeaderFooterRefs::new().default_page(*f));
    }
    let _ = w.set_section(section);
    // Marks in the body: each at most `refs` times (the writer must refuse a repeat).
    for ((_, id), p) in marks.iter().zip(
        i.parts
            .iter()
            .filter(|p| matches!(p.kind, Kind::Footnote | Kind::Endnote)),
    ) {
        let mut parts = Vec::new();
        for _ in 0..=(p.refs % 3) {
            parts.push(Inline::Note(*id, RunFormat::new()));
        }
        let _ = w.paragraph(&ParaFormat::new(), &parts);
    }
    for c in &comments {
        let _ = w.paragraph(
            &ParaFormat::new(),
            &[
                Inline::CommentStart(*c),
                Inline::Text("c", RunFormat::new()),
                Inline::CommentEnd(*c),
                Inline::CommentStart(*c),
            ],
        );
    }

    for t in &i.texts {
        let _ = w.paragraph(
            &para,
            &[
                Inline::BookmarkStart(i.bookmark),
                Inline::LinkStart(Link::external(i.link)),
                Inline::Text(t, run.clone()),
                Inline::LinkEnd,
                Inline::BookmarkEnd(i.bookmark),
            ],
        );
    }
    if w.begin_table(&TableFormat::with_columns(usize::from(i.columns % 8) + 1))
        .is_ok()
    {
        if w.begin_row(&RowFormat::new()).is_ok() {
            for (n, s) in i.spans.iter().enumerate() {
                if w.begin_cell(&CellFormat::new().span(u16::from(*s % 4) + 1))
                    .is_err()
                {
                    continue;
                }
                let _ = w.text_paragraph(&ParaFormat::new(), i.texts.get(n).unwrap_or(&""), &run);
                let _ = w.end_cell();
            }
            let _ = w.end_row();
        }
        let _ = w.end_table();
    }
    // A writer that was misused may refuse to finish; one that finishes must give a readable file.
    if let Ok(bytes) = w.finish() {
        fetlar::read_bytes(bytes.clone(), &fetlar::Options::default())
            .expect("the writer's output must be readable");
        check_package(bytes);
    }
});
