//! Digit patterns (`#,##0.00`, `000-00-0000`, `# ### ##0.0`, `##0.0E+0`, ...) laid out the way Excel does.
//!
//! The pattern is a list of items: digit placeholders (`0`, `#`, `?`) before and after the decimal point,
//! literal text between and around them, and the exponent. The digits of the number fill the integer
//! placeholders from the right and the decimal ones from the left; literal text stays where it is, and digits
//! beyond the leftmost placeholder join it. A thousands separator is inserted every three digits whatever
//! literal text sits in between ("1,2 34,568" for `# ##0,00`).

use super::locale::{self, Loc};
use super::{cut15, fixed};

/// More digit placeholders than this are ignored (a format code is at most 255 characters anyway).
pub(super) const MAX_SLOTS: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    /// `0`: a digit, zero when there is none.
    Zero,
    /// `#`: a digit when there is one.
    Hash,
    /// `?`: a digit, a space when there is none.
    Space,
}

impl Slot {
    fn of(c: char) -> Option<Slot> {
        match c {
            '0' => Some(Slot::Zero),
            '#' => Some(Slot::Hash),
            '?' => Some(Slot::Space),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
enum Item {
    Lit(String),
    Int(Slot),
    Point,
    Dec(Slot),
    /// The exponent: `E+00` (`plus`) or `E-00`, with this many digits.
    Exp {
        plus: bool,
        digits: usize,
    },
}

#[derive(Debug, Clone)]
pub(super) struct NumPlan {
    items: Vec<Item>,
    /// 100 per `%`, divided by 1000 per trailing comma.
    scale: f64,
    n_int: usize,
    n_dec: usize,
    grouping: bool,
    scientific: bool,
}

fn is_slot(c: char) -> bool {
    Slot::of(c).is_some()
}

/// Reads a digit pattern from a section whose quoted text has been replaced by private-use characters
/// (`restore` turns those back into text). None when the section has no digit placeholders.
pub(super) fn parse(body: &str, restore: &dyn Fn(char) -> String) -> Option<NumPlan> {
    let ch: Vec<char> = body.chars().collect();
    let at = |i: usize| ch.get(i).copied();
    // The exponent `E+0`: after a placeholder (or the point), followed by at least one 0 or #.
    let mut exp: Option<(usize, bool, usize)> = None; // start, plus, digits
    for i in 1..ch.len() {
        if !matches!(at(i), Some('E' | 'e')) {
            continue;
        }
        let sign = at(i + 1);
        let digits = ch
            .iter()
            .skip(i + 2)
            .take_while(|c| matches!(c, '0' | '#'))
            .count();
        let after_slot = at(i - 1).is_some_and(|c| is_slot(c) || c == '.' || c == ',');
        if matches!(sign, Some('+' | '-')) && digits > 0 && after_slot {
            exp = Some((i, sign == Some('+'), digits.min(MAX_SLOTS)));
            break;
        }
    }
    let limit = exp.map_or(ch.len(), |(i, _, _)| i);
    let region = || ch.iter().take(limit);
    let first = region().position(|c| is_slot(*c))?;
    let last = region().rposition(|c| is_slot(*c))?;
    // The decimal point: the first `.` touching a placeholder.
    let point = (0..limit).find(|&i| {
        at(i) == Some('.')
            && ((i > 0 && at(i - 1).is_some_and(|c| is_slot(c) || c == ','))
                || at(i + 1).is_some_and(is_slot))
    });
    // Commas right after the last integer placeholder (before the point or the end) and after the last
    // placeholder of a pattern with a point scale by a thousand each.
    let commas_from = |from: usize| {
        ch.iter()
            .take(limit)
            .skip(from)
            .take_while(|c| **c == ',')
            .count()
    };
    let mut scale_at: Vec<usize> = Vec::new();
    let last_int = (0..point.unwrap_or(limit))
        .rev()
        .find(|&i| at(i).is_some_and(is_slot));
    if let Some(li) = last_int {
        let n = commas_from(li + 1);
        let j = li + 1 + n;
        if n > 0 && (point == Some(j) || (point.is_none() && j > last)) {
            scale_at.extend(li + 1..j);
        }
    }
    if point.is_some() {
        scale_at.extend(last + 1..last + 1 + commas_from(last + 1));
    }
    scale_at.sort_unstable();
    scale_at.dedup();
    let scale_commas = scale_at.len();

    let mut items: Vec<Item> = Vec::new();
    let mut lit = String::new();
    let flush = |items: &mut Vec<Item>, lit: &mut String| {
        if !lit.is_empty() {
            items.push(Item::Lit(std::mem::take(lit)));
        }
    };
    let (mut n_int, mut n_dec, mut grouping, mut percents) = (0usize, 0usize, false, 0i32);
    let mut i = 0;
    while i < ch.len() {
        let Some(c) = at(i) else { break };
        if let Some((start, plus, digits)) = exp {
            if i == start {
                flush(&mut items, &mut lit);
                items.push(Item::Exp { plus, digits });
                // Skip `E`, the sign and the digit placeholders.
                i += 2 + ch
                    .iter()
                    .skip(i + 2)
                    .take_while(|c| matches!(c, '0' | '#'))
                    .count();
                continue;
            }
        }
        let in_region = i >= first && i <= last;
        if let Some(slot) = Slot::of(c).filter(|_| i < limit) {
            let past_point = point.is_some_and(|p| i > p);
            let count = if past_point { n_dec } else { n_int };
            if count < MAX_SLOTS {
                flush(&mut items, &mut lit);
                if past_point {
                    n_dec += 1;
                    items.push(Item::Dec(slot));
                } else {
                    n_int += 1;
                    items.push(Item::Int(slot));
                }
            }
        } else if c == '.' && point == Some(i) {
            flush(&mut items, &mut lit);
            items.push(Item::Point);
        } else if c == ',' && i < limit && (scale_at.contains(&i) || in_region) {
            // A comma between placeholders asks for thousands separators; trailing ones scale.
            if !scale_at.contains(&i) && point.is_none_or(|p| i < p) {
                grouping = true;
            }
        } else if c == '%' {
            percents += 1;
            lit.push('%');
        } else if ('\u{E000}'..='\u{F8FF}').contains(&c) {
            lit.push_str(&restore(c));
        } else {
            lit.push(c);
        }
        i += 1;
    }
    flush(&mut items, &mut lit);
    if n_int + n_dec == 0 {
        return None;
    }
    Some(NumPlan {
        items,
        scale: 100f64.powi(percents) / 1000f64.powi(i32::try_from(scale_commas).unwrap_or(0)),
        n_int,
        n_dec,
        grouping,
        scientific: exp.is_some(),
    })
}

/// A digit's text in the locale's digit system.
fn push_digit(out: &mut String, d: char, loc: Loc) {
    if loc.digits >= 2 {
        out.push_str(&locale::digits(&d.to_string(), loc.digits));
    } else {
        out.push(d);
    }
}

/// Integer digits (no leading zeros), decimal digits and exponent of `x` (>= 0) in scientific notation whose
/// exponent is a multiple of `n_int`, rounded to `n_dec` decimals: Excel's `##0.0E+0`.
fn scientific(x: f64, n_int: usize, n_dec: usize) -> (String, String, i64) {
    if x == 0.0 {
        return ("0".repeat(n_int), "0".repeat(n_dec), 0);
    }
    let text = format!("{:.14e}", cut15(x));
    let (mant, e10) = text.split_once('e').unwrap_or((&text, "0"));
    let e10: i64 = e10.parse().unwrap_or(0);
    let mut dg: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).collect();
    // The exponent is a multiple of the number of integer placeholders; with none, the mantissa is below 1.
    let n = i64::try_from(n_int.max(1)).unwrap_or(1);
    let mut e = if n_int == 0 {
        e10 + 1
    } else {
        e10.div_euclid(n) * n
    };
    let k = usize::try_from(e10 - e + 1).unwrap_or(0);
    let need = k + n_dec;
    while dg.len() <= need {
        dg.push(b'0');
    }
    let up = dg.get(need).is_some_and(|&b| b >= b'5');
    dg.truncate(need);
    if up {
        let mut carry = true;
        for c in dg.iter_mut().rev() {
            if *c == b'9' {
                *c = b'0';
            } else {
                *c += 1;
                carry = false;
                break;
            }
        }
        if carry {
            dg.insert(0, b'1');
        }
    }
    let as_text = |b: &[u8]| b.iter().map(|&c| char::from(c)).collect::<String>();
    let int_len = dg.len() - n_dec;
    if int_len > n_int {
        // 999.96 rounded to 1000.0 is 1.0 of the next exponent step.
        e += n;
        return if n_int == 0 {
            (
                String::new(),
                format!("1{}", "0".repeat(n_dec.saturating_sub(1))),
                e,
            )
        } else {
            ("1".to_string(), "0".repeat(n_dec), e)
        };
    }
    let int = dg.get(..int_len).map(as_text).unwrap_or_default();
    let dec = dg.get(int_len..).map(as_text).unwrap_or_default();
    (int, dec, e)
}

/// False when `x` (>= 0) scaled by the pattern (percent signs, trailing commas) is not a finite number:
/// Excel shows `#`.
pub(super) fn fits(x: f64, p: &NumPlan) -> bool {
    (x * p.scale).is_finite()
}

/// The number `x` (>= 0) in this pattern, and whether any digit shown is not a zero (a negative number that
/// shows only zeros has no minus sign).
pub(super) fn apply(x: f64, p: &NumPlan, loc: Loc) -> (String, bool) {
    let x = x * p.scale;
    let (int_digits, dec_digits, exponent) = if p.scientific {
        let (i, d, e) = scientific(x, p.n_int, p.n_dec);
        (i, d, Some(e))
    } else {
        let s = fixed(x, p.n_dec);
        let (ip, dp) = s.split_once('.').unwrap_or((&s, ""));
        (ip.trim_start_matches('0').to_string(), dp.to_string(), None)
    };
    let nonzero = int_digits
        .bytes()
        .chain(dec_digits.bytes())
        .any(|b| b != b'0');
    let int_bytes = int_digits.as_bytes();
    let dec_bytes = dec_digits.as_bytes();
    let len = int_bytes.len();
    // The last decimal digit that is not a zero: `#` and `?` after it show nothing.
    let last_dec = dec_bytes.iter().rposition(|&b| b != b'0');
    let mut out = String::with_capacity(len + dec_bytes.len() + 8);
    let (mut int_i, mut dec_j) = (0usize, 0usize);
    for item in &p.items {
        match item {
            Item::Lit(s) => out.push_str(s),
            Item::Int(slot) => {
                let pos = p.n_int - 1 - int_i;
                if int_i == 0 {
                    // Digits beyond the leftmost placeholder join it.
                    for q in (p.n_int..len).rev() {
                        let d = int_bytes.get(len - 1 - q).copied().unwrap_or(b'0');
                        push_digit(&mut out, char::from(d), loc);
                        if p.grouping && q.is_multiple_of(3) {
                            out.push(',');
                        }
                    }
                }
                let digit = len
                    .checked_sub(pos + 1)
                    .and_then(|i| int_bytes.get(i))
                    .copied();
                let shown = match (digit, slot) {
                    (Some(d), _) => {
                        push_digit(&mut out, char::from(d), loc);
                        true
                    }
                    (None, Slot::Zero) => {
                        push_digit(&mut out, '0', loc);
                        true
                    }
                    (None, Slot::Space) => {
                        out.push(' ');
                        true
                    }
                    (None, Slot::Hash) => false,
                };
                if shown && p.grouping && pos > 0 && pos.is_multiple_of(3) {
                    out.push(',');
                }
                int_i += 1;
            }
            Item::Point => {
                // Without integer placeholders the integer digits come right before the point.
                if p.n_int == 0 {
                    for d in int_digits.chars() {
                        push_digit(&mut out, d, loc);
                    }
                }
                out.push('.');
            }
            Item::Dec(slot) => {
                let digit = dec_bytes.get(dec_j).copied().unwrap_or(b'0');
                let trailing = last_dec.is_none_or(|l| dec_j > l);
                match slot {
                    Slot::Zero => push_digit(&mut out, char::from(digit), loc),
                    _ if !trailing => push_digit(&mut out, char::from(digit), loc),
                    Slot::Space => out.push(' '),
                    Slot::Hash => {}
                }
                dec_j += 1;
            }
            Item::Exp { plus, digits } => {
                let e = exponent.unwrap_or(0);
                out.push('E');
                if e < 0 {
                    out.push('-');
                } else if *plus {
                    out.push('+');
                }
                let text = format!("{:0w$}", e.unsigned_abs(), w = *digits);
                for d in text.chars() {
                    push_digit(&mut out, d, loc);
                }
            }
        }
    }
    (out, nonzero)
}
