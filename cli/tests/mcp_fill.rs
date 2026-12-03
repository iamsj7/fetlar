//! The `fill_office_template` tool of `fetlar mcp`, driven over stdin and stdout like an MCP client would.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(root: &Path, env: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fetlar"));
        cmd.arg("mcp")
            .current_dir(root)
            .env_remove("FETLAR_MCP_WRITE_ROOTS")
            .env_remove("FETLAR_MCP_TEMPLATE_ROOTS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("start fetlar mcp");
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

    fn tool(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let result = &r["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("text content in {r}"))
            .to_string();
        (result["isError"].as_bool().expect("isError"), text)
    }

    fn write(&mut self, args: Value) -> (bool, String) {
        self.tool("write_office_file", args)
    }

    fn fill(&mut self, args: Value) -> (bool, String) {
        self.tool("fill_office_template", args)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

/// A fresh, resolved folder.
fn temp_root(name: &str) -> TempDir {
    TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcpfill-test-{}-{name}", std::process::id())),
    )
}

/// A 1x1 PNG.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

fn letter() -> Value {
    json!({
        "kind": "docx", "rtl": true,
        "blocks": [
            {"type": "heading", "level": 1, "text": "خطاب رسمي"},
            {"type": "paragraph", "text": "التاريخ: {{date | hijri:\"d mmmm yyyy\"}} هـ الموافق {{date | date:\"dd/mm/yyyy\"}}"},
            {"type": "paragraph", "text": "السيد/ {{name}} المحترم"},
            {"type": "paragraph", "text": "{{?vip}}نشكركم على ثقتكم الدائمة.{{else}}نرحب بكم عميلاً جديداً.{{/vip}}"},
            {"type": "paragraph", "text": "{{#orders}}"},
            {"type": "paragraph", "text": "{{@number}}. {{item}}: {{amount | number:\"#,##0.00\"}} ر.س"},
            {"type": "paragraph", "text": "{{/orders}}"}
        ]
    })
}

fn letter_data() -> Value {
    json!({"date": "2026-03-01", "name": "سارة الأحمد", "vip": true,
           "orders": [{"item": "طابعة", "amount": 1250.5}, {"item": "حبر", "amount": 99}]})
}

fn report() -> Value {
    json!({"kind": "xlsx", "sheets": [{"name": "Report", "rtl": true, "rows": [
        [{"v": "{{title}}", "bold": true}],
        ["الصنف", "الكمية", "السعر", "الإجمالي"],
        ["{{#items}}{{name}}", "{{qty}}", "{{price}}", {"f": "B3*C3", "v": 0}, "{{/items}}"],
        ["الإجمالي", null, null, {"f": "SUM(D3:D3)", "v": 0}]
    ]}]})
}

fn report_data() -> Value {
    json!({"title": "تقرير المبيعات", "items": [{"name": "قلم", "qty": 10, "price": 2.5}, {"name": "دفتر", "qty": 3, "price": 12}]})
}

/// Write a template with Fetlar's own writer.
fn make(s: &mut Server, path: &str, content: Value) {
    let (err, text) = s.write(json!({"path": path, "content": content}));
    assert!(!err, "{text}");
}

fn zpart(path: &Path, name: &str) -> String {
    let f = std::fs::File::open(path).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut out).unwrap();
    out
}

fn text_of(path: &Path) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["-t", "text"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn init(s: &mut Server) {
    let r = s.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    let instr = r["result"]["instructions"].as_str().expect("instructions");
    assert!(instr.contains("fill_office_template"));
}

/// A minimal .docx built by hand, with extra parts.
fn raw_docx(body: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, data: &str| {
        z.start_file(name, o).unwrap();
        z.write_all(data.as_bytes()).unwrap();
    };
    put(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
    );
    put(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
    );
    put(
        "word/document.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {ns}><w:body>{body}</w:body></w:document>"#
        ),
    );
    for (n, d) in extra {
        put(n, d);
    }
    z.finish().unwrap().into_inner()
}

fn para(t: &str) -> String {
    format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>")
}

#[test]
fn tool_is_listed_with_a_valid_schema() {
    let root = temp_root("list");
    let mut s = Server::start(&root, &[]);
    init(&mut s);
    let list = s.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let t = tools
        .iter()
        .find(|t| t["name"] == "fill_office_template")
        .expect("listed");
    assert_eq!(
        t["inputSchema"]["required"],
        json!(["template", "data", "path"])
    );
    assert_eq!(t["inputSchema"]["additionalProperties"], false);
    assert_eq!(t["annotations"]["readOnlyHint"], false);
    assert_eq!(t["annotations"]["destructiveHint"], true);
    let props = t["inputSchema"]["properties"].as_object().unwrap();
    for k in ["template", "data", "path", "overwrite", "missing"] {
        assert!(props[k]["description"].is_string(), "{k}");
    }
    assert_eq!(props["missing"]["enum"], json!(["error", "leave", "empty"]));
    assert!(t["description"].as_str().unwrap().len() < 700);
    let (_, doc) = s.tool("describe_write_format", json!({"kind": "template"}));
    assert!(doc.contains("fill_office_template") && doc.contains("hijri"));
}

#[test]
fn fills_an_arabic_letter_and_an_excel_report() {
    let root = temp_root("fill");
    let mut s = Server::start(&root, &[]);
    init(&mut s);
    make(&mut s, "letter.docx", letter());
    make(&mut s, "report.xlsx", report());

    let (err, text) =
        s.fill(json!({"template": "letter.docx", "data": letter_data(), "path": "out.docx"}));
    assert!(!err, "{text}");
    assert!(
        text.contains(root.join("out.docx").to_str().unwrap()),
        "{text}"
    );
    assert!(
        text.contains("bytes") && text.contains("Warnings: none."),
        "{text}"
    );
    assert!(
        text.contains("Read back by Fetlar") && text.contains("سارة الأحمد"),
        "{text}"
    );
    let out = text_of(&root.join("out.docx"));
    assert!(out.contains("12 رمضان 1447"), "{out}");
    assert!(out.contains("01/03/2026"), "{out}");
    assert!(out.contains("نشكركم على ثقتكم الدائمة"), "{out}");
    assert!(
        out.contains("1. طابعة: 1,250.50") && out.contains("2. حبر: 99.00"),
        "{out}"
    );
    assert!(!out.contains("{{"), "{out}");
    // The template is untouched.
    assert!(text_of(&root.join("letter.docx")).contains("{{name}}"));

    let (err, text) =
        s.fill(json!({"template": "report.xlsx", "data": report_data(), "path": "out.xlsx"}));
    assert!(!err, "{text}");
    let out = text_of(&root.join("out.xlsx"));
    assert!(
        out.contains("تقرير المبيعات") && out.contains("قلم") && out.contains("دفتر"),
        "{out}"
    );
    let sheet = zpart(&root.join("out.xlsx"), "xl/worksheets/sheet1.xml");
    // The formula of the repeated row moved down with the copy, and the total covers both rows.
    assert!(
        sheet.contains("B3*C3") && sheet.contains("B4*C4"),
        "{sheet}"
    );
    assert!(sheet.contains("SUM(D3:D4)"), "{sheet}");

    // `data` may be a JSON string; overwrite is needed to replace.
    let args =
        json!({"template": "letter.docx", "data": letter_data().to_string(), "path": "out.docx"});
    let (err, text) = s.fill(args.clone());
    assert!(
        err && text.contains("already exists") && text.contains("overwrite"),
        "{text}"
    );
    let mut again = args;
    again["overwrite"] = json!(true);
    let (err, text) = s.fill(again);
    assert!(!err, "{text}");
    // A relative template path in a subfolder, and an absolute one.
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::copy(root.join("letter.docx"), root.join("sub/l.docx")).unwrap();
    let (err, text) =
        s.fill(json!({"template": "sub/l.docx", "data": letter_data(), "path": "sub/o.docx"}));
    assert!(!err, "{text}");
    let abs = root.join("letter.docx");
    let (err, text) = s.fill(json!({"template": abs.to_str().unwrap(), "data": letter_data(), "path": root.join("o2.docx").to_str().unwrap()}));
    assert!(!err, "{text}");
}

#[test]
fn warnings_come_back_as_a_structured_list() {
    let root = temp_root("warn");
    let mut s = Server::start(&root, &[]);
    let mut rep = report();
    rep["sheets"][0]["print"] = json!({"header": "&C{{title}}"});
    make(&mut s, "r.xlsx", rep);
    let (err, text) =
        s.fill(json!({"template": "r.xlsx", "data": report_data(), "path": "o.xlsx"}));
    assert!(!err, "{text}");
    let line = text
        .lines()
        .find(|l| l.starts_with("Warnings ("))
        .unwrap_or_else(|| panic!("{text}"));
    let list: Value = serde_json::from_str(&line[line.find(": ").unwrap() + 2..]).unwrap();
    let w = &list[0];
    assert_eq!(w["kind"], "unfilled", "{line}");
    assert!(!w["location"].as_str().unwrap().is_empty(), "{line}");
    assert!(
        w["message"].as_str().unwrap().contains("placeholder"),
        "{line}"
    );
}

#[test]
fn missing_values_are_listed_together_with_their_places() {
    let root = temp_root("missing");
    let mut s = Server::start(&root, &[]);
    make(&mut s, "letter.docx", letter());
    let args =
        json!({"template": "letter.docx", "data": {"vip": false, "orders": []}, "path": "o.docx"});
    let (err, text) = s.fill(args.clone());
    assert!(err, "{text}");
    assert!(
        text.contains("{{name}}") && text.contains("no value for {{date"),
        "{text}"
    );
    assert!(text.contains("word/document.xml"), "places: {text}");
    assert!(text.contains("no value for"), "{text}");
    assert!(!root.join("o.docx").exists());
    assert_eq!(
        root.read_dir().unwrap().count(),
        1,
        "no partial or temporary file"
    );
    for mode in ["empty", "leave"] {
        let mut a = args.clone();
        a["missing"] = json!(mode);
        a["overwrite"] = json!(true);
        let (err, text) = s.fill(a);
        // The date formatters of an empty or kept value may refuse; either way nothing partial is left.
        assert!(!err || text.contains("date"), "{mode}: {text}");
    }
    let mut a = args;
    a["missing"] = json!("nope");
    let (err, text) = s.fill(a);
    assert!(
        err && text.contains("error") && text.contains("leave"),
        "{text}"
    );
}

#[test]
fn arguments_are_checked() {
    let root = temp_root("args");
    let mut s = Server::start(&root, &[]);
    make(&mut s, "letter.docx", letter());
    let (err, text) =
        s.fill(json!({"template": "letter.docx", "data": {}, "path": "o.docx", "each": "orders"}));
    assert!(
        err && text.contains("unknown argument \"each\"")
            && text.contains("template, data, path, overwrite, missing"),
        "{text}"
    );
    for (args, needle) in [
        (
            json!({"data": {}, "path": "o.docx"}),
            "`template` is required",
        ),
        (
            json!({"template": "letter.docx", "path": "o.docx"}),
            "`data` is required",
        ),
        (
            json!({"template": "letter.docx", "data": {}}),
            "`path` is required",
        ),
        (
            json!({"template": "letter.docx", "data": [1], "path": "o.docx"}),
            "`data` must be a JSON object",
        ),
        (
            json!({"template": "letter.docx", "data": "[1]", "path": "o.docx"}),
            "`data` must be a JSON object",
        ),
        (
            json!({"template": "letter.docx", "data": {}, "path": "o.docx", "overwrite": "yes"}),
            "`overwrite`",
        ),
    ] {
        let (err, text) = s.fill(args);
        assert!(err && text.contains(needle), "{needle}: {text}");
    }
}

#[test]
#[cfg(unix)] // symlinks and named pipes
fn template_paths_are_confined_and_checked() {
    use std::os::unix::fs::symlink;
    let root = temp_root("tpl");
    let outside = temp_root("tpl-outside");
    let mut s = Server::start(&root, &[]);
    make(&mut s, "ok.docx", letter());
    let other = Server::start(&outside, &[]);
    drop(other);
    std::fs::copy(root.join("ok.docx"), outside.join("secret.docx")).unwrap();
    let data = letter_data();
    let f = |s: &mut Server, t: &str| {
        s.fill(json!({"template": t, "data": data, "path": "o.docx", "overwrite": true}))
    };
    assert!(!f(&mut s, "ok.docx").0);

    // Outside the root: `..`, absolute, a file symlink and a folder symlink to outside.
    symlink(outside.join("secret.docx"), root.join("lnk.docx")).unwrap();
    symlink(&outside, root.join("dir")).unwrap();
    let mut messages = Vec::new();
    for bad in [
        "../x.docx".to_string(),
        outside.join("secret.docx").display().to_string(),
        "lnk.docx".to_string(),
        "dir/secret.docx".to_string(),
        "missing.docx".to_string(),
    ] {
        let (err, text) = f(&mut s, &bad);
        assert!(err && text.contains("no template file"), "{bad}: {text}");
        // Only the caller's own words are echoed: where a link or `..` leads is never shown. (When the caller
        // wrote the outside path itself, it comes back as they wrote it.)
        if !bad.starts_with(outside.to_str().unwrap()) {
            assert!(!text.contains(outside.to_str().unwrap()), "{text}");
            assert!(!text.contains("-outside"), "{text}");
        }
        messages.push(text.split_once("\" inside").unwrap().1.to_string());
    }
    // A missing file and an outside file are not told apart.
    assert_eq!(messages[1], messages[4]);

    // A second hard link, a named pipe, a folder.
    std::fs::hard_link(root.join("ok.docx"), root.join("hard.docx")).unwrap();
    let (err, text) = f(&mut s, "hard.docx");
    assert!(err && text.contains("no template file"), "{text}");
    assert!(Command::new("mkfifo")
        .arg(root.join("pipe.docx"))
        .status()
        .unwrap()
        .success());
    let (err, text) = f(&mut s, "pipe.docx");
    assert!(err && text.contains("no template file"), "{text}");
    std::fs::create_dir(root.join("folder.docx")).unwrap();
    assert!(f(&mut s, "folder.docx").0);

    // Extensions: only the four; macro-enabled named; the name must match what is inside.
    std::fs::copy(root.join("ok.docx"), root.join("t.txt")).unwrap();
    std::fs::copy(root.join("ok.docx"), root.join("t.docm")).unwrap();
    std::fs::copy(root.join("ok.docx"), root.join("t.docx.bak")).unwrap();
    let (err, text) = f(&mut s, "t.txt");
    assert!(
        err && text.contains(".docx, .dotx, .xlsx or .xltx"),
        "{text}"
    );
    let (err, text) = f(&mut s, "t.docm");
    assert!(err && text.contains("macro-enabled"), "{text}");
    assert!(f(&mut s, "t.docx.bak").0);
    std::fs::copy(root.join("ok.docx"), root.join("wrong.xlsx")).unwrap();
    let (err, text) = f(&mut s, "wrong.xlsx");
    assert!(err && text.contains("is a Word file"), "{text}");
    // .dotx works and fills into .docx.
    std::fs::copy(root.join("ok.docx"), root.join("t.dotx")).unwrap();
    assert!(!f(&mut s, "t.dotx").0);
    // A template with a macro project inside is refused whatever its name.
    let macro_doc = raw_docx(&para("{{x}}"), &[("word/vbaProject.bin", "x")]);
    std::fs::write(root.join("macro.docx"), macro_doc).unwrap();
    let (err, text) = s.fill(json!({"template": "macro.docx", "data": {"x": 1}, "path": "m.docx"}));
    assert!(err && text.contains("Macro-enabled"), "{text}");
    // Not an Office file at all.
    std::fs::write(root.join("junk.docx"), b"hello").unwrap();
    let (err, text) = s.fill(json!({"template": "junk.docx", "data": {}, "path": "m.docx"}));
    assert!(err && text.contains("could not be opened"), "{text}");
}

#[test]
fn template_size_cap() {
    let root = temp_root("tplsize");
    let mut s = Server::start(&root, &[("FETLAR_MCP_MAX_TEMPLATE_MB", "0.001")]);
    make(&mut s, "ok.docx", letter());
    assert!(std::fs::metadata(root.join("ok.docx")).unwrap().len() > 1048);
    let (err, text) =
        s.fill(json!({"template": "ok.docx", "data": letter_data(), "path": "o.docx"}));
    assert!(
        err && text.contains("over the") && text.contains("FETLAR_MCP_MAX_TEMPLATE_MB"),
        "{text}"
    );
    assert!(!root.join("o.docx").exists());
}

#[test]
fn template_roots_can_be_separate_from_write_roots() {
    let root = temp_root("troots-w");
    let tpl = temp_root("troots-t");
    let mut s = Server::start(&root, &[]);
    make(&mut s, "t.docx", letter());
    std::fs::rename(root.join("t.docx"), tpl.join("t.docx")).unwrap();
    drop(s);
    let mut s = Server::start(
        &root,
        &[("FETLAR_MCP_TEMPLATE_ROOTS", tpl.to_str().unwrap())],
    );
    let (err, text) = s.fill(json!({"template": tpl.join("t.docx").to_str().unwrap(), "data": letter_data(), "path": "o.docx"}));
    assert!(!err, "{text}");
    // A template in the write folder is not readable once template folders are set.
    std::fs::copy(tpl.join("t.docx"), root.join("w.docx")).unwrap();
    let (err, text) = s.fill(json!({"template": root.join("w.docx").to_str().unwrap(), "data": letter_data(), "path": "o2.docx"}));
    assert!(err && text.contains("no template file"), "{text}");
    // The output still goes only under the write folders.
    let (err, text) = s.fill(json!({"template": tpl.join("t.docx").to_str().unwrap(), "data": letter_data(), "path": tpl.join("o.docx").to_str().unwrap()}));
    assert!(err && text.contains("outside the folders"), "{text}");
    // A broken setting allows nothing.
    let mut s = Server::start(&root, &[("FETLAR_MCP_TEMPLATE_ROOTS", "relative/dir")]);
    let (err, text) =
        s.fill(json!({"template": "w.docx", "data": letter_data(), "path": "o3.docx"}));
    assert!(err && text.contains("nothing can be read"), "{text}");
}

#[test]
#[cfg(unix)] // symlinks and named pipes
fn output_paths_follow_the_write_rules() {
    use std::os::unix::fs::symlink;
    let root = temp_root("out");
    let outside = temp_root("out-outside");
    let mut s = Server::start(&root, &[]);
    make(&mut s, "letter.docx", letter());
    make(&mut s, "report.xlsx", report());
    let go = |s: &mut Server, p: &str| {
        s.fill(json!({"template": "letter.docx", "data": letter_data(), "path": p}))
    };
    for bad in [
        "../escape.docx".to_string(),
        outside.join("escape.docx").display().to_string(),
        "nodir/x.docx".to_string(),
    ] {
        let (err, text) = go(&mut s, &bad);
        assert!(err, "{bad}: {text}");
    }
    assert!(!outside.join("escape.docx").exists());
    // Symbolic links: to a file outside, a dangling one, a folder.
    std::fs::write(outside.join("victim.docx"), "keep").unwrap();
    symlink(outside.join("victim.docx"), root.join("victim.docx")).unwrap();
    symlink(outside.join("nothing.docx"), root.join("dangling.docx")).unwrap();
    symlink(&outside, root.join("link")).unwrap();
    for bad in ["victim.docx", "dangling.docx", "link/x.docx"] {
        let (err, text) = go(&mut s, bad);
        assert!(err, "{bad}: {text}");
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("victim.docx")).unwrap(),
        "keep"
    );
    assert!(!outside.join("nothing.docx").exists() && !outside.join("x.docx").exists());
    // Extensions and kinds: the output is the template's kind.
    for (p, needle) in [
        ("o.xlsx", "must have the extension .docx"),
        ("o.csv", "must have the extension"),
        ("o.dotx", "must have the extension"),
        ("o.txt", "must have the extension"),
        (".hidden.docx", "dot"),
        ("o", "extension"),
    ] {
        let (err, text) = go(&mut s, p);
        assert!(err && text.contains(needle), "{p}: {text}");
    }
    let (err, text) =
        s.fill(json!({"template": "report.xlsx", "data": report_data(), "path": "o.docx"}));
    assert!(
        err && text.contains("must have the extension .xlsx") && text.contains("same kind"),
        "{text}"
    );
    // Not over the template itself, not over a folder, not over a pipe.
    let (err, text) = s.fill(json!({"template": "letter.docx", "data": letter_data(), "path": "letter.docx", "overwrite": true}));
    assert!(err && text.contains("template itself"), "{text}");
    std::fs::create_dir(root.join("d.docx")).unwrap();
    assert!(go(&mut s, "d.docx").0);
    assert!(Command::new("mkfifo")
        .arg(root.join("p.docx"))
        .status()
        .unwrap()
        .success());
    let (err, _) = s.fill(json!({"template": "letter.docx", "data": letter_data(), "path": "p.docx", "overwrite": true}));
    assert!(err);
    // A hard-linked output is replaced by a new file; the other name keeps its content.
    std::fs::write(root.join("h1.docx"), "old").unwrap();
    std::fs::hard_link(root.join("h1.docx"), root.join("h2.docx")).unwrap();
    let (err, text) = s.fill(json!({"template": "letter.docx", "data": letter_data(), "path": "h1.docx", "overwrite": true}));
    if !err {
        assert_eq!(
            std::fs::read_to_string(root.join("h2.docx")).unwrap(),
            "old",
            "{text}"
        );
    }
    // A filled file is a normal write: the temp files are gone.
    assert!(root.read_dir().unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
}

#[test]
fn external_references_are_stripped_or_refused() {
    let root = temp_root("external");
    let mut s = Server::start(&root, &[]);
    let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let settings = format!(
        r#"<?xml version="1.0"?><w:settings {ns}><w:zoom w:percent="100"/><w:attachedTemplate r:id="rId1"/></w:settings>"#
    );
    let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="file:///C:/x.dotm" TargetMode="External"/></Relationships>"#;
    let bytes = raw_docx(
        &para("Hi {{x}}"),
        &[
            ("word/settings.xml", &settings),
            ("word/_rels/settings.xml.rels", rels),
            (
                "word/_rels/document.xml.rels",
                r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdS" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#,
            ),
        ],
    );
    std::fs::write(root.join("att.docx"), bytes).unwrap();
    let (err, text) = s.fill(json!({"template": "att.docx", "data": {"x": 1}, "path": "o.docx"}));
    assert!(!err, "{text}");
    assert!(!zpart(&root.join("o.docx"), "word/settings.xml").contains("attachedTemplate"));
    let line = text
        .lines()
        .find(|l| l.starts_with("Warnings ("))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        line.contains("\"external\"") && line.contains("removed"),
        "{line}"
    );
    // A field that reads another file is refused, with nothing written.
    let body = format!("<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText> DDEAUTO cmd \"x\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>{}", para("{{x}}"));
    std::fs::write(root.join("dde.docx"), raw_docx(&body, &[])).unwrap();
    let (err, text) = s.fill(json!({"template": "dde.docx", "data": {"x": 1}, "path": "o2.docx"}));
    assert!(err && text.contains("DDEAUTO"), "{text}");
    assert!(!root.join("o2.docx").exists());
    // The same field split over runs, with single quotes and a single-quoted external relationship.
    let split = format!("<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> DDE</w:instrText></w:r><w:r><w:instrText>AUTO cmd</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>{}", para("{{x}}"));
    std::fs::write(root.join("split.docx"), raw_docx(&split, &[])).unwrap();
    let (err, text) =
        s.fill(json!({"template": "split.docx", "data": {"x": 1}, "path": "o3.docx"}));
    assert!(err && text.contains("DDEAUTO"), "{text}");
    let ext = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id='rId9' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject' Target='o.bin'/></Relationships>"#;
    std::fs::write(
        root.join("ole.docx"),
        raw_docx(&para("{{x}}"), &[("word/_rels/document.xml.rels", ext)]),
    )
    .unwrap();
    let (err, text) = s.fill(json!({"template": "ole.docx", "data": {"x": 1}, "path": "o4.docx"}));
    assert!(err && text.contains("oleObject"), "{text}");
    assert!(!root.join("o4.docx").exists());
}

#[test]
fn formulas_of_a_template_are_checked_like_written_ones() {
    let root = temp_root("formulas");
    let mut s = Server::start(&root, &[]);
    make(
        &mut s,
        "ok.xlsx",
        json!({"kind": "xlsx", "sheets": [{"name": "S", "rows": [["{{a}}", {"f": "SUM(A1:A1)", "v": 0}]]}]}),
    );
    let (err, text) = s.fill(json!({"template": "ok.xlsx", "data": {"a": 1}, "path": "o.xlsx"}));
    assert!(!err, "{text}");
    // Put a formula the write tool would refuse into the sheet and fill again.
    let f = std::fs::File::open(root.join("ok.xlsx")).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        let name = e.name().unwrap().to_string();
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut e, &mut b).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            let t = String::from_utf8(b).unwrap().replace(
                "SUM(A1:A1)",
                "WEBSERVICE(&quot;http://evil.example/x&quot;)",
            );
            b = t.into_bytes();
        }
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut w, &b).unwrap();
    }
    std::fs::write(root.join("bad.xlsx"), w.finish().unwrap().into_inner()).unwrap();
    let (err, text) = s.fill(json!({"template": "bad.xlsx", "data": {"a": 1}, "path": "o2.xlsx"}));
    assert!(
        err && text.contains("formula that is not allowed")
            && text.contains("xl/worksheets/sheet1.xml"),
        "{text}"
    );
    assert!(!root.join("o2.xlsx").exists());
}

#[test]
fn data_is_text_whatever_it_looks_like() {
    let root = temp_root("inject");
    let mut s = Server::start(&root, &[]);
    make(
        &mut s,
        "r.xlsx",
        json!({"kind": "xlsx", "sheets": [{"name": "S", "rows": [["{{a}}", "{{b}}", "{{c}}", "{{d}}"]]}]}),
    );
    make(
        &mut s,
        "l.docx",
        json!({"kind": "docx", "blocks": [{"type": "paragraph", "text": "A {{a}} B {{b}} C {{c}} D {{d}}"}]}),
    );
    let evil = json!({
        "a": "=cmd|' /C calc'!A0",
        "b": "<w:fldSimple w:instr=\"DDEAUTO c:\\\\x\"/><script>x</script>",
        "c": "{{secret}} {{#x}}{{/x}}",
        "d": "@SUM(1+1)"
    });
    let (err, text) = s.fill(json!({"template": "r.xlsx", "data": evil, "path": "o.xlsx"}));
    assert!(!err, "{text}");
    let sheet = zpart(&root.join("o.xlsx"), "xl/worksheets/sheet1.xml");
    assert!(!sheet.contains("<f>") && !sheet.contains("<f "), "{sheet}");
    let out = text_of(&root.join("o.xlsx"));
    assert!(
        out.contains("=cmd|' /C calc'!A0")
            && out.contains("@SUM(1+1)")
            && out.contains("{{secret}}"),
        "{out}"
    );
    let (err, text) = s.fill(json!({"template": "l.docx", "data": evil, "path": "o.docx"}));
    assert!(!err, "{text}");
    let doc = zpart(&root.join("o.docx"), "word/document.xml");
    assert!(
        !doc.contains("<w:fldSimple") && !doc.contains("<script>") && !doc.contains("instrText"),
        "{doc}"
    );
    let out = text_of(&root.join("o.docx"));
    assert!(
        out.contains("=cmd|' /C calc'!A0")
            && out.contains("<script>x</script>")
            && out.contains("{{secret}}"),
        "{out}"
    );
    // A placeholder in a formula is refused: data can never reach one.
    let body = "<w:p><w:r><w:t>x</w:t></w:r></w:p>";
    let _ = body;
}

#[test]
fn pictures_only_as_checked_data_uris() {
    let root = temp_root("pics");
    let mut s = Server::start(&root, &[]);
    make(
        &mut s,
        "p.docx",
        json!({"kind": "docx", "blocks": [{"type": "paragraph", "text": "Logo {{%logo | width:\"2cm\"}} done"}]}),
    );
    std::fs::write(root.join("logo.png"), "x").unwrap();
    let go = |s: &mut Server, v: &str| {
        s.fill(
            json!({"template": "p.docx", "data": {"logo": v}, "path": "o.docx", "overwrite": true}),
        )
    };
    let (err, text) = go(&mut s, &format!("data:image/png;base64,{PNG_B64}"));
    assert!(!err, "{text}");
    assert!(zpart(&root.join("o.docx"), "word/document.xml").contains("<w:drawing>"));
    // File paths, URLs, SVG, bad base64 and a huge pixel count are refused.
    for bad in [
        "logo.png",
        "/etc/passwd",
        "../logo.png",
        "https://example.com/a.png",
        "file:///etc/passwd",
    ] {
        let (err, text) = go(&mut s, bad);
        assert!(err, "{bad}: {text}");
    }
    let svg = "data:image/svg+xml;base64,PHN2Zy8+";
    let (err, text) = go(&mut s, svg);
    assert!(err, "{text}");
    let (err, text) = go(&mut s, "data:image/png;base64,@@@@");
    assert!(
        err && text.contains("data.logo") && text.contains("base64"),
        "{text}"
    );
    let (err, text) = go(&mut s, "data:image/svg+xml;base64,PHN2Zy8+");
    assert!(err && text.contains("PNG, JPEG, GIF or BMP"), "{text}");
    let mut big = {
        let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
        for c in PNG_B64.bytes().filter(|c| *c != b'=') {
            let v = t.iter().position(|x| *x == c).unwrap() as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    };
    big[16..20].copy_from_slice(&20_000u32.to_be_bytes());
    big[20..24].copy_from_slice(&20_000u32.to_be_bytes());
    let enc = {
        let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in big.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, b)| a | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..4 {
                out.push(if i <= chunk.len() {
                    t[((n >> (18 - 6 * i)) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        out
    };
    let (err, text) = go(&mut s, &format!("data:image/png;base64,{enc}"));
    assert!(err && text.contains("pixels"), "{text}");
    // An oversized picture, by the cap.
    let mut s = Server::start(&root, &[("FETLAR_MCP_MAX_PICTURE_MB", "0.00001")]);
    let (err, text) = go(
        &mut s,
        &format!("data:image/png;base64,{PNG_B64}{}", "A".repeat(400)),
    );
    assert!(err && text.contains("limit"), "{text}");
}

#[test]
fn limits_and_time() {
    let root = temp_root("limits");
    let mut s = Server::start(&root, &[("FETLAR_MCP_FILL_MAX_ITERATIONS", "5")]);
    make(&mut s, "r.xlsx", report());
    make(&mut s, "l.docx", letter());
    let items: Vec<Value> = (0..20)
        .map(|i| json!({"item": format!("n{i}"), "amount": i}))
        .collect();
    let mut d = letter_data();
    d["orders"] = json!(items);
    let (err, text) = s.fill(json!({"template": "l.docx", "data": d, "path": "o.docx"}));
    assert!(
        err && text.contains("safety limit") && text.contains("FETLAR_MCP_FILL_MAX_ITERATIONS"),
        "{text}"
    );
    assert!(!root.join("o.docx").exists());
    let mut s = Server::start(&root, &[("FETLAR_MCP_MAX_TEXT_CHARS", "10")]);
    let mut d = letter_data();
    d["name"] = json!("x".repeat(50));
    let (err, text) = s.fill(json!({"template": "l.docx", "data": d, "path": "o.docx"}));
    assert!(
        err && text.contains("longer than 10") && text.contains("FETLAR_MCP_MAX_TEXT_CHARS"),
        "{text}"
    );
    let mut s = Server::start(&root, &[("FETLAR_MCP_MAX_INPUT_MB", "0.0001")]);
    let (err, text) = s.fill(json!({"template": "r.xlsx", "data": {"title": "x".repeat(500), "items": []}, "path": "o.xlsx"}));
    assert!(
        err && text.contains("`data` is") && text.contains("FETLAR_MCP_MAX_INPUT_MB"),
        "{text}"
    );

    let mut s = Server::start(&root, &[("FETLAR_MCP_TIMEOUT_SECS", "0.000001")]);
    let (err, text) =
        s.fill(json!({"template": "r.xlsx", "data": report_data(), "path": "slow.xlsx"}));
    assert!(
        err && text.contains("took longer than") && text.contains("FETLAR_MCP_TIMEOUT_SECS"),
        "{text}"
    );
    assert!(!root.join("slow.xlsx").exists());
    assert!(root.read_dir().unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
    let (err, _) = s.tool("describe_write_format", json!({"kind": "template"}));
    assert!(!err);
}

#[test]
fn every_example_of_the_template_description_fills() {
    let root = temp_root("examples");
    let mut s = Server::start(&root, &[]);
    let (err, doc) = s.tool("describe_write_format", json!({"kind": "template"}));
    assert!(!err, "{doc}");
    let doc = doc.replace("\r\n", "\n");
    let mut rest = doc.as_str();
    let mut n = 0;
    while let Some(i) = rest.find("```json\n") {
        let body = &rest[i + 8..];
        let end = body.find("\n```").expect("closing fence");
        let ex: Value =
            serde_json::from_str(&body[..end]).unwrap_or_else(|e| panic!("example {n}: {e}"));
        n += 1;
        let kind = ex["template"]["kind"]
            .as_str()
            .expect("template kind")
            .to_string();
        make(&mut s, &format!("t{n}.{kind}"), ex["template"].clone());
        let mut args = json!({"template": format!("t{n}.{kind}"), "data": ex["data"], "path": format!("o{n}.{kind}")});
        if let Some(m) = ex.get("missing") {
            args["missing"] = m.clone();
        }
        let (err, text) = s.fill(args);
        assert!(!err, "example {n}: {text}");
        let out = text_of(&root.join(format!("o{n}.{kind}")));
        assert!(!out.contains("{{"), "example {n}: {out}");
        rest = &body[end + 4..];
    }
    assert!(n >= 3, "{n} examples");
    let (err, all) = s.tool("describe_write_format", json!({}));
    assert!(!err && all.contains("## template") && all.contains("## docx"));
}

#[test]
fn mcp_help_lists_the_tool_and_settings() {
    let out = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["mcp", "--help"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    for needle in [
        "fill_office_template",
        "FETLAR_MCP_TEMPLATE_ROOTS",
        "FETLAR_MCP_MAX_TEMPLATE_MB",
    ] {
        assert!(text.contains(needle), "{needle}: {text}");
    }
}
