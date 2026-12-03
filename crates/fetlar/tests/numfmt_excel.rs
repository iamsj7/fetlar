//! Number formats checked against Microsoft Excel for Mac: every line of `fixtures/numfmt_excel.tsv` is
//! `value <TAB> format code <TAB> the text Excel shows for that value in a cell with that format`.
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::numfmt::format_number;

#[test]
fn matches_excel() {
    check(include_str!("fixtures/numfmt_excel.tsv"), 5000);
}

#[test]
fn numbers_match_excel() {
    check(include_str!("fixtures/numfmt_excel_numbers.tsv"), 1000);
}

#[test]
fn general_matches_excel() {
    check(include_str!("fixtures/numfmt_excel_general.tsv"), 800);
}

/// Conditions, digit patterns with literals, engineering notation, fraction limits, out-of-range dates,
/// `B1`, the system date and time, and the 16th-digit ties: see `tools/numfmt-oracle/mk_fixtures.py`.
#[test]
fn conditions_patterns_and_limits_match_excel() {
    check(include_str!("fixtures/numfmt_excel_more.tsv"), 1500);
}

/// The 1904 date system: negative dates, the last date, Hijri dates and the system date.
#[test]
fn date1904_matches_excel() {
    check_with(include_str!("fixtures/numfmt_excel_1904.tsv"), 100, true);
}

fn check(table: &str, at_least: usize) {
    check_with(table, at_least, false);
}

fn check_with(table: &str, at_least: usize, date1904: bool) {
    let mut checked = 0;
    let mut wrong = Vec::new();
    for line in table.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(v), Some(code), Some(expected)) = (parts.next(), parts.next(), parts.next())
        else {
            panic!("bad line: {line:?}");
        };
        let v: f64 = v
            .parse()
            .unwrap_or_else(|_| panic!("bad value in {line:?}"));
        let got = format_number(v, code, date1904);
        checked += 1;
        if got != expected {
            wrong.push((
                code.to_string(),
                format!("{v:?} {code:?}: Excel {expected:?}, Fetlar {got:?}"),
            ));
        }
    }
    assert!(checked > at_least, "fixture too small: {checked}");
    // Show a few lines per format code.
    let mut shown: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let report: Vec<&str> = wrong
        .iter()
        .filter(|(code, _)| {
            let n = shown.entry(code.as_str()).or_insert(0);
            *n += 1;
            *n <= 2000
        })
        .map(|(_, line)| line.as_str())
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ from Excel:\n{}",
        wrong.len(),
        report.into_iter().take(400).collect::<Vec<_>>().join("\n")
    );
}
