//! PowerPoint (PPTX): visible slides; shapes in reading order by position; titles, bullets, tables, charts,
//! SmartArt, speaker notes, and text drawn on the slide layout or master (once per document).

use crate::chart::{chart, smartart_blocks};
use crate::error::{too_large, Result};
use crate::images::Images;
use crate::lists::fmt_num;
use crate::model::{table_with_spans, Block, Kind, Page, Seg, Span};
use crate::pkg::{parse_xml, Package, Rels, A, A14, C, DGM, MC, P, R};
use crate::pptx_marks::{self as pm, Authors, RunStyle, Theme};
use crate::util::{has_text, int_or, rtl_text, rtl_text_of, safe_url};
use crate::xml::{
    attr, child, children, find_desc, is, iter, join_text, kids, math_text, path, text, Node,
};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

const MAX_GROUP_DEPTH: usize = 256;

fn autonum(t: &str) -> (&'static str, &'static str) {
    match t {
        "arabicPeriod" => ("decimal", "{}."),
        "arabicParenR" => ("decimal", "{})"),
        "arabicParenBoth" => ("decimal", "({})"),
        "arabicPlain" => ("decimal", "{}"),
        "alphaLcPeriod" => ("lowerletter", "{}."),
        "alphaUcPeriod" => ("upperletter", "{}."),
        "alphaLcParenR" => ("lowerletter", "{})"),
        "alphaUcParenR" => ("upperletter", "{})"),
        "alphaLcParenBoth" => ("lowerletter", "({})"),
        "alphaUcParenBoth" => ("upperletter", "({})"),
        "romanLcPeriod" => ("lowerroman", "{}."),
        "romanUcPeriod" => ("upperroman", "{}."),
        "romanLcParenR" => ("lowerroman", "{})"),
        "romanUcParenR" => ("upperroman", "{})"),
        "arabicDbPeriod" => ("decimal", "{}."),
        "arabic1Minus" => ("decimal", "{}-"),
        "arabic2Minus" => ("decimal", "{}-"),
        "hindiAlphaPeriod" => ("arabicalpha", "{}."),
        "hindiNumPeriod" => ("hindinumbers", "{}."),
        "hindiNumParenR" => ("hindinumbers", "{})"),
        _ => ("decimal", "{}."),
    }
}

/// Group transform: (off x, off y, ext cx, ext cy, child off x, child off y, child ext cx, child ext cy).
type Xf = [f64; 8];

fn apply(chain: &[Xf], x: f64, y: f64) -> (f64, f64) {
    // Innermost group first, like nested function application.
    let (mut x, mut y) = (x, y);
    for g in chain.iter().rev() {
        let [ox, oy, ex, ey, cx, cy, cex, cey] = *g;
        x = ox + (x - cx) * ex / cex;
        y = oy + (y - cy) * ey / cey;
    }
    (x, y)
}

struct Item {
    /// The shape's XML node, for diagrams to claim it (not the file's id: that can repeat).
    key: usize,
    y: f64,
    x: f64,
    title: bool,
    blocks: Vec<Block>,
}

/// A layout's or master's placeholders: type, index and position, shared between slides.
type Placeholders = Rc<Vec<(String, Option<String>, (i64, i64))>>;

/// The placeholder types that are page furniture, in the order a slide shows them.
const FURNITURE: [&str; 3] = ["ftr", "dt", "sldNum"];

/// A text body's words with its slide-number fields left open: paragraphs of segments.
type Template = Vec<Vec<Piece>>;

enum Piece {
    Text(String),
    Number,
}

/// A layout and master pair's page furniture, shared by the slides that use the pair.
#[derive(Default)]
struct Furniture {
    /// Text boxes holding a number field: (on the master, the box's words).
    boxes: Vec<(bool, Template)>,
    /// The layout (the first part read) hides the master's shapes.
    first_hides_master: bool,
    /// The `FURNITURE` placeholders the header and footer settings switch on.
    placeholders: [Option<Template>; 3],
}

pub struct Pptx<'p> {
    pkg: &'p Package,
    main: String,
    images: &'p mut Images,
    ph_cache: HashMap<String, Placeholders>,
    furniture_cache: HashMap<(Option<String>, Option<String>), Rc<Furniture>>,
    static_seen: HashSet<String>,
    notes: bool,
    slide_numbers: bool,
    hidden: bool,
    marks: bool,
    diagrams: crate::DiagramMode,
    /// Theme of the slide being read, and those of the masters seen (`Options::marks`).
    theme: Rc<Theme>,
    themes: HashMap<String, Rc<Theme>>,
    authors: Authors,
    /// Comments labelled so far in the file, and marks still allowed.
    comment_total: usize,
    mark_budget: Cell<usize>,
    /// Slide numbers (1-based, inclusive ranges) the caller keeps; other slides are not read.
    only: Option<&'p [(usize, usize)]>,
}

impl<'p> Pptx<'p> {
    pub fn new(
        pkg: &'p Package,
        main: &str,
        images: &'p mut Images,
        opts: &crate::Options,
    ) -> Pptx<'p> {
        Pptx {
            pkg,
            main: main.to_string(),
            images,
            ph_cache: HashMap::new(),
            furniture_cache: HashMap::new(),
            static_seen: HashSet::new(),
            notes: opts.notes,
            slide_numbers: opts.slide_numbers,
            hidden: opts.hidden,
            marks: opts.marks,
            diagrams: opts.diagrams,
            theme: Rc::new(Theme::default()),
            themes: HashMap::new(),
            authors: Authors::default(),
            comment_total: 0,
            mark_budget: Cell::new(pm::MAX_MARKS),
            only: None,
        }
    }

    /// Read only the slides whose number is in one of `ranges`. The slides that are left out still mark the
    /// layouts and masters they use as seen, so the slides that are read come out exactly as in a full read.
    /// Has no effect when comments or marks (`Options::marks`) or listed pictures are on: those carry
    /// state from slide to slide.
    pub fn only_pages(mut self, ranges: &'p [(usize, usize)], opts: &crate::Options) -> Pptx<'p> {
        if !opts.marks && !opts.images {
            self.only = Some(ranges);
        }
        self
    }

    /// What a slide that is not read still leaves behind for the slides after it.
    fn skip_slide(&mut self, part: &str) -> Result<()> {
        let ssrc = self.pkg.text(part)?;
        let sld = parse_xml(&ssrc)?;
        if !self.hidden && matches!(sld.root_element().attribute("show"), Some("0" | "false")) {
            return Ok(());
        }
        let layout = self.pkg.rel_of_type(part, "slideLayout")?;
        let master = match &layout {
            Some(l) => self.pkg.rel_of_type(l, "slideMaster")?,
            None => None,
        };
        for src in [layout, master].into_iter().flatten() {
            if self.pkg.has(&src) {
                self.static_seen.insert(src);
            }
        }
        Ok(())
    }

    /// [(type, idx, (x, y))] of a layout or master's placeholders.
    fn placeholders(&mut self, part: Option<&str>) -> Placeholders {
        let Some(part) = part else {
            return Rc::new(Vec::new());
        };
        if let Some(c) = self.ph_cache.get(part) {
            return c.clone();
        }
        let mut out = Vec::new();
        if self.pkg.has(part) {
            if let Ok(src) = self.pkg.text(part) {
                if let Ok(doc) = parse_xml(&src) {
                    for sp in iter(doc.root(), P, "sp") {
                        let ph = path(sp, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")]);
                        let off = path(sp, &[(P, "spPr"), (A, "xfrm"), (A, "off")]);
                        if let (Some(ph), Some(off)) = (ph, off) {
                            out.push((
                                ph.attribute("type")
                                    .filter(|t| !t.is_empty())
                                    .unwrap_or("body")
                                    .to_string(),
                                ph.attribute("idx").map(str::to_string),
                                (int_or(off.attribute("x"), 0), int_or(off.attribute("y"), 0)),
                            ));
                        }
                    }
                }
            }
        }
        let out = Rc::new(out);
        self.ph_cache.insert(part.to_string(), out.clone());
        out
    }

    fn ph_pos(
        &mut self,
        ph_type: &str,
        idx: Option<&str>,
        layout: Option<&str>,
        master: Option<&str>,
    ) -> Option<(i64, i64)> {
        for src in [self.placeholders(layout), self.placeholders(master)] {
            if let Some(idx) = idx {
                if let Some((_, _, pos)) = src.iter().find(|(_, i, _)| i.as_deref() == Some(idx)) {
                    return Some(*pos);
                }
            }
            let is_title = |t: &str| t == "ctrTitle" || t == "title";
            if let Some((_, _, pos)) = src
                .iter()
                .find(|(t, _, _)| t == ph_type || (is_title(ph_type) && is_title(t)))
            {
                return Some(*pos);
            }
        }
        None
    }

    fn paras(
        &self,
        txbody: Node,
        rels: &Rels,
        ph_type: Option<&str>,
        is_txbox: bool,
    ) -> Vec<Block> {
        let mut out = Vec::new();
        let mut counters: BTreeMap<i64, i64> = BTreeMap::new();
        for p in iter(txbody, A, "p") {
            if self.pkg.over_time() {
                break;
            }
            let ppr = child(p, A, "pPr");
            let lvl = ppr.map(|e| int_or(e.attribute("lvl"), 0)).unwrap_or(0);
            let mut rtl = ppr.and_then(|e| e.attribute("rtl")).map(|v| v == "1");
            let mut segs: Vec<Seg> = Vec::new();
            let mut math_at: Vec<usize> = Vec::new();
            let mut styles: Vec<Option<RunStyle>> = Vec::new();
            for r in kids(p) {
                if is(r, A, "r") || is(r, A, "fld") {
                    let t = child(r, A, "t").map(text).unwrap_or("");
                    let mut link = None;
                    if let Some(h) = child(r, A, "rPr").and_then(|rpr| child(rpr, A, "hlinkClick"))
                    {
                        if let Some(rel) = attr(h, R, "id")
                            .filter(|s| !s.is_empty())
                            .and_then(|rid| rels.get(rid))
                        {
                            if rel.external {
                                link = safe_url(&rel.target);
                            }
                        }
                    }
                    segs.push((t.to_string(), link));
                    styles.push(
                        self.marks
                            .then(|| child(r, A, "rPr").map(|rpr| self.theme.run_style(rpr)))
                            .flatten(),
                    );
                } else if is(r, A, "br") {
                    segs.push(("\n".into(), None));
                    styles.push(None);
                } else if is(r, A14, "m") {
                    // An equation in the text (Office Math): its runs as a reader sees them.
                    let eq = if self.marks {
                        crate::math::linear(r)
                    } else {
                        math_text(r)
                    };
                    segs.push((eq, None));
                    styles.push(None);
                    math_at.push(segs.len() - 1);
                }
            }
            // An equation is set apart from the words around it on the slide; keep that space in the text.
            for &i in &math_at {
                let joins = |a: Option<char>, b: Option<char>| {
                    a.is_some_and(|c| c.is_alphanumeric())
                        && b.is_some_and(|c| !crate::util::is_space(c))
                };
                let first = |j: usize| segs.get(j).and_then(|s| s.0.chars().next());
                let last = |j: usize| segs.get(j).and_then(|s| s.0.chars().last());
                let before = i.checked_sub(1).is_some_and(|p| joins(last(p), first(i)));
                let Some(seg) = segs.get(i) else { continue };
                let mut text = seg.0.clone();
                if before {
                    text.insert(0, ' ');
                }
                if joins(first(i + 1), text.chars().last()) {
                    text.push(' ');
                }
                if let Some(seg) = segs.get_mut(i) {
                    seg.0 = text;
                }
            }
            let txt: String = segs.iter().map(|(t, _)| t.as_str()).collect();
            if !has_text(&txt) {
                continue;
            }
            if rtl.is_none() {
                rtl = Some(rtl_text(&txt));
            }
            let marks = if self.marks {
                let mut budget = self.mark_budget.get();
                let m = pm::run_marks(&segs, &styles, &mut budget);
                self.mark_budget.set(budget);
                m
            } else {
                Vec::new()
            };
            let with_marks = |mut b: Block| {
                b.marks.clone_from(&marks);
                b
            };
            if matches!(ph_type, Some("title" | "ctrTitle")) {
                out.push(with_marks(
                    Block::from_segs(Kind::Heading, segs, rtl).with_level(1),
                ));
                continue;
            }
            let bu_none = ppr.is_some_and(|e| child(e, A, "buNone").is_some());
            let bu_char = ppr.is_some_and(|e| child(e, A, "buChar").is_some());
            let auto = ppr.and_then(|e| child(e, A, "buAutoNum"));
            let bulleted = !bu_none
                && (bu_char
                    || auto.is_some()
                    || (matches!(ph_type, Some("body" | "obj")) && !is_txbox));
            if let Some(auto) = auto {
                let (fmt, pattern) = autonum(
                    auto.attribute("type")
                        .filter(|t| !t.is_empty())
                        .unwrap_or("arabicPeriod"),
                );
                counters.retain(|k, _| *k <= lvl);
                let start = int_or(auto.attribute("startAt"), 1);
                let n = counters
                    .get(&lvl)
                    .copied()
                    .unwrap_or(start.saturating_sub(1))
                    .saturating_add(1);
                counters.insert(lvl, n);
                let label = pattern.replacen("{}", &fmt_num(n, fmt), 1);
                out.push(with_marks(
                    Block::from_segs(Kind::ListItem, segs, rtl).list(lvl, true, Some(label)),
                ));
            } else if bulleted {
                out.push(with_marks(
                    Block::from_segs(Kind::ListItem, segs, rtl).list(lvl, false, None),
                ));
            } else {
                out.push(with_marks(Block::from_segs(Kind::Paragraph, segs, rtl)));
            }
        }
        out
    }

    fn graphic(&self, gf: Node, rels: &Rels) -> Vec<Block> {
        let Some(gd) = path(gf, &[(A, "graphic"), (A, "graphicData")]) else {
            return Vec::new();
        };
        if let Some(tbl) = child(gd, A, "tbl") {
            let mut rows = Vec::new();
            let mut spans = Vec::new();
            for tr in iter(tbl, A, "tr") {
                if self.pkg.over_time() {
                    break;
                }
                let mut row = Vec::new();
                for tc in children(tr, A, "tc") {
                    if tc.attribute("hMerge") == Some("1") || tc.attribute("vMerge") == Some("1") {
                        row.push(String::new());
                        continue;
                    }
                    let count = |name: &str| {
                        tc.attribute(name)
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, 1000)
                    };
                    let (colspan, rowspan) = (count("gridSpan"), count("rowSpan"));
                    if colspan * rowspan > 1 {
                        spans.push(Span {
                            row: rows.len(),
                            col: row.len(),
                            rowspan,
                            colspan,
                        });
                    }
                    let mut paras = Vec::new();
                    if let Some(tb) = child(tc, A, "txBody") {
                        for p in iter(tb, A, "p") {
                            let s = cell_para_text(p);
                            if has_text(&s) {
                                paras.push(s);
                            }
                        }
                    }
                    row.push(paras.join("\n"));
                }
                rows.push(row);
            }
            let rtl = child(tbl, A, "tblPr")
                .and_then(|p| p.attribute("rtl"))
                .filter(|v| !v.is_empty())
                .map(|v| v == "1");
            return table_with_spans(rows, spans, rtl, 1).into_iter().collect();
        }
        if let Some(c) = child(gd, C, "chart") {
            return attr(c, R, "id")
                .and_then(|rid| rels.get(rid))
                .and_then(|rel| chart(self.pkg, &rel.target).ok().flatten())
                .into_iter()
                .collect();
        }
        if let Some(ri) = child(gd, DGM, "relIds") {
            let layout = attr(ri, R, "lo")
                .and_then(|rid| rels.get(rid))
                .map(|rel| rel.target.as_str());
            return attr(ri, R, "dm")
                .and_then(|rid| rels.get(rid))
                .and_then(|rel| smartart_blocks(self.pkg, &rel.target, layout, self.diagrams).ok())
                .unwrap_or_default();
        }
        Vec::new()
    }

    #[allow(clippy::too_many_arguments)]
    fn shapes(
        &mut self,
        tree: Node,
        xf: &mut Vec<Xf>,
        rels: &Rels,
        layout: Option<&str>,
        master: Option<&str>,
        items: &mut Vec<Item>,
        depth: usize,
    ) {
        if depth >= MAX_GROUP_DEPTH {
            return; // groups nested deeper than any real slide: not followed
        }
        for sh in kids(tree) {
            if self.pkg.over_time() {
                break;
            }
            if is(sh, MC, "AlternateContent") {
                if let Some(choice) = child(sh, MC, "Choice") {
                    self.shapes(choice, xf, rels, layout, master, items, depth + 1);
                }
                continue;
            }
            if is(sh, P, "grpSp") {
                let mut pushed = false;
                if let Some(g) = path(sh, &[(P, "grpSpPr"), (A, "xfrm")]) {
                    let (off, ext, choff, chext) = (
                        child(g, A, "off"),
                        child(g, A, "ext"),
                        child(g, A, "chOff"),
                        child(g, A, "chExt"),
                    );
                    if let (Some(off), Some(ext), Some(choff), Some(chext)) =
                        (off, ext, choff, chext)
                    {
                        let nz = |v: i64| if v == 0 { 1 } else { v };
                        xf.push([
                            int_or(off.attribute("x"), 0) as f64,
                            int_or(off.attribute("y"), 0) as f64,
                            int_or(ext.attribute("cx"), 1) as f64,
                            int_or(ext.attribute("cy"), 1) as f64,
                            int_or(choff.attribute("x"), 0) as f64,
                            int_or(choff.attribute("y"), 0) as f64,
                            nz(int_or(chext.attribute("cx"), 1)) as f64,
                            nz(int_or(chext.attribute("cy"), 1)) as f64,
                        ]);
                        pushed = true;
                    }
                }
                self.shapes(sh, xf, rels, layout, master, items, depth + 1);
                if pushed {
                    xf.pop();
                }
                continue;
            }
            let is_sp = is(sh, P, "sp");
            let is_gf = is(sh, P, "graphicFrame");
            let is_pic = is(sh, P, "pic");
            if !(is_sp || is_gf || is_pic) {
                continue;
            }
            let nv = path(sh, &[(P, "nvSpPr"), (P, "nvPr")])
                .or_else(|| path(sh, &[(P, "nvGraphicFramePr"), (P, "nvPr")]))
                .or_else(|| path(sh, &[(P, "nvPicPr"), (P, "nvPr")]));
            let ph = nv.and_then(|n| child(n, P, "ph"));
            let ph_type: Option<String> = ph.map(|p| {
                p.attribute("type")
                    .filter(|t| !t.is_empty())
                    .unwrap_or("body")
                    .to_string()
            });
            // Slide numbers and dates are page furniture, left out with `slide_numbers = false`.
            let furniture =
                matches!(ph_type.as_deref(), Some("sldNum" | "dt")) && !self.slide_numbers;
            if furniture {
                continue;
            }
            let xfrm = if is_gf {
                child(sh, P, "xfrm")
            } else {
                path(sh, &[(P, "spPr"), (A, "xfrm")])
            };
            let off = xfrm.and_then(|x| child(x, A, "off"));
            let pos = if let Some(off) = off {
                (int_or(off.attribute("x"), 0), int_or(off.attribute("y"), 0))
            } else if let Some(ph) = ph {
                self.ph_pos(
                    ph_type.as_deref().unwrap_or("body"),
                    ph.attribute("idx"),
                    layout,
                    master,
                )
                .unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let (x, y) = apply(xf, pos.0 as f64, pos.1 as f64);
            let mut blocks = if is_sp {
                let is_txbox = path(sh, &[(P, "nvSpPr"), (P, "cNvSpPr")])
                    .is_some_and(|c| c.attribute("txBox") == Some("1"));
                match child(sh, P, "txBody") {
                    Some(tb) => self.paras(tb, rels, ph_type.as_deref(), is_txbox),
                    None => Vec::new(),
                }
            } else if is_gf {
                self.graphic(sh, rels)
            } else {
                let rid = find_desc(sh, A, "blip")
                    .and_then(|b| attr(b, R, "embed"))
                    .filter(|r| !r.is_empty());
                let alt =
                    path(sh, &[(P, "nvPicPr"), (P, "cNvPr")]).and_then(|c| c.attribute("descr"));
                rid.and_then(|rid| self.images.block_alt(self.pkg, rels, rid, alt))
                    .into_iter()
                    .collect()
            };
            if self.marks && is_sp {
                if let Some(fill) = self.theme.shape_fill(sh) {
                    for b in blocks.iter_mut().filter(|b| has_text(&b.text)) {
                        b.marks.push(pm::fill_mark(b, &fill));
                    }
                }
            }
            if !blocks.is_empty() {
                items.push(Item {
                    key: sh.id().get_usize(),
                    y,
                    x,
                    title: matches!(ph_type.as_deref(), Some("title" | "ctrTitle")),
                    blocks,
                });
            }
        }
    }

    /// Read the slide's connector diagrams: the shapes they take leave `items`, and each diagram becomes
    /// an item where its first node would have been read.
    fn diagrams_on(&self, tree: Node, slide_w: f64, slide_h: f64, items: &mut Vec<Item>) {
        use crate::diagram::{pptx as collect, render, resolve};
        let page = crate::diagram::geom::Rect {
            x: 0.0,
            y: 0.0,
            w: slide_w,
            h: slide_h,
        };
        let (shapes, lines) = collect::collect(tree, page, &|| self.pkg.over_time());
        if lines.is_empty() {
            return;
        }
        let rtl_slide = rtl_text_of(
            items
                .iter()
                .flat_map(|it| it.blocks.iter().map(|b| b.text.as_str())),
        );
        let built = resolve::build(&shapes, &lines, page, self.diagrams, rtl_slide);
        if built.is_empty() {
            return;
        }
        let slide_title = items
            .iter()
            .find(|it| it.title)
            .and_then(|it| it.blocks.first())
            .map(|b| b.text.clone())
            .filter(|t| has_text(t));
        let taken: HashSet<usize> = built
            .iter()
            .flat_map(|b| b.consumed.iter().copied())
            .collect();
        items.retain(|it| !taken.contains(&it.key));
        let single = built.len() == 1;
        for b in &built {
            let (y, x) = shapes
                .iter()
                .find(|s| s.order == b.first_order)
                .map_or((0.0, 0.0), |s| (s.bbox.y, s.bbox.x));
            let rtl = b.diagram.nodes.iter().filter(|n| n.rtl).count() * 2 > b.diagram.nodes.len();
            let text = render::lines(&b.diagram, rtl).join("\n");
            let mut block = Block::diagram(text, rtl, b.diagram.clone());
            if single {
                block.title = slide_title.clone();
            }
            items.push(Item {
                key: usize::MAX,
                y,
                x,
                title: false,
                blocks: vec![block],
            });
        }
    }

    /// What a layout and master pair gives its slides as page furniture, read once per pair.
    fn furniture(&mut self, layout: Option<&str>, master: Option<&str>) -> Result<Rc<Furniture>> {
        let key = (layout.map(str::to_string), master.map(str::to_string));
        if let Some(f) = self.furniture_cache.get(&key) {
            return Ok(f.clone());
        }
        let mut docs = Vec::new();
        for src in [layout, master].into_iter().flatten() {
            if self.pkg.has(src) {
                docs.push(self.pkg.text(src)?);
            }
        }
        let parsed = docs
            .iter()
            .map(|x| parse_xml(x))
            .collect::<Result<Vec<_>>>()?;
        let roots: Vec<Node> = parsed.iter().map(|d| d.root_element()).collect();
        let mut f = Furniture {
            first_hides_master: roots.first().is_some_and(|l| hides_master(*l)),
            ..Furniture::default()
        };
        for (k, root) in roots.iter().enumerate() {
            for sp in boxes(*root) {
                let is_ph = path(sp, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")]).is_some();
                if !is_ph && has_number_field(sp) {
                    if let Some(tb) = child(sp, P, "txBody") {
                        f.boxes.push((k > 0, template(tb)));
                    }
                }
            }
        }
        if let Some(hf) = roots.iter().find_map(|r| child(*r, P, "hf")) {
            for (i, kind) in FURNITURE.iter().enumerate() {
                if matches!(hf.attribute(*kind), Some("0" | "false")) {
                    continue;
                }
                let shape = roots.iter().find_map(|r| {
                    boxes(*r).find(|&sp| {
                        path(sp, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")])
                            .is_some_and(|ph| ph.attribute("type") == Some(*kind))
                    })
                });
                if let (Some(slot), Some(tb)) = (
                    f.placeholders.get_mut(i),
                    shape.and_then(|sp| child(sp, P, "txBody")),
                ) {
                    *slot = Some(template(tb));
                }
            }
        }
        let f = Rc::new(f);
        self.furniture_cache.insert(key, f.clone());
        Ok(f)
    }

    /// The page furniture a slide shows from its layout and master, in this order:
    /// - with `slide_numbers`, text boxes on the layout or master that hold a number field (shown on
    ///   every slide);
    /// - the layout's or master's footer (`ftr`) placeholder, and with `slide_numbers` its date (`dt`)
    ///   and slide-number (`sldNum`) placeholders, each only when the header and footer settings
    ///   (`<p:hf>`, the layout's before the master's) switch it on and the slide has no placeholder of
    ///   that type of its own.
    fn inherited_furniture(
        &mut self,
        sld: Node,
        layout: Option<&str>,
        master: Option<&str>,
        number: i64,
    ) -> Result<Vec<Block>> {
        let f = self.furniture(layout, master)?;
        let mut out = Vec::new();
        if self.slide_numbers {
            for (from_master, t) in &f.boxes {
                // The master's shapes are hidden on slides or layouts that say so.
                if *from_master && (hides_master(sld) || f.first_hides_master) {
                    continue;
                }
                out.push(Block::text(Kind::Paragraph, render(t, Some(number)), None));
            }
        }
        for (kind, t) in FURNITURE.iter().zip(f.placeholders.iter()) {
            let Some(t) = t else { continue };
            if *kind != "ftr" && !self.slide_numbers {
                continue;
            }
            if iter(sld, P, "ph").any(|ph| ph.attribute("type") == Some(*kind)) {
                continue;
            }
            // A footer or date with no words of its own prints nothing; a slide number always prints.
            if *kind != "sldNum" && render(t, None).is_empty() {
                continue;
            }
            out.push(Block::text(Kind::Paragraph, render(t, Some(number)), None));
        }
        Ok(out)
    }

    /// `pres` is the parsed main part.
    pub fn pages(mut self, pres: &roxmltree::Document) -> Result<Vec<Page>> {
        let main = self.main.clone();
        let root = pres.root_element();
        let rels = self.pkg.rels(&main)?;
        let slide_h = child(root, P, "sldSz")
            .map(|s| int_or(s.attribute("cy"), 6858000))
            .unwrap_or(6858000) as f64;
        let slide_w = child(root, P, "sldSz")
            .map(|s| int_or(s.attribute("cx"), 12192000))
            .unwrap_or(12192000) as f64;
        let first_number = int_or(root.attribute("firstSlideNum"), 1);
        let slides: Vec<String> = child(root, P, "sldIdLst")
            .map(|ids| {
                kids(ids)
                    .filter_map(|s| {
                        attr(s, R, "id")
                            .and_then(|rid| rels.get(rid))
                            .map(|r| r.target.clone())
                    })
                    .collect()
            })
            .unwrap_or_default();
        if slides.len() as u64 > self.pkg.limits.max_pages {
            return Err(too_large(format!(
                "Presentation has {} slides; limit is {}",
                slides.len(),
                self.pkg.limits.max_pages
            )));
        }
        if self.marks {
            self.authors = Authors::load(self.pkg, &main);
        }
        let mut pages = Vec::new();
        for (n, part) in slides.iter().enumerate() {
            self.pkg.check_time()?;
            if !self.pkg.has(part) {
                continue;
            }
            if let Some(ranges) = self.only {
                if !ranges.iter().any(|&(a, b)| (a..=b).contains(&(n + 1))) {
                    self.skip_slide(part)?;
                    continue;
                }
            }
            let ssrc = self.pkg.text(part)?;
            let sld = parse_xml(&ssrc)?;
            if !self.hidden && matches!(sld.root_element().attribute("show"), Some("0" | "false")) {
                continue; // hidden slide
            }
            let srels = self.pkg.rels(part)?;
            let layout = self.pkg.rel_of_type(part, "slideLayout")?;
            let master = match &layout {
                Some(l) => self.pkg.rel_of_type(l, "slideMaster")?,
                None => None,
            };
            if self.marks {
                let key = format!(
                    "{}|{}",
                    master.clone().unwrap_or_default(),
                    layout.clone().unwrap_or_default()
                );
                let theme = match self.themes.get(&key) {
                    Some(t) => t.clone(),
                    None => {
                        let base = Theme::load(self.pkg, master.as_deref());
                        let lsrc = layout
                            .as_deref()
                            .filter(|l| self.pkg.has(l))
                            .and_then(|l| self.pkg.text(l).ok());
                        let t = match lsrc.as_ref().and_then(|x| parse_xml(x).ok()) {
                            Some(ldoc) => base.with_override(ldoc.root_element()),
                            None => base,
                        };
                        let t = Rc::new(t);
                        self.themes.insert(key, t.clone());
                        t
                    }
                };
                let theme = if child(sld.root_element(), P, "clrMapOvr").is_some() {
                    Rc::new(theme.with_override(sld.root_element()))
                } else {
                    theme
                };
                self.theme = theme;
            }
            let mut items: Vec<Item> = Vec::new();
            let mut comment_blocks: Vec<Block> = Vec::new();
            if let Some(tree) = path(sld.root_element(), &[(P, "cSld"), (P, "spTree")]) {
                self.shapes(
                    tree,
                    &mut Vec::new(),
                    &srels,
                    layout.as_deref(),
                    master.as_deref(),
                    &mut items,
                    0,
                );
                if self.diagrams != crate::DiagramMode::Off {
                    self.diagrams_on(tree, slide_w, slide_h, &mut items);
                }
                if self.marks {
                    comment_blocks.extend(pm::animation_block(sld.root_element(), tree));
                    comment_blocks.extend(pm::media_blocks(tree, &srels));
                    for (block, key) in pm::read_comments(
                        self.pkg,
                        part,
                        tree,
                        &self.authors,
                        &mut self.comment_total,
                    ) {
                        // The comment's mark sits at the end of the text of the shape it is on.
                        let target = key.and_then(|k| {
                            items.iter_mut().find(|it| it.key == k).and_then(|it| {
                                it.blocks.iter_mut().rev().find(|b| has_text(&b.text))
                            })
                        });
                        if let (Some(b), Some(label)) = (target, &block.label) {
                            let end = b.text.chars().count();
                            b.marks.push(crate::model::TextMark {
                                start: end,
                                end,
                                comment: Some(label.clone()),
                                ..crate::model::TextMark::default()
                            });
                        }
                        comment_blocks.push(block);
                    }
                }
            }
            // Reading order: title first; then rows (shapes whose tops are close), each row left to right
            // (right to left on a right-to-left slide).
            let rtl_slide = rtl_text_of(
                items
                    .iter()
                    .flat_map(|it| it.blocks.iter().map(|b| b.text.as_str())),
            );
            let (mut titles, mut rest): (Vec<Item>, Vec<Item>) =
                items.into_iter().partition(|it| it.title);
            rest.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            let tol = slide_h * 0.04;
            let mut rows: Vec<Vec<Item>> = Vec::new();
            let mut cur: Vec<Item> = Vec::new();
            let mut top: Option<f64> = None;
            for it in rest {
                if top.is_none_or(|t| it.y - t > tol) {
                    if !cur.is_empty() {
                        rows.push(std::mem::take(&mut cur));
                    }
                    top = Some(it.y);
                }
                cur.push(it);
            }
            if !cur.is_empty() {
                rows.push(cur);
            }
            titles.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            let mut ordered = titles;
            for mut row in rows {
                if rtl_slide {
                    row.sort_by(|a, b| b.x.total_cmp(&a.x));
                } else {
                    row.sort_by(|a, b| a.x.total_cmp(&b.x));
                }
                ordered.extend(row);
            }
            let mut blocks: Vec<Block> = ordered.into_iter().flat_map(|it| it.blocks).collect();
            for src in [&layout, &master].into_iter().flatten() {
                // Text boxes drawn on the layout/master show on every slide: emit them once.
                if self.static_seen.contains(src) || !self.pkg.has(src) {
                    continue;
                }
                self.static_seen.insert(src.clone());
                let lsrc = self.pkg.text(src)?;
                let ldoc = parse_xml(&lsrc)?;
                let lrels = self.pkg.rels(src)?;
                if let Some(stree) = path(ldoc.root_element(), &[(P, "cSld"), (P, "spTree")]) {
                    for sp in iter(stree, P, "sp") {
                        if path(sp, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")]).is_some() {
                            continue; // placeholders hold prompt text ("Click to edit..."), never shown as is
                        }
                        if has_number_field(sp) {
                            // A slide number: shown per slide with --slide-numbers; otherwise the box's other
                            // words once, without the field ("‹#›").
                            if !self.slide_numbers {
                                if let Some(t) =
                                    child(sp, P, "txBody").map(|tb| number_text(tb, None))
                                {
                                    if !t.is_empty() {
                                        blocks.push(Block::text(Kind::Paragraph, t, None));
                                    }
                                }
                            }
                            continue;
                        }
                        if let Some(tb) = child(sp, P, "txBody") {
                            blocks.extend(self.paras(tb, &lrels, None, true));
                        }
                    }
                }
            }
            let number = first_number.saturating_add(n as i64);
            blocks.extend(self.inherited_furniture(
                sld.root_element(),
                layout.as_deref(),
                master.as_deref(),
                number,
            )?);
            let notes_part = if self.notes {
                self.pkg.rel_of_type(part, "notesSlide")?
            } else {
                None
            };
            if let Some(notes) = notes_part {
                if self.pkg.has(&notes) {
                    let nsrc = self.pkg.text(&notes)?;
                    let ndoc = parse_xml(&nsrc)?;
                    let empty = Rels::default();
                    for sp in iter(ndoc.root(), P, "sp") {
                        let ph = path(sp, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")]);
                        if ph.and_then(|p| p.attribute("type")) != Some("body") {
                            continue;
                        }
                        if let Some(tb) = child(sp, P, "txBody") {
                            for mut b in self.paras(tb, &empty, None, true) {
                                b.kind = Kind::Note;
                                blocks.push(b);
                            }
                        }
                    }
                }
            }
            blocks.extend(comment_blocks);
            pages.push(Page {
                number: n + 1,
                title: None,
                blocks,
            });
        }
        Ok(pages)
    }
}

/// A table cell paragraph's text: its runs, with equations read as text.
fn cell_para_text(p: Node) -> String {
    let mut s = String::new();
    for r in kids(p) {
        if is(r, A14, "m") {
            s.push_str(&math_text(r));
        } else {
            s.push_str(&join_text(r, A, "t"));
        }
    }
    s
}

/// Shapes in a slide, layout or master's shape tree.
fn boxes<'a, 'i: 'a>(root: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    path(root, &[(P, "cSld"), (P, "spTree")])
        .into_iter()
        .flat_map(|tree| iter(tree, P, "sp"))
}

/// Whether a shape's text holds a slide-number field.
fn has_number_field(sp: Node) -> bool {
    iter(sp, A, "fld").any(|f| f.attribute("type") == Some("slidenum"))
}

/// A text body's text with its slide-number fields filled in (`None`: left out).
fn number_text(tb: Node, number: Option<i64>) -> String {
    render(&template(tb), number)
}

fn template(tb: Node) -> Template {
    iter(tb, A, "p")
        .map(|p| {
            kids(p)
                .filter_map(|r| {
                    if is(r, A, "fld") && r.attribute("type") == Some("slidenum") {
                        Some(Piece::Number)
                    } else if is(r, A, "r") || is(r, A, "fld") {
                        Some(Piece::Text(join_text(r, A, "t")))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}

/// A template's words, with `number` in its slide-number fields (left out when `None`); a template with
/// no words of its own shows just the number.
fn render(t: &Template, number: Option<i64>) -> String {
    let mut s = String::new();
    for p in t {
        for seg in p {
            match seg {
                Piece::Number => {
                    if let Some(n) = number {
                        s.push_str(&n.to_string());
                    }
                }
                Piece::Text(x) => s.push_str(x),
            }
        }
        s.push(' ');
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match number {
        Some(n) if s.is_empty() => n.to_string(),
        _ => s,
    }
}

fn hides_master(n: Node) -> bool {
    matches!(n.attribute("showMasterSp"), Some("0" | "false"))
}
