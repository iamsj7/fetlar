//! Fonts for `fetlar write` docx: the `embed_fonts` list and the warning for fonts that are named but neither
//! embedded nor installed.

use super::Failure;
use fetlar::write::docx::{font_is_missing, EmbeddedFont, MAX_FONTS_TOTAL_BYTES, MAX_FONT_BYTES};
use serde_json::Value;
use std::path::Path;

/// Load the fonts of `embed_fonts`: base64 `data:` URIs, or paths relative to `base` (the folder of the JSON
/// file). Warnings of the fonts themselves (preview and print only licenses, variable fonts) go out through
/// [`super::warn`].
pub(super) fn load(list: &[String], base: &Path) -> Result<Vec<EmbeddedFont>, Failure> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for (i, src) in list.iter().enumerate() {
        let at = format!("embed_fonts[{i}]");
        let bytes = if src.trim_start().to_ascii_lowercase().starts_with("data:") {
            let (head, data) = src.trim_start().split_once(',').ok_or_else(|| {
                (
                    65,
                    format!("{at}: a data: font looks like data:font/ttf;base64,AAAA..."),
                )
            })?;
            if !head.to_ascii_lowercase().ends_with(";base64") {
                return Err((65, format!("{at}: only base64 data: fonts are accepted")));
            }
            crate::mcp_write::base64(data)
                .ok_or_else(|| (65, format!("{at}: the font is not valid base64")))?
        } else {
            let p = Path::new(src);
            let path = if p.is_absolute() {
                p.to_path_buf()
            } else {
                base.join(p)
            };
            let meta = std::fs::metadata(&path)
                .map_err(|e| (66, format!("{at}: {}: {e}", path.display())))?;
            if meta.len() > MAX_FONT_BYTES as u64 {
                return Err((65, too_big(&at)));
            }
            std::fs::read(&path).map_err(|e| (66, format!("{at}: {}: {e}", path.display())))?
        };
        if bytes.len() > MAX_FONT_BYTES {
            return Err((65, too_big(&at)));
        }
        total += bytes.len();
        if total > MAX_FONTS_TOTAL_BYTES {
            return Err((
                65,
                format!(
                    "{at}: the fonts are over {} MB together",
                    MAX_FONTS_TOTAL_BYTES / (1024 * 1024)
                ),
            ));
        }
        let f = EmbeddedFont::from_bytes(bytes).map_err(|e| (65, format!("{at}: {e}")))?;
        for w in f.warnings() {
            super::warn(format!("{at}: {w}"));
        }
        out.push(f);
    }
    Ok(out)
}

fn too_big(at: &str) -> String {
    format!(
        "{at}: the font is over {} MB",
        MAX_FONT_BYTES / (1024 * 1024)
    )
}

/// The font names the JSON asks for (`font`, `cs_font`, `east_asia_font` anywhere), sorted.
fn named_fonts(data: &[u8]) -> Vec<String> {
    // Cheap test first: most documents name no font at all.
    if !data.windows(5).any(|w| w == b"font\"") {
        return Vec::new();
    }
    let data = super::json_bytes(data, "").unwrap_or(data);
    let Ok(v) = serde_json::from_slice::<Value>(data) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut stack = vec![&v];
    while let Some(v) = stack.pop() {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    match (k.as_str(), x) {
                        ("font" | "cs_font" | "east_asia_font", Value::String(s)) => {
                            if !out.iter().any(|o| o.eq_ignore_ascii_case(s)) {
                                out.push(s.clone());
                            }
                        }
                        (_, Value::Object(_) | Value::Array(_)) => stack.push(x),
                        _ => {}
                    }
                }
            }
            Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    out.sort();
    out
}

/// Warn about each named font that is neither embedded nor installed here (nor one Word always has). The
/// system font folders are read only when such a name turns up.
pub(super) fn warn_missing(data: &[u8], embedded: &[EmbeddedFont]) {
    for name in named_fonts(data) {
        if embedded
            .iter()
            .any(|f| f.family().eq_ignore_ascii_case(name.trim()))
        {
            continue;
        }
        if font_is_missing(&name) {
            super::warn(format!(
                "the font \"{name}\" is not installed on this machine and not embedded, so Word shows another font where it is missing. Embed it with \"embed_fonts\": [\"path/to/font.ttf\"]"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_font_names_anywhere() {
        let j = br#"{"defaults":{"font":"Brand"},"styles":[{"font":"Other","cs_font":"Brand"}],"blocks":[{"runs":[{"text":"x","east_asia_font":"Third"}]}],"title":"font"}"#;
        assert_eq!(named_fonts(j), ["Brand", "Other", "Third"]);
        assert!(named_fonts(br#"{"blocks":[]}"#).is_empty());
    }
}
