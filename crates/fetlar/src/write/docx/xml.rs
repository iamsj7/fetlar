//! XML pieces for WordprocessingML: escaping and number spelling.

use crate::write::num::push_i64;

pub(crate) fn hex_digit(n: u32) -> u8 {
    match (n & 0xF) as u8 {
        d @ 0..=9 => b'0' + d,
        d => b'A' + d - 10,
    }
}

pub(crate) fn num_i(out: &mut Vec<u8>, n: i64) {
    push_i64(out, n);
}

/// Whether XML 1.0 can hold `c`.
pub(crate) fn xml_char(c: char) -> bool {
    matches!(c as u32, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x1_0000..=0x10_FFFF)
}

/// Append `s` as element text: `&`, `<`, `>` escaped, characters XML cannot hold dropped. Carriage returns
/// are written as character references so a parser keeps them.
pub(crate) fn plain(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let c = b.get(i).copied().unwrap_or(0);
        let (skip, rep): (usize, Option<&[u8]>) = match c {
            b'&' => (1, Some(b"&amp;")),
            b'<' => (1, Some(b"&lt;")),
            b'>' => (1, Some(b"&gt;")),
            b'\r' => (1, Some(b"&#13;")),
            0..=8 | 11 | 12 | 14..=31 => (1, Some(b"")),
            // U+FFFE and U+FFFF are EF BF BE and EF BF BF.
            0xEF if b.get(i + 1) == Some(&0xBF) && matches!(b.get(i + 2), Some(0xBE | 0xBF)) => {
                (3, Some(b""))
            }
            _ => {
                i += 1;
                continue;
            }
        };
        out.extend_from_slice(b.get(start..i).unwrap_or_default());
        if let Some(r) = rep {
            out.extend_from_slice(r);
        }
        i += skip;
        start = i;
    }
    out.extend_from_slice(b.get(start..).unwrap_or_default());
}

/// Append `s` as an attribute value (inside double quotes).
pub(crate) fn attr(out: &mut Vec<u8>, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '"' => out.extend_from_slice(b"&quot;"),
            '\t' => out.extend_from_slice(b"&#9;"),
            '\n' => out.extend_from_slice(b"&#10;"),
            '\r' => out.extend_from_slice(b"&#13;"),
            c if !xml_char(c) || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
    }
}

pub(crate) const DECL: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> String {
        let mut b = Vec::new();
        plain(&mut b, s);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn escapes() {
        assert_eq!(p("a < b & c > d \"q\""), "a &lt; b &amp; c &gt; d \"q\"");
        assert_eq!(p("bell\u{7}char"), "bellchar");
        assert_eq!(p("a\r\nb"), "a&#13;\nb");
        assert_eq!(p("x\u{FFFE}y\u{FFFF}"), "xy");
        assert_eq!(p("a\u{FFFE}b&c\u{FFFF}\u{FFFF}d"), "ab&amp;cd");
        assert_eq!(p("👍🏽 الاسم"), "👍🏽 الاسم");
    }

    #[test]
    fn attrs() {
        let mut b = Vec::new();
        attr(&mut b, "a\"<&>\n\u{1}b");
        assert_eq!(String::from_utf8(b).unwrap(), "a&quot;&lt;&amp;&gt;&#10;b");
    }
}
