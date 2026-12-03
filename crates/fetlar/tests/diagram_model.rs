use fetlar::*;

fn sample() -> Diagram {
    Diagram {
        kind: DiagramKind::Flow,
        source: DiagramSource::Shapes,
        nodes: vec![
            DNode {
                id: 1,
                text: "Start".into(),
                role: Role::Process,
                lane: None,
                parent: None,
                rtl: false,
            },
            DNode {
                id: 2,
                text: "Over 10,000?".into(),
                role: Role::Decision,
                lane: None,
                parent: None,
                rtl: false,
            },
        ],
        edges: vec![DEdge {
            from: 1,
            to: 2,
            directed: true,
            label: Some("Yes".into()),
            found: Found::Glued,
        }],
        lanes: vec![],
        unresolved: 0,
    }
}

#[test]
fn diagram_block_serializes() {
    let b = Block::diagram("1. Start → 2\n2. ◇ Over 10,000?", false, sample());
    let v = serde_json::to_value(&b).unwrap();
    assert_eq!(v["type"], "diagram");
    assert_eq!(v["diagram"]["edges"][0]["found"], "glued");
    assert_eq!(v["diagram"]["edges"][0]["label"], "Yes");
    assert_eq!(v["diagram"]["nodes"][1]["role"], "decision");
    assert_eq!(v["diagram"]["kind"], "flow");
    assert_eq!(v["diagram"]["source"], "shapes");
}

#[test]
fn default_options_diagrams_on() {
    assert_eq!(Options::default().diagrams, DiagramMode::On);
}

#[test]
fn chart_info_serializes() {
    let info = ChartInfo {
        chart_type: "bar".into(),
        stacked: true,
        axes: vec!["Date".into()],
        helper_series: vec![0],
        timeline: vec![GanttTask {
            task: "Design".into(),
            start: "03-Mar-26".into(),
            end: "10-Mar-26".into(),
            duration: "7".into(),
        }],
    };
    let b = Block::text(Kind::Chart, "", None).with_chart(info);
    let v = serde_json::to_value(&b).unwrap();
    assert_eq!(v["chart"]["timeline"][0]["start"], "03-Mar-26");
    assert_eq!(v["chart"]["chart_type"], "bar");
    let plain = serde_json::to_value(Block::text(Kind::Chart, "", None)).unwrap();
    assert!(plain.get("chart").is_none());
}
