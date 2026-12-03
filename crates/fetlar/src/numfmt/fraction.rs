//! Excel's fraction formats: `# ?/?`, `# ??/??`, `# ?/4`, `?/?`, `0 0/0`.

use super::{fixed, group_digits};

/// How the denominator is written in the format code.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Den {
    /// Placeholders (`?`, `#`, `0`): the best approximation with up to this many digits.
    Digits(Vec<char>),
    /// A fixed denominator such as `4` or `16`.
    Fixed(u64),
}

#[derive(Debug, Clone)]
pub(super) struct FracPlan {
    pub pre: String,
    pub post: String,
    /// Placeholders of the whole part (`#`, `0`, `?`, `,`), None when the format has no whole part.
    pub whole: Option<Vec<char>>,
    /// The text between the whole part and the numerator, usually one space.
    pub sep: String,
    pub num: Vec<char>,
    pub den: Den,
}

/// Excel's approximation of `x` (x >= 0) by p/q with q <= `max_den`: the last convergent of the continued
/// fraction of x that fits. It is not always the closest fraction (5.5286 shows as 5 1/2 under `# ?/?`,
/// where 5 5/9 is nearer): Excel does not use the in-between fractions.
fn best_fraction(x: f64, max_den: u64) -> (u128, u128) {
    let max_den = u128::from(max_den.max(1));
    let (mut h0, mut k0, mut h1, mut k1) = (0u128, 1u128, 1u128, 0u128);
    let mut r = x;
    for _ in 0..64 {
        let a = r.floor();
        if !(0.0..1e18).contains(&a) {
            break;
        }
        let a = a as u128;
        let h2 = a.saturating_mul(h1).saturating_add(h0);
        let k2 = a.saturating_mul(k1).saturating_add(k0);
        if k2 > max_den {
            break;
        }
        (h0, k0, h1, k1) = (h1, k1, h2, k2);
        let frac = r - r.floor();
        if frac <= 1e-12 * r.abs().max(1.0) {
            break;
        }
        r = 1.0 / frac;
    }
    if k1 == 0 {
        (x.round() as u128, 1)
    } else {
        (h1, k1)
    }
}

/// Right-align `n` in the numerator placeholders: `0` pads with zeros, `?` with spaces, `#` not at all.
fn pad_left(n: u128, pat: &[char]) -> String {
    let digits = n.to_string();
    let missing = pat.len().saturating_sub(digits.len());
    let mut out = String::new();
    // Pattern characters left of the digits, outermost first.
    for &c in pat.iter().take(missing) {
        match c {
            '0' => out.push('0'),
            '?' => out.push(' '),
            _ => {}
        }
    }
    out.push_str(&digits);
    out
}

/// The denominator in its placeholders: `0` pads with zeros on the left, `?` with spaces on the right.
fn pad_right(d: u128, pat: &[char]) -> String {
    let digits = d.to_string();
    let missing = pat.len().saturating_sub(digits.len());
    let zeros = pat.iter().take(missing).filter(|c| **c == '0').count();
    let mut out = "0".repeat(zeros);
    out.push_str(&digits);
    for &c in pat.iter().take(missing) {
        if c == '?' {
            out.push(' ');
        }
    }
    out
}

/// A zero that stays an ASCII `0` in locales with their own digits: the lone zero Excel prints for a whole
/// part of 0 with no fraction beside it. The caller turns it into `0` after converting the other digits.
pub(super) const ASCII_ZERO: char = '\u{E0FF}';

/// What a fraction format shows for a number.
pub(super) enum Out {
    /// Whether the minus sign is wanted, and the fraction text (without literal text around it).
    Text(bool, String),
    /// Too large for the format: Excel shows `#`.
    Hashes,
    /// Not a fraction at all: shown as General.
    General,
}

/// The largest numerator of a fixed denominator without a whole part, and the largest number of a variable
/// denominator without a whole part: Excel shows `#` beyond them (read from Excel for Mac).
const MAX_FIXED_NUMERATOR: f64 = 32767.0;
const MAX_WITHOUT_WHOLE: f64 = 2_147_483_647.0;
/// A variable denominator whose numerator would be larger than this is replaced by the whole number over 1
/// (Excel for Mac: 1000000000.3 under `?/?` is 1000000000/1, not 7000000002/7).
const MAX_NUMERATOR: u128 = 2_147_483_647;

/// The fraction as Excel shows it (without a sign or literal text around it). `negative` is whether
/// the value is below zero.
pub(super) fn format(x: f64, negative: bool, p: &FracPlan) -> Out {
    let x = x.abs();
    if !x.is_finite() {
        return Out::General;
    }
    let (whole, num, den): (u128, u128, u128) = if x >= 1e15 {
        // Only a whole part shows such a number (`# ?/?` on 1e15 is "1000000000000000    "), with the digits
        // past the 15th as zeros; with none, or past about 1e38 (Excel runs out of width), it is `#`.
        if p.whole.is_none() || x >= 1e38 {
            return Out::Hashes;
        }
        let den = match &p.den {
            Den::Fixed(d) => u128::from((*d).max(1)),
            Den::Digits(_) => 1,
        };
        (fixed(x, 0).parse().unwrap_or(0), 0, den)
    } else {
        match (&p.den, &p.whole) {
            (Den::Fixed(d), w) => {
                let d = (*d).max(1);
                if w.is_some() {
                    let wh = x.floor();
                    let n = ((x - wh) * d as f64 + 0.5).floor() as u128;
                    if n >= u128::from(d) {
                        (wh as u128 + 1, 0, u128::from(d))
                    } else {
                        (wh as u128, n, u128::from(d))
                    }
                } else {
                    let n = (x * d as f64 + 0.5).floor();
                    if n > MAX_FIXED_NUMERATOR {
                        return Out::Hashes;
                    }
                    (0, n as u128, u128::from(d))
                }
            }
            (Den::Digits(pat), w) => {
                let digits = pat.len().clamp(1, 7) as u32;
                let max_den = 10u64.pow(digits) - 1;
                if w.is_some() {
                    let wh = x.floor();
                    let (n, d) = best_fraction(x - wh, max_den);
                    if n >= d {
                        (wh as u128 + 1, 0, d)
                    } else {
                        (wh as u128, n, d)
                    }
                } else {
                    if x >= MAX_WITHOUT_WHOLE {
                        return Out::Hashes;
                    }
                    let (n, d) = best_fraction(x, max_den);
                    if n > MAX_NUMERATOR {
                        // Too large a numerator: the nearest whole number over 1.
                        (0, x.round() as u128, 1)
                    } else {
                        (0, n, d)
                    }
                }
            }
        }
    };
    let den_text: String = match &p.den {
        Den::Digits(pat) => pad_right(den, pat),
        Den::Fixed(d) => d.to_string(),
    };
    let any_q = p.num.contains(&'?') || matches!(&p.den, Den::Digits(d) if d.contains(&'?'));
    let mut out = String::new();
    let minus;
    if let Some(wpat) = &p.whole {
        minus = negative;
        let frac_shown = num != 0 || p.num.contains(&'0');
        let shown = pad_whole(whole, wpat, !frac_shown);
        out.push_str(&shown);
        if frac_shown {
            if !shown.is_empty() || p.num.contains(&'?') {
                out.push_str(&p.sep);
            }
            out.push_str(&pad_left(num, &p.num));
            out.push('/');
            out.push_str(&den_text);
        } else if any_q {
            // No fraction: spaces where it would be (for `?`), nothing for `#`.
            out.push_str(&p.sep);
            out.extend(std::iter::repeat_n(
                ' ',
                p.num.len() + 1 + den_text.chars().count(),
            ));
        }
    } else {
        minus = negative && num != 0;
        out.push_str(&pad_left(num, &p.num));
        out.push('/');
        out.push_str(&den_text);
    }
    Out::Text(minus, out)
}

/// The whole part: digits padded by the placeholders; a zero shows only as `0` when `alone` (no fraction).
fn pad_whole(whole: u128, pat: &[char], alone: bool) -> String {
    let grouping = pat.contains(&',');
    let pat: Vec<char> = pat.iter().copied().filter(|c| *c != ',').collect();
    if whole == 0 {
        if alone {
            // Nothing else would show: Excel shows a single 0 (padded for `?`).
            let mut out = String::new();
            for &c in pat.iter().take(pat.len().saturating_sub(1)) {
                if c == '?' {
                    out.push(' ');
                } else if c == '0' {
                    out.push('0');
                }
            }
            out.push(ASCII_ZERO);
            return out;
        }
        let mut out = String::new();
        for &c in &pat {
            match c {
                '0' => out.push('0'),
                '?' => out.push(' '),
                _ => {}
            }
        }
        return out;
    }
    let s = pad_left(whole, &pat);
    if grouping {
        group_digits(&s)
    } else {
        s
    }
}
