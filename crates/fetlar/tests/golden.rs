//! Golden tests: every fixture's markdown, text and JSON must match the expected output exactly.
//!
//! The fixtures (tests/fixtures, built by build.py; all content fictional) exercise headings, real list
//! numbering, merged and nested tables, content controls, tracked changes, hidden text, footnotes, headers and
//! footers, number formats, hidden sheets and slides, right-to-left Arabic documents and speaker notes.
//! `<name>-lo.*` are the same documents re-saved by LibreOffice, which writes very different XML.
// Test and example code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::{read_path, Options, RenderOptions};
use std::path::{Path, PathBuf};

fn fixtures() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("docx" | "xlsx" | "pptx")
            )
        })
        .collect();
    v.sort();
    v
}

fn expected(doc: &Path, ext: &str) -> String {
    let mut p = doc.as_os_str().to_owned();
    p.push(ext);
    std::fs::read_to_string(PathBuf::from(p)).unwrap()
}

#[test]
fn golden_outputs() {
    let files = fixtures();
    assert!(files.len() >= 11, "fixtures missing");
    let ro = RenderOptions::default();
    let mut failures = Vec::new();
    for f in &files {
        let doc =
            read_path(f, &Options::default()).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let name = f.file_name().unwrap().to_string_lossy();
        if doc.to_markdown(&ro) != expected(f, ".md") {
            failures.push(format!("{name}: markdown"));
        }
        if doc.to_text(&ro) != expected(f, ".txt") {
            failures.push(format!("{name}: text"));
        }
        let got: serde_json::Value = serde_json::from_str(&doc.to_json(false)).unwrap();
        let want: serde_json::Value = serde_json::from_str(&expected(f, ".json")).unwrap();
        if got != want {
            failures.push(format!("{name}: json"));
        }
    }
    assert!(failures.is_empty(), "outputs differ: {failures:?}");
}

/// The writer forms give exactly the bytes of the String forms, with marks and formulas on too.
#[test]
fn written_outputs_match_the_strings() {
    let opts = Options {
        marks: true,
        formulas: true,
        ..Options::default()
    };
    for f in fixtures() {
        let doc = read_path(&f, &opts).unwrap();
        for ro in [
            RenderOptions::default(),
            RenderOptions {
                normalize: fetlar::Normalize::Llm,
                md_tables: fetlar::MdTables::Html,
                formulas: true,
            },
        ] {
            let mut w = Vec::new();
            doc.write_markdown(&ro, &mut w).unwrap();
            assert_eq!(w, doc.to_markdown(&ro).into_bytes(), "{}", f.display());
            let mut w = Vec::new();
            doc.write_text(&ro, &mut w).unwrap();
            assert_eq!(w, doc.to_text(&ro).into_bytes(), "{}", f.display());
        }
        for pretty in [false, true] {
            let mut w = Vec::new();
            doc.write_json(pretty, &mut w).unwrap();
            assert_eq!(w, doc.to_json(pretty).into_bytes(), "{}", f.display());
        }
    }
}

#[test]
fn rejects_legacy_and_garbage() {
    let ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0, 0, 0];
    assert!(fetlar::read_bytes(ole, &Options::default()).is_err());
    assert!(fetlar::read_bytes(b"not a zip at all".to_vec(), &Options::default()).is_err());
    assert!(fetlar::read_bytes(Vec::new(), &Options::default()).is_err());
}

#[test]
fn truncated_files_never_panic() {
    // Every prefix length class of a real file: must return Ok or Err, never panic or hang.
    for f in fixtures().iter().take(4) {
        let data = std::fs::read(f).unwrap();
        for cut in (0..data.len()).step_by((data.len() / 64).max(1)) {
            let _ = fetlar::read_bytes(data[..cut].to_vec(), &Options::default());
        }
    }
}
