//! Lists: bullets, numbers, multilevel and legal numbering, Arabic numbering.

use super::format::{check_id, RunFormat};
use super::types::{str_el, val_el, Align, Fonts, Length, NumberFormat};
use super::xml::{attr, num_i, DECL};
use crate::error::{invalid, Result};

/// What follows the number of a list item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Suffix {
    #[default]
    Tab,
    Space,
    Nothing,
}

/// One level of a list.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ListLevel {
    pub format: NumberFormat,
    /// The label: `%1.` shows the level's own number and a dot, `%1.%2` a two-part number, and for a bullet
    /// the bullet character.
    pub text: String,
    pub start: u32,
    /// Where the label sits in the space before the text.
    pub align: Align,
    /// Indent of the whole item (from the leading edge: the left, or the right in right-to-left text).
    pub indent: Length,
    /// How far the label hangs out left of the item's text.
    pub hanging: Length,
    pub suffix: Suffix,
    /// Show the number in decimal even where the format of this level is not (legal numbering: 1.1.1).
    pub legal: bool,
    /// Restart numbering after this higher level (0-based); `None` is Word's default (after any higher
    /// level), `Some(None)` is never restart.
    pub restart_after: Option<Option<u8>>,
    /// Formatting of the label (for a bullet, its font).
    pub run: RunFormat,
    /// A paragraph style that belongs to this level (headings in a numbered outline).
    pub style: Option<String>,
}

impl ListLevel {
    pub fn new(format: NumberFormat, text: &str) -> ListLevel {
        ListLevel {
            format,
            text: text.into(),
            start: 1,
            align: Align::Left,
            indent: Length(720),
            hanging: Length(360),
            suffix: Suffix::Tab,
            legal: false,
            restart_after: None,
            run: RunFormat::default(),
            style: None,
        }
    }
    #[must_use]
    pub fn start(mut self, n: u32) -> Self {
        self.start = n;
        self
    }
    #[must_use]
    pub fn indent(mut self, indent: Length, hanging: Length) -> Self {
        self.indent = indent;
        self.hanging = hanging;
        self
    }
    #[must_use]
    pub fn suffix(mut self, s: Suffix) -> Self {
        self.suffix = s;
        self
    }
    #[must_use]
    pub fn run(mut self, r: RunFormat) -> Self {
        self.run = r;
        self
    }
    #[must_use]
    pub fn legal(mut self) -> Self {
        self.legal = true;
        self
    }
    #[must_use]
    pub fn style(mut self, id: &str) -> Self {
        self.style = Some(id.into());
        self
    }

    fn check(&self, idx: usize) -> Result<()> {
        if self.text.chars().count() > 255 {
            return Err(invalid("A list label is at most 255 characters"));
        }
        let max = idx + 1;
        let mut chars = self.text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%' {
                match chars.peek().and_then(|d| d.to_digit(10)) {
                    Some(d) if d >= 1 && (d as usize) <= max => {
                        chars.next();
                    }
                    Some(d) if (1..=9).contains(&d) => {
                        return Err(invalid(format!(
                            "The label of level {} refers to level {d}, which comes after it",
                            idx + 1
                        )));
                    }
                    _ => {}
                }
            }
        }
        if self.format != NumberFormat::Bullet
            && self.format != NumberFormat::None
            && !self.text.contains('%')
        {
            return Err(invalid(
                "A numbered level's label needs a number placeholder such as %1",
            ));
        }
        if let Some(s) = &self.style {
            check_id(s)?;
        }
        if self.indent.0 < 0 || self.hanging.0 < 0 || self.hanging.0 > self.indent.0.max(31_680) {
            return Err(invalid("A list indent is 0 to 22 inches"));
        }
        self.run.check()
    }
}

/// A list definition: up to nine levels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ListDef {
    pub levels: Vec<ListLevel>,
    pub name: Option<String>,
    /// Levels build on each other (1, 1.1, 1.1.1) rather than being independent.
    pub multilevel: bool,
}

impl ListDef {
    pub fn new(levels: Vec<ListLevel>) -> ListDef {
        ListDef {
            levels,
            name: None,
            multilevel: true,
        }
    }
    #[must_use]
    pub fn name(mut self, n: &str) -> Self {
        self.name = Some(n.into());
        self
    }

    /// Bullets: a round bullet, then a circle, then a square, repeating, nine levels.
    pub fn bullets() -> ListDef {
        let sym = [
            ("\u{F0B7}", "Symbol"),
            ("o", "Courier New"),
            ("\u{F0A7}", "Wingdings"),
        ];
        ListDef::new(
            (0..9)
                .map(|i| {
                    let (c, f) = sym.get(i % 3).copied().unwrap_or(("\u{F0B7}", "Symbol"));
                    ListLevel::new(NumberFormat::Bullet, c)
                        .indent(Length(720 * (i as i32 + 1)), Length(360))
                        .run(RunFormat::default().fonts(Fonts {
                            ascii: Some(f.into()),
                            h_ansi: Some(f.into()),
                            east_asia: None,
                            cs: Some(f.into()),
                        }))
                })
                .collect(),
        )
    }

    /// Numbered like Word's default: 1. a. i. then again, nine levels.
    pub fn numbered() -> ListDef {
        let f = [
            NumberFormat::Decimal,
            NumberFormat::LowerLetter,
            NumberFormat::LowerRoman,
        ];
        ListDef::new(
            (0..9)
                .map(|i| {
                    let fmt = f.get(i % 3).copied().unwrap_or(NumberFormat::Decimal);
                    ListLevel::new(fmt, &format!("%{}.", i + 1))
                        .indent(Length(720 * (i as i32 + 1)), Length(360))
                })
                .collect(),
        )
    }

    /// Every level in one number format: `1.`, `2.` (or أ، ب with `ArabicAbjad`, ١ ٢ with `HindiNumbers`).
    pub fn numbered_in(fmt: NumberFormat) -> ListDef {
        ListDef::new(
            (0..9)
                .map(|i| {
                    ListLevel::new(fmt, &format!("%{}.", i + 1))
                        .indent(Length(720 * (i + 1)), Length(360))
                })
                .collect(),
        )
    }

    /// Legal numbering: 1, 1.1, 1.1.1 and so on, nine levels.
    pub fn legal() -> ListDef {
        ListDef::new(
            (0..9)
                .map(|i| {
                    let text = (1..=i + 1)
                        .map(|n| format!("%{n}"))
                        .collect::<Vec<_>>()
                        .join(".");
                    let mut l = ListLevel::new(NumberFormat::Decimal, &text)
                        .indent(Length(432 + 144 * i), Length(432 + 144 * i));
                    if i > 0 {
                        l.legal = true;
                    }
                    l
                })
                .collect(),
        )
    }

    /// The label the paragraph at `level` (0-based) shows when the counts of the levels are `counts` (the
    /// count of level 0 first; missing counts are the level's start): `1.2.3`, `Chapter 4`, `A.`.
    pub fn label(&self, level: usize, counts: &[u32]) -> String {
        let Some(l) = self.levels.get(level) else {
            return String::new();
        };
        let mut out = String::new();
        let mut chars = l.text.chars().peekable();
        while let Some(c) = chars.next() {
            let digit = if c == '%' {
                chars.peek().and_then(|d| d.to_digit(10))
            } else {
                None
            };
            match digit {
                Some(d) if (1..=9).contains(&d) => {
                    chars.next();
                    let i = d as usize - 1;
                    let Some(own) = self.levels.get(i) else {
                        continue;
                    };
                    let n = counts.get(i).copied().unwrap_or(own.start);
                    let fmt = if l.legal && own.format != NumberFormat::Bullet {
                        "decimal"
                    } else {
                        own.format.xml()
                    };
                    out.push_str(&crate::lists::fmt_num(i64::from(n), fmt));
                }
                _ => out.push(c),
            }
        }
        out
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.levels.is_empty() || self.levels.len() > 9 {
            return Err(invalid("A list has 1 to 9 levels"));
        }
        for (i, l) in self.levels.iter().enumerate() {
            l.check(i)?;
        }
        Ok(())
    }

    fn write_abstract(&self, o: &mut Vec<u8>, id: u32) {
        o.extend_from_slice(b"<w:abstractNum w:abstractNumId=\"");
        num_i(o, i64::from(id));
        o.extend_from_slice(b"\">");
        str_el(
            o,
            "multiLevelType",
            if self.levels.len() == 1 {
                "singleLevel"
            } else if self.multilevel {
                "multilevel"
            } else {
                "hybridMultilevel"
            },
        );
        if let Some(n) = &self.name {
            str_el(o, "name", n);
        }
        for (i, l) in self.levels.iter().enumerate() {
            o.extend_from_slice(b"<w:lvl w:ilvl=\"");
            num_i(o, i as i64);
            o.extend_from_slice(b"\">");
            val_el(o, "start", i64::from(l.start));
            str_el(o, "numFmt", l.format.xml());
            match l.restart_after {
                Some(Some(h)) => val_el(o, "lvlRestart", i64::from(h) + 1),
                Some(None) => val_el(o, "lvlRestart", 0),
                None => {}
            }
            if let Some(s) = &l.style {
                str_el(o, "pStyle", s);
            }
            if l.legal {
                o.extend_from_slice(b"<w:isLgl/>");
            }
            match l.suffix {
                Suffix::Tab => {}
                Suffix::Space => str_el(o, "suff", "space"),
                Suffix::Nothing => str_el(o, "suff", "nothing"),
            }
            o.extend_from_slice(b"<w:lvlText w:val=\"");
            attr(o, &l.text);
            o.extend_from_slice(b"\"/>");
            str_el(o, "lvlJc", l.align.xml());
            o.extend_from_slice(b"<w:pPr><w:ind w:left=\"");
            num_i(o, i64::from(l.indent.0));
            o.extend_from_slice(b"\" w:hanging=\"");
            num_i(o, i64::from(l.hanging.0));
            o.extend_from_slice(b"\"/></w:pPr>");
            l.run.write_rpr(o);
            o.extend_from_slice(b"</w:lvl>");
        }
        o.extend_from_slice(b"</w:abstractNum>");
    }
}

/// A list instance: which definition, and where it restarts.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NumInstance {
    pub abstract_id: u32,
    /// (level, start) overrides: the instance restarts its numbering there.
    pub overrides: Vec<(u8, u32)>,
}

pub(super) fn write_numbering(lists: &[ListDef], nums: &[NumInstance]) -> Vec<u8> {
    let mut o = Vec::with_capacity(4096);
    o.extend_from_slice(DECL);
    o.extend_from_slice(
        b"<w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
    );
    for (i, l) in lists.iter().enumerate() {
        l.write_abstract(&mut o, i as u32);
    }
    for (i, n) in nums.iter().enumerate() {
        o.extend_from_slice(b"<w:num w:numId=\"");
        num_i(&mut o, i as i64 + 1);
        o.extend_from_slice(b"\"><w:abstractNumId w:val=\"");
        num_i(&mut o, i64::from(n.abstract_id));
        o.extend_from_slice(b"\"/>");
        for (lvl, start) in &n.overrides {
            o.extend_from_slice(b"<w:lvlOverride w:ilvl=\"");
            num_i(&mut o, i64::from(*lvl));
            o.extend_from_slice(b"\"><w:startOverride w:val=\"");
            num_i(&mut o, i64::from(*start));
            o.extend_from_slice(b"\"/></w:lvlOverride>");
        }
        o.extend_from_slice(b"</w:num>");
    }
    o.extend_from_slice(b"</w:numbering>");
    o
}
