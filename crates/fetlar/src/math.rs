//! Office Math (OMML) as readable linear text (`Options::marks`): `E=mc^2`, `(a)/(b)`, `√(x)`, `∑_(i=1)^(n) i`.

use crate::pkg::M;
use crate::xml::{attr, child, children, is, kids, text, Node};

/// Deepest formula nesting followed (a hostile file nests without end).
const MAX_DEPTH: usize = 64;

/// The equation as linear text.
pub fn linear(m: Node) -> String {
    let mut out = String::new();
    walk(m, &mut out, 0);
    out.split(crate::util::is_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn part(n: Node, name: &str, depth: usize) -> String {
    let mut s = String::new();
    if let Some(c) = child(n, M, name) {
        walk(c, &mut s, depth + 1);
    }
    s
}

/// Parentheses around anything longer than one character.
fn wrap(s: &str) -> String {
    if s.chars().count() <= 1 {
        s.to_string()
    } else {
        format!("({s})")
    }
}

fn walk(n: Node, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in kids(n) {
        let name = c.tag_name().name();
        if c.tag_name().namespace() != Some(M) {
            continue;
        }
        match name {
            "r" => {
                for t in children(c, M, "t") {
                    out.push_str(text(t));
                }
            }
            "t" => out.push_str(text(c)),
            "f" => {
                let (num, den) = (part(c, "num", depth), part(c, "den", depth));
                out.push_str(&format!("({num})/({den})"));
            }
            "sSup" => out.push_str(&format!(
                "{}^{}",
                wrap(&part(c, "e", depth)),
                wrap(&part(c, "sup", depth))
            )),
            "sSub" => out.push_str(&format!(
                "{}_{}",
                wrap(&part(c, "e", depth)),
                wrap(&part(c, "sub", depth))
            )),
            "sSubSup" => out.push_str(&format!(
                "{}_{}^{}",
                wrap(&part(c, "e", depth)),
                wrap(&part(c, "sub", depth)),
                wrap(&part(c, "sup", depth))
            )),
            "sPre" => out.push_str(&format!(
                "_{}^{}{}",
                wrap(&part(c, "sub", depth)),
                wrap(&part(c, "sup", depth)),
                wrap(&part(c, "e", depth))
            )),
            "rad" => {
                let deg = part(c, "deg", depth);
                let e = part(c, "e", depth);
                if deg.trim().is_empty() {
                    out.push_str(&format!("√({e})"));
                } else {
                    out.push_str(&format!("√[{deg}]({e})"));
                }
            }
            "nary" => {
                let chr = child(c, M, "naryPr")
                    .and_then(|p| child(p, M, "chr"))
                    .and_then(|x| attr(x, M, "val"))
                    .unwrap_or("∫");
                out.push_str(chr);
                let (sub, sup) = (part(c, "sub", depth), part(c, "sup", depth));
                if !sub.is_empty() {
                    out.push_str(&format!("_{}", wrap(&sub)));
                }
                if !sup.is_empty() {
                    out.push_str(&format!("^{}", wrap(&sup)));
                }
                out.push(' ');
                out.push_str(&part(c, "e", depth));
            }
            "d" => {
                let pr = child(c, M, "dPr");
                let ch = |name: &str, default: &'static str| -> String {
                    pr.and_then(|p| child(p, M, name))
                        .and_then(|x| attr(x, M, "val"))
                        .map_or_else(|| default.to_string(), str::to_string)
                };
                let (beg, end, sep) = (ch("begChr", "("), ch("endChr", ")"), ch("sepChr", "|"));
                let items: Vec<String> = children(c, M, "e")
                    .map(|e| {
                        let mut s = String::new();
                        walk(e, &mut s, depth + 1);
                        s
                    })
                    .collect();
                out.push_str(&format!("{beg}{}{end}", items.join(&sep)));
            }
            "func" => {
                let f = part(c, "fName", depth);
                out.push_str(&format!("{}({})", f.trim(), part(c, "e", depth)));
            }
            "acc" => {
                let chr = child(c, M, "accPr")
                    .and_then(|p| child(p, M, "chr"))
                    .and_then(|x| attr(x, M, "val"))
                    .unwrap_or("\u{302}");
                out.push_str(&part(c, "e", depth));
                out.push_str(chr);
            }
            "limLow" => out.push_str(&format!(
                "{}_{}",
                part(c, "e", depth),
                wrap(&part(c, "lim", depth))
            )),
            "limUpp" => out.push_str(&format!(
                "{}^{}",
                part(c, "e", depth),
                wrap(&part(c, "lim", depth))
            )),
            "m" => {
                let rows: Vec<String> = children(c, M, "mr")
                    .map(|r| {
                        children(r, M, "e")
                            .map(|e| {
                                let mut s = String::new();
                                walk(e, &mut s, depth + 1);
                                s
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .collect();
                out.push_str(&format!("[{}]", rows.join("; ")));
            }
            "eqArr" => {
                let rows: Vec<String> = children(c, M, "e")
                    .map(|e| {
                        let mut s = String::new();
                        walk(e, &mut s, depth + 1);
                        s
                    })
                    .collect();
                out.push_str(&rows.join("; "));
            }
            "oMathPara" => {
                walk(c, out, depth + 1);
                out.push(' ');
            }
            "oMath" => {
                walk(c, out, depth + 1);
                out.push(' ');
            }
            // Properties describe the layout, not the formula.
            n if n.ends_with("Pr") => {}
            _ => {
                if !is(c, M, "t") {
                    walk(c, out, depth + 1);
                }
            }
        }
    }
}
