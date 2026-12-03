//! `fetlar index` and `fetlar search` end to end, on synthetic files made with `fetlar write`.
#![allow(clippy::unwrap_used)]

mod common;

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct Env {
    root: PathBuf,
}

impl Env {
    fn new() -> Env {
        let root = std::env::temp_dir().join(format!(
            "fetlar-index-cli-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        Env {
            root: std::fs::canonicalize(&root).unwrap(),
        }
    }

    fn docs(&self) -> PathBuf {
        self.root.join("docs")
    }

    fn idx(&self) -> PathBuf {
        self.root.join("idx")
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fetlar"));
        c.env("FETLAR_INDEX_DIR", self.idx())
            .env_remove("NO_COLOR")
            .current_dir(&self.root);
        c
    }

    /// Run with arguments: (exit code, stdout, stderr).
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = self.cmd().args(args).output().unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    }

    fn write_json(&self, name: &str, json: Value) -> PathBuf {
        let path = self.docs().join(name);
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut c = Command::new(env!("CARGO_BIN_EXE_fetlar"))
            .args(["write", "-", "-o"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(json.to_string().as_bytes())
            .unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        path
    }

    fn contract(&self, name: &str, text: &str) -> PathBuf {
        self.write_json(
            name,
            json!({"kind":"docx","blocks":[
                {"type":"heading","level":1,"text":"4.2 Payment terms"},
                {"type":"paragraph","text":text}]}),
        )
    }

    fn search_json(&self, q: &str) -> Value {
        serde_json::from_str(&self.ok(&["search", q, "--json"])).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn file_names(v: &Value) -> Vec<String> {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            Path::new(f["path"].as_str().unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[test]
fn add_search_and_json() {
    let e = Env::new();
    e.contract("عقد.docx", "المدة ٦٠ يوماً. Net 30 payable by أحمد");
    e.write_json(
        "budget.xlsx",
        json!({"kind":"xlsx","sheets":[{"name":"Budget","rows":[["Item","Cost"],["Laptops",1200]]}]}),
    );
    let out = e.ok(&["index", "add", e.docs().to_str().unwrap(), "--name", "work"]);
    assert!(out.contains("Added work"), "{out}");
    assert!(out.contains("2 new"), "{out}");

    for q in ["احمد", "60", "المدة"] {
        assert_eq!(file_names(&e.search_json(q)), ["عقد.docx"], "{q}");
    }
    let v = e.search_json("laptops");
    assert_eq!(v["query"], "laptops");
    let f = &v["files"][0];
    assert_eq!(f["kind"], "xlsx");
    assert_eq!(f["folder"], "work");
    assert_eq!(f["hits"][0]["location"], "Sheet: Budget");
    let snippet = f["hits"][0]["snippet"].as_str().unwrap();
    let r = f["hits"][0]["highlights"][0].as_array().unwrap();
    let (a, b) = (
        r[0].as_u64().unwrap() as usize,
        r[1].as_u64().unwrap() as usize,
    );
    assert_eq!(&snippet[a..b], "Laptops");

    // Text output: grouped by file, location, matched word marked.
    let text = e.ok(&["search", "payable"]);
    assert!(text.contains("عقد.docx"), "{text}");
    assert!(text.contains("4.2 Payment terms: "), "{text}");
    assert!(text.contains("«payable»"), "{text}");

    // --type and --limit.
    let v: Value =
        serde_json::from_str(&e.ok(&["search", "payable", "--type", "xlsx", "--json"])).unwrap();
    assert!(v["files"].as_array().unwrap().is_empty());
    let (code, _, err) = e.run(&["search", "x", "--type", "exe"]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn no_index_is_a_clear_error() {
    let e = Env::new();
    let (code, _, err) = e.run(&["search", "anything"]);
    assert_eq!(code, 66);
    assert!(err.contains("fetlar index add"), "{err}");
    let (code, _, _) = e.run(&["index", "status"]);
    assert_eq!(code, 66);
}

#[test]
fn no_results_exit_zero_and_say_so() {
    let e = Env::new();
    e.contract("a.docx", "hello");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let (code, out, err) = e.run(&["search", "zzzzz"]);
    assert_eq!((code, out.as_str()), (0, ""));
    assert!(err.contains("No results"), "{err}");
}

#[test]
fn update_remove_forget_rebuild_and_status() {
    let e = Env::new();
    let a = e.contract("a.docx", "alpha only");
    e.ok(&["index", "add", e.docs().to_str().unwrap(), "--name", "work"]);
    let list = e.ok(&["index", "list"]);
    assert!(list.contains("work") && list.contains("1 files"), "{list}");
    let st = e.ok(&["index", "status"]);
    assert!(st.contains("1 files searchable"), "{st}");
    assert!(st.contains(e.idx().to_str().unwrap()), "{st}");
    let st: Value = serde_json::from_str(&e.ok(&["index", "status", "--json"])).unwrap();
    assert_eq!(st["files_indexed"], 1);
    assert_eq!(st["folders"][0]["name"], "work");

    // Edit one file, add another, delete nothing: an incremental update.
    std::fs::remove_file(&a).unwrap();
    e.contract("b.docx", "beta only");
    let out = e.ok(&["index", "update"]);
    assert!(out.contains("1 new") && out.contains("1 removed"), "{out}");
    assert!(file_names(&e.search_json("alpha")).is_empty());
    assert_eq!(file_names(&e.search_json("beta")), ["b.docx"]);

    // An update of one folder, by name.
    e.ok(&["index", "update", "work"]);
    assert_eq!(e.run(&["index", "update", "nope"]).0, 2);

    e.ok(&["index", "forget", "work"]);
    assert!(file_names(&e.search_json("beta")).is_empty());
    e.ok(&["index", "rebuild"]);
    assert_eq!(file_names(&e.search_json("beta")), ["b.docx"]);

    e.ok(&["index", "remove", "work"]);
    assert!(file_names(&e.search_json("beta")).is_empty());
    assert!(e.ok(&["index", "list"]).contains("No folders"));
    e.ok(&["index", "forget"]);
}

#[test]
fn exclude_applies_and_lists() {
    let e = Env::new();
    e.contract("keep.docx", "needle");
    e.contract("old/drop.docx", "needle");
    e.contract("~$keep.docx", "needle");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    assert_eq!(file_names(&e.search_json("needle")).len(), 2);
    let out = e.ok(&["index", "exclude", "old"]);
    assert!(out.contains("1 dropped"), "{out}");
    assert_eq!(file_names(&e.search_json("needle")), ["keep.docx"]);
    let list = e.ok(&["index", "exclude"]);
    assert!(
        list.contains("~$*") && list.contains("old   (yours)"),
        "{list}"
    );
    e.ok(&["index", "exclude", "--remove", "old"]);
    assert_eq!(file_names(&e.search_json("needle")).len(), 2);
    assert_eq!(e.run(&["index", "exclude", "[bad"]).0, 2);
}

#[test]
fn skipped_files_are_listed_with_reasons() {
    let e = Env::new();
    e.contract("ok.docx", "fine");
    std::fs::write(e.docs().join("broken.docx"), b"not a zip").unwrap();
    std::fs::write(
        e.docs().join("legacy.doc"),
        b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1",
    )
    .unwrap();
    let out = e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    assert!(
        out.contains("2 skipped") && out.contains("fetlar index skipped"),
        "{out}"
    );
    let text = e.ok(&["index", "skipped"]);
    assert!(
        text.contains("broken.docx") && text.contains("damaged"),
        "{text}"
    );
    assert!(
        text.contains("legacy.doc") && text.contains("unsupported"),
        "{text}"
    );
    let v: Value = serde_json::from_str(&e.ok(&["index", "skipped", "--json"])).unwrap();
    let mut reasons: Vec<&str> = v["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["reason"].as_str().unwrap())
        .collect();
    reasons.sort_unstable();
    assert_eq!(reasons, ["damaged", "unsupported"]);
    let st = e.ok(&["index", "status"]);
    assert!(st.contains("2 skipped"), "{st}");
}

#[test]
fn types_flag_limits_the_folder() {
    let e = Env::new();
    e.contract("a.docx", "needle");
    std::fs::write(e.docs().join("b.csv"), "x\nneedle\n").unwrap();
    e.ok(&["index", "add", e.docs().to_str().unwrap(), "--types", "csv"]);
    assert_eq!(file_names(&e.search_json("needle")), ["b.csv"]);
}

#[test]
fn index_dir_flag_beats_the_environment() {
    let e = Env::new();
    e.contract("a.docx", "needle");
    let other = e.root.join("other-idx");
    e.ok(&[
        "index",
        "add",
        e.docs().to_str().unwrap(),
        "--index-dir",
        other.to_str().unwrap(),
    ]);
    assert!(other.join("fetlar-index.toml").is_file());
    assert!(!e.idx().exists());
    let (code, out, _) = e.run(&["search", "needle", "--index-dir", other.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(out.contains("a.docx"));
}

#[cfg(unix)]
#[test]
fn the_index_folder_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    e.contract("a.docx", "needle");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let mode = std::fs::metadata(e.idx()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn a_file_named_search_is_still_read_with_output() {
    let e = Env::new();
    std::fs::write(
        e.root.join("search"),
        "<!doctype html><html><body><p>2</p></body></html>",
    )
    .unwrap();
    let out = e.root.join("out.md");
    let (code, _, err) = e.run(&["search", "-o", out.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    assert!(std::fs::read_to_string(out).unwrap().contains('2'));
}

struct Mcp {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Mcp {
    fn start(e: &Env) -> Mcp {
        Mcp::start_with(e, &[])
    }

    fn start_with(e: &Env, env: &[(&str, &str)]) -> Mcp {
        let mut cmd = e.cmd();
        cmd.envs(env.iter().copied());
        let mut child = cmd
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdin,
            stdout,
        }
    }

    fn call(&mut self, id: i64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(self.stdin, "{msg}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn tool(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.call(2, "tools/call", json!({"name": name, "arguments": args}));
        (
            r["result"]["isError"].as_bool().unwrap(),
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string(),
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

#[test]
fn mcp_tools_search_and_status() {
    let e = Env::new();
    e.contract("عقد.docx", "مدة العقد ٦٠ يوماً");
    let mut m = Mcp::start(&e);
    let list = m.call(1, "tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"search_office_files") && names.contains(&"index_status"),
        "{names:?}"
    );
    assert!(names.contains(&"index_add_folder"), "{names:?}");

    // Before there is an index the tools say how to make one.
    let (err, text) = m.tool("search_office_files", json!({"query": "60"}));
    assert!(err && text.contains("fetlar index add"), "{text}");
    let (err, _) = m.tool("index_status", json!({}));
    assert!(err);

    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let (err, text) = m.tool(
        "search_office_files",
        json!({"query": "المدة", "types": ["docx"], "limit": 5}),
    );
    assert!(!err, "{text}");
    assert!(text.contains("عقد.docx") && text.contains("«"), "{text}");
    let (err, text) = m.tool("search_office_files", json!({"query": "zzz"}));
    assert!(!err && text.contains("No indexed file matches"), "{text}");
    let (err, text) = m.tool("search_office_files", json!({}));
    assert!(err && text.contains("query"), "{text}");
    let (err, text) = m.tool("index_status", json!({}));
    assert!(!err && text.contains("1 files searchable"), "{text}");
}

#[test]
fn index_dir_pointing_at_documents_changes_nothing() {
    let e = Env::new();
    let thesis = e.root.join("thesis");
    std::fs::create_dir_all(thesis.join("data")).unwrap();
    std::fs::write(thesis.join("data/thesis.txt"), "years of work").unwrap();
    let d = thesis.to_str().unwrap();
    for args in [
        vec!["index", "add", e.docs().to_str().unwrap(), "--index-dir", d],
        vec!["index", "rebuild", "--index-dir", d],
        vec!["index", "forget", "--index-dir", d],
    ] {
        let (code, _, _) = e.run(&args);
        assert_ne!(code, 0, "{args:?}");
    }
    assert!(thesis.join("data/thesis.txt").is_file());
    assert!(!thesis.join(".fetlar-index").exists());
}

#[test]
fn a_spreadsheet_hit_names_its_cell() {
    let e = Env::new();
    e.write_json(
        "budget.xlsx",
        json!({"kind":"xlsx","sheets":[{"name":"Budget","rows":[
            ["Item","Cost","Note"],["Laptops",1200,"invoice pending"],["Phones",300,"invoice pending"]]}]}),
    );
    e.contract("notes.docx", "invoice pending");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let text = e.ok(&["search", "invoice"]);
    assert!(
        text.contains("Sheet: Budget [Budget!C2, 1 more cell]: "),
        "{text}"
    );
    let v = e.search_json("invoice");
    let sheet = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "xlsx")
        .unwrap();
    let cell = &sheet["hits"][0]["cell"];
    assert_eq!(cell["reference"], "Budget!C2");
    assert_eq!(
        (cell["sheet"].as_str(), cell["address"].as_str()),
        (Some("Budget"), Some("C2"))
    );
    assert_eq!(cell["more"], 1);
    let word = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "docx")
        .unwrap();
    assert!(word["hits"][0].get("cell").is_none());
}

#[test]
fn saved_searches_are_saved_run_listed_and_deleted() {
    let e = Env::new();
    e.contract("a.docx", "net 30 payable");
    e.write_json(
        "b.xlsx",
        json!({"kind":"xlsx","sheets":[{"name":"S","rows":[["payable"]]}]}),
    );
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let (code, out, err) = e.run(&["search", "--save", "Payables", "payable", "--type", "xlsx"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("Saved search Payables") && out.contains("b.xlsx") && !out.contains("a.docx"),
        "{out} {err}"
    );
    // Run it by name (case does not matter): the saved type filter applies.
    let out = e.ok(&["search", "--saved", "payables"]);
    assert!(out.contains("b.xlsx") && !out.contains("a.docx"), "{out}");
    let list = e.ok(&["search", "--list-saved"]);
    assert!(list.contains("Payables: payable  [xlsx]"), "{list}");
    let v: Value = serde_json::from_str(&e.ok(&["search", "--list-saved", "--json"])).unwrap();
    assert_eq!(v["saved"][0]["name"], "Payables");
    assert_eq!(v["saved"][0]["types"][0], "xlsx");
    // The same file is what the app reads.
    assert!(e.idx().join("saved-searches.json").is_file());
    // Saving again replaces it.
    e.run(&["search", "--save", "payables", "net"]);
    assert!(e.ok(&["search", "--list-saved"]).contains("payables: net"));
    let (code, _, err) = e.run(&["search", "--saved", "nope"]);
    assert_eq!(code, 2, "{err}");
    assert!(e.run(&["search", "--save", "", "x"]).0 != 0);
    assert!(e
        .ok(&["search", "--delete-saved", "PAYABLES"])
        .contains("Deleted"));
    assert_eq!(e.run(&["search", "--delete-saved", "PAYABLES"]).0, 2);
    assert!(e
        .ok(&["search", "--list-saved"])
        .contains("No saved searches"));
    // A search with nothing to search for is still a usage error.
    assert_eq!(e.run(&["search"]).0, 2);
}

#[test]
fn schedule_refuses_bad_times_and_a_missing_index_and_reports_off() {
    let e = Env::new();
    let label = ["--label", "com.fetlar.test-never-installed"];
    let st = e.ok(&["index", "schedule", "status", "--label", label[1]]);
    assert!(st.contains("off"), "{st}");
    let v: Value = serde_json::from_str(
        &e.ok(&["index", "schedule", "status", "--json", "--label", label[1]]),
    )
    .unwrap();
    assert_eq!(v["installed"], false);
    let (code, _, err) = e.run(&[
        "index", "schedule", "on", "--at", "25:00", "--label", label[1],
    ]);
    assert_eq!(code, 2, "{err}");
    let (code, _, err) = e.run(&[
        "index", "schedule", "on", "--at", "02:30", "--label", label[1],
    ]);
    assert_eq!(code, 66, "{err}");
    assert!(err.contains("fetlar index add"), "{err}");
    assert!(e
        .ok(&["index", "schedule", "off", "--label", label[1]])
        .contains("was not on"));
}

#[test]
fn mcp_allow_lists_adds_and_removes_roots_and_refuses_the_unsafe() {
    let e = Env::new();
    assert!(e
        .ok(&["index", "mcp-allow", "--list"])
        .contains("No folders are allowed"));
    let work = e.root.join("work");
    std::fs::create_dir_all(work.join("q1")).unwrap();
    let out = e.ok(&["index", "mcp-allow", work.to_str().unwrap()]);
    assert!(out.contains("may now add"), "{out}");
    let v: Value =
        serde_json::from_str(&e.ok(&["index", "mcp-allow", "--list", "--json"])).unwrap();
    assert_eq!(v["allowed_roots"][0], work.to_str().unwrap());
    assert!(e.ok(&["index", "mcp-allow", "--list"]).contains("work"));
    // Refusals: a system folder, `..`, a file, a missing folder, two actions at once.
    for bad in [
        "/",
        "/etc",
        "/usr",
        &format!("{}/../work", work.display()),
        "/no/such/fetlar/folder",
    ] {
        let (code, _, err) = e.run(&["index", "mcp-allow", bad]);
        assert!(code != 0, "{bad}: {err}");
    }
    assert_eq!(
        e.run(&["index", "mcp-allow", "--list", "--remove", "x"]).0,
        2
    );
    assert!(e
        .ok(&["index", "mcp-allow", "--remove", work.to_str().unwrap()])
        .contains("no longer"));
    assert!(e
        .ok(&["index", "mcp-allow", "--remove", work.to_str().unwrap()])
        .contains("not on the list"));
    assert!(e
        .ok(&["index", "mcp-allow", "--list"])
        .contains("No folders are allowed"));
}

#[test]
fn mcp_index_add_folder_only_works_inside_an_allowed_root() {
    let e = Env::new();
    e.contract("seed.docx", "seed");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let work = e.root.join("work");
    let inside = work.join("q1");
    let outside = e.root.join("secret");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let write = |dir: &Path, name: &str, text: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fetlar"))
            .args(["write", "-", "-o"])
            .arg(dir.join(name))
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(
                json!({"kind":"docx","blocks":[{"type":"paragraph","text":text}]})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        assert!(c.wait_with_output().unwrap().status.success());
    };
    write(&inside, "plan.docx", "quarterly zebra plan");
    write(&outside, "pin.docx", "private zebra pin");
    let mut m = Mcp::start(&e);
    let add = |m: &mut Mcp, p: &str| m.tool("index_add_folder", json!({"path": p}));

    // Nothing is allowed by default: refused, and it says how to allow.
    let (err, text) = add(&mut m, inside.to_str().unwrap());
    assert!(
        err && text.contains("no folders are allowed") && text.contains("mcp-allow"),
        "{text}"
    );

    e.ok(&["index", "mcp-allow", work.to_str().unwrap()]);
    // Outside the root, `..`, a system folder, the index folder, a file, a missing one, no path.
    let dotdot = format!("{}/../secret", work.display());
    for bad in [
        outside.to_str().unwrap(),
        dotdot.as_str(),
        "/etc",
        e.idx().to_str().unwrap(),
        "/no/such/folder",
    ] {
        let (err, text) = add(&mut m, bad);
        assert!(err, "{bad}: {text}");
    }
    let (err, text) = m.tool("index_add_folder", json!({}));
    assert!(err && text.contains("path"), "{text}");
    // A link inside the root that leads outside it.
    #[cfg(unix)]
    {
        let link = work.join("shortcut");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let (err, text) = add(&mut m, link.to_str().unwrap());
        assert!(err && text.contains("not inside"), "{text}");
    }
    assert!(file_names(&e.search_json("zebra")).is_empty());
    // Inside: added and indexed at once.
    let (err, text) = add(&mut m, inside.to_str().unwrap());
    assert!(
        !err && text.contains("Added q1") && text.contains("1 files indexed"),
        "{text}"
    );
    assert_eq!(file_names(&e.search_json("zebra")), ["plan.docx"]);
    // Again: nothing doubles.
    let (err, _) = add(&mut m, inside.to_str().unwrap());
    assert!(!err);
    assert_eq!(file_names(&e.search_json("zebra")), ["plan.docx"]);
}

/// `index_add_folder` reads untrusted documents, so it runs under the memory cap like the reading tools
/// (only enforced where the system enforces address-space limits).
#[cfg(target_os = "linux")]
#[test]
fn mcp_index_add_folder_runs_under_the_memory_cap() {
    let e = Env::new();
    e.contract("seed.docx", "seed");
    e.ok(&["index", "add", e.docs().to_str().unwrap()]);
    let work = e.root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    e.ok(&["index", "mcp-allow", work.to_str().unwrap()]);
    let mut m = Mcp::start_with(&e, &[("FETLAR_MCP_MAX_MEMORY_MB", "64")]);
    let (err, text) = m.tool("index_add_folder", json!({"path": work.to_str().unwrap()}));
    assert!(err && text.contains("memory"), "{text}");
}

#[test]
fn search_finds_diagram_node_text() {
    let e = Env::new();
    std::fs::write(e.docs().join("invoice.pptx"), common::invoice_pptx()).unwrap();
    e.ok(&["index", "add", e.docs().to_str().unwrap(), "--name", "work"]);
    let v = e.search_json("CFO approves");
    assert_eq!(file_names(&v), ["invoice.pptx"]);
    assert!(
        v["files"][0]["hits"][0]["location"]
            .as_str()
            .unwrap()
            .starts_with("Slide 1"),
        "{v}"
    );
}
