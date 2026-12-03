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

fn coloured(clr: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Box"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="en-US"><a:solidFill>{clr}</a:solidFill></a:rPr><a:t>Word</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn colour_of(clr: &str) -> String {
    let m = md(&read_bytes(deck(&coloured(clr), "", &[], &[]), &marks()).unwrap());
    let key = "data-text-color=\"";
    let at = m.find(key).unwrap_or_else(|| panic!("no colour in {m}")) + key.len();
    m[at..at + 6].to_string()
}

#[test]
fn colour_modifiers_known_results() {
    // tint 80 %: 80 % of black and 20 % white (0.2 in linear light), mixed in linear light.
    assert_eq!(
        colour_of(r#"<a:srgbClr val="000000"><a:tint val="80000"/></a:srgbClr>"#),
        "7C7C7C"
    );
    // shade 25 % of white: a quarter of the light left.
    assert_eq!(
        colour_of(r#"<a:srgbClr val="FFFFFF"><a:shade val="25000"/></a:srgbClr>"#),
        "898989"
    );
    // satMod halves the saturation of red (HSL 0, 1, 0.5).
    assert_eq!(
        colour_of(r#"<a:srgbClr val="FF0000"><a:satMod val="50000"/></a:srgbClr>"#),
        "BF4040"
    );
    assert_eq!(
        colour_of(r#"<a:srgbClr val="FF0000"><a:satOff val="-50000"/></a:srgbClr>"#),
        "BF4040"
    );
    // alpha does not change the colour.
    assert_eq!(
        colour_of(r#"<a:srgbClr val="00B050"><a:alpha val="40000"/></a:srgbClr>"#),
        "00B050"
    );
    // modifiers apply in file order: lumMod then lumOff.
    assert_eq!(
        colour_of(
            r#"<a:srgbClr val="FF0000"><a:lumMod val="50000"/><a:lumOff val="50000"/></a:srgbClr>"#
        ),
        "FF8080"
    );
    // complement and inverse.
    assert_eq!(
        colour_of(r#"<a:srgbClr val="FF0000"><a:comp/></a:srgbClr>"#),
        "00FFFF"
    );
    assert_eq!(
        colour_of(r#"<a:srgbClr val="FF0000"><a:inv/></a:srgbClr>"#),
        "00FFFF"
    );
}

#[test]
fn slide_colour_map_override_is_applied() {
    let theme = format!(
        r#"<a:theme xmlns:a="{A}"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="1F2937"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2></a:clrScheme></a:themeElements></a:theme>"#
    );
    let master = format!(
        r#"<p:sldMaster xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree/></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2"/></p:sldMaster>"#
    );
    let layout = format!(
        r#"<p:sldLayout xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree/></p:cSld></p:sldLayout>"#
    );
    let parts = [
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
    ];
    let slide_rels = [rel("l1", "slideLayout", "../slideLayouts/slideLayout1.xml")];
    let body = coloured(r#"<a:schemeClr val="tx2"/>"#);
    // Master map: tx2 is dk2.
    let plain = md(&read_bytes(deck(&body, "", &slide_rels, &parts), &marks()).unwrap());
    assert!(plain.contains("data-text-color=\"1F2937"), "{plain}");
    // The slide maps tx2 to lt2.
    let ovr = r#"<p:clrMapOvr><a:overrideClrMapping bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/></p:clrMapOvr>"#;
    let m = md(&read_bytes(deck(&body, ovr, &slide_rels, &parts), &marks()).unwrap());
    assert!(m.contains("data-text-color=\"EEEEEE"), "{m}");
    // masterClrMapping keeps the master's map.
    let keep = r#"<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"#;
    let m = md(&read_bytes(deck(&body, keep, &slide_rels, &parts), &marks()).unwrap());
    assert!(m.contains("data-text-color=\"1F2937"), "{m}");
}

#[test]
fn nested_timing_scan_is_linear() {
    // Thousands of nested entrance effects with no target, the target only at the very bottom.
    let depth = 900;
    let open = r#"<p:cTn id="1" presetClass="entr" nodeType="clickEffect"><p:childTnLst>"#;
    let close = "</p:childTnLst></p:cTn>";
    let inner = r#"<p:spTgt spid="2"/>"#;
    let t = format!(
        "<p:timing><p:tnLst><p:par>{}</p:par></p:tnLst></p:timing>",
        format!("{}{inner}{}", open.repeat(depth), close.repeat(depth)).repeat(40)
    );
    let body = shape("2", "Body", 0, "One");
    let start = std::time::Instant::now();
    let j = json(&read_bytes(deck(&body, &t, &[], &[]), &marks()).unwrap());
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let blocks = j["pages"][0]["blocks"].as_array().unwrap();
    let a = blocks
        .iter()
        .find(|b| b.get("animation").is_some())
        .unwrap();
    assert!(a["animation"].as_array().unwrap().len() <= 500);
}

#[test]
fn many_shapes_names_bounded() {
    // Many shapes with the same id and a long text each: the text is read for the first one only, and
    // never in full.
    let long = "word ".repeat(2_000);
    let one = shape("2", "Dup", 0, &long);
    let body = one.repeat(300);
    let t = timing(&effect("clickEffect", "2", None));
    let start = std::time::Instant::now();
    let m = md(&read_bytes(deck(&body, &t, &[], &[]), &marks()).unwrap());
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let line = m.lines().find(|l| l.contains("Animation order")).unwrap();
    assert!(line.chars().count() < 200, "{line}");
}

#[test]
fn text_scan_is_bounded_and_prg_must_be_a_direct_child() {
    // 200 shapes with different ids and 1,500 tiny runs each: the text start is read from the first
    // few runs of each shape and the shared budget caps the whole walk.
    let runs = "<a:r><a:t> </a:t></a:r>".repeat(1_500);
    let sp = |id: usize| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="S{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p>{runs}</a:p></p:txBody></p:sp>"#
        )
    };
    let body: String = (2..202).map(sp).collect();
    // A pRg buried below the target (not txEl/pRg) is not a paragraph build.
    let eff = r#"<p:par><p:cTn id="5" presetClass="entr" nodeType="clickEffect"><p:childTnLst><p:set><p:cBhvr><p:tgtEl><p:spTgt spid="2"><p:other><p:pRg st="7" end="7"/></p:other></p:spTgt></p:tgtEl></p:cBhvr></p:set></p:childTnLst></p:cTn></p:par>"#;
    let start = std::time::Instant::now();
    let m = md(&read_bytes(deck(&body, &timing(eff), &[], &[]), &marks()).unwrap());
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    assert!(!m.contains("paragraph 8"), "{}", &m[..m.len().min(300)]);
}
