//! PowerPoint page furniture: the footers, dates and slide numbers a slide shows are read by default,
//! following the deck's header and footer settings (`<p:hf>`); `slide_numbers = false` leaves out the
//! numbers and dates, never the footers.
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
    let own = ph("sldNum", &field("slidenum", Some("417")));
    let d = || deck(&own, "", "", "", "");
    assert!(md(d(), None).contains("417"), "{}", md(d(), None));
    assert!(!md(d(), Some(false)).contains("417"));
}

#[test]
fn master_footer_shows_when_header_footer_settings_say_so() {
    let on = md(deck("", "", "", &master_footer(), "<p:hf/>"), None);
    assert!(on.contains("Master footer"), "{on}");
    let off = md(
        deck("", "", "", &master_footer(), r#"<p:hf ftr="0"/>"#),
        None,
    );
    assert!(!off.contains("Master footer"), "{off}");
    let none = md(deck("", "", "", &master_footer(), ""), None);
    assert!(!none.contains("Master footer"), "{none}");
}

#[test]
fn master_footer_is_kept_without_slide_numbers() {
    let out = md(deck("", "", "", &master_footer(), "<p:hf/>"), Some(false));
    assert!(out.contains("Master footer"), "{out}");
}

#[test]
fn layout_hf_overrides_master_hf() {
    let out = md(
        deck("", "", r#"<p:hf ftr="0"/>"#, &master_footer(), "<p:hf/>"),
        None,
    );
    assert!(!out.contains("Master footer"), "{out}");
}

#[test]
fn slide_own_footer_wins_even_when_empty() {
    let out = md(
        deck(&ph("ftr", ""), "", "", &master_footer(), "<p:hf/>"),
        None,
    );
    assert!(!out.contains("Master footer"), "{out}");
}

#[test]
fn layout_footer_comes_before_master_footer() {
    let out = md(
        deck(
            "",
            &ph("ftr", &run("Layout footer")),
            "",
            &master_footer(),
            "<p:hf/>",
        ),
        None,
    );
    assert!(
        out.contains("Layout footer") && !out.contains("Master footer"),
        "{out}"
    );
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
fn master_date_and_number_show_in_order_after_the_footer() {
    let master = format!(
        "{}{}{}",
        ph("sldNum", &field("slidenum", Some("‹#›"))),
        ph("dt", &field("datetime1", Some("4 Dec 2026"))),
        master_footer()
    );
    let out = md(deck("", "", "", &master, "<p:hf/>"), None);
    let (f, d, n) = (
        out.find("Master footer").expect(&out),
        out.find("4 Dec 2026").expect(&out),
        out.find('7').expect(&out),
    );
    assert!(f < d && d < n, "{out}");
    assert!(!out.contains('‹'), "{out}");
}

#[test]
fn inherited_date_without_text_prints_nothing() {
    let master = ph("dt", &field("datetime1", None));
    let with = md(deck("", "", "", &master, "<p:hf/>"), None);
    let without = md(deck("", "", "", "", "<p:hf/>"), None);
    assert_eq!(with, without);
    assert!(!with.contains('‹'), "{with}");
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
                r#"<p:sldMaster {ns}><p:cSld><p:spTree>{shapes}{}</p:spTree></p:cSld><p:hf/></p:sldMaster>"#,
                ph("ftr", &run("Master footer"))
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
    assert_eq!(out.matches("Master footer").count(), 1000);
    // A loose bound: it catches per-slide re-reading, not a slow build machine.
    assert!(secs < 15.0, "{secs} s");
}
