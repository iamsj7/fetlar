//! CSV/TSV and HTML input, from synthetic bytes only.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::{read_bytes, DocKind, Document, Error, Kind, Options, RenderOptions};

fn md(data: &[u8]) -> String {
    doc(data).to_markdown(&RenderOptions::default())
}

fn doc(data: &[u8]) -> Document {
    read_bytes(data.to_vec(), &Options::default()).unwrap()
}

fn rows(d: &Document) -> Vec<Vec<String>> {
    d.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .find(|b| b.kind == Kind::Table)
        .and_then(|b| b.rows.clone())
        .unwrap_or_default()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

// --- CSV and TSV ---

#[test]
fn comma_semicolon_tab_and_pipe() {
    for (text, kind) in [
        ("a,b,c\n1,2,3\n4,5,6\n", DocKind::Csv),
        ("a;b;c\n1;2;3\n4;5;6\n", DocKind::Csv),
        ("a\tb\tc\n1\t2\t3\n4\t5\t6\n", DocKind::Tsv),
        ("a|b|c\n1|2|3\n4|5|6\n", DocKind::Csv),
    ] {
        let d = doc(text.as_bytes());
        assert_eq!(d.kind, kind, "{text:?}");
        assert_eq!(
            rows(&d),
            vec![
                s(&["a", "b", "c"]),
                s(&["1", "2", "3"]),
                s(&["4", "5", "6"])
            ]
        );
    }
}

#[test]
fn numeric_columns_are_right_aligned() {
    let m = md(b"name,qty,price\napple,3,1.50\npear,12,20\n");
    assert!(m.contains("| name | qty | price |"), "{m}");
    assert!(m.contains("|---|---:|---:|"), "{m}");
}

#[test]
fn quotes_newlines_and_escaped_quotes_in_fields() {
    let d = doc(b"id,note\n1,\"line one\nline two\"\n2,\"say \"\"hi\"\", ok\"\n");
    let r = rows(&d);
    assert_eq!(r[1][1], "line one\nline two");
    assert_eq!(r[2][1], "say \"hi\", ok");
    let m = d.to_markdown(&RenderOptions::default());
    assert!(m.contains("line one<br>line two"), "{m}");
}

#[test]
fn ragged_rows_are_padded() {
    let data = b"a,b,c\n1,2,3\n4,5,6\n7,8\n9,1,2\n3,4,5,6\n".to_vec();
    let d = fetlar::read_bytes_as(data, fetlar::InputFormat::Csv, &Options::default()).unwrap();
    let r = rows(&d);
    assert!(r.iter().all(|row| row.len() == 4), "{r:?}");
    assert_eq!(r[3], s(&["7", "8", "", ""]));
}

#[test]
fn utf8_bom_is_removed() {
    let r = rows(&doc(b"\xEF\xBB\xBFa,b\n1,2\n"));
    assert_eq!(r[0], s(&["a", "b"]));
}

#[test]
fn utf16_with_bom_both_byte_orders() {
    let text = "اسم,قيمة\nأحمد,5\n";
    let le: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let be: Vec<u8> = [0xFE, 0xFF]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    for data in [le, be] {
        let r = rows(&doc(&data));
        assert_eq!(r, vec![s(&["اسم", "قيمة"]), s(&["أحمد", "5"])]);
    }
}

#[test]
fn windows_1256_arabic_bytes() {
    // "اسم;قيمة\nمحمد;5" in Windows-1256.
    let mut data = vec![0xC7, 0xD3, 0xE3, b';', 0xDE, 0xED, 0xE3, 0xC9, b'\n'];
    data.extend([0xE3, 0xCD, 0xE3, 0xCF, b';', b'5', b'\n']);
    data.extend([0xC7, 0xE1, 0xDF, 0xE6, 0xED, 0xCA, b';', b'7', b'\n']);
    let d = doc(&data);
    let r = rows(&d);
    assert_eq!(r[0], s(&["اسم", "قيمة"]));
    assert_eq!(r[1], s(&["محمد", "5"]));
    // An Arabic table is marked right to left, so markdown writes it as HTML with a direction.
    assert!(d.pages[0].blocks[0].rtl);
    assert!(d
        .to_markdown(&RenderOptions::default())
        .contains("dir=\"rtl\""));
}

#[test]
fn windows_1252_fallback() {
    let r = rows(&doc(b"nom,ville\nRen\xE9,Montr\xE9al\nZo\xEB,Li\xE8ge\n"));
    assert_eq!(r[1], s(&["René", "Montréal"]));
}

#[test]
fn prose_and_binary_are_not_tables() {
    assert!(read_bytes(
        b"Hello, world.\nOne sentence, with a comma, here.\nAnother.".to_vec(),
        &Options::default()
    )
    .is_err());
    assert!(read_bytes(vec![0, 1, 2, 3, 0, 0, 9, 200, 7], &Options::default()).is_err());
    assert!(read_bytes(Vec::new(), &Options::default()).is_err());
}

#[test]
fn empty_csv_file_by_extension() {
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("fetlar-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(dir.clone());
    let p = dir.join("empty.csv");
    std::fs::write(&p, b"").unwrap();
    let d = fetlar::read_path(&p, &Options::default()).unwrap();
    assert_eq!(d.kind, DocKind::Csv);
    assert_eq!(d.to_markdown(&RenderOptions::default()), "");
    // A one-column file only reads by extension.
    let one = dir.join("one.csv");
    std::fs::write(&one, b"name\nann\nbob\n").unwrap();
    let d = fetlar::read_path(&one, &Options::default()).unwrap();
    assert_eq!(rows(&d), vec![s(&["name"]), s(&["ann"]), s(&["bob"])]);
    let t = dir.join("data.tsv");
    std::fs::write(&t, b"a,b\tc\n1\t2\n").unwrap();
    assert_eq!(
        rows(&fetlar::read_path(&t, &Options::default()).unwrap()),
        vec![s(&["a,b", "c"]), s(&["1", "2"])]
    );
}

#[test]
fn cell_limit_cuts_off_with_a_warning() {
    let mut o = Options::default();
    o.limits.max_cells = 10;
    let text: String = (0..100).map(|i| format!("{i},{i}\n")).collect();
    let d = read_bytes(text.into_bytes(), &o).unwrap();
    assert!(rows(&d).len() <= 6);
    assert!(!d.warnings.is_empty());
}

#[test]
fn office_files_are_still_told_by_content() {
    // A zip is never taken for text, even with a text-looking name.
    assert!(matches!(
        read_bytes(b"PK\x03\x04,,,\n,,,\n".to_vec(), &Options::default()),
        Err(Error::Invalid(_))
    ));
}

// --- HTML ---

#[test]
fn headings_paragraphs_links_and_entities() {
    let m = md(b"<!doctype html><html><head><title> My  page </title><style>p{color:red}</style></head>\
<body><h1>Title &amp; more</h1><p>Some <b>bold</b>, <i>italic</i> and <code>code</code>\n text with a \
<a href=\"https://example.com/a b\">link</a> &lt;tag&gt; &eacute;.</p><h3>Sub</h3></body></html>");
    assert!(m.contains("# Title & more"), "{m}");
    assert!(m.contains("### Sub"), "{m}");
    assert!(
        m.contains("Some bold, italic and code text with a [link](https://example.com/a%20b)"),
        "{m}"
    );
    assert!(m.contains("\\<tag\\> é."), "{m}");
    assert!(!m.contains("color"), "{m}");
    assert_eq!(
        doc(b"<html><title>T</title><p>x").pages[0].title.as_deref(),
        Some("T")
    );
}

#[test]
fn script_style_and_nav_are_dropped() {
    let m = md(b"<html><body><nav><a href=\"/\">Home</a></nav><script>if (a<b) {document.write('<p>x</p>')}</script>\
<noscript>enable js</noscript><div hidden>secret</div><p style=\"display: none\">gone</p><p>kept</p></body></html>");
    assert_eq!(m, "kept");
}

#[test]
fn lists_nested_with_start() {
    let m = md(
        b"<html><body><ul><li>one<ul><li>inner a</li><li>inner b</li></ul></li><li>two</li></ul>\
<ol start=\"3\"><li>third<li>fourth</ol></body></html>",
    );
    assert_eq!(
        m,
        "- one\n  - inner a\n  - inner b\n- two\n3. third\n4. fourth"
    );
}

#[test]
fn br_and_pre() {
    let d = doc(b"<html><p>line one<br>line two</p><pre>\n  indented\nsecond</pre>");
    let texts: Vec<&str> = d.pages[0].blocks.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(texts, ["line one\nline two", "  indented\nsecond"]);
}

#[test]
fn table_with_colspan_and_rowspan() {
    let d = doc(b"<html><body><table><thead><tr><th>A</th><th colspan=2>BC</th></tr></thead>\
<tbody><tr><td rowspan=2>x</td><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></tbody></table></body></html>");
    assert_eq!(
        rows(&d),
        vec![s(&["A", "BC", ""]), s(&["x", "1", "2"]), s(&["", "3", "4"])]
    );
    let b = &d.pages[0].blocks[0];
    assert_eq!(b.header_rows, 1);
}

#[test]
fn tag_soup_tables_and_stray_text() {
    let d = doc(b"<table><tr><td>a<td>b<tr><td>c<td>d</table> after");
    assert_eq!(rows(&d), vec![s(&["a", "b"]), s(&["c", "d"])]);
    assert_eq!(
        d.pages[0].blocks.last().map(|b| b.text.as_str()),
        Some("after")
    );
}

#[test]
fn rtl_paragraph_by_dir_and_lang() {
    let d = doc("<html lang=\"en\"><body><p dir=\"rtl\">hello</p><p lang=\"ar\">hello</p><p>مرحبا بالعالم</p><p dir=\"ltr\">مرحبا</p></body></html>".as_bytes());
    let rtl: Vec<bool> = d.pages[0].blocks.iter().map(|b| b.rtl).collect();
    assert_eq!(rtl, [true, true, true, false]);
}

#[test]
fn html_in_windows_1256_with_meta_charset() {
    let mut data = b"<html><head><meta charset=\"windows-1256\"></head><body><p>".to_vec();
    data.extend([0xE3, 0xD1, 0xCD, 0xC8, 0xC7]);
    data.extend(b"</p></body></html>");
    assert_eq!(md(&data), "مرحبا");
}

#[test]
fn garbage_and_deep_nesting_never_panic() {
    let deep = "<div>".repeat(100_000) + "text" + &"</div>".repeat(100_000);
    assert_eq!(md(format!("<html>{deep}").as_bytes()), "text");
    let deep_tables = "<table><tr><td>".repeat(5_000);
    let _ = md(format!("<html>{deep_tables}x").as_bytes());
    let _ = md(b"<html><<<>>>&&&;<a href=<p>\x00</table></td></li></ul>");
}

// --- Memory caps count padding ---

fn padded_cells(d: &Document) -> usize {
    d.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter_map(|b| b.rows.as_ref())
        .map(|r| r.iter().map(Vec::len).sum::<usize>())
        .sum()
}

#[test]
fn csv_padding_counts_against_the_cell_limit() {
    let mut o = Options::default();
    o.limits.max_cells = 100_000;
    let mut text = vec!["a"; 16_384].join(",");
    text.push('\n');
    text.push_str(&"b\n".repeat(100_000));
    let d = fetlar::read_bytes_as(text.into_bytes(), fetlar::InputFormat::Csv, &o).unwrap();
    assert!(padded_cells(&d) <= 100_000 + 16_384, "{}", padded_cells(&d));
    assert!(!d.warnings.is_empty());
}

#[test]
fn html_colspan_and_rowspan_padding_count_against_the_cell_limit() {
    let mut o = Options::default();
    o.limits.max_cells = 50_000;
    let html = format!(
        "<table>{}</table>",
        "<tr><td colspan=1000 rowspan=1000>x</td></tr>".repeat(20_000)
    );
    let d = read_bytes(html.into_bytes(), &o).unwrap();
    assert!(padded_cells(&d) <= 50_000 + 1000, "{}", padded_cells(&d));
    assert!(!d.warnings.is_empty());
}

#[test]
fn csv_wide_last_row_is_cut_not_padded_into_every_row() {
    let mut o = Options::default();
    o.limits.max_cells = 100_000;
    let mut text = "a\n".repeat(1000);
    text.push_str(&vec!["a"; 16_384].join(","));
    let d = fetlar::read_bytes_as(text.into_bytes(), fetlar::InputFormat::Csv, &o).unwrap();
    assert!(padded_cells(&d) <= 100_000, "{}", padded_cells(&d));
    assert!(!d.warnings.is_empty());
}

#[test]
fn unclosed_cell_in_a_hidden_region_does_not_swallow_the_page() {
    let m = md(b"<html><body><div hidden><table><tr><td>secret</div><p>kept</p><p>also kept</p></body></html>");
    assert_eq!(m, "kept\n\nalso kept");
}

#[test]
fn prose_with_consistent_commas_is_not_a_table() {
    let prose = b"Dear Sir, thank you for your letter of last week.\n\
We will reply, as soon as we can manage it.\n\
Yours, the whole team at the office here.\n\
Regards, and best wishes for the new year.\n";
    assert!(read_bytes(prose.to_vec(), &Options::default()).is_err());
    // Two plain rows are not enough without an extension or a byte order mark.
    assert!(read_bytes(b"a,b\n1,2\n".to_vec(), &Options::default()).is_err());
    assert!(read_bytes(b"a,b\n1,2\n3,4\n".to_vec(), &Options::default()).is_ok());
    assert!(read_bytes(b"\xEF\xBB\xBFa,b\n1,2\n".to_vec(), &Options::default()).is_ok());
}

#[test]
fn zip_behind_junk_is_tried_as_office_before_a_text_hint() {
    let zip = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/xlsx-features.xlsx"
    ))
    .unwrap();
    let mut data = b"junk,junk\n".to_vec();
    data.extend(zip);
    let d = fetlar::read_bytes_as(data, fetlar::InputFormat::Csv, &Options::default()).unwrap();
    assert_eq!(d.kind, DocKind::Xlsx);
}
