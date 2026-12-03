//! Text normalization for LLM and search use (mainly Arabic).
//!
//! - `llm`: NFKC (folds presentation forms and ligatures), no harakat/Quranic marks, no tatweel, no stray bidi
//!   controls, collapsed whitespace. Still correct, readable text.
//! - `search`: `llm` plus letter folding (alef variants, alef maqsura, ta marbuta, hamza seats), Arabic-Indic
//!   digits to ASCII, lowercase. Deliberately "wrong" Arabic: for indexes and matching only, never for display.

use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Normalize {
    #[default]
    None,
    Llm,
    Search,
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0610..=0x061A | 0x064B..=0x0652 | 0x0656..=0x065F | 0x0670 | 0x06D6..=0x06ED)
}

fn is_bidi_control(c: char) -> bool {
    matches!(c as u32, 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0x061C)
}

pub fn text_llm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.nfkc() {
        if is_mark(c) || c == '\u{0640}' || is_bidi_control(c) {
            continue;
        }
        if c != '\n' && c != '\x0c' && crate::util::is_space(c) {
            pending_space = true;
            continue;
        }
        if c == '\n' || c == '\x0c' {
            // Spaces around line and page breaks are dropped.
            pending_space = false;
            while out.ends_with(' ') {
                out.pop();
            }
            out.push(c);
            continue;
        }
        if pending_space && !out.is_empty() && !out.ends_with('\n') && !out.ends_with('\x0c') {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
    }
    out
}

pub fn text_search(s: &str) -> String {
    text_llm(s)
        .chars()
        .filter_map(|c| {
            let o = c as u32;
            Some(match c {
                'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
                'ى' => 'ي',
                'ة' => 'ه',
                'ؤ' => 'و',
                'ئ' => 'ي',
                '٫' => '.',
                '٬' => ',',
                '٪' => '%',
                _ if (0x0660..=0x0669).contains(&o) => {
                    char::from_u32(o - 0x0660 + '0' as u32).unwrap_or(c)
                }
                _ if (0x06F0..=0x06F9).contains(&o) => {
                    char::from_u32(o - 0x06F0 + '0' as u32).unwrap_or(c)
                }
                _ if (0x0653..=0x0655).contains(&o) => return None,
                _ => c,
            })
        })
        .collect::<String>()
        .to_lowercase()
}

pub fn apply(n: Normalize, s: &str) -> String {
    match n {
        Normalize::None => s.to_string(),
        Normalize::Llm => text_llm(s),
        Normalize::Search => text_search(s),
    }
}

/// [`apply`] without a copy when nothing is normalized.
pub(crate) fn apply_cow(n: Normalize, s: &str) -> std::borrow::Cow<'_, str> {
    match n {
        Normalize::None => std::borrow::Cow::Borrowed(s),
        _ => std::borrow::Cow::Owned(apply(n, s)),
    }
}
