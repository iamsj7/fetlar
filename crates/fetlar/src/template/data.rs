//! Looking values up in the data, and the formatters.

use super::syntax::{truthy, Base, Cmp, Cond, Expr, Filter, FilterKind, Lit, PSeg, Path, Special};
use crate::numfmt::format_number;
use crate::write::DateTime;
use serde_json::Value;
use std::borrow::Cow;

/// One loop level: the item being repeated.
pub(crate) struct Frame<'v> {
    pub item: &'v Value,
    pub index: usize,
    pub len: usize,
}

pub(crate) struct Scope<'v> {
    pub root: &'v Value,
    pub frames: Vec<Frame<'v>>,
    /// ISO text of `@today`.
    pub today: Option<String>,
}

/// The result of a lookup.
pub(crate) enum Found<'v> {
    Ref(&'v Value),
    Own(Value),
    Missing,
}

/// A number as text the way Excel shows it in General: at most 15 significant digits (so 0.1 + 0.2 is 0.3),
/// no trailing zeros, scientific for very large and very small values. Whole numbers keep every digit.
pub(crate) fn num_text(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let Some(f) = n.as_f64().filter(|f| f.is_finite()) else {
        return n.to_string();
    };
    if f == 0.0 {
        return "0".into();
    }
    let e = format!("{:.14e}", f.abs());
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if f < 0.0 { "-" } else { "" };
    let body = if (-5..15).contains(&exp) {
        if exp >= 0 {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                format!("{digits}{}", "0".repeat(int_len - digits.len()))
            } else {
                format!(
                    "{}.{}",
                    digits.get(..int_len).unwrap_or(""),
                    digits.get(int_len..).unwrap_or("")
                )
            }
        } else {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let (h, t) = digits.split_at(1);
        let m = if t.is_empty() {
            h.to_string()
        } else {
            format!("{h}.{t}")
        };
        format!("{m}E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    format!("{sign}{body}")
}

impl<'v> Scope<'v> {
    pub fn new(root: &'v Value, today: Option<String>) -> Self {
        Scope {
            root,
            frames: Vec::new(),
            today,
        }
    }

    fn descend(mut v: &'v Value, segs: &[PSeg]) -> Found<'v> {
        for s in segs {
            let next = match (s, v) {
                (PSeg::Key(k), Value::Object(o)) => o.get(k),
                (PSeg::Index(i), Value::Array(a)) => a.get(*i),
                (PSeg::Index(i), Value::Object(o)) => o.get(&i.to_string()),
                _ => None,
            };
            match next {
                Some(n) => v = n,
                None => return Found::Missing,
            }
        }
        Found::Ref(v)
    }

    pub fn lookup(&self, p: &Path) -> Found<'v> {
        match &p.base {
            Base::Current => match self.frames.last() {
                Some(f) => Self::descend(f.item, &p.segs),
                None => Self::descend(self.root, &p.segs),
            },
            Base::Root => Self::descend(self.root, &p.segs),
            Base::Special(k) => {
                let top = self.frames.last();
                match (k, top) {
                    (Special::Index, Some(f)) => Found::Own(Value::from(f.index)),
                    (Special::Number, Some(f)) => Found::Own(Value::from(f.index + 1)),
                    (Special::First, Some(f)) => Found::Own(Value::Bool(f.index == 0)),
                    (Special::Last, Some(f)) => Found::Own(Value::Bool(f.index + 1 == f.len)),
                    (Special::Count, Some(f)) => Found::Own(Value::from(f.len)),
                    (Special::Today, _) => match &self.today {
                        Some(t) => Found::Own(Value::String(t.clone())),
                        None => Found::Missing,
                    },
                    _ => Found::Missing,
                }
            }
            Base::Scope => {
                let Some(PSeg::Key(first)) = p.segs.first() else {
                    return Found::Missing;
                };
                let rest = p.segs.get(1..).unwrap_or(&[]);
                for f in self.frames.iter().rev() {
                    if let Some(v) = f.item.as_object().and_then(|o| o.get(first)) {
                        return Self::descend(v, rest);
                    }
                }
                match self.root.as_object().and_then(|o| o.get(first)) {
                    Some(v) => Self::descend(v, rest),
                    None => Found::Missing,
                }
            }
        }
    }
}

/// The text of a scalar, or why it has none.
pub(crate) fn text_of(v: &Value) -> Result<Cow<'_, str>, &'static str> {
    match v {
        Value::String(s) => Ok(Cow::Borrowed(s)),
        Value::Null => Ok(Cow::Borrowed("")),
        Value::Bool(true) => Ok(Cow::Borrowed("true")),
        Value::Bool(false) => Ok(Cow::Borrowed("false")),
        Value::Number(n) => Ok(Cow::Owned(num_text(n))),
        Value::Array(_) => Err("is a list (use {{#...}} to repeat it, or the join formatter)"),
        Value::Object(_) => Err("is an object (use one of its fields, like name.field)"),
    }
}

fn num_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t = s.trim().replace(',', "");
            let t = to_ascii_digits(&t);
            t.parse::<f64>().ok().filter(|f| f.is_finite())
        }
        _ => None,
    }
}

fn lit_eq(v: &Value, l: &Lit) -> bool {
    match (v, l) {
        (Value::Null, Lit::Null) => true,
        (Value::Bool(a), Lit::Bool(b)) => a == b,
        (Value::Number(n), Lit::Num(x)) => n.as_f64() == Some(*x),
        (Value::String(s), Lit::Str(t)) => s == t,
        (Value::String(s), Lit::Num(x)) => s.trim().parse::<f64>().ok() == Some(*x),
        (Value::Number(n), Lit::Str(t)) => num_text(n) == *t,
        (Value::Bool(b), Lit::Str(t)) => (if *b { "true" } else { "false" }) == t,
        _ => false,
    }
}

/// Whether `{{?...}}` holds. `None` when the name has no value at all.
pub(crate) fn eval_cond(scope: &Scope, c: &Cond) -> Option<bool> {
    let found = scope.lookup(&c.path);
    let v: &Value = match &found {
        Found::Ref(v) => v,
        Found::Own(v) => v,
        Found::Missing => return None,
    };
    Some(match &c.test {
        None => truthy(v),
        Some((Cmp::Eq, l)) => lit_eq(v, l),
        Some((Cmp::Ne, l)) => !lit_eq(v, l),
        Some((op, l)) => {
            let ord = match l {
                Lit::Num(x) => num_of(v).and_then(|a| a.partial_cmp(x)),
                Lit::Str(s) => match (num_of(v), s.trim().parse::<f64>().ok()) {
                    (Some(a), Some(b)) => a.partial_cmp(&b),
                    _ => text_of(v).ok().map(|t| t.as_ref().cmp(s.as_str())),
                },
                _ => None,
            };
            match ord {
                Some(o) => match op {
                    Cmp::Gt => o.is_gt(),
                    Cmp::Ge => o.is_ge(),
                    Cmp::Lt => o.is_lt(),
                    _ => o.is_le(),
                },
                None => false,
            }
        }
    })
}

/// Whether the text has a right-to-left letter (Hebrew, Arabic, Syriac, Thaana and their presentation forms).
pub(crate) fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
    })
}

fn zero_of(c: char) -> Option<u32> {
    match c as u32 {
        0x0660..=0x0669 => Some(0x0660),
        0x06F0..=0x06F9 => Some(0x06F0),
        _ => None,
    }
}

/// Arabic-Indic and Persian digits as ASCII digits.
pub(crate) fn to_ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match zero_of(c) {
            Some(z) => char::from_u32(b'0' as u32 + (c as u32 - z)).unwrap_or(c),
            None => c,
        })
        .collect()
}

fn digits_to(s: &str, zero: u32) -> String {
    to_ascii_digits(s)
        .chars()
        .map(|c| match c.to_digit(10) {
            Some(d) if c.is_ascii_digit() => char::from_u32(zero + d).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn serial_of(v: &Value) -> Result<f64, String> {
    match v {
        Value::Number(n) => n
            .as_f64()
            .filter(|f| *f > 0.0 && *f < 2_958_466.0)
            .ok_or_else(|| format!("{n} is not a date serial number")),
        Value::String(s) => {
            let t = to_ascii_digits(s.trim());
            let dt = DateTime::parse(&t).map_err(|_| {
                format!("\"{s}\" is not a date (write YYYY-MM-DD, or YYYY-MM-DDTHH:MM:SS)")
            })?;
            dt.to_serial(false).map_err(|e| e.to_string())
        }
        _ => Err("is not a date (write YYYY-MM-DD)".into()),
    }
}

fn lang_prefix(lang: Option<&str>, hijri: bool) -> Result<&'static str, String> {
    Ok(
        match (lang.unwrap_or("").to_ascii_lowercase().as_str(), hijri) {
            ("" | "en", false) => "",
            ("ar", false) => "[$-401]",
            ("" | "ar", true) => "[$-170401]",
            ("en", true) => "[$-170409]",
            (other, _) => return Err(format!("language \"{other}\" is not known (use ar or en)")),
        },
    )
}

/// Apply the formatters of `{{x | ...}}`. The result is text unless there are none.
pub(crate) fn apply_filters<'v>(
    v: Cow<'v, Value>,
    filters: &[Filter],
) -> Result<Cow<'v, Value>, String> {
    let mut cur = v;
    for f in filters {
        let arg = |i: usize| f.args.get(i).map(String::as_str);
        let new: Value = match f.kind {
            FilterKind::Width | FilterKind::Height | FilterKind::Alt => continue,
            FilterKind::Number => {
                if cur.is_null() {
                    Value::String(String::new())
                } else {
                    let n = num_of(&cur).ok_or_else(|| {
                        format!(
                            "number: \"{}\" is not a number",
                            text_of(&cur).unwrap_or_default()
                        )
                    })?;
                    let code = arg(0).unwrap_or("General");
                    Value::String(format_number(n, code, false))
                }
            }
            FilterKind::Date | FilterKind::Hijri => {
                if cur.is_null() || cur.as_str() == Some("") {
                    Value::String(String::new())
                } else {
                    let hijri = f.kind == FilterKind::Hijri;
                    let name = if hijri { "hijri" } else { "date" };
                    let serial = serial_of(&cur).map_err(|e| format!("{name}: {e}"))?;
                    let pre = lang_prefix(arg(1), hijri).map_err(|e| format!("{name}: {e}"))?;
                    let code = format!("{pre}{}", arg(0).unwrap_or("yyyy-mm-dd"));
                    Value::String(format_number(serial, &code, false))
                }
            }
            FilterKind::Digits => {
                let t = text_of(&cur).map_err(|e| format!("digits: the value {e}"))?;
                let s = match arg(0).unwrap_or("").to_ascii_lowercase().as_str() {
                    "arabic" | "ar" | "indic" | "arabic-indic" | "eastern" => digits_to(&t, 0x0660),
                    "persian" | "farsi" | "fa" | "extended" | "urdu" => digits_to(&t, 0x06F0),
                    "latin" | "ascii" | "western" | "en" => to_ascii_digits(&t),
                    other => {
                        return Err(format!(
                            "digits: \"{other}\" is not known (use arabic, persian or latin)"
                        ))
                    }
                };
                Value::String(s)
            }
            FilterKind::Upper => Value::String(
                text_of(&cur)
                    .map_err(|e| format!("upper: the value {e}"))?
                    .to_uppercase(),
            ),
            FilterKind::Lower => Value::String(
                text_of(&cur)
                    .map_err(|e| format!("lower: the value {e}"))?
                    .to_lowercase(),
            ),
            FilterKind::Trim => Value::String(
                text_of(&cur)
                    .map_err(|e| format!("trim: the value {e}"))?
                    .trim()
                    .to_string(),
            ),
            FilterKind::Default => {
                if cur.is_null() || cur.as_str() == Some("") {
                    Value::String(arg(0).unwrap_or("").to_string())
                } else {
                    continue;
                }
            }
            FilterKind::Join => match &*cur {
                Value::Array(a) => {
                    let mut parts = Vec::with_capacity(a.len());
                    for x in a {
                        parts.push(
                            text_of(x)
                                .map_err(|e| format!("join: an item {e}"))?
                                .into_owned(),
                        );
                    }
                    Value::String(parts.join(arg(0).unwrap_or(", ")))
                }
                _ => return Err("join: the value is not a list".into()),
            },
            FilterKind::YesNo => {
                let yes = truthy(&cur);
                Value::String(arg(if yes { 0 } else { 1 }).unwrap_or("").to_string())
            }
            FilterKind::Count => match &*cur {
                Value::Array(a) => Value::from(a.len()),
                Value::Object(o) => Value::from(o.len()),
                Value::String(s) => Value::from(s.chars().count()),
                Value::Null => Value::from(0),
                _ => return Err("count: the value is not a list".into()),
            },
        };
        cur = Cow::Owned(new);
    }
    Ok(cur)
}

/// The value of an expression, formatted. `Ok(None)`: the name has no value.
pub(crate) fn eval_expr<'v>(scope: &Scope<'v>, e: &Expr) -> Result<Option<Cow<'v, Value>>, String> {
    let v = match scope.lookup(&e.path) {
        Found::Ref(v) => Cow::Borrowed(v),
        Found::Own(v) => Cow::Owned(v),
        Found::Missing => return Ok(None),
    };
    apply_filters(v, &e.filters).map(Some)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn numbers_show_at_fifteen_digits_like_excel() {
        let t = |v: f64| super::num_text(&serde_json::Number::from_f64(v).unwrap());
        assert_eq!(t(0.1 + 0.2), "0.3");
        assert_eq!(t(1.5), "1.5");
        assert_eq!(t(-1234.5), "-1234.5");
        assert_eq!(t(100.0), "100");
        assert_eq!(t(1.0 / 3.0), "0.333333333333333");
        assert_eq!(t(1e-7), "1E-07");
        assert_eq!(t(1.5e20), "1.5E+20");
        assert_eq!(t(123456789012345.0), "123456789012345");
        assert_eq!(
            super::num_text(&serde_json::Number::from(12345678901234567_i64)),
            "12345678901234567"
        );
    }

    use crate::template::syntax::{parse_tag, Tag};
    use serde_json::json;

    fn run(expr: &str, data: &Value) -> String {
        let Tag::Var(e) = parse_tag(expr).unwrap() else {
            panic!()
        };
        let sc = Scope::new(data, Some("2026-03-01".into()));
        match eval_expr(&sc, &e) {
            Ok(Some(v)) => text_of(&v).unwrap().into_owned(),
            Ok(None) => "<missing>".into(),
            Err(m) => format!("<error {m}>"),
        }
    }

    #[test]
    fn formatters() {
        let d = json!({"a": 1250.5, "d": "2026-03-01", "n": "x", "t": ["a", "b"], "p": true});
        assert_eq!(run("a | number:\"#,##0.00\"", &d), "1,250.50");
        assert_eq!(
            run("a | number:\"#,##0.00\" | digits:\"arabic\"", &d),
            "١,٢٥٠.٥٠"
        );
        assert_eq!(run("d | date:\"dd/mm/yyyy\"", &d), "01/03/2026");
        assert_eq!(run("d | date:\"d mmmm yyyy\":\"ar\"", &d), "1 مارس 2026");
        assert_eq!(run("d | hijri:\"d mmmm yyyy\"", &d), "12 رمضان 1447");
        assert_eq!(run("d | hijri:\"dd/mm/yyyy\":\"en\"", &d), "12/09/1447");
        assert_eq!(run("@today | date:\"yyyy\"", &d), "2026");
        assert_eq!(run("t | join:\" - \"", &d), "a - b");
        assert_eq!(run("p | yesno:\"نعم\":\"لا\"", &d), "نعم");
        assert_eq!(run("missing", &d), "<missing>");
        assert!(run("n | number:\"0\"", &d).contains("not a number"));
        assert_eq!(run("n | upper", &d), "X");
        assert_eq!(run("zip | default:\"-\"", &json!({"zip": null})), "-");
    }

    #[test]
    fn scope_lookup() {
        let d = json!({"company": "ACME", "items": [{"name": "a"}, {"name": "b"}]});
        let mut sc = Scope::new(&d, None);
        let items = d.get("items").unwrap().as_array().unwrap();
        sc.frames.push(Frame {
            item: items.get(1).unwrap(),
            index: 1,
            len: 2,
        });
        let name = crate::template::syntax::parse_path("name").unwrap();
        assert!(matches!(sc.lookup(&name), Found::Ref(v) if v == "b"));
        let co = crate::template::syntax::parse_path("company").unwrap();
        assert!(matches!(sc.lookup(&co), Found::Ref(v) if v == "ACME"));
        let n = crate::template::syntax::parse_path("@number").unwrap();
        assert!(matches!(sc.lookup(&n), Found::Own(v) if v == 2));
    }
}
