//! PowerPoint marks (`Options::marks`): run colours, highlights and bold, shape fills (with theme colours
//! resolved through the slide's master and theme) and comments, legacy and modern, with their threads.
//!
//! Decisions: the colour map is the master's, overridden by the layout's and then the slide's own
//! `p:clrMapOvr`; colour modifiers are applied in file order (tint and shade in linear light); text of shapes a diagram consumed carries no run
//! marks (comments anchored to such a shape still appear, named after the shape).

use crate::marks::{color_name, from_hsl, hsl, rgb};
use crate::model::{AnimStep, Block, Comment, Extra, Kind, Media, TextMark};
use crate::pkg::{parse_xml, Package, Rels, A, P, R};
use crate::util::{has_text, strip};
use crate::xml::{attr, child, is, iter, kids, path, text, Node};
use std::collections::HashMap;

/// Modern comments: `p188:` (PowerPoint 2018).
const P188: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
/// Legacy comment threads: `p15:threadingInfo`.
const P15: &str = "http://schemas.microsoft.com/office/powerpoint/2012/main";

/// Comments read for one slide, comments in a whole file, comment parts per slide, and marks in a file (a
/// hostile file can carry any number of each).
const MAX_SLIDE_COMMENTS: usize = 1_000;
pub(crate) const MAX_COMMENTS: usize = 10_000;
const MAX_COMMENT_PARTS: usize = 8;
pub(crate) const MAX_MARKS: usize = 200_000;

/// What a run says about its look.
#[derive(Default, Clone, PartialEq, Eq)]
pub(crate) struct RunStyle {
    pub color: Option<String>,
    pub highlight: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

impl RunStyle {
    fn is_plain(&self) -> bool {
        self.color.is_none() && self.highlight.is_none() && !self.bold && !self.italic
    }
}

/// The theme colours of a presentation and the master's map from slide colour names to them.
#[derive(Default)]
pub(crate) struct Theme {
    colors: HashMap<String, String>,
    map: HashMap<String, String>,
}

impl Theme {
    /// The theme of a slide master (empty when there is none).
    pub fn load(pkg: &Package, master: Option<&str>) -> Theme {
        let mut t = Theme::default();
        let Some(master) = master.filter(|m| pkg.has(m)) else {
            return t;
        };
        if let Ok(src) = pkg.text(master) {
            if let Ok(doc) = parse_xml(&src) {
                if let Some(m) = child(doc.root_element(), P, "clrMap") {
                    for a in m.attributes() {
                        t.map.insert(a.name().to_string(), a.value().to_string());
                    }
                }
            }
        }
        if let Ok(Some(part)) = pkg.rel_of_type(master, "theme") {
            if let Ok(src) = pkg.text(&part) {
                if let Ok(doc) = parse_xml(&src) {
                    if let Some(scheme) = iter(doc.root_element(), A, "clrScheme").next() {
                        for c in kids(scheme) {
                            let hex = kids(c).find_map(|v| match v.tag_name().name() {
                                "srgbClr" => v.attribute("val").and_then(rgb),
                                "sysClr" => v.attribute("lastClr").and_then(rgb),
                                _ => None,
                            });
                            if let Some(hex) = hex {
                                t.colors.insert(c.tag_name().name().to_string(), hex);
                            }
                        }
                    }
                }
            }
        }
        t
    }

    /// This theme with the colour map a part's `p:clrMapOvr` overrides it with (`root` is the slide or
    /// layout; `a:masterClrMapping` and no element leave the map as it is).
    pub fn with_override(&self, root: Node) -> Theme {
        let Some(m) = child(root, P, "clrMapOvr").and_then(|o| child(o, A, "overrideClrMapping"))
        else {
            return Theme {
                colors: self.colors.clone(),
                map: self.map.clone(),
            };
        };
        let mut map = self.map.clone();
        for a in m.attributes() {
            map.insert(a.name().to_string(), a.value().to_string());
        }
        Theme {
            colors: self.colors.clone(),
            map,
        }
    }

    fn scheme(&self, name: &str) -> Option<String> {
        let default = match name {
            "bg1" => "lt1",
            "tx1" => "dk1",
            "bg2" => "lt2",
            "tx2" => "dk2",
            other => other,
        };
        let mapped = self.map.get(name).map_or(default, String::as_str);
        self.colors
            .get(mapped)
            .or_else(|| self.colors.get(default))
            .cloned()
    }

    /// The colour a fill or colour holder (`a:solidFill`, `a:highlight`) names, as RRGGBB.
    pub fn color(&self, holder: Node) -> Option<String> {
        let c = kids(holder).find(|k| {
            k.tag_name().namespace() == Some(A)
                && matches!(
                    k.tag_name().name(),
                    "srgbClr" | "schemeClr" | "sysClr" | "prstClr"
                )
        })?;
        let val = c.attribute("val").unwrap_or("");
        let base = match c.tag_name().name() {
            "srgbClr" => rgb(val)?,
            "sysClr" => c.attribute("lastClr").and_then(rgb).or_else(|| match val {
                "window" => Some("FFFFFF".to_string()),
                "windowText" => Some("000000".to_string()),
                _ => None,
            })?,
            "schemeClr" => self.scheme(val)?,
            _ => preset(val)?,
        };
        // Modifiers apply in the order the file lists them (ECMA-376 §20.1.2.3); alpha only changes
        // opacity, so the colour's name ignores it.
        let mut cur = base;
        for m in kids(c) {
            if m.tag_name().namespace() != Some(A) {
                continue;
            }
            let v = m
                .attribute("val")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .map(|v| v / 100_000.0);
            let name = m.tag_name().name();
            cur = match (name, v) {
                ("tint", Some(v)) => linear_mix(&cur, v, 1.0)?,
                ("shade", Some(v)) => linear_mix(&cur, v, 0.0)?,
                ("comp", _) => {
                    let (h, s, l) = hsl(&cur)?;
                    from_hsl(h + 180.0, s, l)
                }
                ("inv", _) => {
                    let (r, g, b) = bytes(&cur)?;
                    format!("{:02X}{:02X}{:02X}", 255 - r, 255 - g, 255 - b)
                }
                ("gray", _) => {
                    let (r, g, b) = bytes(&cur)?;
                    let y = (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b))
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    format!("{y:02X}{y:02X}{y:02X}")
                }
                (
                    "lumMod" | "lumOff" | "lum" | "satMod" | "satOff" | "sat" | "hueMod" | "hueOff"
                    | "hue",
                    Some(v),
                ) => {
                    let (h, s, l) = hsl(&cur)?;
                    match name {
                        "lumMod" => from_hsl(h, s, (l * v).clamp(0.0, 1.0)),
                        "lumOff" => from_hsl(h, s, (l + v).clamp(0.0, 1.0)),
                        "lum" => from_hsl(h, s, v.clamp(0.0, 1.0)),
                        "satMod" => from_hsl(h, (s * v).clamp(0.0, 1.0), l),
                        "satOff" => from_hsl(h, (s + v).clamp(0.0, 1.0), l),
                        "sat" => from_hsl(h, v.clamp(0.0, 1.0), l),
                        "hueMod" => from_hsl(h * v, s, l),
                        "hueOff" => from_hsl(h + v * 360.0, s, l),
                        _ => from_hsl(v * 360.0, s, l),
                    }
                }
                _ => cur,
            };
        }
        Some(cur)
    }

    /// Colour, highlight, bold and italic of a run's properties (`a:rPr`).
    pub fn run_style(&self, rpr: Node) -> RunStyle {
        let on = |a: &str| matches!(rpr.attribute(a), Some("1" | "true"));
        let color = child(rpr, A, "solidFill")
            .and_then(|f| self.color(f))
            .filter(|c| c != "000000");
        let highlight = child(rpr, A, "highlight")
            .and_then(|h| self.color(h))
            .map(|c| color_name(&c).unwrap_or(c));
        RunStyle {
            color,
            highlight,
            bold: on("b"),
            italic: on("i"),
        }
    }

    /// The solid fill of a shape, as RRGGBB.
    pub fn shape_fill(&self, sp: Node) -> Option<String> {
        path(sp, &[(P, "spPr"), (A, "solidFill")]).and_then(|f| self.color(f))
    }
}

fn bytes(hex: &str) -> Option<(u8, u8, u8)> {
    let h = rgb(hex)?;
    let b = |i: usize| h.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok());
    Some((b(0)?, b(2)?, b(4)?))
}

/// `tint` (towards white, `target` 1) and `shade` (towards black, `target` 0): Office mixes in linear light,
/// not in the gamma-encoded values the file holds.
fn linear_mix(hex: &str, amount: f64, target: f64) -> Option<String> {
    let (r, g, b) = bytes(hex)?;
    let amount = amount.clamp(0.0, 1.0);
    let f = |v: u8| {
        let c = f64::from(v) / 255.0;
        let lin = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        let mixed = lin * amount + target * (1.0 - amount);
        let enc = if mixed <= 0.003_130_8 {
            mixed * 12.92
        } else {
            1.055 * mixed.powf(1.0 / 2.4) - 0.055
        };
        (enc * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(format!("{:02X}{:02X}{:02X}", f(r), f(g), f(b)))
}

fn preset(name: &str) -> Option<String> {
    let hex = match name {
        "black" => "000000",
        "white" => "FFFFFF",
        "red" => "FF0000",
        "green" => "008000",
        "blue" => "0000FF",
        "yellow" => "FFFF00",
        "orange" => "FFA500",
        "gray" | "grey" => "808080",
        _ => return None,
    };
    Some(hex.to_string())
}

/// The text marks of a paragraph from its text pieces and their styles (parallel lists), neighbours with
/// the same look merged. `budget` is what is left of the file's marks.
pub(crate) fn run_marks(
    segs: &[(String, Option<String>)],
    styles: &[Option<RunStyle>],
    budget: &mut usize,
) -> Vec<TextMark> {
    let mut out: Vec<TextMark> = Vec::new();
    let mut pos = 0usize;
    for (i, (t, _)) in segs.iter().enumerate() {
        let len = t.chars().count();
        let (start, end) = (pos, pos + len);
        pos = end;
        let Some(Some(st)) = styles.get(i) else {
            continue;
        };
        if st.is_plain() || len == 0 {
            continue;
        }
        if let Some(prev) = out.last_mut() {
            if prev.end == start
                && prev.color == st.color
                && prev.highlight == st.highlight
                && prev.bold == st.bold
                && prev.italic == st.italic
            {
                prev.end = end;
                prev.text.push_str(t);
                continue;
            }
        }
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        out.push(TextMark {
            start,
            end,
            text: t.clone(),
            highlight: st.highlight.clone(),
            color: st.color.clone(),
            bold: st.bold,
            italic: st.italic,
            ..TextMark::default()
        });
    }
    out
}

/// One mark over the whole text of a block, in the shape's fill.
pub(crate) fn fill_mark(b: &Block, fill: &str) -> TextMark {
    TextMark {
        start: 0,
        end: b.text.chars().count(),
        text: b.text.clone(),
        shading: Some(fill.to_string()),
        ..TextMark::default()
    }
}

/// Comment authors by id: legacy (`commentAuthors.xml`) and modern (`authors.xml`).
#[derive(Default)]
pub(crate) struct Authors {
    legacy: HashMap<String, String>,
    modern: HashMap<String, String>,
}

impl Authors {
    pub fn load(pkg: &Package, main: &str) -> Authors {
        let mut a = Authors::default();
        let Ok(rels) = pkg.rels(main) else {
            return a;
        };
        for rel in rels.iter().filter(|r| !r.external && pkg.has(&r.target)) {
            let modern = match rel.typ.as_str() {
                "commentAuthors" => false,
                "authors" => true,
                _ => continue,
            };
            let Ok(src) = pkg.text(&rel.target) else {
                continue;
            };
            let Ok(doc) = parse_xml(&src) else { continue };
            for n in kids(doc.root_element()).take(MAX_COMMENTS) {
                let (Some(id), Some(name)) = (n.attribute("id"), n.attribute("name")) else {
                    continue;
                };
                let map = if modern { &mut a.modern } else { &mut a.legacy };
                map.entry(id.to_string())
                    .or_insert_with(|| name.to_string());
            }
        }
        a
    }
}

/// What the file says about a shape id on a slide: how many shapes carry it, the first one's name and its
/// XML node (the node, not the id, is what identifies a shape).
type Shapes = HashMap<String, (usize, String, usize)>;

fn shape_ids(tree: Node) -> Shapes {
    let mut out: Shapes = HashMap::new();
    for n in tree.descendants().filter(|n| is(*n, P, "cNvPr")) {
        // The fallback of an alternate-content pair repeats the choice's shapes.
        if n.ancestors().any(|a| a.tag_name().name() == "Fallback") {
            continue;
        }
        let Some(id) = n.attribute("id").filter(|i| !i.trim().is_empty()) else {
            continue;
        };
        let key = n
            .parent()
            .and_then(|p| p.parent())
            .map_or(usize::MAX, |s| s.id().get_usize());
        let name = n.attribute("name").unwrap_or("").to_string();
        let e = out.entry(id.to_string()).or_insert((0, name, key));
        e.0 += 1;
    }
    out
}

fn clean_name(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    strip(&s).to_string()
}

/// A comment as a block that reads like Word's: "Author (date): text (on: “shape”)".
fn comment_block(c: Comment) -> Block {
    let mut shown = String::new();
    if let Some(a) = &c.author {
        shown.push_str(a);
    }
    if let Some(d) = &c.date {
        let day = d.split('T').next().unwrap_or(d);
        shown.push_str(&format!(" ({day})"));
    }
    if !shown.is_empty() {
        shown.push_str(": ");
    }
    shown.push_str(&c.text.replace('\n', " "));
    if let Some(a) = &c.anchor {
        shown.push_str(&format!(" (on: \u{201c}{a}\u{201d})"));
    }
    let label = c.label.clone();
    let mut b = Block::annotation(Kind::Footnote, shown, Extra::Comment(c));
    b.label = Some(label);
    b
}

/// The words of a comment body: its paragraphs, one per line.
fn body_text(body: Node) -> String {
    iter(body, A, "p")
        .map(|p| {
            let t: String = iter(p, A, "t").map(text).collect();
            strip(&t).to_string()
        })
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn opt(n: Node, a: &str) -> Option<String> {
    n.attribute(a)
        .filter(|v| !v.trim().is_empty())
        .map(str::to_string)
}

/// A comment before it has its label.
struct Raw {
    author_id: String,
    idx: String,
    author: Option<String>,
    date: Option<String>,
    text: String,
    anchor_key: Option<usize>,
    anchor: Option<String>,
    /// Legacy: (author id, idx) of the comment this one answers.
    parent: Option<(String, String)>,
    /// Modern: the number (in this list) of the comment a reply answers.
    thread: Option<usize>,
}

/// The comments of one slide as blocks (kind `Footnote`, like Word's), each with the XML node of the shape
/// it is on (when the file says which, unambiguously). `next` is the number of comments labelled so far in
/// the file: labels are "c1", "c2", ...
pub(crate) fn read_comments(
    pkg: &Package,
    slide: &str,
    tree: Node,
    authors: &Authors,
    next: &mut usize,
) -> Vec<(Block, Option<usize>)> {
    let Ok(rels) = pkg.rels(slide) else {
        return Vec::new();
    };
    let parts: Vec<&str> = rels
        .iter()
        .filter(|r| r.typ == "comments" && !r.external && pkg.has(&r.target))
        .map(|r| r.target.as_str())
        .take(MAX_COMMENT_PARTS)
        .collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let ids = shape_ids(tree);
    let mut raws: Vec<Raw> = Vec::new();
    for part in parts {
        if pkg.over_time() {
            break;
        }
        let Ok(src) = pkg.text(part) else { continue };
        let Ok(doc) = parse_xml(&src) else { continue };
        for cm in kids(doc.root_element()) {
            if raws.len() >= MAX_SLIDE_COMMENTS {
                break;
            }
            if is(cm, P, "cm") {
                let aid = cm.attribute("authorId").unwrap_or("").to_string();
                let parent = cm
                    .descendants()
                    .find(|n| {
                        n.is_element()
                            && n.tag_name().namespace() == Some(P15)
                            && n.tag_name().name() == "parentCm"
                    })
                    .map(|n| {
                        (
                            n.attribute("authorId").unwrap_or("").to_string(),
                            n.attribute("idx").unwrap_or("").to_string(),
                        )
                    });
                raws.push(Raw {
                    author: authors.legacy.get(&aid).cloned(),
                    author_id: aid,
                    idx: cm.attribute("idx").unwrap_or("").to_string(),
                    date: opt(cm, "dt"),
                    text: child(cm, P, "text").map(text).unwrap_or("").to_string(),
                    anchor_key: None,
                    anchor: None,
                    parent,
                    thread: None,
                });
            } else if cm.tag_name().namespace() == Some(P188) && cm.tag_name().name() == "cm" {
                let (mut anchor_key, mut anchor) = (None, None);
                if let Some(mk) = kids(cm).find(|k| k.tag_name().name() == "deMkLst") {
                    let id = kids(mk)
                        .filter(|k| !matches!(k.tag_name().name(), "docMk" | "sldMk"))
                        .find_map(|k| k.attribute("id"));
                    // Only an id that one shape carries points at a shape.
                    if let Some((1, name, key)) = id.and_then(|i| ids.get(i)) {
                        anchor_key = Some(*key).filter(|k| *k != usize::MAX);
                        anchor = Some(clean_name(name)).filter(|n| has_text(n));
                    }
                }
                let aid = cm.attribute("authorId").unwrap_or("");
                let body = kids(cm).find(|k| k.tag_name().name() == "txBody");
                let me = raws.len();
                raws.push(Raw {
                    author: authors.modern.get(aid).cloned(),
                    author_id: aid.to_string(),
                    idx: String::new(),
                    date: opt(cm, "created"),
                    text: body.map(body_text).unwrap_or_default(),
                    anchor_key,
                    anchor,
                    parent: None,
                    thread: None,
                });
                let replies = kids(cm).find(|k| k.tag_name().name() == "replyLst");
                for r in replies.into_iter().flat_map(kids) {
                    if raws.len() >= MAX_SLIDE_COMMENTS {
                        break;
                    }
                    if r.tag_name().name() != "reply" {
                        continue;
                    }
                    let aid = r.attribute("authorId").unwrap_or("");
                    let body = kids(r).find(|k| k.tag_name().name() == "txBody");
                    raws.push(Raw {
                        author: authors.modern.get(aid).cloned(),
                        author_id: aid.to_string(),
                        idx: String::new(),
                        date: opt(r, "created"),
                        text: body.map(body_text).unwrap_or_default(),
                        anchor_key: None,
                        anchor: None,
                        parent: None,
                        thread: Some(me),
                    });
                }
            }
        }
    }
    raws.truncate(MAX_COMMENTS.saturating_sub(*next));
    let first = *next;
    let labels: Vec<String> = (0..raws.len())
        .map(|i| format!("c{}", first + i + 1))
        .collect();
    *next += raws.len();
    let mut by_legacy: HashMap<(String, String), usize> = HashMap::new();
    for (i, r) in raws.iter().enumerate() {
        if !r.idx.is_empty() {
            by_legacy
                .entry((r.author_id.clone(), r.idx.clone()))
                .or_insert(i);
        }
    }
    raws.iter()
        .enumerate()
        .map(|(i, r)| {
            let reply_to = r
                .thread
                .or_else(|| r.parent.as_ref().and_then(|p| by_legacy.get(p).copied()))
                .filter(|p| *p != i)
                .and_then(|p| labels.get(p).cloned());
            let c = Comment {
                label: labels.get(i).cloned().unwrap_or_default(),
                author: r.author.clone(),
                date: r.date.clone(),
                text: r.text.clone(),
                anchor: r.anchor.clone(),
                cell: None,
                reply_to,
            };
            (comment_block(c), r.anchor_key)
        })
        .collect()
}

/// Entrance effects read per slide, media clips per slide, and the longest piece of text shown for a shape.
const MAX_ANIM_STEPS: usize = 500;
const MAX_MEDIA: usize = 100;
const MAX_TIMING_NODES: usize = 100_000;
const MAX_SHOWN: usize = 40;
const MAX_TARGET: usize = 200;

fn shown(s: &str, max: usize) -> String {
    let one = clean_name(s);
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max {
        let cut: String = one.chars().take(max).collect();
        format!("{cut}\u{2026}")
    } else {
        one
    }
}

fn last_segment(part: &str) -> &str {
    part.rsplit('/').next().unwrap_or(part)
}

/// An entrance effect met in the timing tree: its first target (shape id, paragraph) and how it starts.
type Slot<'a> = (Option<(String, Option<usize>)>, &'a str);

/// The slide's entrance animations in play order (`p:timing`), one step per effect: the shape (by name and
/// the start of its text), how it starts, and the paragraph when it builds by paragraph. Both walks share one
/// node budget, and each part of the tree is visited once.
fn animation_steps(root: Node, tree: Node) -> Vec<AnimStep> {
    let Some(timing) = child(root, P, "timing") else {
        return Vec::new();
    };
    let mut budget = MAX_TIMING_NODES;
    let mut shapes: HashMap<&str, (String, Option<String>)> = HashMap::new();
    for n in tree.descendants() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        if !is(n, P, "cNvPr") {
            continue;
        }
        let Some(id) = n.attribute("id") else {
            continue;
        };
        if shapes.contains_key(id) || n.ancestors().any(|a| a.tag_name().name() == "Fallback") {
            continue;
        }
        // The text of a shape is read from its own `nvSpPr/cNvPr` only, so once per shape, and only
        // its start: the nodes visited are charged to the shared budget.
        let words = n
            .parent()
            .filter(|nv| is(*nv, P, "nvSpPr"))
            .and_then(|nv| nv.parent())
            .filter(|sp| is(*sp, P, "sp"))
            .map(|sp| {
                let want = MAX_SHOWN * 2;
                let (mut t, mut have) = (String::new(), 0usize);
                for d in sp.descendants() {
                    if budget == 0 || have >= want {
                        break;
                    }
                    budget -= 1;
                    if is(d, A, "t") {
                        for ch in text(d).chars().take(want - have) {
                            t.push(ch);
                            have += 1;
                        }
                    }
                }
                shown(&t, MAX_SHOWN)
            })
            .filter(|t| has_text(t));
        shapes.insert(
            id,
            (shown(n.attribute("name").unwrap_or(""), MAX_SHOWN), words),
        );
    }
    // One walk over the timing tree. Each entrance effect is a slot; the first target inside the nearest
    // enclosing effect fills it.
    let mut slots: Vec<Slot> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut stack: Vec<(Node, bool)> = vec![(timing, false)];
    while let Some((n, closing)) = stack.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        if !closing {
            stack.push((n, true));
            stack.extend(
                n.children()
                    .rev()
                    .filter(Node::is_element)
                    .map(|c| (c, false)),
            );
        }
        match (closing, n) {
            (false, n) if is(n, P, "cTn") => {
                if n.attribute("presetClass") == Some("entr") && slots.len() < MAX_ANIM_STEPS {
                    let trigger = match n.attribute("nodeType") {
                        Some("withEffect") => "with previous",
                        Some("afterEffect") => "after previous",
                        _ => "click",
                    };
                    slots.push((None, trigger));
                    open.push(slots.len() - 1);
                } else {
                    // A plain node inside an effect does not end it; mark with the same slot again.
                    open.push(open.last().copied().unwrap_or(usize::MAX));
                }
            }
            (true, n) if is(n, P, "cTn") => {
                open.pop();
            }
            (false, n) if is(n, P, "spTgt") => {
                let Some(slot) = open.last().and_then(|i| slots.get_mut(*i)) else {
                    continue;
                };
                if slot.0.is_some() {
                    continue;
                }
                let paragraph = child(n, P, "txEl")
                    .and_then(|t| child(t, P, "pRg"))
                    .and_then(|r| r.attribute("st"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .map(|v| v.saturating_add(1));
                slot.0 = Some((n.attribute("spid").unwrap_or("").to_string(), paragraph));
            }
            _ => {}
        }
    }
    slots
        .into_iter()
        .filter_map(|(tgt, trigger)| {
            let (spid, paragraph) = tgt?;
            let (name, words) = shapes.get(spid.as_str()).cloned().unwrap_or_else(|| {
                let id: String = spid.chars().filter(char::is_ascii_digit).take(12).collect();
                (format!("shape {id}"), None)
            });
            Some(AnimStep {
                shape: name,
                text: words,
                trigger: trigger.to_string(),
                paragraph,
            })
        })
        .collect()
}

/// The animation build of a slide as a note block, or none when the slide has no entrance effects.
pub(crate) fn animation_block(root: Node, tree: Node) -> Option<Block> {
    let steps = animation_steps(root, tree);
    if steps.is_empty() {
        return None;
    }
    let list: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let label = match &s.text {
                Some(t) => format!("\u{201c}{t}\u{201d}"),
                None => s.shape.clone(),
            };
            let mut one = format!("{}. {label}", i + 1);
            if let Some(p) = s.paragraph {
                one.push_str(&format!(" (paragraph {p})"));
            }
            if s.trigger != "click" {
                one.push_str(&format!(" ({})", s.trigger));
            }
            one
        })
        .collect();
    Some(Block::annotation(
        Kind::Note,
        format!("Animation order: {}", list.join("; ")),
        Extra::Animation { steps },
    ))
}

/// The video and audio clips of a slide as note blocks. Nothing is opened and no link is followed: a link is
/// shown as the text the file holds.
pub(crate) fn media_blocks(tree: Node, rels: &Rels) -> Vec<Block> {
    let mut out = Vec::new();
    for pic in tree.descendants().take(MAX_TIMING_NODES) {
        if out.len() >= MAX_MEDIA {
            break;
        }
        if !is(pic, P, "pic") || pic.ancestors().any(|a| a.tag_name().name() == "Fallback") {
            continue;
        }
        let Some(nv) = path(pic, &[(P, "nvPicPr"), (P, "nvPr")]) else {
            continue;
        };
        let mut declared: Option<&str> = None;
        let mut rid: Option<&str> = None;
        for n in nv.descendants().take(1_000) {
            if !n.is_element() {
                continue;
            }
            let name = n.tag_name().name();
            let in_a = n.tag_name().namespace() == Some(A);
            let hit = match name {
                "videoFile" | "quickTimeFile" if in_a => Some("video"),
                "audioFile" | "wavAudioFile" if in_a => Some("audio"),
                "media" if !in_a => Some(""),
                _ => None,
            };
            let Some(hit) = hit else { continue };
            let id = attr(n, R, "link").or_else(|| attr(n, R, "embed"));
            if let Some(id) = id.filter(|i| !i.is_empty()) {
                if rid.is_none() || !hit.is_empty() {
                    declared = Some(hit).filter(|h| !h.is_empty()).or(declared);
                    rid = Some(id);
                }
                if !hit.is_empty() {
                    break;
                }
            }
        }
        let Some(rel) = rid.and_then(|r| rels.get(r)) else {
            continue;
        };
        let target = if rel.external {
            shown(&rel.target, MAX_TARGET)
        } else {
            shown(last_segment(&rel.target), MAX_TARGET)
        };
        let lower = target.to_lowercase();
        let by_name = ["mp3", "wav", "m4a", "wma", "aac", "ogg", "flac", "mid"]
            .iter()
            .any(|e| lower.ends_with(&format!(".{e}")));
        let kind = match (rel.typ.as_str(), declared) {
            ("audio", _) => "audio",
            ("video", _) => "video",
            (_, Some(k)) => k,
            _ if by_name => "audio",
            _ => "video",
        };
        let cnv = child(nv.parent().unwrap_or(nv), P, "cNvPr");
        let alt = cnv
            .and_then(|c| c.attribute("descr").or_else(|| c.attribute("title")))
            .map(|a| shown(a, MAX_TARGET))
            .filter(|a| has_text(a));
        let poster = find_blip(pic)
            .and_then(|b| rels.get(b))
            .filter(|r| !r.external)
            .map(|r| shown(last_segment(&r.target), MAX_TARGET));
        let linked = rel.external;
        let mut line = format!(
            "{}{}: {target}",
            if kind == "audio" { "Audio" } else { "Video" },
            if linked { " (linked)" } else { " (embedded)" }
        );
        if let Some(p) = &poster {
            line.push_str(&format!(", poster {p}"));
        }
        if let Some(a) = &alt {
            line.push_str(&format!(", alt \u{201c}{a}\u{201d}"));
        }
        out.push(Block::annotation(
            Kind::Note,
            line,
            Extra::Media(Media {
                kind: kind.to_string(),
                target,
                linked,
                alt,
                poster,
            }),
        ));
    }
    out
}

fn find_blip<'a>(pic: Node<'a, '_>) -> Option<&'a str> {
    child(pic, P, "blipFill")
        .and_then(|f| child(f, A, "blip"))
        .and_then(|b| attr(b, R, "embed"))
        .filter(|r| !r.is_empty())
}
