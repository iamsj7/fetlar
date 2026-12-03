//! SmartArt as its real structure: the data model's points and `parOf` connections, not the drawing (spec 6.2).

use super::resolve::MAX_ITEMS;
use crate::error::Result;
use crate::model::{DEdge, DNode, Diagram, DiagramKind, DiagramSource, Found, Role};
use crate::pkg::{parse_xml, Package, A, DGM};
use crate::util::{has_text, rtl_text, strip};
use crate::xml::{child, iter, join_text};
use std::collections::{HashMap, HashSet};

const MAX_DEPTH: usize = 64;

/// What the layout is, from its `uniqueId` ("urn:microsoft.com/office/officeart/2005/8/layout/orgChart1"): the
/// built-in families. Hierarchies, cycles and processes keep their meaning. Lists (default, vList, hList,
/// block, lines, tables ...) are trees of text read as nested lists, so they are hierarchies. Relationship
/// layouts (venn, radial, matrix, pyramid, target, funnel, balance, gear) have no order or parent in the
/// picture: `Other`. A layout this does not know stays None (the flat list is used).
fn layout_kind(unique_id: &str) -> Option<DiagramKind> {
    let id = unique_id.to_ascii_lowercase();
    let name = id.rsplit('/').next().unwrap_or(&id);
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["hierarchy", "orgchart", "organizationalchart"]) {
        Some(DiagramKind::Hierarchy)
    } else if has(&["cycle"]) {
        Some(DiagramKind::Cycle)
    } else if has(&["process", "chevron", "arrow", "equation", "steps", "funnel"]) {
        Some(if name.contains("funnel") {
            DiagramKind::Other
        } else {
            DiagramKind::Flow
        })
    } else if has(&[
        "venn", "radial", "matrix", "pyramid", "target", "balance", "gear", "cluster",
    ]) {
        Some(DiagramKind::Other)
    } else if name == "default"
        || has(&[
            "list",
            "block",
            "lines",
            "table",
            "grid",
            "tab",
            "hexagon",
            "bullet",
            "picture",
            "vertical",
            "horizontal",
            "stacked",
            "ribbon",
            "snapshot",
        ])
    {
        Some(DiagramKind::Hierarchy)
    } else {
        None
    }
}

struct Pt {
    model_id: String,
    kind: String,
    text: String,
}

/// The diagram of a SmartArt data part, or None when its layout is not one of the structured families (the
/// flat list is used then) or it holds no text.
pub(crate) fn smartart(
    pkg: &Package,
    data_part: &str,
    layout_part: Option<&str>,
) -> Result<Option<Diagram>> {
    let Some(layout) = layout_part.filter(|l| pkg.has(l)) else {
        return Ok(None);
    };
    if !pkg.has(data_part) {
        return Ok(None);
    }
    let lsrc = pkg.text(layout)?;
    let ldoc = parse_xml(&lsrc)?;
    let Some(kind) = ldoc
        .root_element()
        .attribute("uniqueId")
        .and_then(layout_kind)
    else {
        return Ok(None);
    };
    let src = pkg.text(data_part)?;
    let doc = parse_xml(&src)?;
    let root = doc.root_element();
    let mut pts: Vec<Pt> = Vec::new();
    for pt in iter(root, DGM, "pt") {
        if pts.len() >= MAX_ITEMS {
            break;
        }
        let text = child(pt, DGM, "t")
            .map(|t| {
                iter(t, A, "p")
                    .map(|p| strip(&join_text(p, A, "t")).to_string())
                    .filter(|s| has_text(s))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        pts.push(Pt {
            model_id: pt.attribute("modelId").unwrap_or("").to_string(),
            kind: pt.attribute("type").unwrap_or("node").to_string(),
            text,
        });
    }
    let index: HashMap<&str, usize> = pts
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.model_id.is_empty())
        .map(|(i, p)| (p.model_id.as_str(), i))
        .collect();
    // parOf connections: children by parent, in `srcOrd` order.
    let mut kids: HashMap<usize, Vec<(i64, usize, usize)>> = HashMap::new();
    for (n, c) in iter(root, DGM, "cxn").enumerate() {
        if !matches!(c.attribute("type"), None | Some("parOf")) {
            continue;
        }
        let (Some(&s), Some(&d)) = (
            c.attribute("srcId").and_then(|v| index.get(v)),
            c.attribute("destId").and_then(|v| index.get(v)),
        ) else {
            continue;
        };
        let ord = c
            .attribute("srcOrd")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(0);
        kids.entry(s).or_default().push((ord, n, d));
    }
    for v in kids.values_mut() {
        v.sort_unstable();
    }
    let is_node = |p: &Pt| matches!(p.kind.as_str(), "node" | "asst");
    let doc_pt = pts.iter().position(|p| p.kind == "doc");
    // Points that are children of someone: the rest are tops when there is no `doc` point.
    let child_set: HashSet<usize> = kids.values().flatten().map(|k| k.2).collect();
    let tops: Vec<usize> = match doc_pt {
        Some(d) => kids
            .get(&d)
            .map(|v| v.iter().map(|k| k.2).collect())
            .unwrap_or_default(),
        None => (0..pts.len()).filter(|i| !child_set.contains(i)).collect(),
    };

    struct B<'a> {
        pts: &'a [Pt],
        kids: &'a HashMap<usize, Vec<(i64, usize, usize)>>,
        nodes: Vec<DNode>,
        edges: Vec<DEdge>,
        seen: HashSet<usize>,
        roots: Vec<u32>,
    }
    fn visit(
        b: &mut B,
        pt: usize,
        parent: Option<u32>,
        depth: usize,
        is_node: &dyn Fn(&Pt) -> bool,
    ) {
        if depth > MAX_DEPTH || b.nodes.len() >= MAX_ITEMS || !b.seen.insert(pt) {
            return;
        }
        let Some(p) = b.pts.get(pt) else { return };
        let mut me = parent;
        if is_node(p) && has_text(&p.text) {
            let id = b.nodes.len() as u32 + 1;
            b.nodes.push(DNode {
                id,
                text: p.text.clone(),
                role: Role::Process,
                lane: None,
                parent,
                rtl: rtl_text(&p.text),
            });
            match parent {
                Some(par) => b.edges.push(DEdge {
                    from: par,
                    to: id,
                    directed: true,
                    label: None,
                    found: Found::Structure,
                }),
                None => b.roots.push(id),
            }
            me = Some(id);
        }
        let kids: Vec<usize> = b
            .kids
            .get(&pt)
            .map(|v| v.iter().map(|k| k.2).collect())
            .unwrap_or_default();
        for k in kids {
            visit(b, k, me, depth + 1, is_node);
        }
    }
    let mut b = B {
        pts: &pts,
        kids: &kids,
        nodes: Vec::new(),
        edges: Vec::new(),
        seen: HashSet::new(),
        roots: Vec::new(),
    };
    for t in tops {
        visit(&mut b, t, None, 0, &is_node);
    }
    if b.nodes.is_empty() {
        return Ok(None);
    }
    // Sequence layouts link the top items one after another; a cycle closes the ring.
    if matches!(kind, DiagramKind::Flow | DiagramKind::Cycle) {
        let roots = b.roots.clone();
        let link = |from: u32, to: u32| DEdge {
            from,
            to,
            directed: true,
            label: None,
            found: Found::Structure,
        };
        for w in roots.windows(2) {
            if let [a, c] = w {
                b.edges.push(link(*a, *c));
            }
        }
        if kind == DiagramKind::Cycle && roots.len() > 1 {
            if let (Some(&last), Some(&first)) = (roots.last(), roots.first()) {
                b.edges.push(link(last, first));
            }
        }
    }
    Ok(Some(Diagram {
        kind,
        source: DiagramSource::SmartArt,
        nodes: b.nodes,
        edges: b.edges,
        lanes: Vec::new(),
        unresolved: 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(name: &str) -> Option<DiagramKind> {
        layout_kind(&format!(
            "urn:microsoft.com/office/officeart/2005/8/layout/{name}"
        ))
    }

    #[test]
    fn layout_families() {
        assert_eq!(k("orgChart1"), Some(DiagramKind::Hierarchy));
        assert_eq!(k("hierarchy3"), Some(DiagramKind::Hierarchy));
        assert_eq!(k("process1"), Some(DiagramKind::Flow));
        assert_eq!(k("hProcess9"), Some(DiagramKind::Flow));
        assert_eq!(k("chevron1"), Some(DiagramKind::Flow));
        assert_eq!(k("cycle2"), Some(DiagramKind::Cycle));
        assert_eq!(k("vList2"), Some(DiagramKind::Hierarchy));
        assert_eq!(k("vList3"), Some(DiagramKind::Hierarchy));
        assert_eq!(k("default"), Some(DiagramKind::Hierarchy));
        assert_eq!(k("venn1"), Some(DiagramKind::Other));
        assert_eq!(k("radial1"), Some(DiagramKind::Other));
        assert_eq!(k("pyramid1"), Some(DiagramKind::Other));
        assert_eq!(k("somethingNew9"), None);
    }
}
