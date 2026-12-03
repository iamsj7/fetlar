//! PowerPoint diagrams: connectors and flowcharts read as graphs, and the shapes they take are not read twice.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_arguments
)]

mod support;

use fetlar::{read_bytes, DiagramMode, Found, Kind, Options};
use serde_json::Value;
use support::{json, md, pptx};

/// A rectangle shape with text and an outline (a drawn box, not a plain text box).
fn sp(id: u32, name: &str, text: &str, x: i64, y: i64, w: i64, h: i64, prst: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

/// A text box (no geometry preset of its own).
fn tb(id: u32, text: &str, x: i64, y: i64, w: i64, h: i64) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="T{id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn title(text: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="1" name="Title"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="500000" y="100000"/><a:ext cx="8000000" cy="200000"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

/// A connector. `attrs` goes on a:xfrm (rot, flipH, flipV); `glue` is (start id, end id).
fn cxn(id: u32, x: i64, y: i64, w: i64, h: i64, attrs: &str, glue: Option<(u32, u32)>) -> String {
    let g = glue
        .map(|(a, b)| format!(r#"<a:stCxn id="{a}" idx="2"/><a:endCxn id="{b}" idx="0"/>"#))
        .unwrap_or_default();
    format!(
        r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="C{id}"/><p:cNvCxnSpPr>{g}</p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm {attrs}><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></p:spPr></p:cxnSp>"#
    )
}

fn invoice_slide() -> String {
    let mut s = title("Invoice approval");
    s += &sp(
        2,
        "A",
        "Invoice received",
        4_000_000,
        1_000_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &sp(
        3,
        "B",
        "Check against PO",
        4_000_000,
        2_100_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &sp(
        4,
        "C",
        "Over 10,000?",
        4_000_000,
        3_200_000,
        2_000_000,
        800_000,
        "flowChartDecision",
    );
    s += &sp(
        5,
        "D",
        "Manager approves",
        1_500_000,
        4_400_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &sp(
        6,
        "E",
        "CFO approves",
        6_500_000,
        4_400_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &sp(
        7,
        "F",
        "Pay invoice",
        4_000_000,
        5_700_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &tb(8, "No", 3_000_000, 3_875_000, 400_000, 250_000);
    s += &tb(9, "Yes", 6_350_000, 3_875_000, 400_000, 250_000);
    s += &cxn(10, 5_000_000, 1_800_000, 0, 300_000, "", Some((2, 3)));
    s += &cxn(11, 5_000_000, 2_900_000, 0, 300_000, "", Some((3, 4)));
    // Decision left corner to Manager top; Decision right corner to CFO top.
    s += &cxn(
        12,
        2_500_000,
        3_600_000,
        1_500_000,
        800_000,
        r#"flipH="1""#,
        Some((4, 5)),
    );
    s += &cxn(
        13,
        6_000_000,
        3_600_000,
        1_500_000,
        800_000,
        "",
        Some((4, 6)),
    );
    s += &cxn(
        14,
        2_500_000,
        5_200_000,
        2_500_000,
        500_000,
        "",
        Some((5, 7)),
    );
    s += &cxn(
        15,
        5_000_000,
        5_200_000,
        2_500_000,
        500_000,
        r#"flipH="1""#,
        Some((6, 7)),
    );
    s
}

#[test]
fn invoice_flow_slide() {
    let data = pptx(&[&invoice_slide()]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let blocks = &doc.pages[0].blocks;
    assert_eq!(blocks[0].kind, Kind::Heading);
    assert_eq!(blocks[0].text, "Invoice approval");
    assert_eq!(blocks[1].kind, Kind::Diagram);
    assert_eq!(
        blocks.len(),
        2,
        "{:?}",
        blocks.iter().map(|b| &b.text).collect::<Vec<_>>()
    );
    let d = blocks[1].diagram.as_ref().unwrap();
    assert_eq!(d.nodes.len(), 6);
    assert_eq!(d.edges.len(), 6);
    assert!(d.edges.iter().all(|e| e.found == Found::Glued));
    let labels: Vec<&str> = d.edges.iter().filter_map(|e| e.label.as_deref()).collect();
    assert!(
        labels.contains(&"Yes") && labels.contains(&"No"),
        "{labels:?}"
    );
    // No paragraph repeats a node text.
    for n in &d.nodes {
        let count = blocks
            .iter()
            .filter(|b| b.kind == Kind::Paragraph && b.text == n.text)
            .count();
        assert_eq!(count, 0, "{}", n.text);
    }
    let j = json(&doc);
    assert_eq!(j["pages"][0]["blocks"][1]["type"], "diagram");
    assert_eq!(
        j["pages"][0]["blocks"][1]["title"],
        Value::String("Invoice approval".into())
    );
}

#[test]
fn off_restores_scattered_text() {
    let data = pptx(&[&invoice_slide()]);
    let opts = Options {
        diagrams: DiagramMode::Off,
        ..Options::default()
    };
    let doc = read_bytes(data, &opts).unwrap();
    assert!(doc.pages[0].blocks.iter().all(|b| b.kind != Kind::Diagram));
    let text = md(&doc);
    for w in [
        "Invoice received",
        "Over 10,000?",
        "Pay invoice",
        "Yes",
        "No",
    ] {
        assert!(text.contains(w), "{w}");
    }
}

#[test]
fn rotated_flipped_connector_in_group() {
    // Group scaled 2x (child extent is half the group extent), offset (1 M, 1 M).
    let group = |inner: &str| {
        format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="20" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="1000000" y="1000000"/><a:ext cx="4000000" cy="2000000"/><a:chOff x="0" y="0"/><a:chExt cx="2000000" cy="1000000"/></a:xfrm></p:grpSpPr>{inner}</p:grpSp>"#
        )
    };
    let mut inner = sp(21, "A", "Alpha", 0, 0, 400_000, 300_000, "rect");
    inner += &sp(
        22, "B", "Beta", 1_600_000, 700_000, 400_000, 300_000, "rect",
    );
    // Drawn from Beta back to Alpha: both flips set, arrow at the end (Alpha).
    inner += &cxn(
        23,
        400_000,
        150_000,
        1_200_000,
        700_000,
        r#"flipH="1" flipV="1""#,
        None,
    );
    let data = pptx(&[&group(&inner)]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let blocks = &doc.pages[0].blocks;
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let d = blocks[0].diagram.as_ref().unwrap();
    assert_eq!(d.edges.len(), 1);
    let e = &d.edges[0];
    assert_eq!(e.found, Found::Touching);
    assert!(e.directed);
    let name = |id: u32| d.nodes.iter().find(|n| n.id == id).unwrap().text.clone();
    assert_eq!((name(e.from), name(e.to)), ("Beta".into(), "Alpha".into()));
}

#[test]
fn slide_without_connectors_is_unchanged() {
    let s = sp(
        2,
        "A",
        "Just a box",
        1_000_000,
        1_000_000,
        2_000_000,
        800_000,
        "rect",
    ) + &sp(
        3,
        "B",
        "Another box",
        4_000_000,
        1_000_000,
        2_000_000,
        800_000,
        "rect",
    );
    let data = pptx(&[&s]);
    let on = read_bytes(data.clone(), &Options::default()).unwrap();
    let off = read_bytes(
        data,
        &Options {
            diagrams: DiagramMode::Off,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(md(&on), md(&off));
}

#[test]
fn goldens_do_not_change_with_diagrams_on_or_off() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let ro = fetlar::RenderOptions::default();
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|e| e.to_str()) != Some("pptx") {
            continue;
        }
        n += 1;
        let want = std::fs::read_to_string(format!("{}.md", p.display())).unwrap();
        for mode in [DiagramMode::Off, DiagramMode::On, DiagramMode::All] {
            let doc = fetlar::read_path(
                &p,
                &Options {
                    diagrams: mode,
                    ..Options::default()
                },
            )
            .unwrap();
            assert_eq!(doc.to_markdown(&ro), want, "{} {mode:?}", p.display());
        }
    }
    assert!(n >= 2, "pptx fixtures missing");
}

#[test]
fn duplicate_shape_ids_do_not_drop_text() {
    // Two boxes joined by a line that touches both; a third text box repeats the first one's id.
    let mut s = sp(
        2, "A", "Alpha", 1_000_000, 1_000_000, 2_000_000, 800_000, "rect",
    );
    s += &sp(
        3, "B", "Beta", 5_000_000, 1_000_000, 2_000_000, 800_000, "rect",
    );
    s += &cxn(4, 3_000_000, 1_400_000, 2_000_000, 0, "", None);
    s += &tb(2, "Stray words", 1_000_000, 5_000_000, 3_000_000, 400_000);
    let doc = read_bytes(pptx(&[&s]), &Options::default()).unwrap();
    let blocks = &doc.pages[0].blocks;
    assert!(
        blocks.iter().any(|b| b.kind == Kind::Diagram),
        "diagram by geometry"
    );
    assert!(md(&doc).contains("Stray words"));
}

#[test]
fn glue_to_a_repeated_id_falls_back_to_geometry() {
    // The connector says it starts at id 2, but two shapes have that id: it must not pick either by id.
    let mut s = sp(
        2, "A", "Alpha", 1_000_000, 1_000_000, 2_000_000, 800_000, "rect",
    );
    s += &sp(
        2,
        "A2",
        "Alpha twin",
        1_000_000,
        4_000_000,
        2_000_000,
        800_000,
        "rect",
    );
    s += &sp(
        3, "B", "Beta", 5_000_000, 1_000_000, 2_000_000, 800_000, "rect",
    );
    s += &cxn(4, 3_000_000, 1_400_000, 2_000_000, 0, "", Some((2, 3)));
    let doc = read_bytes(pptx(&[&s]), &Options::default()).unwrap();
    let d = doc.pages[0]
        .blocks
        .iter()
        .find_map(|b| b.diagram.as_ref())
        .unwrap();
    let e = &d.edges[0];
    assert_eq!(e.found, Found::Touching);
    let name = |id: u32| d.nodes.iter().find(|n| n.id == id).unwrap().text.clone();
    assert_eq!(name(e.from), "Alpha");
    assert!(md(&doc).contains("Alpha twin"));
}
