//! PowerPoint slide numbers and dates are read by default; `--no-slide-numbers` leaves them out, never
//! the footer. The old `--slide-numbers` is still accepted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
use std::process::Command;

fn read(args: &[&str]) -> (bool, String) {
    let dir = common::TempDir::at(std::env::temp_dir().join(format!(
        "fetlar-sldnum-{}-{}",
        std::process::id(),
        args.len()
    )));
    let file = dir.join("deck.pptx");
    std::fs::write(&file, common::numbered_pptx()).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(args)
        .arg(&file)
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

#[test]
fn numbers_and_dates_are_read_by_default() {
    let (ok, out) = read(&[]);
    assert!(ok, "{out}");
    for w in ["Body words", "Deck footer", "12/03/2011", "417"] {
        assert!(out.contains(w), "{w} missing: {out}");
    }
}

#[test]
fn no_slide_numbers_leaves_out_numbers_and_dates_not_the_footer() {
    let (ok, out) = read(&["--no-slide-numbers"]);
    assert!(ok, "{out}");
    assert!(out.contains("Deck footer"), "{out}");
    assert!(!out.contains("417") && !out.contains("12/03/2011"), "{out}");
}

#[test]
fn the_old_slide_numbers_flag_is_still_accepted() {
    let (ok, out) = read(&["--slide-numbers", "-t", "text"]);
    assert!(ok, "{out}");
    assert!(out.contains("417"), "{out}");
}
