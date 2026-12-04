//! Hostile files: each must finish quickly with a result or an error, never hang, panic or exhaust memory.
// Test and example code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::{read_bytes, Options};
use std::io::Write;
use std::time::{Duration, Instant};
use zip::write::SimpleFileOptions;

const CT: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#;
const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn rel(id: &str, typ: &str, target: &str) -> String {
    format!(
        r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}"/>"#
    )
}

fn rels(items: &[String]) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
        items.concat()
    )
}

fn package(parts: &[(&str, String)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(CT.as_bytes()).unwrap();
        for (name, body) in parts {
            z.start_file(*name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

fn workbook(sheet: String) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="S" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}

fn quick(data: Vec<u8>) -> Result<fetlar::Document, fetlar::Error> {
    let t0 = Instant::now();
    let out = read_bytes(data, &Options::default());
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "took {:?}",
        t0.elapsed()
    );
    out
}

#[test]
fn far_apart_row_numbers() {
    // Two cells a trillion rows apart must not walk every row in between.
    let sheet = format!(
        r#"<worksheet xmlns="{S}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>top</t></is></c></row><row r="999999999999"><c r="A999999999999" t="inlineStr"><is><t>bottom</t></is></c></row></sheetData></worksheet>"#
    );
    let doc = quick(workbook(sheet)).unwrap();
    let md = doc.to_markdown(&Default::default());
    assert!(md.contains("top") && md.contains("bottom"), "{md}");
}

#[test]
fn absurd_hidden_column_ranges() {
    let sheet = format!(
        r#"<worksheet xmlns="{S}"><cols><col min="-9223372036854775807" max="9223372036854775807" hidden="1"/><col min="5" max="1" hidden="1"/></cols><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c></row></sheetData></worksheet>"#
    );
    let _ = quick(workbook(sheet));
}

#[test]
fn deeply_nested_groups_without_transforms() {
    let n = 50_000;
    let tree = format!("{}<p:sp/>{}", "<p:grpSp>".repeat(n), "</p:grpSp>".repeat(n));
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(r#"<p:sld xmlns:p="{P}"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#),
        ),
    ]);
    let _ = quick(data);
}

#[test]
fn huge_list_start_in_roman_numerals() {
    let numbering = format!(
        r#"<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="9223372036854775807"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}"><w:body><w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>item</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>next</w:t></w:r></w:p></w:body></w:document>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[rel("r1", "numbering", "numbering.xml")]),
        ),
        ("word/numbering.xml", numbering),
    ]);
    let md = quick(data).unwrap().to_markdown(&Default::default());
    assert!(md.contains("item") && md.len() < 200, "{md}");
}

#[test]
fn many_unclosed_script_tags_in_html_chunk() {
    let html = "<script>".repeat(200_000);
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body><w:altChunk r:id="r1"/></w:body></w:document>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[rel("r1", "aFChunk", "chunk.html")]),
        ),
        ("word/chunk.html", html),
    ]);
    let _ = quick(data);
}

#[test]
fn truncated_zip_with_oversized_stored_entry() {
    // A local header claiming more stored bytes than the file has, and no central directory.
    let mut data = b"PK\x03\x04".to_vec();
    data.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // version, flags, method 0, time, date, crc
    data.extend_from_slice(&0xFFFF_FF00u32.to_le_bytes()); // compressed size
    data.extend_from_slice(&0xFFFF_FF00u32.to_le_bytes()); // uncompressed size
    data.extend_from_slice(&5u16.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(b"a.xml<x/>");
    assert!(quick(data).is_err());
}

// ---- design behaviour ----

fn sheet_rows(rows: &str) -> Vec<u8> {
    workbook(format!(
        r#"<worksheet xmlns="{S}"><sheetData>{rows}</sheetData></worksheet>"#
    ))
}

fn istr(r: &str, t: &str) -> String {
    format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#)
}

#[test]
fn header_row_rejoins_its_data_across_a_blank_row() {
    let rows = format!(
        r#"<row r="1">{}{}</row><row r="3">{}<c r="B3"><v>1</v></c></row><row r="4">{}<c r="B4"><v>2</v></c></row>"#,
        istr("A1", "Name"),
        istr("B1", "Value"),
        istr("A3", "a"),
        istr("A4", "b")
    );
    let md = quick(sheet_rows(&rows))
        .unwrap()
        .to_markdown(&Default::default());
    assert!(
        md.contains("| Name | Value |\n|---|---|\n| a | 1 |\n| b | 2 |"),
        "{md}"
    );
}

#[test]
fn a_row_with_numbers_is_not_taken_for_a_header() {
    let rows = format!(
        r#"<row r="1">{}<c r="B1"><v>99</v></c></row><row r="3">{}<c r="B3"><v>1</v></c></row><row r="4">{}<c r="B4"><v>2</v></c></row>"#,
        istr("A1", "Total"),
        istr("A3", "a"),
        istr("A4", "b")
    );
    let md = quick(sheet_rows(&rows))
        .unwrap()
        .to_markdown(&Default::default());
    assert!(!md.contains("| Total | 99 |\n|---|---|\n| a |"), "{md}");
}

#[test]
fn cells_over_the_limit_are_cut_off_with_a_note() {
    let rows: String = (1..=5)
        .map(|i| {
            format!(
                r#"<row r="{i}">{}</row>"#,
                istr(&format!("A{i}"), &format!("v{i}"))
            )
        })
        .collect();
    let mut opts = Options::default();
    opts.limits.max_cells = 3;
    let doc = read_bytes(sheet_rows(&rows), &opts).unwrap();
    let md = doc.to_markdown(&Default::default());
    assert!(md.contains("v3") && !md.contains("v4"), "{md}");
    assert!(md.contains("more than 3 non-empty cells"), "{md}");
    assert_eq!(doc.warnings.len(), 1);
}

fn deck(slide_body: &str, notes: Option<&str>) -> Vec<u8> {
    deck_with(slide_body, notes, "")
}

/// A one-slide deck; `sld_attrs` go on the slide element (e.g. ` show="0"`).
fn deck_with(slide_body: &str, notes: Option<&str>, sld_attrs: &str) -> Vec<u8> {
    let mut parts = vec![
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld{sld_attrs} xmlns:p="{P}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><p:cSld><p:spTree><p:sp><p:txBody>{slide_body}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ];
    if let Some(n) = notes {
        parts.push((
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&[rel("n1", "notesSlide", "../notesSlides/notesSlide1.xml")]),
        ));
        parts.push(("ppt/notesSlides/notesSlide1.xml", format!(r#"<p:notes xmlns:p="{P}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{n}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#)));
    }
    package(&parts)
}

#[test]
fn slide_equations_are_read_and_spaced() {
    let body = r#"<a:p><a:r><a:t>Map </a:t></a:r><a14:m><m:oMath><m:r><m:t>u</m:t></m:r></m:oMath></a14:m><a:r><a:t>to x</a:t></a:r></a:p>"#;
    let md = quick(deck(body, None))
        .unwrap()
        .to_markdown(&Default::default());
    assert!(md.contains("Map u to x"), "{md}");
}

#[test]
fn speaker_notes_can_be_left_out() {
    let body = r#"<a:p><a:r><a:t>Slide text</a:t></a:r></a:p>"#;
    let with = quick(deck(body, Some("Speaker words")))
        .unwrap()
        .to_markdown(&Default::default());
    assert!(with.contains("> Speaker words"), "{with}");
    let opts = Options {
        notes: false,
        ..Options::default()
    };
    let without = read_bytes(deck(body, Some("Speaker words")), &opts)
        .unwrap()
        .to_markdown(&Default::default());
    assert!(
        !without.contains("Speaker words") && without.contains("Slide text"),
        "{without}"
    );
}

// ---- time budget ----

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn spent_deadline_is_a_timeout_error() {
    for name in [
        "docx-features.docx",
        "xlsx-features.xlsx",
        "pptx-features.pptx",
    ] {
        let opts = Options {
            deadline: Some(Instant::now()),
            ..Options::default()
        };
        match read_bytes(fixture(name), &opts) {
            Err(fetlar::Error::Timeout(m)) => assert!(m.contains("time limit"), "{m}"),
            other => panic!("{name}: expected a timeout, got {other:?}"),
        }
    }
}

#[test]
fn large_sheet_stops_soon_after_its_deadline() {
    // 400,000 cells take far longer than 1 ms to read; the read must stop with a timeout, quickly.
    let mut rows = String::new();
    for r in 1..=20_000 {
        rows.push_str(&format!(r#"<row r="{r}">"#));
        for c in [
            "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
            "R", "S", "T",
        ] {
            rows.push_str(&format!(r#"<c r="{c}{r}"><v>{r}</v></c>"#));
        }
        rows.push_str("</row>");
    }
    let data = sheet_rows(&rows);
    let opts = Options {
        deadline: Some(Instant::now() + Duration::from_millis(1)),
        ..Options::default()
    };
    let t0 = Instant::now();
    let res = read_bytes(data, &opts);
    assert!(matches!(res, Err(fetlar::Error::Timeout(_))), "{res:?}");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "took {:?}",
        t0.elapsed()
    );
}

#[test]
fn distant_deadline_changes_nothing() {
    for name in [
        "docx-features.docx",
        "xlsx-features.xlsx",
        "pptx-features.pptx",
    ] {
        let plain = read_bytes(fixture(name), &Options::default()).unwrap();
        let opts = Options {
            deadline: Some(Instant::now() + Duration::from_secs(3600)),
            ..Options::default()
        };
        let timed = read_bytes(fixture(name), &opts).unwrap();
        assert_eq!(plain.to_json(false), timed.to_json(false), "{name}");
    }
}

// ---- sheets read at once ----

/// A workbook with these sheets (sheet XML bodies), named S1, S2, ...
fn workbook_of(sheets: &[String]) -> Vec<u8> {
    let names: String = (1..=sheets.len())
        .map(|i| format!(r#"<sheet name="S{i}" r:id="r{i}"/>"#))
        .collect();
    let wb_rels: Vec<String> = (1..=sheets.len())
        .map(|i| {
            rel(
                &format!("r{i}"),
                "worksheet",
                &format!("worksheets/sheet{i}.xml"),
            )
        })
        .collect();
    let mut parts = vec![
        (
            "_rels/.rels".to_string(),
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml".to_string(),
            format!(r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{names}</sheets></workbook>"#),
        ),
        ("xl/_rels/workbook.xml.rels".to_string(), rels(&wb_rels)),
    ];
    for (i, body) in sheets.iter().enumerate() {
        parts.push((format!("xl/worksheets/sheet{}.xml", i + 1), body.clone()));
    }
    let parts: Vec<(&str, String)> = parts.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    package(&parts)
}

/// A sheet of `rows` rows by 8 columns of numbers and text.
fn big_sheet(rows: usize, seed: usize) -> String {
    let mut s = format!(r#"<worksheet xmlns="{S}"><sheetData>"#);
    for r in 1..=rows {
        s.push_str(&format!(r#"<row r="{r}">"#));
        for (j, col) in ["A", "B", "C", "D", "E", "F", "G", "H"].iter().enumerate() {
            if (r + j + seed).is_multiple_of(7) {
                continue; // some blank cells
            }
            if j % 3 == 0 {
                s.push_str(&istr(&format!("{col}{r}"), &format!("t{seed}-{r}-{j}")));
            } else {
                s.push_str(&format!(
                    r#"<c r="{col}{r}"><v>{}.5</v></c>"#,
                    r * 31 + j + seed
                ));
            }
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData></worksheet>");
    s
}

fn read_both(data: &[u8], max_cells: u64) -> (String, String) {
    let run = |parallel: bool| {
        let mut opts = Options {
            parallel,
            ..Options::default()
        };
        opts.limits.max_cells = max_cells;
        match read_bytes(data.to_vec(), &opts) {
            Ok(doc) => format!("{:?}\n{}", doc.warnings, doc.to_json(false)),
            Err(e) => format!("error: {e}"),
        }
    };
    (run(true), run(false))
}

#[test]
fn sheets_read_at_once_give_the_same_result_at_any_cell_limit() {
    // Big enough (several MB of sheet XML) to be read a sheet per thread; uneven sheet sizes, one empty.
    let rows = [3000, 200, 4000, 1, 2500, 0, 3500, 900, 3000, 50, 2000, 3000];
    let sheets: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(i, &n)| big_sheet(n, i))
        .collect();
    // Far more sheet XML than the library needs to read sheets at once (256 KB).
    assert!(sheets.iter().map(String::len).sum::<usize>() > 6 << 20);
    let data = workbook_of(&sheets);
    let total = read_bytes(data.clone(), &Options::default())
        .unwrap()
        .pages
        .iter()
        .flat_map(|p| &p.blocks)
        .flat_map(|b| b.rows.iter().flatten().flatten())
        .count() as u64;
    for max in [2_000_000, total, total - 1, total / 2, 30_000, 12_345, 1, 0] {
        let (at_once, in_order) = read_both(&data, max);
        assert_eq!(at_once, in_order, "max_cells {max}");
    }
}

#[test]
fn sheets_read_at_once_report_the_first_error_in_order() {
    let mut sheets: Vec<String> = (0..8).map(|i| big_sheet(4000, i)).collect();
    sheets[5] = format!(
        r#"<worksheet xmlns="{S}"><sheetData><row r="1"><c r="A1"><v>1</v></c></sheetData></worksheet>"#
    );
    sheets[2] = format!(r#"<worksheet xmlns="{S}"><sheetData><row></sheetData>"#);
    let data = workbook_of(&sheets);
    for max in [2_000_000, 10_000] {
        let (at_once, in_order) = read_both(&data, max);
        assert!(in_order.starts_with("error:"), "{in_order}");
        assert_eq!(at_once, in_order, "max_cells {max}");
    }
}

/// A workbook whose `n` sheets all point at one part.
fn sheets_on_one_part(n: usize, body: String) -> Vec<u8> {
    let names: String = (1..=n)
        .map(|i| format!(r#"<sheet name="S{i}" r:id="r1"/>"#))
        .collect();
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{names}</sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        ("xl/worksheets/sheet1.xml", body),
    ])
}

#[test]
fn many_sheets_on_one_large_part_are_read_one_after_another() {
    // 64 sheets on one 3 MB part: never expanded by several threads at once; same result as in order.
    let data = sheets_on_one_part(64, big_sheet(4000, 1));
    for max in [2_000_000, 100_000] {
        // Timed against the in-order read of the same workbook on the same machine, not a wall-clock limit:
        // expanding the one part in several threads at once would cost far more than reading it in order.
        let time = |parallel: bool| {
            let t0 = Instant::now();
            let mut opts = Options {
                parallel,
                ..Options::default()
            };
            opts.limits.max_cells = max;
            let r = read_bytes(data.clone(), &opts).map(|d| d.to_json(false));
            (r, t0.elapsed())
        };
        let (in_order, t_order) = time(false);
        let (at_once, t_once) = time(true);
        assert!(
            t_once <= t_order * 3 + Duration::from_secs(2),
            "at once {t_once:?}, in order {t_order:?}"
        );
        assert!(at_once.is_ok(), "{at_once:?}");
        assert_eq!(
            at_once.map_err(|e| e.to_string()),
            in_order.map_err(|e| e.to_string()),
            "max_cells {max}"
        );
    }
}

#[test]
fn sheets_over_the_expanded_size_limit_are_refused_either_way() {
    // About 6 MB of sheet XML over a 4 MB limit on the expanded package.
    let sheets: Vec<String> = (0..6).map(|i| big_sheet(4000, i)).collect();
    let data = workbook_of(&sheets);
    for parallel in [true, false] {
        let mut opts = Options {
            parallel,
            ..Options::default()
        };
        opts.limits.max_uncompressed_mb = 4;
        assert!(
            matches!(
                read_bytes(data.clone(), &opts),
                Err(fetlar::Error::TooLarge(_))
            ),
            "parallel {parallel}"
        );
    }
}

#[test]
fn equation_words_split_into_runs_stay_whole() {
    // Office splits "Money" into runs where formatting changes; a power stays apart from its base.
    let body = r#"<a:p><a14:m><m:oMath><m:r><m:t>Mon</m:t></m:r><m:r><m:t>ey at Micro</m:t></m:r><m:r><m:t>soft</m:t></m:r><m:sSup><m:e><m:r><m:t>r</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath></a14:m></a:p>"#;
    let md = quick(deck(body, None))
        .unwrap()
        .to_markdown(&Default::default());
    assert!(md.contains("Money at Microsoft r 2"), "{md}");
}

// ---- what is left out by default, and the options that keep it ----

fn with_opts(data: Vec<u8>, f: impl FnOnce(&mut Options)) -> String {
    let mut o = Options::default();
    f(&mut o);
    read_bytes(data, &o)
        .unwrap()
        .to_markdown(&Default::default())
}

#[test]
fn slide_numbers_are_on_by_default_and_can_be_left_out() {
    // A second shape: the slide-number placeholder.
    let body = r#"<a:p><a:r><a:t>Title words</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="n"/><p:cNvSpPr/><p:nvPr><p:ph type="sldNum" idx="12"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:fld id="{1}" type="slidenum"><a:t>417</a:t></a:fld></a:p>"#;
    let plain = with_opts(deck(body, None), |o| o.slide_numbers = false);
    assert!(
        plain.contains("Title words") && !plain.contains("417") && !plain.contains('1'),
        "{plain}"
    );
    // The field shows the slide's number (1), not the text it stores.
    let numbered = with_opts(deck(body, None), |_| {});
    assert!(
        numbered.contains('1') && !numbered.contains("417"),
        "{numbered}"
    );
}

#[test]
fn hidden_slides_are_an_option() {
    let body = r#"<a:p><a:r><a:t>Secret slide</a:t></a:r></a:p>"#;
    let plain = with_opts(deck_with(body, None, r#" show="0""#), |_| {});
    assert!(!plain.contains("Secret slide"), "{plain}");
    let all = with_opts(deck_with(body, None, r#" show="0""#), |o| o.hidden = true);
    assert!(all.contains("Secret slide"), "{all}");
}

#[test]
fn hidden_sheets_rows_and_columns_are_an_option() {
    let visible = format!(
        r#"<worksheet xmlns="{S}"><cols><col min="2" max="2" hidden="1"/></cols><sheetData><row r="1">{}{}</row><row r="2" hidden="1">{}</row></sheetData></worksheet>"#,
        istr("A1", "Shown"),
        istr("B1", "HiddenColumn"),
        istr("A2", "HiddenRow")
    );
    let secret = format!(
        r#"<worksheet xmlns="{S}"><sheetData><row r="1">{}</row></sheetData></worksheet>"#,
        istr("A1", "HiddenSheet")
    );
    let book = || {
        package(&[
            (
                "_rels/.rels",
                rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="A" r:id="r1"/><sheet name="B" state="hidden" r:id="r2"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[
                    rel("r1", "worksheet", "worksheets/sheet1.xml"),
                    rel("r2", "worksheet", "worksheets/sheet2.xml"),
                ]),
            ),
            ("xl/worksheets/sheet1.xml", visible.clone()),
            ("xl/worksheets/sheet2.xml", secret.clone()),
        ])
    };
    let plain = with_opts(book(), |_| {});
    assert!(plain.contains("Shown"), "{plain}");
    for w in ["HiddenColumn", "HiddenRow", "HiddenSheet"] {
        assert!(!plain.contains(w), "{w} in {plain}");
    }
    let all = with_opts(book(), |o| o.hidden = true);
    for w in ["Shown", "HiddenColumn", "HiddenRow", "HiddenSheet"] {
        assert!(all.contains(w), "{w} missing from {all}");
    }
}

#[test]
fn hidden_word_text_is_an_option() {
    let doc = || {
        package(&[
            (
                "_rels/.rels",
                rels(&[rel("r1", "officeDocument", "word/document.xml")]),
            ),
            (
                "word/document.xml",
                format!(
                    r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t xml:space="preserve">Seen </w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>Unseen</w:t></w:r></w:p></w:body></w:document>"#
                ),
            ),
        ])
    };
    let plain = with_opts(doc(), |_| {});
    assert!(
        plain.contains("Seen") && !plain.contains("Unseen"),
        "{plain}"
    );
    let all = with_opts(doc(), |o| o.hidden = true);
    assert!(all.contains("Unseen"), "{all}");
}

/// A one-slide deck with a layout and master. The master has a slide-number placeholder and a text box
/// "Ch. <number>"; `hf` goes on the master (e.g. `<p:hf hdr="0"/>`).
fn deck_with_master(hf: &str) -> Vec<u8> {
    let ns = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
    let ph = r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="n"/><p:cNvSpPr/><p:nvPr><p:ph type="sldNum" idx="4"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:fld id="{1}" type="slidenum"><a:t>‹#›</a:t></a:fld></a:p></p:txBody></p:sp>"#;
    let tbox = r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="t"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:txBody><a:p><a:r><a:t>Ch. </a:t></a:r><a:fld id="{2}" type="slidenum"><a:t>‹#›</a:t></a:fld></a:p></p:txBody></p:sp>"#;
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}" firstSlideNum="7"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[rel("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Body words</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
            ),
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&[rel("l1", "slideLayout", "../slideLayouts/slideLayout1.xml")]),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            format!(r#"<p:sldLayout {ns}><p:cSld><p:spTree/></p:cSld></p:sldLayout>"#),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            rels(&[rel("m1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml",
            format!(
                r#"<p:sldMaster {ns}><p:cSld><p:spTree>{ph}{tbox}</p:spTree></p:cSld>{hf}</p:sldMaster>"#
            ),
        ),
    ])
}

#[test]
fn slide_numbers_come_from_the_master_when_the_slide_has_none() {
    // Off: the master box's words once, but neither the number nor the raw field code ("‹#›").
    let plain = with_opts(deck_with_master(""), |o| o.slide_numbers = false);
    assert!(
        plain.contains("Body words")
            && plain.contains("Ch.")
            && !plain.contains('‹')
            && !plain.contains('7'),
        "{plain}"
    );
    // On, no header/footer settings: only the master's text box shows a number (firstSlideNum = 7).
    let boxed = with_opts(deck_with_master(""), |_| {});
    assert!(
        boxed.contains("Ch. 7") && boxed.matches('7').count() == 1,
        "{boxed}"
    );
    // Header/footer settings do not put the master's placeholder on a slide that has none.
    let both = with_opts(deck_with_master(r#"<p:hf hdr="0"/>"#), |_| {});
    assert!(
        both.contains("Ch. 7") && both.matches('7').count() == 1,
        "{both}"
    );
    // ...or off.
    let off = with_opts(deck_with_master(r#"<p:hf sldNum="0"/>"#), |_| {});
    assert!(off.matches('7').count() == 1, "{off}");
}

#[test]
fn excel_escaped_characters_are_decoded() {
    // Excel writes characters XML cannot hold as _xHHHH_, and a literal "_x" as _x005F_x.
    let sst = format!(
        r#"<sst xmlns="{S}"><si><t>bell_x0007_char</t></si><si><t>tab_x0009_here</t></si><si><t>keep _x005F_x0041_ literal</t></si><si><t>bad _xZZZZ_ and _x12_</t></si></sst>"#
    );
    let sheet = format!(
        r#"<worksheet xmlns="{S}"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>a_x00E9_b</t></is></c><c r="B2" t="str"><f>X</f><v>emoji _xD83D__xDC4D_</v></c></row></sheetData></worksheet>"#
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="S" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                rel("r1", "worksheet", "worksheets/sheet1.xml"),
                rel("r2", "sharedStrings", "sharedStrings.xml"),
            ]),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
        ("xl/sharedStrings.xml", sst),
    ]);
    let md = quick(data)
        .unwrap()
        .to_markdown(&Default::default())
        .replace('\\', "");
    assert!(md.contains("bellchar"), "{md}");
    assert!(md.contains("tab here") || md.contains("tab\there"), "{md}");
    assert!(md.contains("keep _x0041_ literal"), "{md}");
    assert!(md.contains("bad _xZZZZ_ and _x12_"), "{md}");
    assert!(md.contains("aéb"), "{md}");
    assert!(md.contains("emoji 👍"), "{md}");
    assert!(!md.contains("_x0007_") && !md.contains('\u{7}'), "{md}");
}

fn col_name(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return s;
        }
        n = n / 26 - 1;
    }
}

#[test]
fn many_sparse_sheets_are_charged_for_their_padded_tables() {
    // Each sheet has cells at (i, A) and (i, i): 600 cells that tabulate to 300 x 301 slots. Forty of
    // them together are about 3.6 million slots from 24,000 cells: over a 500,000 cell limit.
    let mut body = format!(r#"<worksheet xmlns="{S}"><sheetData>"#);
    for i in 0..300usize {
        body.push_str(&format!(
            r#"<row r="{r}"><c r="A{r}"><v>1</v></c><c r="{c}{r}"><v>2</v></c></row>"#,
            r = i + 1,
            c = col_name(i + 1)
        ));
    }
    body.push_str("</sheetData></worksheet>");
    let data = sheets_on_one_part(40, body);
    for parallel in [false, true] {
        let mut opts = Options::default();
        opts.limits.max_cells = 500_000;
        opts.parallel = parallel;
        let err = read_bytes(data.clone(), &opts).unwrap_err();
        assert!(err.to_string().contains("too sparse"), "{err}");
    }
    // One such sheet alone is fine.
    let one = sheets_on_one_part(1, {
        let mut b = format!(r#"<worksheet xmlns="{S}"><sheetData>"#);
        for i in 0..300usize {
            b.push_str(&format!(
                r#"<row r="{r}"><c r="A{r}"><v>1</v></c><c r="{c}{r}"><v>2</v></c></row>"#,
                r = i + 1,
                c = col_name(i + 1)
            ));
        }
        b.push_str("</sheetData></worksheet>");
        b
    });
    let mut opts = Options::default();
    opts.limits.max_cells = 500_000;
    assert!(read_bytes(one, &opts).is_ok());
}
