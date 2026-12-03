//! How diagrams read as text and as a drawing.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{
    diagram_lines, read_bytes, Block, DEdge, DNode, Diagram, DiagramKind, DiagramSource, DocKind,
    Document, Found, Options, Page, Role,
};
use support::pptx;

fn node(id: u32, text: &str, role: Role) -> DNode {
    DNode {
        id,
        text: text.into(),
        role,
        lane: None,
        parent: None,
        rtl: false,
    }
}

fn edge(from: u32, to: u32, label: Option<&str>, found: Found) -> DEdge {
    DEdge {
        from,
        to,
        directed: true,
        label: label.map(String::from),
        found,
    }
}

fn diagram(kind: DiagramKind, nodes: Vec<DNode>, edges: Vec<DEdge>) -> Diagram {
    Diagram {
        kind,
        source: DiagramSource::Shapes,
        nodes,
        edges,
        lanes: vec![],
        unresolved: 0,
    }
}

fn invoice() -> Diagram {
    diagram(
        DiagramKind::Flow,
        vec![
            node(1, "Invoice received", Role::Process),
            node(2, "Check against PO", Role::Process),
            node(3, "Over 10,000?", Role::Decision),
            node(4, "Manager approves", Role::Process),
            node(5, "CFO approves", Role::Process),
            node(6, "Pay invoice", Role::Process),
        ],
        vec![
            edge(1, 2, None, Found::Glued),
            edge(2, 3, None, Found::Glued),
            edge(3, 5, Some("Yes"), Found::Glued),
            edge(3, 4, Some("No"), Found::Glued),
            edge(4, 6, None, Found::Glued),
            edge(5, 6, None, Found::Touching),
        ],
    )
}

#[test]
fn invoice_lines() {
    assert_eq!(
        diagram_lines(&invoice(), false),
        vec![
            "1. Invoice received → 2",
            "2. Check against PO → 3",
            "3. ◇ Over 10,000? → No: 4 · Yes: 5",
            "4. Manager approves → 6",
            "5. CFO approves → 6",
            "6. Pay invoice",
        ]
    );
}

#[test]
fn loop_back_edge() {
    let d = diagram(
        DiagramKind::Flow,
        vec![
            node(1, "Check", Role::Process),
            node(2, "Fix", Role::Process),
            node(3, "Done", Role::Process),
        ],
        vec![
            edge(1, 2, None, Found::Glued),
            edge(2, 1, None, Found::Glued),
            edge(1, 3, None, Found::Glued),
        ],
    );
    assert_eq!(
        diagram_lines(&d, false),
        vec!["1. Check → 2 · 3", "2. Fix → 1", "3. Done"]
    );
}

#[test]
fn near_and_undirected_links() {
    let mut d = diagram(
        DiagramKind::Network,
        vec![
            node(1, "A", Role::Process),
            node(2, "B", Role::Process),
            node(3, "C", Role::Process),
        ],
        vec![
            edge(1, 2, None, Found::Near),
            edge(1, 3, None, Found::Glued),
        ],
    );
    d.edges.push(DEdge {
        from: 2,
        to: 3,
        directed: false,
        label: None,
        found: Found::Glued,
    });
    assert_eq!(
        diagram_lines(&d, false),
        vec!["1. A → ≈2 · 3", "2. B — 3", "3. C"]
    );
}

#[test]
fn hierarchy_is_a_nested_list() {
    let d = diagram(
        DiagramKind::Hierarchy,
        vec![
            node(1, "CEO", Role::Process),
            node(2, "CFO", Role::Process),
            node(3, "CTO", Role::Process),
            node(4, "Dev", Role::Process),
        ],
        vec![
            edge(1, 2, None, Found::Glued),
            edge(1, 3, None, Found::Glued),
            edge(3, 4, None, Found::Glued),
        ],
    );
    assert_eq!(
        diagram_lines(&d, false),
        vec!["- CEO", "  - CFO", "  - CTO", "    - Dev"]
    );
}

#[test]
fn no_english_words() {
    let mut diagrams = vec![invoice()];
    diagrams.push(diagram(
        DiagramKind::Hierarchy,
        vec![
            node(1, "Root", Role::Process),
            node(2, "Leaf", Role::Process),
        ],
        vec![edge(1, 2, Some("Why"), Found::Near)],
    ));
    for d in &diagrams {
        for line in diagram_lines(d, false) {
            let mut rest = line.clone();
            for n in &d.nodes {
                rest = rest.replace(&n.text, "");
            }
            for e in &d.edges {
                if let Some(l) = &e.label {
                    rest = rest.replace(l, "");
                }
            }
            assert!(
                !rest.chars().any(|c| c.is_ascii_alphabetic()),
                "{line:?} -> {rest:?}"
            );
        }
    }
}

fn arabic_slide() -> String {
    let sp = |id: u32, text: &str, x: i64, y: i64| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="S{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="2000000" cy="800000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:p><a:pPr rtl="1"/><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    };
    let cxn = |id: u32, x: i64, y: i64, w: i64, h: i64, flip: &str, a: u32, b: u32| {
        format!(
            r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="C{id}"/><p:cNvCxnSpPr><a:stCxn id="{a}" idx="2"/><a:endCxn id="{b}" idx="0"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm {flip}><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></p:spPr></p:cxnSp>"#
        )
    };
    // Start (top centre); two branches below (left and right); an end box under both.
    sp(2, "ابدأ", 4_000_000, 500_000)
        + &sp(3, "يسار", 1_500_000, 2_200_000)
        + &sp(4, "يمين", 6_500_000, 2_200_000)
        + &sp(5, "نهاية", 4_000_000, 4_200_000)
        + &cxn(
            6,
            2_500_000,
            1_300_000,
            2_500_000,
            900_000,
            r#"flipH="1""#,
            2,
            3,
        )
        + &cxn(7, 5_000_000, 1_300_000, 2_500_000, 900_000, "", 2, 4)
        + &cxn(8, 2_500_000, 3_000_000, 2_500_000, 1_200_000, "", 3, 5)
        + &cxn(
            9,
            5_000_000,
            3_000_000,
            2_500_000,
            1_200_000,
            r#"flipH="1""#,
            4,
            5,
        )
}

#[test]
fn rtl_flow_numbering() {
    let doc = read_bytes(pptx(&[&arabic_slide()]), &Options::default()).unwrap();
    let b = doc.pages[0]
        .blocks
        .iter()
        .find(|b| b.diagram.is_some())
        .unwrap();
    // The right-hand branch is read first on a right-to-left slide; the Arabic is untouched.
    assert_eq!(
        b.text,
        "1. ابدأ → 2 · 3\n2. يمين → 4\n3. يسار → 4\n4. نهاية"
    );
    assert!(b.rtl);
}

#[test]
fn preview_svg_has_nodes() {
    let blocks = vec![Block::diagram(
        diagram_lines(&invoice(), false).join("\n"),
        false,
        invoice(),
    )];
    let doc = Document {
        kind: DocKind::Pptx,
        pages: vec![Page {
            number: 1,
            title: None,
            blocks,
        }],
        warnings: vec![],
    };
    let html = fetlar::preview::render(&doc, "t", 1_000_000).html;
    assert!(html.contains("<svg"));
    for t in [
        "Invoice received",
        "Check against PO",
        "Over 10,000?",
        "Manager approves",
        "CFO approves",
        "Pay invoice",
    ] {
        assert!(html.contains(&format!(">{t}</tspan>")), "{t}");
    }
    assert_eq!(html.matches("class=\"nd\"").count(), 6);
    assert!(html.contains("<polygon"), "a decision is a diamond");
}

#[test]
fn markdown_and_text_carry_the_lines_once() {
    let b = Block::diagram(
        diagram_lines(&invoice(), false).join("\n"),
        false,
        invoice(),
    );
    let doc = Document {
        kind: DocKind::Pptx,
        pages: vec![Page {
            number: 1,
            title: None,
            blocks: vec![b],
        }],
        warnings: vec![],
    };
    let md = doc.to_markdown(&fetlar::RenderOptions::default());
    assert!(md.contains("3. ◇ Over 10,000? → No: 4 · Yes: 5"), "{md}");
    assert_eq!(md.matches("CFO approves").count(), 1);
}

fn hostile() -> Block {
    let d = diagram(
        DiagramKind::Flow,
        vec![
            node(1, "<b>x</b> [a](b)", Role::Process),
            node(2, "# 1. | <script>alert(1)</script>", Role::Decision),
        ],
        vec![edge(1, 2, Some("*<i>*"), Found::Glued)],
    );
    Block::diagram(diagram_lines(&d, false).join("\n"), false, d)
}

fn one_page(b: Block) -> Document {
    Document {
        kind: DocKind::Pptx,
        pages: vec![Page {
            number: 1,
            title: None,
            blocks: vec![b],
        }],
        warnings: vec![],
    }
}

#[test]
fn diagram_markdown_escapes_node_text() {
    let md = one_page(hostile()).to_markdown(&fetlar::RenderOptions::default());
    assert!(
        md.contains(r"1. \<b\>x\</b\> \[a\](b) → \*\<i\>\*: 2"),
        "{md}"
    );
    assert!(
        !md.contains("<b>") && !md.contains("<script>") && !md.contains("[a]("),
        "{md}"
    );
    assert!(md.contains("2. ◇ # 1. \\| \\<script\\>"), "{md}");
    // Plain text is not escaped.
    let txt = one_page(hostile()).to_text(&fetlar::RenderOptions::default());
    assert!(txt.contains("<b>x</b> [a](b)"));
}

#[test]
fn diagram_svg_escapes() {
    let html = fetlar::preview::render(&one_page(hostile()), "t", 1_000_000).html;
    assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"), "{html}");
    assert!(!html.contains("<script>") && !html.contains("<b>x"));
}
