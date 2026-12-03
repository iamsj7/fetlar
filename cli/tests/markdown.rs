//! `fetlar write report.md -o report.docx`, and `markdown` in the MCP write tool, end to end.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-md-{}-{name}", std::process::id())))
}

fn run(args: &[&str], dir: &Path) -> (i32, String, String) {
    let o = exe()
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

fn part(docx: &Path, name: &str) -> String {
    let f = std::fs::File::open(docx).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

const REPORT: &str = "---\ntitle: Round trip\nauthor: Tester\n---\n\n# Report\n\nSome **bold** and *italic* text with a [link](https://example.com/page) and `code`.\n\n## Steps\n\n1. First\n2. Second\n   - nested\n\n7. Seventh\n\n| Name | Qty |\n|:--|--:|\n| apples | 12 |\n| pears | 3 |\n\n> quoted\n\n---\n\n```\nline one\n  line two\n```\n";

#[test]
fn markdown_round_trips_through_the_reader() {
    let d = tmp("round");
    std::fs::write(d.join("report.md"), REPORT).unwrap();
    let (code, _, err) = run(&["write", "report.md", "-o", "report.docx"], &d);
    assert_eq!(code, 0, "{err}");
    let (code, md, err) = run(&["report.docx"], &d);
    assert_eq!(code, 0, "{err}");
    assert!(md.contains("# Report\n"), "{md}");
    assert!(md.contains("## Steps\n"), "{md}");
    assert!(md.contains("1. First\n2. Second\n"), "{md}");
    assert!(md.contains("- nested"), "{md}");
    // The second list is the same list (a blank line does not end it), so it numbers on: real numbers.
    assert!(md.contains("3. Seventh"), "{md}");
    assert!(md.contains("| Name | Qty |"), "{md}");
    assert!(md.contains("| apples | 12 |"), "{md}");
    assert!(md.contains("[link](https://example.com/page)"), "{md}");
    assert!(md.contains("line one") && md.contains("  line two"), "{md}");
    // Bold, italic, strike and the monospace font are in the file.
    let xml = part(&d.join("report.docx"), "word/document.xml");
    assert!(xml.contains("<w:b/>") && xml.contains("<w:i/>"), "{xml}");
    assert!(xml.contains("Consolas"));
    assert!(xml.contains("w:pStyle w:val=\"Quote\""));
    let core = part(&d.join("report.docx"), "docProps/core.xml");
    assert!(core.contains("<dc:title>Round trip</dc:title>") && core.contains("Tester"));
}

#[test]
fn a_list_that_starts_at_a_number_keeps_it() {
    let d = tmp("start");
    std::fs::write(d.join("a.md"), "5. five\n6. six\n\ntext\n\n- a\n").unwrap();
    assert_eq!(run(&["write", "a.md", "-o", "a.docx"], &d).0, 0);
    let (_, md, _) = run(&["a.docx"], &d);
    assert!(md.contains("5. five\n6. six"), "{md}");
}

#[test]
fn arabic_and_mixed_text_survive_and_the_document_is_right_to_left() {
    let d = tmp("arabic");
    let md = "# خطة الطوارئ\n\nتهدف الخطة إلى حماية الموظفين، تقرير Q3 report للربع.\n\n1. إخلاء المبنى\n2. التجمع\n\n| المسؤول | الهاتف |\n|--|--|\n| مدير | 0112345678 |\n";
    std::fs::write(d.join("ar.md"), md).unwrap();
    assert_eq!(run(&["write", "ar.md", "-o", "ar.docx"], &d).0, 0);
    let (_, out, _) = run(&["ar.docx"], &d);
    assert!(out.contains("خطة الطوارئ"), "{out}");
    assert!(out.contains("Q3 report"), "{out}");
    assert!(out.contains("1. إخلاء المبنى\n2. التجمع"), "{out}");
    assert!(out.contains("<table dir=\"rtl\">"), "{out}");
    let (_, json_out, _) = run(&["ar.docx", "-t", "json"], &d);
    let v: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(v["pages"][0]["blocks"][0]["rtl"], true);
}

#[test]
fn stdin_needs_the_flag_and_other_outputs_are_refused() {
    let d = tmp("stdin");
    let mut c = exe()
        .args(["write", "-", "--markdown", "-o", "s.docx"])
        .current_dir(&d)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"# From stdin\n\ntext\n")
        .unwrap();
    assert!(c.wait().unwrap().success());
    assert!(run(&["s.docx"], &d).1.starts_with("# From stdin"));

    std::fs::write(d.join("a.md"), "x\n").unwrap();
    let (code, _, err) = run(&["write", "a.md", "-o", "a.xlsx"], &d);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("only be written as a Word file"), "{err}");
    assert!(!d.join("a.xlsx").exists());
    let (code, _, err) = run(&["write", "a.md", "-o", "a.csv"], &d);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn a_style_file_gives_the_look_and_json_input_refuses_it() {
    let d = tmp("style");
    std::fs::write(
        d.join("r.md"),
        "# Title\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
    )
    .unwrap();
    std::fs::write(
        d.join("brand.json"),
        r#"{"defaults":{"font":"Georgia","size":11},"footers":{"default":[{"text":"Page "},{"field":"PAGE"}]},"table":{"header_shading":"D9E2F3"}}"#,
    )
    .unwrap();
    let (code, _, err) = run(
        &["write", "r.md", "--style", "brand.json", "-o", "r.docx"],
        &d,
    );
    assert_eq!(code, 0, "{err}");
    let xml = part(&d.join("r.docx"), "word/document.xml");
    assert!(xml.contains("D9E2F3"), "{xml}");
    assert!(part(&d.join("r.docx"), "word/styles.xml").contains("Georgia"));
    assert!(d.join("r.docx").exists());

    std::fs::write(d.join("bad.json"), r#"{"blocks":[]}"#).unwrap();
    let (code, _, err) = run(
        &["write", "r.md", "--style", "bad.json", "-o", "b.docx"],
        &d,
    );
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("no \"blocks\""), "{err}");
    assert!(!d.join("b.docx").exists());

    std::fs::write(d.join("in.json"), r#"{"kind":"docx","blocks":[]}"#).unwrap();
    let (code, _, err) = run(
        &["write", "in.json", "--style", "brand.json", "-o", "j.docx"],
        &d,
    );
    assert_eq!(code, 2, "{err}");
}

#[test]
fn pictures_are_read_next_to_the_markdown_and_remote_ones_become_text() {
    let d = tmp("pic");
    let png = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0xAB, 0xCE, 0x36, 0x89, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::create_dir(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/p.png"), png).unwrap();
    std::fs::write(
        d.join("docs/r.md"),
        "![A pixel](p.png)\n\n![remote](https://example.com/x.png)\n",
    )
    .unwrap();
    let (code, _, err) = run(&["write", "docs/r.md", "-o", "r.docx"], &d);
    assert_eq!(code, 0, "{err}");
    let xml = part(&d.join("r.docx"), "word/document.xml");
    assert_eq!(xml.matches("<w:drawing>").count(), 1, "{xml}");
    assert!(xml.contains(">remote<"));
    // A picture that is not there is an error, like in the JSON writer.
    std::fs::write(d.join("docs/m.md"), "![x](missing.png)\n").unwrap();
    let (code, _, _) = run(&["write", "docs/m.md", "-o", "m.docx"], &d);
    assert_ne!(code, 0);
    assert!(!d.join("m.docx").exists());
}

#[test]
fn the_mcp_tool_takes_markdown_and_a_style() {
    let d = tmp("mcp");
    std::fs::write(
        d.join("Brand.ttf"),
        common::test_font("Zzyzx Brand", "Regular", 0, false, false),
    )
    .unwrap();
    let mut child = exe()
        .arg("mcp")
        .current_dir(&d)
        .env_remove("FETLAR_MCP_WRITE_ROOTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let calls = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"m.docx","markdown":"# Hello\n\n1. one\n2. two\n\n| a | b |\n|--|--|\n| 1 | 2 |\n",
            "style":{"table":{"header_shading":"D9E2F3"}}}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"both.docx","markdown":"x","content":{"blocks":[]}}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"x.xlsx","markdown":"x"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"f.docx","markdown":"Hi","style":{"embed_fonts":["Brand.ttf"],"defaults":{"font":"Zzyzx Brand"}}}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"g.docx","markdown":"Hi","style":{"embed_fonts":["/etc/hosts"]}}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"write_office_file","arguments":{
            "path":"h.docx","markdown":"Hi","style":{"table":{"rows":[["x"]]}}}}}),
    ];
    for c in &calls {
        writeln!(input, "{c}").unwrap();
    }
    drop(input);
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let _ = child.wait();
    let replies: Vec<Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let text = |i: usize| {
        replies[i]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(replies[1]["result"]["isError"], false, "{}", text(1));
    assert!(
        text(1).contains("# Hello") && text(1).contains("1. one"),
        "{}",
        text(1)
    );
    assert!(part(&d.join("m.docx"), "word/document.xml").contains("D9E2F3"));
    assert_eq!(replies[2]["result"]["isError"], true);
    assert!(
        text(2).contains("either `content` or `markdown`"),
        "{}",
        text(2)
    );
    assert_eq!(replies[3]["result"]["isError"], true, "{}", text(3));
    assert!(!d.join("x.xlsx").exists() && !d.join("both.docx").exists());
    assert_eq!(replies[4]["result"]["isError"], false, "{}", text(4));
    let mut z = zip::ZipArchive::new(std::fs::File::open(d.join("f.docx")).unwrap()).unwrap();
    assert!(z.by_name("word/fonts/font1.odttf").is_ok());
    assert_eq!(replies[5]["result"]["isError"], true, "{}", text(5));
    assert!(!d.join("g.docx").exists());
    assert_eq!(replies[6]["result"]["isError"], true, "{}", text(6));
    assert!(text(6).contains("unknown key \"rows\""), "{}", text(6));
}

#[test]
fn a_style_files_fonts_are_found_next_to_the_style_file() {
    let d = tmp("style-fonts");
    std::fs::create_dir_all(d.join("brand")).unwrap();
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(
        d.join("brand/Brand.ttf"),
        common::test_font("Zzyzx Brand", "Regular", 0, false, false),
    )
    .unwrap();
    std::fs::write(
        d.join("brand/style.json"),
        r#"{"embed_fonts":["Brand.ttf"],"defaults":{"font":"Zzyzx Brand"}}"#,
    )
    .unwrap();
    std::fs::write(d.join("docs/r.md"), "Hello\n").unwrap();
    let (code, _, err) = run(
        &[
            "write",
            "docs/r.md",
            "--style",
            "brand/style.json",
            "-o",
            "r.docx",
        ],
        &d,
    );
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("not installed"), "{err}");
    let mut z = zip::ZipArchive::new(std::fs::File::open(d.join("r.docx")).unwrap()).unwrap();
    assert!(z.by_name("word/fonts/font1.odttf").is_ok());

    std::fs::write(
        d.join("brand/bad.json"),
        r#"{"table":{"rows":[["x"]],"caption":"c"}}"#,
    )
    .unwrap();
    let (code, _, err) = run(
        &[
            "write",
            "docs/r.md",
            "--style",
            "brand/bad.json",
            "-o",
            "b.docx",
        ],
        &d,
    );
    assert_eq!(code, 65, "{err}");
    assert!(
        err.contains("unknown key \"caption\" in \"table\""),
        "{err}"
    );
    assert!(!d.join("b.docx").exists());
}

#[test]
fn formatted_table_cells_keep_the_header_colour_size_and_alignment() {
    let d = tmp("table-style");
    std::fs::write(
        d.join("r.md"),
        "| **Name** | Plain | `code` | [site](https://a.b) |\n|:--|--:|:-:|---|\n| *x* | y | `z` | w |\n",
    )
    .unwrap();
    std::fs::write(
        d.join("s.json"),
        r#"{"table":{"header_shading":"1F3864","header_color":"FFFFFF","font_size":9}}"#,
    )
    .unwrap();
    let (code, _, err) = run(&["write", "r.md", "--style", "s.json", "-o", "r.docx"], &d);
    assert_eq!(code, 0, "{err}");
    let xml = part(&d.join("r.docx"), "word/document.xml");
    let tr_start = xml.find("<w:tr>").unwrap();
    let rest = &xml[tr_start..];
    let header = &rest[..rest[1..].find("<w:tr>").unwrap() + 1];
    assert_eq!(header.matches("<w:tc>").count(), 4, "{header}");
    // Every run of the header row: white, 9 pt (18 half-points).
    let runs = header.matches("<w:r>").count() + header.matches("<w:r ").count();
    assert!(runs >= 4, "{header}");
    assert_eq!(
        header.matches("<w:color w:val=\"FFFFFF\"/>").count(),
        runs,
        "{header}"
    );
    assert_eq!(
        header.matches("<w:sz w:val=\"18\"/>").count(),
        runs,
        "{header}"
    );
    assert!(header.contains("<w:jc w:val=\"right\"/>"), "{header}");
    assert!(header.contains("<w:jc w:val=\"center\"/>"), "{header}");
    assert!(header.contains("<w:jc w:val=\"left\"/>"), "{header}");
    // Columns are sized to their text.
    assert!(xml.contains("<w:tblGrid>"), "{xml}");
}
