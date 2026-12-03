//! `Options::marks` on PowerPoint files: comments, colours, highlights, fills. Fixtures are built here
//! (all content fictional).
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

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const P188: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
const AC: &str = "http://schemas.microsoft.com/office/drawing/2013/main/command";
const P15: &str = "http://schemas.microsoft.com/office/powerpoint/2012/main";

/// One-slide deck. `slide_rels` are extra relationships of the slide, `pres_rels` of the presentation, and
/// `parts` extra parts.
fn deck(
    body: &str,
    slide_rels: &[String],
    pres_rels: &[String],
    parts: &[(&str, String)],
) -> Vec<u8> {
    let mut prels = vec![rel("s1", "slide", "slides/slide1.xml")];
    prels.extend(pres_rels.iter().cloned());
    let mut all: Vec<(&str, String)> = vec![
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="s1"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#
            ),
        ),
        ("ppt/_rels/presentation.xml.rels", rels(&prels)),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="0" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{body}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
        ("ppt/slides/_rels/slide1.xml.rels", rels(slide_rels)),
    ];
    all.extend(parts.iter().map(|(n, b)| (*n, b.clone())));
    package(&all)
}

fn shape(id: &str, name: &str, sp_pr: &str, y: i64, paras: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="100" y="{y}"/><a:ext cx="500" cy="500"/></a:xfrm>{sp_pr}</p:spPr><p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>"#
    )
}

fn para(runs: &str) -> String {
    format!("<a:p>{runs}</a:p>")
}

fn run(rpr: &str, t: &str) -> String {
    format!(r#"<a:r><a:rPr lang="en-US" {rpr}</a:rPr><a:t>{t}</a:t></a:r>"#)
}

fn slide_md(bytes: Vec<u8>, o: &Options) -> String {
    md(&read_bytes(bytes, o).unwrap())
}

#[test]
fn legacy_comment_with_author() {
    let body = shape("2", "Budget box", "", 0, &para(&run(">", "Total 1,200")));
    let authors = format!(
        r#"<p:cmAuthorLst xmlns:p="{P}"><p:cmAuthor id="0" name="Ann Lee" initials="AL" lastIdx="1" clrIdx="0"/></p:cmAuthorLst>"#
    );
    let comments = format!(
        r#"<p:cmLst xmlns:p="{P}"><p:cm authorId="0" dt="2026-03-02T09:30:00.000" idx="1"><p:pos x="10" y="20"/><p:text>Check this [figure]</p:text></p:cm></p:cmLst>"#
    );
    let bytes = deck(
        &body,
        &[rel("c1", "comments", "../comments/comment1.xml")],
        &[rel("ca", "commentAuthors", "commentAuthors.xml")],
        &[
            ("ppt/commentAuthors.xml", authors),
            ("ppt/comments/comment1.xml", comments),
        ],
    );
    let m = slide_md(bytes.clone(), &marks());
    assert!(m.contains("Total 1,200"), "{m}");
    assert!(
        m.contains("[^c1]: Ann Lee (2026-03-02): Check this \\[figure\\]"),
        "{m}"
    );
    let j = json(&read_bytes(bytes.clone(), &marks()).unwrap());
    let c = &j["pages"][0]["comments"][0];
    assert_eq!(c["id"], "c1");
    assert_eq!(c["author"], "Ann Lee");
    assert_eq!(c["text"], "Check this [figure]");
    // Without marks nothing changes.
    let plain = slide_md(bytes, &Options::default());
    assert_eq!(plain, "Total 1,200");
}

#[test]
fn modern_comment_thread() {
    let body = shape("4", "Plan box", "", 0, &para(&run(">", "Launch in May")));
    let authors = format!(
        r#"<p188:authorLst xmlns:p188="{P188}"><p188:author id="{{A1}}" name="Bo Kim" initials="BK" userId="bo" providerId="None"/><p188:author id="{{A2}}" name="Cy Ray" initials="CR" userId="cy" providerId="None"/></p188:authorLst>"#
    );
    let comments = format!(
        r#"<p188:cmLst xmlns:p188="{P188}" xmlns:a="{A}" xmlns:ac="{AC}"><p188:cm id="{{C1}}" authorId="{{A1}}" created="2026-04-01T08:00:00.000"><ac:deMkLst><ac:docMk/><ac:sldMk cId="1" sldId="256"/><ac:spMk id="4" creationId="{{X}}"/></ac:deMkLst><p188:replyLst><p188:reply id="{{R1}}" authorId="{{A2}}" created="2026-04-02T08:00:00.000"><p188:txBody><a:bodyPr/><a:p><a:r><a:t>Agreed *really*</a:t></a:r></a:p></p188:txBody></p188:reply></p188:replyLst><p188:txBody><a:bodyPr/><a:p><a:r><a:t>Is May realistic?</a:t></a:r></a:p></p188:txBody></p188:cm></p188:cmLst>"#
    );
    let bytes = deck(
        &body,
        &[rel("c1", "comments", "../comments/modernComment_100_1.xml")],
        &[rel("au", "authors", "authors.xml")],
        &[
            ("ppt/authors.xml", authors),
            ("ppt/comments/modernComment_100_1.xml", comments),
        ],
    );
    let d = read_bytes(bytes, &marks()).unwrap();
    let m = md(&d);
    assert!(
        m.contains("[^c1]: Bo Kim (2026-04-01): Is May realistic? (on: “Plan box”)"),
        "{m}"
    );
    assert!(
        m.contains("[^c2]: Cy Ray (2026-04-02): Agreed \\*really\\*"),
        "{m}"
    );
    // The shape's text carries the reference.
    assert!(m.contains("Launch in May[^c1]"), "{m}");
    let j = json(&d);
    let c = j["pages"][0]["comments"].as_array().unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(c[0]["anchor"], "Plan box");
    assert!(c[0].get("reply_to").is_none() || c[0]["reply_to"].is_null());
    assert_eq!(c[1]["reply_to"], "c1");
}

#[test]
fn duplicate_shape_ids_never_anchor() {
    let a = shape("5", "First", "", 0, &para(&run(">", "One")));
    let b = shape("5", "Second", "", 1_000_000, &para(&run(">", "Two")));
    let authors = format!(
        r#"<p188:authorLst xmlns:p188="{P188}"><p188:author id="{{A1}}" name="Bo" initials="B" userId="b" providerId="None"/></p188:authorLst>"#
    );
    let comments = format!(
        r#"<p188:cmLst xmlns:p188="{P188}" xmlns:a="{A}" xmlns:ac="{AC}"><p188:cm id="{{C1}}" authorId="{{A1}}"><ac:deMkLst><ac:spMk id="5"/></ac:deMkLst><p188:txBody><a:bodyPr/><a:p><a:r><a:t>Which one?</a:t></a:r></a:p></p188:txBody></p188:cm></p188:cmLst>"#
    );
    let bytes = deck(
        &format!("{a}{b}"),
        &[rel("c1", "comments", "../comments/modernComment_1.xml")],
        &[rel("au", "authors", "authors.xml")],
        &[
            ("ppt/authors.xml", authors),
            ("ppt/comments/modernComment_1.xml", comments),
        ],
    );
    let d = read_bytes(bytes, &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("[^c1]: Bo: Which one?"), "{m}");
    assert!(!m.contains("(on:"), "{m}");
    assert!(!m.contains("One[^c1]") && !m.contains("Two[^c1]"), "{m}");
}

#[test]
fn legacy_reply_points_to_its_parent() {
    let body = shape("2", "Box", "", 0, &para(&run(">", "Text")));
    let authors = format!(
        r#"<p:cmAuthorLst xmlns:p="{P}"><p:cmAuthor id="0" name="Ann" initials="A" lastIdx="2" clrIdx="0"/></p:cmAuthorLst>"#
    );
    let comments = format!(
        r#"<p:cmLst xmlns:p="{P}" xmlns:p15="{P15}"><p:cm authorId="0" dt="2026-03-02T09:30:00.000" idx="1"><p:pos x="1" y="1"/><p:text>Question</p:text></p:cm><p:cm authorId="0" dt="2026-03-03T09:30:00.000" idx="2"><p:pos x="1" y="1"/><p:text>Answer</p:text><p:extLst><p:ext uri="{{C676402C-5697-4E1C-873F-D02D1690AC5C}}"><p15:threadingInfo timeZoneBias="0"><p15:parentCm authorId="0" idx="1"/></p15:threadingInfo></p:ext></p:extLst></p:cm></p:cmLst>"#
    );
    let bytes = deck(
        &body,
        &[rel("c1", "comments", "../comments/comment1.xml")],
        &[rel("ca", "commentAuthors", "commentAuthors.xml")],
        &[
            ("ppt/commentAuthors.xml", authors),
            ("ppt/comments/comment1.xml", comments),
        ],
    );
    let j = json(&read_bytes(bytes, &marks()).unwrap());
    let c = j["pages"][0]["comments"].as_array().unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(c[1]["reply_to"], "c1");
}

#[test]
fn run_colour_and_highlight() {
    let runs = format!(
        "{}{}{}",
        run(
            r#"b="0"><a:highlight><a:srgbClr val="FFFF00"/></a:highlight>"#,
            "lit "
        ),
        run(
            r#"b="1"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#,
            "red bold "
        ),
        run(r#">"#, "plain")
    );
    let body = shape("2", "Box", "", 0, &para(&runs));
    let m = slide_md(deck(&body, &[], &[], &[]), &marks());
    assert_eq!(
        m,
        "<mark data-color=\"yellow\">lit</mark> <span data-text-color=\"FF0000 red\">**red bold**</span> plain"
    );
    let plain = slide_md(deck(&body, &[], &[], &[]), &Options::default());
    assert_eq!(plain, "lit red bold plain");
    let j = json(&read_bytes(deck(&body, &[], &[], &[]), &marks()).unwrap());
    let mk = &j["pages"][0]["blocks"][0]["marks"];
    assert_eq!(mk[0]["highlight"], "yellow");
    assert_eq!(mk[1]["color"], "FF0000");
    assert_eq!(mk[1]["bold"], true);
}

#[test]
fn theme_colour_is_resolved() {
    let runs = run(
        r#"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill>"#,
        "themed",
    );
    let body = shape("2", "Box", "", 0, &para(&runs));
    let theme = format!(
        r#"<a:theme xmlns:a="{A}"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="1F2937"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2><a:accent1><a:srgbClr val="00B050"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#
    );
    let master = format!(
        r#"<p:sldMaster xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree/></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1"/></p:sldMaster>"#
    );
    let layout = format!(
        r#"<p:sldLayout xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree/></p:cSld></p:sldLayout>"#
    );
    let bytes = deck(
        &body,
        &[rel("l1", "slideLayout", "../slideLayouts/slideLayout1.xml")],
        &[],
        &[
            ("ppt/slideLayouts/slideLayout1.xml", layout),
            (
                "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
                rels(&[rel("m1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
            ),
            ("ppt/slideMasters/slideMaster1.xml", master),
            (
                "ppt/slideMasters/_rels/slideMaster1.xml.rels",
                rels(&[rel("t1", "theme", "../theme/theme1.xml")]),
            ),
            ("ppt/theme/theme1.xml", theme),
        ],
    );
    let m = slide_md(bytes, &marks());
    assert!(m.contains("data-text-color=\"00B050 green\""), "{m}");
}

#[test]
fn shape_fill_marked() {
    let body = shape(
        "2",
        "Status",
        r#"<a:solidFill><a:srgbClr val="C00000"/></a:solidFill>"#,
        0,
        &para(&run(">", "Blocked")),
    );
    let m = slide_md(deck(&body, &[], &[], &[]), &marks());
    assert_eq!(m, "<mark data-fill=\"C00000 red\">Blocked</mark>");
    let plain = slide_md(deck(&body, &[], &[], &[]), &Options::default());
    assert_eq!(plain, "Blocked");
}

#[test]
fn no_marks_unchanged() {
    // The same file with and without marks parts: output is the same without `marks`.
    let runs = run(
        r#"b="1"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#,
        "Hello",
    );
    let body = shape(
        "2",
        "Box",
        r#"<a:solidFill><a:srgbClr val="C00000"/></a:solidFill>"#,
        0,
        &para(&runs),
    );
    let m = slide_md(deck(&body, &[], &[], &[]), &Options::default());
    assert_eq!(m, "Hello");
}

#[test]
fn hostile_comment_flood_is_capped() {
    let body = shape("2", "Box", "", 0, &para(&run(">", "Text")));
    let one =
        r#"<p:cm authorId="0" dt="x" idx="{i}"><p:pos x="1" y="1"/><p:text>c</p:text></p:cm>"#;
    let many: String = (0..5000)
        .map(|i| one.replace("{i}", &i.to_string()))
        .collect();
    let comments = format!(r#"<p:cmLst xmlns:p="{P}">{many}</p:cmLst>"#);
    let bytes = deck(
        &body,
        &[rel("c1", "comments", "../comments/comment1.xml")],
        &[],
        &[("ppt/comments/comment1.xml", comments)],
    );
    let j = json(&read_bytes(bytes, &marks()).unwrap());
    let n = j["pages"][0]["comments"].as_array().unwrap().len();
    assert!(n > 0 && n <= 1000, "{n}");
}
