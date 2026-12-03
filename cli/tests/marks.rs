//! `--marks` on the command line and `marks` in the MCP tools, end to end on small files built here.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;
use common::TempDir;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use zip::write::SimpleFileOptions;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-marks-{}-{name}", std::process::id())))
}

fn rels(items: &[(&str, &str, &str)]) -> String {
    let body: String = items
        .iter()
        .map(|(id, typ, target)| {
            format!(
                r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}"/>"#
            )
        })
        .collect();
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#
    )
}

fn write_package(path: &Path, parts: &[(&str, String)]) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let o = SimpleFileOptions::default();
    z.start_file("[Content_Types].xml", o).unwrap();
    z.write_all(
        br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
    )
    .unwrap();
    for (name, body) in parts {
        z.start_file(*name, o).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

fn word(path: &Path) {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Review the </w:t></w:r><w:r><w:rPr><w:highlight w:val="blue"/></w:rPr><w:t>budget</w:t></w:r><w:r><w:t xml:space="preserve"> now, </w:t></w:r><w:commentRangeStart w:id="0"/><w:r><w:t>soon</w:t></w:r><w:commentRangeEnd w:id="0"/><w:ins w:id="5" w:author="Bo" w:date="2026-01-02T00:00:00Z"><w:r><w:t xml:space="preserve"> please</w:t></w:r></w:ins><w:del w:id="6" w:author="Bo" w:date="2026-01-02T00:00:00Z"><w:r><w:delText xml:space="preserve"> quickly</w:delText></w:r></w:del></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Task</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>State</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>Pay</w:t></w:r></w:p></w:tc><w:tc><w:tcPr><w:shd w:val="clear" w:fill="FF0000"/></w:tcPr><w:p><w:r><w:t>Late</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    write_package(
        path,
        &[
            (
                "_rels/.rels",
                rels(&[("r1", "officeDocument", "word/document.xml")]),
            ),
            (
                "word/_rels/document.xml.rels",
                rels(&[("c1", "comments", "comments.xml")]),
            ),
            (
                "word/comments.xml",
                format!(
                    r#"<w:comments xmlns:w="{W}"><w:comment w:id="0" w:author="Ann" w:date="2026-01-01T08:00:00Z"><w:p><w:r><w:t>Which date?</w:t></w:r></w:p></w:comment></w:comments>"#
                ),
            ),
            (
                "word/document.xml",
                format!(r#"<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#),
            ),
        ],
    );
}

fn excel(path: &Path) {
    write_package(
        path,
        &[
            (
                "_rels/.rels",
                rels(&[("r1", "officeDocument", "xl/workbook.xml")]),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Status" r:id="r1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[
                    ("r1", "worksheet", "worksheets/sheet1.xml"),
                    ("r2", "styles", "styles.xml"),
                ]),
            ),
            (
                "xl/styles.xml",
                format!(
                    r#"<styleSheet xmlns="{S}"><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FF00B050"/></patternFill></fill></fills><cellXfs count="2"><xf/><xf fillId="1"/></cellXfs></styleSheet>"#
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(
                    r#"<worksheet xmlns="{S}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Task</t></is></c><c r="B1" t="inlineStr"><is><t>State</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Ship</t></is></c><c r="B2" t="inlineStr" s="1"><is><t>Done</t></is></c></row></sheetData></worksheet>"#
                ),
            ),
        ],
    );
}

fn fetlar(args: &[&str], dir: &Path) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn word_markdown_with_marks() {
    let d = tmp("word-md");
    word(&d.join("a.docx"));
    let (code, out, err) = fetlar(&["--marks", "a.docx"], &d);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("Review the <mark data-color=\"blue\">budget</mark> now, soon[^c1]"),
        "{out}"
    );
    assert!(
        out.contains("<ins data-author=\"Bo\" data-date=\"2026-01-02T00:00:00Z\">please</ins>"),
        "{out}"
    );
    assert!(
        out.contains("<del data-author=\"Bo\" data-date=\"2026-01-02T00:00:00Z\"> quickly</del>"),
        "{out}"
    );
    assert!(out.contains("| Pay | Late [fill:FF0000 red] |"), "{out}");
    assert!(
        out.contains("[^c1]: Ann (2026-01-01): Which date? (on: “soon”)"),
        "{out}"
    );
    // Without the flag the output is the plain text of the file.
    let (code, plain, _) = fetlar(&["a.docx"], &d);
    assert_eq!(code, 0);
    assert!(
        plain.starts_with("Review the budget now, soon please\n"),
        "{plain}"
    );
    assert!(
        !plain.contains("<mark") && !plain.contains("fill:") && !plain.contains("[^"),
        "{plain}"
    );
}

#[test]
fn word_json_with_marks() {
    let d = tmp("word-json");
    word(&d.join("a.docx"));
    let (code, out, err) = fetlar(&["--marks", "-t", "json", "--compact", "a.docx"], &d);
    assert_eq!(code, 0, "{err}");
    let j: Value = serde_json::from_str(&out).unwrap();
    let page = &j["pages"][0];
    assert_eq!(page["blocks"][0]["marks"][0]["highlight"], "blue");
    assert_eq!(page["blocks"][1]["cell_marks"][0]["fill"], "FF0000");
    assert_eq!(page["comments"][0]["text"], "Which date?");
    let (_, plain, _) = fetlar(&["-t", "json", "--compact", "a.docx"], &d);
    assert!(
        !plain.contains("marks") && !plain.contains("comments"),
        "{plain}"
    );
}

#[test]
fn excel_with_marks_and_the_html_preview() {
    let d = tmp("excel");
    excel(&d.join("s.xlsx"));
    let (code, out, err) = fetlar(&["--marks", "s.xlsx"], &d);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("| Ship | Done [fill:00B050 green] |"), "{out}");
    let (code, html, _) = fetlar(&["--marks", "-t", "html", "s.xlsx"], &d);
    assert_eq!(code, 0);
    assert!(
        html.contains("style=\"background:#00B050;color:#fff;\""),
        "{html}"
    );
    let (_, html, _) = fetlar(&["-t", "html", "s.xlsx"], &d);
    assert!(!html.contains("background:#"), "{html}");
}

/// Messages to `fetlar mcp`, and its replies by id.
fn mcp(messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for m in messages {
            writeln!(stdin, "{m}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn mcp_read_and_describe_with_marks() {
    let d = tmp("mcp");
    word(&d.join("a.docx"));
    let path = d.join("a.docx").to_string_lossy().into_owned();
    let call = |id: i64, tool: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let replies = mcp(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}),
        call(2, "read_office_file", json!({"path": path, "marks": true})),
        call(3, "read_office_file", json!({"path": path})),
        call(
            4,
            "describe_office_file",
            json!({"path": path, "marks": true}),
        ),
        call(
            5,
            "read_office_file",
            json!({"path": path, "marks": true, "format": "json"}),
        ),
    ]);
    let text = |id: i64| -> String {
        let r = replies.iter().find(|r| r["id"] == id).unwrap();
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(
        text(2).contains("<mark data-color=\"blue\">budget</mark>"),
        "{}",
        text(2)
    );
    assert!(!text(3).contains("<mark"), "{}", text(3));
    let described = text(4);
    assert!(
        described.contains("1 highlighted")
            && described.contains("1 comments")
            && described.contains("1 filled cells"),
        "{described}"
    );
    let j: Value = serde_json::from_str(&text(5)).unwrap();
    assert_eq!(j["pages"][0]["comments"][0]["author"], "Ann");
}
