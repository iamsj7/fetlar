//! Searching: the query is analyzed exactly like the indexed text, hits are grouped by file, and each hit
//! shows the line that matched with the matching words marked.

use crate::analyzer::{fold_word, FetlarTokenizer};
use crate::error::{Error, Result};
use crate::store::{open_tantivy, Fields};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::tokenizer::{TokenStream, Tokenizer};
use tantivy::{Index, TantivyDocument, Term};

/// Characters of a snippet around the match.
const SNIPPET_CHARS: usize = 200;
/// A longer query is refused: it is a mistake, or an attempt to make the search slow.
const MAX_QUERY_BYTES: usize = 1024;
const MAX_QUERY_WORDS: usize = 64;

#[derive(Debug, Clone)]
pub struct SearchOptions {
    /// Most files returned.
    pub limit: usize,
    /// Most locations shown for one file.
    pub per_file: usize,
    /// Only these file kinds (`docx`, `xlsx`, ...); empty means all.
    pub types: Vec<String>,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            limit: 20,
            per_file: 3,
            types: Vec::new(),
        }
    }
}

/// One place in a file that matched.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocationHit {
    /// Sheet name, slide, or the section heading.
    pub location: String,
    /// The matching line (shortened around the match).
    pub snippet: String,
    /// Byte ranges `[start, end)` of the matching words inside `snippet`.
    pub highlights: Vec<[usize; 2]>,
    /// Position of the place in the file (document order).
    pub ordinal: u64,
    pub score: f32,
    /// Spreadsheets: the first cell that matched, when its address is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<CellHit>,
}

/// The cell of a spreadsheet that matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellHit {
    pub sheet: String,
    /// `C14`.
    pub address: String,
    /// `Budget!C14` (the sheet name is quoted when Excel needs it).
    pub reference: String,
    /// Other cells of the same sheet section that match too.
    pub more: u32,
    /// Where the cell is in the sheet as Fetlar reads it (blank rows and columns are left out there, so the
    /// address cannot be counted to): missing for a place indexed before this was kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<TablePlace>,
}

/// A cell's place in the read sheet: the table block on the sheet's page, the row in it (0 is the first row,
/// the header) and the column in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TablePlace {
    pub block: u32,
    pub row: u32,
    pub col: u32,
}

/// A file with its best locations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileHit {
    pub path: String,
    pub kind: String,
    pub folder: String,
    /// Modified time, milliseconds since the Unix epoch.
    pub modified_ms: i64,
    pub size: u64,
    pub score: f32,
    pub hits: Vec<LocationHit>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SearchResults {
    pub query: String,
    pub files: Vec<FileHit>,
}

/// Search the index in `dir`. [`Error::NoIndex`] when there is none.
pub fn search(dir: &Path, query: &str, opts: &SearchOptions) -> Result<SearchResults> {
    let Some((index, f)) = open_tantivy(dir)? else {
        return Err(Error::NoIndex(format!(
            "there is no search index yet ({}); add a folder with `fetlar index add <folder>`",
            dir.display()
        )));
    };
    search_in(&index, &f, query, opts)
}

pub(crate) fn search_in(
    index: &Index,
    f: &Fields,
    query: &str,
    opts: &SearchOptions,
) -> Result<SearchResults> {
    let n_words = crate::analyzer::words(query).len();
    if n_words == 0 {
        return Err(Error::Usage("nothing to search for".into()));
    }
    if query.len() > MAX_QUERY_BYTES || n_words > MAX_QUERY_WORDS {
        return Err(Error::Usage(format!(
            "the query is too long (at most {MAX_QUERY_BYTES} bytes and {MAX_QUERY_WORDS} words)"
        )));
    }
    let types = crate::store::parse_types(&opts.types)?;
    // Each word is searched in its stemmed and in its exact form; the exact spelling ranks higher.
    let mut parser = QueryParser::for_index(
        index,
        vec![f.text, f.text_exact, f.location, f.location_exact],
    );
    parser.set_conjunction_by_default();
    parser.set_field_boost(f.text_exact, 2.0);
    parser.set_field_boost(f.location, 2.0);
    parser.set_field_boost(f.location_exact, 4.0);
    let (user, _ignored) = parser.parse_query_lenient(&crate::analyzer::expand_query(query));
    let full: Box<dyn Query> = if types.is_empty() {
        user.box_clone()
    } else {
        let kinds: Vec<(Occur, Box<dyn Query>)> = types
            .iter()
            .map(|t| {
                (
                    Occur::Should,
                    Box::new(TermQuery::new(
                        Term::from_field_text(f.kind, t),
                        IndexRecordOption::Basic,
                    )) as Box<dyn Query>,
                )
            })
            .collect();
        Box::new(BooleanQuery::new(vec![
            (Occur::Must, user.box_clone()),
            (Occur::Must, Box::new(BooleanQuery::new(kinds))),
        ]))
    };
    let mut wanted: HashSet<String> = HashSet::new();
    user.query_terms(&mut |t, _| {
        if [f.text, f.text_exact, f.location, f.location_exact].contains(&t.field()) {
            if let Some(s) = t.value().as_str() {
                wanted.insert(s.to_string());
            }
        }
    });

    let reader = index.reader()?;
    let searcher = reader.searcher();
    let fetch = opts
        .limit
        .max(1)
        .saturating_mul(opts.per_file.max(1))
        .saturating_mul(8)
        .clamp(100, 5000);
    let top = searcher.search(&*full, &TopDocs::with_limit(fetch).order_by_score())?;

    // Every hit is collected first and ranked after, so the order does not depend on how the index happens
    // to list documents of equal score.
    let mut files: HashMap<String, FileHit> = HashMap::new();
    for (score, addr) in top {
        let doc: TantivyDocument = searcher.doc(addr)?;
        let text_of = |field| doc.get_first(field).and_then(|v| v.as_str()).unwrap_or("");
        let path = text_of(f.path).to_string();
        let hit = {
            let (snippet, highlights) = snippet_of(text_of(f.text), &wanted);
            let cell = (!text_of(f.cells).is_empty())
                .then(|| cell_of(text_of(f.text), text_of(f.cells), &wanted))
                .flatten();
            LocationHit {
                cell,
                location: text_of(f.location).to_string(),
                snippet,
                highlights,
                score,
                ordinal: doc
                    .get_first(f.ordinal)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            }
        };
        let file = files.entry(path.clone()).or_insert_with(|| FileHit {
            path,
            kind: text_of(f.kind).to_string(),
            folder: text_of(f.folder).to_string(),
            modified_ms: doc.get_first(f.mtime).and_then(|v| v.as_i64()).unwrap_or(0),
            size: doc.get_first(f.size).and_then(|v| v.as_u64()).unwrap_or(0),
            score,
            hits: Vec::new(),
        });
        // A file ranks by its best place.
        if score > file.score {
            file.score = score;
        }
        file.hits.push(hit);
    }
    let per_file = opts.per_file.max(1);
    let mut ranked: Vec<FileHit> = files.into_values().collect();
    for file in &mut ranked {
        // The best places of a file (a tie goes to the earlier place), shown in document order.
        file.hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.ordinal.cmp(&b.ordinal))
                .then_with(|| a.location.cmp(&b.location))
        });
        file.hits.truncate(per_file);
        file.hits.sort_by(|a, b| {
            a.ordinal
                .cmp(&b.ordinal)
                .then_with(|| a.location.cmp(&b.location))
        });
    }
    // Files rank by relevance; equal scores go by path, so the order is the same every time.
    ranked.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
    });
    ranked.truncate(opts.limit.max(1));
    Ok(SearchResults {
        query: query.to_string(),
        files: ranked,
    })
}

/// The line of `text` with the most query words, cut to a window around the first match, and the byte
/// ranges of the matching words in it.
pub(crate) fn snippet_of(text: &str, wanted: &HashSet<String>) -> (String, Vec<[usize; 2]>) {
    let Some((_, line, ranges)) = best_line(text, wanted) else {
        let first = text.lines().next().unwrap_or("");
        return (window(first, &[]).0, Vec::new());
    };
    window(line, &ranges)
}

/// The first cell of the line the snippet shows that has a query word, and how many other cells of the
/// place match. `cells` is the stored address list (see [`crate::extract::CELLS_HELP`]).
pub(crate) fn cell_of(text: &str, cells: &str, wanted: &HashSet<String>) -> Option<CellHit> {
    let mut addr_lines = cells.split('\n');
    let sheet = addr_lines.next()?.to_string();
    let addrs: Vec<&str> = addr_lines.collect();
    let (best, _, _) = best_line(text, wanted)?;
    let mut found: Vec<(usize, String, Option<TablePlace>)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Some((row, rest)) = addrs.get(i).and_then(|a| a.split_once(':')) else {
            continue;
        };
        let (cols, at) = rest
            .split_once('@')
            .map_or((rest, None), |(c, p)| (c, Some(p)));
        let at = at
            .and_then(|p| p.split_once('.'))
            .and_then(|(b, r)| Some((b.parse::<u32>().ok()?, r.parse::<u32>().ok()?)));
        let cols: Vec<&str> = cols.split(',').collect();
        let pieces: Vec<&str> = line.split(" | ").collect();
        if pieces.len() != cols.len() {
            continue;
        }
        for (n, (piece, col)) in pieces.iter().zip(&cols).enumerate() {
            if *col != "-" && !matches_in(piece, wanted).is_empty() {
                let place = at.and_then(|(block, row)| {
                    Some(TablePlace {
                        block,
                        row,
                        col: u32::try_from(n).ok()?,
                    })
                });
                found.push((i, format!("{col}{row}"), place));
            }
        }
    }
    let first = found
        .iter()
        .find(|(i, _, _)| *i == best)
        .or_else(|| found.first())?;
    let address = first.1.clone();
    let place = first.2;
    Some(CellHit {
        place,
        reference: format!("{}!{address}", quote_sheet(&sheet)),
        more: u32::try_from(found.len().saturating_sub(1)).unwrap_or(u32::MAX),
        address,
        sheet,
    })
}

/// A sheet name as Excel writes it in a reference: quoted unless it is plain letters, digits and `_`.
pub fn quote_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && !looks_like_cell(name);
    if plain {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// `A1`, `XFD100`, `R1C1`-like names would read as cell references.
fn looks_like_cell(name: &str) -> bool {
    let letters = name.chars().take_while(char::is_ascii_alphabetic).count();
    let rest = name.get(letters..).unwrap_or("");
    (1..=3).contains(&letters) && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// The line (its number, text and matching ranges) with the most query words.
fn best_line<'a>(
    text: &'a str,
    wanted: &HashSet<String>,
) -> Option<(usize, &'a str, Vec<[usize; 2]>)> {
    let mut best: Option<(usize, usize, &str, Vec<[usize; 2]>)> = None;
    for (i, line) in text.lines().enumerate() {
        let ranges = matches_in(line, wanted);
        let distinct = ranges.len();
        if distinct > 0 && best.as_ref().is_none_or(|b| distinct > b.0) {
            best = Some((distinct, i, line, ranges));
        }
    }
    best.map(|(_, i, line, ranges)| (i, line, ranges))
}

/// Byte ranges of the words of `line` that are query words (adjacent ones are joined).
fn matches_in(line: &str, wanted: &HashSet<String>) -> Vec<[usize; 2]> {
    let mut t = FetlarTokenizer::default();
    let mut s = t.token_stream(line);
    let mut out: Vec<[usize; 2]> = Vec::new();
    while let Some(tok) = s.next() {
        let exact = line
            .get(tok.offset_from..tok.offset_to)
            .map(fold_word)
            .unwrap_or_default();
        if wanted.contains(&tok.text) || wanted.contains(&exact) {
            match out.last_mut() {
                // Only whitespace between: one highlight for a matched phrase.
                Some(last)
                    if line
                        .get(last[1]..tok.offset_from)
                        .is_some_and(|gap| !gap.is_empty() && gap.trim().is_empty()) =>
                {
                    last[1] = tok.offset_to;
                }
                _ => out.push([tok.offset_from, tok.offset_to]),
            }
        }
    }
    out
}

/// A window of about [`SNIPPET_CHARS`] characters of `line` that starts a little before the first match.
fn window(line: &str, ranges: &[[usize; 2]]) -> (String, Vec<[usize; 2]>) {
    let line = line.trim_end();
    if line.chars().count() <= SNIPPET_CHARS {
        return (line.to_string(), ranges.to_vec());
    }
    let first = ranges.first().map_or(0, |r| r[0]);
    // Start about a quarter of the window before the match, on a character boundary at a word start.
    let back = SNIPPET_CHARS / 4;
    let mut start = first;
    for (n, (i, _)) in line
        .char_indices()
        .rev()
        .skip_while(|(i, _)| *i >= first)
        .enumerate()
    {
        start = i;
        if n >= back {
            break;
        }
    }
    if let Some(sp) = line
        .get(start..first)
        .and_then(|s| s.find(char::is_whitespace))
    {
        if start > 0 {
            start += sp + 1;
        }
    }
    let rest = line.get(start..).unwrap_or("");
    let end = rest
        .char_indices()
        .nth(SNIPPET_CHARS)
        .map_or(line.len(), |(i, _)| start + i);
    let body = line.get(start..end).unwrap_or("");
    let lead = if start > 0 { "…" } else { "" };
    let tail = if end < line.len() { "…" } else { "" };
    let shift = lead.len();
    let out = format!("{lead}{body}{tail}");
    let marks = ranges
        .iter()
        .filter(|r| r[0] >= start && r[1] <= end)
        .map(|r| [r[0] - start + shift, r[1] - start + shift])
        .collect();
    (out, marks)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn set(words: &[&str]) -> HashSet<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn best_line_and_highlight() {
        let (s, h) = snippet_of(
            "alpha beta\nnet 30 days payment\nzzz",
            &set(&["payment", "30"]),
        );
        assert_eq!(s, "net 30 days payment");
        let marked: Vec<&str> = h.iter().map(|r| &s[r[0]..r[1]]).collect();
        assert_eq!(marked, ["30", "payment"]);
    }

    #[test]
    fn adjacent_words_join_into_one_highlight() {
        let (s, h) = snippet_of("the payment terms apply", &set(&["payment", "terms"]));
        assert_eq!(h.len(), 1);
        assert_eq!(&s[h[0][0]..h[0][1]], "payment terms");
    }

    #[test]
    fn long_lines_are_cut_around_the_match() {
        let line = format!("{} needle {}", "word ".repeat(200), "word ".repeat(200));
        let (s, h) = snippet_of(&line, &set(&["needle"]));
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.chars().count() < SNIPPET_CHARS + 4);
        assert_eq!(&s[h[0][0]..h[0][1]], "needle");
    }

    #[test]
    fn highlights_use_the_original_spelling() {
        let (s, h) = snippet_of("المدة: ٦٠ يوماً", &set(&["60"]));
        assert_eq!(&s[h[0][0]..h[0][1]], "٦٠");
    }

    #[test]
    fn sheet_names_are_quoted_like_excel() {
        assert_eq!(quote_sheet("Budget"), "Budget");
        assert_eq!(quote_sheet("My Sheet"), "'My Sheet'");
        assert_eq!(quote_sheet("Q1"), "'Q1'");
        assert_eq!(quote_sheet("2024"), "'2024'");
        assert_eq!(quote_sheet("It's"), "'It''s'");
        assert_eq!(quote_sheet("الميزانية"), "الميزانية");
    }

    #[test]
    fn the_cell_keeps_its_place_in_the_read_sheet() {
        let text = "Item | Note\nrent | paid\ntelephone | invoice\nphone | invoice";
        // The read sheet left out blank rows, so rows 1, 2, 7 and 9 are table rows 0 to 3.
        let cells = "S\n1:A,B@0.0\n2:A,B@0.1\n7:A,C@0.2\n9:A,B@0.3";
        let hit = cell_of(text, cells, &set(&["phone"])).unwrap();
        assert_eq!(hit.address, "A9");
        assert_eq!(
            hit.place,
            Some(TablePlace {
                block: 0,
                row: 3,
                col: 0
            })
        );
        let hit = cell_of(text, cells, &set(&["invoice"])).unwrap();
        assert_eq!(hit.address, "C7");
        assert_eq!(
            hit.place,
            Some(TablePlace {
                block: 0,
                row: 2,
                col: 1
            })
        );
        // A place indexed before the table place was kept has an address only.
        let old = cell_of(text, "S\n1:A,B\n2:A,B\n7:A,C\n9:A,B", &set(&["paid"])).unwrap();
        assert_eq!((old.address.as_str(), old.place), ("B2", None));
    }

    #[test]
    fn first_matching_cell_and_the_count_of_the_rest() {
        let text = "Item | Note\nrent | paid\ntravel | invoice\nphone | invoice";
        let cells = "S\n1:A,B\n2:A,B\n3:A,B\n4:A,B";
        let hit = cell_of(text, cells, &set(&["invoice"])).unwrap();
        assert_eq!((hit.address.as_str(), hit.more), ("B3", 1));
        // A line whose cells do not line up with the addresses is ignored, not guessed.
        let hit = cell_of(text, "S\n1:A\n2:A,B", &set(&["paid"])).unwrap();
        assert_eq!(hit.address, "B2");
        assert!(cell_of(text, "S\n1:A", &set(&["paid"])).is_none());
    }

    #[test]
    fn identical_rows_resolve_to_their_own_address_and_place() {
        // Rows 2, 4 and 5 are the same line; the hit is the first of them, with its own row in the sheet.
        let text = "Item | Note\nFee | late\nFee | late\nFee | late\nZed | late";
        let cells = "S\n1:A,B@0.0\n2:A,B@0.1\n4:A,B@1.0\n5:A,B@1.1\n6:A,B@1.2";
        let hit = cell_of(text, cells, &set(&["fee"])).unwrap();
        assert_eq!(hit.address, "A2");
        assert_eq!(hit.more, 2);
        let place = hit.place.unwrap();
        assert_eq!((place.block, place.row), (0, 1));
        // A word of the line after the twins is its own line, not theirs.
        let hit = cell_of(text, cells, &set(&["zed"])).unwrap();
        assert_eq!(hit.address, "A6");
        assert_eq!(hit.place.map(|p| (p.block, p.row)), Some((1, 2)));
    }
}
