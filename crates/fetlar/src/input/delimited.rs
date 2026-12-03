//! CSV, TSV and other delimited text (`,` `;` tab `|`) as one table.

use crate::error::{self, Result};
use crate::model::{table, DocKind, Document, Page};
use crate::util::{has_text, is_digit};
use crate::Options;
use std::time::Instant;

use super::InputFormat;

/// Columns kept per row (the Excel limit); the rest of a wider row is cut off.
const MAX_COLS: usize = 16_384;
/// Characters looked at to find the delimiter.
const SNIFF_CHARS: usize = 64 * 1024;
/// Records looked at to find the delimiter.
const SNIFF_ROWS: usize = 64;
const CANDIDATES: [char; 4] = [',', ';', '\t', '|'];

/// Records of `text` split at `delim`. Quoted fields may hold the delimiter, quotes (doubled) and line
/// breaks; a quote in the middle of an unquoted field is literal; an unterminated quote runs to the end.
/// Stops after `max_records` records or `max_cells` cells; the flag says whether anything was cut off.
struct Parsed {
    rows: Vec<Vec<String>>,
    cut_cells: bool,
    cut_cols: bool,
    timed_out: bool,
}

/// One more row of `width` columns still fits the cell limit once every row is padded to the widest.
fn fits(rows: usize, width: usize, max_cells: u64) -> bool {
    (rows as u64 + 1).saturating_mul(width as u64) <= max_cells
}

#[allow(unused_assignments)]
fn parse(
    text: &str,
    delim: char,
    max_records: usize,
    max_cells: u64,
    deadline: Option<Instant>,
) -> Parsed {
    let mut out = Parsed {
        rows: Vec::new(),
        cut_cells: false,
        cut_cols: false,
        timed_out: false,
    };
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    // The table pads every row to the widest, so that is what the cell limit counts.
    let mut width = 0usize;
    let mut chars = text.chars().peekable();
    // 0 = start of field, 1 = in unquoted field, 2 = in quotes, 3 = after closing quote
    let mut state = 0u8;
    let mut any = false;

    macro_rules! end_field {
        () => {{
            if row.len() < MAX_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
                out.cut_cols = true;
            }
            state = 0;
        }};
    }
    macro_rules! end_row {
        () => {{
            end_field!();
            // Checked before the row is kept: it must not make every earlier row wider.
            if !out.rows.is_empty() && !fits(out.rows.len(), width.max(row.len()), max_cells) {
                out.cut_cells = true;
                break;
            }
            width = width.max(row.len());
            out.rows.push(std::mem::take(&mut row));
            any = false;
            if out.rows.len() >= max_records {
                break;
            }
            if (out.rows.len() as u64).saturating_mul(width as u64) >= max_cells {
                out.cut_cells = chars.peek().is_some();
                break;
            }
            if out.rows.len() % 1024 == 0 && deadline.is_some_and(|d| Instant::now() > d) {
                out.timed_out = true;
                break;
            }
        }};
    }

    while let Some(c) = chars.next() {
        any = true;
        match state {
            2 => {
                if c == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        state = 3;
                    }
                } else {
                    field.push(c);
                }
            }
            _ => {
                if c == delim {
                    end_field!();
                } else if c == '\n' || c == '\r' {
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    end_row!();
                } else if c == '"' && state == 0 {
                    state = 2;
                } else {
                    field.push(c);
                    if state == 0 {
                        state = 1;
                    }
                }
            }
        }
    }
    if any && !out.cut_cells && !out.timed_out && out.rows.len() < max_records {
        end_field!();
        if out.rows.is_empty() || fits(out.rows.len(), width.max(row.len()), max_cells) {
            out.rows.push(row);
        } else {
            out.cut_cells = true;
        }
    }
    out
}

/// The delimiter whose field count is most consistent over the first records, with how many records agree.
fn sniff(text: &str) -> Option<(char, usize, usize)> {
    let sample: String = text.chars().take(SNIFF_CHARS).collect();
    // The last record of a cut-off sample may be partial.
    let truncated = sample.len() < text.len();
    let mut best: Option<(char, usize, usize)> = None;
    let mut best_score = 0usize;
    for &d in &CANDIDATES {
        let mut p = parse(&sample, d, SNIFF_ROWS + 1, u64::MAX, None).rows;
        if truncated || p.len() > SNIFF_ROWS {
            p.pop();
        }
        p.truncate(SNIFF_ROWS);
        let p: Vec<usize> = p
            .iter()
            .filter(|r| r.iter().any(|c| has_text(c)))
            .map(Vec::len)
            .collect();
        // The most common field count of at least 2.
        let Some(modal) = p
            .iter()
            .copied()
            .filter(|n| *n >= 2)
            .max_by_key(|n| (p.iter().filter(|m| *m == n).count(), *n))
        else {
            continue;
        };
        let agree = p.iter().filter(|n| **n == modal).count();
        let score = agree * 1000 + modal;
        if score > best_score {
            best_score = score;
            best = Some((d, agree, p.len()));
        }
    }
    best
}

pub(super) fn detect(text: &str, relaxed: bool) -> Option<char> {
    let (d, agree, total) = sniff(text)?;
    // Without an extension saying so the evidence must be strong: several rows with the same number of
    // columns (80% of them; a byte order mark, which marks data exported by a program, lowers this to 2
    // rows and 60%) and fields that are not sentences.
    let (min_rows, percent) = if relaxed { (2, 6) } else { (3, 8) };
    if agree < min_rows || agree * 10 < total * percent {
        return None;
    }
    let sample: String = text.chars().take(SNIFF_CHARS).collect();
    let rows = parse(&sample, d, SNIFF_ROWS, u64::MAX, None).rows;
    let fields = rows.iter().flatten().filter(|f| has_text(f));
    let (mut filled, mut wordy) = (0usize, 0usize);
    for f in fields {
        filled += 1;
        wordy += (f.split_whitespace().count() >= 4) as usize;
    }
    (wordy * 4 <= filled).then_some(d)
}

pub(super) fn read(
    text: &str,
    forced: Option<InputFormat>,
    relaxed: bool,
    opts: &Options,
) -> Result<Option<Document>> {
    let delim = match forced {
        Some(InputFormat::Tsv) => '\t',
        Some(_) => sniff(text).map_or(',', |s| s.0),
        None => match detect(text, relaxed) {
            Some(d) => d,
            None => return Ok(None),
        },
    };
    let kind = if delim == '\t' {
        DocKind::Tsv
    } else {
        DocKind::Csv
    };
    let p = parse(
        text,
        delim,
        usize::MAX,
        opts.limits.max_cells,
        opts.deadline,
    );
    if p.timed_out {
        return Err(error::timeout());
    }
    let mut warnings = Vec::new();
    if p.cut_cells {
        warnings.push(format!(
            "Read only the first {} cells; the rest of the file was cut off",
            opts.limits.max_cells
        ));
    }
    if p.cut_cols {
        warnings.push(format!("Rows are cut off at {MAX_COLS} columns"));
    }
    let mut blocks = Vec::new();
    if let Some(mut t) = table(p.rows, None, 1) {
        t.right_cols = numeric_columns(&t.rows);
        blocks.push(t);
    }
    Ok(Some(Document {
        kind,
        pages: vec![Page {
            number: 1,
            title: None,
            blocks,
        }],
        warnings,
    }))
}

/// The cells of delimited text as a one-sheet grid (1-based row and column), for comparing files. `None`
/// when the text is not a table.
pub(super) fn grid(
    text: &str,
    forced: Option<InputFormat>,
    relaxed: bool,
    opts: &Options,
) -> Result<Option<(DocKind, crate::xlsx::SheetGrid)>> {
    let delim = match forced {
        Some(InputFormat::Tsv) => '\t',
        Some(_) => sniff(text).map_or(',', |s| s.0),
        None => match detect(text, relaxed) {
            Some(d) => d,
            None => return Ok(None),
        },
    };
    let kind = if delim == '\t' {
        DocKind::Tsv
    } else {
        DocKind::Csv
    };
    let p = parse(
        text,
        delim,
        usize::MAX,
        opts.limits.max_cells,
        opts.deadline,
    );
    if p.timed_out {
        return Err(error::timeout());
    }
    if p.cut_cells {
        return Err(error::too_large(format!(
            "The file has more than {} cells; raise the cell limit to compare it",
            opts.limits.max_cells
        )));
    }
    let mut cells = crate::xlsx::Cells::new();
    for (r, row) in p.rows.into_iter().enumerate() {
        for (c, v) in row.into_iter().enumerate() {
            if v.is_empty() {
                continue;
            }
            cells.insert(
                (r as u32 + 1, c as u32 + 1),
                crate::xlsx::GridCell {
                    value: v,
                    formula: None,
                },
            );
        }
    }
    cells.finish();
    Ok(Some((
        kind,
        crate::xlsx::SheetGrid {
            name: "Sheet1".into(),
            state: crate::xlsx::SheetState::Visible,
            cells,
        },
    )))
}

/// Columns whose body cells (the first row is the header) are all numbers, with at least one number.
pub(crate) fn numeric_columns(rows: &Option<Vec<Vec<String>>>) -> Vec<bool> {
    let Some(rows) = rows else {
        return Vec::new();
    };
    let width = rows.first().map_or(0, Vec::len);
    (0..width)
        .map(|j| {
            let mut numbers = 0usize;
            for r in rows.iter().skip(1) {
                let c = r.get(j).map_or("", String::as_str);
                if !has_text(c) {
                    continue;
                }
                if !is_number(c) {
                    return false;
                }
                numbers += 1;
            }
            numbers > 0
        })
        .collect()
}

/// A number as people write it: sign, digits in any script, group and decimal separators, currency
/// symbols and a percent sign around it.
fn is_number(s: &str) -> bool {
    let t = s.trim_matches(|c: char| c.is_whitespace() || "$€£¥%".contains(c) || c == '٪');
    let t = t.trim_start_matches(['+', '-', '\u{2212}']);
    let t = t
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .unwrap_or(t);
    let mut digits = 0usize;
    for c in t.chars() {
        if is_digit(c) {
            digits += 1;
        } else if !matches!(
            c,
            '.' | ',' | '\'' | '٫' | '٬' | ' ' | '\u{a0}' | '\u{202f}'
        ) {
            return false;
        }
    }
    digits > 0
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn rows(text: &str, d: char) -> Vec<Vec<String>> {
        parse(text, d, usize::MAX, u64::MAX, None).rows
    }

    #[test]
    fn quotes_newlines_and_ragged_rows() {
        let r = rows("a,\"b,\"\"x\"\"\nline\",c\r\n1,2\n\n3,4,5,6", ',');
        assert_eq!(r.first().map(Vec::len), Some(3));
        assert_eq!(r[0][1], "b,\"x\"\nline");
        assert_eq!(r[1].len(), 2);
        assert_eq!(r[3].len(), 4);
    }

    #[test]
    fn unterminated_quote_runs_to_the_end() {
        let r = rows("a,\"b\nc,d", ',');
        assert_eq!(r, vec![vec!["a".to_string(), "b\nc,d".to_string()]]);
    }

    #[test]
    fn sniffs_each_delimiter() {
        for (text, d) in [
            ("a,b,c\n1,2,3\n4,5,6", ','),
            ("a;b;c\n1;2,5;3\n4;5;6", ';'),
            ("a\tb\tc\n1\t2\t3\n4\t5\t6", '\t'),
            ("a|b|c\n1|2|3\n4|5|6", '|'),
        ] {
            assert_eq!(sniff(text).map(|s| s.0), Some(d), "{text}");
        }
    }

    #[test]
    fn prose_is_not_a_table() {
        assert!(
            sniff("Hello, world.\nThis is a sentence, with a comma, or two.\nAnd one more")
                .is_none_or(|(_, a, t)| a < 2 || a * 10 < t * 6)
        );
    }

    #[test]
    fn numbers() {
        for s in [
            "12", "-3.5", "1,250.00", "12%", "$ 4", "١٢٣", "1 000,5", "(4)",
        ] {
            assert!(is_number(s), "{s}");
        }
        for s in ["abc", "12a", "", "-", "."] {
            assert!(!is_number(s), "{s}");
        }
    }
}
