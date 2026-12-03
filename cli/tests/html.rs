//! `fetlar IN -t html`: a safe preview page.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::process::{Command, Stdio};

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

#[test]
fn csv_becomes_an_escaped_html_page_without_scripts() {
    let d = TempDir::at(std::env::temp_dir().join(format!("fetlar-html-{}", std::process::id())));
    let input = d.join("evil.csv");
    std::fs::write(&input, "name,note\n<script>alert(1)</script>,\"مرحبا\"\n").unwrap();
    let out = d.join("out.html");
    let o = exe()
        .args([
            input.to_str().unwrap(),
            "-t",
            "html",
            "-o",
            out.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let html = std::fs::read_to_string(&out).unwrap();
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("<title>evil</title>"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script"));
    assert!(html.contains("default-src 'none'"));
    assert!(html.contains("مرحبا"));
}

#[test]
fn html_goes_to_stdout_without_o() {
    let d = TempDir::at(std::env::temp_dir().join(format!("fetlar-html2-{}", std::process::id())));
    let input = d.join("a.csv");
    std::fs::write(&input, "a,b\n1,2\n").unwrap();
    let o = exe()
        .args([input.to_str().unwrap(), "-t", "html"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8(o.stdout)
        .unwrap()
        .contains("<td class=\"n\" dir=\"auto\">2</td>"));
}

#[test]
fn help_mentions_html() {
    let o = exe().arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("html"));
}
