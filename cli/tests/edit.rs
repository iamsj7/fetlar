//! `fetlar edit`: change a Word, Excel or PowerPoint file in place, from the command line.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use zip::write::SimpleFileOptions;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn temp(name: &str) -> TempDir {
    TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-edit-test-{}-{name}", std::process::id())),
    )
}

fn zip_file(path: &Path, parts: &[(&str, String)]) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("[Content_Types].xml", o).unwrap();
    z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#).unwrap();
    for (n, b) in parts {
        z.start_file(*n, o).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

fn rels(target: &str) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{target}"/></Relationships>"#
    )
}

fn docx(path: &Path, body: &str, extra: &[(&str, String)]) {
    let mut parts = vec![
        ("_rels/.rels", rels("word/document.xml")),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#),
        ),
    ];
    parts.extend(extra.iter().cloned());
    zip_file(path, &parts);
}

fn xlsx(path: &Path) {
    zip_file(
        path,
        &[
            ("_rels/.rels", rels("xl/workbook.xml")),
            (
                "xl/workbook.xml",
                format!(r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#.into(),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet xmlns="{S}"><sheetData><row r="1"><c r="B1"><v>1</v></c></row><row r="2"><c r="B2"><v>2</v></c></row></sheetData></worksheet>"#),
            ),
        ],
    );
}

fn part(path: &Path, name: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn fetlar(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("edit")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

const BODY: &str = r#"<w:p><w:r><w:t>Pay within 30 days of invoice.</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph.</w:t></w:r></w:p>"#;

fn setup(name: &str) -> (TempDir, PathBuf) {
    let d = temp(name);
    let f = d.join("in.docx");
    docx(&f, BODY, &[]);
    (d, f)
}

#[test]
fn cli_replace_tracked_report() {
    let (d, _) = setup("tracked");
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30 days",
            "45 days",
            "-o",
            "out.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("1 replaced in paragraph 1"), "{e}");
    assert!(e.contains("Compared with the original: 1 change"), "{e}");
    assert!(e.contains("tracked changes"), "{e}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert!(
        xml.contains("<w:del ") && xml.contains("<w:ins ") && xml.contains(r#"w:author="Fetlar""#),
        "{xml}"
    );
    // The input is untouched.
    assert!(part(&d.join("in.docx"), "word/document.xml").contains("30 days"));
    // --no-track and --author.
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30",
            "45",
            "--no-track",
            "-o",
            "plain.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(!part(&d.join("plain.docx"), "word/document.xml").contains("w:ins"));
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30",
            "45",
            "--author",
            "Sara",
            "-o",
            "sara.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(part(&d.join("sara.docx"), "word/document.xml").contains(r#"w:author="Sara""#));
}

#[test]
fn cli_dry_run_writes_nothing() {
    let (d, _) = setup("dry");
    let o = fetlar(
        &d,
        &["in.docx", "--replace", "30 days", "45 days", "--dry-run"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        err(&o).contains("Dry run") && err(&o).contains("1 replaced"),
        "{}",
        err(&o)
    );
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30 days",
            "45 days",
            "--dry-run",
            "-o",
            "out.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(names(&d), ["in.docx"]);
    // Without -o or --in-place and without --dry-run: a usage error.
    let o = fetlar(&d, &["in.docx", "--replace", "30 days", "45 days"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn cli_in_place_atomic() {
    let (d, _) = setup("inplace");
    let o = fetlar(
        &d,
        &["in.docx", "--replace", "30 days", "45 days", "--in-place"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(names(&d), ["in.docx"], "no temporary file is left");
    assert!(part(&d.join("in.docx"), "word/document.xml").contains("45 days"));
    // A failing edit leaves the file as it was.
    let before = std::fs::read(d.join("in.docx")).unwrap();
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30",
            "x",
            "--replace",
            "absent text",
            "y",
            "--in-place",
        ],
    );
    assert_eq!(o.status.code(), Some(65), "{}", err(&o));
    assert_eq!(std::fs::read(d.join("in.docx")).unwrap(), before);
    assert_eq!(names(&d), ["in.docx"]);
}

#[test]
fn cli_no_match_exit_65() {
    let (d, _) = setup("nomatch");
    std::fs::write(d.join("out.docx"), b"keep me").unwrap();
    let o = fetlar(
        &d,
        &["in.docx", "--replace", "absent", "x", "-o", "out.docx"],
    );
    assert_eq!(o.status.code(), Some(65));
    assert!(err(&o).contains("no match"), "{}", err(&o));
    assert_eq!(std::fs::read(d.join("out.docx")).unwrap(), b"keep me");
    // --expect
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "a",
            "b",
            "--expect",
            "99",
            "-o",
            "o2.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(65));
    assert!(err(&o).contains("expected 99"), "{}", err(&o));
    // A missing file is 66.
    let o = fetlar(&d, &["nope.docx", "--replace", "a", "b", "-o", "o3.docx"]);
    assert_eq!(o.status.code(), Some(66), "{}", err(&o));
    // A kind of edit the file doesn't take is 65.
    let o = fetlar(&d, &["in.docx", "--set", "A1=1", "-o", "o4.docx"]);
    assert_eq!(o.status.code(), Some(65));
}

#[test]
fn cli_signed_refused_without_force() {
    let d = temp("signed");
    docx(
        &d.join("s.docx"),
        BODY,
        &[("_xmlsignatures/sig1.xml", "<Signature/>".into())],
    );
    let o = fetlar(&d, &["s.docx", "--replace", "30", "45", "-o", "o.docx"]);
    assert_eq!(o.status.code(), Some(65));
    assert!(
        err(&o).contains("digitally signed") && err(&o).contains("--force"),
        "{}",
        err(&o)
    );
    assert!(!d.join("o.docx").exists());
    let o = fetlar(
        &d,
        &["s.docx", "--replace", "30", "45", "--force", "-o", "o.docx"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(d.join("o.docx").exists());
}

#[test]
fn cli_edits_json() {
    let (d, _) = setup("json");
    std::fs::write(
        d.join("edits.json"),
        r#"[{"op":"replace","find":"30 days","with":"45 days"},{"op":"insert_paragraph_after","find":"Second paragraph","text":"Third."}]"#,
    )
    .unwrap();
    // The edits file first, then the flags, in order.
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--edits",
            "edits.json",
            "--replace",
            "invoice",
            "bill",
            "--no-track",
            "-o",
            "out.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let e = err(&o);
    assert!(
        e.contains("edit 1: 1 replaced")
            && e.contains("edit 2: inserted a paragraph after paragraph 2")
            && e.contains("edit 3: 1 replaced"),
        "{e}"
    );
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert!(
        xml.contains("45 days of bill.") && xml.contains("Third."),
        "{xml}"
    );
    // Bad scripts are 65.
    std::fs::write(d.join("bad.json"), r#"[{"op":"nope"}]"#).unwrap();
    let o = fetlar(&d, &["in.docx", "--edits", "bad.json", "-o", "x.docx"]);
    assert_eq!(o.status.code(), Some(65), "{}", err(&o));
    // The JSON report.
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30 days",
            "45 days",
            "-f",
            "json",
            "-o",
            "j.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["edits"][0]["op"], "replace");
    assert_eq!(v["edits"][0]["count"], 1);
    assert_eq!(v["tracked"], true);
    assert!(v["summary"].as_str().unwrap().contains("1 change"));
}

#[test]
fn cli_set_cells() {
    let d = temp("xlsx");
    xlsx(&d.join("b.xlsx"));
    let o = fetlar(
        &d,
        &[
            "b.xlsx",
            "--set",
            "Budget!C14=125000",
            "--set",
            "B3==SUM(B1:B2)",
            "--set",
            "A1='007",
            "-o",
            "out.xlsx",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let e = err(&o);
    assert!(
        e.contains("set Budget!C14") && e.contains("set Budget!B3") && e.contains("set Budget!A1"),
        "{e}"
    );
    let xml = part(&d.join("out.xlsx"), "xl/worksheets/sheet1.xml");
    assert!(xml.contains(r#"<c r="C14"><v>125000</v></c>"#), "{xml}");
    assert!(xml.contains("<f>SUM(B1:B2)</f>"), "{xml}");
    assert!(
        xml.contains(r#"t="inlineStr"><is><t xml:space="preserve">007</t>"#),
        "{xml}"
    );
    assert!(part(&d.join("out.xlsx"), "xl/workbook.xml").contains("fullCalcOnLoad"));
    let o = fetlar(&d, &["b.xlsx", "--set", "nonsense", "-o", "x.xlsx"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn cli_row_and_comment_flags() {
    let d = temp("flags");
    docx(
        &d.join("t.docx"),
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Widget</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>Done.</w:t></w:r></w:p>"#,
        &[],
    );
    let o = fetlar(
        &d,
        &[
            "t.docx",
            "--insert-row-after",
            "Widget",
            r"Gadget|7\|8",
            "--comment",
            "Done",
            "check this",
            "-o",
            "o.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let xml = part(&d.join("o.docx"), "word/document.xml");
    assert!(xml.contains("Gadget") && xml.contains("7|8"), "{xml}");
    assert!(part(&d.join("o.docx"), "word/comments.xml").contains("check this"));
    let o = fetlar(&d, &["o.docx", "--accept-changes", "-o", "acc.docx"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(!part(&d.join("acc.docx"), "word/document.xml").contains("<w:ins"));
}

#[test]
fn a_file_named_edit_is_still_read() {
    let d = temp("named");
    docx(&d.join("edit"), BODY, &[]);
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("edit")
        .current_dir(&*d)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("Pay within 30 days"));
}

#[test]
fn macro_file_edits_with_a_warning() {
    let (d, f) = setup("macro");
    std::fs::copy(&f, d.join("in.docm")).unwrap();
    let o = fetlar(&d, &["in.docm", "--replace", "30", "45", "-o", "out.docm"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        err(&o).contains("macros; they are kept unchanged and not checked"),
        "{}",
        err(&o)
    );
    assert!(part(&d.join("out.docm"), "word/document.xml").contains("45"));
    // An ordinary file gets no such line.
    let o = fetlar(&d, &["in.docx", "--replace", "30", "45", "-o", "out.docx"]);
    assert!(!err(&o).contains("macros"), "{}", err(&o));
}

#[test]
fn cli_deep_nesting_is_refused_and_the_file_is_left_alone() {
    let d = temp("deep");
    let f = d.join("in.docx");
    let n = 1_000_000;
    let body = format!(
        "<w:p>{}<w:r><w:t>hello</w:t></w:r>{}</w:p>",
        "<w:hyperlink>".repeat(n),
        "</w:hyperlink>".repeat(n)
    );
    docx(&f, &body, &[]);
    let before = std::fs::read(&f).unwrap();
    for args in [
        &["in.docx", "--replace", "hello", "bye", "--in-place"][..],
        &["in.docx", "--accept-changes", "--in-place"][..],
    ] {
        let o = fetlar(&d, args);
        assert_eq!(o.status.code(), Some(65), "{}", err(&o));
        assert!(err(&o).contains("nested more than"), "{}", err(&o));
        assert_eq!(std::fs::read(&f).unwrap(), before);
        assert_eq!(names(&d), ["in.docx"]);
    }
}

#[test]
fn cli_author_with_a_control_character_is_refused() {
    let (d, _) = setup("author");
    let o = fetlar(
        &d,
        &[
            "in.docx",
            "--replace",
            "30 days",
            "45 days",
            "--author",
            "A\u{1}",
            "-o",
            "out.docx",
        ],
    );
    assert_eq!(o.status.code(), Some(65), "{}", err(&o));
    assert!(err(&o).contains("author"), "{}", err(&o));
    assert_eq!(names(&d), ["in.docx"]);
}
