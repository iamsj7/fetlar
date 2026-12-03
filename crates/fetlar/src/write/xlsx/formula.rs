//! Formula text as the file stores it.

use super::xml::xstring;

/// Functions Excel added after 2007. A file stores them with a prefix (`_xlfn.XLOOKUP`); without it Excel
/// shows `#NAME?` until the cell is edited. Sorted for binary search.
static FUTURE: &[&str] = &[
    "ACOT",
    "ACOTH",
    "AGGREGATE",
    "ANCHORARRAY",
    "ARABIC",
    "ARRAYTOTEXT",
    "BASE",
    "BETA.DIST",
    "BETA.INV",
    "BINOM.DIST",
    "BINOM.DIST.RANGE",
    "BINOM.INV",
    "BITAND",
    "BITLSHIFT",
    "BITOR",
    "BITRSHIFT",
    "BITXOR",
    "BYCOL",
    "BYROW",
    "CEILING.MATH",
    "CEILING.PRECISE",
    "CHISQ.DIST",
    "CHISQ.DIST.RT",
    "CHISQ.INV",
    "CHISQ.INV.RT",
    "CHISQ.TEST",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "COMBINA",
    "CONCAT",
    "CONFIDENCE.NORM",
    "CONFIDENCE.T",
    "COT",
    "COTH",
    "COVARIANCE.P",
    "COVARIANCE.S",
    "CSC",
    "CSCH",
    "DAYS",
    "DECIMAL",
    "DROP",
    "ECMA.CEILING",
    "ERF.PRECISE",
    "ERFC.PRECISE",
    "EXPAND",
    "EXPON.DIST",
    "F.DIST",
    "F.DIST.RT",
    "F.INV",
    "F.INV.RT",
    "F.TEST",
    "FILTER",
    "FILTERXML",
    "FLOOR.MATH",
    "FLOOR.PRECISE",
    "FORECAST.ETS",
    "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY",
    "FORECAST.ETS.STAT",
    "FORECAST.LINEAR",
    "FORMULATEXT",
    "GAMMA",
    "GAMMA.DIST",
    "GAMMA.INV",
    "GAMMALN.PRECISE",
    "GAUSS",
    "GROUPBY",
    "HSTACK",
    "HYPGEOM.DIST",
    "IFNA",
    "IFS",
    "IMAGE",
    "IMCOSH",
    "IMCOT",
    "IMCSC",
    "IMCSCH",
    "IMSEC",
    "IMSECH",
    "IMSINH",
    "IMTAN",
    "ISFORMULA",
    "ISOMITTED",
    "ISOWEEKNUM",
    "LAMBDA",
    "LET",
    "LOGNORM.DIST",
    "LOGNORM.INV",
    "MAKEARRAY",
    "MAP",
    "MAXIFS",
    "MINIFS",
    "MODE.MULT",
    "MODE.SNGL",
    "MUNIT",
    "NEGBINOM.DIST",
    "NETWORKDAYS.INTL",
    "NORM.DIST",
    "NORM.INV",
    "NORM.S.DIST",
    "NORM.S.INV",
    "NUMBERVALUE",
    "PDURATION",
    "PERCENTILE.EXC",
    "PERCENTILE.INC",
    "PERCENTOF",
    "PERCENTRANK.EXC",
    "PERCENTRANK.INC",
    "PERMUTATIONA",
    "PHI",
    "PIVOTBY",
    "POISSON.DIST",
    "QUARTILE.EXC",
    "QUARTILE.INC",
    "QUERYSTRING",
    "RANDARRAY",
    "RANK.AVG",
    "RANK.EQ",
    "REDUCE",
    "REGEXEXTRACT",
    "REGEXREPLACE",
    "REGEXTEST",
    "RRI",
    "SCAN",
    "SEC",
    "SECH",
    "SEQUENCE",
    "SHEET",
    "SHEETS",
    "SINGLE",
    "SKEW.P",
    "SORT",
    "SORTBY",
    "STDEV.P",
    "STDEV.S",
    "SWITCH",
    "T.DIST",
    "T.DIST.2T",
    "T.DIST.RT",
    "T.INV",
    "T.INV.2T",
    "T.TEST",
    "TAKE",
    "TEXTAFTER",
    "TEXTBEFORE",
    "TEXTJOIN",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "TRIMRANGE",
    "UNICHAR",
    "UNICODE",
    "UNIQUE",
    "VALUETOTEXT",
    "VAR.P",
    "VAR.S",
    "VSTACK",
    "WEBSERVICE",
    "WEIBULL.DIST",
    "WORKDAY.INTL",
    "WRAPCOLS",
    "WRAPROWS",
    "XLOOKUP",
    "XMATCH",
    "XOR",
    "Z.TEST",
];

/// The prefix a future function is stored with.
fn prefix(name: &str) -> Option<&'static str> {
    let up = name.to_ascii_uppercase();
    FUTURE.binary_search(&up.as_str()).ok()?;
    Some(match up.as_str() {
        "FILTER" | "SORT" => "_xlfn._xlws.",
        _ => "_xlfn.",
    })
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.') || b >= 0x80
}

/// Past the `]` that closes the `[` at `i` (`'` escapes the next byte); the end if there is none.
fn skip_brackets(b: &[u8], i: usize) -> (usize, bool) {
    let mut depth = 0usize;
    let mut j = i;
    while j < b.len() {
        match b.get(j) {
            Some(b'\'') => j += 1,
            Some(b'[') => depth += 1,
            Some(b']') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (j + 1, true);
                }
            }
            _ => {}
        }
        j += 1;
    }
    (b.len(), false)
}

/// Why a formula is not well formed: a string or quoted sheet name, a bracket, a parenthesis or a brace that
/// is not closed (Excel refuses such a file), or one closed that was never opened.
pub(crate) fn unbalanced(f: &str) -> Option<&'static str> {
    let b = f.as_bytes();
    let mut i = 0;
    let (mut parens, mut braces) = (0i64, 0i64);
    while i < b.len() {
        let c = b.get(i).copied().unwrap_or(0);
        match c {
            b'"' | b'\'' => {
                i += 1;
                loop {
                    match b.get(i) {
                        None => {
                            return Some(if c == b'"' {
                                "a string literal is not closed (missing \")"
                            } else {
                                "a quoted sheet name is not closed (missing ')"
                            })
                        }
                        Some(&x) if x == c => {
                            if b.get(i + 1) == Some(&c) {
                                i += 2;
                            } else {
                                i += 1;
                                break;
                            }
                        }
                        _ => i += 1,
                    }
                }
            }
            b'[' => {
                let (end, closed) = skip_brackets(b, i);
                if !closed {
                    return Some("a bracket [ is not closed");
                }
                i = end;
            }
            b']' => return Some("a closing bracket ] has no opening one"),
            b'(' => {
                parens += 1;
                i += 1;
            }
            b')' => {
                parens -= 1;
                if parens < 0 {
                    return Some("a closing parenthesis has no opening one");
                }
                i += 1;
            }
            b'{' => {
                braces += 1;
                i += 1;
            }
            b'}' => {
                braces -= 1;
                if braces < 0 {
                    return Some("a closing brace has no opening one");
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    if parens != 0 {
        return Some("a parenthesis is not closed");
    }
    if braces != 0 {
        return Some("a brace is not closed");
    }
    None
}

/// Append the formula as stored: line breaks as `\n`, future functions prefixed (when `future`), and the
/// characters XML and `_xHHHH_` escaping need. The formula has no leading `=`.
pub(crate) fn write(f: &str, future: bool, out: &mut Vec<u8>) {
    let mut text = String::with_capacity(f.len() + 16);
    let b = f.as_bytes();
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        let c = b.get(i).copied().unwrap_or(0);
        match c {
            // A string literal or a quoted sheet name: copy as is.
            b'"' | b'\'' => {
                i += 1;
                while i < b.len() {
                    if b.get(i) == Some(&c) {
                        if b.get(i + 1) == Some(&c) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            // A table part (`Sales[Amount]`, `[@[Unit price]]`): its text is names, never a call.
            b'[' => i = skip_brackets(b, i).0,
            _ if future && is_ident(c) && !c.is_ascii_digit() => {
                let start = i;
                while b.get(i).copied().is_some_and(is_ident) {
                    i += 1;
                }
                if b.get(i) == Some(&b'(') {
                    // Not part of a longer name such as Sheet.SORT or a name that already has a prefix.
                    if let Some(name) = f.get(start..i) {
                        if let Some(p) = prefix(name) {
                            text.push_str(f.get(last..start).unwrap_or_default());
                            text.push_str(p);
                            last = start;
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    text.push_str(f.get(last..).unwrap_or_default());
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    xstring(out, &text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(f: &str) -> String {
        let mut b = Vec::new();
        write(f, true, &mut b);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn prefixes() {
        assert_eq!(w("XLOOKUP(A1,B:B,C:C)"), "_xlfn.XLOOKUP(A1,B:B,C:C)");
        assert_eq!(w("SUM(1,2)"), "SUM(1,2)");
        assert_eq!(
            w("IFERROR(textjoin(\",\",TRUE,A1:A3),\"XLOOKUP(\")"),
            "IFERROR(_xlfn.textjoin(\",\",TRUE,A1:A3),\"XLOOKUP(\")"
        );
        assert_eq!(w("_xlfn.XLOOKUP(1,A:A,B:B)"), "_xlfn.XLOOKUP(1,A:A,B:B)");
        assert_eq!(
            w("SORT(FILTER(A1:A9,B1:B9>1))"),
            "_xlfn._xlws.SORT(_xlfn._xlws.FILTER(A1:A9,B1:B9&gt;1))"
        );
        assert_eq!(
            w("'My SORT('!A1+SEQUENCE(2)"),
            "'My SORT('!A1+_xlfn.SEQUENCE(2)"
        );
        assert_eq!(w("SORT.X(1)"), "SORT.X(1)");
        assert_eq!(
            w("STDEV.S(A1:A3)+STDEV(A1:A3)"),
            "_xlfn.STDEV.S(A1:A3)+STDEV(A1:A3)"
        );
    }

    #[test]
    fn table_parts_and_strings_are_not_prefixed() {
        assert_eq!(
            w("a[SORT(1)]+SORT(a[x])"),
            "a[SORT(1)]+_xlfn._xlws.SORT(a[x])"
        );
        assert_eq!(w("T[[#This Row],[it's]]"), "T[[#This Row],[it's]]");
        assert_eq!(
            w("T['[x']]+XLOOKUP(1,A:A,B:B)"),
            "T['[x']]+_xlfn.XLOOKUP(1,A:A,B:B)"
        );
    }

    #[test]
    fn balance() {
        for ok in [
            "SUM(A1)",
            "\"a\"\"b\"",
            "'My Sheet'!A1",
            "T[[#This Row],[x]]",
            "T['[x']]",
            "{1,2;3,4}",
            "IF(1,\"(\",2)",
        ] {
            assert_eq!(unbalanced(ok), None, "{ok}");
        }
        for bad in [
            "'abc", "\"abc", "SUM(1", "1)", "T[x", "x]", "{1", "'a''", "T['", "T['[x']",
        ] {
            assert!(unbalanced(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn escapes_and_line_breaks() {
        assert_eq!(w("\"_x0041_\"&A1"), "\"_x005F_x0041_\"&amp;A1");
        assert_eq!(w("IF(A1,\r\n1,\r2)"), "IF(A1,\n1,\n2)");
    }

    #[test]
    fn list_is_sorted() {
        assert!(
            FUTURE.windows(2).all(|p| p[0] < p[1]),
            "FUTURE must be sorted"
        );
    }
}
