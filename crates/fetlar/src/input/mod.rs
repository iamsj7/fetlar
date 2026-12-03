//! Text input formats: CSV/TSV and HTML. Bytes are decoded to text here (UTF-8, UTF-16 with a byte order
//! mark, Windows-1256 and Windows-1252), the format is detected, and the format's reader builds the same
//! [`Document`] the Office readers do. Further text formats (RTF, e-mail, JSON, XML) slot in as a new
//! [`InputFormat`], a sniffing rule in [`read`] and a module next to `delimited` and `html`.

pub(crate) mod delimited;
mod html;

use crate::error::too_large;
use crate::model::{DocKind, Document, Page};
use crate::util::is_space;
use crate::{Options, Result};
use encoding_rs::{Encoding, WINDOWS_1252, WINDOWS_1256};
use std::borrow::Cow;

/// Bytes looked at to tell whether unlabelled input is text.
const PROBE_BYTES: usize = 256 * 1024;

/// What the caller knows about the input before looking at the bytes (the file's extension).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputFormat {
    /// Delimited text; the delimiter (`,` `;` tab `|`) is found from the content.
    Csv,
    /// Tab-separated text.
    Tsv,
    Html,
    /// `.txt`: a delimited table when the content clearly is one, otherwise not handled.
    Text,
}

impl InputFormat {
    /// The format a file name's extension names (`.csv .tsv .tab .html .htm .xhtml .txt`), if any.
    pub fn from_path(path: impl AsRef<std::path::Path>) -> Option<InputFormat> {
        let ext = path.as_ref().extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "csv" => Some(InputFormat::Csv),
            "tsv" | "tab" => Some(InputFormat::Tsv),
            "html" | "htm" | "xhtml" => Some(InputFormat::Html),
            "txt" => Some(InputFormat::Text),
            _ => None,
        }
    }
}

/// Read bytes that are not an Office package. `None` means "not a text format I recognise" (the caller
/// then reports the Office error as before).
pub(crate) fn read(
    data: &[u8],
    hint: Option<InputFormat>,
    opts: &Options,
) -> Result<Option<Document>> {
    let max = opts.limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
    if data.len() as u64 > max {
        return Err(too_large(format!(
            "The file is larger than {} MB",
            opts.limits.max_uncompressed_mb
        )));
    }
    if data.is_empty() {
        return Ok(match hint {
            Some(InputFormat::Csv) => Some(empty(DocKind::Csv)),
            Some(InputFormat::Tsv) => Some(empty(DocKind::Tsv)),
            Some(InputFormat::Html) => Some(empty(DocKind::Html)),
            _ => None,
        });
    }
    let forced_kind = matches!(
        hint,
        Some(InputFormat::Html | InputFormat::Csv | InputFormat::Tsv)
    );
    // Unless the caller named the format, a bounded prefix decides whether this is text at all, before the
    // whole input is decoded.
    let relaxed = Encoding::for_bom(data).is_some();
    if !forced_kind {
        let probe = decode(data.get(..PROBE_BYTES.min(data.len())).unwrap_or(data));
        if !looks_like_html(&probe)
            && !(looks_like_text(&probe) && delimited::detect(&probe, relaxed).is_some())
        {
            return Ok(None);
        }
    }
    let text = decode(data);
    let as_html = match hint {
        Some(InputFormat::Html) => true,
        Some(InputFormat::Csv | InputFormat::Tsv) => false,
        _ => looks_like_html(&text),
    };
    if as_html {
        return html::read(&text, opts).map(Some);
    }
    let forced = match hint {
        Some(InputFormat::Csv | InputFormat::Tsv) => hint,
        _ => None,
    };
    delimited::read(&text, forced, relaxed, opts)
}

/// Delimited text (CSV, TSV) as a one-sheet cell grid, for comparing files. `None` means the bytes are not
/// a table; HTML is not one. Decoded and detected exactly as [`read`] does, so encodings and Arabic text
/// come out the same.
pub(crate) fn read_grid(
    data: &[u8],
    hint: Option<InputFormat>,
    opts: &Options,
) -> Result<Option<(DocKind, crate::xlsx::SheetGrid)>> {
    let max = opts.limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
    if data.len() as u64 > max {
        return Err(too_large(format!(
            "The file is larger than {} MB",
            opts.limits.max_uncompressed_mb
        )));
    }
    let forced = matches!(hint, Some(InputFormat::Csv | InputFormat::Tsv));
    if data.is_empty() {
        let kind = match hint {
            Some(InputFormat::Tsv) => DocKind::Tsv,
            Some(InputFormat::Csv) => DocKind::Csv,
            _ => return Ok(None),
        };
        let grid = crate::xlsx::SheetGrid {
            name: "Sheet1".into(),
            state: crate::xlsx::SheetState::Visible,
            cells: std::collections::BTreeMap::new(),
        };
        return Ok(Some((kind, grid)));
    }
    let relaxed = Encoding::for_bom(data).is_some();
    if !forced {
        let probe = decode(data.get(..PROBE_BYTES.min(data.len())).unwrap_or(data));
        if looks_like_html(&probe)
            || !(looks_like_text(&probe) && delimited::detect(&probe, relaxed).is_some())
        {
            return Ok(None);
        }
    }
    let text = decode(data);
    if !forced && looks_like_html(&text) {
        return Ok(None);
    }
    delimited::grid(&text, hint.filter(|_| forced), relaxed, opts)
}

fn empty(kind: DocKind) -> Document {
    Document {
        kind,
        pages: vec![Page {
            number: 1,
            title: None,
            blocks: Vec::new(),
        }],
        warnings: Vec::new(),
    }
}

/// Text from bytes: a byte order mark decides; else valid UTF-8; else the charset an HTML page declares;
/// else Windows-1256 when the high bytes look like Arabic letters, otherwise Windows-1252.
pub(crate) fn decode(data: &[u8]) -> Cow<'_, str> {
    if let Some((enc, _)) = Encoding::for_bom(data) {
        // BOM sniffing removes the mark itself.
        return enc.decode_with_bom_removal(data).0;
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return Cow::Borrowed(s);
    }
    let enc = declared_charset(data).unwrap_or_else(|| {
        if arabic_single_byte(data) {
            WINDOWS_1256
        } else {
            WINDOWS_1252
        }
    });
    // A label that cannot decode text (UTF-16 without a mark) falls back to the guess above.
    let enc = if enc.is_ascii_compatible() {
        enc
    } else if arabic_single_byte(data) {
        WINDOWS_1256
    } else {
        WINDOWS_1252
    };
    enc.decode(data).0
}

/// `<meta charset=...>` or `<meta http-equiv=content-type content="...charset=...">` in the first 2 KB.
fn declared_charset(data: &[u8]) -> Option<&'static Encoding> {
    let head: Vec<u8> = data.iter().take(2048).map(u8::to_ascii_lowercase).collect();
    let pos = head.windows(7).position(|w| w == b"charset")?;
    let rest = head.get(pos + 7..)?;
    let rest = rest
        .iter()
        .skip_while(|b| matches!(**b, b' ' | b'=' | b'"' | b'\''))
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(**b, b'-' | b'_' | b'.' | b':'))
        .copied()
        .collect::<Vec<u8>>();
    Encoding::for_label(&rest)
}

/// Windows-1256 puts Arabic letters at 0xC1..=0xED, so Arabic text is made of runs of such bytes; accented
/// Latin text (Windows-1252) has the same byte values but only singly, between ASCII letters.
fn arabic_single_byte(data: &[u8]) -> bool {
    let letter = |b: u8| (0xC1..=0xED).contains(&b);
    let (mut high, mut arabic) = (0usize, 0usize);
    for (i, &b) in data.iter().enumerate() {
        if b < 0x80 {
            continue;
        }
        high += 1;
        let prev = i.checked_sub(1).and_then(|j| data.get(j)).copied();
        let next = data.get(i + 1).copied();
        if letter(b) && (prev.is_some_and(letter) || next.is_some_and(letter)) {
            arabic += 1;
        }
    }
    high > 0 && arabic * 10 >= high * 6
}

fn looks_like_html(text: &str) -> bool {
    let head: String = text
        .trim_start_matches(|c: char| is_space(c) || c == '\u{feff}')
        .chars()
        .take(64)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html")
        || head.starts_with("<html")
        || head.starts_with("<head")
        || head.starts_with("<body")
        || ["<table", "<div", "<p>", "<p ", "<h1", "<h2", "<ul", "<ol"]
            .iter()
            .any(|t| head.starts_with(t))
}

/// Printable text: no NUL and hardly any other control characters.
fn looks_like_text(text: &str) -> bool {
    let (mut total, mut bad) = (0usize, 0usize);
    for c in text.chars().take(65_536) {
        total += 1;
        if c == '\0' || (c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c')) {
            bad += 1;
        }
    }
    total > 0 && bad * 100 <= total
}

/// A zip local-file, central-directory or end-of-directory signature anywhere in the bytes.
pub(crate) fn has_zip_signature(data: &[u8]) -> bool {
    data.windows(4).any(|w| {
        matches!(
            w,
            [b'P', b'K', 3, 4] | [b'P', b'K', 1, 2] | [b'P', b'K', 5, 6]
        )
    })
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_bom_and_utf16() {
        assert_eq!(decode(b"\xEF\xBB\xBFa,b"), "a,b");
        assert_eq!(decode(b"\xFF\xFEa\0,\0b\0"), "a,b");
        assert_eq!(decode(b"\xFE\xFF\0a\0,\0b"), "a,b");
    }

    #[test]
    fn windows_1256_arabic_and_1252_latin() {
        // "مرحبا" in Windows-1256.
        assert_eq!(decode(&[0xE3, 0xD1, 0xCD, 0xC8, 0xC7]), "مرحبا");
        // "café au lait" in Windows-1252.
        assert_eq!(decode(b"caf\xE9 au lait"), "café au lait");
    }

    #[test]
    fn html_declared_charset_wins_over_guess() {
        let d = b"<meta charset=\"windows-1252\"><p>\xE9\xE9\xE9";
        assert!(decode(d).ends_with("ééé"));
    }
}
