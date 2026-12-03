//! `fetlar write` end to end.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

fn run_in(dir: Option<&Path>, args: &[&str], input: &str) -> (i32, Vec<u8>, String) {
    let mut cmd = exe();
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut c = cmd.spawn().unwrap();
    // A child that refuses early may exit before reading its input: a broken pipe is not a failure.
    if let Err(e) = c.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    let o = c.wait_with_output().unwrap();
    (
        o.status.code().unwrap(),
        o.stdout,
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn run(args: &[&str], input: &str) -> (i32, Vec<u8>, String) {
    run_in(None, args, input)
}

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-write-{}-{name}", std::process::id())))
}

#[test]
fn cells_are_written_as_given() {
    let json = r#"{"kind":"csv","about":"x","rows":[["الاسم","n","b","z"],["علي",1250.50,true,null],["a,\"b\"",-3,false,1e5],["tab\there","ا\n"]]}"#;
    let (code, out, _) = run(&["write", "-", "-o", "-", "--no-bom"], json);
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "الاسم,n,b,z\r\nعلي,1250.50,TRUE,\r\n\"a,\"\"b\"\"\",-3,FALSE,1e5\r\ntab\there,\"ا\n\"\r\n"
    );
}

#[test]
fn kind_may_come_after_the_rows() {
    let (code, out, _) = run(
        &["write", "-", "-o", "-", "--no-bom"],
        r#"{"rows":[["a","b"]],"kind":"tsv"}"#,
    );
    assert_eq!((code, out.as_slice()), (0, &b"a\tb\r\n"[..]));
}

#[test]
fn flags() {
    let json = r#"{"kind":"csv","rows":[["=x","-3"]]}"#;
    let (code, out, _) = run(
        &[
            "write",
            "-",
            "-o",
            "-",
            "--lf",
            "--delimiter",
            "tab",
            "--guard-formulas",
        ],
        json,
    );
    assert_eq!(code, 0);
    assert_eq!(out, b"\xEF\xBB\xBF'=x\t-3\n");
    let (_, out, _) = run(
        &[
            "write",
            "-",
            "-o",
            "-",
            "--encoding",
            "utf-16le",
            "--no-bom",
            "--delimiter",
            ",",
        ],
        r#"{"kind":"csv","rows":[["a","b"]]}"#,
    );
    assert_eq!(out, b"a\0,\0b\0\r\0\n\0");
}

#[test]
fn tsv_and_utf16_default_to_tab() {
    let dir = tmp("tsv");
    let o = dir.join("o.tsv");
    let (code, _, _) = run(
        &["write", "-", "-o", o.to_str().unwrap(), "--no-bom"],
        r#"{"rows":[["a","b"]]}"#,
    );
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&o).unwrap(), b"a\tb\r\n");
    let (_, out, _) = run(
        &[
            "write",
            "-",
            "-o",
            "-",
            "--encoding",
            "utf-16le",
            "--no-bom",
        ],
        r#"{"kind":"csv","rows":[["a","b"]]}"#,
    );
    assert_eq!(out, b"a\0\t\0b\0\r\0\n\0");
    let (code, _, err) = run(&["write", "-", "-o", "-"], r#"{"kind":"nope","rows":[]}"#);
    assert_eq!(code, 65);
    assert!(err.contains("tsv"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn guard_quotes_list_separators_and_rejects_quote_delimiter() {
    let (_, out, _) = run(
        &[
            "write",
            "-",
            "-o",
            "-",
            "--no-bom",
            "--guard-formulas",
            "--delimiter",
            "|",
        ],
        r#"{"kind":"csv","rows":[["x;=HYPERLINK(1)","=1"]]}"#,
    );
    assert_eq!(out, b"\"x;=HYPERLINK(1)\"|'=1\r\n");
    let (code, _, err) = run(
        &[
            "write",
            "-",
            "-o",
            "-",
            "--guard-formulas",
            "--delimiter",
            "'",
        ],
        r#"{"kind":"csv","rows":[["=1"]]}"#,
    );
    assert_eq!(code, 2, "{err}");
}

#[test]
fn kind_comes_from_the_extension_and_unsupported_kinds_exit_3() {
    let dir = tmp("kind");
    let csv = dir.join("a.csv");
    let (code, _, _) = run(
        &["write", "-", "-o", csv.to_str().unwrap()],
        r#"{"rows":[["a"]]}"#,
    );
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&csv).unwrap(), b"\xEF\xBB\xBFa\r\n");
    let (code, _, err) = run(
        &["write", "-", "-o", dir.join("x").to_str().unwrap()],
        r#"{"kind":"docx","blocks":[],"macros":true}"#,
    );
    assert_eq!(code, 3, "{err}");
    // An xlsx with a feature this writer lacks exits 3 and leaves no file.
    let (code, _, err) = run(
        &["write", "-", "-o", dir.join("a.xlsx").to_str().unwrap()],
        r#"{"sheets":[{"name":"S","rows":[],"pivot":1}]}"#,
    );
    assert_eq!(code, 3, "{err}");
    assert!(!dir.join("a.xlsx").exists());
    // A kind that disagrees with the extension warns.
    let x = dir.join("b.xlsx");
    let (code, _, err) = run(
        &["write", "-", "-o", x.to_str().unwrap()],
        r#"{"kind":"csv","rows":[["a"]]}"#,
    );
    assert_eq!(code, 0);
    assert!(err.contains("warning"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn bad_input_exits_65_and_leaves_no_file_and_keeps_the_old_one() {
    let dir = tmp("bad");
    let o = dir.join("out.csv");
    let os = o.to_str().unwrap();
    let (code, _, _) = run(&["write", "-", "-o", os], "not json");
    assert_eq!(code, 65);
    assert!(!o.exists());
    // A bad cell after good rows: nothing is left, not even a temp file.
    let (code, _, err) = run(
        &["write", "-", "-o", os],
        r#"{"kind":"csv","rows":[["ok"],["a",[1]]]}"#,
    );
    assert_eq!(code, 65);
    assert!(err.contains("row 2, column 2"), "{err}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    // An existing file survives a failed write.
    std::fs::write(&o, "old").unwrap();
    let (code, _, _) = run(
        &["write", "-", "-o", os],
        r#"{"kind":"csv","rows":[["ok"],["a",{}]]}"#,
    );
    assert_eq!(code, 65);
    assert_eq!(std::fs::read(&o).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // And is replaced by a good one.
    let (code, _, _) = run(
        &["write", "-", "-o", os, "--no-bom"],
        r#"{"kind":"csv","rows":[["new"]]}"#,
    );
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&o).unwrap(), b"new\r\n");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // Output in a missing folder: 74, with the path in the message.
    let (code, _, err) = run(
        &[
            "write",
            "-",
            "-o",
            dir.join("no/dir/x.csv").to_str().unwrap(),
        ],
        r#"{"kind":"csv","rows":[]}"#,
    );
    assert_eq!(code, 74);
    assert!(err.contains("x.csv"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn closed_pipe_on_stdout_is_quiet() {
    let rows: Vec<String> = (0..200_000)
        .map(|i| format!(r#"["row {i}","ععع"]"#))
        .collect();
    let json = format!(r#"{{"kind":"csv","rows":[{}]}}"#, rows.join(","));
    let dir = tmp("pipe");
    let inp = dir.join("in.json");
    std::fs::write(&inp, json).unwrap();
    let mut c = exe()
        .args(["write", inp.to_str().unwrap(), "-o", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(c.stdout.take()); // the reader goes away at once
    let o = c.wait_with_output().unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.stderr.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_named_write_is_still_read() {
    let dir = tmp("fallback");
    std::fs::write(dir.join("write"), "not an office file").unwrap();
    let (code, _, err) = run_in(Some(&dir), &["write"], "");
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("reading the file named `write`"), "{err}");
    // `--` and `./write` read it without the hint.
    let (code, _, err) = run_in(Some(&dir), &["--", "write"], "");
    assert_eq!(code, 65);
    assert!(
        !err.contains("hint") && !err.contains("reading the file named"),
        "{err}"
    );
    let (code, _, _) = run_in(Some(&dir), &["./write"], "");
    assert_eq!(code, 65);
    // A directory named write does not count.
    std::fs::remove_file(dir.join("write")).unwrap();
    std::fs::create_dir(dir.join("write")).unwrap();
    let (code, out, _) = run_in(
        Some(&dir),
        &["write", "-", "-o", "-", "--no-bom"],
        r#"{"kind":"csv","rows":[["a"]]}"#,
    );
    assert_eq!((code, out.as_slice()), (0, &b"a\r\n"[..]));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn non_utf8_paths_do_not_panic() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tmp("os");
    let name = std::ffi::OsStr::from_bytes(b"out-\xFF.csv");
    let o = dir.join(name);
    let mut c = exe()
        .arg("write")
        .arg("-")
        .arg("-o")
        .arg(&o)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(br#"{"kind":"csv","rows":[["a"]]}"#)
        .unwrap();
    let out = c.wait_with_output().unwrap();
    // macOS refuses such file names (exit 74); elsewhere it works. Either way, no panic (70).
    let code = out.status.code();
    assert!(
        matches!(code, Some(0 | 74)),
        "{code:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(o.exists(), code == Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn replacing_a_file_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("perm");
    let o = dir.join("out.csv");
    std::fs::write(&o, "old").unwrap();
    std::fs::set_permissions(&o, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (code, _, _) = run(
        &["write", "-", "-o", o.to_str().unwrap(), "--no-bom"],
        r#"{"kind":"csv","rows":[["new"]]}"#,
    );
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&o).unwrap(), b"new\r\n");
    assert_eq!(
        std::fs::metadata(&o).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // A new file gets the usual mode, not 0600.
    let n = dir.join("new.csv");
    let (code, _, _) = run(
        &["write", "-", "-o", n.to_str().unwrap()],
        r#"{"kind":"csv","rows":[["a"]]}"#,
    );
    assert_eq!(code, 0);
    assert_ne!(
        std::fs::metadata(&n).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn write_call_with_a_file_named_write_goes_to_write_mode() {
    let dir = tmp("both");
    std::fs::write(dir.join("write"), "not an office file").unwrap();
    std::fs::write(dir.join("in.json"), r#"{"kind":"csv","rows":[["a"]]}"#).unwrap();
    let (code, _, err) = run_in(
        Some(&dir),
        &["write", "in.json", "-o", "out.csv", "--no-bom"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("fetlar -- write"), "{err}");
    assert_eq!(std::fs::read(dir.join("out.csv")).unwrap(), b"a\r\n");
    // Reader-only flags still read the file.
    let (code, _, _) = run_in(Some(&dir), &["write", "--compact"], "");
    assert_eq!(code, 65);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn invalid_options_leave_nothing_behind() {
    let dir = tmp("opts");
    let o = dir.join("o.csv");
    for args in [
        &["--guard-formulas", "--delimiter", "'"][..],
        &["--delimiter", "a"],
        &["--delimiter", "\u{1}"],
    ] {
        let mut a = vec!["write", "-", "-o", o.to_str().unwrap()];
        a.extend_from_slice(args);
        let (code, _, err) = run(&a, r#"{"kind":"csv","rows":[["x"]]}"#);
        assert_eq!(code, 2, "{args:?} {err}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "{args:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rows_must_be_there_once() {
    for (json, what) in [
        (r#"{"kind":"csv"}"#, "missing"),
        (
            r#"{"kind":"csv","rows":[["a"]],"rows":[["b"]]}"#,
            "duplicate",
        ),
        (r#"{"kind":"csv","kind":"csv","rows":[]}"#, "duplicate"),
    ] {
        let (code, out, err) = run(&["write", "-", "-o", "-"], json);
        assert_eq!(code, 65, "{err}");
        assert!(err.contains(what), "{err}");
        assert!(out.is_empty(), "nothing on stdout after a bad input");
    }
}

#[test]
fn json_byte_order_marks() {
    let (code, out, err) = run(
        &["write", "-", "-o", "-", "--no-bom"],
        "\u{feff}{\"kind\":\"csv\",\"rows\":[[\"a\"]]}",
    );
    assert_eq!((code, out.as_slice()), (0, &b"a\r\n"[..]), "{err}");
    let mut c = exe()
        .args(["write", "-", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(&[0xFF, 0xFE, b'{', 0])
        .unwrap();
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(65));
    assert!(String::from_utf8_lossy(&o.stderr).contains("UTF-16"));
}

#[test]
fn a_bad_input_after_good_rows_writes_nothing_to_stdout() {
    let (code, out, err) = run(
        &["write", "-", "-o", "-"],
        r#"{"kind":"csv","rows":[["a"],["b"],[[1]]]}"#,
    );
    assert_eq!(code, 65);
    assert!(out.is_empty(), "{out:?} {err}");
    assert!(
        err.contains("row 3, column 1") && !err.contains("line"),
        "{err}"
    );
}

#[test]
fn unknown_kind_from_the_extension_says_so() {
    let (code, _, err) = run(&["write", "-", "-o", "x.txt"], r#"{"rows":[]}"#);
    assert_eq!(code, 65);
    assert!(err.contains("\"txt\" (from the output extension)"), "{err}");
}

#[cfg(unix)]
#[test]
fn symlinks_are_followed_also_when_dangling() {
    let dir = tmp("link");
    let target = dir.join("target.csv");
    let link = dir.join("link.csv");
    std::os::unix::fs::symlink("target.csv", &link).unwrap(); // dangling, relative
    let (code, _, err) = run(
        &["write", "-", "-o", link.to_str().unwrap(), "--no-bom"],
        r#"{"kind":"csv","rows":[["a"]]}"#,
    );
    assert_eq!(code, 0, "{err}");
    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read(&target).unwrap(), b"a\r\n");
    // And again over the now existing target.
    let (code, _, _) = run(
        &["write", "-", "-o", link.to_str().unwrap(), "--no-bom"],
        r#"{"kind":"csv","rows":[["b"]]}"#,
    );
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&target).unwrap(), b"b\r\n");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_read_only_output_is_replaced_and_stays_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("ro");
    let o = dir.join("o.csv");
    std::fs::write(&o, "old").unwrap();
    std::fs::set_permissions(&o, std::fs::Permissions::from_mode(0o444)).unwrap();
    let (code, _, err) = run(
        &["write", "-", "-o", o.to_str().unwrap(), "--no-bom"],
        r#"{"kind":"csv","rows":[["new"]]}"#,
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read(&o).unwrap(), b"new\r\n");
    assert_eq!(
        std::fs::metadata(&o).unwrap().permissions().mode() & 0o777,
        0o444
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn xlsx_is_written_from_sheets() {
    let dir = tmp("xlsx");
    let o = dir.join("out.xlsx");
    let json = r#"{"kind":"xlsx","sheets":[{"rows":[[{"v":"x"}]],"name":"Data","rtl":true,"merges":["A1:B1"]}]}"#;
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let bytes = std::fs::read(&o).unwrap();
    assert!(bytes.starts_with(b"PK"));
    // A bad date after good rows leaves nothing.
    let o2 = dir.join("bad.xlsx");
    let (code, _, err) = run(
        &["write", "-", "-o", o2.to_str().unwrap()],
        r#"{"kind":"xlsx","sheets":[{"name":"S","rows":[["a"],[{"v":"nope","t":"date"}]]}]}"#,
    );
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("row 2, column 1"), "{err}");
    assert!(!o2.exists());
    // CSV-only flags are refused.
    let (code, _, _) = run(&["write", "-", "-o", o2.to_str().unwrap(), "--lf"], json);
    assert_eq!(code, 2);
    // Overlapping merges are invalid input.
    let (code, _, _) = run(
        &["write", "-", "-o", o2.to_str().unwrap()],
        r#"{"kind":"xlsx","sheets":[{"name":"S","merges":["A1:B2","B2:C3"],"rows":[]}]}"#,
    );
    assert_eq!(code, 65);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn xlsx_exit(json: &str) -> (i32, String) {
    let (code, out, err) = run(&["write", "-", "-o", "-"], json);
    if code != 0 {
        assert!(
            out.is_empty(),
            "nothing on stdout after a failed write: {} bytes",
            out.len()
        );
    }
    (code, err)
}

#[test]
fn xlsx_unsupported_keys_exit_3_and_bad_values_65() {
    let sheet = |extra: &str, rows: &str| {
        format!(r#"{{"kind":"xlsx","sheets":[{{"name":"S",{extra}"rows":{rows}}}]}}"#)
    };
    // Unknown keys of cells, print, tables, validations and conditional formats.
    for (extra, rows) in [
        ("", r#"[[{"v":1,"sparkline":true}]]"#),
        ("", r#"[[{"v":1,"style":{"font":{"shadow":true}}}]]"#),
        (r#""print":{"scale":50},"#, "[]"),
        (
            r#""tables":[{"range":"A1:B2","name":"T","columns":["a","b"],"totals":true}],"#,
            "[]",
        ),
        (
            r#""validations":[{"range":"A1","type":"list","source":["a"],"prompt":"x"}],"#,
            "[]",
        ),
        (r#""validations":[{"range":"A1","type":"date"}],"#, "[]"),
        (r#""cond_formats":[{"range":"A1","type":"icons"}],"#, "[]"),
        (
            r#""cond_formats":[{"range":"A1","type":"cell","op":">","value":1,"stop":true}],"#,
            "[]",
        ),
        (r#""pivots":[],"#, "[]"),
    ] {
        let (code, err) = xlsx_exit(&sheet(extra, rows));
        assert_eq!(code, 3, "{extra} {rows}: {err}");
    }
    // Wrong types and duplicates are invalid input.
    for (extra, rows) in [
        (r#""hidden":"yes","#, "[]"),
        (r#""cols":[{"hidden":"yes"}],"#, "[]"),
        (
            r#""outline_rows":[{"from":1,"to":2,"level":1,"hidden":"no"}],"#,
            "[]",
        ),
        (
            r#""tables":[{"range":"A1:B2","name":"T","columns":[1,2]}],"#,
            "[]",
        ),
        (r#""name":"Again","#, "[]"),
        ("", r#"[[{"v":1,"v":2}]]"#),
        ("", r#"[[{"f":123}]]"#),
        ("", r#"[[{"f":null,"v":1}]]"#),
        ("", r#"[[{"f":true}]]"#),
        (r#""print":{"h_breaks":[0]},"#, "[]"),
    ] {
        let (code, err) = xlsx_exit(&sheet(extra, rows));
        assert_eq!(code, 65, "{extra} {rows}: {err}");
    }
}

#[test]
fn xlsx_table_headers_and_overlaps_are_checked() {
    let t = |rows: &str, extra: &str| {
        format!(
            r#"{{"kind":"xlsx","sheets":[{{"name":"S","tables":[{{"range":"A1:C3","name":"T","columns":["1","2","3"]}}],{extra}"rows":{rows}}}]}}"#
        )
    };
    let (code, err) = xlsx_exit(&t(r#"[[1,2,3],[1,2,3],[1,2,3]]"#, ""));
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("header row of table"), "{err}");
    let (code, err) = xlsx_exit(&t(r#"[]"#, ""));
    assert_eq!(code, 65, "{err}");
    let (code, err) = xlsx_exit(&t(
        r#"[["1","2","3"],[1,2,3],[1,2,3]]"#,
        r#""merges":["A2:B2"],"#,
    ));
    assert_eq!(code, 65, "{err}");
    let (code, err) = xlsx_exit(&t(
        r#"[["1","2","3"],[1,2,3],[1,2,3]]"#,
        r#""autofilter":"A1:C3","#,
    ));
    assert_eq!(code, 65, "{err}");
    let dir = tmp("table-ok");
    let o = dir.join("t.xlsx");
    let (code, _, err) = run(
        &["write", "-", "-o", o.to_str().unwrap()],
        &t(r#"[["1","2","3"],[1,2,3],[1,2,3]]"#, ""),
    );
    assert_eq!(code, 0, "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn xlsx_text_conditions_and_list_numbers() {
    let dir = tmp("cond");
    let o = dir.join("c.xlsx");
    let json = r#"{"kind":"xlsx","names":[{"name":"X","ref":"='Straße'!$A$1"}],"sheets":[{"name":"Straße","cond_formats":[{"range":"A1","type":"cell","op":"=","value":"say \"hi\""}],"validations":[{"range":"B1","type":"list","source":["a",1,2.5]}],"print":{"h_breaks":[6],"v_breaks":[2]},"outline_rows":[{"from":2,"to":3,"level":1,"collapsed":true}],"rows":[[{"f":"XLOOKUP(1,A:A,A:A)","v":1}],[2],[3],[4]]}]}"#;
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let z = std::fs::read(&o).unwrap();
    let mut a = zip::ZipArchive::new(std::io::Cursor::new(z)).unwrap();
    let mut read = |n: &str| {
        use std::io::Read;
        let mut s = String::new();
        a.by_name(n).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    let sheet = read("xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<formula>\"say \"\"hi\"\"\"</formula>"),
        "{sheet}"
    );
    assert!(sheet.contains("<formula1>\"a,1,2.5\"</formula1>"));
    assert!(sheet.contains("<brk id=\"6\""));
    assert!(sheet.contains("<brk id=\"2\""));
    assert!(sheet.contains("<f>_xlfn.XLOOKUP("));
    // Collapsed goes on the row after the group (row 4), not on the group.
    assert!(sheet.contains("<row r=\"4\" collapsed=\"1\">"), "{sheet}");
    assert!(!sheet.contains("<row r=\"2\" outlineLevel=\"1\" collapsed"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn xlsx_clashing_sheet_names_are_invalid() {
    let (code, err) = xlsx_exit(
        r#"{"kind":"xlsx","sheets":[{"name":"Straße","rows":[]},{"name":"STRASSE","rows":[]}]}"#,
    );
    assert_eq!(code, 65, "{err}");
}

fn docx_exit(json: &str) -> (i32, String) {
    let (code, out, err) = run(&["write", "-", "-o", "-"], json);
    if code != 0 {
        assert!(
            out.is_empty(),
            "nothing on stdout after a failed write: {} bytes",
            out.len()
        );
    }
    (code, err)
}

#[test]
fn docx_is_written_and_read_back() {
    let dir = tmp("docx");
    let o = dir.join("out.docx");
    let json = r#"{"kind":"docx","rtl":true,"properties":{"title":"T"},
        "blocks":[
          {"type":"heading","level":1,"text":"خطة","rtl":true},
          {"type":"paragraph","runs":[{"text":"a "},{"text":"b","bold":true},{"text":"link","link":"https://example.com"}]},
          {"type":"list_item","ordered":true,"level":0,"text":"one"},
          {"type":"list_item","ordered":true,"level":0,"text":"two"},
          {"type":"table","rows":[["x","y"],["1","2"]],"header_rows":1}]}"#;
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let doc = fetlar::read_path(&o, &fetlar::Options::default()).unwrap();
    let b = &doc.pages[0].blocks;
    assert_eq!(b[0].text, "خطة");
    assert!(b[0].rtl);
    assert_eq!(b[2].label.as_deref(), Some("1."));
    assert_eq!(b[3].label.as_deref(), Some("2."));
    assert_eq!(b[4].rows.as_ref().unwrap()[1], ["1", "2"]);
    // Writing again over the file keeps it valid and leaves no temporary file.
    let (code, _, _) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn docx_unsupported_keys_exit_3_and_bad_values_65() {
    let doc = |blocks: &str| format!(r#"{{"kind":"docx","blocks":[{blocks}]}}"#);
    for blocks in [
        r#"{"type":"smartart"}"#,
        r#"{"type":"paragraph","text":"x","animate":true}"#,
        r#"{"type":"paragraph","runs":[{"text":"x","glow":true}]}"#,
        r#"{"type":"table","rows":[["a"]],"floating":true}"#,
        r#"{"type":"image","src":"x.png","wrap":"square"}"#,
        r#"{"type":"toc","levels":"1-3","tab_leader":"dot"}"#,
    ] {
        let (code, err) = docx_exit(&doc(blocks));
        assert_eq!(code, 3, "{blocks}: {err}");
    }
    for json in [
        r#"{"kind":"docx","macros":1,"blocks":[]}"#,
        r#"{"kind":"docx","sections":[{"zoom":2,"blocks":[]}]}"#,
        r#"{"kind":"docx","properties":{"license":"x"},"blocks":[]}"#,
    ] {
        let (code, err) = docx_exit(json);
        assert_eq!(code, 3, "{json}: {err}");
    }
    for blocks in [
        r#"{"type":"paragraph","text":5}"#,
        r#"{"type":"paragraph","text":"x","bold":"yes"}"#,
        r#"{"type":"paragraph","text":"x","runs":[]}"#,
        r#"{"type":"heading","text":"x"}"#,
        r#"{"type":"heading","level":10,"text":"x"}"#,
        r#"{"type":"paragraph","text":"x","align":"middle"}"#,
        r#"{"type":"paragraph","text":"x","color":"red"}"#,
        r#"{"type":"paragraph","text":"x","text":"y"}"#,
        r#"{"type":"table","rows":[]}"#,
        r#"{"type":"table","rows":[["a","b"]],"merges":[{"from":[0,0],"to":[3,3]}]}"#,
        r#"{"type":"table","rows":[["a","b"]],"widths":[1.0]}"#,
        r#"{"type":"list_item","level":9,"text":"x"}"#,
        r#"{"type":"paragraph","runs":[{"text":"x","link":""}]}"#,
        r##"{"type":"paragraph","runs":[{"text":"x","link":"#nowhere"}]}"##,
        r#"{"type":"image","src":"/does/not/exist.png"}"#,
        r#"{"type":"paragraph","runs":[{"text":"a","bookmark":"b"},{"text":"c","bookmark":"b"}]}"#,
        r#"{"text":"no type"}"#,
    ] {
        let (code, err) = docx_exit(&doc(blocks));
        assert!(code == 65 || code == 66, "{blocks}: {code} {err}");
    }
    for json in [
        r#"{"kind":"docx"}"#,
        r#"{"kind":"docx","blocks":[],"sections":[]}"#,
        r#"{"kind":"docx","blocks":[],"blocks":[]}"#,
        r#"{"kind":"docx","rtl":"yes","blocks":[]}"#,
        r#"{"kind":"docx","sections":[{"page":"A9","blocks":[]}]}"#,
        r#"{"kind":"docx","sections":[{"margins":{"left":20},"blocks":[]}]}"#,
        r#"{"kind":"docx","styles":[{"name":"x"}],"blocks":[]}"#,
        r#"{"kind":"docx","styles":[{"id":"A","based_on":"A"}],"blocks":[]}"#,
    ] {
        let (code, err) = docx_exit(json);
        assert_eq!(code, 65, "{json}: {err}");
    }
}

#[test]
fn docx_failure_leaves_no_file_and_keeps_the_old_one() {
    let dir = tmp("docx-fail");
    let o = dir.join("keep.docx");
    std::fs::write(&o, b"old").unwrap();
    let (code, _, _) = run(
        &["write", "-", "-o", o.to_str().unwrap()],
        r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"fine"},{"type":"paragraph","text":3}]}"#,
    );
    assert_eq!(code, 65);
    assert_eq!(std::fs::read(&o).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // CSV and XLSX only flags.
    let (code, _, _) = run(
        &["write", "-", "-o", o.to_str().unwrap(), "--shared-strings"],
        r#"{"kind":"docx","blocks":[]}"#,
    );
    assert_eq!(code, 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn docx_images_resolve_next_to_the_input() {
    let dir = tmp("docx-img");
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0,
        0, 2, 0, 0, 0, 3, 8, 2, 0, 0, 0, 0, 0, 0, 0,
    ];
    std::fs::write(dir.join("p.png"), png).unwrap();
    std::fs::write(
        dir.join("in.json"),
        r#"{"kind":"docx","blocks":[{"type":"image","src":"p.png","width_in":1,"alt":"tiny"}]}"#,
    )
    .unwrap();
    let o = dir.join("o.docx");
    let (code, _, err) = run(
        &[
            "write",
            dir.join("in.json").to_str().unwrap(),
            "-o",
            o.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let z = zip::ZipArchive::new(std::fs::File::open(&o).unwrap()).unwrap();
    assert!(z
        .file_names()
        .any(|n| matches!(n, Ok(n) if n == "word/media/image1.png")));
    fetlar::read_path(&o, &fetlar::Options::default()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn docx_toc_lists_the_headings_with_bookmarks_and_page_refs() {
    use std::io::Read;
    let dir = tmp("docx-toc");
    let o = dir.join("o.docx");
    let json = r#"{"kind":"docx","headers":{"default":[{"type":"heading","level":1,"text":"Not in the table"}]},
        "blocks":[{"type":"toc","levels":"1-2"},{"type":"page_break"},
          {"type":"heading","level":1,"text":"One"},{"type":"paragraph","text":"x"},
          {"type":"heading","level":3,"text":"Too deep"},
          {"type":"page_break"},{"type":"paragraph","style":"Heading2","text":"Two a"},
          {"type":"table","rows":[[{"text":"cell"}]]}]}"#;
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let mut z = zip::ZipArchive::new(std::fs::File::open(&o).unwrap()).unwrap();
    let mut x = String::new();
    z.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut x)
        .unwrap();
    assert_eq!(x.matches("PAGEREF _Toc").count(), 2, "{x}");
    assert_eq!(x.matches("<w:bookmarkStart w:id=").count(), 3);
    assert!(x.contains("w:dirty=\"true\""));
    // Page of "One" is 2 (after the page break), "Two a" is 3.
    assert!(x.contains("<w:t>2</w:t>") && x.contains("<w:t>3</w:t>"));
    let mut h = String::new();
    z.by_name("word/header1.xml")
        .unwrap()
        .read_to_string(&mut h)
        .unwrap();
    assert!(!h.contains("_Toc"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn docx_safe_flag_refuses_dangerous_fields_and_links() {
    let ok = r#"{"kind":"docx","blocks":[{"type":"paragraph","runs":[{"text":"p","field":"PAGE"},{"text":"l","link":"https://example.com"}]}]}"#;
    let (code, _, err) = run(&["write", "-", "-o", "-", "--safe"], ok);
    assert_eq!(code, 0, "{err}");
    for bad in [
        r#"{"kind":"docx","blocks":[{"type":"paragraph","runs":[{"text":"x","field":"DDEAUTO c:\\cmd.exe"}]}]}"#,
        r#"{"kind":"docx","blocks":[{"type":"paragraph","runs":[{"text":"x","link":"file:///etc/passwd"}]}]}"#,
    ] {
        let (code, out, err) = run(&["write", "-", "-o", "-", "--safe"], bad);
        assert_eq!(code, 65, "{err}");
        assert!(out.is_empty() && err.contains("Safe mode"), "{err}");
        // Without the flag the same input is written.
        assert_eq!(run(&["write", "-", "-o", "-"], bad).0, 0);
    }
    let (code, _, err) = run(
        &["write", "-", "-o", "-", "--safe"],
        r#"{"kind":"csv","rows":[]}"#,
    );
    assert_eq!(code, 2, "{err}");
}

#[test]
fn docx_toc_scan_survives_huge_sizes_quickly() {
    let t = std::time::Instant::now();
    for h in ["1e300", "-1e300", "1.7976931348623157e308", "null"] {
        let json = format!(
            r#"{{"kind":"docx","blocks":[{{"type":"toc"}},{{"type":"image","src":"nope.png","height_in":{h}}},{{"type":"heading","level":1,"text":"A"}}]}}"#
        );
        let (code, _, _) = run(&["write", "-", "-o", "-"], &json);
        assert!(code == 65 || code == 66 || code == 0, "{h}: {code}");
    }
    // Many pages of text and breaks: still arithmetic.
    let mut blocks = String::from(r#"{"type":"toc"}"#);
    for _ in 0..2000 {
        blocks.push_str(r#",{"type":"page_break"},{"type":"heading","level":1,"text":"H"}"#);
    }
    let json = format!(r#"{{"kind":"docx","blocks":[{blocks}]}}"#);
    let (code, out, err) = run(&["write", "-", "-o", "-"], &json);
    assert_eq!(code, 0, "{err}");
    assert!(!out.is_empty());
    assert!(t.elapsed().as_secs() < 20);
}

// ---------------------------------------------------------------------------- runs lose nothing

/// Write `blocks` to a docx, read it back and give the text of every block.
fn docx_texts(blocks: &str) -> Vec<String> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = tmp(&format!(
        "texts{}",
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let o = dir.join("out.docx");
    let json = format!(r#"{{"kind":"docx","blocks":[{blocks}]}}"#);
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap(), "-q"], &json);
    assert_eq!(code, 0, "{err}");
    let doc = fetlar::read_path(&o, &fetlar::Options::default()).unwrap();
    let texts = doc.pages[0].blocks.iter().map(|b| b.text.clone()).collect();
    std::fs::remove_dir_all(&dir).unwrap();
    texts
}

#[test]
fn a_run_with_text_and_a_break_keeps_both_in_order() {
    let t = docx_texts(
        r#"{"type":"paragraph","runs":[{"text":"FIRST","break":"line"},{"text":"SECOND"}]}"#,
    );
    let (a, b) = (t[0].find("FIRST"), t[0].find("SECOND"));
    assert!(a.is_some() && b.is_some() && a < b, "{t:?}");
    let t = docx_texts(
        r#"{"type":"paragraph","runs":[{"text":"P1","break":"page"},{"text":"P2","break":"column"},{"text":"P3"}]}"#,
    );
    let at = |s: &str| t[0].find(s).unwrap_or(usize::MAX);
    assert!(at("P1") < at("P2") && at("P2") < at("P3"), "{t:?}");
}

#[test]
fn a_run_with_text_and_a_tab_or_symbol_keeps_the_text() {
    let t = docx_texts(
        r#"{"type":"paragraph","runs":[{"text":"Name","tab":true},{"text":"Value"},{"text":"Mark","symbol":169,"symbol_font":"Arial"}]}"#,
    );
    let at = |s: &str| t[0].find(s).unwrap_or(usize::MAX);
    assert!(
        at("Name") < at("Value") && at("Value") < at("Mark"),
        "{t:?}"
    );
    assert!(t[0].contains('\u{a9}'), "{t:?}");
    // Text, symbol, tab and break in one run: all of them are written.
    let t = docx_texts(
        r#"{"type":"paragraph","runs":[{"text":"T","symbol":169,"tab":true,"break":"line"},{"text":"END"}]}"#,
    );
    assert!(
        t[0].contains('T') && t[0].contains('\u{a9}') && t[0].contains("END"),
        "{t:?}"
    );
}

#[test]
fn run_keys_that_would_be_ignored_are_refused() {
    let doc = |run: &str| {
        format!(r#"{{"kind":"docx","blocks":[{{"type":"paragraph","runs":[{run}]}}]}}"#)
    };
    for run in [
        r#"{"field":"PAGE","text":"x","result":"y"}"#,
        r#"{"field":"PAGE","break":"line"}"#,
        r#"{"result":"1"}"#,
        r#"{"text":"a","symbol_font":"Arial"}"#,
        r#"{"text":"a","tooltip":"t"}"#,
        r#"{"text":"a","comment_author":"me"}"#,
    ] {
        let (code, err) = docx_exit(&doc(run));
        assert_eq!(code, 3, "{run}: {err}");
        assert!(
            !err.contains("not supported by this writer yet. \""),
            "{run}: {err}"
        );
    }
    let (_, err) = docx_exit(&doc(r#"{"text":"a","tooltip":"t"}"#));
    assert!(
        err.contains("\"tooltip\" only works together with \"link\""),
        "{err}"
    );
    // A field with its result is fine; `text` next to a field is its result.
    for run in [
        r#"{"field":"PAGE","result":"7"}"#,
        r#"{"field":"PAGE","text":"7"}"#,
        r#"{"field":"PAGE","text":"7","result":"7"}"#,
    ] {
        let (code, err) = docx_exit(&doc(run));
        assert_eq!(code, 0, "{run}: {err}");
    }
    let t = docx_texts(r#"{"type":"paragraph","runs":[{"field":"PAGE","text":"SHOWN"}]}"#);
    assert!(t[0].contains("SHOWN"), "{t:?}");
    // A table cell with both text and runs is refused; a cell key the writer never used exits 3.
    let (code, err) = docx_exit(
        r#"{"kind":"docx","blocks":[{"type":"table","rows":[[{"text":"a","runs":["b"]}]]}]}"#,
    );
    assert_eq!(code, 65, "{err}");
    let (code, err) = docx_exit(
        r#"{"kind":"docx","blocks":[{"type":"table","rows":[[{"text":"a","v_merge":"restart"}]]}]}"#,
    );
    assert_eq!(code, 3, "{err}");
}

#[test]
fn documented_cell_border_and_tab_keys_are_accepted() {
    let (code, err) = docx_exit(
        r#"{"kind":"docx","blocks":[
        {"type":"table","rows":[[{"text":"a","color":"C00000","bold":true,"valign":"center","width":1,"no_wrap":true}]],
         "borders":{"style":"double","width":1,"color":"336699","space":2}},
        {"type":"paragraph","text":"x\ty","border":{"style":"single","width":0.5,"color":"auto","space":4},
         "tabs":[{"pos":3,"kind":"decimal","leader":"dot"}]}]}"#,
    );
    assert_eq!(code, 0, "{err}");
    let (code, err) = docx_exit(
        r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"x","tabs":[{"pos":3,"align":"right"}]}]}"#,
    );
    assert_eq!(code, 3, "{err}");
}

// ---------------------------------------------------------------------------- --format, summary, --verify

#[test]
fn format_prints_the_spec_without_input() {
    for (kind, marker) in [
        ("docx", "## docx"),
        ("xlsx", "## xlsx"),
        ("csv", "## csv"),
        ("template", "{{"),
        ("all", "## docx"),
    ] {
        let (code, out, err) = run(&["write", "--format", kind], "");
        assert_eq!(code, 0, "{kind}: {err}");
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(marker), "{kind}: {text}");
        assert!(err.is_empty(), "{kind}: {err}");
    }
    let (_, out, _) = run(&["write", "--format", "docx"], "");
    let text = String::from_utf8(out).unwrap();
    for word in ["break", "column", "leader", "space", "color", "kind"] {
        assert!(text.contains(word), "{word} missing from the docx format");
    }
    let (code, _, err) = run(&["write", "--format", "pdf"], "");
    assert_eq!(code, 2, "{err}");
    let (code, _, err) = run(&["write"], "");
    assert_eq!(code, 2, "{err}");
}

#[test]
fn a_summary_is_printed_on_stderr_and_quiet_leaves_it_out() {
    let dir = tmp("summary");
    let docx = dir.join("r.docx");
    let json = r#"{"kind":"docx","blocks":[{"type":"heading","level":1,"text":"A"},
        {"type":"paragraph","text":"b"},{"type":"table","rows":[["x"]]},{"type":"table","rows":[["y"]]}]}"#;
    let (code, out, err) = run(&["write", "-", "-o", docx.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    assert!(out.is_empty());
    assert!(err.starts_with("fetlar: wrote "), "{err}");
    assert!(err.contains("4 blocks, 2 tables"), "{err}");
    let (code, _, err) = run(&["write", "-", "-o", docx.to_str().unwrap(), "-q"], json);
    assert_eq!((code, err.as_str()), (0, ""));

    let xlsx = dir.join("r.xlsx");
    let (_, _, err) = run(
        &["write", "-", "-o", xlsx.to_str().unwrap()],
        r#"{"kind":"xlsx","sheets":[{"name":"A","rows":[[1],[2]]},{"name":"B","rows":[[3]]}]}"#,
    );
    assert!(err.contains("2 sheets, 3 rows"), "{err}");
    let csv = dir.join("r.csv");
    let (_, _, err) = run(
        &["write", "-", "-o", csv.to_str().unwrap()],
        r#"{"rows":[["a"]]}"#,
    );
    assert!(err.contains("1 row") && !err.contains("1 rows"), "{err}");
    // Nothing on stderr when the file goes to stdout.
    let (_, _, err) = run(
        &["write", "-", "-o", "-"],
        r#"{"kind":"csv","rows":[["a"]]}"#,
    );
    assert_eq!(err, "");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn verify_prints_the_file_read_back() {
    let dir = tmp("verify");
    let docx = dir.join("v.docx");
    let json = r#"{"kind":"docx","blocks":[{"type":"heading","level":1,"text":"Title"},
        {"type":"paragraph","runs":[{"text":"FIRST","break":"line"},{"text":"SECOND"}]}]}"#;
    let (code, out, err) = run(
        &["write", "-", "-o", docx.to_str().unwrap(), "--verify", "-q"],
        json,
    );
    assert_eq!(code, 0, "{err}");
    let md = String::from_utf8(out).unwrap();
    assert!(md.contains("# Title") && md.contains("FIRST"), "{md}");
    assert!(md.find("FIRST") < md.find("SECOND"), "{md}");
    let csv = dir.join("v.csv");
    let (code, out, _) = run(
        &["write", "-", "-o", csv.to_str().unwrap(), "--verify", "-q"],
        r#"{"rows":[["h1","h2"],["a","b"]]}"#,
    );
    assert_eq!(code, 0);
    assert!(String::from_utf8(out).unwrap().contains("h1"));
    let (code, _, _) = run(
        &["write", "-", "-o", "-", "--verify"],
        r#"{"rows":[["a"]]}"#,
    );
    assert_eq!(code, 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------------- mistyped commands

#[test]
fn a_mistyped_command_is_not_a_missing_output_folder() {
    let (code, _, err) = run(&["describe-format", "docx"], "");
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("not a command or a file"), "{err}");
    assert!(err.contains("fetlar write --format docx"), "{err}");
    assert!(!err.contains("-o <folder>"), "{err}");
    for (name, want) in [
        ("describe_write_format", "fetlar write --format"),
        ("read_office_file", "fetlar <file>"),
        ("compare_office_files", "fetlar diff"),
        ("fill_office_template", "fetlar fill"),
        ("search_office_files", "fetlar search"),
        ("wirte", "`fetlar write`"),
    ] {
        let (code, _, err) = run(&[name, "x"], "");
        assert_eq!(code, 2, "{name}: {err}");
        assert!(err.contains(want), "{name}: {err}");
    }
    // A name with an extension or a folder is still a file: the usual error.
    let (code, _, err) = run(&["nothere.docx"], "");
    assert_eq!(code, 66, "{err}");
    // So is a missing file without an extension that is no command.
    for name in ["Makefile", "notes"] {
        let (code, _, err) = run(&[name], "");
        assert_eq!(code, 66, "{name}: {err}");
    }
}

/// Write a docx from `json` and return the named parts of the package as text (missing parts are empty).
fn docx_parts(name: &str, json: &str, parts: &[&str]) -> Vec<String> {
    use std::io::Read;
    let dir = tmp(name);
    let o = dir.join("o.docx");
    let (code, _, err) = run(&["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let mut z = zip::ZipArchive::new(std::fs::File::open(&o).unwrap()).unwrap();
    let out = parts
        .iter()
        .map(|p| {
            let mut s = String::new();
            if let Ok(mut f) = z.by_name(p) {
                f.read_to_string(&mut s).unwrap();
            }
            s
        })
        .collect();
    std::fs::remove_dir_all(&dir).unwrap();
    out
}

fn grid_widths(x: &str) -> Vec<i32> {
    let g = x
        .split("<w:tblGrid>")
        .nth(1)
        .unwrap()
        .split("</w:tblGrid>")
        .next()
        .unwrap();
    g.split("w:w=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn docx_cell_shading_is_written_on_the_cell_only() {
    let x = &docx_parts(
        "docx-shd",
        r#"{"kind":"docx","blocks":[{"type":"table","header_rows":1,"header_shading":"1F6F5F",
          "rows":[["h",{"text":"c","shading":"D9E2F3","bold":true}],["a",{"runs":[{"text":"r"}],"shading":"FFFF00"}]]}]}"#,
        &["word/document.xml"],
    )[0];
    // The header cell, "c" and the "r" cell: one shd each, all in a tcPr.
    assert_eq!(x.matches("<w:shd ").count(), 3, "{x}");
    for cell in x.split("<w:tc>").skip(1) {
        let (_, body) = cell.split_once("</w:tcPr>").unwrap();
        let body = body.split("</w:tc>").next().unwrap();
        assert!(!body.contains("<w:shd "), "shading leaked: {cell}");
    }
    assert!(x.contains("w:fill=\"D9E2F3\""), "{x}");
    assert!(x.contains("<w:b/>"), "{x}");
}

#[test]
fn docx_paragraph_border_sides() {
    let hdr = r#"{"type":"paragraph","text":"H","border":{"bottom":{"style":"single","width":1,"color":"1F6F5F","space":4}}}"#;
    let json = format!(
        r#"{{"kind":"docx","headers":{{"default":[{hdr}]}},"footers":{{"default":[{{"type":"paragraph","text":"F","border":{{"top":{{"width":0.5}}}}}}]}},
        "blocks":[{{"type":"paragraph","text":"a","border":{{"start":"single","end":{{"style":"double"}},"between":true}}}},
                  {{"type":"paragraph","text":"b","border":true}},
                  {{"type":"paragraph","text":"c","border":"dashed"}},
                  {{"type":"paragraph","text":"d","border":{{"style":"single","width":2}}}}]}}"#
    );
    let p = docx_parts(
        "docx-bdr",
        &json,
        &["word/document.xml", "word/header1.xml", "word/footer1.xml"],
    );
    let h = &p[1];
    assert!(
        h.contains("<w:pBdr><w:bottom w:val=\"single\" w:sz=\"8\" w:space=\"4\" w:color=\"1F6F5F\"/></w:pBdr>"),
        "{h}"
    );
    assert!(p[2].contains("<w:pBdr><w:top "), "{}", p[2]);
    let d = &p[0];
    let first = d
        .split("<w:pBdr>")
        .nth(1)
        .unwrap()
        .split("</w:pBdr>")
        .next()
        .unwrap();
    assert!(
        first.starts_with("<w:left ")
            && first.contains("<w:right w:val=\"double\"")
            && first.contains("<w:between "),
        "{first}"
    );
    assert!(!first.contains("<w:top") && !first.contains("<w:bottom"));
    let boxed = d.split("<w:pBdr>").nth(2).unwrap();
    assert!(boxed.starts_with("<w:top ") && boxed.contains("<w:right "));
    assert_eq!(d.matches("<w:pBdr>").count(), 4);
    let bad = |border: &str| {
        docx_exit(&format!(
            r#"{{"kind":"docx","blocks":[{{"type":"paragraph","text":"x","border":{border}}}]}}"#
        ))
    };
    let (code, err) = bad(r#"{"bottom":true,"middle":true}"#);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("Valid keys"), "{err}");
    let (code, err) = bad(r#"{"left":true,"start":true}"#);
    assert_eq!(code, 65, "{err}");
}

#[test]
fn docx_table_level_styling() {
    let x = &docx_parts(
        "docx-tblstyle",
        r#"{"kind":"docx","blocks":[{"type":"table","header_rows":1,"header_shading":"1F6F5F","header_color":"FFFFFF",
          "band_shading":"EEF5F3","cell_padding":{"top":3,"bottom":3,"left":6,"right":6},"font_size":9,
          "rows":[["h1","h2"],["a","b"],["c","d"],[{"text":"e","bold":false,"color":"FF0000","size":12},"f"],["g","h"]]}]}"#,
        &["word/document.xml"],
    )[0];
    assert!(
        x.contains("<w:tblCellMar><w:top w:w=\"60\"") && x.contains("<w:left w:w=\"120\""),
        "{x}"
    );
    let rows: Vec<&str> = x.split("<w:tr>").skip(1).collect();
    assert!(
        rows[0].contains("<w:color w:val=\"FFFFFF\"/>")
            && rows[0].contains("<w:b/>")
            && rows[0].contains("<w:sz w:val=\"18\"/>")
    );
    // Body rows 1..4: bands on the 2nd and 4th.
    assert!(!rows[1].contains("EEF5F3") && rows[2].contains("EEF5F3"));
    assert!(!rows[3].contains("EEF5F3") && rows[4].contains("EEF5F3"));
    // The cell's own settings win over the table's.
    assert!(rows[3].contains("<w:sz w:val=\"24\"/>") && rows[3].contains("FF0000"));
    assert!(!rows[3].split("</w:tc>").next().unwrap().contains("<w:b/>"));
    // [odd, even], and a cell's own shading is kept over the band.
    let y = &docx_parts(
        "docx-tblstyle2",
        r#"{"kind":"docx","blocks":[{"type":"table","band_shading":["AAAAAA",null],"header_bold":false,"header_rows":1,"cell_padding":5,
          "rows":[["h"],["a"],[{"text":"b","shading":"123456"}],["c"]]}]}"#,
        &["word/document.xml"],
    )[0];
    let rows: Vec<&str> = y.split("<w:tr>").skip(1).collect();
    assert!(rows[1].contains("AAAAAA") && !rows[2].contains("AAAAAA"));
    assert!(rows[2].contains("123456") && rows[3].contains("AAAAAA"));
    assert!(!rows[0].contains("<w:b/>"));
    for bad in [
        r#""header_color":"red""#,
        r#""band_shading":"nope""#,
        r#""band_shading":["AAAAAA"]"#,
        r#""cell_padding":"x""#,
        r#""cell_padding":{"middle":1}"#,
        r#""font_size":0"#,
        r#""cell_padding":2,"cell_margin":0.1"#,
    ] {
        let (code, err) = docx_exit(&format!(
            r#"{{"kind":"docx","blocks":[{{"type":"table","rows":[["a"]],{bad}}}]}}"#
        ));
        assert!(code == 65 || code == 3, "{bad}: {code} {err}");
    }
}

fn zip_part(path: &Path, name: &str) -> Vec<u8> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut v = Vec::new();
    z.by_name(name).unwrap().read_to_end(&mut v).unwrap();
    v
}

#[test]
fn embedded_fonts_are_written_obfuscated_and_quiet() {
    let d = tmp("embed");
    let font = common::test_font("Zzyzx Brand", "Bold", 0, true, false);
    std::fs::create_dir_all(d.join("fonts")).unwrap();
    std::fs::write(d.join("fonts/Zzyzx-Bold.ttf"), &font).unwrap();
    std::fs::write(
        d.join("in.json"),
        r#"{"kind":"docx","embed_fonts":["fonts/Zzyzx-Bold.ttf"],"defaults":{"font":"Zzyzx Brand"},"blocks":[{"type":"paragraph","text":"Hello","font":"zzyzx brand"}]}"#,
    )
    .unwrap();
    let (code, _, err) = run_in(Some(&d), &["write", "in.json", "-o", "out.docx", "-q"], "");
    assert_eq!((code, err.as_str()), (0, ""));
    let out = d.join("out.docx");
    let table = String::from_utf8(zip_part(&out, "word/fontTable.xml")).unwrap();
    assert!(table.contains("<w:font w:name=\"Zzyzx Brand\">"), "{table}");
    let marker = "<w:embedBold r:id=\"rId1\" w:fontKey=\"";
    let at = table.find(marker).unwrap() + marker.len();
    let guid = &table[at..at + 38];
    let obf = zip_part(&out, "word/fonts/font1.odttf");
    assert_ne!(obf[..32], font[..32]);
    assert_eq!(
        fetlar::write::docx::obfuscate_font(&obf, guid).unwrap(),
        font
    );
    assert!(String::from_utf8(zip_part(&out, "word/settings.xml"))
        .unwrap()
        .contains("<w:embedTrueTypeFonts/>"));
    assert!(String::from_utf8(zip_part(&out, "[Content_Types].xml"))
        .unwrap()
        .contains("obfuscatedFont"));
    // The reader opens it without complaint.
    let (code, text, err) = run(&[out.to_str().unwrap()], "");
    assert_eq!(code, 0, "{err}");
    assert!(String::from_utf8_lossy(&text).contains("Hello"));
}

#[test]
fn restricted_fonts_and_other_font_files_are_refused() {
    let d = tmp("embed-bad");
    std::fs::write(
        d.join("r.ttf"),
        common::test_font("Locked", "Regular", 2, false, false),
    )
    .unwrap();
    std::fs::write(d.join("c.otf"), b"OTTO\0\0\0\0\0\0\0\0").unwrap();
    for (f, why) in [
        ("r.ttf", "forbids embedding"),
        ("c.otf", "TrueType"),
        ("missing.ttf", "missing.ttf"),
    ] {
        let json = format!(r#"{{"kind":"docx","embed_fonts":["{f}"],"blocks":[]}}"#);
        std::fs::write(d.join("in.json"), json).unwrap();
        let (code, _, err) = run_in(Some(&d), &["write", "in.json", "-o", "o.docx"], "");
        assert!(code == 65 || code == 66, "{f}: {code} {err}");
        assert!(
            err.contains(why) && err.contains("embed_fonts[0]"),
            "{f}: {err}"
        );
        assert!(!d.join("o.docx").exists());
    }
}

#[test]
fn docx_auto_widths_fit_the_page_and_the_content() {
    let long = "word ".repeat(60);
    let x = &docx_parts(
        "docx-auto",
        &format!(
            r#"{{"kind":"docx","blocks":[{{"type":"table","widths":"auto","header_rows":1,
          "rows":[["No","Name","Notes"],["1","Ali","{long}"],["22","Mohammed Abdulrahman","short"]]}}]}}"#
        ),
        &["word/document.xml"],
    )[0];
    let g = grid_widths(x);
    assert_eq!(g.len(), 3);
    let total: i32 = g.iter().sum();
    assert!(g[0] < g[1] && g[1] < g[2], "{g:?}");
    assert!(g[0] >= 360, "{g:?}");
    assert!((8000..=15000).contains(&total), "{total}");
    assert!(
        x.contains(&format!("<w:tcW w:w=\"{}\"", g[0])) && x.contains("w:type=\"fixed\""),
        "{x}"
    );
    // Arabic in a right-to-left table; a landscape page is wider than a portrait one.
    let arabic = |orient: &str| {
        let x = &docx_parts(
            "docx-auto-ar",
            &format!(
                r#"{{"kind":"docx","rtl":true,"sections":[{{"orientation":"{orient}","blocks":[{{"type":"table","widths":"auto","rtl":true,"header_rows":1,
          "rows":[["الرقم","الاسم الكامل","الملاحظات"],["1","علي بن محمد","{}"]]}}]}}]}}"#,
                "نص طويل جدا ".repeat(30)
            ),
            &["word/document.xml"],
        )[0];
        grid_widths(x)
    };
    let (p, l) = (arabic("portrait"), arabic("landscape"));
    assert!(p.iter().sum::<i32>() < l.iter().sum::<i32>(), "{p:?} {l:?}");
    assert!(p[2] > p[0] && p[2] > p[1], "{p:?}");
    // Numeric widths still work; a bad word fails.
    let n = &docx_parts(
        "docx-num",
        r#"{"kind":"docx","blocks":[{"type":"table","widths":[1,2],"rows":[["a","b"]]}]}"#,
        &["word/document.xml"],
    )[0];
    assert_eq!(grid_widths(n), [1440, 2880]);
    let (code, err) =
        docx_exit(r#"{"kind":"docx","blocks":[{"type":"table","widths":"wide","rows":[["a"]]}]}"#);
    assert_eq!(code, 65, "{err}");
}

#[test]
fn a_font_that_is_not_installed_gives_a_warning_but_known_ones_do_not() {
    let d = tmp("embed-warn");
    let json = r#"{"kind":"docx","defaults":{"font":"Zzyzx Brand Face"},"blocks":[{"type":"paragraph","text":"x","font":"Georgia"}]}"#;
    let (code, _, err) = run_in(Some(&d), &["write", "-", "-o", "o.docx"], json);
    assert_eq!(code, 0);
    assert!(
        err.contains("warning: the font \"Zzyzx Brand Face\" is not installed"),
        "{err}"
    );
    assert!(!err.contains("Georgia"), "{err}");
    let (code, _, err) = run_in(
        Some(&d),
        &["write", "-", "-o", "p.docx", "-q"],
        r#"{"kind":"docx","blocks":[{"type":"paragraph","text":"x","font":"Calibri"}]}"#,
    );
    assert_eq!((code, err.as_str()), (0, ""));
}

#[test]
fn start_is_for_ordered_list_items_only() {
    let one = |b: &str| docx_exit(&format!(r#"{{"kind":"docx","blocks":[{b}]}}"#));
    for b in [
        r#"{"type":"paragraph","text":"a","start":3}"#,
        r#"{"type":"list_item","text":"a","start":3}"#,
        r#"{"type":"list_item","text":"a","ordered":false,"start":3}"#,
    ] {
        let (code, err) = one(b);
        assert_eq!(code, 3, "{b}: {err}");
    }
    let (code, err) = one(r#"{"type":"list_item","text":"a","ordered":true,"start":3}"#);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_bad_cell_size_is_reported_as_a_size_with_auto_widths() {
    let (code, err) = docx_exit(
        r#"{"kind":"docx","blocks":[{"type":"table","widths":"auto","rows":[[{"text":"x","size":1e300},"b"]]}]}"#,
    );
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("size"), "{err}");
    assert!(!err.contains("column width"), "{err}");
}
