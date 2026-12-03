//! The template language: what stands between `{{` and `}}`.
//!
//! ```text
//! {{name}}  {{customer.address.city}}  {{items.0.name}}  {{.}}  {{$.company}}   a value
//! {{@index}} {{@number}} {{@first}} {{@last}} {{@count}} {{@today}}              loop and built-in values
//! {{amount | number:"#,##0.00" | digits:"arabic"}}                                formatters
//! {{#items}} ... {{/items}}                                                       repeat
//! {{?paid}} ... {{else}} ... {{/paid}}   {{^paid}} ... {{/paid}}                   if / if not
//! {{?total > 1000}}  {{?status == "open"}}                                         one comparison
//! {{%logo | width:"4cm"}}                                                         a picture (Word)
//! {{! a comment }}      \{{ a literal pair of braces
//! ```

use serde_json::Value;

/// One step of a path.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PSeg {
    Key(String),
    Index(usize),
}

/// Built-in values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Special {
    Index,
    Number,
    First,
    Last,
    Count,
    Today,
}

/// Where a path starts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Base {
    /// The innermost loop item that has the first key, then the outer ones, then the data.
    Scope,
    /// `.`: the current loop item (the data outside loops).
    Current,
    /// `$`: the data.
    Root,
    Special(Special),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path {
    pub base: Base,
    pub segs: Vec<PSeg>,
    /// As written, for messages and for matching `{{/name}}`.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Number,
    Date,
    Hijri,
    Digits,
    Upper,
    Lower,
    Trim,
    Default,
    Join,
    YesNo,
    Count,
    Width,
    Height,
    Alt,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Filter {
    pub kind: FilterKind,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Expr {
    pub path: Path,
    pub filters: Vec<Filter>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cmp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Lit {
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cond {
    pub path: Path,
    pub test: Option<(Cmp, Lit)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tag {
    Var(Expr),
    Image(Expr),
    OpenLoop(Path),
    OpenIf(Cond),
    OpenNot(Cond),
    Else,
    Close(Option<String>),
    Comment,
}

impl Tag {
    /// The name a closing tag must repeat, for an opening tag.
    pub fn block_name(&self) -> Option<&str> {
        match self {
            Tag::OpenLoop(p) => Some(&p.text),
            Tag::OpenIf(c) | Tag::OpenNot(c) => Some(&c.path.text),
            _ => None,
        }
    }
}

/// The names of the formatters, for the error message.
const FILTERS: &str =
    "number, date, hijri, digits, upper, lower, trim, default, join, yesno, count, width, height, alt";

fn filter_kind(name: &str) -> Option<FilterKind> {
    Some(match name {
        "number" => FilterKind::Number,
        "date" => FilterKind::Date,
        "hijri" => FilterKind::Hijri,
        "digits" => FilterKind::Digits,
        "upper" => FilterKind::Upper,
        "lower" => FilterKind::Lower,
        "trim" => FilterKind::Trim,
        "default" => FilterKind::Default,
        "join" => FilterKind::Join,
        "yesno" => FilterKind::YesNo,
        "count" => FilterKind::Count,
        "width" => FilterKind::Width,
        "height" => FilterKind::Height,
        "alt" => FilterKind::Alt,
        _ => return None,
    })
}

/// A quote character and the family it closes with: straight and curly (Word turns `"` into curly quotes
/// while someone types).
fn quote_family(c: char) -> Option<u8> {
    match c {
        '"' | '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => Some(1),
        '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => Some(2),
        _ => None,
    }
}

/// Split on `sep` outside quotes.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut open: Option<u8> = None;
    for (i, c) in s.char_indices() {
        match (open, quote_family(c)) {
            (None, Some(f)) => open = Some(f),
            (Some(o), Some(f)) if o == f => open = None,
            (None, None) if c == sep => {
                out.push(s.get(start..i).unwrap_or(""));
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(s.get(start..).unwrap_or(""));
    out
}

/// A quoted string without its quotes, or the text as it is.
fn unquote(s: &str) -> String {
    let s = s.trim();
    let mut it = s.chars();
    if let (Some(f), Some(l)) = (it.next(), it.next_back()) {
        if let (Some(a), Some(b)) = (quote_family(f), quote_family(l)) {
            if a == b {
                return it.collect();
            }
        }
    }
    s.to_string()
}

fn is_name_char(c: char) -> bool {
    !(c.is_whitespace()
        || matches!(
            c,
            '|' | ':' | '{' | '}' | '(' | ')' | '=' | '<' | '>' | '!' | ',' | ';'
        )
        || quote_family(c).is_some())
}

pub(crate) fn parse_path(s: &str) -> Result<Path, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("a name is missing".into());
    }
    if let Some(bad) = s.chars().find(|c| !is_name_char(*c) && *c != '.') {
        return Err(if bad.is_whitespace() {
            format!("\"{s}\": a name can't contain spaces (use customer_name, or customer.name for a field)")
        } else {
            format!("\"{s}\": a name can't contain `{bad}`")
        });
    }
    let text = s.to_string();
    if s == "." {
        return Ok(Path {
            base: Base::Current,
            segs: Vec::new(),
            text,
        });
    }
    let (base, rest) = if let Some(sp) = s.strip_prefix('@') {
        let (name, rest) = sp.split_once('.').unwrap_or((sp, ""));
        let k = match name {
            "index" => Special::Index,
            "number" => Special::Number,
            "first" => Special::First,
            "last" => Special::Last,
            "count" => Special::Count,
            "today" => Special::Today,
            _ => {
                return Err(format!(
                    "\"@{name}\" is not built in (use @index, @number, @first, @last, @count or @today)"
                ))
            }
        };
        (Base::Special(k), rest)
    } else if s == "$" {
        (Base::Root, "")
    } else if let Some(r) = s.strip_prefix("$.") {
        (Base::Root, r)
    } else if let Some(r) = s.strip_prefix("..") {
        // `../name` is not supported; say so rather than guess.
        let _ = r;
        return Err(format!(
            "\"{s}\": parent paths are not supported; a name is looked up in the loop item, then in the outer loops, then in the data (`$.name` is always the data)"
        ));
    } else if let Some(r) = s.strip_prefix("./") {
        (Base::Current, r)
    } else if let Some(r) = s.strip_prefix(".") {
        (Base::Current, r)
    } else {
        (Base::Scope, s)
    };
    let mut segs = Vec::new();
    if !rest.is_empty() {
        for part in rest.split('.') {
            if part.is_empty() {
                return Err(format!("\"{s}\": empty name between dots"));
            }
            segs.push(match part.parse::<usize>() {
                Ok(i) if part.len() < 10 => PSeg::Index(i),
                _ => PSeg::Key(part.to_string()),
            });
        }
    }
    Ok(Path { base, segs, text })
}

fn parse_expr(s: &str) -> Result<Expr, String> {
    let parts = split_top(s, '|');
    let mut it = parts.into_iter();
    let path = parse_path(it.next().unwrap_or(""))?;
    let mut filters = Vec::new();
    for f in it {
        let items = split_top(f, ':');
        let mut items = items.into_iter();
        let name = items.next().unwrap_or("").trim();
        let Some(kind) = filter_kind(name) else {
            return Err(format!("unknown formatter \"{name}\" (known: {FILTERS})"));
        };
        let args: Vec<String> = items.map(unquote).collect();
        let (min, max) = match kind {
            FilterKind::Number => (1, 2),
            FilterKind::Date => (1, 2),
            FilterKind::Hijri => (1, 3),
            FilterKind::Digits => (1, 1),
            FilterKind::Default
            | FilterKind::Join
            | FilterKind::Width
            | FilterKind::Height
            | FilterKind::Alt => (1, 1),
            FilterKind::YesNo => (2, 2),
            FilterKind::Upper | FilterKind::Lower | FilterKind::Trim | FilterKind::Count => (0, 0),
        };
        if args.len() < min || args.len() > max {
            return Err(format!(
                "formatter \"{name}\" takes {} argument{}, not {}",
                if min == max {
                    min.to_string()
                } else {
                    format!("{min} to {max}")
                },
                if max == 1 { "" } else { "s" },
                args.len()
            ));
        }
        filters.push(Filter { kind, args });
    }
    Ok(Expr { path, filters })
}

fn parse_lit(s: &str) -> Lit {
    let t = s.trim();
    if t.chars().next().is_some_and(|c| quote_family(c).is_some()) {
        return Lit::Str(unquote(t));
    }
    match t {
        "true" => Lit::Bool(true),
        "false" => Lit::Bool(false),
        "null" => Lit::Null,
        _ => t
            .parse::<f64>()
            .map_or_else(|_| Lit::Str(t.to_string()), Lit::Num),
    }
}

fn parse_cond(s: &str) -> Result<Cond, String> {
    let mut open: Option<u8> = None;
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut i = 0;
    while let Some(&(pos, c)) = chars.get(i) {
        match (open, quote_family(c)) {
            (None, Some(f)) => open = Some(f),
            (Some(o), Some(f)) if o == f => open = None,
            (None, None) => {
                let next = chars.get(i + 1).map(|x| x.1);
                let found = match (c, next) {
                    ('=', Some('=')) => Some((Cmp::Eq, 2)),
                    ('!', Some('=')) => Some((Cmp::Ne, 2)),
                    ('>', Some('=')) => Some((Cmp::Ge, 2)),
                    ('<', Some('=')) => Some((Cmp::Le, 2)),
                    ('>', _) => Some((Cmp::Gt, 1)),
                    ('<', _) => Some((Cmp::Lt, 1)),
                    ('=', _) => Some((Cmp::Eq, 1)),
                    _ => None,
                };
                if let Some((cmp, n)) = found {
                    let left = s.get(..pos).unwrap_or("");
                    let right_start = pos + n;
                    let right = s.get(right_start..).unwrap_or("");
                    if right.trim().is_empty() {
                        return Err("a comparison needs a value on its right".into());
                    }
                    return Ok(Cond {
                        path: parse_path(left)?,
                        test: Some((cmp, parse_lit(right))),
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
    Ok(Cond {
        path: parse_path(s)?,
        test: None,
    })
}

/// Parse the text between `{{` and `}}`.
pub(crate) fn parse_tag(inner: &str) -> Result<Tag, String> {
    let s = inner.trim();
    let mut chars = s.chars();
    let first = chars.next();
    let rest = chars.as_str();
    Ok(match first {
        None => return Err("an empty tag `{{}}`".into()),
        Some('!') => Tag::Comment,
        Some('#') => Tag::OpenLoop(parse_path(rest)?),
        Some('?') => Tag::OpenIf(parse_cond(rest)?),
        Some('^') => Tag::OpenNot(parse_cond(rest)?),
        Some('/') => {
            let r = rest.trim();
            Tag::Close(if r.is_empty() {
                None
            } else {
                Some(parse_path(r)?.text)
            })
        }
        Some('%') => Tag::Image(parse_expr(rest)?),
        Some(_) if s == "else" || s == ":else" => Tag::Else,
        Some(_) => Tag::Var(parse_expr(s)?),
    })
}

/// A piece of text: literal or a tag, with the byte offsets of the tag in the text.
#[derive(Debug, PartialEq)]
pub(crate) enum Piece<'a> {
    Lit(&'a str),
    /// The text between the braces, and the whole tag as written.
    Tag {
        inner: &'a str,
        whole: &'a str,
    },
}

/// Split plain text into literal and tags. `\{{` is a literal `{{` (the backslash is dropped).
pub(crate) fn split_text(text: &str) -> Result<Vec<Piece<'_>>, String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut lit_start = 0;
    let mut i = 0;
    while i + 1 < b.len() {
        if b.get(i) == Some(&b'{') && b.get(i + 1) == Some(&b'{') {
            if i > 0 && b.get(i - 1) == Some(&b'\\') {
                // `\{{`: keep `{{`, drop the backslash.
                out.push(Piece::Lit(text.get(lit_start..i - 1).unwrap_or("")));
                out.push(Piece::Lit("{{"));
                i += 2;
                lit_start = i;
                continue;
            }
            let Some(rel) = text.get(i + 2..).and_then(|t| t.find("}}")) else {
                return Err(format!(
                    "`{{{{` without a closing `}}}}` near \"{}\"",
                    snippet(text.get(i..).unwrap_or(""))
                ));
            };
            let end = i + 2 + rel;
            let inner = text.get(i + 2..end).unwrap_or("");
            if inner.contains("{{") {
                return Err(format!(
                    "a tag inside a tag near \"{}\"",
                    snippet(text.get(i..).unwrap_or(""))
                ));
            }
            if i > lit_start {
                out.push(Piece::Lit(text.get(lit_start..i).unwrap_or("")));
            }
            out.push(Piece::Tag {
                inner,
                whole: text.get(i..end + 2).unwrap_or(""),
            });
            i = end + 2;
            lit_start = i;
        } else {
            i += 1;
        }
    }
    if lit_start < b.len() {
        out.push(Piece::Lit(text.get(lit_start..).unwrap_or("")));
    }
    Ok(out)
}

/// The first characters of `s` for a message.
pub(crate) fn snippet(s: &str) -> String {
    let t: String = s.chars().take(40).collect();
    let t = t.replace(['\n', '\r', '\t'], " ");
    if s.chars().count() > 40 {
        format!("{t}...")
    } else {
        t
    }
}

/// Whether a JSON value counts as true in `{{?x}}`.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn variables_and_formatters() {
        let Tag::Var(e) = parse_tag(" amount | number:\"#,##0.00\" | digits:“arabic” ").unwrap()
        else {
            panic!()
        };
        assert_eq!(e.path.text, "amount");
        assert_eq!(e.filters.len(), 2);
        assert_eq!(e.filters[0].args, ["#,##0.00"]);
        assert_eq!(e.filters[1].args, ["arabic"]);
        let Tag::Var(e) = parse_tag("date | date:\"HH:mm\"").unwrap() else {
            panic!()
        };
        assert_eq!(e.filters[0].args, ["HH:mm"]);
        assert!(parse_tag("x | nope")
            .unwrap_err()
            .contains("unknown formatter"));
        assert!(parse_tag("a b").unwrap_err().contains("spaces"));
        assert!(parse_tag("اسم.أول").is_ok());
    }

    #[test]
    fn blocks_and_conditions() {
        assert!(matches!(parse_tag("#items").unwrap(), Tag::OpenLoop(_)));
        assert!(matches!(parse_tag("/items").unwrap(), Tag::Close(Some(n)) if n == "items"));
        assert!(matches!(parse_tag("/").unwrap(), Tag::Close(None)));
        assert!(matches!(parse_tag("else").unwrap(), Tag::Else));
        let Tag::OpenIf(c) = parse_tag("?total >= 1000").unwrap() else {
            panic!()
        };
        assert_eq!(c.test, Some((Cmp::Ge, Lit::Num(1000.0))));
        let Tag::OpenIf(c) = parse_tag("?status == “open”").unwrap() else {
            panic!()
        };
        assert_eq!(c.test, Some((Cmp::Eq, Lit::Str("open".into()))));
        assert!(matches!(parse_tag("^paid").unwrap(), Tag::OpenNot(_)));
        assert!(matches!(parse_tag("! hello").unwrap(), Tag::Comment));
    }

    #[test]
    fn splitting_text() {
        let p = split_text("Dear {{name}}, \\{{x}} {{ #a }}").unwrap();
        assert_eq!(p.len(), 6);
        assert!(split_text("oops {{name").is_err());
        assert!(split_text("{{a {{b}} }}").is_err());
    }
}
