//! `fetlar IN -t docx|xlsx -o OUT` end to end. The inputs are written here with `fetlar write`.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-export-{}-{name}", std::process::id())))
}

fn run(args: &[&str]) -> (i32, Vec<u8>, String) {
    let o = exe().args(args).stdin(Stdio::null()).output().unwrap();
    (
        o.status.code().unwrap(),
        o.stdout,
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn write_docx(dir: &Path, name: &str, json: &str) -> PathBuf {
    let path = dir.join(name);
    let mut c = exe()
        .args(["write", "-", "-o", path.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(json.as_bytes()).unwrap();
    assert!(c.wait_with_output().unwrap().status.success());
    path
}

const SAMPLE: &str = r#"{"kind":"docx","blocks":[
{"type":"heading","level":1,"text":"خطة الطوارئ","rtl":true},
{"type":"paragraph","rtl":true,"text":"الملخص: نص عربي"},
{"type":"list_item","ordered":true,"num_format":"arabicAbjad","text":"البند الأول","rtl":true},
{"type":"list_item","ordered":true,"num_format":"arabicAbjad","text":"البند الثاني","rtl":true},
{"type":"list_item","text":"bullet"},
{"type":"list_item","level":1,"text":"nested"},
{"type":"table","header_rows":1,"rows":[["Name","Qty"],["a","12"]]},
{"type":"table","rtl":true,"header_rows":1,"rows":[["المسؤول","الهاتف"],["مدير","0112345678"]]}
]}"#;

fn markdown(path: &Path) -> String {
    let (code, out, err) = run(&[path.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    String::from_utf8(out).unwrap()
}

#[test]
fn a_word_file_converts_to_a_word_file_with_the_same_content() {
    let d = tmp("docx");
    let src = write_docx(&d, "in.docx", SAMPLE);
    let out = d.join("out.docx");
    let (code, stdout, err) = run(&[
        src.to_str().unwrap(),
        "-t",
        "docx",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(stdout.is_empty());
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(b"PK") && !bytes.ends_with(b"\n"));
    assert_eq!(markdown(&out), markdown(&src));
}

#[test]
fn a_workbook_converts_to_word_and_back_to_excel() {
    let d = tmp("xlsx");
    let json = d.join("x.json");
    std::fs::write(
        &json,
        r#"{"kind":"xlsx","sheets":[{"name":"Data","rows":[["Item","Amount"],["A",1250.5],["B",3]]},{"name":"ورقة","rtl":true,"rows":[["اسم","قيمة"],["علي",5]]}]}"#,
    )
    .unwrap();
    let book = d.join("x.xlsx");
    assert_eq!(
        run(&[
            "write",
            json.to_str().unwrap(),
            "-o",
            book.to_str().unwrap()
        ])
        .0,
        0
    );
    let word = d.join("x.docx");
    assert_eq!(
        run(&[
            book.to_str().unwrap(),
            "-t",
            "docx",
            "-o",
            word.to_str().unwrap()
        ])
        .0,
        0
    );
    let text = markdown(&word);
    assert!(text.contains("| A | 1250.5 |") && text.contains("<table dir=\"rtl\">"));
    let again = d.join("y.xlsx");
    assert_eq!(
        run(&[
            book.to_str().unwrap(),
            "-t",
            "xlsx",
            "-o",
            again.to_str().unwrap()
        ])
        .0,
        0
    );
    assert_eq!(markdown(&again), markdown(&book));
}

#[test]
fn a_folder_converts_into_another_and_never_over_the_input() {
    let d = tmp("batch");
    let a = d.join("in");
    std::fs::create_dir_all(&a).unwrap();
    write_docx(&a, "one.docx", SAMPLE);
    let out = d.join("out");
    let (code, _, err) = run(&[
        a.to_str().unwrap(),
        "-t",
        "docx",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        markdown(&out.join("one.docx")),
        markdown(&a.join("one.docx"))
    );
    // The same folder would overwrite the input.
    let before = std::fs::read(a.join("one.docx")).unwrap();
    let (code, _, err) = run(&[a.to_str().unwrap(), "-t", "docx", "-o", a.to_str().unwrap()]);
    assert_eq!(code, 74, "{err}");
    assert!(err.contains("overwrite"));
    assert_eq!(std::fs::read(a.join("one.docx")).unwrap(), before);
}

#[test]
fn one_file_never_overwrites_itself() {
    let d = tmp("self");
    let src = write_docx(&d, "in.docx", SAMPLE);
    let before = std::fs::read(&src).unwrap();
    let (code, _, err) = run(&[
        src.to_str().unwrap(),
        "-t",
        "docx",
        "-o",
        src.to_str().unwrap(),
    ]);
    assert_eq!(code, 74, "{err}");
    assert_eq!(std::fs::read(&src).unwrap(), before);
}

#[test]
fn csv_to_word_through_a_pipe() {
    let d = tmp("pipe");
    let csv = d.join("a.csv");
    std::fs::write(&csv, "الاسم,المبلغ\nعلي,١٢٠\n").unwrap();
    let (code, out, err) = run(&[csv.to_str().unwrap(), "-t", "docx"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with(b"PK"));
}

#[test]
fn a_hard_link_or_symlink_to_the_input_is_refused_too() {
    let d = tmp("links");
    let src = write_docx(&d, "in.docx", SAMPLE);
    let hard = d.join("hard.docx");
    std::fs::hard_link(&src, &hard).unwrap();
    let before = std::fs::read(&src).unwrap();
    let (code, _, err) = run(&[
        src.to_str().unwrap(),
        "-t",
        "docx",
        "-o",
        hard.to_str().unwrap(),
    ]);
    assert_eq!(code, 74, "{err}");
    #[cfg(unix)]
    {
        let sym = d.join("sym.docx");
        std::os::unix::fs::symlink(&src, &sym).unwrap();
        let (code, _, _) = run(&[
            src.to_str().unwrap(),
            "-t",
            "docx",
            "-o",
            sym.to_str().unwrap(),
        ]);
        assert_eq!(code, 74);
    }
    // In a folder run, a hard link of the input in the output folder is protected as well.
    let a = d.join("in_dir");
    let o = d.join("out_dir");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&o).unwrap();
    let inner = write_docx(&a, "one.docx", SAMPLE);
    std::fs::hard_link(&inner, o.join("one.docx")).unwrap();
    let (code, _, err) = run(&[a.to_str().unwrap(), "-t", "docx", "-o", o.to_str().unwrap()]);
    assert_eq!(code, 74, "{err}");
    assert_eq!(std::fs::read(&src).unwrap(), before);
}
