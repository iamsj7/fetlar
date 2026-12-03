//! `fetlar write` for xlsx: the formula and reference checks, column widths, pictures and charts.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use std::io::{Read, Write};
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

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-xlsxw-{}-{name}", std::process::id())))
}

/// The exit code and message of a write to stdout; nothing is on stdout after a failure.
fn xlsx_exit(json: &str) -> (i32, String) {
    let (code, out, err) = run_in(None, &["write", "-", "-o", "-"], json);
    if code != 0 {
        assert!(out.is_empty(), "nothing on stdout after a failed write");
    }
    (code, err)
}

/// A written workbook's parts, by name.
fn parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut v = Vec::new();
            f.read_to_end(&mut v).unwrap();
            (f.name_raw().iter().map(|b| *b as char).collect(), v)
        })
        .collect()
}

fn part(ps: &[(String, Vec<u8>)], name: &str) -> String {
    let (_, v) = ps.iter().find(|(n, _)| n == name).unwrap_or_else(|| {
        panic!(
            "no part {name} in {:?}",
            ps.iter().map(|p| &p.0).collect::<Vec<_>>()
        )
    });
    String::from_utf8(v.clone()).unwrap()
}

fn write_to(dir: &Path, json: &str) -> (Vec<(String, Vec<u8>)>, std::path::PathBuf) {
    let o = dir.join("out.xlsx");
    let (code, _, err) = run_in(None, &["write", "-", "-o", o.to_str().unwrap()], json);
    assert_eq!(code, 0, "{err}");
    let bytes = std::fs::read(&o).unwrap();
    (parts(&bytes), o)
}

// ------------------------------------------------------------------------------------------- formulas

/// One sheet "Data" (and a second, "My Sheet", with a table "Sales") whose third cell has this formula.
fn formula_doc(f: &str) -> String {
    let f = f.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        r#"{{"kind":"xlsx","sheets":[{{"name":"Data","rows":[[1,2,{{"f":"{f}","v":3}}]]}},{{"name":"My Sheet","tables":[{{"range":"A1:B2","name":"Sales","columns":["Qty","Price"]}}],"rows":[["Qty","Price"],[1,2]]}}]}}"#
    )
}

#[test]
fn formulas_the_docs_refuse_are_refused_on_the_cli() {
    for f in [
        r#"_xlfn.IMAGE("http://example.com/a.png")"#,
        r#"IMAGE("a")"#,
        r#"WEBSERVICE("http://example.com")"#,
        r#"FILTERXML("<a/>","//a")"#,
        r#"INDIRECT("A1")"#,
        r#"CELL("filename")"#,
        r#"INFO("directory")"#,
        r#"RTD("x","","y")"#,
        r#"CALL("lib","f","A")"#,
        r#"REGISTER("lib","f","A")"#,
        r#"CUBEVALUE("c","x")"#,
        r#"HYPERLINK("file:///etc/passwd","x")"#,
        r#"HYPERLINK("javascript:alert(1)","x")"#,
        r#"NOSUCHFUNCTION(1)"#,
        r#"cmd|'/c calc'!A1"#,
        r#"SUM(Nope!A:B)"#,
        r#"SUM('No Such'!A1:A3)"#,
        r#"SUM([Book.xlsx]Data!A1)"#,
        r#"SUM('C:\dir\[b.xlsx]S'!A1)"#,
        r#"SUM([1]Data!A1)"#,
        r#"SUM(Sales[Nope+1])"#,
        r#"SUM(Missing[Qty])"#,
        r#"SUM(Data!A1"#,
    ] {
        let (code, err) = xlsx_exit(&formula_doc(f));
        assert_eq!(code, 65, "{f}: {err}");
        assert!(err.contains("column 3"), "{f}: {err}");
    }
}

#[test]
fn formulas_that_only_compute_are_written_on_the_cli() {
    for f in [
        "SUM(A1:B1)",
        "=SUM(Data!A1:B1)",
        "SUM('My Sheet'!A1:B2)",
        "SUM('My Sheet'!A:B)",
        "SUM(Sales[Qty])",
        "SUM(Sales[[#Headers],[Qty]])",
        "XLOOKUP(1,A1:B1,A1:B1)",
        r#"HYPERLINK("https://example.com","site")"#,
        r##"HYPERLINK("#'My Sheet'!A1","jump")"##,
        r#"HYPERLINK("mailto:a@example.com","mail")"#,
        r#"IF(A1>1,"a b","c")"#,
    ] {
        let (code, err) = xlsx_exit(&formula_doc(f));
        assert_eq!(code, 0, "{f}: {err}");
    }
}

#[test]
fn references_outside_the_workbook_are_refused_on_the_cli() {
    let doc = |extra: &str, name: &str, cell: &str| {
        format!(r#"{{"kind":"xlsx",{extra}"sheets":[{{"name":"Data","rows":[[{cell}]]{name}}}]}}"#)
    };
    for (extra, name, cell) in [
        (r#""names":[{"name":"X","ref":"=[1]Data!$A$1"}],"#, "", "1"),
        (r#""names":[{"name":"X","ref":"=Nope!$A$1"}],"#, "", "1"),
        (r#""names":[{"name":"X","ref":"SUM(A1)"}],"#, "", "1"),
        (
            "",
            r#","validations":[{"range":"A1","type":"list","source":"INDIRECT(\"B1\")"}]"#,
            "1",
        ),
        (
            "",
            r#","validations":[{"range":"A1","type":"list","source":"Nope!$A$1:$A$3"}]"#,
            "1",
        ),
        (
            "",
            r#","cond_formats":[{"range":"A1","type":"cell","op":">","value":[1]}]"#,
            "1",
        ),
        ("", "", r#"{"v":"x","link":{"url":"file:///etc/passwd"}}"#),
        ("", "", r#"{"v":"x","link":{"url":"javascript:alert(1)"}}"#),
        ("", "", r#"{"v":"x","link":{"sheet":"Nope","cell":"A1"}}"#),
    ] {
        let (code, err) = xlsx_exit(&doc(extra, name, cell));
        assert_eq!(code, 65, "{extra}{name}{cell}: {err}");
    }
    for (extra, name, cell) in [
        (r#""names":[{"name":"X","ref":"=Data!$A$1"}],"#, "", "1"),
        (
            "",
            r#","validations":[{"range":"A1","type":"list","source":"Data!$B$1:$B$3"}]"#,
            "1",
        ),
        ("", "", r#"{"v":"x","link":{"url":"https://example.com"}}"#),
        ("", "", r#"{"v":"x","link":{"sheet":"Data","cell":"B2"}}"#),
    ] {
        let (code, err) = xlsx_exit(&doc(extra, name, cell));
        assert_eq!(code, 0, "{extra}{name}{cell}: {err}");
    }
}

// ------------------------------------------------------------------------------------------ auto width

/// The `width` attributes of a sheet's `<col>` elements, by 1-based column.
fn col_widths(sheet_xml: &str) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    for c in sheet_xml.split("<col ").skip(1) {
        let attr = |k: &str| -> Option<&str> {
            let i = c.find(&format!("{k}=\""))? + k.len() + 2;
            c[i..].split('"').next()
        };
        let (Some(min), Some(w)) = (attr("min"), attr("width")) else {
            continue;
        };
        out.push((min.parse().unwrap(), w.parse().unwrap()));
    }
    out
}

/// What the writer stores for a width of this many characters: Excel adds 5 pixels of padding.
fn stored(chars: f64) -> f64 {
    ((chars * 7.0 + 5.0) / 7.0 * 256.0).trunc() / 256.0
}

fn width_of(widths: &[(usize, f64)], col: usize) -> f64 {
    widths
        .iter()
        .find(|(c, _)| *c == col)
        .map(|(_, w)| *w)
        .unwrap_or_else(|| panic!("no width for column {col} in {widths:?}"))
}

#[test]
fn auto_columns_are_sized_from_the_displayed_text() {
    let dir = tmp("auto");
    let json = r##"{"kind":"xlsx","sheets":[{"name":"S","cols":[{"width":"auto"},{"width":"auto"},{"width":30},{"width":"auto"},{}],
      "rows":[
        ["Short",{"v":1234567.891,"fmt":"#,##0.00 \"SAR\""},"x",{"v":"2026-03-01","t":"date","fmt":"dd/mm/yyyy"},"left alone"],
        ["A noticeably longer text value",1,"y",{"v":"2026-03-02","t":"date","fmt":"dd/mm/yyyy"},"z"],
        [{"v":"الأمانة العامة للمشاريع","bold":true},2,"z",null,null],
        ["日本語のテキスト",{"f":"B1","v":42},null,null,null]
      ]}]}"##;
    let (ps, _) = write_to(&dir, json);
    let w = col_widths(&part(&ps, "xl/worksheets/sheet1.xml"));
    // Column A: the longest text (30 characters) decides.
    assert!(width_of(&w, 1) > 22.0 && width_of(&w, 1) < 32.0, "{w:?}");
    // Column B: "1,234,567.89 SAR" (16 characters) as Excel shows it, not the 11 of the bare number.
    assert!(width_of(&w, 2) > 15.0 && width_of(&w, 2) < 22.0, "{w:?}");
    // A width of its own wins; the date shows as 10 characters.
    assert_eq!(width_of(&w, 3), stored(30.0));
    assert!(width_of(&w, 4) >= 10.0 && width_of(&w, 4) < 16.0, "{w:?}");
    // A column that is not auto gets no width.
    assert!(!w.iter().any(|(c, _)| *c == 5), "{w:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn auto_width_covers_every_column_and_is_capped() {
    let dir = tmp("auto-all");
    let long = "W".repeat(300);
    let json = format!(
        r#"{{"kind":"xlsx","sheets":[{{"name":"S","auto_width":true,"cols":[{{"width":12}}],
        "merges":["A1:D1"],
        "rows":[
          ["A title that is merged over four columns and must not widen column A at all"],
          ["a","bb",{{"v":"{long}"}},"日本"],
          [1,{{"v":"2026-03-01T13:45:00","t":"date"}},"c",{{"v":"wide","bold":true}}]
        ]}}]}}"#
    );
    let (ps, _) = write_to(&dir, &json);
    let w = col_widths(&part(&ps, "xl/worksheets/sheet1.xml"));
    // Column A has a width of its own: auto_width leaves it. The merged title is not measured.
    assert_eq!(width_of(&w, 1), stored(12.0));
    // A date with a time shows as 19 characters (yyyy-mm-dd hh:mm:ss).
    assert!(width_of(&w, 2) > 17.0 && width_of(&w, 2) < 24.0, "{w:?}");
    // At most 80 characters.
    assert_eq!(width_of(&w, 3), stored(80.0));
    // Never narrower than Excel's default.
    assert_eq!(width_of(&w, 4), stored(8.43));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn auto_width_reads_a_large_sheet_without_holding_it() {
    // 60,000 rows: the widest cell is near the end.
    let dir = tmp("auto-big");
    let mut json =
        String::from(r#"{"kind":"xlsx","sheets":[{"name":"S","auto_width":true,"rows":["#);
    for i in 0..60_000 {
        if i > 0 {
            json.push(',');
        }
        let t = if i == 59_990 {
            "a much longer value near the end"
        } else {
            "x"
        };
        json.push_str(&format!(r#"["{t}",{i}]"#));
    }
    json.push_str("]}]}");
    let (ps, _) = write_to(&dir, &json);
    let w = col_widths(&part(&ps, "xl/worksheets/sheet1.xml"));
    assert!(width_of(&w, 1) > 24.0, "{w:?}");
    assert!(width_of(&w, 2) < 12.0, "{w:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn column_width_errors() {
    let doc =
        |c: &str| format!(r#"{{"kind":"xlsx","sheets":[{{"name":"S","cols":[{c}],"rows":[]}}]}}"#);
    let (code, err) = xlsx_exit(&doc(r#"{"width":"wide"}"#));
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("auto"), "{err}");
    let (code, _) = xlsx_exit(&doc(r#"{"width":"auto","hidden":true}"#));
    assert_eq!(code, 0);
}

// -------------------------------------------------------------------------------------------- pictures

/// The header of a PNG of this size (enough for the size to be read), a GIF, a JPEG and a BMP.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn gif(w: u16, h: u16) -> Vec<u8> {
    let mut b = b"GIF89a".to_vec();
    b.extend_from_slice(&w.to_le_bytes());
    b.extend_from_slice(&h.to_le_bytes());
    b.extend_from_slice(&[0, 0, 0, 0x3B]);
    b
}

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xFF, 0xD9]);
    b
}

fn bmp(w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![0u8; 30];
    b[0] = b'B';
    b[1] = b'M';
    b[18..22].copy_from_slice(&w.to_le_bytes());
    b[22..26].copy_from_slice(&h.to_le_bytes());
    b
}

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

fn images_doc(images: &str) -> String {
    format!(r#"{{"kind":"xlsx","sheets":[{{"name":"S","images":{images},"rows":[["a"]]}}]}}"#)
}

fn write_in(dir: &Path, json: &str) -> (i32, String, Vec<(String, Vec<u8>)>) {
    let o = dir.join("out.xlsx");
    let (code, _, err) = run_in(Some(dir), &["write", "-", "-o", o.to_str().unwrap()], json);
    let ps = if code == 0 {
        parts(&std::fs::read(&o).unwrap())
    } else {
        assert!(!o.exists(), "nothing is left after a failed write");
        Vec::new()
    };
    (code, err, ps)
}

#[test]
fn pictures_are_placed_from_files_and_data_uris() {
    let dir = tmp("pics");
    std::fs::write(dir.join("a.png"), png(200, 100)).unwrap();
    std::fs::write(dir.join("b.gif"), gif(10, 20)).unwrap();
    std::fs::write(dir.join("c.jpg"), jpeg(30, 30)).unwrap();
    let images = format!(
        r#"[{{"src":"a.png","at":"B2","width_px":100,"alt":"Logo \"one\""}},
            {{"src":"a.png","at":"B10","to":"F12"}},
            {{"src":"b.gif","at":"H2"}},
            {{"src":"c.jpg","at":"H8","height_px":60}},
            {{"src":"data:image/png;base64,{PNG_B64}","at":"J2","width_px":16,"height_px":16}}]"#
    );
    let (code, err, ps) = write_in(&dir, &images_doc(&images));
    assert_eq!(code, 0, "{err}");
    let names: Vec<&str> = ps.iter().map(|p| p.0.as_str()).collect();
    // The same file used twice is one media part.
    assert_eq!(
        names.iter().filter(|n| n.starts_with("xl/media/")).count(),
        4,
        "{names:?}"
    );
    let ct = part(&ps, "[Content_Types].xml");
    for t in ["image/png", "image/gif", "image/jpeg", "drawing+xml"] {
        assert!(ct.contains(t), "{t} in {ct}");
    }
    assert!(part(&ps, "xl/worksheets/sheet1.xml").contains("<drawing r:id=\"rId1\"/>"));
    let d = part(&ps, "xl/drawings/drawing1.xml");
    // 100 pixels wide, scaled to 50 high; the natural size of the GIF; the height given scales the width.
    assert!(
        d.contains(&format!("cx=\"{}\" cy=\"{}\"", 100 * 9525, 50 * 9525)),
        "{d}"
    );
    assert!(
        d.contains(&format!("cx=\"{}\" cy=\"{}\"", 10 * 9525, 20 * 9525)),
        "{d}"
    );
    assert!(
        d.contains(&format!("cx=\"{}\" cy=\"{}\"", 60 * 9525, 60 * 9525)),
        "{d}"
    );
    // "to" covers B10 to F12 inclusive: the far corner is the cell after F12.
    assert!(d.contains("<xdr:twoCellAnchor"), "{d}");
    assert!(
        d.contains("<xdr:to><xdr:col>6</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>12</xdr:row>"),
        "{d}"
    );
    assert!(d.contains("descr=\"Logo &quot;one&quot;\""), "{d}");
    let rels = part(&ps, "xl/drawings/_rels/drawing1.xml.rels");
    assert_eq!(rels.matches("relationships/image").count(), 5, "{rels}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pictures_that_are_unsafe_or_unusable_are_refused() {
    let dir = tmp("pics-bad");
    std::fs::write(dir.join("a.png"), png(10, 10)).unwrap();
    std::fs::write(dir.join("x.bmp"), bmp(4, 4)).unwrap();
    std::fs::write(
        dir.join("x.svg"),
        "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>",
    )
    .unwrap();
    std::fs::write(dir.join("big.png"), png(20_000, 20_000)).unwrap();
    std::fs::write(dir.join("text.png"), "not a picture").unwrap();
    for (images, code, hint) in [
        (
            r#"[{"src":"https://example.com/a.png","at":"B2"}]"#,
            65,
            "not fetched from web addresses",
        ),
        (
            r#"[{"src":"file:///etc/passwd","at":"B2"}]"#,
            65,
            "not fetched",
        ),
        (r#"[{"src":"missing.png","at":"B2"}]"#, 66, "missing.png"),
        (r#"[{"src":"x.bmp","at":"B2"}]"#, 65, "PNG, JPEG or GIF"),
        (
            r#"[{"src":"x.svg","at":"B2"}]"#,
            65,
            "PNG, JPEG, GIF or BMP",
        ),
        (r#"[{"src":"text.png","at":"B2"}]"#, 65, "not a PNG"),
        (r#"[{"src":"big.png","at":"B2"}]"#, 65, "pixels"),
        (
            r#"[{"src":"data:image/png;base64,@@@","at":"B2"}]"#,
            65,
            "base64",
        ),
        (r#"[{"src":"data:image/png,abc","at":"B2"}]"#, 65, "base64"),
        (r#"[{"src":"a.png"}]"#, 65, "\"at\""),
        (r#"[{"src":"a.png","at":"B2:C3"}]"#, 65, "single cell"),
        (
            r#"[{"src":"a.png","at":"F5","to":"B2"}]"#,
            65,
            "below and to the right",
        ),
        (
            r#"[{"src":"a.png","at":"B2","to":"F5","width_px":10}]"#,
            65,
            "not both",
        ),
        (
            r#"[{"src":"a.png","at":"B2","width_px":0}]"#,
            65,
            "width_px",
        ),
        (
            r#"[{"src":"a.png","at":"B2","float":true}]"#,
            3,
            "image setting",
        ),
    ] {
        let (c, err, _) = write_in(&dir, &images_doc(images));
        assert_eq!(c, code, "{images}: {err}");
        assert!(err.contains(hint), "{images}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------------------------------- charts

fn chart_doc(chart: &str) -> String {
    format!(
        r##"{{"kind":"xlsx","sheets":[
        {{"name":"Data","charts":[{chart}],"rows":[
          ["Month","Sales","Cost"],
          ["Jan",{{"v":120.5,"fmt":"#,##0.0"}},80],
          ["Feb",150,90],
          ["Mar",90,70]]}},
        {{"name":"My Sheet","rows":[["x","y"],[1,2],[2,4],[3,9]]}}]}}"##
    )
}

#[test]
fn every_chart_type_is_written_with_its_data() {
    let dir = tmp("charts");
    let types = ["bar", "column", "line", "pie", "scatter", "area"];
    for ty in types {
        let series = if ty == "scatter" {
            r#"[{"name":"y","categories":"'My Sheet'!A2:A4","values":"'My Sheet'!B2:B4"}]"#
        } else {
            r#"[{"name":"Sales","categories":"Data!A2:A4","values":"Data!B2:B4"}]"#
        };
        let chart = format!(
            r#"{{"type":"{ty}","title":"T & <U>","at":"E2","to":"L16","series":{series}}}"#
        );
        let (code, err, ps) = write_in(&dir, &chart_doc(&chart));
        assert_eq!(code, 0, "{ty}: {err}");
        let c = part(&ps, "xl/charts/chart1.xml");
        let root = match ty {
            "bar" | "column" => "c:barChart",
            "line" => "c:lineChart",
            "pie" => "c:pieChart",
            "scatter" => "c:scatterChart",
            _ => "c:areaChart",
        };
        assert!(
            c.contains(&format!("<{root}>")) || c.contains(&format!("<{root} ")),
            "{ty}: {c}"
        );
        assert!(c.contains("T &amp; &lt;U&gt;"), "{ty}: {c}");
        assert!(c.contains("<c:ptCount val=\"3\"/>"), "{ty}: {c}");
        let ct = part(&ps, "[Content_Types].xml");
        assert!(
            ct.contains("/xl/charts/chart1.xml") && ct.contains("drawingml.chart+xml"),
            "{ty}"
        );
        let d = part(&ps, "xl/drawings/drawing1.xml");
        assert!(
            d.contains("<c:chart ") && d.contains("r:id=\"rId1\""),
            "{ty}: {d}"
        );
        let rels = part(&ps, "xl/drawings/_rels/drawing1.xml.rels");
        assert!(rels.contains("../charts/chart1.xml"), "{rels}");
        if ty == "bar" {
            assert!(c.contains("<c:barDir val=\"bar\"/>"), "{c}");
        }
        if ty == "column" {
            assert!(c.contains("<c:barDir val=\"col\"/>"), "{c}");
        }
        // Read back: the data of the chart is in the reader's output.
        let out = dir.join("out.xlsx");
        let o = exe().arg(&out).output().unwrap();
        let md = String::from_utf8_lossy(&o.stdout).into_owned();
        // The chart caption line: `**Chart (<type>): <title>**`.
        assert!(
            md.contains("**Chart (") && md.contains("): T & \\<U\\>**"),
            "{ty}: {md}"
        );
        if ty == "scatter" {
            assert!(md.contains("| 3 | 9 |"), "{ty}: {md}");
        } else {
            assert!(
                md.contains("| Jan | 120.5 |") || md.contains("| Jan | 120.5"),
                "{ty}: {md}"
            );
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn chart_options_are_written() {
    let dir = tmp("chart-opts");
    let chart = r#"{"type":"column","title":"Sales","at":"E2","width_px":600,"height_px":300,"legend":"bottom","stacked":"percent","x_title":"Month","y_title":"Amount",
        "series":[{"name":"Data!B1","categories":"Data!A2:A4","values":"Data!B2:B4","color":"C00000"},{"name":"Cost","categories":"Data!A2:A4","values":"Data!C2:C4"}]}"#;
    let (code, err, ps) = write_in(&dir, &chart_doc(chart));
    assert_eq!(code, 0, "{err}");
    let c = part(&ps, "xl/charts/chart1.xml");
    assert!(c.contains("<c:legendPos val=\"b\"/>"), "{c}");
    assert!(
        c.contains("<c:grouping val=\"percentStacked\"/>")
            && c.contains("<c:overlap val=\"100\"/>"),
        "{c}"
    );
    assert!(c.contains("C00000"), "{c}");
    assert!(
        c.contains(">Month</a:t>") && c.contains(">Amount</a:t>"),
        "{c}"
    );
    // A name that is a cell follows it, and caches its text.
    assert!(
        c.contains("<c:f>'Data'!$B$1</c:f>") && c.contains("<c:v>Sales</c:v>"),
        "{c}"
    );
    // Absolute, quoted references; the cached values and their number format.
    assert!(c.contains("<c:f>'Data'!$B$2:$B$4</c:f>"), "{c}");
    assert!(c.contains("<c:formatCode>#,##0.0</c:formatCode>"), "{c}");
    assert!(c.contains("<c:v>120.5</c:v>"), "{c}");
    // oneCellAnchor with the given size.
    let d = part(&ps, "xl/drawings/drawing1.xml");
    assert!(
        d.contains(&format!("cx=\"{}\" cy=\"{}\"", 600 * 9525, 300 * 9525)),
        "{d}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn charts_with_bad_ranges_or_settings_are_refused() {
    let series = |v: &str| format!(r#""series":[{{"values":"{v}"}}]"#);
    for (chart, code, hint) in [
        (format!(r#"{{"type":"column","at":"E2",{}}}"#, series("Nope!B2:B4")), 65, "\"Nope\""),
        (format!(r#"{{"type":"column","at":"E2",{}}}"#, series("[1]Data!B2:B4")), 65, "another workbook"),
        (format!(r#"{{"type":"column","at":"E2",{}}}"#, series("Data!B2:C4")), 65, "one row or one column"),
        (format!(r#"{{"type":"column","at":"E2",{}}}"#, series("Data!B2")), 0, ""),
        (format!(r#"{{"type":"column","at":"E2",{}}}"#, series("INDIRECT(1)")), 65, "not a range"),
        (r#"{"type":"column","at":"E2","series":[{"categories":"Data!A2:A3","values":"Data!B2:B4"}]}"#.into(), 65, "same number of cells"),
        (r#"{"type":"column","at":"E2","series":[]}"#.into(), 65, "series"),
        (r#"{"type":"column","at":"E2"}"#.into(), 65, "series"),
        (r#"{"type":"pie","at":"E2","series":[{"values":"Data!B2:B4"},{"values":"Data!C2:C4"}]}"#.into(), 65, "one series"),
        (r#"{"type":"scatter","at":"E2","stacked":true,"series":[{"values":"Data!B2:B4"}]}"#.into(), 65, "stacked"),
        (r#"{"type":"radar","at":"E2","series":[{"values":"Data!B2:B4"}]}"#.into(), 3, "chart type"),
        (r#"{"type":"column","series":[{"values":"Data!B2:B4"}]}"#.into(), 65, "\"at\""),
        (r#"{"type":"column","at":"E2","legend":"middle","series":[{"values":"Data!B2:B4"}]}"#.into(), 65, "legend"),
        (r#"{"type":"column","at":"E2","trendline":true,"series":[{"values":"Data!B2:B4"}]}"#.into(), 3, "chart setting"),
        (r#"{"type":"column","at":"E2","series":[{"values":"Data!B2:B4","marker":"x"}]}"#.into(), 3, "series setting"),
    ] {
        let (c, err) = xlsx_exit(&chart_doc(&chart));
        assert_eq!(c, code, "{chart}: {err}");
        assert!(err.contains(hint), "{chart}: {err}");
    }
}

#[test]
fn huge_or_many_charts_are_refused_before_anything_is_allocated() {
    let t = std::time::Instant::now();
    // A whole column of the sheet, and a block.
    for r in ["Data!A1:A1048576", "Data!A1:XFD1048576", "Data!A1:A200000"] {
        let chart = format!(r#"{{"type":"line","at":"E2","series":[{{"values":"{r}"}}]}}"#);
        let (code, err) = xlsx_exit(&chart_doc(&chart));
        assert_eq!(code, 65, "{r}: {err}");
    }
    // Many charts on one sheet.
    let one = r#"{"type":"line","at":"E2","series":[{"values":"Data!B2:B4"}]}"#;
    let many = vec![one; 1001].join(",");
    let (code, err) = xlsx_exit(&chart_doc(&many));
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("at most"), "{err}");
    // Each series within its own limit, together over the workbook's.
    let big = r#"{"type":"line","at":"E2","series":[{"values":"Data!A1:A100000"}]}"#;
    let many = [big; 11].join(",");
    let (code, err) = xlsx_exit(&chart_doc(&many));
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("in all"), "{err}");
    assert!(t.elapsed().as_secs() < 20);
    // An ordinary chart still works.
    let (code, err) = xlsx_exit(&chart_doc(one));
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_chart_may_read_a_sheet_that_comes_later() {
    let dir = tmp("chart-later");
    let chart = r#"{"type":"line","at":"E2","series":[{"categories":"'My Sheet'!A2:A4","values":"'My Sheet'!B2:B4"}]}"#;
    let (code, err, ps) = write_in(&dir, &chart_doc(chart));
    assert_eq!(code, 0, "{err}");
    let c = part(&ps, "xl/charts/chart1.xml");
    assert!(
        c.contains("'My Sheet'!$B$2:$B$4") && c.contains("<c:v>9</c:v>"),
        "{c}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn dates_and_formula_results_are_cached_in_charts() {
    let dir = tmp("chart-dates");
    let json = r#"{"kind":"xlsx","sheets":[{"name":"D","charts":[{"type":"line","at":"D2","series":[{"categories":"D!A2:A3","values":"D!B2:B3"}]}],
        "rows":[["Day","N"],
          [{"v":"2026-03-01","t":"date","fmt":"dd/mm/yyyy"},{"f":"SUM(1,2)","v":3}],
          [{"v":"2026-03-02","t":"date","fmt":"dd/mm/yyyy"},{"f":"SUM(2,2)","v":4}]]}]}"#;
    let (code, err, ps) = write_in(&dir, json);
    assert_eq!(code, 0, "{err}");
    let c = part(&ps, "xl/charts/chart1.xml");
    // The date as its serial number with its format; the formula as its stored result.
    assert!(
        c.contains("<c:v>46082</c:v>") && c.contains("dd/mm/yyyy"),
        "{c}"
    );
    assert!(
        c.contains("<c:v>3</c:v>") && c.contains("<c:v>4</c:v>"),
        "{c}"
    );
    let md = String::from_utf8_lossy(&exe().arg(dir.join("out.xlsx")).output().unwrap().stdout)
        .into_owned();
    assert!(md.contains("01/03/2026"), "{md}");
    std::fs::remove_dir_all(&dir).unwrap();
}
