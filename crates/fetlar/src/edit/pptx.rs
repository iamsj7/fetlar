//! Editing PowerPoint files: text in slides, tables and speaker notes is replaced in the runs, with the
//! formatting of the run the match starts in. The format has no tracked changes.

use super::runs::{self, RunText};
use super::xmlx::{check_text, close_tag, esc_text, is, open_tag, raw, splice, text_of};
use super::{Applied, Ctx, Edit};
use crate::error::{invalid, Result};
use crate::pkg::{parse_xml, A, MC, P, R};
use roxmltree::Node;
use std::ops::Range;

struct Leaf<'a, 'i> {
    node: Node<'a, 'i>,
    text: String,
    rpr: Option<&'a str>,
}

enum Item<'a, 'i> {
    Leaf(Leaf<'a, 'i>),
    Barrier,
}

/// The runs of a paragraph: text runs, and line breaks and fields that a match cannot cross.
fn scan<'a, 'i>(src: &'a str, p: Node<'a, 'i>) -> Vec<Item<'a, 'i>> {
    let mut out = Vec::new();
    for c in p.children().filter(Node::is_element) {
        if c.tag_name().namespace() != Some(A) {
            continue;
        }
        match c.tag_name().name() {
            "r" => {
                let mut t = None;
                let mut rpr = None;
                let mut other = false;
                for k in c.children().filter(Node::is_element) {
                    if is(&k, A, "rPr") {
                        rpr = Some(k);
                    } else if is(&k, A, "t") && t.is_none() {
                        t = Some(k);
                    } else {
                        other = true;
                    }
                }
                match (t, other) {
                    (_, true) => out.push(Item::Barrier),
                    (Some(t), false) => out.push(Item::Leaf(Leaf {
                        node: c,
                        text: text_of(&t),
                        rpr: rpr.map(|n| raw(src, &n)),
                    })),
                    (None, false) => {}
                }
            }
            "br" | "fld" => out.push(Item::Barrier),
            _ => {}
        }
    }
    out
}

fn run_texts<'a>(items: &'a [Item]) -> Vec<RunText<'a>> {
    items
        .iter()
        .map(|i| match i {
            Item::Leaf(l) => RunText::Text(l.text.as_str()),
            Item::Barrier => RunText::Barrier,
        })
        .collect()
}

/// A slide or a notes page in the scope of an edit.
struct Target {
    part: String,
    label: String,
}

fn slides(ctx: &Ctx, main: &str) -> Result<Vec<String>> {
    let text = String::from_utf8_lossy(&ctx.pkg.read(main)?).into_owned();
    let doc = parse_xml(&text)?;
    let rels = ctx.pkg.rels(main)?;
    let mut out = Vec::new();
    for s in doc.descendants().filter(|n| is(n, P, "sldId")) {
        let rid = s.attribute((R, "id")).unwrap_or("");
        if let Some(r) = rels
            .get(rid)
            .filter(|r| !r.external && ctx.pkg.has(&r.target))
        {
            out.push(r.target.clone());
        }
    }
    Ok(out)
}

fn targets(
    ctx: &Ctx,
    all: &[String],
    slide: Option<usize>,
    notes: bool,
    n: usize,
) -> Result<Vec<Target>> {
    let picked: Vec<(usize, &String)> = match slide {
        Some(k) => vec![(
            k,
            all.get(k - 1).ok_or_else(|| {
                invalid(format!(
                    "Edit {n}: the presentation has {} slides, not {k}",
                    all.len()
                ))
            })?,
        )],
        None => all.iter().enumerate().map(|(i, s)| (i + 1, s)).collect(),
    };
    let mut out = Vec::new();
    for (k, part) in picked {
        if !notes {
            out.push(Target {
                part: part.clone(),
                label: format!("slide {k}"),
            });
        }
        if let Some(np) = ctx.pkg.rel_of_type(part, "notesSlide")? {
            if ctx.pkg.has(&np) {
                out.push(Target {
                    part: np,
                    label: format!("slide {k} notes"),
                });
            }
        }
    }
    Ok(out)
}

pub(super) fn apply(ctx: &mut Ctx, edits: &[Edit]) -> Result<()> {
    let main = ctx
        .pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not a PowerPoint file (no presentation part)"))?;
    let all = slides(ctx, &main)?;
    for (i, e) in edits.iter().enumerate() {
        ctx.tick()?;
        let n = i + 1;
        let Edit::Replace {
            find,
            with,
            expect,
            slide,
            notes,
        } = e
        else {
            return Err(invalid(format!(
                "Edit {n}: only \"replace\" edits apply to PowerPoint"
            )));
        };
        check_text(with, &format!("Edit {n}: the new text"))?;
        if find.contains('\0') {
            return Err(invalid(format!(
                "Edit {n}: the text to find has a NUL character"
            )));
        }
        let scope = targets(ctx, &all, *slide, *notes, n)?;
        let mut total = 0;
        let mut found: Vec<(&Target, usize, String)> = Vec::new();
        for t in &scope {
            let (count, text) = replace_part(ctx, &t.part, find, with)?;
            total += count;
            if let Some(text) = text {
                found.push((t, count, text));
            }
        }
        if total == 0 {
            return Err(invalid(format!(
                "Edit {n}: no match for \"{}\" (matching is exact, case-sensitive, within one paragraph)",
                find.chars().take(60).collect::<String>()
            )));
        }
        if let Some(e) = expect.filter(|e| *e != total) {
            return Err(invalid(format!(
                "Edit {n}: expected {e} matches of \"{}\" but found {total}; nothing was changed",
                find.chars().take(60).collect::<String>()
            )));
        }
        let mut where_ = Vec::new();
        for (t, _, text) in found {
            where_.push(t.label.clone());
            ctx.put(&t.part, text)?;
        }
        ctx.applied.push(Applied {
            edit: n,
            location: where_.join("; "),
            count: total,
        });
    }
    Ok(())
}

/// Replace in one slide or notes page; returns the number of matches and the new text of the part (`None`
/// when nothing matched).
fn replace_part(
    ctx: &mut Ctx,
    part: &str,
    find: &str,
    with: &str,
) -> Result<(usize, Option<String>)> {
    let src = ctx.text(part)?;
    let doc = ctx.parse(part, &src)?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut count = 0;
    for (k, p) in doc
        .descendants()
        .filter(|n| is(n, A, "p"))
        .filter(|n| !n.ancestors().any(|a| is(&a, MC, "Fallback")))
        .enumerate()
    {
        if k % 64 == 0 {
            ctx.tick()?;
        }
        let items = scan(&src, p);
        let spans = runs::find_in_runs(&run_texts(&items), find);
        if spans.is_empty() {
            continue;
        }
        count += spans.len();
        for (idx, item) in items.iter().enumerate() {
            let Item::Leaf(leaf) = item else { continue };
            let Some(t) = runs::plain(&leaf.text, idx, &spans, with) else {
                continue;
            };
            let xml = if t.is_empty() {
                String::new()
            } else {
                format!(
                    "{}{}<a:t>{}</a:t>{}",
                    open_tag(&src, &leaf.node),
                    leaf.rpr.unwrap_or(""),
                    esc_text(&t),
                    close_tag(&src, &leaf.node)
                )
            };
            edits.push((leaf.node.range(), xml));
        }
    }
    Ok((count, (count > 0).then(|| splice(&src, edits))))
}
