//! Several inputs in one run: one output file per input, the same bytes as converting each on its own.
// Test code: panicking on a failed expectation is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/fetlar/tests/fixtures")
}

fn fetlar(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fetlar"));
    cmd.args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("run fetlar")
}

/// A fresh empty folder under the target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn office_fixtures() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().path())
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

#[test]
fn a_folder_converts_to_the_same_bytes_as_each_file_alone() {
    for (to, ext) in [("md", "md"), ("text", "txt"), ("json", "json")] {
        for threads in ["1", "4"] {
            let out = scratch(&format!("batch-folder-{to}-{threads}"));
            let dir = fixtures();
            let res = fetlar(
                &["-t", to, dir.to_str().unwrap(), "-o", out.to_str().unwrap()],
                &[("FETLAR_THREADS", threads)],
            );
            assert!(
                res.status.success(),
                "{}",
                String::from_utf8_lossy(&res.stderr)
            );
            let files = office_fixtures();
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), files.len());
            for f in files {
                let alone = fetlar(&["-t", to, f.to_str().unwrap()], &[]);
                let stem = f.file_stem().unwrap().to_str().unwrap();
                let written = std::fs::read(out.join(format!("{stem}.{ext}"))).unwrap();
                assert_eq!(written, alone.stdout, "{}", f.display());
            }
        }
    }
}

#[test]
fn a_failed_file_sets_the_exit_code_and_the_others_are_still_written() {
    let tmp = scratch("batch-failure");
    let bad = tmp.join("broken.docx");
    std::fs::write(&bad, b"not a zip").unwrap();
    let good = fixtures().join("docx-form.docx");
    let missing = tmp.join("missing.xlsx");
    let out = tmp.join("out");
    let res = fetlar(
        &[
            good.to_str().unwrap(),
            bad.to_str().unwrap(),
            missing.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ],
        &[],
    );
    // The first input that failed, in the order given: the unreadable one (65), not the missing one (66).
    assert_eq!(res.status.code(), Some(65));
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(
        err.contains("broken.docx") && err.contains("missing.xlsx"),
        "{err}"
    );
    assert!(err.contains("2 of 3 files"), "{err}");
    assert!(out.join("docx-form.md").is_file());
    assert!(!out.join("broken.md").exists());
}

#[test]
fn inputs_sharing_a_name_keep_their_extension() {
    let tmp = scratch("batch-names");
    for f in ["docx-features.docx", "xlsx-features.xlsx"] {
        std::fs::copy(
            fixtures().join(f),
            tmp.join(f.replace("docx-", "").replace("xlsx-", "")),
        )
        .unwrap();
    }
    let out = tmp.join("out");
    let res = fetlar(&[tmp.to_str().unwrap(), "-o", out.to_str().unwrap()], &[]);
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(out.join("features.docx.md").is_file());
    assert!(out.join("features.xlsx.md").is_file());
}

#[test]
fn several_inputs_need_an_output_folder() {
    let f = fixtures().join("docx-form.docx");
    let f = f.to_str().unwrap();
    let res = fetlar(&[f, f], &[]);
    assert_eq!(res.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&res.stderr).contains("-o"));
    let res = fetlar(&[f, "-", "-o", "x"], &[]);
    assert_eq!(res.status.code(), Some(2));
}

#[test]
fn one_file_still_writes_to_stdout_or_the_named_file() {
    let f = fixtures().join("xlsx-features.xlsx");
    let alone = fetlar(&[f.to_str().unwrap()], &[]);
    assert!(alone.status.success());
    // The golden file is the library's markdown; the CLI ends it with a newline.
    let mut expected = std::fs::read(fixtures().join("xlsx-features.xlsx.md")).unwrap();
    expected.push(b'\n');
    assert_eq!(alone.stdout, expected);
    let dest = scratch("batch-single").join("named.out");
    let res = fetlar(&[f.to_str().unwrap(), "-o", dest.to_str().unwrap()], &[]);
    assert!(res.status.success());
    assert_eq!(std::fs::read(dest).unwrap(), expected);
}

#[cfg(unix)]
#[test]
fn file_names_with_terminal_escapes_are_printed_escaped() {
    let tmp = scratch("batch-escapes");
    let evil = tmp.join("red\x1b[31m\nname.docx");
    std::fs::write(&evil, b"not a zip").unwrap();
    let missing = tmp.join("gone\x1b[2J.xlsx");
    let out = tmp.join("out");
    let res = fetlar(
        &[
            evil.to_str().unwrap(),
            missing.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(res.status.code(), Some(65));
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(err.contains("red\\u{1b}[31m\\nname.docx"), "{err}");
    // Only the line ends of the messages themselves: no escape or other control characters.
    assert!(!err.chars().any(|c| c.is_control() && c != '\n'), "{err:?}");
    assert_eq!(err.lines().count(), 3, "{err:?}");
}
