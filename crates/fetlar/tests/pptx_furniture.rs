//! PowerPoint page furniture: the footers, dates and slide numbers a slide shows are read by default;
//! `slide_numbers = false` leaves out the numbers and dates, never the footers. A slide shows only its own
//! footer, date and number placeholders: the layout's and master's are templates for new slides, and the
//! header and footer settings (`<p:hf>`) do not put them on a slide.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fetlar::{read_bytes, Options};
use std::io::Write;
use zip::write::SimpleFileOptions;

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn rels(items: &[(&str, &str, &str)]) -> String {
    let body: String = items
        .iter()
        .map(|(id, typ, target)| {
            format!(
                r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}"/>"#
            )
        })
        .collect();
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#
    )
}

/// A placeholder shape of `typ` holding the paragraph XML `para` (empty: a placeholder without text).
fn ph(typ: &str, para: &str) -> String {
    let body = if para.is_empty() {
        String::new()
    } else {
        format!("<p:txBody>{para}</p:txBody>")
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="{typ}"/><p:cNvSpPr/><p:nvPr><p:ph type="{typ}" idx="1{typ}"/></p:nvPr></p:nvSpPr>{body}</p:sp>"#
    )
}

fn run(t: &str) -> String {
    format!("<a:p><a:r><a:t>{t}</a:t></a:r></a:p>")
}

fn field(typ: &str, t: Option<&str>) -> String {
    let t = t.map(|t| format!("<a:t>{t}</a:t>")).unwrap_or_default();
    format!(r#"<a:p><a:fld id="{{1}}" type="{typ}">{t}</a:fld></a:p>"#)
}

/// One slide ("Body words" plus `slide_shapes`), a layout (`layout_shapes`, `layout_hf`) and a master
/// (`master_shapes`, `master_hf`); the deck starts numbering at 7.
fn deck(
    slide_shapes: &str,
    layout_shapes: &str,
    layout_hf: &str,
    master_shapes: &str,
    master_hf: &str,
) -> Vec<u8> {
    let ns = format!(r#"xmlns:p="{P}" xmlns:a="{A}""#);
    let parts: Vec<(&str, String)> = vec![
        (
            "_rels/.rels",
            rels(&[("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}" firstSlideNum="7"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Body words</a:t></a:r></a:p></p:txBody></p:sp>{slide_shapes}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&[("l1", "slideLayout", "../slideLayouts/slideLayout1.xml")]),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            format!(
                r#"<p:sldLayout {ns}><p:cSld><p:spTree>{layout_shapes}</p:spTree></p:cSld>{layout_hf}</p:sldLayout>"#
            ),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            rels(&[("m1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml",
            format!(
                r#"<p:sldMaster {ns}><p:cSld><p:spTree>{master_shapes}</p:spTree></p:cSld>{master_hf}</p:sldMaster>"#
            ),
        ),
    ];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#)
            .unwrap();
        for (name, body) in &parts {
            z.start_file(*name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

fn md(data: Vec<u8>, slide_numbers: Option<bool>) -> String {
    let mut o = Options::default();
    if let Some(s) = slide_numbers {
        o.slide_numbers = s;
    }
    read_bytes(data, &o)
        .unwrap()
        .to_markdown(&Default::default())
}

fn master_footer() -> String {
    ph("ftr", &run("Master footer"))
}

#[test]
fn slide_numbers_are_on_by_default() {
    // The field shows the slide's number (the deck starts at 7), not the text it stores.
    let own = ph("sldNum", &field("slidenum", Some("417")));
    let d = || deck(&own, "", "", "", "");
    let on = md(d(), None);
    assert!(on.contains('7') && !on.contains("417"), "{on}");
    assert!(!md(d(), Some(false)).contains('7'));
}

#[test]
fn dates_follow_the_furniture_switch() {
    let shapes = format!(
        "{}{}",
        ph("dt", &field("datetime1", Some("12/03/2011"))),
        ph("ftr", &run("Foot"))
    );
    let on = md(deck(&shapes, "", "", "", ""), None);
    assert!(on.contains("12/03/2011") && on.contains("Foot"), "{on}");
    let off = md(deck(&shapes, "", "", "", ""), Some(false));
    assert!(!off.contains("12/03/2011") && off.contains("Foot"), "{off}");
}

#[test]
fn layout_and_master_placeholders_are_not_shown_on_slides() {
    let master = format!(
        "{}{}{}",
        ph("sldNum", &field("slidenum", Some("‹#›"))),
        ph("dt", &field("datetime1", Some("4 Dec 2026"))),
        master_footer()
    );
    let layout = ph("ftr", &run("Layout footer"));
    for hf in ["<p:hf/>", r#"<p:hf ftr="0"/>"#, ""] {
        let out = md(deck("", &layout, hf, &master, hf), None);
        for w in ["Master footer", "Layout footer", "4 Dec 2026", "7", "‹"] {
            assert!(!out.contains(w), "{w} with {hf:?}: {out}");
        }
        assert!(out.contains("Body words"), "{out}");
    }
}

#[test]
fn own_slide_number_shows_the_number_not_the_field_code() {
    let own = ph("sldNum", &field("slidenum", Some("‹#›")));
    let out = md(deck(&own, "", "", "", ""), None);
    assert!(out.contains('7') && !out.contains('‹'), "{out}");
}

#[test]
fn own_footer_is_kept_without_slide_numbers() {
    let out = md(deck(&ph("ftr", &run("Foot")), "", "", "", ""), Some(false));
    assert!(out.contains("Foot"), "{out}");
}

#[test]
fn hf_without_placeholders_is_harmless() {
    let with = md(deck("", "", "", "", "<p:hf/>"), None);
    let without = md(deck("", "", "", "", ""), None);
    assert_eq!(with, without);
    assert!(with.contains("Body words"), "{with}");
}

/// `slides` slides sharing one layout and a master that holds `filler` extra shapes.
fn big_deck(slides: usize, filler: usize) -> Vec<u8> {
    let ns = format!(r#"xmlns:p="{P}" xmlns:a="{A}""#);
    let ids: String = (1..=slides)
        .map(|i| format!(r#"<p:sldId id="{}" r:id="r{i}"/>"#, 255 + i))
        .collect();
    let pres_rels: Vec<(String, String)> = (1..=slides)
        .map(|i| (format!("r{i}"), format!("slides/slide{i}.xml")))
        .collect();
    let pres_rels = rels(
        &pres_rels
            .iter()
            .map(|(id, t)| (id.as_str(), "slide", t.as_str()))
            .collect::<Vec<_>>(),
    );
    let shapes: String = (0..filler)
        .map(|i| format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{i}" name="s"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr></p:sp>"#))
        .collect();
    let mut parts: Vec<(String, String)> = vec![
        (
            "_rels/.rels".into(),
            rels(&[("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml".into(),
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"#
            ),
        ),
        ("ppt/_rels/presentation.xml.rels".into(), pres_rels),
        (
            "ppt/slideLayouts/slideLayout1.xml".into(),
            format!(r#"<p:sldLayout {ns}><p:cSld><p:spTree/></p:cSld></p:sldLayout>"#),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
            rels(&[("m1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml".into(),
            format!(
                r#"<p:sldMaster {ns}><p:cSld><p:spTree>{shapes}<p:sp><p:nvSpPr><p:cNvPr id="1" name="t"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:txBody><a:p><a:r><a:t>Deck page </a:t></a:r>{}</a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sldMaster>"#,
                r#"<a:fld id="{1}" type="slidenum"><a:t>‹#›</a:t></a:fld>"#
            ),
        ),
    ];
    for i in 1..=slides {
        parts.push((
            format!("ppt/slides/slide{i}.xml"),
            format!(r#"<p:sld {ns}><p:cSld><p:spTree/></p:cSld></p:sld>"#),
        ));
        parts.push((
            format!("ppt/slides/_rels/slide{i}.xml.rels"),
            rels(&[("l1", "slideLayout", "../slideLayouts/slideLayout1.xml")]),
        ));
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#)
            .unwrap();
        for (name, body) in &parts {
            z.start_file(name.as_str(), o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn a_shared_master_is_read_once_not_per_slide() {
    // 1000 slides (the limit) over one ~2.6 MB master: reading the master per slide costs minutes, once costs little.
    let data = big_deck(1000, 20_000);
    let t = std::time::Instant::now();
    let out = md(data, None);
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(out.matches("Deck page ").count(), 1000);
    // A loose bound: it catches per-slide re-reading, not a slow build machine.
    assert!(secs < 60.0, "{secs} s");
}
