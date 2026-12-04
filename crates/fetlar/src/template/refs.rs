//! Cell references in formulas and range lists: parsing, shifting and rewriting.

pub(crate) const MAX_ROW: u32 = 1_048_576;
pub(crate) const MAX_COL: u32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellRef {
    pub col_abs: bool,
    pub col: u32,
    pub row_abs: bool,
    pub row: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FSeg {
    Lit(String),
    /// A cell or a range, with the sheet it names (the text as written, with quotes and `!`, and the name).
    Ref {
        sheet: Option<(String, String)>,
        a: CellRef,
        b: Option<CellRef>,
    },
    /// Whole rows: `5:7`.
    Rows {
        sheet: Option<(String, String)>,
        a: (bool, u32),
        b: (bool, u32),
    },
    /// Whole columns: `A:C`.
    Cols {
        sheet: Option<(String, String)>,
        a: (bool, u32),
        b: (bool, u32),
    },
}

pub(crate) fn col_name(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

pub(crate) fn col_num(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let n = s.bytes().fold(0u32, |a, b| {
        a * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
    });
    (n <= MAX_COL).then_some(n)
}

/// `$B$12` and friends.
pub(crate) fn parse_cell(w: &str) -> Option<CellRef> {
    let b = w.as_bytes();
    let mut i = 0;
    let col_abs = b.first() == Some(&b'$');
    if col_abs {
        i += 1;
    }
    let cs = i;
    while b.get(i).is_some_and(u8::is_ascii_alphabetic) {
        i += 1;
    }
    let col = col_num(w.get(cs..i)?)?;
    let row_abs = b.get(i) == Some(&b'$');
    if row_abs {
        i += 1;
    }
    let rs = i;
    while b.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i != b.len() || rs == i || i - rs > 7 {
        return None;
    }
    let row: u32 = w.get(rs..i)?.parse().ok()?;
    (1..=MAX_ROW).contains(&row).then_some(CellRef {
        col_abs,
        col,
        row_abs,
        row,
    })
}

fn parse_row_word(w: &str) -> Option<(bool, u32)> {
    let (abs, d) = match w.strip_prefix('$') {
        Some(d) => (true, d),
        None => (false, w),
    };
    if d.is_empty() || d.len() > 7 || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let r: u32 = d.parse().ok()?;
    (1..=MAX_ROW).contains(&r).then_some((abs, r))
}

fn parse_col_word(w: &str) -> Option<(bool, u32)> {
    match w.strip_prefix('$') {
        Some(d) => col_num(d).map(|n| (true, n)),
        None => col_num(w).map(|n| (false, n)),
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$' || b >= 0x80
}

/// The text of a formula as segments: references the filler may move, and everything else.
pub(crate) fn parse_formula(f: &str) -> Vec<FSeg> {
    let b = f.as_bytes();
    let mut out: Vec<FSeg> = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    let flush = |lit: &mut String, out: &mut Vec<FSeg>| {
        if !lit.is_empty() {
            out.push(FSeg::Lit(std::mem::take(lit)));
        }
    };
    while i < b.len() {
        let c = b.get(i).copied().unwrap_or(0);
        match c {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() {
                    if b.get(i) == Some(&b'"') {
                        if b.get(i + 1) == Some(&b'"') {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                lit.push_str(f.get(start..i).unwrap_or(""));
            }
            b'[' => {
                let start = i;
                let mut depth = 0;
                while i < b.len() {
                    match b.get(i) {
                        Some(b'[') => depth += 1,
                        Some(b']') => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                lit.push_str(f.get(start..i).unwrap_or(""));
            }
            _ if c == b'\'' || is_word_byte(c) => {
                // A quoted sheet name, or a word.
                let start = i;
                let mut sheet: Option<(String, String)> = None;
                let mut word_start = i;
                if c == b'\'' {
                    i += 1;
                    let mut name = String::new();
                    while i < b.len() {
                        if b.get(i) == Some(&b'\'') {
                            if b.get(i + 1) == Some(&b'\'') {
                                name.push('\'');
                                i += 2;
                                continue;
                            }
                            i += 1;
                            break;
                        }
                        let ch = f.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
                        name.push(ch);
                        i += ch.len_utf8();
                    }
                    if b.get(i) == Some(&b'!') {
                        i += 1;
                        sheet = Some((f.get(start..i).unwrap_or("").to_string(), name));
                        word_start = i;
                    } else {
                        lit.push_str(f.get(start..i).unwrap_or(""));
                        continue;
                    }
                } else {
                    while i < b.len() && b.get(i).is_some_and(|x| is_word_byte(*x)) {
                        i += 1;
                    }
                    if b.get(i) == Some(&b'!') {
                        let w = f.get(start..i).unwrap_or("");
                        i += 1;
                        sheet = Some((format!("{w}!"), w.to_string()));
                        word_start = i;
                    }
                }
                if sheet.is_some() {
                    while i < b.len() && b.get(i).is_some_and(|x| is_word_byte(*x)) {
                        i += 1;
                    }
                }
                let word = f.get(word_start..i).unwrap_or("");
                let next = b.get(i).copied();
                let prefix_lit = |sheet: &Option<(String, String)>| {
                    sheet.as_ref().map(|s| s.0.clone()).unwrap_or_default()
                };
                if next == Some(b'(') && sheet.is_none() {
                    lit.push_str(word);
                    continue;
                }
                // A range: word ':' word.
                if next == Some(b':') {
                    let j = i + 1;
                    let mut k = j;
                    while k < b.len() && b.get(k).is_some_and(|x| is_word_byte(*x)) {
                        k += 1;
                    }
                    let w2 = f.get(j..k).unwrap_or("");
                    if let (Some(a), Some(bb)) = (parse_cell(word), parse_cell(w2)) {
                        flush(&mut lit, &mut out);
                        out.push(FSeg::Ref {
                            sheet,
                            a,
                            b: Some(bb),
                        });
                        i = k;
                        continue;
                    }
                    if let (Some(a), Some(bb)) = (parse_row_word(word), parse_row_word(w2)) {
                        flush(&mut lit, &mut out);
                        out.push(FSeg::Rows { sheet, a, b: bb });
                        i = k;
                        continue;
                    }
                    // Not a function or another sheet's name (`A:B(`, `A:B!`).
                    let ends = !matches!(b.get(k), Some(b'(' | b'!'));
                    if let (Some(a), Some(bb), true) =
                        (parse_col_word(word), parse_col_word(w2), ends)
                    {
                        flush(&mut lit, &mut out);
                        out.push(FSeg::Cols { sheet, a, b: bb });
                        i = k;
                        continue;
                    }
                    lit.push_str(&prefix_lit(&sheet));
                    lit.push_str(word);
                    continue;
                }
                if let Some(a) = parse_cell(word) {
                    flush(&mut lit, &mut out);
                    out.push(FSeg::Ref { sheet, a, b: None });
                    continue;
                }
                lit.push_str(&prefix_lit(&sheet));
                lit.push_str(word);
            }
            _ => {
                let ch = f.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
                lit.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    flush(&mut lit, &mut out);
    out
}

/// Move the relative parts of every reference (a shared formula's copy in another cell).
pub(crate) fn shift(segs: &[FSeg], dr: i64, dc: i64) -> Vec<FSeg> {
    let mv = |c: CellRef| CellRef {
        col: if c.col_abs {
            c.col
        } else {
            (i64::from(c.col) + dc).clamp(1, i64::from(MAX_COL)) as u32
        },
        row: if c.row_abs {
            c.row
        } else {
            (i64::from(c.row) + dr).clamp(1, i64::from(MAX_ROW)) as u32
        },
        ..c
    };
    segs.iter()
        .map(|s| match s {
            FSeg::Lit(l) => FSeg::Lit(l.clone()),
            FSeg::Ref { sheet, a, b } => FSeg::Ref {
                sheet: sheet.clone(),
                a: mv(*a),
                b: b.map(mv),
            },
            FSeg::Rows { sheet, a, b } => {
                let m = |x: (bool, u32)| {
                    if x.0 {
                        x
                    } else {
                        (
                            false,
                            (i64::from(x.1) + dr).clamp(1, i64::from(MAX_ROW)) as u32,
                        )
                    }
                };
                FSeg::Rows {
                    sheet: sheet.clone(),
                    a: m(*a),
                    b: m(*b),
                }
            }
            FSeg::Cols { sheet, a, b } => {
                let m = |x: (bool, u32)| {
                    if x.0 {
                        x
                    } else {
                        (
                            false,
                            (i64::from(x.1) + dc).clamp(1, i64::from(MAX_COL)) as u32,
                        )
                    }
                };
                FSeg::Cols {
                    sheet: sheet.clone(),
                    a: m(*a),
                    b: m(*b),
                }
            }
        })
        .collect()
}

fn push_cell(out: &mut String, c: CellRef, row: u32) {
    if c.col_abs {
        out.push('$');
    }
    out.push_str(&col_name(c.col));
    if c.row_abs {
        out.push('$');
    }
    out.push_str(&row.to_string());
}

/// Where a row sits in the reference being rewritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pos {
    /// A single cell.
    Single,
    /// The first row of a range.
    Start,
    /// The last row of a range.
    End,
}

/// Write the segments back, with every row passed through `map(sheet, row, position, row_is_absolute)`.
/// A single cell the map drops, or a range that nothing is left of, becomes `#REF!` (what Excel does when
/// the rows are deleted); a range that is only partly dropped is clipped.
pub(crate) fn render(
    segs: &[FSeg],
    current: &str,
    map: &mut dyn FnMut(&str, u32, Pos, bool) -> Option<i64>,
) -> String {
    let ok = |v: Option<i64>| {
        v.filter(|v| *v >= 1)
            .map(|v| v.min(i64::from(MAX_ROW)) as u32)
    };
    let mut out = String::new();
    for s in segs {
        match s {
            FSeg::Lit(l) => out.push_str(l),
            FSeg::Ref { sheet, a, b } => {
                let name = sheet.as_ref().map_or(current, |s| s.1.as_str());
                if let Some(s) = sheet {
                    out.push_str(&s.0);
                }
                match b {
                    None => match ok(map(name, a.row, Pos::Single, a.row_abs)) {
                        Some(r) => push_cell(&mut out, *a, r),
                        None => out.push_str("#REF!"),
                    },
                    Some(b) => {
                        let ra = map(name, a.row, Pos::Start, a.row_abs);
                        let rb = map(name, b.row, Pos::End, b.row_abs);
                        match (ra, rb) {
                            (Some(x), Some(y)) if x <= y || a.row > b.row => {
                                match (ok(Some(x)), ok(Some(y))) {
                                    (Some(x), Some(y)) => {
                                        push_cell(&mut out, *a, x);
                                        out.push(':');
                                        push_cell(&mut out, *b, y);
                                    }
                                    _ => out.push_str("#REF!"),
                                }
                            }
                            _ => out.push_str("#REF!"),
                        }
                    }
                }
            }
            FSeg::Rows { sheet, a, b } => {
                let name = sheet.as_ref().map_or(current, |s| s.1.as_str());
                if let Some(s) = sheet {
                    out.push_str(&s.0);
                }
                let ra = map(name, a.1, Pos::Start, a.0);
                let rb = map(name, b.1, Pos::End, b.0);
                match (ra, rb) {
                    (Some(x), Some(y)) if x <= y || a.1 > b.1 => match (ok(Some(x)), ok(Some(y))) {
                        (Some(x), Some(y)) => {
                            if a.0 {
                                out.push('$');
                            }
                            out.push_str(&x.to_string());
                            out.push(':');
                            if b.0 {
                                out.push('$');
                            }
                            out.push_str(&y.to_string());
                        }
                        _ => out.push_str("#REF!"),
                    },
                    _ => out.push_str("#REF!"),
                }
            }
            // Whole columns have no rows to move.
            FSeg::Cols { sheet, a, b } => {
                if let Some(s) = sheet {
                    out.push_str(&s.0);
                }
                for (n, x) in [a, b].into_iter().enumerate() {
                    if n == 1 {
                        out.push(':');
                    }
                    if x.0 {
                        out.push('$');
                    }
                    out.push_str(&col_name(x.1));
                }
            }
        }
    }
    out
}

/// `A1`, `A1:B7`, or `3:5` as (first row, last row, first col, last col).
pub(crate) fn parse_range(s: &str) -> Option<(u32, u32, u32, u32)> {
    let (x, y) = match s.split_once(':') {
        Some((x, y)) => (x, y),
        None => (s, s),
    };
    let (a, b) = (parse_cell(x)?, parse_cell(y)?);
    Some((
        a.row.min(b.row),
        a.row.max(b.row),
        a.col.min(b.col),
        a.col.max(b.col),
    ))
}

pub(crate) fn range_text(r1: u32, r2: u32, c1: u32, c2: u32) -> String {
    if r1 == r2 && c1 == c2 {
        format!("{}{}", col_name(c1), r1)
    } else {
        format!("{}{}:{}{}", col_name(c1), r1, col_name(c2), r2)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn bump(f: &str, from: u32, by: u32) -> String {
        render(&parse_formula(f), "S", &mut |_, r, _, _| {
            Some(i64::from(if r >= from { r + by } else { r }))
        })
    }

    #[test]
    fn references_move_and_other_text_stays() {
        assert_eq!(bump("SUM(B5:B5)+$C$9", 6, 10), "SUM(B5:B5)+$C$19");
        assert_eq!(bump("SUM(B2:B20)", 10, 3), "SUM(B2:B23)");
        assert_eq!(
            bump("\"A9\"&Sheet2!A9&'My Sheet'!B9", 1, 1),
            "\"A9\"&Sheet2!A10&'My Sheet'!B10"
        );
        assert_eq!(
            bump("LOG10(A9)+Table1[Col9]+A:A", 1, 1),
            "LOG10(A10)+Table1[Col9]+A:A"
        );
        assert_eq!(bump("SUM(5:7)", 6, 2), "SUM(5:9)");
        assert_eq!(bump("IF(A1>0,\"x\",NAME9)", 1, 1), "IF(A2>0,\"x\",NAME9)");
        assert_eq!(bump("الورقة1!B3*2", 1, 1), "الورقة1!B4*2");
    }

    #[test]
    fn shifting_relative_parts() {
        let s = shift(&parse_formula("A1+$B$2+C$3"), 2, 1);
        assert_eq!(
            render(&s, "S", &mut |_, r, _, _| Some(i64::from(r))),
            "B3+$B$2+D$3"
        );
    }

    #[test]
    fn shifting_whole_columns_and_rows() {
        let s = shift(
            &parse_formula("SUM(A:A)+SUM($A:B)+SUM(1:1)+SUM(2:$5)+Sheet2!C:C+XFD:XFD"),
            2,
            1,
        );
        assert_eq!(
            render(&s, "S", &mut |_, r, _, _| Some(i64::from(r))),
            "SUM(B:B)+SUM($A:C)+SUM(3:3)+SUM(4:$5)+Sheet2!D:D+XFD:XFD"
        );
        // Inserting rows leaves whole columns as they are.
        assert_eq!(bump("SUM(A:A)", 1, 3), "SUM(A:A)");
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("B2:D9"), Some((2, 9, 2, 4)));
        assert_eq!(parse_range("C4"), Some((4, 4, 3, 3)));
        assert_eq!(range_text(2, 9, 2, 4), "B2:D9");
        assert_eq!(col_name(27), "AA");
        assert_eq!(col_num("XFD"), Some(16384));
    }
}
