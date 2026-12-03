//! `fetlar diff OLD NEW`: output and exit codes (0 identical, 1 different, 2 error).
// Test code: panicking on a failed expectation is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::write::docx::{DocxOptions, DocxWriter, ParaFormat, RunFormat};
use fetlar::write::xlsx::{SheetOptions, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
mod common;

use common::TempDir;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fetlar(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("diff")
        .args(args)
        .output()
        .expect("run fetlar")
}

fn scratch(name: &str) -> TempDir {
    TempDir::at(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name))
}

fn docx(dir: &Path, name: &str, days: &str) -> PathBuf {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    w.heading(1, "4.2 Payment terms").unwrap();
    w.text_paragraph(
        &ParaFormat::new(),
        &format!("Payment within {days} days of invoice."),
        &RunFormat::new(),
    )
    .unwrap();
    let p = dir.join(name);
    std::fs::write(&p, w.finish().unwrap()).unwrap();
    p
}

fn xlsx(dir: &Path, name: &str) -> PathBuf {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("a"), Cell::Int(1)]).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, w.finish().unwrap()).unwrap();
    p
}

#[test]
fn identical_files_exit_0_with_no_output() {
    let d = scratch("diff_same");
    let (a, b) = (docx(&d, "a.docx", "30"), docx(&d, "b.docx", "30"));
    let o = fetlar(&[&a, &b]);
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty());
}

#[test]
fn different_files_exit_1_and_print_the_change() {
    let d = scratch("diff_changed");
    let (a, b) = (docx(&d, "a.docx", "30"), docx(&d, "b.docx", "60"));
    let o = fetlar(&[&a, &b]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(o.stdout).unwrap(),
        "§4.2 Payment terms\n- Payment within 30 days of invoice.\n+ Payment within 60 days of invoice.\n\n1 change: 1 edited\n"
    );
    let j = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["diff", "--format", "json", "--compact"])
        .args([&a, &b])
        .output()
        .unwrap();
    assert_eq!(j.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&j.stdout).unwrap();
    assert_eq!(v["kind"], "docx");
    assert_eq!(v["changes"][0]["kind"], "edited");
}

#[test]
fn mixed_kinds_and_bad_input_exit_2() {
    let d = scratch("diff_errors");
    let (a, x) = (docx(&d, "a.docx", "30"), xlsx(&d, "a.xlsx"));
    let o = fetlar(&[&a, &x]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("docx") && err.contains("xlsx"), "{err}");
    let o = fetlar(&[&a, &d.join("missing.docx")]);
    assert_eq!(o.status.code(), Some(2));
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("diff")
        .args(args)
        .output()
        .expect("run fetlar")
}

fn os(s: &Path) -> &std::ffi::OsStr {
    s.as_os_str()
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn csv_and_tsv_files_compare_cell_by_cell() {
    let d = scratch("diff_csv");
    let (a, b) = (
        write(&d, "a.csv", "name,qty\napple,3\npear,4\n"),
        write(&d, "b.csv", "name,qty\napple,3\npear,5\n"),
    );
    let o = fetlar(&[&a, &b]);
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8(o.stdout).unwrap();
    assert!(out.contains("B3") && out.contains("4 → 5"), "{out}");
    let (t1, t2) = (
        write(&d, "a.tsv", "name\tqty\napple\t3\n"),
        write(&d, "b.tsv", "name\tqty\napple\t3\n"),
    );
    assert_eq!(fetlar(&[&t1, &t2]).status.code(), Some(0));
    // CSV with TSV compares too.
    assert_eq!(fetlar(&[&a, &t2]).status.code(), Some(1));
}

#[test]
fn old_excel_files_compare() {
    let x =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/fetlar/tests/fixtures/xls/basic.xls");
    assert_eq!(fetlar(&[&x, &x]).status.code(), Some(0));
}

#[test]
fn a_pair_that_does_not_compare_says_which_do() {
    let d = scratch("diff_pairs");
    let (c, x) = (write(&d, "a.csv", "a,b\n1,2\n"), xlsx(&d, "a.xlsx"));
    let o = fetlar(&[&c, &x]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(
        err.contains("CSV") && err.contains("Excel") && err.contains("Files that compare"),
        "{err}"
    );
    assert!(!err.contains("bad zip"), "{err}");
    let t = write(&d, "notes.txt", "just some words, not a table");
    let o = fetlar(&[&t, &x]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!String::from_utf8(o.stderr).unwrap().contains("bad zip"));
}

#[test]
fn highlight_xlsx_writes_a_copy_and_still_reports_the_difference() {
    let d = scratch("diff_highlight");
    let (a, b) = (
        write(&d, "a.csv", "name,qty\napple,3\npear,4\n"),
        write(&d, "b.csv", "name,qty\napple,3\npear,5\nkiwi,1\n"),
    );
    let out = d.join("b (changes).xlsx");
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&out)]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8(o.stderr)
        .unwrap()
        .contains("cells marked"));
    let read = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg(&out)
        .output()
        .unwrap();
    assert!(read.status.success());
    let text = String::from_utf8(read.stdout).unwrap();
    assert!(text.contains("kiwi") && text.contains("Changes"), "{text}");
    // Sources are untouched.
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "name,qty\napple,3\npear,5\nkiwi,1\n"
    );
}

#[test]
fn output_files_never_replace_a_source_and_need_the_right_extension() {
    let d = scratch("diff_outputs_safe");
    let (a, b) = (xlsx(&d, "a.xlsx"), xlsx(&d, "b.xlsx"));
    let before = std::fs::read(&b).unwrap();
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&b)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8(o.stderr).unwrap().contains("overwrite"));
    assert_eq!(std::fs::read(&b).unwrap(), before);
    let o = run(&[os(&a), os(&b), "--report".as_ref(), os(&d.join("r.txt"))]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!d.join("r.txt").exists());
    // A hard link to a source is also refused.
    let link = d.join("link.xlsx");
    std::fs::hard_link(&b, &link).unwrap();
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&link)]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(std::fs::read(&b).unwrap(), before);
}

#[test]
fn report_writes_a_word_document_for_any_pair() {
    let d = scratch("diff_report");
    let (a, b) = (
        docx(&d, "contract v1.docx", "30"),
        docx(&d, "contract v2.docx", "60"),
    );
    let out = d.join("contract (comparison).docx");
    let o = run(&[os(&a), os(&b), "--report".as_ref(), os(&out)]);
    assert_eq!(o.status.code(), Some(1));
    let read = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg(&out)
        .output()
        .unwrap();
    let text = String::from_utf8(read.stdout).unwrap();
    for want in [
        "Comparison report",
        "contract v1.docx",
        "contract v2.docx",
        "4.2 Payment terms",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // Spreadsheets too, and identical files give a report that says so.
    let x = xlsx(&d, "x.xlsx");
    let rx = d.join("x.docx");
    let o = run(&[os(&x), os(&x), "--report".as_ref(), os(&rx)]);
    assert_eq!(o.status.code(), Some(0));
    let read = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg(&rx)
        .output()
        .unwrap();
    assert!(String::from_utf8(read.stdout)
        .unwrap()
        .contains("identical"));
}

#[test]
fn highlight_with_word_files_is_a_clear_error() {
    let d = scratch("diff_highlight_word");
    let (a, b) = (docx(&d, "a.docx", "30"), docx(&d, "b.docx", "60"));
    let o = run(&[
        os(&a),
        os(&b),
        "--highlight-xlsx".as_ref(),
        os(&d.join("o.xlsx")),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8(o.stderr)
        .unwrap()
        .contains("spreadsheets"));
    assert!(!d.join("o.xlsx").exists());
}

#[cfg(unix)]
#[test]
fn a_planted_symlink_is_never_followed_and_leaves_nothing_behind() {
    let d = scratch("diff_symlink");
    let (a, b) = (xlsx(&d, "a.xlsx"), xlsx(&d, "b.xlsx"));
    let victim = write(&d, "victim.txt", "keep me");
    // Every predictable name an older version could have used.
    for name in [
        format!(".out.xlsx.fetlar-{}.tmp", std::process::id()),
        ".out.xlsx.fetlar.tmp".to_string(),
        ".out.xlsx.tmp".to_string(),
    ] {
        std::os::unix::fs::symlink(&victim, d.join(name)).unwrap();
    }
    let out = d.join("out.xlsx");
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&out)]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
    assert!(out.is_file());
    // A destination that is itself a link to a source is refused too.
    let link = d.join("link.xlsx");
    std::os::unix::fs::symlink(&b, &link).unwrap();
    let before = std::fs::read(&b).unwrap();
    let o = run(&[os(&a), os(&b), "--report".as_ref(), os(&d.join("r.docx"))]);
    assert_eq!(o.status.code(), Some(0));
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&link)]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(std::fs::read(&b).unwrap(), before);
    let leftovers = std::fs::read_dir(&*d)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp") && !e.path().is_symlink())
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn the_same_file_by_another_path_is_refused() {
    let d = scratch("diff_samepath");
    let (a, b) = (xlsx(&d, "a.xlsx"), xlsx(&d, "b.xlsx"));
    let sneaky = d.join(".").join("b.xlsx");
    let before = std::fs::read(&b).unwrap();
    let o = run(&[os(&a), os(&b), "--highlight-xlsx".as_ref(), os(&sneaky)]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(std::fs::read(&b).unwrap(), before);
}

fn stdout_of(args: &[&std::ffi::OsStr]) -> String {
    String::from_utf8(run(args).stdout).unwrap()
}

#[test]
fn text_and_markdown_end_with_a_summary_line_for_every_format() {
    let d = scratch("diff_summary");
    // CSV: one edited cell, one added row.
    let (a, b) = (
        write(&d, "a.csv", "name,qty\napple,3\npear,4\n"),
        write(&d, "b.csv", "name,qty\napple,3\npear,5\nkiwi,1\n"),
    );
    let t = stdout_of(&[os(&a), os(&b)]);
    assert!(t.ends_with("\n\n2 changes: 1 edited, 1 added\n"), "{t}");
    let m = stdout_of(&[os(&a), os(&b), "-f".as_ref(), "md".as_ref()]);
    assert!(m.ends_with("\n\n2 changes: 1 edited, 1 added\n"), "{m}");
    // TSV too, and a single change is singular.
    let (t1, t2) = (
        write(&d, "a.tsv", "k\tv\nx\t1\n"),
        write(&d, "b.tsv", "k\tv\nx\t2\n"),
    );
    assert!(stdout_of(&[os(&t1), os(&t2)]).ends_with("\n1 change: 1 edited\n"));
    // Word.
    let (w1, w2) = (docx(&d, "a.docx", "30"), docx(&d, "b.docx", "60"));
    assert!(stdout_of(&[os(&w1), os(&w2)]).ends_with("\n1 change: 1 edited\n"));
    // Excel: .xlsx against .xlsx and the .xls fixture against an .xlsx.
    let x = xlsx(&d, "a.xlsx");
    let xls =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/fetlar/tests/fixtures/xls/basic.xls");
    let out = stdout_of(&[os(&xls), os(&x)]);
    let last = out.lines().last().unwrap();
    assert!(
        last.contains(" change") && last.contains(':'),
        "no summary: {out}"
    );
    // Identical files still print nothing.
    assert_eq!(stdout_of(&[os(&x), os(&x)]), "");
}

#[test]
fn json_keeps_its_fields_and_gains_a_summary_object() {
    let d = scratch("diff_summary_json");
    let (a, b) = (docx(&d, "a.docx", "30"), docx(&d, "b.docx", "60"));
    let out = stdout_of(&[
        os(&a),
        os(&b),
        "-f".as_ref(),
        "json".as_ref(),
        "--compact".as_ref(),
    ]);
    assert!(
        out.starts_with("{\"kind\":\"docx\",\"changes\":[{\"kind\":\"edited\""),
        "{out}"
    );
    assert!(
        out.trim_end().ends_with(
            "\"summary\":{\"total\":1,\"edited\":1,\"added\":0,\"removed\":0,\"moved\":0,\"formatting_changed\":0,\"sheets_renamed_or_hidden\":0}}"
        ),
        "{out}"
    );
}

#[test]
fn report_lang_ar_writes_a_right_to_left_arabic_report() {
    let d = scratch("diff_report_ar");
    let (a, b) = (
        docx(&d, "contract v1.docx", "30"),
        docx(&d, "contract v2.docx", "60"),
    );
    let out = d.join("ar.docx");
    let o = run(&[
        os(&a),
        os(&b),
        "--report".as_ref(),
        os(&out),
        "--lang".as_ref(),
        "ar".as_ref(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    let read = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg(&out)
        .output()
        .unwrap();
    let text = String::from_utf8(read.stdout).unwrap();
    assert!(text.contains("تقرير المقارنة"), "{text}");
    assert!(!text.contains("Comparison report"), "{text}");
    // --lang is about the report only.
    let o = run(&[os(&a), os(&b), "--lang".as_ref(), "ar".as_ref()]);
    assert_eq!(o.status.code(), Some(2));
    let o = run(&[
        os(&a),
        os(&b),
        "--report".as_ref(),
        os(&out),
        "--lang".as_ref(),
        "fr".as_ref(),
    ]);
    assert_eq!(o.status.code(), Some(2));
}
