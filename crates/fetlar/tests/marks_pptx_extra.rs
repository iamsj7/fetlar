//! PowerPoint `--marks` extras: animation order, media clips, colour-map override and colour modifiers.
//! Fixtures are built here (all content fictional).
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

/// One-slide deck: `body` goes in the shape tree, `tail` after `p:cSld` (timing, colour-map override).
fn deck(body: &str, tail: &str, slide_rels: &[String], parts: &[(&str, String)]) -> Vec<u8> {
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
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("s1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="0" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{body}</p:spTree></p:cSld>{tail}</p:sld>"#
            ),
        ),
        ("ppt/slides/_rels/slide1.xml.rels", rels(slide_rels)),
    ];
    all.extend(parts.iter().map(|(n, b)| (*n, b.clone())));
    package(&all)
}

fn shape(id: &str, name: &str, y: i64, text: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="100" y="{y}"/><a:ext cx="500" cy="500"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn effect(node: &str, spid: &str, para: Option<usize>) -> String {
    let tgt = match para {
        Some(p) => format!(r#"<p:txEl><p:pRg st="{p}" end="{p}"/></p:txEl>"#),
        None => String::new(),
    };
    format!(
        r#"<p:par><p:cTn id="5" presetID="1" presetClass="entr" nodeType="{node}"><p:childTnLst><p:set><p:cBhvr><p:cTn id="6"/><p:tgtEl><p:spTgt spid="{spid}">{tgt}</p:spTgt></p:tgtEl></p:cBhvr></p:set></p:childTnLst></p:cTn></p:par>"#
    )
}

fn timing(effects: &str) -> String {
    format!(
        r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq><p:cTn id="2" nodeType="mainSeq"><p:childTnLst>{effects}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#
    )
}

#[test]
fn animation_order_in_marks_only() {
    let body = format!(
        "{}{}",
        shape("2", "Title 1", 0, "Roadmap"),
        shape("3", "Box 2", 1000, "Phase [one]")
    );
    let t = timing(&format!(
        "{}{}{}",
        effect("clickEffect", "3", None),
        effect("withEffect", "2", None),
        effect("afterEffect", "9", None)
    ));
    let bytes = deck(&body, &t, &[], &[]);
    let m = md(&read_bytes(bytes.clone(), &marks()).unwrap());
    assert!(
        m.contains(
            "> Animation order: 1. “Phase \\[one\\]”; 2. “Roadmap” (with previous); 3. shape 9 (after previous)"
        ),
        "{m}"
    );
    let j = json(&read_bytes(bytes.clone(), &marks()).unwrap());
    let blocks = j["pages"][0]["blocks"].as_array().unwrap();
    let a = blocks
        .iter()
        .find(|b| b.get("animation").is_some())
        .unwrap();
    assert_eq!(a["animation"][0]["order"], 1);
    assert_eq!(a["animation"][0]["shape"], "Box 2");
    assert_eq!(a["animation"][1]["trigger"], "with previous");
    let plain = md(&read_bytes(bytes, &Options::default()).unwrap());
    assert!(!plain.contains("Animation"), "{plain}");
}

#[test]
fn animation_by_paragraph_and_cap() {
    let body = shape("2", "Body", 0, "One");
    let t = timing(&effect("clickEffect", "2", Some(1)));
    let m = md(&read_bytes(deck(&body, &t, &[], &[]), &marks()).unwrap());
    assert!(m.contains("1. “One” (paragraph 2)"), "{m}");
    let many: String = (0..2000)
        .map(|_| effect("clickEffect", "2", None))
        .collect();
    let j = json(&read_bytes(deck(&body, &timing(&many), &[], &[]), &marks()).unwrap());
    let blocks = j["pages"][0]["blocks"].as_array().unwrap();
    let a = blocks
        .iter()
        .find(|b| b.get("animation").is_some())
        .unwrap();
    assert_eq!(a["animation"].as_array().unwrap().len(), 500);
}

fn pic(id: &str, descr: &str, media: &str, poster: bool) -> String {
    let blip = if poster {
        r#"<a:blip r:embed="img1"/>"#
    } else {
        ""
    };
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Clip" descr="{descr}"/><p:cNvPicPr/><p:nvPr>{media}</p:nvPr></p:nvPicPr><p:blipFill>{blip}</p:blipFill><p:spPr/></p:pic>"#
    )
}

#[test]
fn embedded_video_and_linked_audio() {
    let body = format!(
        "{}{}",
        pic(
            "4",
            "Demo of [login]",
            r#"<a:videoFile r:link="v1"/>"#,
            true
        ),
        pic("5", "", r#"<a:audioFile r:link="a1"/>"#, false)
    );
    let ext = r#"<Relationship Id="a1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio" Target="https://example.test/theme.mp3" TargetMode="External"/>"#;
    let slide_rels = vec![
        rel("v1", "video", "../media/demo.mp4"),
        rel("img1", "image", "../media/poster.png"),
        ext.to_string(),
    ];
    let bytes = deck(&body, "", &slide_rels, &[]);
    let m = md(&read_bytes(bytes.clone(), &marks()).unwrap());
    assert!(
        m.contains("> Video (embedded): demo.mp4, poster poster.png, alt “Demo of \\[login\\]”"),
        "{m}"
    );
    assert!(
        m.contains("> Audio (linked): https://example.test/theme.mp3"),
        "{m}"
    );
    let j = json(&read_bytes(bytes.clone(), &marks()).unwrap());
    let blocks = j["pages"][0]["blocks"].as_array().unwrap();
    let v = blocks.iter().find(|b| b.get("media").is_some()).unwrap();
    assert_eq!(v["media"]["kind"], "video");
    assert_eq!(v["media"]["linked"], false);
    assert_eq!(v["media"]["poster"], "poster.png");
    let plain = md(&read_bytes(bytes, &Options::default()).unwrap());
    assert!(
        !plain.contains("Video") && !plain.contains("Audio"),
        "{plain}"
    );
}
