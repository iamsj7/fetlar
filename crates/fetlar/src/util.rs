//! Small text helpers with the exact semantics the reader relies on (Unicode-aware, Python-compatible).

use unicode_general_category::{get_general_category, GeneralCategory as G};

/// Whitespace as Python's `str.isspace` defines it (Rust's White_Space plus U+001C..U+001F).
#[inline]
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

#[inline]
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

#[inline]
pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// True when the string has a non-whitespace character.
#[inline]
pub fn has_text(s: &str) -> bool {
    s.chars().any(|c| !is_space(c))
}

/// A letter (Unicode general category L*), like Python's `str.isalpha` for one character.
#[inline]
pub fn is_letter(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    matches!(
        get_general_category(c),
        G::UppercaseLetter
            | G::LowercaseLetter
            | G::TitlecaseLetter
            | G::ModifierLetter
            | G::OtherLetter
    )
}

/// A decimal digit in any script (Unicode Nd), like `\d` in Python regexes.
#[inline]
pub fn is_digit(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    get_general_category(c) == G::DecimalNumber
}

#[inline]
fn is_rtl_char(o: u32) -> bool {
    (0x0590..=0x08FF).contains(&o)
        || (0xFB1D..=0xFDFF).contains(&o)
        || (0xFE70..=0xFEFF).contains(&o)
}

/// Mostly right-to-left letters (Hebrew, Arabic, Syriac, Thaana, ...).
pub fn rtl_text(text: &str) -> bool {
    rtl_text_of(std::iter::once(text))
}

/// [`rtl_text`] over several pieces of text taken together.
pub fn rtl_text_of<'a>(texts: impl IntoIterator<Item = &'a str>) -> bool {
    let (mut rtl, mut ltr) = (0usize, 0usize);
    for c in texts.into_iter().flat_map(str::chars) {
        if c.is_ascii() {
            // ASCII letters are left-to-right; nothing else in ASCII is a letter.
            ltr += c.is_ascii_alphabetic() as usize;
        } else if is_letter(c) {
            if is_rtl_char(c as u32) {
                rtl += 1;
            } else {
                ltr += 1;
            }
        }
    }
    rtl > ltr
}

/// Only http(s) and mailto links are kept, with characters that would break markdown escaped.
pub fn safe_url(url: &str) -> Option<String> {
    let u = strip(url);
    let lower = u.get(..8).unwrap_or(u).to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:"))
    {
        return None;
    }
    // Controls (a line break would end the Markdown line) are encoded like the space.
    let mut enc = String::with_capacity(u.len());
    for c in u.chars() {
        if c.is_control() {
            let mut b = [0u8; 4];
            for byte in c.encode_utf8(&mut b).bytes() {
                enc.push_str(&format!("%{byte:02X}"));
            }
        } else {
            enc.push(c);
        }
    }
    let u = enc;
    Some(
        u.replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('<', "%3C")
            .replace('>', "%3E")
            .replace('|', "%7C"),
    )
}

/// `posixpath.normpath` for package part names.
pub fn normpath(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Parse an integer attribute like Python's `int(x or default)`; unparsable values give `default`.
#[inline]
pub fn int_or(v: Option<&str>, default: i64) -> i64 {
    match v {
        Some(s) if !s.is_empty() => strip(s).parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

/// Decodes Excel's `_xHHHH_` escapes (ECMA-376 ST_Xstring) in cell text: `_x000D_` is a carriage return,
/// `_x005F_` a literal underscore, UTF-16 surrogate pairs become one character. Control characters other
/// than tab and line breaks are dropped, as Excel shows nothing for them. Text without escapes is borrowed.
pub fn excel_unescape(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("_x") {
        return std::borrow::Cow::Borrowed(s);
    }
    fn code(b: &[u8]) -> Option<u32> {
        // b starts at "_x": "_xHHHH_".
        match b {
            [b'_', b'x', h @ ..] if h.len() >= 5 && h.get(4) == Some(&b'_') => {
                let hex = std::str::from_utf8(h.get(..4)?).ok()?;
                if hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut start = 0;
    while let Some(off) = s.get(i..).and_then(|r| r.find("_x")) {
        let at = i + off;
        let Some(c) = bytes.get(at..).and_then(code) else {
            i = at + 2;
            continue;
        };
        out.push_str(s.get(start..at).unwrap_or_default());
        let mut next = at + 7;
        let ch = if (0xD800..0xDC00).contains(&c) {
            match bytes.get(next..).and_then(code) {
                Some(lo) if (0xDC00..0xE000).contains(&lo) => {
                    next += 7;
                    char::from_u32(0x10000 + ((c - 0xD800) << 10) + (lo - 0xDC00))
                }
                _ => None,
            }
        } else {
            char::from_u32(c)
        };
        if let Some(ch) = ch {
            if !ch.is_control() || matches!(ch, '\t' | '\n' | '\r') {
                out.push(ch);
            }
        }
        i = next;
        start = next;
    }
    out.push_str(s.get(start..).unwrap_or_default());
    std::borrow::Cow::Owned(out)
}
