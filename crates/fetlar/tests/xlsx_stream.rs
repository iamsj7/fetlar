//! Excel sheets are read from the zip in chunks (streamed), not expanded whole. A sheet whose bytes the whole
//! read would decode differently (not UTF-8, UTF-16, Strict namespaces) or that fails to parse is read again
//! whole: the result, the error and the cell limit must be exactly those of the whole read.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use fetlar::{read_bytes, Options};
use std::io::Write;
use zip::write::SimpleFileOptions;

const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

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

/// A workbook of sheets given as raw bytes; `stored` keeps the parts uncompressed.
fn workbook(sheets: &[Vec<u8>], stored: bool) -> Vec<u8> {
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
    let mut parts: Vec<(String, Vec<u8>)> = vec![
        (
            "_rels/.rels".into(),
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]).into_bytes(),
        ),
        (
            "xl/workbook.xml".into(),
            format!(r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets>{names}</sheets></workbook>"#)
                .into_bytes(),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            rels(&wb_rels).into_bytes(),
        ),
    ];
    for (i, body) in sheets.iter().enumerate() {
        parts.push((format!("xl/worksheets/sheet{}.xml", i + 1), body.clone()));
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let method = if stored {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let o = SimpleFileOptions::default().compression_method(method);
        for (name, body) in &parts {
            z.start_file(name.as_str(), o).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

/// `rows` rows of numbers and inline text, then `tail` (raw bytes) as one more inline string cell.
fn sheet(rows: usize, seed: usize, tail: &[u8]) -> Vec<u8> {
    let mut s = format!(r#"<worksheet xmlns="{S}"><sheetData>"#).into_bytes();
    for r in 1..=rows {
        s.extend_from_slice(
            format!(
                r#"<row r="{r}"><c r="A{r}"><v>{}</v></c><c r="B{r}" t="inlineStr"><is><t>t{seed}-{r}</t></is></c><c r="C{r}" s="0"><v>{}.25</v></c></row>"#,
                r * 7 + seed,
                r + seed
            )
            .as_bytes(),
        );
    }
    let r = rows + 1;
    s.extend_from_slice(format!(r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>"#).as_bytes());
    s.extend_from_slice(tail);
    s.extend_from_slice(b"</t></is></c></row></sheetData></worksheet>");
    s
}

fn read(data: &[u8], parallel: bool, marks: bool, max_cells: u64) -> String {
    let mut opts = Options {
        parallel,
        marks,
        ..Options::default()
    };
    opts.limits.max_cells = max_cells;
    match read_bytes(data.to_vec(), &opts) {
        Ok(doc) => format!("{:?}\n{}", doc.warnings, doc.to_json(false)),
        Err(e) => format!("error: {e}"),
    }
}

#[test]
fn latin1_bytes_late_in_a_large_sheet_read_as_the_whole_read_does() {
    // Over 1 MB of sheet XML, so the byte that is not UTF-8 comes many chunks into the stream, after
    // thousands of cells were counted.
    for stored in [false, true] {
        let sheets = vec![
            sheet(12_000, 1, b"caf\xE9"),
            sheet(9_000, 2, b"plain"),
            sheet(11_000, 3, b"na\xEFve"),
        ];
        let data = workbook(&sheets, stored);
        // The same text in UTF-8: read streamed, it is the reference.
        let utf8 = vec![
            sheet(12_000, 1, "café".as_bytes()),
            sheet(9_000, 2, b"plain"),
            sheet(11_000, 3, "naïve".as_bytes()),
        ];
        let reference = workbook(&utf8, stored);
        let full = read(&data, false, false, 2_000_000);
        assert!(
            full.contains("café") && full.contains("naïve"),
            "Latin-1 kept"
        );
        for max in [
            2_000_000, 96_003, 96_002, 40_000, 36_001, 36_000, 35_999, 1_024, 1_023, 1,
        ] {
            let want = read(&reference, false, false, max);
            assert_eq!(
                read(&data, true, false, max),
                want,
                "at once, max_cells {max}"
            );
            assert_eq!(
                read(&data, false, false, max),
                want,
                "in order, max_cells {max}"
            );
        }
    }
}

#[test]
fn utf16_and_bom_sheets_read() {
    let utf8 = sheet(3, 0, "é".as_bytes());
    let bom = [&[0xEF, 0xBB, 0xBF][..], &utf8].concat();
    let text = String::from_utf8(utf8.clone()).unwrap();
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let want = read(&workbook(&[utf8], false), false, false, 2_000_000);
    assert!(want.contains('é'));
    for body in [bom, utf16] {
        assert_eq!(
            read(&workbook(&[body], false), false, false, 2_000_000),
            want
        );
    }
}

#[test]
fn strict_namespace_text_late_in_a_sheet_is_mapped_as_the_whole_read_does() {
    // The whole read maps Strict namespace URIs anywhere in the part, cell text included.
    let tail = b"http://purl.oclc.org/ooxml/spreadsheetml/main";
    let data = workbook(&[sheet(15_000, 0, tail)], false);
    let out = read(&data, false, false, 2_000_000);
    assert!(out.contains(S), "mapped as by the whole read");
    assert!(!out.contains("purl.oclc.org"));
    // A Strict sheet is read too.
    let strict = sheet(10, 0, b"x").into_iter().collect::<Vec<u8>>();
    let strict = String::from_utf8(strict)
        .unwrap()
        .replace(S, "http://purl.oclc.org/ooxml/spreadsheetml/main")
        .into_bytes();
    let got = read(&workbook(&[strict], false), true, false, 2_000_000);
    assert!(got.contains("t0-10"), "{got}");
}

#[test]
fn malformed_and_damaged_sheets_fail_as_the_whole_read_does() {
    let big = sheet(20_000, 0, b"ok");
    let mut cases: Vec<Vec<u8>> = Vec::new();
    // Mismatched tag late in the sheet.
    let mut bad = big.clone();
    let at = bad.len() - 30;
    bad.splice(at..at, b"<x></y>".iter().copied());
    cases.push(bad);
    // Cut off in the middle.
    cases.push(big[..big.len() / 2].to_vec());
    // Unknown entity, DTD, a byte that is not UTF-8 right before a syntax error.
    cases.push(sheet(5_000, 0, b"&nope;"));
    cases.push([b"<!DOCTYPE x>".as_slice(), &big].concat());
    cases.push(sheet(5_000, 0, b"\xFF</q>"));
    for body in cases {
        for stored in [false, true] {
            let data = workbook(&[sheet(100, 1, b"a"), body.clone()], stored);
            let plain = read(&data, false, false, 2_000_000);
            assert!(plain.starts_with("error: "), "{plain}");
            // Marks read the sheet whole: the same error.
            assert_eq!(plain, read(&data, false, true, 2_000_000));
            assert_eq!(plain, read(&data, true, false, 2_000_000));
        }
    }
    // A damaged part (checksum): the read error, as the whole read gives it.
    let mut data = workbook(&[big.clone(), sheet(4, 2, b"z")], true);
    let at = data.windows(6).position(|w| w == b"t0-100").unwrap();
    data[at + 1] = b'9';
    let plain = read(&data, false, false, 2_000_000);
    assert!(
        plain.starts_with("error: Could not read xl/worksheets/sheet1.xml ("),
        "{plain}"
    );
    assert_eq!(plain, read(&data, false, true, 2_000_000));
    assert_eq!(plain, read(&data, true, false, 2_000_000));
}

#[test]
fn cell_limit_cuts_at_the_same_cell_when_sheets_are_read_at_once() {
    // The shared count is added to in batches: the cut point and the warning must not move.
    let sheets: Vec<Vec<u8>> = [4_000, 1, 2_500, 0, 3_000, 700, 3_500]
        .iter()
        .enumerate()
        .map(|(i, &n)| sheet(n, i, b"end"))
        .collect();
    let data = workbook(&sheets, false);
    for max in [
        100_000, 40_000, 12_000, 12_004, 12_005, 4_097, 4_096, 3_073, 3_072, 2_049, 2_048, 1_025,
        1_024, 1_023, 10, 0,
    ] {
        let at_once = read(&data, true, false, max);
        let in_order = read(&data, false, false, max);
        assert_eq!(at_once, in_order, "max_cells {max}");
    }
}
