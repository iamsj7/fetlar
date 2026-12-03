//! SmartArt as structure, and charts that say what they are (type, stacking, axes, Gantt timelines).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{read_bytes, DiagramKind, DiagramMode, Kind, Options};
use support::{md, package, rel, rels, A, R};

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

/// A one-slide deck whose slide holds `frame` (a graphicFrame) and has the given extra parts and relationships.
fn deck(frame: &str, slide_rels: &[String], parts: &[(&str, String)]) -> Vec<u8> {
    let mut all: Vec<(&str, String)> = vec![
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree>{frame}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
        ("ppt/slides/_rels/slide1.xml.rels", rels(slide_rels)),
    ];
    all.extend(parts.iter().map(|(n, b)| (*n, b.clone())));
    package(&all)
}

fn smartart_deck(layout_id: &str, points: &[(&str, &str)], links: &[(&str, &str, u32)]) -> Vec<u8> {
    let frame = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="2" name="SA"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="5000000" cy="3000000"/></p:xfrm><a:graphic><a:graphicData uri="{DGM}"><dgm:relIds xmlns:dgm="{DGM}" r:dm="d1" r:lo="d2"/></a:graphicData></a:graphic></p:graphicFrame>"#
    );
    let pts: String = points
        .iter()
        .map(|(id, t)| {
            if t.is_empty() {
                format!(r#"<dgm:pt modelId="{id}" type="doc"/>"#)
            } else {
                format!(r#"<dgm:pt modelId="{id}"><dgm:t><a:bodyPr/><a:p><a:r><a:t>{t}</a:t></a:r></a:p></dgm:t></dgm:pt>"#)
            }
        })
        .collect();
    let cx: String = links
        .iter()
        .enumerate()
        .map(|(i, (s, d, o))| {
            format!(
                r#"<dgm:cxn modelId="c{i}" srcId="{s}" destId="{d}" srcOrd="{o}" destOrd="0"/>"#
            )
        })
        .collect();
    deck(
        &frame,
        &[
            rel("d1", "diagramData", "../diagrams/data1.xml"),
            rel("d2", "diagramLayout", "../diagrams/layout1.xml"),
        ],
        &[
            (
                "ppt/diagrams/data1.xml",
                format!(
                    r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}"><dgm:ptLst>{pts}<dgm:pt modelId="x1" type="parTrans" cxnId="c1"/></dgm:ptLst><dgm:cxnLst>{cx}</dgm:cxnLst></dgm:dataModel>"#
                ),
            ),
            (
                "ppt/diagrams/layout1.xml",
                format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="{layout_id}"/>"#),
            ),
        ],
    )
}

fn first_diagram(data: Vec<u8>) -> fetlar::Block {
    let doc = read_bytes(data, &Options::default()).unwrap();
    doc.pages[0]
        .blocks
        .iter()
        .find(|b| b.kind == Kind::Diagram)
        .cloned()
        .expect("a diagram block")
}

#[test]
fn org_chart_hierarchy() {
    let data = smartart_deck(
        "urn:microsoft.com/office/officeart/2005/8/layout/orgChart1",
        &[
            ("d", ""),
            ("1", "CEO"),
            ("2", "CFO"),
            ("3", "CTO"),
            ("4", "Dev"),
        ],
        &[("d", "1", 0), ("1", "2", 0), ("1", "3", 1), ("3", "4", 0)],
    );
    let b = first_diagram(data);
    assert_eq!(b.text, "- CEO\n  - CFO\n  - CTO\n    - Dev");
    let d = b.diagram.unwrap();
    assert_eq!(d.kind, DiagramKind::Hierarchy);
    assert_eq!(d.nodes[3].parent, Some(3));
    assert_eq!(serde_json::to_value(&d).unwrap()["source"], "smartart");
    assert_eq!(
        serde_json::to_value(&d).unwrap()["edges"][0]["found"],
        "structure"
    );
}

#[test]
fn process_smartart_flow() {
    let data = smartart_deck(
        "urn:microsoft.com/office/officeart/2005/8/layout/process1",
        &[("d", ""), ("1", "Plan"), ("2", "Build"), ("3", "Ship")],
        &[("d", "1", 0), ("d", "2", 1), ("d", "3", 2)],
    );
    assert_eq!(
        first_diagram(data).text,
        "1. Plan → 2\n2. Build → 3\n3. Ship"
    );
}

#[test]
fn list_layout_is_a_diagram_block() {
    // vList2 and default are built-in list layouts: a diagram block (nested list), not a flat list.
    for layout in ["vList2", "default"] {
        let data = smartart_deck(
            &format!("urn:microsoft.com/office/officeart/2005/8/layout/{layout}"),
            &[("d", ""), ("1", "One"), ("2", "Two"), ("3", "Sub")],
            &[("d", "1", 0), ("d", "2", 1), ("2", "3", 0)],
        );
        let d = first_diagram(data);
        assert_eq!(
            d.diagram.as_ref().unwrap().kind,
            fetlar::DiagramKind::Hierarchy
        );
    }
}

#[test]
fn unknown_layout_stays_a_flat_list() {
    let data = smartart_deck(
        "urn:microsoft.com/office/officeart/2005/8/layout/somethingNew9",
        &[("d", ""), ("1", "One"), ("2", "Two")],
        &[("d", "1", 0), ("d", "2", 1)],
    );
    let doc = read_bytes(data.clone(), &Options::default()).unwrap();
    assert!(doc.pages[0].blocks.iter().all(|b| b.kind == Kind::ListItem));
    assert_eq!(doc.pages[0].blocks.len(), 2);
    // Off gives the flat list for any layout.
    let off = read_bytes(
        smartart_deck(
            "urn:microsoft.com/office/officeart/2005/8/layout/process1",
            &[("d", ""), ("1", "One")],
            &[("d", "1", 0)],
        ),
        &Options {
            diagrams: DiagramMode::Off,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(off.pages[0].blocks[0].kind, Kind::ListItem);
}

fn chart_deck(plot: &str, axes: &str) -> Vec<u8> {
    let frame = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="2" name="Chart"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="5000000" cy="3000000"/></p:xfrm><a:graphic><a:graphicData uri="{C}"><c:chart xmlns:c="{C}" r:id="c1"/></a:graphicData></a:graphic></p:graphicFrame>"#
    );
    deck(
        &frame,
        &[rel("c1", "chart", "../charts/chart1.xml")],
        &[(
            "ppt/charts/chart1.xml",
            format!(
                r#"<c:chartSpace xmlns:c="{C}" xmlns:a="{A}"><c:chart><c:plotArea>{plot}{axes}</c:plotArea></c:chart></c:chartSpace>"#
            ),
        )],
    )
}

fn ser(idx: u32, name: &str, sp: &str, cats: &[&str], vals: &[u32], code: &str) -> String {
    let c: String = cats
        .iter()
        .enumerate()
        .map(|(i, t)| format!(r#"<c:pt idx="{i}"><c:v>{t}</c:v></c:pt>"#))
        .collect();
    let v: String = vals
        .iter()
        .enumerate()
        .map(|(i, t)| format!(r#"<c:pt idx="{i}"><c:v>{t}</c:v></c:pt>"#))
        .collect();
    format!(
        r#"<c:ser><c:idx val="{idx}"/><c:tx><c:v>{name}</c:v></c:tx>{sp}<c:cat><c:strRef><c:strCache>{c}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:formatCode>{code}</c:formatCode>{v}</c:numCache></c:numRef></c:val></c:ser>"#
    )
}

fn chart_block(data: Vec<u8>) -> fetlar::Block {
    let doc = read_bytes(data, &Options::default()).unwrap();
    doc.pages[0]
        .blocks
        .iter()
        .find(|b| b.kind == Kind::Chart)
        .cloned()
        .expect("chart")
}

#[test]
fn chart_type_column_stacked() {
    let plot = format!(
        r#"<c:barChart><c:barDir val="col"/><c:grouping val="stacked"/>{}{}</c:barChart>"#,
        ser(0, "A", "", &["Q1", "Q2"], &[1, 2], "General"),
        ser(1, "B", "", &["Q1", "Q2"], &[3, 4], "General")
    );
    let axes = r#"<c:catAx><c:title><c:tx><c:rich><a:p><a:r><a:t>Quarter</a:t></a:r></a:p></c:rich></c:tx></c:title></c:catAx><c:valAx><c:title><c:tx><c:rich><a:p><a:r><a:t>Units</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx>"#;
    let b = chart_block(chart_deck(&plot, axes));
    let info = b.chart.unwrap();
    assert_eq!(info.chart_type, "column");
    assert!(info.stacked);
    assert_eq!(info.axes, vec!["Quarter", "Units"]);
    assert!(info.helper_series.is_empty() && info.timeline.is_empty());
    let bar = plot.replace("val=\"col\"", "val=\"bar\"");
    assert_eq!(
        chart_block(chart_deck(&bar, "")).chart.unwrap().chart_type,
        "bar"
    );
}

const NOFILL: &str = r#"<c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr>"#;

fn gantt_plot(dir: &str, grouping: &str) -> String {
    format!(
        r#"<c:barChart><c:barDir val="{dir}"/><c:grouping val="{grouping}"/>{}{}</c:barChart>"#,
        ser(
            0,
            "Start",
            NOFILL,
            &["Design", "Build"],
            &[46084, 46094],
            "d-mmm"
        ),
        ser(1, "Days", "", &["Design", "Build"], &[10, 20], "General"),
    )
}

#[test]
fn gantt_from_stacked_bar() {
    let b = chart_block(chart_deck(&gantt_plot("bar", "stacked"), ""));
    let info = b.chart.clone().unwrap();
    assert_eq!(info.helper_series, vec![0]);
    assert_eq!(info.timeline.len(), 2);
    let t = &info.timeline[0];
    assert_eq!(
        (
            t.task.as_str(),
            t.start.as_str(),
            t.end.as_str(),
            t.duration.as_str()
        ),
        ("Design", "3-Mar", "13-Mar", "10")
    );
    let t = &info.timeline[1];
    assert_eq!(
        (t.start.as_str(), t.end.as_str(), t.duration.as_str()),
        ("13-Mar", "2-Apr", "20")
    );
    // The helper column is not printed; the timeline is.
    let doc = read_bytes(
        chart_deck(&gantt_plot("bar", "stacked"), ""),
        &Options::default(),
    )
    .unwrap();
    let text = md(&doc);
    assert!(text.contains("1. Design: 3-Mar – 13-Mar"), "{text}");
    assert!(text.contains("2. Build: 13-Mar – 2-Apr"), "{text}");
    assert!(!text.contains("46084") && !text.contains("Start"), "{text}");
}

#[test]
fn pie_is_not_gantt() {
    let pie = format!(
        r#"<c:pieChart>{}</c:pieChart>"#,
        ser(0, "Share", "", &["A", "B"], &[60, 40], "General")
    );
    let info = chart_block(chart_deck(&pie, "")).chart.unwrap();
    assert_eq!(info.chart_type, "pie");
    assert!(info.timeline.is_empty());
    // A stacked column with a helper is not a Gantt either (not horizontal).
    let col = chart_block(chart_deck(&gantt_plot("col", "stacked"), ""))
        .chart
        .unwrap();
    assert!(col.timeline.is_empty());
    assert_eq!(col.helper_series, vec![0]);
    // Nor is a clustered bar.
    assert!(chart_block(chart_deck(&gantt_plot("bar", "clustered"), ""))
        .chart
        .unwrap()
        .timeline
        .is_empty());
}

#[test]
fn combo_chart() {
    let plot = format!(
        r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}</c:barChart><c:lineChart><c:grouping val="standard"/>{}</c:lineChart>"#,
        ser(0, "A", "", &["Q1"], &[1], "General"),
        ser(1, "B", "", &["Q1"], &[2], "General")
    );
    assert_eq!(
        chart_block(chart_deck(&plot, "")).chart.unwrap().chart_type,
        "combo"
    );
}
