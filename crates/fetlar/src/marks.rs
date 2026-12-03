//! Formatting and annotation marks (`Options::marks`): colour names and the JSON of the mark types.

use crate::model::{CellMark, Change, ChangeKind, Comment, Extra, TextMark};
use serde::ser::{SerializeMap, Serializer};
use serde::Serialize;

/// "ff0000", "#FF0000" or "FFFF0000" (alpha first) -> "FF0000"; None for anything else.
pub(crate) fn rgb(s: &str) -> Option<String> {
    let t = s.trim().trim_start_matches('#');
    let t = if t.len() == 8 { t.get(2..)? } else { t };
    (t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_ascii_uppercase())
}

fn channels(hex: &str) -> Option<(f64, f64, f64)> {
    let c = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .map(|v| f64::from(v) / 255.0)
    };
    Some((c(0)?, c(2)?, c(4)?))
}

/// Hue (0-360), saturation and lightness (0-1) of an RRGGBB colour.
pub(crate) fn hsl(hex: &str) -> Option<(f64, f64, f64)> {
    let (r, g, b) = channels(hex)?;
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-9 {
        return Some((0.0, 0.0, l));
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (max - r).abs() < 1e-9 {
        ((g - b) / d).rem_euclid(6.0)
    } else if (max - g).abs() < 1e-9 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    Some((h * 60.0, s, l))
}

/// Back from hue, saturation and lightness to RRGGBB.
pub(crate) fn from_hsl(h: f64, s: f64, l: f64) -> String {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let byte = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}

/// A plain name for an RRGGBB colour: "red", "amber", "dark green", "light blue", "grey", ...
pub fn color_name(hex: &str) -> Option<String> {
    let (h, s, l) = hsl(hex)?;
    if l > 0.96 {
        return Some("white".into());
    }
    if l < 0.1 {
        return Some("black".into());
    }
    if s < 0.18 {
        return Some(
            if l > 0.8 {
                "light grey"
            } else if l < 0.3 {
                "dark grey"
            } else {
                "grey"
            }
            .into(),
        );
    }
    let base = match h {
        h if !(15.0..345.0).contains(&h) => "red",
        h if h < 40.0 => "orange",
        h if h < 52.0 => "amber",
        h if h < 70.0 => "yellow",
        h if h < 165.0 => "green",
        h if h < 195.0 => "cyan",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        _ => "pink",
    };
    let shade = if l > 0.8 {
        "light "
    } else if l < 0.28 {
        "dark "
    } else {
        ""
    };
    Some(format!("{shade}{base}"))
}

/// A link target safe to put in Markdown or HTML: every character that could end the link or start markup
/// (controls, spaces, quotes, brackets, parentheses, `<`, `>`, backslash, backtick) is percent-encoded.
pub(crate) fn clean_url(u: &str) -> String {
    let mut out = String::with_capacity(u.len());
    for c in u.chars() {
        if c <= ' ' || c.is_control() || "()<>[]|\"'\\`".contains(c) {
            let mut b = [0u8; 4];
            for byte in c.encode_utf8(&mut b).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// "FF0000 red" (hex, then the name when there is one).
pub fn color_label(hex: &str) -> String {
    match color_name(hex) {
        Some(n) => format!("{hex} {n}"),
        None => hex.to_string(),
    }
}

impl Serialize for Change {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry(
            "kind",
            match self.kind {
                ChangeKind::Ins => "ins",
                ChangeKind::Del => "del",
            },
        )?;
        if let Some(a) = &self.author {
            m.serialize_entry("author", a)?;
        }
        if let Some(d) = &self.date {
            m.serialize_entry("date", d)?;
        }
        m.end()
    }
}

impl Serialize for TextMark {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("start", &self.start)?;
        m.serialize_entry("end", &self.end)?;
        m.serialize_entry("text", &self.text)?;
        if let Some(v) = &self.highlight {
            m.serialize_entry("highlight", v)?;
        }
        if let Some(v) = &self.color {
            m.serialize_entry("color", v)?;
            if let Some(n) = color_name(v) {
                m.serialize_entry("color_name", &n)?;
            }
        }
        if let Some(v) = &self.shading {
            m.serialize_entry("shading", v)?;
            if let Some(n) = color_name(v) {
                m.serialize_entry("shading_name", &n)?;
            }
        }
        if self.bold {
            m.serialize_entry("bold", &true)?;
        }
        if self.italic {
            m.serialize_entry("italic", &true)?;
        }
        if let Some(c) = &self.change {
            m.serialize_entry("change", c)?;
        }
        if let Some(c) = &self.comment {
            m.serialize_entry("comment", c)?;
        }
        if let Some(l) = &self.link {
            m.serialize_entry("link", l)?;
        }
        m.end()
    }
}

impl Serialize for CellMark {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("row", &self.row)?;
        m.serialize_entry("col", &self.col)?;
        if let Some(v) = self.fill {
            let v = v.hex();
            m.serialize_entry("fill", &*v)?;
            if let Some(n) = color_name(&v) {
                m.serialize_entry("fill_name", &n)?;
            }
        }
        if let Some(v) = self.color {
            let v = v.hex();
            m.serialize_entry("color", &*v)?;
            if let Some(n) = color_name(&v) {
                m.serialize_entry("color_name", &n)?;
            }
        }
        if let Some(v) = self.rule() {
            m.serialize_entry("rule", v)?;
        }
        if let Some(v) = self.link() {
            m.serialize_entry("link", v)?;
        }
        if !self.comments().is_empty() {
            m.serialize_entry("comments", self.comments())?;
        }
        if !self.marks().is_empty() {
            m.serialize_entry("marks", self.marks())?;
        }
        m.end()
    }
}

impl Serialize for Comment {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("id", &self.label)?;
        if let Some(v) = &self.author {
            m.serialize_entry("author", v)?;
        }
        if let Some(v) = &self.date {
            m.serialize_entry("date", v)?;
        }
        m.serialize_entry("text", &self.text)?;
        if let Some(v) = &self.anchor {
            m.serialize_entry("anchor", v)?;
        }
        if let Some(v) = &self.cell {
            m.serialize_entry("cell", v)?;
        }
        if let Some(v) = &self.reply_to {
            m.serialize_entry("reply_to", v)?;
        }
        m.end()
    }
}

impl Extra {
    /// The annotation as an entry of its block's JSON.
    pub(crate) fn serialize_into<M: SerializeMap>(&self, m: &mut M) -> Result<(), M::Error> {
        match self {
            Extra::Comment(c) => m.serialize_entry("comment", c),
            Extra::Validation {
                range,
                kind,
                options,
                source,
                more,
            } => {
                #[derive(Serialize)]
                struct V<'a> {
                    range: &'a str,
                    kind: &'a str,
                    #[serde(skip_serializing_if = "<[String]>::is_empty")]
                    options: &'a [String],
                    #[serde(skip_serializing_if = "Option::is_none")]
                    source: &'a Option<String>,
                    #[serde(skip_serializing_if = "is_zero")]
                    more: &'a usize,
                }
                fn is_zero(n: &&usize) -> bool {
                    **n == 0
                }
                m.serialize_entry(
                    "validation",
                    &V {
                        range,
                        kind,
                        options,
                        source,
                        more,
                    },
                )
            }
            Extra::Format { range, rule } => {
                #[derive(Serialize)]
                struct F<'a> {
                    range: &'a str,
                    rule: &'a str,
                }
                m.serialize_entry("conditional_format", &F { range, rule })
            }
            Extra::Watermark { text, picture } => {
                #[derive(Serialize)]
                struct W<'a> {
                    text: &'a str,
                    picture: bool,
                }
                m.serialize_entry(
                    "watermark",
                    &W {
                        text,
                        picture: *picture,
                    },
                )
            }
            Extra::Animation { steps } => {
                #[derive(Serialize)]
                struct S<'a> {
                    order: usize,
                    shape: &'a str,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    text: &'a Option<String>,
                    trigger: &'a str,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    paragraph: Option<usize>,
                }
                let v: Vec<S> = steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| S {
                        order: i + 1,
                        shape: &s.shape,
                        text: &s.text,
                        trigger: &s.trigger,
                        paragraph: s.paragraph,
                    })
                    .collect();
                m.serialize_entry("animation", &v)
            }
            Extra::Media(md) => {
                #[derive(Serialize)]
                struct M<'a> {
                    kind: &'a str,
                    target: &'a str,
                    linked: bool,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    alt: &'a Option<String>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    poster: &'a Option<String>,
                }
                m.serialize_entry(
                    "media",
                    &M {
                        kind: &md.kind,
                        target: &md.target,
                        linked: md.linked,
                        alt: &md.alt,
                        poster: &md.poster,
                    },
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_names() {
        assert_eq!(color_name("FF0000").as_deref(), Some("red"));
        assert_eq!(color_name("00B050").as_deref(), Some("green"));
        assert_eq!(color_name("FFC000").as_deref(), Some("amber"));
        assert_eq!(color_name("FFFF00").as_deref(), Some("yellow"));
        assert_eq!(color_name("0070C0").as_deref(), Some("blue"));
        assert_eq!(color_name("C00000").as_deref(), Some("red"));
        assert_eq!(color_name("808080").as_deref(), Some("grey"));
        assert_eq!(color_name("000000").as_deref(), Some("black"));
        assert_eq!(rgb("ffFF0000").as_deref(), Some("FF0000"));
        assert_eq!(rgb("auto"), None);
    }
}
