//! The `compare_office_files` MCP tool, driven like a client would.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod common;

use common::TempDir;
use fetlar::write::docx::{DocxOptions, DocxWriter, ParaFormat, RunFormat};
use fetlar::write::xlsx::{SheetOptions, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: i64,
}

impl Server {
    fn start(env: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fetlar"));
        cmd.arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("start fetlar mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            stdout,
            id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn tool(&mut self, args: Value) -> (bool, String) {
        let r = self.request(
            "tools/call",
            json!({"name": "compare_office_files", "arguments": args}),
        );
        let result = &r["result"];
        (
            result["isError"].as_bool().unwrap(),
            result["content"][0]["text"].as_str().unwrap().to_string(),
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

fn folder(name: &str) -> TempDir {
    TempDir::at(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name))
}

fn docx(dir: &Path, name: &str, paras: &[&str]) -> PathBuf {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    w.heading(1, "4.2 Payment terms").unwrap();
    for p in paras {
        w.text_paragraph(&ParaFormat::new(), p, &RunFormat::new())
            .unwrap();
    }
    let p = dir.join(name);
    std::fs::write(&p, w.finish().unwrap()).unwrap();
    p
}

fn xlsx(dir: &Path, name: &str) -> PathBuf {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("a"), Cell::Int(1)]).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, w.finish().unwrap()).unwrap();
    p
}

/// The JSON after the summary.
fn json_of(text: &str) -> Value {
    let start = text.find("\n{").expect("json") + 1;
    let end = text.rfind('}').expect("json end") + 1;
    serde_json::from_str(&text[start..end]).unwrap()
}

#[test]
fn the_tool_is_listed_with_a_read_only_schema() {
    let mut s = Server::start(&[]);
    let list = s.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let t = tools
        .iter()
        .find(|t| t["name"] == "compare_office_files")
        .expect("listed");
    assert_eq!(
        t["inputSchema"]["required"],
        json!(["old_path", "new_path"])
    );
    assert_eq!(t["inputSchema"]["additionalProperties"], false);
    assert_eq!(t["annotations"]["readOnlyHint"], true);
    for k in [
        "old_path",
        "new_path",
        "formatting",
        "hidden",
        "max_changes",
        "offset",
    ] {
        assert!(
            t["inputSchema"]["properties"][k]["description"].is_string(),
            "{k}"
        );
    }
}

#[test]
fn it_returns_a_summary_and_the_cli_json() {
    let d = folder("mcp_diff_word");
    let a = docx(
        &d,
        "a.docx",
        &["Payment within 30 days of invoice.", "Gone."],
    );
    let b = docx(&d, "b.docx", &["Payment within 60 days of invoice."]);
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(json!({"old_path": a, "new_path": b}));
    assert!(!err, "{text}");
    assert!(text.contains("2 changes: 1 edited, 1 removed."), "{text}");
    let v = json_of(&text);
    // The same JSON `fetlar diff -f json` prints.
    let cli = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["diff", "-f", "json", "--compact"])
        .args([&a, &b])
        .output()
        .unwrap();
    let cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(v, cli);
    assert_eq!(v["changes"][0]["kind"], "edited");
}

#[test]
fn identical_files_say_so_and_csv_pairs_compare() {
    let d = folder("mcp_diff_same");
    let a = docx(&d, "a.docx", &["same"]);
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(json!({"old_path": a, "new_path": a}));
    assert!(!err && text.contains("No differences"), "{text}");
    let (c1, c2) = (d.join("a.csv"), d.join("b.csv"));
    std::fs::write(&c1, "k,v\na,1\nb,2\n").unwrap();
    std::fs::write(&c2, "k,v\na,1\nb,3\n").unwrap();
    let (err, text) = s.tool(json!({"old_path": c1, "new_path": c2}));
    assert!(!err, "{text}");
    assert_eq!(json_of(&text)["changes"][0]["location"]["cell"], "B3");
}

#[test]
fn long_results_come_in_parts() {
    let d = folder("mcp_diff_parts");
    let old: String = (0..30).map(|i| format!("row{i},{i}\n")).collect();
    let new: String = (0..30).map(|i| format!("row{i},{}\n", i + 1)).collect();
    let (a, b) = (d.join("a.csv"), d.join("b.csv"));
    std::fs::write(&a, old).unwrap();
    std::fs::write(&b, new).unwrap();
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(json!({"old_path": a, "new_path": b, "max_changes": 10}));
    assert!(!err, "{text}");
    assert!(
        text.contains("30 changes") && text.contains("offset=10"),
        "{text}"
    );
    assert_eq!(json_of(&text)["changes"].as_array().unwrap().len(), 10);
    let (_, text) = s.tool(json!({"old_path": a, "new_path": b, "max_changes": 10, "offset": 25}));
    assert_eq!(json_of(&text)["changes"].as_array().unwrap().len(), 5);
    assert!(!text.contains("Cut after"), "{text}");
    let (_, text) = s.tool(json!({"old_path": a, "new_path": b, "offset": 99}));
    assert!(text.contains("Nothing left"), "{text}");
}

#[test]
fn bad_pairs_and_bad_paths_are_errors_the_server_survives() {
    let d = folder("mcp_diff_errors");
    let (w, x) = (docx(&d, "a.docx", &["x"]), xlsx(&d, "a.xlsx"));
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(json!({"old_path": w, "new_path": x}));
    assert!(err && text.contains("Files that compare"), "{text}");
    let (err, text) = s.tool(json!({"old_path": w, "new_path": d.join("missing.docx")}));
    assert!(err && text.contains("missing.docx"), "{text}");
    let (err, text) = s.tool(json!({"old_path": w}));
    assert!(err && text.contains("`new_path` is required"), "{text}");
    let (err, text) = s.tool(json!({"old_path": w, "new_path": w, "max_changes": "many"}));
    assert!(err && text.contains("max_changes"), "{text}");
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn the_time_limit_applies() {
    let d = folder("mcp_diff_timeout");
    let a = docx(&d, "a.docx", &["x"]);
    let mut s = Server::start(&[("FETLAR_MCP_TIMEOUT_SECS", "0.000001")]);
    let (err, text) = s.tool(json!({"old_path": a, "new_path": a}));
    assert!(err && text.contains("took longer than"), "{text}");
}

#[test]
fn a_huge_offset_is_an_answer_not_a_crash() {
    let d = folder("mcp_diff_offset");
    let (a, b) = (d.join("a.csv"), d.join("b.csv"));
    std::fs::write(&a, "k,v\na,1\n").unwrap();
    std::fs::write(&b, "k,v\na,2\n").unwrap();
    let mut s = Server::start(&[]);
    let big = u64::MAX;
    let (err, text) =
        s.tool(json!({"old_path": a, "new_path": b, "offset": big, "max_changes": 2000}));
    assert!(!err && text.contains("Nothing left"), "{text}");
    // No changes at all, and an offset past the end.
    let (err, text) = s.tool(json!({"old_path": a, "new_path": a, "offset": big}));
    assert!(!err, "{text}");
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
}
