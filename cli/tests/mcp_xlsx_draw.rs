//! Pictures, charts and automatic column widths through the MCP write tool.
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
    fn start(root: &Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fetlar"))
            .arg("mcp")
            .current_dir(root)
            .env_remove("FETLAR_MCP_WRITE_ROOTS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn write(&mut self, args: Value) -> (bool, String) {
        let id = self.next;
        self.next += 1;
        let req = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "write_office_file", "arguments": args}});
        writeln!(self.stdin, "{req}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        let r = &reply["result"];
        (
            r["isError"].as_bool().unwrap(),
            r["content"][0]["text"].as_str().unwrap().to_string(),
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        common::stop(&mut self.child);
    }
}

fn temp_root(name: &str) -> TempDir {
    TempDir::resolved(
        std::env::temp_dir().join(format!("fetlar-mcp-xdraw-{}-{name}", std::process::id())),
    )
}

/// A 1x1 PNG.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

fn png_bytes() -> Vec<u8> {
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for c in PNG_B64.bytes().filter(|c| *c != b'=') {
        let v = table.iter().position(|t| *t == c).unwrap() as u32;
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

fn content(images: Value, charts: Value) -> Value {
    json!({"sheets": [{
        "name": "Data",
        "auto_width": true,
        "rows": [["Month", "Sales"], ["Jan", 120], ["Feb", 150], ["Mar", 90]],
        "images": images,
        "charts": charts
    }]})
}

fn chart() -> Value {
    json!([{"type": "column", "title": "Sales by month", "at": "D2", "to": "J14",
        "series": [{"name": "Sales", "categories": "Data!A2:A4", "values": "Data!B2:B4"}]}])
}

fn zip_names(path: &Path) -> Vec<String> {
    let z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    z.file_names()
        .filter_map(|n| n.ok())
        .map(|n| n.into_owned())
        .collect()
}

#[test]
fn pictures_and_charts_are_written_and_read_back() {
    let root = temp_root("ok");
    std::fs::write(root.join("logo.png"), png_bytes()).unwrap();
    let mut s = Server::start(&root);
    let images = json!([
        {"src": format!("data:image/png;base64,{PNG_B64}"), "at": "D16", "width_px": 40, "alt": "Inline"},
        {"src": "logo.png", "at": "D20", "width_px": 40, "alt": "From a file"}
    ]);
    let (err, text) = s.write(json!({"path": "out.xlsx", "content": content(images, chart())}));
    assert!(!err, "{text}");
    // The read-back shows the chart as data.
    assert!(
        text.contains("Sales by month") && text.contains("| Jan | 120 |"),
        "{text}"
    );
    let names = zip_names(&root.join("out.xlsx"));
    assert!(
        names.iter().any(|n| n == "xl/charts/chart1.xml"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n.starts_with("xl/media/")),
        "{names:?}"
    );
}

#[test]
fn unsafe_pictures_and_bad_charts_are_errors() {
    let root = temp_root("bad");
    let outside = temp_root("outside");
    std::fs::write(outside.join("secret.png"), png_bytes()).unwrap();
    std::fs::write(root.join("notes.txt"), "not a picture").unwrap();
    let mut s = Server::start(&root);
    for (images, charts, hint) in [
        (
            json!([{"src": "https://example.com/a.png", "at": "D16"}]),
            json!([]),
            "not fetched from URLs",
        ),
        (
            json!([{"src": "file:///etc/passwd", "at": "D16"}]),
            json!([]),
            "not fetched",
        ),
        (
            json!([{"src": outside.join("secret.png").to_str().unwrap(), "at": "D16"}]),
            json!([]),
            "inside the allowed folders",
        ),
        (
            json!([{"src": "notes.txt", "at": "D16"}]),
            json!([]),
            "PNG, JPEG, GIF or BMP",
        ),
        (
            json!([{"src": 5, "at": "D16"}]),
            json!([]),
            "path or a base64",
        ),
        (
            json!([]),
            json!([{"type": "line", "at": "D2", "series": [{"values": "Nope!B2:B4"}]}]),
            "Nope",
        ),
        (
            json!([]),
            json!([{"type": "line", "at": "D2", "series": [{"values": "[1]Data!B2:B4"}]}]),
            "another workbook",
        ),
    ] {
        let (err, text) = s
            .write(json!({"path": "bad.xlsx", "content": content(images.clone(), charts.clone())}));
        assert!(err && text.contains(hint), "{hint}: {text}");
        assert!(!root.join("bad.xlsx").exists());
    }
    // A formula that fetches is refused here as on the command line.
    let (err, text) = s.write(
        json!({"path": "bad.xlsx", "content": {"sheets": [{"name": "S",
        "rows": [[{"f": "_xlfn.IMAGE(\"https://example.com/a.png\")", "v": ""}]]}]}}),
    );
    assert!(err && text.contains("IMAGE"), "{text}");
}
