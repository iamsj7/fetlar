//! The analyzers used at index time and at query time: they split text into words and fold the spelling
//! variants Arabic writers use interchangeably, so a search finds the word however it was typed.
//!
//! Every word goes through these rules, in order:
//! - Unicode NFC (so `é` typed as `e` + accent, and `ؤ` as `و` + hamza, match their composed forms)
//! - diacritics (tashkeel U+064B-U+065F, U+0670, Quranic marks U+06D6-U+06ED), tatweel U+0640 and zero-width
//!   joiners are removed
//! - `ة` becomes `ه`, `ى` becomes `ي`; Persian `ک ی` become `ك ي`
//! - Arabic-Indic digits `٠-٩` and Extended `۰-۹` become ASCII digits
//! - everything else is lowercased
//!
//! The *exact* analyzer ([`fold_word`]) also folds the alef variants `أ إ آ ٱ` to `ا`. The *stemming* analyzer
//! ([`normalize_word`]) first strips light affixes from a word made only of Arabic letters, judged on the
//! spelling before alef folding (a fake article such as `إل` or `أل` is never removed):
//! - one prefix, only when it is written with a bare `ا`: `ال وال بال كال فال لل`, leaving at least 3 letters
//! - one suffix: `ان ين ون ات` leaving at least 4 letters, `ها هم هن كم نا` leaving at least 3
//!
//! The index holds both forms and ranks the exact one higher. A query word that starts with a one-letter
//! proclitic (`و ب ل ك ف`) is also searched without it ([`expand_query`]): `ومدة` finds `مدة`, while the index
//! itself never cuts those letters, so `كتاب` is not found by `تاب`.
//!
//! A separator between two digits stays inside the word: `12.500`, `2026-11-27`, `٣٠٫٥`. Thousands commas are
//! dropped from the indexed form (`1,200` is `1200`) and `٫` becomes `.`.
//!
//! The stored text is never changed: snippets show the original spelling.

use tantivy::tokenizer::{Token, TokenStream, Tokenizer};
use unicode_normalization::UnicodeNormalization;

/// The stemming analyzer's name in the index.
pub const ANALYZER: &str = "fetlar";
/// The exact (folded, not stemmed) analyzer's name in the index.
pub const ANALYZER_EXACT: &str = "fetlar_exact";

const PREFIXES: [&str; 6] = ["وال", "بال", "كال", "فال", "لل", "ال"];
/// Suffixes and the letters that must remain after cutting them.
const SUFFIXES: [(&str, usize); 9] = [
    ("ات", 4),
    ("ان", 4),
    ("ون", 4),
    ("ين", 4),
    ("ها", 3),
    ("هم", 3),
    ("هن", 3),
    ("كم", 3),
    ("نا", 3),
];
/// Letters that must remain after a prefix is removed.
const MIN_AFTER_PREFIX: usize = 3;
const PROCLITICS: [char; 5] = ['و', 'ب', 'ل', 'ك', 'ف'];

fn is_arabic_letter(c: char) -> bool {
    matches!(c, '\u{0621}'..='\u{064A}' | '\u{066E}'..='\u{06D3}')
}

/// Marks that are part of a word although they are not letters.
fn is_word_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0640}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06ED}'
            | '\u{200C}'
            | '\u{200D}'
    )
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_word_mark(c)
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

/// Separators that stay inside a number when digits are on both sides.
fn is_number_separator(c: char) -> bool {
    matches!(c, '.' | ',' | '-' | '/' | ':' | '\u{066B}' | '\u{066C}')
}

/// Whether the character is dropped by normalization.
fn is_removed(c: char) -> bool {
    matches!(
        c,
        '\u{0640}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06ED}'
            | '\u{200C}'
            | '\u{200D}'
    )
}

fn ascii_digit(n: u32) -> char {
    char::from_digit(n, 10).unwrap_or('0')
}

/// Everything except alef folding.
fn prefold(word: &str) -> String {
    if word.is_ascii() {
        // Nothing to compose or fold: lowercase, and drop the thousands separator.
        let mut s = String::with_capacity(word.len());
        s.extend(
            word.bytes()
                .filter(|&b| b != b',')
                .map(|b| b.to_ascii_lowercase() as char),
        );
        return s;
    }
    let mut s = String::with_capacity(word.len());
    for c in word.nfc() {
        match c {
            '\u{0629}' => s.push('\u{0647}'),
            '\u{0649}' | '\u{06CC}' => s.push('\u{064A}'),
            '\u{06A9}' => s.push('\u{0643}'),
            '\u{0660}'..='\u{0669}' => s.push(ascii_digit(c as u32 - 0x0660)),
            '\u{06F0}'..='\u{06F9}' => s.push(ascii_digit(c as u32 - 0x06F0)),
            '\u{066B}' => s.push('.'),
            // Thousands separators.
            ',' | '\u{066C}' => {}
            c if is_removed(c) => {}
            c => s.extend(c.to_lowercase()),
        }
    }
    s
}

fn fold_alef(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{0623}' | '\u{0625}' | '\u{0622}' | '\u{0671}' => '\u{0627}',
            c => c,
        })
        .collect()
}

fn all_arabic(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_arabic_letter)
}

/// The exact form of a word: normalized and alef-folded, nothing cut off.
pub fn fold_word(word: &str) -> String {
    fold_alef(&prefold(word))
}

/// The stemmed form of a word (see the module documentation).
pub fn normalize_word(word: &str) -> String {
    let pre = prefold(word);
    if !all_arabic(&pre) {
        return fold_alef(&pre);
    }
    let len = |s: &str| s.chars().count();
    let mut w = pre.as_str();
    if let Some(rest) = PREFIXES
        .iter()
        .find_map(|p| w.strip_prefix(p).filter(|r| len(r) >= MIN_AFTER_PREFIX))
    {
        w = rest;
    }
    if let Some(rest) = SUFFIXES
        .iter()
        .find_map(|(p, min)| w.strip_suffix(p).filter(|r| len(r) >= *min))
    {
        w = rest;
    }
    fold_alef(w)
}

/// The word without its one-letter proclitic (`و ب ل ك ف`), when it is made of Arabic letters and at least
/// three remain.
fn without_proclitic(word: &str) -> Option<String> {
    let pre = prefold(word);
    if !all_arabic(&pre) {
        return None;
    }
    let mut chars = pre.chars();
    let first = chars.next()?;
    let rest: String = chars.collect();
    (PROCLITICS.contains(&first) && rest.chars().count() >= 3).then_some(rest)
}

/// A query with each plain Arabic word that starts with a proclitic turned into `(word OR rest)`. Phrases in
/// quotes, field syntax and anything else is left as typed.
pub fn expand_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut in_quotes = false;
    let mut chunk = String::new();
    let flush = |chunk: &mut String, out: &mut String| {
        if chunk.is_empty() {
            return;
        }
        let (sign, body) = match chunk.chars().next() {
            Some(c @ ('+' | '-')) => (Some(c), chunk.get(1..).unwrap_or("")),
            _ => (None, chunk.as_str()),
        };
        match body
            .chars()
            .all(is_word_char)
            .then(|| without_proclitic(body))
            .flatten()
        {
            Some(rest) => {
                if let Some(s) = sign {
                    out.push(s);
                }
                out.push_str(&format!("({body} OR {rest})"));
            }
            None => out.push_str(chunk),
        }
        chunk.clear();
    };
    for c in query.chars() {
        if c == '"' {
            if !in_quotes {
                flush(&mut chunk, &mut out);
            }
            in_quotes = !in_quotes;
            out.push(c);
        } else if in_quotes {
            out.push(c);
        } else if c.is_whitespace() {
            flush(&mut chunk, &mut out);
            out.push(c);
        } else {
            chunk.push(c);
        }
    }
    flush(&mut chunk, &mut out);
    out
}

/// Splits on anything that is not a letter, digit or word mark and normalizes each word. Offsets point into
/// the original text, so highlights land on the spelling the file has.
#[derive(Clone)]
pub struct FetlarTokenizer {
    token: Token,
    stem: bool,
}

impl FetlarTokenizer {
    /// `stem`: the stemming analyzer; otherwise the exact one.
    pub fn new(stem: bool) -> FetlarTokenizer {
        FetlarTokenizer {
            token: Token::default(),
            stem,
        }
    }
}

impl Default for FetlarTokenizer {
    fn default() -> Self {
        FetlarTokenizer::new(true)
    }
}

pub struct FetlarTokens<'a> {
    text: &'a str,
    /// Byte position in `text`.
    at: usize,
    token: &'a mut Token,
    position: usize,
    stem: bool,
}

impl Tokenizer for FetlarTokenizer {
    type TokenStream<'a> = FetlarTokens<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> FetlarTokens<'a> {
        self.token.reset();
        FetlarTokens {
            text,
            at: 0,
            token: &mut self.token,
            position: 0,
            stem: self.stem,
        }
    }
}

impl FetlarTokens<'_> {
    /// The character starting at byte `at`.
    fn char_at(&self, at: usize) -> Option<char> {
        self.text.get(at..)?.chars().next()
    }

    /// Whether the character at byte `at` belongs to the word: a letter, digit or mark, or a separator
    /// between two digits.
    fn in_word(&self, at: usize) -> bool {
        let Some(c) = self.char_at(at) else {
            return false;
        };
        is_word_char(c)
            || (is_number_separator(c)
                && self
                    .text
                    .get(..at)
                    .and_then(|before| before.chars().next_back())
                    .is_some_and(is_digit)
                && self.char_at(at + c.len_utf8()).is_some_and(is_digit))
    }
}

impl TokenStream for FetlarTokens<'_> {
    fn advance(&mut self) -> bool {
        loop {
            while let Some(c) = self.char_at(self.at) {
                if self.in_word(self.at) {
                    break;
                }
                self.at += c.len_utf8();
            }
            let Some(first) = self.char_at(self.at) else {
                return false;
            };
            let start = self.at;
            let _ = first;
            while let Some(c) = self.char_at(self.at) {
                if !self.in_word(self.at) {
                    break;
                }
                self.at += c.len_utf8();
            }
            let end = self.at;
            let word = self.text.get(start..end).unwrap_or("");
            let norm = if self.stem {
                normalize_word(word)
            } else {
                fold_word(word)
            };
            if norm.is_empty() {
                // Only marks (a stray diacritic): not a word.
                continue;
            }
            self.token.offset_from = start;
            self.token.offset_to = end;
            self.token.position = self.position;
            self.token.text = norm;
            self.position += 1;
            return true;
        }
    }

    fn token(&self) -> &Token {
        self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        self.token
    }
}

/// The stemmed words of a text, as the index stores them.
pub fn words(text: &str) -> Vec<String> {
    let mut t = FetlarTokenizer::default();
    let mut s = t.token_stream(text);
    let mut out = Vec::new();
    while let Some(tok) = s.next() {
        out.push(tok.text.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    /// The tokenizer as it was before it went lazy: all characters collected first.
    fn reference_words(text: &str) -> Vec<(usize, usize, String)> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let at = |i: usize| chars.get(i).map(|(_, c)| *c);
        let in_word = |i: usize| {
            let Some(c) = at(i) else { return false };
            is_word_char(c)
                || (is_number_separator(c)
                    && i > 0
                    && at(i - 1).is_some_and(is_digit)
                    && at(i + 1).is_some_and(is_digit))
        };
        let mut out = Vec::new();
        let mut i = 0;
        loop {
            while i < chars.len() && !in_word(i) {
                i += 1;
            }
            let Some(&(start, _)) = chars.get(i) else {
                break;
            };
            while in_word(i) {
                i += 1;
            }
            let end = chars.get(i).map_or(text.len(), |(b, _)| *b);
            let norm = normalize_word(&text[start..end]);
            if !norm.is_empty() {
                out.push((start, end, norm));
            }
        }
        out
    }

    #[test]
    fn lazy_tokens_are_the_collected_tokens() {
        for text in [
            "",
            "Hello, World! 1,234.50 and 3-4 x/y 12:30",
            "مُحَمَّد ذهب إلى المدرسة ٦٠٫٥ و ١٬٢٣٤",
            "mix ascii 12,5 عربي 99 ، end.",
            "emoji 😀 café naïve ÀÉÎ 3.14.15 ,1, .5. -",
            "ـــ ً stray marks only ٰ",
        ] {
            let mut t = FetlarTokenizer::default();
            let mut s = t.token_stream(text);
            let mut got = Vec::new();
            while s.advance() {
                let k = s.token();
                got.push((k.offset_from, k.offset_to, k.text.clone()));
            }
            assert_eq!(got, reference_words(text), "{text}");
        }
    }

    #[test]
    fn ascii_prefold_is_the_general_prefold() {
        for w in ["Hello", "1,234.50", "ABC,def", "x-y/z:1", "", "MiXeD123"] {
            let slow: String = w
                .nfc()
                .filter(|&c| c != ',')
                .flat_map(char::to_lowercase)
                .collect();
            assert_eq!(prefold(w), slow, "{w}");
        }
    }

    fn n(s: &str) -> String {
        normalize_word(s)
    }

    #[test]
    fn alef_variants_fold_to_plain_alef() {
        for w in ["أحمد", "إحمد", "آحمد", "ٱحمد", "احمد"] {
            assert_eq!(n(w), "احمد", "{w}");
            assert_eq!(fold_word(w), "احمد", "{w}");
        }
    }

    #[test]
    fn teh_marbuta_and_alef_maksura_fold() {
        assert_eq!(n("مدة"), "مده");
        assert_eq!(n("مده"), "مده");
        assert_eq!(n("على"), "علي");
        assert_eq!(n("علي"), "علي");
    }

    #[test]
    fn diacritics_and_tatweel_are_removed() {
        assert_eq!(n("مُحَمَّد"), "محمد");
        assert_eq!(n("مـــحمد"), "محمد");
        assert_eq!(n("كِتَابٌ"), "كتاب");
        // Dagger alef U+0670.
        assert_eq!(n("هٰذا"), "هذا");
    }

    #[test]
    fn digits_map_to_ascii() {
        assert_eq!(n("٦٠"), "60");
        assert_eq!(n("۱۲۳۴۵۶۷۸۹۰"), "1234567890");
        assert_eq!(n("٠١٢٣٤٥٦٧٨٩"), "0123456789");
    }

    #[test]
    fn latin_is_lowercased() {
        assert_eq!(n("PayMENT"), "payment");
        assert_eq!(n("Ünï"), "ünï");
    }

    #[test]
    fn persian_letters_fold_to_arabic() {
        assert_eq!(n("کتاب"), "كتاب");
        assert_eq!(n("ایران"), n("ايران"));
    }

    #[test]
    fn composed_and_decomposed_forms_match() {
        assert_eq!(n("cafe\u{0301}"), n("caf\u{00e9}"));
        // و + hamza above is ؤ; ا + hamza above is أ.
        assert_eq!(n("\u{0648}\u{0654}"), n("\u{0624}"));
        assert_eq!(n("\u{0627}\u{0654}حمد"), "احمد");
        assert_eq!(n("\u{064A}\u{0654}"), n("\u{0626}"));
    }

    #[test]
    fn the_article_is_stripped_only_when_written_with_a_bare_alef() {
        assert_eq!(n("المدة"), n("مدة"));
        assert_eq!(n("والمدة"), n("مدة"));
        assert_eq!(n("بالمدة"), n("مدة"));
        assert_eq!(n("كالمدة"), n("مدة"));
        assert_eq!(n("فالمدة"), n("مدة"));
        assert_eq!(n("للمدة"), n("مدة"));
        // Too short to strip: the word stays as it is.
        assert_eq!(n("الله"), "الله");
        assert_eq!(n("والد"), "والد");
        assert_eq!(n("بال"), "بال");
        // A hamza on the alef means it is not the article (إلهام is not ال + هام).
        assert_ne!(n("إلهام"), n("هام"));
        assert_ne!(n("ألوان"), n("وان"));
        assert_eq!(n("إلهام"), "الهام");
    }

    #[test]
    fn suffixes_need_a_long_enough_stem() {
        assert_eq!(n("مهندسون"), n("مهندس"));
        assert_eq!(n("مهندسين"), n("مهندس"));
        assert_eq!(n("كتابها"), n("كتاب"));
        assert_eq!(n("كتابهم"), n("كتاب"));
        assert_eq!(n("مكتبات"), n("مكتب"));
        assert_eq!(n("المهندسون"), n("مهندس"));
        // Too short.
        assert_eq!(n("بنات"), "بنات");
        assert_eq!(n("هم"), "هم");
    }

    #[test]
    fn known_false_matches_stay_apart() {
        for (a, b) in [
            ("لبن", "لبنان"),
            ("تام", "تأمين"),
            ("هام", "إلهام"),
            ("سود", "السودان"),
            ("تمر", "تمرين"),
            ("انس", "إنسان"),
            ("وان", "ألوان"),
            ("تاب", "كتاب"),
            ("زير", "وزير"),
        ] {
            assert_ne!(n(a), n(b), "{a} / {b}");
        }
    }

    #[test]
    fn mixed_scripts_are_not_stemmed() {
        assert_eq!(n("الab"), "الab");
        assert_eq!(n("ال123"), "ال123");
    }

    #[test]
    fn exact_form_keeps_affixes() {
        assert_eq!(fold_word("المدة"), "المده");
        assert_eq!(fold_word("المهندسون"), "المهندسون");
    }

    #[test]
    fn proclitic_is_cut_from_query_words_only() {
        assert_eq!(expand_query("ومدة"), "(ومدة OR مده)");
        assert_eq!(expand_query("-ومدة x"), "-(ومدة OR مده) x");
        // Too short, not Arabic, quoted, or already plain.
        assert_eq!(expand_query("وقت"), "وقت");
        assert_eq!(expand_query("\"ومدة\" payment"), "\"ومدة\" payment");
        assert_eq!(expand_query("مدة"), "مدة");
        assert_eq!(expand_query("title:ومدة"), "title:ومدة");
        assert_eq!(expand_query("كتاب"), "(كتاب OR تاب)");
    }

    #[test]
    fn numbers_with_separators_are_one_word() {
        assert_eq!(words("total 12.500 now"), ["total", "12.500", "now"]);
        assert_eq!(words("1,200"), ["1200"]);
        assert_eq!(words("٣٠٫٥"), ["30.5"]);
        assert_eq!(words("2026-11-27"), ["2026-11-27"]);
        assert_eq!(words("10:30 and 3/4"), ["10:30", "and", "3/4"]);
        // A separator not between digits still separates.
        assert_eq!(words("A-1, 5."), ["a", "1", "5"]);
        assert_eq!(words("x.y"), ["x", "y"]);
    }

    #[test]
    fn tokenizer_keeps_diacritics_inside_words_and_original_offsets() {
        let mut t = FetlarTokenizer::default();
        let text = "مُحَمَّد، Hello 60";
        let mut s = t.token_stream(text);
        let mut got = Vec::new();
        while let Some(tok) = s.next() {
            got.push((
                tok.text.clone(),
                tok.offset_from,
                tok.offset_to,
                tok.position,
            ));
        }
        assert_eq!(got.len(), 3);
        assert_eq!(got.first().map(|g| g.0.as_str()), Some("محمد"));
        let (_, from, to, _) = got.first().cloned().unwrap_or_default();
        assert_eq!(text.get(from..to), Some("مُحَمَّد"));
        assert_eq!(got.get(1).map(|g| g.0.as_str()), Some("hello"));
        assert_eq!(got.get(2).map(|g| g.0.as_str()), Some("60"));
        assert_eq!(got.get(2).map(|g| g.3), Some(2));
    }

    #[test]
    fn words_splits_punctuation() {
        assert_eq!(words("A-1, ٦٠!"), ["a", "1", "60"]);
        assert!(words("ً  ـ").is_empty());
    }
}
