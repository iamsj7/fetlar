//! What a sheet's formatting and annotations say (`Options::marks`): cell fills and font colours (theme and
//! indexed colours resolved to RRGGBB), notes and threaded comments, data validation lists, hyperlinks, and
//! the conditional formatting that applies to the cached values.

use super::{cell_col, merge_ref};
use crate::chart::parse_float;
use crate::error::Result;
use crate::marks::{from_hsl, hsl, rgb};
use crate::model::{Block, Extra, Kind, Rgb};
use crate::pkg::{parse_xml, Package, A, S};
use crate::util::{has_text, strip};
use crate::xml::{child, children, iter, kids, text, Node};
use rustc_hash::FxHashMap;
use std::collections::HashMap;

/// Cell values kept to evaluate conditional formatting and to resolve lists: at most this many per sheet.
pub(super) const MAX_RAW: usize = 200_000;
/// Hyperlink cells and cells looked at for a list, per sheet.
const MAX_WORK: usize = 200_000;
/// Cells all conditional formatting rules of a sheet may look at together; rules past it are listed, not applied.
const MAX_RULE_WORK: usize = 5_000_000;
/// Cells a hyperlink range is spread over.
const MAX_LINK_CELLS: i64 = 10_000;
/// Options listed for a data validation.
const MAX_OPTIONS: usize = 200;
/// Options taken from a list on another sheet; the rest is counted (`Extra::Validation::more`).
pub(super) const MAX_OTHER_OPTIONS: usize = 100;
/// Lists on other sheets that are looked up in a workbook.
pub(super) const MAX_OTHER_LISTS: usize = 32;

/// The first [`MAX_OTHER_OPTIONS`] values of a range and how many more there are; None when the sheet is not in
/// the workbook.
pub(super) type Listed = Option<(Vec<String>, usize)>;

/// How a list on another sheet is found: a defined name's text, and the displayed values of a range on a sheet.
pub(super) type RangeFn<'a> = dyn FnMut(&str, (i64, i64, i64, i64)) -> Listed + 'a;

pub(super) struct Lookup<'a> {
    pub name: &'a dyn Fn(&str) -> Option<String>,
    pub range: &'a mut RangeFn<'a>,
}

/// A reference "Sheet!A1:A9" or "'My Sheet'!A1:A9" split into the sheet and the range; no sheet for a bare range.
fn split_sheet(r: &str) -> (Option<String>, &str) {
    if let Some(rest) = r.strip_prefix('\'') {
        let mut name = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                    name.push('\'');
                    chars.next();
                    continue;
                }
                let tail = rest.get(i + 1..).unwrap_or_default();
                return match tail.strip_prefix('!') {
                    Some(range) => (Some(name), range),
                    None => (None, r),
                };
            }
            name.push(c);
        }
        return (None, r);
    }
    match r.rsplit_once('!') {
        Some((sheet, range)) => (Some(strip(sheet).to_string()), range),
        None => (None, r),
    }
}

/// Excel's 64 indexed colours.
const INDEXED: [&str; 64] = [
    "000000", "FFFFFF", "FF0000", "00FF00", "0000FF", "FFFF00", "FF00FF", "00FFFF", "000000",
    "FFFFFF", "FF0000", "00FF00", "0000FF", "FFFF00", "FF00FF", "00FFFF", "800000", "008000",
    "000080", "808000", "800080", "008080", "C0C0C0", "808080", "9999FF", "993366", "FFFFCC",
    "CCFFFF", "660066", "FF8080", "0066CC", "CCCCFF", "000080", "FF00FF", "FFFF00", "00FFFF",
    "800080", "800000", "008080", "0000FF", "00CCFF", "CCFFFF", "CCFFCC", "FFFF99", "99CCFF",
    "FF99CC", "CC99FF", "FFCC99", "3366FF", "33CCCC", "99CC00", "FFCC00", "FF9900", "FF6600",
    "666699", "969696", "003366", "339966", "003300", "333300", "993300", "993366", "333399",
    "333333",
];

/// Theme and indexed colours of a workbook.
pub(super) struct Palette {
    /// Theme colours in the order spreadsheet files index them (light 1, dark 1, light 2, dark 2, accents).
    theme: Vec<String>,
    indexed: Vec<String>,
}

impl Palette {
    pub(super) fn load(pkg: &Package, main: &str, styles: Option<Node>) -> Result<Palette> {
        let mut theme: Vec<String> = Vec::new();
        if let Some(part) = pkg.rel_of_type(main, "theme")? {
            if pkg.has(&part) {
                let src = pkg.text(&part)?;
                let doc = parse_xml(&src)?;
                let scheme = iter(doc.root(), A, "clrScheme").next();
                if let Some(scheme) = scheme {
                    let get = |name: &str| -> String {
                        kids(scheme)
                            .find(|c| c.tag_name().name() == name)
                            .and_then(|c| kids(c).next())
                            .and_then(|c| c.attribute("lastClr").or_else(|| c.attribute("val")))
                            .and_then(rgb)
                            .unwrap_or_default()
                    };
                    for n in [
                        "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4",
                        "accent5", "accent6", "hlink", "folHlink",
                    ] {
                        theme.push(get(n));
                    }
                }
            }
        }
        let mut indexed: Vec<String> = INDEXED.iter().map(ToString::to_string).collect();
        if let Some(root) = styles {
            if let Some(list) = crate::xml::iter(root, S, "indexedColors").next() {
                for (i, c) in children(list, S, "rgbColor").enumerate() {
                    if let (Some(slot), Some(v)) =
                        (indexed.get_mut(i), c.attribute("rgb").and_then(rgb))
                    {
                        *slot = v;
                    }
                }
            }
        }
        Ok(Palette { theme, indexed })
    }

    /// A colour element (`<color rgb=.../>`, `theme`, `indexed`, with `tint`) as RRGGBB; None for automatic.
    pub(super) fn resolve(&self, n: Node) -> Option<String> {
        if let Some(v) = n.attribute("rgb") {
            return rgb(v);
        }
        let tint: f64 = n
            .attribute("tint")
            .and_then(|t| t.parse().ok())
            .unwrap_or(0.0);
        if let Some(i) = n.attribute("theme").and_then(|t| t.parse::<usize>().ok()) {
            let base = self.theme.get(i).filter(|c| !c.is_empty())?;
            return Some(apply_tint(base, tint));
        }
        if let Some(i) = n.attribute("indexed").and_then(|t| t.parse::<usize>().ok()) {
            return self.indexed.get(i).map(|c| apply_tint(c, tint));
        }
        None
    }
}

fn apply_tint(hex: &str, tint: f64) -> String {
    if tint.abs() < 1e-6 {
        return hex.to_string();
    }
    let Some((h, s, l)) = hsl(hex) else {
        return hex.to_string();
    };
    let l = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    };
    from_hsl(h, s, l.clamp(0.0, 1.0))
}

/// A fill and a font colour.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct Look {
    pub fill: Option<Rgb>,
    pub color: Option<Rgb>,
}

impl Look {
    pub(super) fn is_empty(&self) -> bool {
        self.fill.is_none() && self.color.is_none()
    }

    fn describe(&self) -> String {
        let mut p = Vec::new();
        if let Some(f) = self.fill {
            p.push(format!("fill {}", crate::marks::color_label(&f.hex())));
        }
        if let Some(c) = self.color {
            p.push(format!("text {}", crate::marks::color_label(&c.hex())));
        }
        p.join(", ")
    }
}

/// Looks of the cell formats (`cellXfs`, by style index) and of the differential formats (`dxfs`).
#[derive(Default)]
pub(super) struct Styles {
    pub xf: Vec<Look>,
    pub dxf: Vec<Look>,
}

fn font_color(font: Node, pal: &Palette) -> Option<String> {
    child(font, S, "color")
        .and_then(|c| pal.resolve(c))
        .filter(|c| c != "000000")
}

pub(super) fn styles(root: Node, pal: &Palette) -> Styles {
    let fonts: Vec<Option<String>> = child(root, S, "fonts")
        .map(|f| children(f, S, "font").map(|f| font_color(f, pal)).collect())
        .unwrap_or_default();
    let fills: Vec<Option<String>> = child(root, S, "fills")
        .map(|f| {
            children(f, S, "fill")
                .map(|f| {
                    let p = child(f, S, "patternFill")?;
                    (p.attribute("patternType") == Some("solid"))
                        .then(|| child(p, S, "fgColor").and_then(|c| pal.resolve(c)))
                        .flatten()
                        .filter(|c| c != "FFFFFF")
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = Styles::default();
    if let Some(xfs) = child(root, S, "cellXfs") {
        for xf in children(xfs, S, "xf") {
            let at = |name: &str| xf.attribute(name).and_then(|v| v.parse::<usize>().ok());
            let rgb = |v: Option<&Option<String>>| v.and_then(|c| Rgb::parse(c.as_deref()?));
            out.xf.push(Look {
                fill: rgb(at("fillId").and_then(|i| fills.get(i))),
                color: rgb(at("fontId").and_then(|i| fonts.get(i))),
            });
        }
    }
    if let Some(dxfs) = child(root, S, "dxfs") {
        for d in children(dxfs, S, "dxf") {
            let fill = child(d, S, "fill")
                .and_then(|f| child(f, S, "patternFill"))
                .and_then(|p| {
                    child(p, S, "bgColor")
                        .and_then(|c| pal.resolve(c))
                        .or_else(|| child(p, S, "fgColor").and_then(|c| pal.resolve(c)))
                });
            let color = child(d, S, "font").and_then(|f| font_color(f, pal));
            out.dxf.push(Look {
                fill: fill.as_deref().and_then(Rgb::parse),
                color: color.as_deref().and_then(Rgb::parse),
            });
        }
    }
    out
}

type Range = (i64, i64, i64, i64);

/// "B2:B10 D5" -> ranges (first row, first column, last row, last column), at most 64.
pub(super) fn ranges(sqref: &str) -> Vec<Range> {
    sqref
        .split_whitespace()
        .take(64)
        .filter_map(merge_ref)
        .collect()
}

fn in_ranges(rs: &[Range], r: i64, c: i64) -> bool {
    rs.iter()
        .any(|&(r0, c0, r1, c1)| (r0..=r1).contains(&r) && (c0..=c1).contains(&c))
}

/// A hyperlink as written in the sheet.
pub(super) struct LinkRaw {
    pub range: String,
    pub rid: Option<String>,
    pub location: Option<String>,
}

/// A cached cell value: the number when it is one, and the text Excel shows.
pub(super) struct Raw {
    pub num: Option<f64>,
    pub text: String,
}

/// A conditional formatting rule as written in the sheet.
pub(super) struct CfRaw {
    pub sqref: String,
    pub typ: String,
    pub op: String,
    pub text: String,
    pub priority: i64,
    pub dxf: Option<usize>,
    pub formulas: Vec<String>,
}

/// A data validation as written in the sheet.
pub(super) struct DvRaw {
    pub typ: String,
    pub op: String,
    pub sqref: String,
    pub f1: String,
    pub f2: String,
}

/// Cells that cells of `links` cover, with the link: an external address or a place in the workbook.
pub(super) fn link_cells(
    links: &[LinkRaw],
    external: impl Fn(&str) -> Option<String>,
) -> Vec<((i64, i64), String)> {
    let mut out = Vec::new();
    for l in links {
        if out.len() >= MAX_WORK {
            break;
        }
        let url = match (&l.rid, &l.location) {
            (Some(rid), _) if external(rid).is_some() => external(rid),
            (_, Some(loc)) if !loc.is_empty() => Some(format!("#{}", crate::marks::clean_url(loc))),
            _ => None,
        };
        let Some(url) = url else { continue };
        for (r0, c0, r1, c1) in ranges(&l.range) {
            if (r1 - r0 + 1).saturating_mul(c1 - c0 + 1) > MAX_LINK_CELLS {
                continue;
            }
            for r in r0..=r1 {
                for c in c0..=c1 {
                    out.push(((r, c), url.clone()));
                }
            }
        }
    }
    out
}

/// A constant operand: a number or a quoted text.
fn constant(f: &str) -> Option<Raw> {
    let f = strip(f);
    if let Some(t) = f.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        return Some(Raw {
            num: None,
            text: t.replace("\"\"", "\""),
        });
    }
    parse_float(f).map(|n| Raw {
        num: Some(n),
        text: f.to_string(),
    })
}

/// The cell a reference names.
fn cell_ref(f: &str) -> Option<CellRef> {
    let f = strip(f);
    let (col_abs, rest) = match f.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, f),
    };
    let letters = rest.chars().take_while(char::is_ascii_alphabetic).count();
    let (l, rest) = rest.split_at_checked(letters)?;
    let (row_abs, digits) = match rest.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    if l.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || digits.is_empty() {
        return None;
    }
    let col = cell_col(format!("{l}1").as_bytes());
    let row: i64 = digits.parse().ok().filter(|r| *r >= 1)?;
    (col >= 0).then_some((col_abs, col, row_abs, row - 1))
}

/// Compare two values the way Excel does: numbers before text, text without regard to case.
fn compare(a: &Raw, b: &Raw) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.num, b.num) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.text.to_lowercase().cmp(&b.text.to_lowercase()),
    }
}

fn holds(op: &str, v: &Raw, a: &Raw, b: Option<&Raw>) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let c = compare(v, a);
    match op {
        "lessThan" | "<" => c == Less,
        "lessThanOrEqual" | "<=" => c != Greater,
        "equal" | "=" => c == Equal,
        "notEqual" | "<>" => c != Equal,
        "greaterThanOrEqual" | ">=" => c != Less,
        "greaterThan" | ">" => c == Greater,
        "between" | "notBetween" => {
            let inside = b.is_some_and(|b| c != Less && compare(v, b) != Greater);
            inside == (op == "between")
        }
        _ => false,
    }
}

/// The effect of the rules that apply, per cell, and the rules that could not be applied.
#[derive(Default)]
pub(super) struct CfOut {
    pub cells: FxHashMap<(i64, i64), (Look, String)>,
    pub listed: Vec<(String, String)>,
}

/// Apply the rules that can be decided from cached values (`cellIs`, text rules and simple comparison
/// formulas); the others are listed. Rules apply in priority order and the first to set a fill or colour wins.
pub(super) fn conditional(
    mut rules: Vec<CfRaw>,
    raw: &FxHashMap<(i64, i64), Raw>,
    dxf: &[Look],
    complete: bool,
    over_time: &dyn Fn() -> bool,
) -> CfOut {
    rules.sort_by_key(|r| r.priority);
    let mut out = CfOut::default();
    // Cells looked at so far, and whether the budget (work or time) is spent.
    let mut work = 0usize;
    let mut spent = false;
    for rule in &rules {
        let look = rule
            .dxf
            .and_then(|i| dxf.get(i))
            .cloned()
            .unwrap_or_default();
        let rs = ranges(&rule.sqref);
        // A rule looks at the cells in its ranges or at every stored cell, whichever is fewer.
        let cost = range_cells(&rs).min(raw.len());
        if !spent && (work.saturating_add(cost) > MAX_RULE_WORK || over_time()) {
            spent = true;
        }
        let mut ctx = Work {
            work: &mut work,
            spent: &mut spent,
            over_time,
        };
        let f = |i: usize| rule.formulas.get(i).map(String::as_str).unwrap_or("");
        let decided = complete
            && !*ctx.spent
            && match rule.typ.as_str() {
                "cellIs" => {
                    let (a, b) = (constant(f(0)), constant(f(1)));
                    match a {
                        Some(a)
                            if rule.op != "between" && rule.op != "notBetween" || b.is_some() =>
                        {
                            let desc =
                                format!("cellIs {} {}", rule.op, rule.formulas.join(" and "));
                            apply(&mut out, raw, &rs, &look, &desc, &mut ctx, |v, _| {
                                holds(&rule.op, v, &a, b.as_ref())
                            });
                            true
                        }
                        _ => false,
                    }
                }
                "containsText" | "notContainsText" | "beginsWith" | "endsWith" => {
                    let needle = rule.text.to_lowercase();
                    let typ = rule.typ.clone();
                    let desc = format!("{} \"{}\"", rule.typ, rule.text);
                    apply(&mut out, raw, &rs, &look, &desc, &mut ctx, |v, _| {
                        let t = v.text.to_lowercase();
                        match typ.as_str() {
                            "containsText" => t.contains(&needle),
                            "notContainsText" => !t.contains(&needle),
                            "beginsWith" => t.starts_with(&needle),
                            _ => t.ends_with(&needle),
                        }
                    });
                    true
                }
                "expression" => match (rs.first(), expression(f(0))) {
                    (Some(&(br, bc, _, _)), Some((lhs, op, rhs))) => {
                        let desc = format!("expression {}", strip(f(0)));
                        apply(&mut out, raw, &rs, &look, &desc, &mut ctx, |_, (r, c)| {
                            let at = |t: &CellRef| {
                                let col = if t.0 { t.1 } else { t.1 + (c - bc) };
                                let row = if t.2 { t.3 } else { t.3 + (r - br) };
                                raw.get(&(row, col)).map_or(
                                    Raw {
                                        num: Some(0.0),
                                        text: String::new(),
                                    },
                                    |v| Raw {
                                        num: v.num,
                                        text: v.text.clone(),
                                    },
                                )
                            };
                            let left = at(&lhs);
                            match &rhs {
                                Operand::Const(k) => holds(&op, &left, k, None),
                                Operand::Cell(t) => holds(&op, &left, &at(t), None),
                            }
                        });
                        true
                    }
                    _ => false,
                },
                _ => false,
            };
        if !decided {
            let mut d = rule.typ.clone();
            if !rule.op.is_empty() {
                d.push(' ');
                d.push_str(&rule.op);
            }
            if !rule.text.is_empty() {
                d.push_str(&format!(" \"{}\"", rule.text));
            }
            for f in &rule.formulas {
                d.push(' ');
                d.push_str(strip(f));
            }
            if !look.is_empty() {
                d.push_str(&format!(" ({})", look.describe()));
            }
            if complete && spent {
                d.push_str(" [not applied: too much work for the time budget]");
            }
            out.listed.push((rule.sqref.clone(), d));
        }
    }
    out
}

/// A cell reference in a formula: absolute column, column, absolute row, row (0-based).
type CellRef = (bool, i64, bool, i64);

enum Operand {
    Const(Raw),
    Cell(CellRef),
}

/// `$B2>100`, `B2="Done"`, `A1<>B1`: a cell compared with a constant or another cell.
fn expression(f: &str) -> Option<(CellRef, String, Operand)> {
    let f = strip(f).trim_start_matches('=');
    let b = f.as_bytes();
    let mut in_text = false;
    let mut at = None;
    for (i, ch) in b.iter().enumerate() {
        match ch {
            b'"' => in_text = !in_text,
            b'<' | b'>' | b'=' if !in_text => {
                at = Some(i);
                break;
            }
            _ => {}
        }
    }
    let i = at?;
    let two = f.get(i..i + 2).filter(|o| matches!(*o, "<=" | ">=" | "<>"));
    let op = two.unwrap_or_else(|| f.get(i..i + 1).unwrap_or(""));
    let lhs = cell_ref(f.get(..i)?)?;
    let rest = f.get(i + op.len()..)?;
    let rhs = match constant(rest) {
        Some(k) => Operand::Const(k),
        None => Operand::Cell(cell_ref(rest)?),
    };
    Some((lhs, op.to_string(), rhs))
}

/// Cells in `rs` (saturating).
fn range_cells(rs: &[Range]) -> usize {
    rs.iter().fold(0usize, |n, &(r0, c0, r1, c1)| {
        let rows = usize::try_from((r1 - r0).saturating_add(1).max(0)).unwrap_or(usize::MAX);
        let cols = usize::try_from((c1 - c0).saturating_add(1).max(0)).unwrap_or(usize::MAX);
        n.saturating_add(rows.saturating_mul(cols))
    })
}

/// The work a sheet's rules may still do.
struct Work<'a> {
    work: &'a mut usize,
    spent: &'a mut bool,
    over_time: &'a dyn Fn() -> bool,
}

impl Work<'_> {
    /// One more cell looked at; false once the budget or the time is spent.
    fn tick(&mut self) -> bool {
        *self.work += 1;
        if *self.work > MAX_RULE_WORK || (*self.work).is_multiple_of(1024) && (self.over_time)() {
            *self.spent = true;
        }
        !*self.spent
    }
}

fn apply(
    out: &mut CfOut,
    raw: &FxHashMap<(i64, i64), Raw>,
    rs: &[Range],
    look: &Look,
    desc: &str,
    ctx: &mut Work,
    hit: impl Fn(&Raw, (i64, i64)) -> bool,
) {
    if look.is_empty() {
        return;
    }
    let set = |out: &mut CfOut, r: i64, c: i64, v: &Raw| {
        if hit(v, (r, c)) {
            let e = out
                .cells
                .entry((r, c))
                .or_insert_with(|| (Look::default(), desc.to_string()));
            if e.0.fill.is_none() {
                e.0.fill = look.fill;
            }
            if e.0.color.is_none() {
                e.0.color = look.color;
            }
        }
    };
    if range_cells(rs) < raw.len() {
        // Small ranges: look at their cells only.
        for &(r0, c0, r1, c1) in rs {
            for r in r0..=r1 {
                for c in c0..=c1 {
                    if !ctx.tick() {
                        return;
                    }
                    if let Some(v) = raw.get(&(r, c)) {
                        set(out, r, c, v);
                    }
                }
            }
        }
    } else {
        for (&(r, c), v) in raw {
            if !ctx.tick() {
                return;
            }
            if in_ranges(rs, r, c) {
                set(out, r, c, v);
            }
        }
    }
}

/// Data validations as note blocks: for a list the allowed options (a list typed into the validation, or the
/// cells of a range on this sheet; a list that lives on another sheet is named, not expanded).
pub(super) fn validations(
    pkg: &Package,
    dvs: &[DvRaw],
    raw: &FxHashMap<(i64, i64), Raw>,
    sheet: &str,
    lookup: &mut Lookup,
) -> Vec<Block> {
    let mut out = Vec::new();
    // Cells looked at for all lists of the sheet together.
    let mut looked = 0usize;
    for d in dvs {
        let typ = if d.typ.is_empty() { "any" } else { &d.typ };
        if typ == "any" {
            continue;
        }
        let range = d.sqref.split_whitespace().collect::<Vec<_>>().join(" ");
        let f1 = strip(&d.f1).trim_start_matches('=').to_string();
        let (mut options, mut source): (Vec<String>, Option<String>) = (Vec::new(), None);
        let mut more = 0usize;
        let text = if typ == "list" {
            if let Some(lit) = f1.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
                options = lit.split(',').map(|o| strip(o).to_string()).collect();
            } else if !f1.is_empty() {
                // A defined name stands for the reference it holds.
                let target = if split_sheet(&f1).0.is_none() && merge_ref(&f1).is_none() {
                    (lookup.name)(&f1).unwrap_or_else(|| f1.clone())
                } else {
                    f1.clone()
                };
                let (sh, rng) = match split_sheet(&target) {
                    (Some(s), r) => (s, r.to_string()),
                    (None, r) => (sheet.to_string(), r.to_string()),
                };
                match merge_ref(&rng) {
                    Some((r0, c0, r1, c1)) if sh.eq_ignore_ascii_case(sheet) => {
                        'cells: for r in r0..=r1 {
                            for c in c0..=c1 {
                                looked += 1;
                                if looked > MAX_WORK
                                    || (looked.is_multiple_of(1024) && pkg.over_time())
                                {
                                    break 'cells;
                                }
                                if let Some(v) = raw.get(&(r, c)).filter(|v| has_text(&v.text)) {
                                    options.push(v.text.clone());
                                }
                                if options.len() >= MAX_OPTIONS {
                                    break 'cells;
                                }
                            }
                        }
                    }
                    // Another sheet of this workbook (not another workbook, `[1]Lists`).
                    Some(range) if !sh.starts_with('[') => {
                        if let Some((o, m)) = (lookup.range)(&sh, range) {
                            options = o;
                            more = m;
                        }
                    }
                    _ => {}
                }
                source = Some(f1.clone());
            }
            options.truncate(MAX_OPTIONS);
            match (options.is_empty(), &source) {
                (false, _) => {
                    let mut t = format!("Dropdown {range}: {}", options.join(" | "));
                    if more > 0 {
                        t.push_str(&format!(" … (+{more})"));
                    }
                    t
                }
                (true, Some(s)) => format!("Dropdown {range}: from {s}"),
                (true, None) => continue,
            }
        } else {
            let mut t = format!("Validation {range}: {typ}");
            if !d.op.is_empty() {
                t.push(' ');
                t.push_str(&d.op);
            }
            for f in [&d.f1, &d.f2] {
                if has_text(f) {
                    t.push(' ');
                    t.push_str(strip(f));
                }
            }
            t
        };
        out.push(Block::annotation(
            Kind::Note,
            text,
            Extra::Validation {
                range,
                kind: typ.to_string(),
                options,
                source,
                more,
            },
        ));
    }
    out
}

/// A note or threaded comment as written.
pub(super) struct RawComment {
    pub cell: String,
    pub author: Option<String>,
    pub date: Option<String>,
    pub text: String,
    pub id: Option<String>,
    pub parent: Option<String>,
}

/// Display names of the people who wrote threaded comments.
pub(super) fn persons(pkg: &Package, main: &str) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    if let Some(part) = pkg.rel_of_type(main, "person")? {
        if pkg.has(&part) {
            let src = pkg.text(&part)?;
            let doc = parse_xml(&src)?;
            for p in iter(
                doc.root(),
                "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments",
                "person",
            ) {
                if let (Some(id), Some(name)) = (p.attribute("id"), p.attribute("displayName")) {
                    out.insert(id.to_string(), name.to_string());
                }
            }
        }
    }
    Ok(out)
}

const TC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";

fn plain(n: Node) -> String {
    // Rich text runs (`r/t`) and plain text (`t`); phonetic guides are not the text.
    let mut s = String::new();
    for t in iter(n, S, "t") {
        let phonetic = t
            .ancestors()
            .skip(1)
            .take_while(|a| *a != n)
            .any(|a| a.tag_name().name() == "rPh");
        if !phonetic {
            s.push_str(text(t));
        }
    }
    s
}

/// The notes and threaded comments of a sheet, threaded ones first for the cells that have them.
pub(super) fn comments(
    pkg: &Package,
    part: &str,
    people: &HashMap<String, String>,
) -> Result<Vec<RawComment>> {
    let mut out: Vec<RawComment> = Vec::new();
    let mut threaded_cells: Vec<String> = Vec::new();
    if let Some(tp) = pkg.rel_of_type(part, "threadedComment")? {
        if pkg.has(&tp) {
            let src = pkg.text(&tp)?;
            let doc = parse_xml(&src)?;
            for c in iter(doc.root(), TC, "threadedComment") {
                let Some(cell) = c.attribute("ref") else {
                    continue;
                };
                let body = children(c, TC, "text").next().map(text).unwrap_or("");
                threaded_cells.push(cell.to_string());
                out.push(RawComment {
                    cell: cell.to_string(),
                    author: c.attribute("personId").and_then(|p| people.get(p)).cloned(),
                    date: c.attribute("dT").map(str::to_string),
                    text: strip(body).to_string(),
                    id: c.attribute("id").map(str::to_string),
                    parent: c.attribute("parentId").map(str::to_string),
                });
            }
        }
    }
    if let Some(cp) = pkg.rel_of_type(part, "comments")? {
        if pkg.has(&cp) {
            let src = pkg.text(&cp)?;
            let doc = parse_xml(&src)?;
            let authors: Vec<String> = iter(doc.root(), S, "author")
                .map(|a| text(a).to_string())
                .collect();
            for c in iter(doc.root(), S, "comment") {
                let Some(cell) = c.attribute("ref") else {
                    continue;
                };
                let body = child(c, S, "text").map(plain).unwrap_or_default();
                // The note Excel keeps beside a threaded comment says to open it in a newer Excel.
                if body.starts_with("[Threaded comment]")
                    || (threaded_cells.iter().any(|t| t == cell)
                        && body.contains("Threaded comment"))
                {
                    continue;
                }
                let author = c
                    .attribute("authorId")
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| authors.get(i))
                    .filter(|a| has_text(a))
                    .cloned();
                // Excel writes "Author:" and a line break before the note's own text.
                let body = match &author {
                    Some(a) => body
                        .strip_prefix(&format!("{a}:"))
                        .map_or(body.clone(), |r| r.trim_start().to_string()),
                    None => body,
                };
                out.push(RawComment {
                    cell: cell.to_string(),
                    author,
                    date: None,
                    text: strip(&body).to_string(),
                    id: None,
                    parent: None,
                });
            }
        }
    }
    Ok(out)
}
