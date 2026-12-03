//! XML pieces: escaping and cell references.

use crate::write::num::push_u64;

pub(crate) fn num(out: &mut Vec<u8>, n: u64) {
    push_u64(out, n);
}

/// Bytes that need a look when escaping element text. Built at compile time, so the indexing is checked
/// there.
#[allow(clippy::indexing_slicing)]
static SPECIAL: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 32 {
        // Tab and line feed are fine in element text; the rest are not allowed in XML 1.0.
        t[i] = i != 9 && i != 10;
        i += 1;
    }
    t[b'&' as usize] = true;
    t[b'<' as usize] = true;
    t[b'>' as usize] = true;
    t[b'_' as usize] = true;
    t[0xEF] = true; // U+FFFE and U+FFFF start with EF BF
    t
};

fn is_hex4(b: &[u8]) -> bool {
    b.len() >= 4 && b.iter().take(4).all(u8::is_ascii_hexdigit)
}

/// The uppercase hex digit of the low four bits of `n`.
pub(crate) fn hex_digit(n: u32) -> u8 {
    match (n & 0xF) as u8 {
        d @ 0..=9 => b'0' + d,
        d => b'A' + d - 10,
    }
}

fn hex4(out: &mut Vec<u8>, c: u32) {
    out.extend_from_slice(b"_x");
    for shift in [12, 8, 4, 0] {
        out.push(hex_digit(c >> shift));
    }
    out.push(b'_');
}

/// Append `s` as the text of a `<t>` element in a cell (type ST_Xstring): `&`, `<` and `>` as entities,
/// characters XML 1.0 cannot hold (control characters, U+FFFE, U+FFFF) and carriage returns (which a parser
/// would turn into line feeds) as `_xHHHH_`, and text that itself looks like `_xHHHH_` with its underscore
/// as `_x005F_`.
pub(crate) fn xstring(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let c = b.get(i).copied().unwrap_or(0);
        if !SPECIAL.get(c as usize).copied().unwrap_or(false) {
            i += 1;
            continue;
        }
        let rest = b.get(i + 1..).unwrap_or_default();
        let (skip, replacement): (usize, Option<&[u8]>) = match c {
            b'&' => (1, Some(b"&amp;")),
            b'<' => (1, Some(b"&lt;")),
            b'>' => (1, Some(b"&gt;")),
            b'_' if rest.first() == Some(&b'x')
                && is_hex4(rest.get(1..).unwrap_or_default())
                && rest.get(5) == Some(&b'_') =>
            {
                (1, Some(b"_x005F_"))
            }
            0xEF if matches!(rest, [0xBF, 0xBE | 0xBF, ..]) => (3, None),
            0xEF | b'_' => {
                i += 1;
                continue;
            }
            _ => (1, None),
        };
        out.extend_from_slice(b.get(start..i).unwrap_or_default());
        match replacement {
            Some(r) => out.extend_from_slice(r),
            None if skip == 3 => hex4(
                out,
                if rest.get(1) == Some(&0xBE) {
                    0xFFFE
                } else {
                    0xFFFF
                },
            ),
            None => hex4(out, u32::from(c)),
        }
        i += skip;
        start = i;
    }
    out.extend_from_slice(b.get(start..).unwrap_or_default());
}

/// Append `s` as plain element text: `&`, `<`, `>` escaped, characters XML 1.0 cannot hold dropped.
pub(crate) fn plain(out: &mut Vec<u8>, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '\t' | '\n' | '\r' => out.push(ch as u8),
            c if (c as u32) < 0x20 || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
    }
}

/// Append `s` as an attribute value (in double quotes): entities for `& < > "`, character references for
/// tab and line breaks, invalid characters dropped.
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
            c if (c as u32) < 0x20 || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
    }
}

/// Append the column letters of 0-based column `col`: 0 is `A`, 26 is `AA`, 16383 is `XFD`.
pub(crate) fn col_letters(out: &mut Vec<u8>, col: u32) {
    let mut tmp = [0u8; 4];
    let mut n = col + 1;
    let mut i = tmp.len();
    while n > 0 && i > 0 {
        i -= 1;
        n -= 1;
        if let Some(t) = tmp.get_mut(i) {
            *t = b'A' + (n % 26) as u8;
        }
        n /= 26;
    }
    out.extend_from_slice(tmp.get(i..).unwrap_or_default());
}

/// Append `A1`-style reference of 0-based `row` and `col`.
pub(crate) fn cell_ref(out: &mut Vec<u8>, row: u32, col: u32) {
    col_letters(out, col);
    num(out, u64::from(row) + 1);
}

/// `A1` or `$A$1` style reference as text, for defined names and errors.
pub(crate) fn cell_ref_string(row: u32, col: u32, absolute: bool) -> String {
    let mut b = Vec::new();
    if absolute {
        b.push(b'$');
    }
    col_letters(&mut b, col);
    if absolute {
        b.push(b'$');
    }
    num(&mut b, u64::from(row) + 1);
    String::from_utf8(b).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x(s: &str) -> String {
        let mut b = Vec::new();
        xstring(&mut b, s);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn escapes() {
        assert_eq!(
            x("a < b & c > d \"q\" 'x'"),
            "a &lt; b &amp; c &gt; d \"q\" 'x'"
        );
        assert_eq!(x("bell\u{7}char"), "bell_x0007_char");
        assert_eq!(x("a\r\nb\tc"), "a_x000D_\nb\tc");
        assert_eq!(x("\u{FFFE}\u{FFFF}"), "_xFFFE__xFFFF_");
        assert_eq!(x("_x0041_"), "_x005F_x0041_");
        assert_eq!(x("_x00"), "_x00");
        assert_eq!(x("snake_xcase"), "snake_xcase");
        assert_eq!(x("_x_x0041_"), "_x_x005F_x0041_");
        assert_eq!(x("الاسم ﷺ \u{FEFF}"), "الاسم ﷺ \u{FEFF}");
        assert_eq!(x("👍🏽"), "👍🏽");
    }

    #[test]
    fn letters() {
        let l = |c| {
            let mut b = Vec::new();
            col_letters(&mut b, c);
            String::from_utf8(b).unwrap()
        };
        assert_eq!(l(0), "A");
        assert_eq!(l(25), "Z");
        assert_eq!(l(26), "AA");
        assert_eq!(l(701), "ZZ");
        assert_eq!(l(702), "AAA");
        assert_eq!(l(16383), "XFD");
    }

    #[test]
    fn attrs() {
        let mut b = Vec::new();
        attr(&mut b, "a\"<&>\n\u{1}b");
        assert_eq!(String::from_utf8(b).unwrap(), "a&quot;&lt;&amp;&gt;&#10;b");
    }
}
