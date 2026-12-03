//! Matching text across the runs of a paragraph, and cutting runs at the match boundaries. Shared by Word
//! and PowerPoint: a paragraph is a list of runs, each with its text, and places that nothing can cross
//! (a picture, a tab, a field code).

/// One item of a paragraph, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunText<'a> {
    /// A run of visible text.
    Text(&'a str),
    /// Something a match cannot cross.
    Barrier,
}

/// A match: from `start_off` bytes into run `start_run` to `end_off` bytes into run `end_run` (exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub start_run: usize,
    pub start_off: usize,
    pub end_run: usize,
    pub end_off: usize,
}

const BARRIER: char = '\u{0}';

/// The visible text of the runs, with a barrier as one NUL character.
pub(crate) fn joined(runs: &[RunText]) -> String {
    let mut s = String::new();
    for r in runs {
        match r {
            RunText::Text(t) => s.push_str(t),
            RunText::Barrier => s.push(BARRIER),
        }
    }
    s
}

/// Every non-overlapping match of `needle` (exact, case-sensitive), left to right. A match never crosses a
/// barrier. An empty needle matches nothing.
pub(crate) fn find_in_runs(runs: &[RunText], needle: &str) -> Vec<Span> {
    if needle.is_empty() || needle.contains(BARRIER) {
        return Vec::new();
    }
    let hay = joined(runs);
    if !hay.contains(needle) {
        return Vec::new();
    }
    let mut starts = Vec::with_capacity(runs.len());
    let mut at = 0usize;
    for r in runs {
        starts.push(at);
        at += match r {
            RunText::Text(t) => t.len(),
            RunText::Barrier => BARRIER.len_utf8(),
        };
    }
    let run_of = |byte: usize| -> usize {
        match starts.binary_search(&byte) {
            Ok(i) => {
                // Several empty runs can start at the same byte: the last one with this start holds it.
                let mut i = i;
                while starts.get(i + 1) == Some(&byte) {
                    i += 1;
                }
                i
            }
            Err(i) => i.saturating_sub(1),
        }
    };
    hay.match_indices(needle)
        .map(|(s, m)| {
            let e = s + m.len();
            let sr = run_of(s);
            let er = run_of(e - 1);
            Span {
                start_run: sr,
                start_off: s - starts.get(sr).copied().unwrap_or(0),
                end_run: er,
                end_off: e - starts.get(er).copied().unwrap_or(0),
            }
        })
        .collect()
}

/// One piece of a run after cutting at the match boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Text outside every match.
    Keep(String),
    /// The part of match `span` inside this run. `first` and `last` say whether the match starts and ends
    /// in this run.
    Hit {
        text: String,
        span: usize,
        first: bool,
        last: bool,
    },
}

/// Cut run `idx` (its text `text`) at the boundaries of the spans that touch it. `None` when none does.
pub(crate) fn pieces(text: &str, idx: usize, spans: &[Span]) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut touched = false;
    for (k, s) in spans.iter().enumerate() {
        if idx < s.start_run || idx > s.end_run {
            continue;
        }
        touched = true;
        let from = if idx == s.start_run { s.start_off } else { 0 };
        let to = if idx == s.end_run {
            s.end_off
        } else {
            text.len()
        };
        let (Some(from), Some(to)) = (
            Some(from).filter(|f| text.is_char_boundary(*f)),
            Some(to).filter(|t| text.is_char_boundary(*t)),
        ) else {
            return None;
        };
        if cursor < from {
            out.push(Piece::Keep(text.get(cursor..from)?.to_string()));
        }
        out.push(Piece::Hit {
            text: text.get(from..to)?.to_string(),
            span: k,
            first: idx == s.start_run,
            last: idx == s.end_run,
        });
        cursor = to;
    }
    if !touched {
        return None;
    }
    if cursor < text.len() {
        out.push(Piece::Keep(text.get(cursor..)?.to_string()));
    }
    Some(out)
}

/// The text of run `idx` after an untracked replacement: the new text goes where the match starts, the rest
/// of the match goes. An empty result means the run is gone.
pub(crate) fn plain(text: &str, idx: usize, spans: &[Span], with: &str) -> Option<String> {
    let ps = pieces(text, idx, spans)?;
    let mut s = String::new();
    for p in ps {
        match p {
            Piece::Keep(t) => s.push_str(&t),
            Piece::Hit { first, .. } => {
                if first {
                    s.push_str(with);
                }
            }
        }
    }
    Some(s)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn find_spans_three_runs() {
        let runs = [
            RunText::Text("Pay"),
            RunText::Text("ment "),
            RunText::Text("due"),
        ];
        let spans = find_in_runs(&runs, "ment due");
        assert_eq!(
            spans,
            vec![Span {
                start_run: 1,
                start_off: 0,
                end_run: 2,
                end_off: 3
            }]
        );
        assert_eq!(
            find_in_runs(&runs, "Payment"),
            vec![Span {
                start_run: 0,
                start_off: 0,
                end_run: 1,
                end_off: 4
            }]
        );
    }

    #[test]
    fn barriers_stop_matches() {
        let runs = [RunText::Text("ab"), RunText::Barrier, RunText::Text("cd")];
        assert!(find_in_runs(&runs, "bc").is_empty());
        assert_eq!(find_in_runs(&runs, "cd").len(), 1);
    }

    #[test]
    fn matches_do_not_overlap_and_are_exact() {
        let runs = [RunText::Text("aaaa")];
        assert_eq!(find_in_runs(&runs, "aa").len(), 2);
        assert!(find_in_runs(&runs, "AA").is_empty());
        assert!(find_in_runs(&runs, "").is_empty());
    }

    #[test]
    fn arabic_text_is_matched_as_stored() {
        let runs = [RunText::Text("مرحبا "), RunText::Text("بالعالم")];
        let s = find_in_runs(&runs, "بالعالم");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].start_run, 1);
    }

    #[test]
    fn plain_replacement_keeps_the_ends() {
        let spans = [Span {
            start_run: 0,
            start_off: 2,
            end_run: 1,
            end_off: 1,
        }];
        assert_eq!(plain("abcd", 0, &spans, "X").unwrap(), "abX");
        assert_eq!(plain("efgh", 1, &spans, "X").unwrap(), "fgh");
        assert_eq!(plain("zz", 2, &spans, "X"), None);
    }
}
