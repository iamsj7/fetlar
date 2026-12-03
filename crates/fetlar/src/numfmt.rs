//! Excel number formats: a cell value shown the way Excel displays it (dates, times, percentages, currency,
//! thousands separators, scientific, literal sections, Excel's General).

mod fraction;
mod hijri;
mod locale;
mod number;

use crate::util::strip;
use locale::Loc;
use regex::Regex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::LazyLock;

/// Excel refuses format codes longer than this; they read as General. It also bounds every width below.
const MAX_CODE_CHARS: usize = 255;

pub fn builtin(id: i64) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "mm-dd-yy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yy h:mm",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mmss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

// ---------- Excel's rounding of fixed-point numbers ----------

/// `x` with `d` decimals the way Excel rounds: the number is first cut to the 15 significant digits Excel
/// keeps (so 2.675 is 2.675, not the binary 2.67499999...), then rounded half away from zero (2.675 -> 2.68,
/// 0.125 -> 0.13, 2.5 -> 3, -2.5 -> -3).
///
/// Works on the shortest round-trip decimal form S of the number (at most 15 digits for any number typed
/// into a cell): rounding S at the d-th decimal is the answer. A longer S (a computed value such as
/// 0.30000000000000004) is first rounded to 15 digits.
pub(crate) fn fixed(x: f64, d: usize) -> String {
    let d = d.min(number::MAX_SLOTS);
    if x.is_finite() && x.abs() >= 1e15 {
        // More digits than Excel keeps: 15 significant digits, then zeros.
        let sci = format!("{:.14e}", cut15(x.abs()));
        let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
        let exp: usize = e.parse().unwrap_or(15);
        let mut out = String::with_capacity(exp + d + 3);
        if x < 0.0 {
            out.push('-');
        }
        out.extend(m.chars().filter(char::is_ascii_digit));
        out.extend(std::iter::repeat_n('0', (exp + 1).saturating_sub(15)));
        if d > 0 {
            out.push('.');
            out.extend(std::iter::repeat_n('0', d));
        }
        return out;
    }
    if !x.is_finite() {
        return format!("{x}");
    }
    let mut s = format!("{x}");
    if s.bytes().filter(u8::is_ascii_digit).count() > 15 && significant_digits(&s) > 15 {
        // Excel keeps 15 significant digits.
        s = format!("{}", cut15(x));
    }
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.as_str()),
    };
    let (ip, fp) = body.split_once('.').unwrap_or((body, ""));
    if fp.len() <= d {
        let mut out = String::with_capacity(s.len() + d + 1);
        out.push_str(&s);
        if d > 0 {
            if fp.is_empty() {
                out.push('.');
            }
            out.extend(std::iter::repeat_n('0', d - fp.len()));
        }
        return out;
    }
    // fp.len() > d here, so both are Some.
    let (Some(kept), Some(&next)) = (fp.as_bytes().get(..d), fp.as_bytes().get(d)) else {
        return format!("{x:.d$}");
    };
    // Round the decimal string at position d, half away from zero.
    let mut digits: Vec<u8> = ip.bytes().chain(kept.iter().copied()).collect();
    if next >= b'5' {
        let mut carry = true;
        for c in digits.iter_mut().rev() {
            if *c == b'9' {
                *c = b'0';
            } else {
                *c += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    let int_len = digits.len() - d;
    let (int_digits, dec_digits) = digits.split_at_checked(int_len).unwrap_or((&digits, &[]));
    let mut out = String::with_capacity(digits.len() + 2);
    if neg {
        out.push('-');
    }
    out.extend(int_digits.iter().map(|&b| char::from(b)));
    if d > 0 {
        out.push('.');
        out.extend(dec_digits.iter().map(|&b| char::from(b)));
    }
    out
}

/// `x` cut to the 15 significant digits Excel keeps: rounded half up, except an exact tie at the 16th digit,
/// which goes toward zero (999999999999999.5 is 999999999999999, 1234567890123455 is 1234567890123450).
fn cut15(x: f64) -> f64 {
    let exact = format!("{:.40e}", x.abs());
    let digits: Vec<u8> = exact
        .split('e')
        .next()
        .unwrap_or("")
        .bytes()
        .filter(u8::is_ascii_digit)
        .collect();
    let tie = digits.get(15) == Some(&b'5') && digits.iter().skip(16).all(|&b| b == b'0');
    if tie {
        // Drop the tie digit: 15 digits, truncated.
        let head: String = digits.iter().take(15).map(|&b| char::from(b)).collect();
        let exp = exact.split_once('e').map_or("0", |(_, e)| e);
        let text = format!(
            "{}.{}e{exp}",
            head.get(..1).unwrap_or("0"),
            head.get(1..).unwrap_or("")
        );
        return text
            .parse::<f64>()
            .ok()
            .filter(|y| y.is_finite())
            .map_or(x, |y| if x < 0.0 { -y } else { y });
    }
    // Near f64::MAX the rounded text no longer fits: keep the number.
    format!("{x:.14e}")
        .parse::<f64>()
        .ok()
        .filter(|y| y.is_finite())
        .unwrap_or(x)
}

/// Number of significant digits in a plain decimal string such as "0.0012300" or "-123.45".
fn significant_digits(s: &str) -> usize {
    let digits: Vec<u8> = s.bytes().filter(u8::is_ascii_digit).collect();
    let lead = digits.iter().take_while(|&&b| b == b'0').count();
    let trimmed = if s.contains('.') {
        digits.len()
            - digits
                .iter()
                .rev()
                .take_while(|&&b| b == b'0')
                .count()
                .min(digits.len() - lead)
    } else {
        digits.len()
    };
    trimmed.saturating_sub(lead)
}

/// Mantissa and exponent of `x` in scientific notation with `d` decimals, Excel's way: the 15 significant
/// digits first, then half away from zero (2.675 with 2 decimals is "2.68", exponent 0).
fn sci_parts(x: f64, d: usize) -> (String, i32) {
    let sci = format!("{:.14e}", cut15(x.abs()));
    let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut exp: i32 = e.parse().unwrap_or(0);
    let mut digits: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).collect();
    if d + 1 < digits.len() {
        let up = digits.get(d + 1).is_some_and(|&b| b >= b'5');
        digits.truncate(d + 1);
        if up {
            let mut carry = true;
            for c in digits.iter_mut().rev() {
                if *c == b'9' {
                    *c = b'0';
                } else {
                    *c += 1;
                    carry = false;
                    break;
                }
            }
            if carry {
                digits.insert(0, b'1');
                digits.truncate(d + 1);
                exp += 1;
            }
        }
    }
    while digits.len() < d + 1 {
        digits.push(b'0');
    }
    let mut out = String::with_capacity(d + 3);
    if x < 0.0 {
        out.push('-');
    }
    for (i, &b) in digits.iter().enumerate() {
        if i == 1 {
            out.push('.');
        }
        out.push(char::from(b));
    }
    (out, exp)
}

/// Insert thousands separators into a run of digits (optionally signed).
fn group_digits(digits: &str) -> String {
    let (sign, d) = match digits.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", digits),
    };
    let mut out = String::with_capacity(d.len() + d.len() / 3 + 1);
    out.push_str(sign);
    for (i, ch) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Excel keeps no numbers this small: 1E-320 and the like are stored, and shown, as 0.
fn flush_tiny(v: f64) -> f64 {
    if v.abs() <= f64::MIN_POSITIVE {
        0.0
    } else {
        v
    }
}

/// The 15 significant digits Excel keeps of `a` (> 0), trailing zeros dropped, and the decimal exponent of
/// the first digit.
fn sig15(a: f64) -> (String, i32) {
    // The shortest decimal that reads back as `a`: when it has at most 15 digits, it is the 15-digit value.
    let short = format!("{a:e}");
    let (m, e) = short.split_once('e').unwrap_or((&short, "0"));
    let digits: String = m.chars().filter(char::is_ascii_digit).collect();
    if digits.len() <= 15 {
        return (digits, e.parse().unwrap_or(0));
    }
    let sci = format!("{:.14e}", cut15(a));
    let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut digits: String = m.chars().filter(char::is_ascii_digit).collect();
    let kept = digits.trim_end_matches('0').len().max(1);
    digits.truncate(kept);
    (digits, e.parse().unwrap_or(0))
}

/// Excel's General format, as it shows in a cell of default width: at most 11 characters (the minus sign is
/// not counted). A number whose exact value (15 significant digits) fits is shown exactly; from 0.0001 up to
/// 99999999999 a longer number is rounded to fit; anything else is scientific with at most 6 significant
/// digits ("7.9E+11", "1.24745E+11", "1.41801E-12").
pub fn general(v: f64) -> String {
    const WIDTH: usize = 11;
    let v = flush_tiny(v);
    if !v.is_finite() {
        return if v.is_nan() {
            "nan".into()
        } else if v > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    if v == 0.0 {
        return "0".into();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let a = v.abs();
    if a < 1e11 && a.fract() == 0.0 {
        // A whole number of at most 11 digits.
        return format!("{sign}{}", a as u64);
    }
    let (digits, exp) = sig15(a);
    let n = digits.len();
    let (exact_len, exact_decimals) = if exp >= 0 {
        let int_len = exp as usize + 1;
        (
            if n <= int_len { int_len } else { n + 1 },
            n.saturating_sub(int_len),
        )
    } else {
        let lead = (-exp - 1) as usize;
        (2 + lead + n, lead + n)
    };
    let trim = |s: String| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if exact_len <= WIDTH {
        let mut out = String::with_capacity(exact_len + 1);
        out.push_str(sign);
        if exp >= 0 {
            let int_len = exp as usize + 1;
            if n <= int_len {
                out.push_str(&digits);
                out.extend(std::iter::repeat_n('0', int_len - n));
            } else {
                out.push_str(digits.get(..int_len).unwrap_or(""));
                out.push('.');
                out.push_str(digits.get(int_len..).unwrap_or(""));
            }
        } else {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', exact_decimals - n));
            out.push_str(&digits);
        }
        return out;
    }
    if (-4..=10).contains(&exp) {
        let int_len = if exp >= 0 { exp as usize + 1 } else { 1 };
        let decimals = WIDTH.saturating_sub(int_len + 1);
        let s = trim(fixed(a, decimals));
        if s.len() <= WIDTH {
            return format!("{sign}{s}");
        }
    }
    let mut out = String::new();
    for d in (0..=5).rev() {
        let (mant, e) = sci_parts(a, d);
        out = format!(
            "{}E{}{:02}",
            trim(mant),
            if e < 0 { '-' } else { '+' },
            e.abs()
        );
        if out.len() <= WIDTH {
            break;
        }
    }
    format!("{sign}{out}")
}

// ---------- format code analysis ----------

#[derive(Debug, Clone)]
enum Plan {
    General(Loc),
    Date(String, Option<char>, Loc),
    Literal(String),
    Number(number::NumPlan, Loc),
    Fraction(fraction::FracPlan, Loc),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

/// A section condition such as `[>100]`.
#[derive(Debug, Clone, Copy)]
struct Cond {
    op: Op,
    num: f64,
}

impl Cond {
    fn parse(inner: &str) -> Option<Cond> {
        let t = inner.trim();
        let (op, rest) = if let Some(r) = t.strip_prefix("<=") {
            (Op::Le, r)
        } else if let Some(r) = t.strip_prefix(">=") {
            (Op::Ge, r)
        } else if let Some(r) = t.strip_prefix("<>") {
            (Op::Ne, r)
        } else if let Some(r) = t.strip_prefix('<') {
            (Op::Lt, r)
        } else if let Some(r) = t.strip_prefix('>') {
            (Op::Gt, r)
        } else {
            (Op::Eq, t.strip_prefix('=')?)
        };
        let num: f64 = rest.trim().parse().ok().filter(|n: &f64| n.is_finite())?;
        Some(Cond { op, num })
    }

    fn test(self, v: f64) -> bool {
        match self.op {
            Op::Lt => v < self.num,
            Op::Le => v <= self.num,
            Op::Gt => v > self.num,
            Op::Ge => v >= self.num,
            Op::Eq => v == self.num,
            Op::Ne => v != self.num,
        }
    }

    /// True when a number that fails this condition shows without its minus sign in the catch-all section
    /// (Excel): inequalities against a threshold of zero or below (`[>0]`, `[>=0]`, `[>-1]`, `[<-1]`).
    fn drops_sign_when_failed(self) -> bool {
        matches!(self.op, Op::Lt | Op::Le | Op::Gt | Op::Ge) && self.num <= 0.0
    }

    /// True when only negative numbers can satisfy the condition: Excel then shows the number without its
    /// minus sign, as it does in the negative section of a plain `positive;negative` format.
    fn negative_only(self) -> bool {
        match self.op {
            Op::Lt => self.num <= 0.0,
            Op::Le | Op::Eq => self.num < 0.0,
            _ => false,
        }
    }
}

/// One section of a format code: its condition, if it has one, and what it shows.
#[derive(Debug, Clone)]
struct Sec {
    cond: Option<Cond>,
    plan: Plan,
}

fn split_sections(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    let mut chars = code.chars();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            q = !q;
        } else if ch == '\\' {
            if let Some(next) = chars.next() {
                cur.push(ch);
                cur.push(next);
                continue;
            }
        }
        if ch == ';' && !q {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

/// Compiles one of the constant patterns below. They are fixed at build time and exercised by the tests,
/// so this cannot fail at run time.
#[allow(clippy::expect_used)]
fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("constant regex")
}

static BRACKETS: LazyLock<Regex> = LazyLock::new(|| re(r"\[([^\]]*)\]"));
static ELAPSED: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:h+|m+|s+)$"));
static QUOTED_OR_ESC: LazyLock<Regex> = LazyLock::new(|| re(r#""[^"]*"|\\."#));
static YMDHS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)[ymdhs]"));
static DIGIT_PH: LazyLock<Regex> = LazyLock::new(|| re(r"[0#?]"));
static LITS: LazyLock<Regex> = LazyLock::new(|| re(r#""([^"]*)"|\\(.)"#));
static PAD: LazyLock<Regex> = LazyLock::new(|| re(r"_."));
static FILL: LazyLock<Regex> = LazyLock::new(|| re(r"\*."));
static FRACTION: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:(?P<w>[0#?][0#?,]*)(?P<sep>[^0-9#?/,.]+))?(?P<n>[0#?]+)/(?P<d>[0-9#?]+)")
});
static FRAC_AFTER_S: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)s\.0+"));

/// A section with its brackets taken out.
struct Stripped {
    text: String,
    elapsed: Option<char>,
    loc: Loc,
    cond: Option<Cond>,
}

/// Remove [Red], [$-409], [>100]; turn [$€-x] into the literal symbol.
fn strip_brackets(sec: &str) -> Stripped {
    let mut elapsed = None;
    let mut loc = Loc::default();
    let mut cond = None;
    let out = BRACKETS.replace_all(sec, |c: &regex::Captures| {
        let inner = &c[1];
        if let Some(l) = Loc::parse(inner) {
            loc = Loc {
                hijri: loc.hijri || l.hijri,
                uaq: loc.uaq || l.uaq,
                ..l
            };
        }
        if let Some(rest) = inner.strip_prefix('$') {
            let sym = rest.split('-').next().unwrap_or("");
            return if sym.is_empty() {
                String::new()
            } else {
                format!("\"{sym}\"")
            };
        }
        if ELAPSED.is_match(inner) {
            elapsed = inner.chars().next().map(|c| c.to_ascii_lowercase());
            return inner.to_string();
        }
        if cond.is_none() {
            cond = Cond::parse(inner);
        }
        String::new()
    });
    Stripped {
        text: out.into_owned(),
        elapsed,
        loc,
        cond,
    }
}

fn is_date(sec: &str) -> bool {
    let body = QUOTED_OR_ESC.replace_all(sec, "");
    // `.000` right after seconds are fractions of a second, not digit placeholders.
    let body = FRAC_AFTER_S.replace_all(&body, "s");
    YMDHS.is_match(&body) && !DIGIT_PH.is_match(&body)
}

/// True when the section starts (after colour and condition brackets) with `B2`: the Hijri calendar.
fn hijri_prefix(raw: &str) -> bool {
    let mut rest = raw.trim_start();
    while rest.starts_with('[') && !rest.starts_with("[$") {
        match rest.split_once(']') {
            Some((_, r)) => rest = r.trim_start(),
            None => return false,
        }
    }
    rest.starts_with("B2") || rest.starts_with("b2")
}

/// The section without a leading `B2` / `B1`-style calendar prefix (and the brackets before it).
fn strip_calendar_prefix(sec: &str) -> &str {
    let t = sec.trim_start();
    match t.get(..2) {
        Some(p) if p.eq_ignore_ascii_case("b2") || p.eq_ignore_ascii_case("b1") => {
            t.get(2..).unwrap_or(t)
        }
        _ => sec,
    }
}

/// The long date and time Excel for Mac shows for `[$-F800]` and `[$-F400]` (US English settings).
const SYSTEM_DATE: &str = "dddd, mmmm d, yyyy";
const SYSTEM_TIME: &str = "h:mm:ss AM/PM";

fn plan(code: &str) -> Vec<Sec> {
    let mut secs = Vec::new();
    let raws = split_sections(code);
    let single = raws.len() == 1;
    // Whether a section is a text section (`@`): the last of several is not a number section.
    let mut text_sections: Vec<bool> = Vec::new();
    // A locale in one section applies to all of them (the system date and time only to their own).
    let shared = raws
        .iter()
        .map(|r| strip_brackets(r).loc)
        .find(|l| l.explicit)
        .map(|l| Loc { sys: None, ..l });
    for raw in raws {
        let Stripped {
            text: sec,
            elapsed,
            mut loc,
            cond,
        } = strip_brackets(&raw);
        if let (false, Some(shared)) = (loc.explicit, shared) {
            loc = shared;
        }
        text_sections.push(QUOTED_OR_ESC.replace_all(&sec, "").contains('@'));
        let mut push = |plan: Plan| secs.push(Sec { cond, plan });
        match loc.sys {
            Some(locale::Sys::Date) => {
                push(Plan::Date(SYSTEM_DATE.into(), None, Loc::default()));
                continue;
            }
            Some(locale::Sys::Time) => {
                push(Plan::Date(SYSTEM_TIME.into(), None, Loc::default()));
                continue;
            }
            None => {}
        }
        let st = strip(&sec);
        let bare = PAD.replace_all(st, "");
        let bare = strip(&bare);
        if sec.is_empty() && !single {
            // An empty section shows nothing.
            push(Plan::Literal(String::new()));
            continue;
        }
        // Text sections (`@`, `@" x"`) show a number as General.
        let unquoted = QUOTED_OR_ESC.replace_all(&sec, "");
        let text_only = unquoted.contains('@') && !DIGIT_PH.is_match(&unquoted);
        if st.is_empty() || bare.eq_ignore_ascii_case("general") || text_only {
            push(Plan::General(loc));
            continue;
        }
        if is_date(&sec) {
            // A `B2` prefix before any locale asks for the Hijri calendar, with Arabic names unless a
            // locale says otherwise. After a locale bracket it does nothing.
            if hijri_prefix(&raw) {
                loc.hijri = true;
                if !loc.explicit {
                    loc.names = locale::Names::Arabic;
                }
            }
            let sec = strip_calendar_prefix(&sec).to_string();
            push(Plan::Date(sec, elapsed, loc));
            continue;
        }
        let mut lits: Vec<String> = Vec::new();
        let body = LITS.replace_all(&sec, |c: &regex::Captures| {
            lits.push(
                c.get(1)
                    .or(c.get(2))
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default(),
            );
            // A private-use placeholder: no digits for the number pattern to see.
            char::from_u32(0xE000 + lits.len() as u32 - 1)
                .unwrap_or('\u{E000}')
                .to_string()
        });
        let body = PAD.replace_all(&body, " ");
        let body = FILL.replace_all(&body, "").into_owned();
        let restore_char = |c: char| -> String {
            lits.get((c as u32 - 0xE000) as usize)
                .cloned()
                .unwrap_or_else(|| c.to_string())
        };
        let restore = |t: &str| -> String {
            t.chars()
                .map(|c| {
                    if ('\u{E000}'..='\u{F8FF}').contains(&c) {
                        restore_char(c)
                    } else {
                        c.to_string()
                    }
                })
                .collect()
        };
        if let Some(c) = FRACTION.captures(&body) {
            let whole_m = c.name("w");
            let (Some(n), Some(d), Some(all)) = (c.name("n"), c.name("d"), c.get(0)) else {
                push(Plan::General(loc));
                continue;
            };
            let den_text = d.as_str();
            let den = if den_text.chars().all(|ch| ch.is_ascii_digit())
                && den_text.chars().any(|ch| ch != '0')
            {
                // Excel refuses a fixed denominator of more than five digits: the format is invalid.
                match den_text.parse::<u64>() {
                    Ok(d) if d < 100_000 => fraction::Den::Fixed(d),
                    _ => {
                        push(Plan::General(loc));
                        continue;
                    }
                }
            } else {
                fraction::Den::Digits(den_text.chars().take(MAX_CODE_CHARS).collect())
            };
            push(Plan::Fraction(
                fraction::FracPlan {
                    pre: restore(body.get(..all.start()).unwrap_or_default()),
                    post: restore(body.get(all.end()..).unwrap_or_default()),
                    whole: whole_m.map(|m| m.as_str().chars().take(MAX_CODE_CHARS).collect()),
                    sep: c
                        .name("sep")
                        .map(|m| restore(m.as_str()))
                        .unwrap_or_default(),
                    num: n.as_str().chars().take(MAX_CODE_CHARS).collect(),
                    den,
                },
                loc,
            ));
            continue;
        }
        match number::parse(&body, &restore_char) {
            Some(np) => push(Plan::Number(np, loc)),
            None => push(Plan::Literal(restore(&body))),
        }
    }
    if secs.len() > 1 && text_sections.last() == Some(&true) {
        secs.pop();
        // A conditional number section followed only by a text section: no other number takes the rest.
        if let [Sec { cond: Some(_), .. }] = secs.as_slice() {
            secs.push(Sec {
                cond: Some(Cond {
                    op: Op::Lt,
                    num: f64::NEG_INFINITY,
                }),
                plan: Plan::Literal(String::new()),
            });
        }
    }
    secs
}

thread_local! {
    static PLANS: RefCell<HashMap<String, Arc<Vec<Sec>>>> = RefCell::new(HashMap::new());
}

fn cached_plan(code: &str) -> Arc<Vec<Sec>> {
    PLANS.with(|p| {
        if let Some(v) = p.borrow().get(code) {
            return v.clone();
        }
        let v = Arc::new(plan(code));
        let mut m = p.borrow_mut();
        if m.len() >= 4096 {
            m.clear();
        }
        m.insert(code.to_string(), v.clone());
        v
    })
}

/// A format code analysed once, for formatting many cells.
#[derive(Clone)]
pub struct Format {
    plans: Option<Arc<Vec<Sec>>>, // None: General
}

impl Format {
    pub fn new(code: &str) -> Format {
        if code.is_empty() || code == "General" || code.chars().count() > MAX_CODE_CHARS {
            Format { plans: None }
        } else {
            Format {
                plans: Some(cached_plan(code)),
            }
        }
    }

    pub fn general() -> Format {
        Format { plans: None }
    }

    pub fn apply(&self, v: f64, date1904: bool) -> String {
        match &self.plans {
            Some(p) if v.is_finite() => apply_plans(p, v, date1904),
            _ => general(v),
        }
    }
}

/// Whether a format code shows dates or times (any of its sections does).
pub fn is_date_format(code: &str) -> bool {
    if code.is_empty() || code.chars().count() > MAX_CODE_CHARS {
        return false;
    }
    split_sections(code)
        .iter()
        .any(|raw| is_date(&strip_brackets(raw).text))
}

/// The number as Excel displays it with this format code (common formats; General otherwise).
pub fn format_number(v: f64, code: &str, date1904: bool) -> String {
    if code.is_empty() || code == "General" || code.chars().count() > MAX_CODE_CHARS {
        return general(v);
    }
    if !v.is_finite() {
        return general(v);
    }
    apply_plans(&cached_plan(code), v, date1904)
}

/// What a number is shown with.
enum Choice<'a> {
    /// A section, and whether the number is shown without its minus sign.
    Section(&'a Plan, bool),
    /// General, and whether without the minus sign.
    General(bool),
    /// No section takes the number: Excel fills the cell with `#`.
    Hashes,
}

/// The section Excel picks for `v`.
///
/// Without conditions: one section for everything; two for zero and above, and below zero (shown without a
/// minus sign); three for above zero, below zero and zero. A section with a condition takes the numbers that
/// satisfy it, first match wins. Sections without one then mean: the first, above zero; the second, below
/// zero when a third follows (without a minus sign), else everything left; the third, everything left. A
/// single section with a condition shows General for the numbers that do not satisfy it. A number no section
/// takes is shown as `#`.
fn choose(secs: &[Sec], v: f64) -> Choice<'_> {
    let n = secs.len().min(3);
    if let (1, Some(first)) = (n, secs.first()) {
        return match first.cond {
            None => Choice::Section(&first.plan, false),
            Some(c) if c.test(v) => Choice::Section(&first.plan, c.negative_only()),
            Some(c) => Choice::General(c.drops_sign_when_failed()),
        };
    }
    let explicit = secs.iter().take(n).any(|s| s.cond.is_some());
    for (i, sec) in secs.iter().take(n).enumerate() {
        let (hit, drop) = match sec.cond {
            Some(c) => (c.test(v), c.negative_only()),
            None => match (explicit, i, n) {
                (false, 0, 2) => (v >= 0.0, false),
                (false, 1, 2) => (v < 0.0, true),
                (false, 0, _) | (true, 0, _) => (v > 0.0, false),
                (false, 1, _) | (true, 1, 3) => (v < 0.0, true),
                // The catch-all after a first condition such as `[>=0]` shows a negative number without sign.
                (true, 1, 2) => (
                    true,
                    secs.first()
                        .and_then(|s| s.cond)
                        .is_some_and(Cond::drops_sign_when_failed),
                ),
                _ => (true, false),
            },
        };
        if hit {
            return Choice::Section(&sec.plan, drop);
        }
    }
    Choice::Hashes
}

fn apply_plans(secs: &[Sec], v: f64, date1904: bool) -> String {
    let v = flush_tiny(v);
    let (plan, drop_sign) = match choose(secs, v) {
        Choice::Section(plan, drop) => (plan, drop),
        Choice::General(drop) => return general(if drop { v.abs() } else { v }),
        Choice::Hashes => return HASHES.into(),
    };
    let shown = if drop_sign { v.abs() } else { v };
    match plan {
        Plan::General(loc) => {
            let g = general(shown);
            if loc.digits >= 2 {
                locale::digits(&g, loc.digits)
            } else {
                g
            }
        }
        // Excel shows `#` for a negative date, whatever section it is in (the 1904 system shows a minus sign).
        Plan::Date(..) if v < 0.0 && !date1904 => HASHES.into(),
        Plan::Date(sec, elapsed, loc) => fmt_date(shown, sec, *elapsed, date1904, *loc),
        Plan::Literal(s) if shown < 0.0 && !s.is_empty() => format!("-{s}"),
        Plan::Literal(s) => s.clone(),
        Plan::Number(np, _) if !number::fits(shown.abs(), np) => HASHES.into(),
        Plan::Number(np, loc) => {
            // A negative number that shows only zeros has no minus sign.
            let (out, nonzero) = number::apply(shown.abs(), np, *loc);
            if shown < 0.0 && nonzero {
                format!("-{out}")
            } else {
                out
            }
        }
        Plan::Fraction(fp, loc) => match fraction::format(shown, shown < 0.0, fp) {
            fraction::Out::Text(minus, core) => {
                let core = match (loc.digits >= 2, core.contains(fraction::ASCII_ZERO)) {
                    (false, false) => core,
                    _ => locale::digits(&core, loc.digits).replace(fraction::ASCII_ZERO, "0"),
                };
                format!(
                    "{}{}{}{}",
                    if minus { "-" } else { "" },
                    fp.pre,
                    core,
                    fp.post
                )
            }
            fraction::Out::Hashes => HASHES.into(),
            fraction::Out::General => general(v),
        },
    }
}

/// What Excel shows when a number does not fit its format: the cell filled with `#`. Excel fills the width of
/// the column, which a file does not say, so this is four.
const HASHES: &str = "####";

// ---------- dates ----------

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The first `n` characters of a name (the whole name if shorter).
fn prefix(name: &str, n: usize) -> String {
    name.chars().take(n).collect()
}

/// Month name for the locale and calendar; `len` is 3 (mmm), 4 (mmmm) or 1 (mmmmm).
fn month_text(loc: Loc, month: i64, len: usize) -> String {
    let i = usize::try_from(month - 1).unwrap_or(usize::MAX);
    let full = if loc.hijri {
        let names = if loc.arabic() {
            &hijri::MONTHS_AR
        } else {
            &hijri::MONTHS_EN
        };
        names.get(i).copied().unwrap_or_default()
    } else if loc.arabic() {
        locale::month_name(loc.names, month).unwrap_or_default()
    } else {
        MONTHS.get(i).copied().unwrap_or_default()
    };
    match len {
        1 => prefix(full, 1),
        3 if !loc.arabic() && !loc.hijri => prefix(full, 3),
        _ => full.to_string(),
    }
}

/// Day name for the locale and calendar; `len` is 3 (ddd) or 4 (dddd). Monday = 0.
fn day_text(loc: Loc, weekday: usize, len: usize) -> String {
    let full = if loc.arabic() {
        locale::day_name(loc.names, weekday).unwrap_or_default()
    } else if loc.hijri && !loc.uaq {
        hijri::DAYS_EN.get(weekday).copied().unwrap_or_default()
    } else {
        DAYS.get(weekday).copied().unwrap_or_default()
    };
    if len == 3 && !loc.arabic() && (!loc.hijri || loc.uaq) {
        prefix(full, 3)
    } else {
        full.to_string()
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const DAY_US: i128 = 86_400_000_000;

#[derive(Clone, Copy)]
struct DateTime {
    serial: i64, // the Excel serial day number
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    micro: i64,
    weekday: usize, // Monday = 0
}

impl DateTime {
    /// From microseconds since serial 0 (Excel's own day numbering, with its 1900 leap-year bug).
    fn from_micros(total: i128, date1904: bool) -> Option<DateTime> {
        let serial = i64::try_from(total.div_euclid(DAY_US)).ok()?;
        let rem = i64::try_from(total.rem_euclid(DAY_US)).ok()?;
        let (year, month, day, weekday) = if date1904 {
            let days = days_from_civil(1904, 1, 1) + serial;
            let (y, m, d) = civil_from_days(days);
            (y, m, d, (days + 3).rem_euclid(7) as usize)
        } else {
            // Excel counts 1900-01-00 as day 0, has a 1900-02-29 as day 60 and calls day 1 a Sunday.
            let (y, m, d) = match serial {
                0 => (1900, 1, 0),
                60 => (1900, 2, 29),
                ..=59 => civil_from_days(days_from_civil(1899, 12, 31) + serial),
                _ => civil_from_days(days_from_civil(1899, 12, 30) + serial),
            };
            (y, m, d, (serial + 5).rem_euclid(7) as usize)
        };
        if !(1..=9999).contains(&year) {
            return None;
        }
        Some(DateTime {
            serial,
            year,
            month,
            day,
            hour: rem / 3_600_000_000,
            minute: rem / 60_000_000 % 60,
            second: rem / 1_000_000 % 60,
            micro: rem % 1_000_000,
            weekday,
        })
    }
}

/// A date format token or literal text.
#[derive(PartialEq)]
enum Tok {
    Lit(String),
    Tok(String),
}

fn date_tokens(sec: &str) -> Vec<Tok> {
    let chars: Vec<char> = sec.chars().collect();
    let mut tokens: Vec<Tok> = Vec::new();
    let mut i = 0;
    while let Some(&ch) = chars.get(i) {
        let rest = chars.get(i + 1..).unwrap_or(&[]);
        if ch == '"' {
            let len = rest.iter().position(|c| *c == '"').unwrap_or(rest.len());
            tokens.push(Tok::Lit(rest.iter().take(len).collect()));
            i += len + 2;
            continue;
        }
        if let (true, Some(next)) = (ch == '\\', rest.first()) {
            tokens.push(Tok::Lit(next.to_string()));
            i += 2;
            continue;
        }
        if (ch == '_' || ch == '*') && !rest.is_empty() {
            tokens.push(Tok::Lit(if ch == '_' { " ".into() } else { String::new() }));
            i += 2;
            continue;
        }
        // am/pm and a/p, in any case.
        let word: String = chars
            .iter()
            .skip(i)
            .take(5)
            .collect::<String>()
            .to_lowercase();
        if word == "am/pm" {
            tokens.push(Tok::Tok(chars.iter().skip(i).take(5).collect()));
            i += 5;
            continue;
        }
        if word.starts_with("a/p") {
            tokens.push(Tok::Tok(chars.iter().skip(i).take(3).collect()));
            i += 3;
            continue;
        }
        let lower = ch.to_ascii_lowercase();
        if matches!(lower, 'y' | 'm' | 'd' | 'h' | 's') {
            // A run of the same letter is one token: its length picks the form.
            let run = chars
                .iter()
                .skip(i)
                .take_while(|c| c.to_ascii_lowercase() == lower)
                .count();
            let canon = match (lower, run) {
                ('y', 1 | 2) => "yy".to_string(),
                ('y', _) => "yyyy".to_string(),
                ('m', 1..=4) | ('d', 1..=4) => lower.to_string().repeat(run),
                ('m', 5) => "mmmmm".to_string(),
                ('m', _) => "mmmm".to_string(),
                ('d', _) => "dddd".to_string(),
                (_, 1) => lower.to_string(),
                _ => lower.to_string().repeat(2),
            };
            tokens.push(Tok::Tok(canon));
            i += run;
            continue;
        }
        if ch == '.' && rest.first() == Some(&'0') {
            let n = 1 + rest.iter().take_while(|c| **c == '0').count();
            tokens.push(Tok::Tok(chars.iter().skip(i).take(n).collect()));
            i += n;
            continue;
        }
        tokens.push(Tok::Lit(ch.to_string()));
        i += 1;
    }
    tokens
}

fn fmt_date(v: f64, sec: &str, elapsed: Option<char>, date1904: bool, loc: Loc) -> String {
    let tokens = date_tokens(sec);
    let ampm = tokens
        .iter()
        .any(|t| matches!(t, Tok::Tok(t) if t.eq_ignore_ascii_case("am/pm") || t.eq_ignore_ascii_case("a/p")));
    // Round to the displayed precision: seconds, or the fraction digits of a `.0` token.
    let digits = tokens
        .iter()
        .find_map(|t| match t {
            Tok::Tok(t) if t.starts_with('.') => Some(t.len() - 1),
            _ => None,
        })
        .unwrap_or(0)
        .min(6);
    // Excel takes the day fraction times 86400 (times 10^n for n fraction digits) and rounds half up.
    // (Its input has 15-17 digits, so a value within a few ULP of a half second can go either way.)
    if !v.is_finite() {
        return general(v);
    }
    // Before the epoch and past 31 December 9999 Excel shows `#`; in the 1904 system a negative number is
    // the minus sign and the date of its absolute value.
    if date1904 && v < 0.0 {
        let inner = fmt_date(-v, sec, elapsed, date1904, loc);
        return if inner == HASHES {
            inner
        } else {
            format!("-{inner}")
        };
    }
    let last_serial = if date1904 { 2_957_003.0 } else { 2_958_465.0 };
    if v < 0.0 || v.floor() > last_serial {
        return HASHES.into();
    }
    let scale = 10f64.powi(digits as i32);
    let tick_us = 10i128.pow(6 - digits as u32);
    let total = if elapsed == Some('s') {
        // [s] counts from the whole serial.
        ((v * 86_400.0 * scale + 0.5).floor() as i128) * tick_us
    } else {
        let day = v.floor();
        let ticks = ((v - day) * 86_400.0 * scale + 0.5).floor() as i128;
        (day as i128) * DAY_US + ticks * tick_us
    };
    let Some(mut d) = DateTime::from_micros(total, date1904) else {
        return HASHES.into();
    };
    // The Hijri calendar replaces the year, month and day.
    if loc.hijri {
        let serial_1900 = if date1904 { d.serial + 1462 } else { d.serial };
        match hijri::from_serial(serial_1900, loc.uaq) {
            Some((y, m, day)) => {
                d.year = y;
                d.month = m;
                d.day = day;
            }
            _ => return HASHES.into(),
        }
    }
    let dg = |s: String| -> String {
        if loc.digits >= 2 {
            locale::digits(&s, loc.digits)
        } else {
            s
        }
    };

    // "m"/"mm" means minutes right after an hour token or right before a seconds token.
    let tok_idx: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| matches!(t, Tok::Tok(_)))
        .map(|(n, _)| n)
        .collect();
    let tok_lower = |n: Option<&usize>| match n.and_then(|&n| tokens.get(n)) {
        Some(Tok::Tok(t)) => t.to_lowercase(),
        _ => String::new(),
    };
    let mut minute_at = Vec::new();
    for (pos, &n) in tok_idx.iter().enumerate() {
        let t = tok_lower(Some(&n));
        if t == "m" || t == "mm" {
            let prev = tok_lower(pos.checked_sub(1).and_then(|p| tok_idx.get(p)));
            let next = tok_lower(tok_idx.get(pos + 1));
            if prev.starts_with('h') || prev.starts_with('s') || next.starts_with('s') {
                minute_at.push(n);
            }
        }
    }
    let day_secs = d.hour * 3600 + d.minute * 60 + d.second;
    let total_seconds = d.serial as i128 * 86_400 + day_secs as i128;
    let pad2 = |n: i64| format!("{n:02}");
    let mut out = String::new();
    for (n, t) in tokens.iter().enumerate() {
        let t = match t {
            Tok::Lit(s) => {
                out.push_str(s);
                continue;
            }
            Tok::Tok(t) => t,
        };
        let tl = t.to_lowercase();
        match tl.as_str() {
            "yyyy" => out.push_str(&dg(format!("{:04}", d.year))),
            "yy" => out.push_str(&dg(pad2(d.year.rem_euclid(100)))),
            "mmmmm" => out.push_str(&month_text(loc, d.month, 1)),
            "mmmm" => out.push_str(&month_text(loc, d.month, 4)),
            "mmm" => out.push_str(&month_text(loc, d.month, 3)),
            "mm" | "m" => {
                let val = if minute_at.contains(&n) {
                    if elapsed == Some('m') {
                        i64::try_from(total_seconds.div_euclid(60)).unwrap_or(0)
                    } else {
                        d.minute
                    }
                } else {
                    d.month
                };
                out.push_str(&dg(if tl == "mm" {
                    pad2(val)
                } else {
                    val.to_string()
                }));
            }
            "dddd" => out.push_str(&day_text(loc, d.weekday, 4)),
            "ddd" => out.push_str(&day_text(loc, d.weekday, 3)),
            "dd" => out.push_str(&dg(pad2(d.day))),
            "d" => out.push_str(&dg(d.day.to_string())),
            "hh" | "h" => {
                let mut hour = if elapsed == Some('h') {
                    i64::try_from(total_seconds.div_euclid(3600)).unwrap_or(0)
                } else {
                    d.hour
                };
                if ampm && elapsed != Some('h') {
                    hour %= 12;
                    if hour == 0 {
                        hour = 12;
                    }
                }
                out.push_str(&dg(if tl == "hh" {
                    pad2(hour)
                } else {
                    hour.to_string()
                }));
            }
            "ss" | "s" => {
                let val = if elapsed == Some('s') {
                    i64::try_from(total_seconds).unwrap_or(0)
                } else {
                    d.second
                };
                out.push_str(&dg(if tl == "ss" {
                    pad2(val)
                } else {
                    val.to_string()
                }));
            }
            "am/pm" | "a/p" => {
                let pm = d.hour >= 12;
                if loc.ampm_arabic {
                    out.push_str(if pm {
                        locale::ARABIC_PM
                    } else {
                        locale::ARABIC_AM
                    });
                } else if tl == "am/pm" {
                    out.push_str(if pm { "PM" } else { "AM" });
                } else {
                    // `a/p` keeps the case the format spells for each half of the day.
                    out.extend(t.chars().nth(if pm { 2 } else { 0 }));
                }
            }
            _ if tl.starts_with('.') => {
                let micro = format!("{:06}", d.micro);
                out.push('.');
                out.push_str(&dg(micro
                    .get(..(tl.len() - 1).min(6))
                    .unwrap_or(&micro)
                    .to_string()));
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_matches_excel() {
        assert_eq!(general(1234.5), "1234.5");
        assert_eq!(general(0.1 + 0.2), "0.3");
        assert_eq!(general(1.0 / 3.0), "0.333333333");
        assert_eq!(general(12345678901.0), "12345678901");
        assert_eq!(general(123456789012.0), "1.23457E+11");
        assert_eq!(general(1.23456789e-5), "1.23457E-05");
        assert_eq!(general(-0.0), "0");
    }

    #[test]
    fn number_formats() {
        assert_eq!(
            format_number(1234567.891, "#,##0.00", false),
            "1,234,567.89"
        );
        assert_eq!(format_number(0.153, "0%", false), "15%");
        assert_eq!(
            format_number(-1234.5, "#,##0.00;(#,##0.00)", false),
            "(1,234.50)"
        );
        assert_eq!(format_number(1234.5, "\"$\"#,##0.00", false), "$1,234.50");
        assert_eq!(format_number(12345.0, "0.00E+00", false), "1.23E+04");
    }

    #[test]
    fn fixed_rounds_like_excel() {
        // Values checked in Excel: ties round away from zero, 2.675 is 2.68 (not the binary 2.67499...).
        assert_eq!(fixed(2.675, 2), "2.68");
        assert_eq!(fixed(1.005, 2), "1.01");
        assert_eq!(fixed(0.125, 2), "0.13");
        assert_eq!(fixed(2.5, 0), "3");
        assert_eq!(fixed(1234.5, 0), "1235");
        assert_eq!(fixed(0.5, 0), "1");
        assert_eq!(fixed(0.045, 2), "0.05");
        assert_eq!(fixed(0.1 + 0.2, 2), "0.30");
        assert_eq!(fixed(123456789.125, 2), "123456789.13");
        // Every `0`, `0.0`, `0.00` and `0.000` row of the Excel for Mac tables, including the 16th-digit ties
        // (1234567890123455 is 1234567890123450 in Excel).
        let tables = [
            include_str!("../tests/fixtures/numfmt_excel_numbers.tsv"),
            include_str!("../tests/fixtures/numfmt_excel_more.tsv"),
            include_str!("../tests/fixtures/numfmt_excel.tsv"),
        ];
        let mut checked = 0;
        for line in tables.iter().flat_map(|t| t.lines()) {
            let mut parts = line.splitn(3, '\t');
            let (Some(v), Some(code), Some(text)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let decimals = match code {
                "0" => 0,
                "0.0" => 1,
                "0.00" => 2,
                "0.000" => 3,
                _ => continue,
            };
            let Ok(v) = v.parse::<f64>() else { continue };
            if v < 0.0 {
                continue;
            }
            assert_eq!(fixed(v, decimals), text, "{v:?} with {decimals} decimals");
            checked += 1;
        }
        assert!(checked > 400, "{checked} rows");
    }

    /// Format codes that would make a naive implementation allocate or format without limit.
    #[test]
    fn hostile_codes_neither_panic_nor_grow() {
        let zeros = "0".repeat(65_536);
        let codes = [
            zeros.clone(),
            format!("0.{zeros}"),
            format!("{zeros}.{zeros}"),
            format!("#,##0.{zeros}E+{zeros}"),
            format!("0.0E+{zeros}"),
            format!("{}/{}", "?".repeat(65_536), "?".repeat(65_536)),
            format!("# {}/{}", "?".repeat(65_536), "0".repeat(65_536)),
            format!("# ?/{}", "9".repeat(65_536)),
            format!("{zeros},{zeros}"),
            format!("[>1]{zeros};[<0]{zeros};{zeros}"),
            "0.".to_string() + &"0".repeat(300),
            "0".repeat(300) + "E+" + &"0".repeat(300),
        ];
        let values = [0.0, 1.0, -1.0, 0.5, 123456.789, 1e300, -1e-300, 1e15];
        for code in &codes {
            // Through the public entry point (long codes read as General)...
            for v in values {
                let out = format_number(v, code, false);
                assert!(out.len() < 4096);
            }
            // ... and through the planner itself, which clamps on its own.
            let secs = plan(code);
            for v in values {
                let out = apply_plans(&secs, v, false);
                assert!(out.len() < 20_000, "{} chars for {v}", out.len());
            }
        }
        // A 255-character code is read as it is written.
        let long = format!("0.{}", "0".repeat(253));
        assert_eq!(format_number(0.5, &long, false).len(), 255);
    }

    #[test]
    fn extremes() {
        // The largest numbers: no `0` or `inf` from a rounding overflow; a percent that overflows is `#`.
        assert_eq!(general(f64::MAX), "1.7977E+308");
        assert_eq!(general(-f64::MAX), "-1.7977E+308");
        assert_eq!(format_number(f64::MAX, "0.0E+00", false), "1.8E+308");
        assert_eq!(format_number(1e308, "0%", false), "####");
        assert_eq!(format_number(-1e308, "0.0%", false), "####");
        assert_eq!(format_number(1e300, "0.0E+00", false), "1.0E+300");
        // Excel refuses a fixed denominator of more than five digits: General.
        assert_eq!(format_number(0.5, "# ?/100000", false), "0.5");
        assert_eq!(format_number(0.5, "# ?/10000", false), " 5000/10000");
    }

    #[test]
    fn dates() {
        assert_eq!(format_number(46082.0, "dd/mm/yyyy", false), "01/03/2026");
        assert_eq!(
            format_number(46082.5, "yyyy-mm-dd hh:mm", false),
            "2026-03-01 12:00"
        );
        assert_eq!(format_number(1.5, "[h]:mm:ss", false), "36:00:00");
        assert_eq!(
            format_number(46082.0, "dddd, mmmm d", false),
            "Sunday, March 1"
        );
    }

    /// One example per gap, each string as Microsoft Excel shows it.
    #[test]
    fn excel_examples() {
        let f = |v: f64, code: &str| format_number(v, code, false);
        // fractions
        assert_eq!(f(3.75, "# ?/4"), "3 3/4");
        assert_eq!(f(0.3333333, "# ??/??"), "  1/3 ");
        assert_eq!(f(3.75, "?/?"), "15/4");
        assert_eq!(f(5.5286, "# ?/?"), "5 1/2");
        // Arabic locales
        assert_eq!(f(46082.0, "[$-401]dddd mmmm"), "الأحد مارس");
        assert_eq!(f(46082.0, "[$-ar-SA]dddd mmmm"), "الأحد مارس");
        assert_eq!(f(46082.75, "[$-401]h:mm AM/PM"), "6:00 م");
        // Hijri
        assert_eq!(f(46082.0, "B2dd/mm/yyyy"), "13/09/1447");
        assert_eq!(f(46082.0, "[$-1060401]dd/mm/yyyy"), "13/09/1447");
        assert_eq!(f(46082.0, "[$-1060401]dddd d mmmm"), "الأحد 13 رمضان");
        assert_eq!(f(46082.0, "[$-409]B2dd mmmm"), "01 March");
        // digits
        assert_eq!(f(46082.0, "[$-2000401]dd/mm/yyyy"), "٠١/٠٣/٢٠٢٦");
        assert_eq!(f(1234.5, "[$-2000401]#,##0.00"), "١,٢٣٤.٥٠");
        // padding
        assert_eq!(f(1234.5, "#,##0.00_)"), "1,234.50 ");
        // 1900-02-29
        assert_eq!(f(60.0, "dd/mm/yyyy"), "29/02/1900");
        assert_eq!(f(59.0, "dd/mm/yyyy"), "28/02/1900");
        assert_eq!(f(61.0, "dd/mm/yyyy dddd"), "01/03/1900 Thursday");
        // fractional seconds
        assert_eq!(f(46082.5, "hh:mm:ss.000"), "12:00:00.000");
        assert_eq!(f(46082.99999999537, "hh:mm:ss.00"), "00:00:00.00");
        // tiny numbers
        assert_eq!(f(1e-320, "General"), "0");
        assert_eq!(general(1e-320), "0");
    }
}
