//! The `edit_office_file` tool of `fetlar mcp`, driven over stdin and stdout like an MCP client would.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use zip::write::SimpleFileOptions;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(root: &Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fetlar"))
            .arg("mcp")
            .current_dir(root)
            .env_remove("FETLAR_MCP_WRITE_ROOTS")
            .env_remove("FETLAR_MCP_TEMPLATE_ROOTS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start fetlar mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Server {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .expect("write");
        self.stdin.flush().expect("flush");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read");
        let reply: Value = serde_json::from_str(&line).expect("JSON reply");
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    fn edit(&mut self, args: Value) -> (bool, String) {
        let r = self.request(
            "tools/call",
            json!({"name": "edit_office_file", "arguments": args}),
        );
        let result = &r["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("text content in {r}"))
            .to_string();
        (result["isError"].as_bool().expect("isError"), text)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

fn temp_root(name: &str) -> TempDir {
    TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcpedit-test-{}-{name}", std::process::id())),
    )
}

fn docx(path: &Path, body: &str) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (n, b) in [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#.to_string()),
        ("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string()),
        ("word/document.xml", format!(r#"<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#)),
    ] {
        z.start_file(n, o).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

fn part(path: &Path, name: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

const BODY: &str = r#"<w:p><w:r><w:t>Pay within 30 days of invoice.</w:t></w:r></w:p>"#;

fn replace_30() -> Value {
    json!([{"op": "replace", "find": "30 days", "with": "45 days"}])
}

#[test]
fn tool_is_listed() {
    let d = temp_root("list");
    let mut s = Server::start(&d);
    let r = s.request("tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"edit_office_file"), "{names:?}");
}

#[test]
fn mcp_edit_default_author_ai() {
    let d = temp_root("author");
    docx(&d.join("in.docx"), BODY);
    let mut s = Server::start(&d);
    let (err, text) =
        s.edit(json!({"path": "in.docx", "output": "out.docx", "edits": replace_30()}));
    assert!(!err, "{text}");
    assert!(
        text.contains("1 replaced in paragraph 1") && text.contains("tracked changes"),
        "{text}"
    );
    assert!(text.contains("Compared with the original"), "{text}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert!(
        xml.contains(r#"w:author="AI (Fetlar)""#) && xml.contains("<w:del "),
        "{xml}"
    );
    // A given author, and plain edits.
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "o2.docx", "edits": replace_30(), "author": "Sara", "track": false}));
    assert!(!err, "{text}");
    let xml = part(&d.join("o2.docx"), "word/document.xml");
    assert!(!xml.contains("w:ins") && xml.contains("45 days"), "{xml}");
    // The edits as a JSON string.
    let (err, text) =
        s.edit(json!({"path": "in.docx", "output": "o3.docx", "edits": replace_30().to_string()}));
    assert!(!err, "{text}");
}

#[test]
fn mcp_edit_outside_roots_refused() {
    let d = temp_root("roots");
    let outside = temp_root("roots-outside");
    docx(&outside.join("secret.docx"), BODY);
    docx(&d.join("in.docx"), BODY);
    let mut s = Server::start(&d);
    let (err, text) = s.edit(json!({"path": outside.join("secret.docx").display().to_string(), "output": "out.docx", "edits": replace_30()}));
    assert!(err && text.contains("no file"), "{text}");
    assert!(!d.join("out.docx").exists());
    let (err, text) = s.edit(json!({"path": "in.docx", "output": outside.join("out.docx").display().to_string(), "edits": replace_30()}));
    assert!(err, "{text}");
    assert!(!outside.join("out.docx").exists());
    let (err, _) =
        s.edit(json!({"path": "in.docx", "output": "../escape.docx", "edits": replace_30()}));
    assert!(err);
    // Wrong kinds, macros and unknown arguments.
    let (err, text) = s.edit(json!({"path": "in.docm", "output": "o.docx", "edits": replace_30()}));
    assert!(err && text.contains("macro"), "{text}");
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "o.xlsx", "edits": replace_30()}));
    assert!(err && text.contains("extension"), "{text}");
    let (err, _) = s
        .edit(json!({"path": "in.docx", "output": "o.docx", "edits": replace_30(), "force": true}));
    assert!(err);
}

#[test]
fn mcp_edit_no_overwrite() {
    let d = temp_root("overwrite");
    docx(&d.join("in.docx"), BODY);
    std::fs::write(d.join("out.docx"), b"keep me").unwrap();
    let mut s = Server::start(&d);
    let (err, text) =
        s.edit(json!({"path": "in.docx", "output": "out.docx", "edits": replace_30()}));
    assert!(err && text.contains("already exists"), "{text}");
    assert_eq!(std::fs::read(d.join("out.docx")).unwrap(), b"keep me");
    let (err, text) = s.edit(
        json!({"path": "in.docx", "output": "out.docx", "edits": replace_30(), "overwrite": true}),
    );
    assert!(!err, "{text}");
    assert!(part(&d.join("out.docx"), "word/document.xml").contains("45 days"));
    // Editing a file in place is the same output path with overwrite.
    let (err, text) = s.edit(json!({"path": "out.docx", "output": "out.docx", "edits": [{"op": "accept_changes"}], "overwrite": true}));
    assert!(!err, "{text}");
    assert!(!part(&d.join("out.docx"), "word/document.xml").contains("<w:ins"));
}

#[test]
fn mcp_edit_failures_write_nothing() {
    let d = temp_root("fail");
    docx(&d.join("in.docx"), BODY);
    let mut s = Server::start(&d);
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "out.docx", "edits": [{"op": "replace", "find": "30 days", "with": "x"}, {"op": "replace", "find": "absent", "with": "y"}]}));
    assert!(err && text.contains("no match"), "{text}");
    assert!(!d.join("out.docx").exists());
    let (err, text) =
        s.edit(json!({"path": "in.docx", "output": "out.docx", "edits": [{"op": "bogus"}]}));
    assert!(err && text.contains("unknown op"), "{text}");
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "out.docx", "edits": []}));
    assert!(err, "{text}");
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "out.docx"}));
    assert!(err && text.contains("`edits` is required"), "{text}");
}

#[test]
fn mcp_edit_excel_and_formula_check() {
    let d = temp_root("excel");
    // A workbook written by the writer tool of the same server.
    let mut s = Server::start(&d);
    let r = s.request(
        "tools/call",
        json!({"name": "write_office_file", "arguments": {"path": "b.xlsx", "content": {"sheets": [{"name": "Data", "rows": [["a", 1], ["b", 2]]}]}}}),
    );
    assert_eq!(r["result"]["isError"], false, "{r}");
    let (err, text) = s.edit(json!({"path": "b.xlsx", "output": "o.xlsx", "edits": [{"op": "set", "cell": "B3", "formula": "SUM(B1:B2)"}, {"op": "set", "cell": "Data!C1", "value": "hi"}]}));
    assert!(!err, "{text}");
    assert!(
        text.contains("set Data!B3") && text.contains("set Data!C1"),
        "{text}"
    );
    assert!(part(&d.join("o.xlsx"), "xl/worksheets/sheet1.xml").contains("<f>SUM(B1:B2)</f>"));
    // A formula write_office_file would refuse is refused here too.
    let (err, text) = s.edit(json!({"path": "b.xlsx", "output": "o2.xlsx", "edits": [{"op": "set", "cell": "B3", "formula": "WEBSERVICE(\"http://example.com\")"}]}));
    assert!(err && text.contains("not allowed"), "{text}");
    assert!(!d.join("o2.xlsx").exists());
    // Word edits do not apply to a workbook.
    let (err, text) = s.edit(json!({"path": "b.xlsx", "output": "o3.xlsx", "edits": [{"op": "replace", "find": "a", "with": "b"}]}));
    assert!(err && text.contains("does not apply"), "{text}");
}

/// A macro-enabled Word package saved under a .docx name: `ct` is its content types, `extra` more parts.
fn disguised(path: &Path, ct: &str, extra: &[(&str, &[u8])]) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let doc = format!(r#"<w:document xmlns:w="{W}"><w:body>{BODY}</w:body></w:document>"#);
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#),
        ("word/document.xml", doc.as_bytes()),
    ];
    parts.extend_from_slice(extra);
    for (n, b) in parts {
        z.start_file(n, o).unwrap();
        z.write_all(b).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn mcp_edit_refuses_macros_under_a_docx_name() {
    let d = temp_root("disguised");
    let plain_ct =
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#;
    let macro_ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.document.macroEnabled.main+xml"/></Types>"#;
    disguised(&d.join("by-type.docx"), macro_ct, &[]);
    disguised(
        &d.join("by-part.docx"),
        plain_ct,
        &[("word/vbaProject.bin", b"\xD0\xCF\x11\xE0")],
    );
    let mut s = Server::start(&d);
    for name in ["by-type.docx", "by-part.docx"] {
        let (err, text) = s.edit(json!({"path": name, "output": "o.docx", "edits": replace_30()}));
        assert!(err && text.contains("macros"), "{name}: {text}");
        assert!(!d.join("o.docx").exists());
    }
    // An ordinary file is still edited.
    docx(&d.join("in.docx"), BODY);
    let (err, text) = s.edit(json!({"path": "in.docx", "output": "o.docx", "edits": replace_30()}));
    assert!(!err, "{text}");
}
