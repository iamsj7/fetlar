//! Spelling numbers for a spreadsheet file.

use std::io::Write;

/// Append the decimal digits of `n`.
pub(crate) fn push_u64(buf: &mut Vec<u8>, mut n: u64) {
    let mut tmp = [0u8; 20];
    let mut i = tmp.len();
    loop {
        i -= 1;
        if let Some(t) = tmp.get_mut(i) {
            *t = b'0' + (n % 10) as u8;
        }
        n /= 10;
        if n == 0 {
            break;
        }
    }
    buf.extend_from_slice(tmp.get(i..).unwrap_or_default());
}

pub(crate) fn push_i64(buf: &mut Vec<u8>, n: i64) {
    if n < 0 {
        buf.push(b'-');
    }
    push_u64(buf, n.unsigned_abs());
}

/// Append the shortest decimal text that reads back as exactly `v` (which must be finite). Whole numbers
/// below 1e15 are written without a fraction; very large and very small numbers use an exponent, so the
/// text stays short.
pub(crate) fn push_f64(buf: &mut Vec<u8>, v: f64) {
    if v != 0.0 && v.abs() < f64::MIN_POSITIVE {
        // Excel has no subnormal numbers: it stores them as 0.
        buf.push(b'0');
        return;
    }
    if v == v.trunc() && v.abs() < 1e15 {
        // Also turns -0.0 into 0.
        push_i64(buf, v as i64);
        return;
    }
    let a = v.abs();
    let _ = if (1e-5..1e15).contains(&a) {
        write!(buf, "{v}")
    } else {
        write!(buf, "{v:e}")
    };
}

/// Whether `s` is a number in the plain form `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`, short enough
/// to keep as written, and finite.
pub(crate) fn is_canonical(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() > 32 {
        return false;
    }
    let mut i = usize::from(b.first() == Some(&b'-'));
    let int_start = i;
    while b.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    let int_len = i - int_start;
    if int_len == 0 || (int_len > 1 && b.get(int_start) == Some(&b'0')) {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        let f = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == f {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let e = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == e {
            return false;
        }
    }
    i == b.len() && s.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Append a number given as text: as written when it is in plain form, otherwise (`+5`, `.5`, `5.`,
/// `007`, very long) as the shortest text of the value it stands for. Returns false, writing nothing, when
/// the text is not a finite number.
pub(crate) fn push_number_text(buf: &mut Vec<u8>, s: &str) -> bool {
    if is_canonical(s) {
        if s.bytes().any(|c| matches!(c, b'e' | b'E')) {
            if let Ok(v) = s.parse::<f64>() {
                if v != 0.0 && v.abs() < f64::MIN_POSITIVE {
                    buf.push(b'0');
                    return true;
                }
            }
        }
        buf.extend_from_slice(s.as_bytes());
        return true;
    }
    // Rust's parser takes `+5`, `.5`, `5.`; it also takes `inf`, `nan` and `infinity`, which are not
    // numbers here, and Excel's own spelling never has spaces.
    let plain = s
        .bytes()
        .all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E'));
    match s.parse::<f64>() {
        Ok(v) if plain && v.is_finite() && s.bytes().any(|c| c.is_ascii_digit()) => {
            push_f64(buf, v);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f64) -> String {
        let mut b = Vec::new();
        push_f64(&mut b, v);
        String::from_utf8(b).unwrap()
    }
    fn n(s: &str) -> Option<String> {
        let mut b = Vec::new();
        push_number_text(&mut b, s).then(|| String::from_utf8(b).unwrap())
    }

    #[test]
    fn floats() {
        assert_eq!(f(0.0), "0");
        assert_eq!(f(-0.0), "0");
        assert_eq!(f(1250.0), "1250");
        assert_eq!(f(87.5), "87.5");
        assert_eq!(f(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(f(1e15), "1e15");
        assert_eq!(f(5e-324), "0");
        assert_eq!(f(-1e-310), "0");
        assert_eq!(f(f64::MIN_POSITIVE), "2.2250738585072014e-308");
        assert_eq!(f(1.5e-7), "1.5e-7");
        assert_eq!(f(-2.5), "-2.5");
        assert_eq!(f(f64::MAX).parse::<f64>().unwrap(), f64::MAX);
    }

    #[test]
    fn number_text() {
        assert_eq!(n("1250.50").as_deref(), Some("1250.50"));
        assert_eq!(n("1e5").as_deref(), Some("1e5"));
        assert_eq!(n("-0.5E-3").as_deref(), Some("-0.5E-3"));
        assert_eq!(n("+5").as_deref(), Some("5"));
        assert_eq!(n(".5").as_deref(), Some("0.5"));
        assert_eq!(n("007").as_deref(), Some("7"));
        assert_eq!(n("5.").as_deref(), Some("5"));
        assert_eq!(n("1e-320").as_deref(), Some("0"));
        assert_eq!(n("1e-300").as_deref(), Some("1e-300"));
        for bad in [
            "", "-", "abc", "inf", "NaN", "1e999", "1,5", " 1", "1 ", "0x10", "e5", "--1",
            "Infinity",
        ] {
            assert_eq!(n(bad), None, "{bad}");
        }
    }
}
