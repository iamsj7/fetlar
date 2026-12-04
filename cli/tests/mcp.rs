//! `fetlar mcp` driven over stdin and stdout like an MCP client would.

mod common;

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start(env: &[(&str, &str)]) -> Server {
        Server::start_exe(env!("CARGO_BIN_EXE_fetlar"), env)
    }

    fn start_exe(exe: &str, env: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(exe);
        cmd.arg("mcp")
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
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin.as_mut().unwrap(), "{msg}").expect("write");
        self.stdin.as_mut().unwrap().flush().expect("flush");
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read");
        let reply: Value = serde_json::from_str(&line).expect("JSON reply");
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    fn tool(&mut self, id: i64, name: &str, args: Value) -> (bool, String) {
        let r = self.request(id, "tools/call", json!({"name": name, "arguments": args}));
        let result = &r["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .expect("text content")
            .to_string();
        (result["isError"].as_bool().expect("isError"), text)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

fn fixture(name: &str) -> String {
    format!(
        "{}/../crates/fetlar/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn full_session() {
    let mut s = Server::start(&[]);
    let init = s.request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "fetlar");
    s.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let list = s.request(2, "tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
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

    let (err, text) = s.tool(
        3,
        "describe_office_file",
        json!({"path": fixture("xlsx-features.xlsx")}),
    );
    assert!(!err, "{text}");
    assert!(
        text.contains("(xlsx)") && text.contains("- sheet 1:"),
        "{text}"
    );

    // The same Markdown the command line prints (which ends with one extra newline).
    let path = fixture("docx-features.docx");
    let (err, text) = s.tool(4, "read_office_file", json!({"path": path}));
    assert!(!err, "{text}");
    let expected =
        std::fs::read_to_string(fixture("docx-features.docx.md")).expect("golden markdown");
    assert_eq!(text, expected.trim_end_matches('\n'));

    let (err, text) = s.tool(
        5,
        "read_office_file",
        json!({"path": fixture("no-such-file.docx")}),
    );
    assert!(err);
    assert!(text.contains("no-such-file.docx"), "{text}");

    let (err, text) = s.tool(6, "no_such_tool", json!({}));
    assert!(err && text.contains("Unknown tool"), "{text}");

    let pong = s.request(7, "ping", json!({}));
    assert_eq!(pong["result"], json!({}));
}

#[test]
fn timed_out_call_is_an_error_and_the_server_keeps_serving() {
    // A one-microsecond budget is spent before the file is opened.
    let mut s = Server::start(&[("FETLAR_MCP_TIMEOUT_SECS", "0.000001")]);
    let (err, text) = s.tool(
        1,
        "read_office_file",
        json!({"path": fixture("xlsx-features.xlsx")}),
    );
    assert!(err, "{text}");
    assert!(
        text.contains("took longer than") && text.contains("FETLAR_MCP_TIMEOUT_SECS"),
        "{text}"
    );
    let pong = s.request(2, "ping", json!({}));
    assert_eq!(pong["result"], json!({}));
}

#[test]
fn garbage_file_is_an_error_and_the_server_keeps_serving() {
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(1, "read_office_file", json!({"path": fixture("build.py")}));
    assert!(err, "{text}");
    let (err, _) = s.tool(
        2,
        "read_office_file",
        json!({"path": fixture("pptx-features.pptx")}),
    );
    assert!(!err);
}

/// `fetlar update` replaces the program file under a running server: the session keeps working, says once
/// that a restart picks up the new version, and leaves nothing behind when it ends.
#[cfg(unix)]
#[test]
fn tool_calls_keep_working_after_the_program_file_is_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("fetlar-update-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let exe = dir.join("fetlar");
    std::fs::copy(env!("CARGO_BIN_EXE_fetlar"), &exe).unwrap();
    let tmp_s = tmp.to_str().unwrap().to_string();
    let args = json!({"path": fixture("xlsx-features.xlsx")});
    let mut s = Server::start_exe(exe.to_str().unwrap(), &[("TMPDIR", &tmp_s)]);
    let (err, text) = s.tool(1, "read_office_file", args.clone());
    assert!(!err && !text.contains("updated"), "{text}");

    // Replace it the way an update does: a new file renamed over the old one (a different file, a larger size).
    let new = dir.join("fetlar.new");
    std::fs::copy(env!("CARGO_BIN_EXE_fetlar"), &new).unwrap();
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&new).unwrap();
        f.write_all(&[0u8; 16]).unwrap();
    }
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&new, &exe).unwrap();

    let (err, text) = s.tool(2, "read_office_file", args.clone());
    assert!(!err, "{text}");
    assert!(
        text.contains("Fetlar was updated after this server started"),
        "{text}"
    );
    let (err, text) = s.tool(3, "read_office_file", args);
    assert!(
        !err && !text.contains("was updated"),
        "the note comes once: {text}"
    );
    // Even the old file gone entirely does not stop the session.
    std::fs::remove_file(&exe).unwrap();
    let (err, text) = s.tool(
        4,
        "describe_office_file",
        json!({"path": fixture("xlsx-features.xlsx")}),
    );
    assert!(!err, "{text}");

    // Ending the server removes the kept program.
    let kept = format!("fetlar-mcp-exe-{}", s.child.id());
    assert!(tmp.join(&kept).exists());
    drop(s.stdin.take());
    let status = s.child.wait().unwrap();
    assert!(status.success());
    assert!(!tmp.join(&kept).exists(), "kept program left behind");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cleaner removes the kept copy of the program: later calls start the original file instead.
#[cfg(unix)]
#[test]
fn tool_calls_keep_working_after_the_kept_copy_is_deleted() {
    let dir = std::env::temp_dir().join(format!("fetlar-kept-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp_s = tmp.to_str().unwrap().to_string();
    let args = json!({"path": fixture("xlsx-features.xlsx")});
    let mut s = Server::start(&[("TMPDIR", &tmp_s)]);
    let (err, text) = s.tool(1, "read_office_file", args.clone());
    assert!(!err, "{text}");
    let kept = tmp.join(format!("fetlar-mcp-exe-{}", s.child.id()));
    assert!(kept.exists());
    std::fs::remove_dir_all(&kept).unwrap();
    let (err, text) = s.tool(2, "read_office_file", args.clone());
    assert!(!err, "{text}");
    let (err, text) = s.tool(3, "read_office_file", args);
    assert!(!err, "{text}");
    drop(s.stdin.take());
    assert!(s.child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_server_stopped_with_sigterm_removes_its_kept_program() {
    let dir = std::env::temp_dir().join(format!("fetlar-sigterm-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp_s = tmp.to_str().unwrap().to_string();
    let mut s = Server::start(&[("TMPDIR", &tmp_s)]);
    let (err, text) = s.tool(
        1,
        "read_office_file",
        json!({"path": fixture("xlsx-features.xlsx")}),
    );
    assert!(!err, "{text}");
    let kept = tmp.join(format!("fetlar-mcp-exe-{}", s.child.id()));
    assert!(kept.exists());
    common::stop(&mut s.child);
    assert!(!kept.exists(), "the kept program is left after SIGTERM");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn describe_counts_diagrams() {
    let dir = common::TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcp-diagram-{}", std::process::id())),
    );
    let file = dir.join("invoice.pptx");
    std::fs::write(&file, common::invoice_pptx()).unwrap();
    let mut s = Server::start(&[]);
    let (err, text) = s.tool(
        1,
        "describe_office_file",
        json!({"path": file.to_str().unwrap()}),
    );
    assert!(!err, "{text}");
    assert!(text.contains("1 diagrams"), "{text}");
    // Read as steps and links; "off" gives the scattered text.
    let (err, text) = s.tool(
        2,
        "read_office_file",
        json!({"path": file.to_str().unwrap()}),
    );
    assert!(!err, "{text}");
    assert!(
        text.contains("3. ◇ Over 10,000? → No: 4 · Yes: 5"),
        "{text}"
    );
    let (_, off) = s.tool(
        3,
        "read_office_file",
        json!({"path": file.to_str().unwrap(), "diagrams": "off"}),
    );
    assert!(!off.contains("→"), "{off}");
    let (_, text) = s.tool(
        4,
        "describe_office_file",
        json!({"path": file.to_str().unwrap()}),
    );
    assert!(text.contains("diagrams"));
}

/// A CSV of many rows, so one read is cut into several pages.
#[cfg(unix)]
fn big_csv(dir: &std::path::Path, tag: &str) -> String {
    let mut s = String::from("id,name,amount\n");
    for i in 0..4000 {
        s.push_str(&format!("{i},{tag} item {i} ünï,{}\n", i * 7));
    }
    let p = dir.join("big.csv");
    std::fs::write(&p, s).unwrap();
    p.to_str().unwrap().to_string()
}

/// Following `offset` through a file gives the same pages whether they come from the session's cache or from
/// a fresh read, a changed file is never served from the cache, and the cache is gone when the server ends.
#[cfg(unix)]
#[test]
fn offset_pages_come_from_the_cache_and_match_a_fresh_read() {
    let dir = common::TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcp-cache-test-{}", std::process::id())),
    );
    let tmp = dir.as_path().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp_s = tmp.to_str().unwrap().to_string();
    let path = big_csv(dir.as_path(), "first");
    let page = |s: &mut Server, id: i64, offset: u64, extra: Value| {
        let mut a = json!({"path": path, "max_chars": 5000, "offset": offset});
        for (k, v) in extra.as_object().unwrap() {
            a[k] = v.clone();
        }
        let (err, text) = s.tool(id, "read_office_file", a);
        assert!(!err, "{text}");
        text
    };
    // A server that has the cache, and one that never keeps the output (its own folder is not writable).
    let mut warm = Server::start(&[("TMPDIR", &tmp_s)]);
    let mut pages = Vec::new();
    let mut off = 0u64;
    for i in 0..8 {
        pages.push(page(&mut warm, 10 + i, off, json!({})));
        off += 5000;
    }
    let cache_files = |t: &std::path::Path| -> Vec<std::path::PathBuf> {
        let mut v = Vec::new();
        if let Ok(rd) = std::fs::read_dir(t) {
            for u in rd.flatten().filter(|u| {
                u.file_name()
                    .to_string_lossy()
                    .starts_with("fetlar-mcp-cache-")
            }) {
                for s in std::fs::read_dir(u.path()).unwrap().flatten() {
                    for f in std::fs::read_dir(s.path()).unwrap().flatten() {
                        v.push(f.path());
                    }
                }
            }
        }
        v
    };
    let files = cache_files(&tmp);
    assert_eq!(files.len(), 1, "one entry for one file: {files:?}");
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&files[0]).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o600);
    }
    // The same pages from servers with a cold cache, in another order.
    for (i, off) in [(7usize, 35000u64), (0, 0), (3, 15000)] {
        let mut cold = Server::start(&[("TMPDIR", &tmp_s)]);
        let fresh = page(&mut cold, 1, off, json!({}));
        assert_eq!(fresh, pages[i], "page at {off}");
        drop(cold.stdin.take());
        let _ = cold.child.wait();
    }
    // Different options are different entries.
    let text_page = page(&mut warm, 40, 5000, json!({"format": "text"}));
    assert!(text_page.starts_with("[Continuing from character 5000"));
    assert_ne!(text_page, pages[1]);
    // A changed file (same size is not enough) is read again.
    let path2 = big_csv(dir.as_path(), "other");
    assert_eq!(path, path2);
    let changed = page(&mut warm, 41, 5000, json!({}));
    assert!(changed.contains("other item"), "{changed}");
    assert!(!changed.contains("first item"));
    // The cache is removed when the server ends.
    drop(warm.stdin.take());
    assert!(warm.child.wait().unwrap().success());
    assert!(
        cache_files(&tmp).is_empty(),
        "left after exit: {:?}",
        cache_files(&tmp)
    );
}

#[test]
fn slide_numbers_are_on_by_default() {
    let dir = common::TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcp-sldnum-{}", std::process::id())),
    );
    let file = dir.join("deck.pptx");
    std::fs::write(&file, common::numbered_pptx()).unwrap();
    let mut s = Server::start(&[]);
    let list = s.request(1, "tools/list", json!({}));
    let read = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .find(|t| t["name"] == "read_office_file")
        .expect("read_office_file");
    assert_eq!(
        read["inputSchema"]["properties"]["slide_numbers"]["default"],
        true
    );
    let (err, text) = s.tool(
        2,
        "read_office_file",
        json!({"path": file.to_str().unwrap()}),
    );
    assert!(
        !err && text.contains("417") && text.contains("12/03/2011"),
        "{text}"
    );
    let (err, text) = s.tool(
        3,
        "read_office_file",
        json!({"path": file.to_str().unwrap(), "slide_numbers": false}),
    );
    assert!(
        !err && !text.contains("417") && text.contains("Deck footer"),
        "{text}"
    );
}
