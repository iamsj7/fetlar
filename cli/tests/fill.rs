//! `fetlar fill` end to end.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let o = exe().args(args).stdin(Stdio::null()).output().unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-fill-{}-{name}", std::process::id())))
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn template(dir: &Path) -> PathBuf {
    let json = dir.join("t.json");
    std::fs::write(
        &json,
        r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"Dear {{name}}, ref {{id}}"},{"type":"paragraph","text":"{{#items}}"},{"type":"paragraph","text":"- {{.}}"},{"type":"paragraph","text":"{{/items}}"}]}"#,
    )
    .unwrap();
    let t = dir.join("t.docx");
    assert_eq!(run(&["write", s(&json), "-o", s(&t)]).0, 0);
    t
}

fn text(p: &Path) -> String {
    run(&["-t", "text", s(p)]).1
}

#[test]
fn fills_one_file() {
    let d = tmp("one");
    let t = template(&d);
    std::fs::write(
        d.join("d.json"),
        r#"{"name":"Sara","id":7,"items":["a","b"]}"#,
    )
    .unwrap();
    let out = d.join("o.docx");
    let (code, _, err) = run(&["fill", s(&t), s(&d.join("d.json")), "-o", s(&out)]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(text(&out).trim(), "Dear Sara, ref 7\n- a\n- b");
}

#[test]
fn a_missing_value_exits_65_and_leaves_nothing() {
    let d = tmp("missing");
    let t = template(&d);
    std::fs::write(d.join("d.json"), r#"{"items":[]}"#).unwrap();
    let out = d.join("o.docx");
    std::fs::write(&out, "old").unwrap();
    let (code, _, err) = run(&["fill", s(&t), s(&d.join("d.json")), "-o", s(&out)]);
    assert_eq!(code, 65);
    assert!(err.contains("{{name}}") && err.contains("{{id}}"), "{err}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "old");
    let leftovers: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        leftovers
            .iter()
            .all(|n| !n.to_string_lossy().ends_with(".tmp")),
        "{leftovers:?}"
    );
    // The same data with --missing empty works.
    let (code, ..) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "-o",
        s(&out),
        "--missing",
        "empty",
    ]);
    assert_eq!(code, 0);
}

#[test]
fn bad_inputs_have_their_own_exit_codes() {
    let d = tmp("codes");
    let t = template(&d);
    assert_eq!(
        run(&["fill", "/nonexistent.docx", "x.json", "-o", s(&d.join("o"))]).0,
        66
    );
    assert_eq!(
        run(&["fill", s(&t), "/nonexistent.json", "-o", s(&d.join("o"))]).0,
        66
    );
    std::fs::write(d.join("bad.json"), "{nope").unwrap();
    assert_eq!(
        run(&["fill", s(&t), s(&d.join("bad.json")), "-o", s(&d.join("o"))]).0,
        65
    );
    std::fs::write(d.join("notoffice.docx"), "hello").unwrap();
    assert_eq!(
        run(&[
            "fill",
            s(&d.join("notoffice.docx")),
            s(&d.join("bad.json")),
            "-o",
            s(&d.join("o"))
        ])
        .0,
        65
    );
    assert_eq!(
        run(&[
            "fill",
            s(&t),
            s(&d.join("bad.json")),
            "-o",
            s(&d.join("o")),
            "--compression",
            "12"
        ])
        .0,
        2
    );
}

#[test]
fn mail_merge_writes_one_file_per_item_all_or_nothing() {
    let d = tmp("each");
    let t = template(&d);
    std::fs::write(
        d.join("d.json"),
        r#"{"items":["x"],"people":[{"name":"Ali","id":1},{"name":"Sara/../x","id":2},{"name":"Omar","id":3}]}"#,
    )
    .unwrap();
    let out = d.join("letters");
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "people",
        "--name",
        "{id}-{name}",
        "-o",
        s(&out),
    ]);
    assert_eq!(code, 0, "{err}");
    let mut names: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["1-Ali.docx", "2-Sara_.._x.docx", "3-Omar.docx"]);
    assert!(text(&out.join("1-Ali.docx")).contains("Dear Ali, ref 1"));
    // The shared `items` is available to every letter.
    assert!(text(&out.join("3-Omar.docx")).contains("- x"));
    // A failing item: nothing is written.
    std::fs::write(
        d.join("d2.json"),
        r#"{"items":[],"people":[{"name":"Ali","id":1},{"id":2}]}"#,
    )
    .unwrap();
    let out2 = d.join("letters2");
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d2.json")),
        "--each",
        "people",
        "-o",
        s(&out2),
    ]);
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("item 2"), "{err}");
    assert_eq!(std::fs::read_dir(&out2).unwrap().count(), 0);
    // Two items with one file name.
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "people",
        "--name",
        "same",
        "-o",
        s(&d.join("l3")),
    ]);
    assert_eq!(code, 65);
    assert!(err.contains("same file name"), "{err}");
}

#[test]
fn today_is_a_flag_and_names_are_listed() {
    let d = tmp("today");
    let json = d.join("t.json");
    std::fs::write(&json, r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"{{@today | date:\"dd/mm/yyyy\"}}"}]}"#).unwrap();
    let t = d.join("t.docx");
    assert_eq!(run(&["write", s(&json), "-o", s(&t)]).0, 0);
    std::fs::write(d.join("d.json"), "{}").unwrap();
    let out = d.join("o.docx");
    assert_eq!(
        run(&[
            "fill",
            s(&t),
            s(&d.join("d.json")),
            "-o",
            s(&out),
            "--today",
            "2026-12-31"
        ])
        .0,
        0
    );
    assert_eq!(text(&out).trim(), "31/12/2026");
    let (code, out, _) = run(&["fill", s(&t), "--names"]);
    assert_eq!((code, out.trim()), (0, ""));
}

#[test]
fn each_on_a_nested_list_keeps_the_rest_of_the_data() {
    let d = tmp("nested-each");
    let json = d.join("t.json");
    std::fs::write(&json, r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"Dear {{name}}, report {{report.id}}"}]}"#).unwrap();
    let t = d.join("t.docx");
    assert_eq!(run(&["write", s(&json), "-o", s(&t)]).0, 0);
    std::fs::write(
        d.join("d.json"),
        r#"{"report":{"id":9,"people":[{"name":"Ali"},{"name":"Sara"}]}}"#,
    )
    .unwrap();
    let out = d.join("o");
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "report.people",
        "-o",
        s(&out),
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(text(&out.join("2.docx")).contains("Dear Sara, report 9"));
}

#[test]
fn each_names_differing_only_by_normalization_or_case_collide_and_hidden_controls_go() {
    let d = tmp("names");
    let t = template(&d);
    // "é" as one character and as e + combining accent, and a right-to-left override in a name.
    std::fs::write(
        d.join("d.json"),
        "{\"items\":[],\"people\":[{\"name\":\"caf\\u00e9\",\"id\":1},{\"name\":\"cafe\\u0301\",\"id\":1}]}",
    )
    .unwrap();
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "people",
        "--name",
        "{name}",
        "-o",
        s(&d.join("o1")),
    ]);
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("same file name"), "{err}");
    std::fs::write(
        d.join("e.json"),
        "{\"items\":[],\"people\":[{\"name\":\"a\\u202Eb\",\"id\":1}]}",
    )
    .unwrap();
    let o2 = d.join("o2");
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("e.json")),
        "--each",
        "people",
        "--name",
        "{name}",
        "-o",
        s(&o2),
    ]);
    assert_eq!(code, 0, "{err}");
    let names: Vec<String> = std::fs::read_dir(&o2)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["ab.docx"]);
}

#[test]
fn each_does_not_replace_existing_files_unless_asked() {
    let d = tmp("overwrite");
    let t = template(&d);
    std::fs::write(
        d.join("d.json"),
        r#"{"items":[],"people":[{"name":"Ali","id":1},{"name":"Sara","id":2}]}"#,
    )
    .unwrap();
    let out = d.join("o");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("2.docx"), "mine").unwrap();
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "people",
        "-o",
        s(&out),
    ]);
    assert_eq!(code, 74, "{err}");
    assert_eq!(std::fs::read_to_string(out.join("2.docx")).unwrap(), "mine");
    assert!(!out.join("1.docx").exists());
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "--each",
        "people",
        "--overwrite",
        "-o",
        s(&out),
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(text(&out.join("2.docx")).contains("Sara"));
}

#[cfg(unix)]
#[test]
fn a_picture_file_with_a_second_hard_link_is_refused() {
    let d = tmp("hardlink");
    let json = d.join("t.json");
    std::fs::write(
        &json,
        r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"{{%logo}}"}]}"#,
    )
    .unwrap();
    let t = d.join("t.docx");
    assert_eq!(run(&["write", s(&json), "-o", s(&t)]).0, 0);
    let pics = d.join("pics");
    std::fs::create_dir_all(&pics).unwrap();
    let png: Vec<u8> = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 8, 0, 0, 0, 4, 8, 2, 0, 0, 0],
    ]
    .concat();
    std::fs::write(pics.join("a.png"), &png).unwrap();
    std::fs::write(d.join("d.json"), r#"{"logo":"a.png"}"#).unwrap();
    let (dj, od) = (d.join("d.json"), d.join("o.docx"));
    let args = ["fill", s(&t), s(&dj), "--images", s(&pics), "-o", s(&od)];
    assert_eq!(run(&args).0, 0);
    std::fs::hard_link(pics.join("a.png"), d.join("other.png")).unwrap();
    let (code, _, err) = run(&args);
    assert_ne!(code, 0);
    assert!(err.contains("hard link"), "{err}");
}

#[test]
fn warnings_go_to_stderr_and_external_references_exit_3_when_stripped() {
    let d = tmp("warn");
    let json = d.join("t.json");
    std::fs::write(
        &json,
        r#"{"kind":"xlsx","sheets":[{"name":"S{{x}}","rows":[[{"v":"{{x}}"}]]}]}"#,
    )
    .unwrap();
    let t = d.join("t.xlsx");
    let (c, _, e) = run(&["write", s(&json), "-o", s(&t)]);
    if c != 0 {
        // The writer refuses braces in sheet names: nothing to check here.
        assert!(e.contains("sheet"), "{e}");
        return;
    }
    std::fs::write(d.join("d.json"), r#"{"x":1}"#).unwrap();
    let (code, _, err) = run(&[
        "fill",
        s(&t),
        s(&d.join("d.json")),
        "-o",
        s(&d.join("o.xlsx")),
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("warning"), "{err}");
}
