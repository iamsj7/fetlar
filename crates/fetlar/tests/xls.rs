//! Excel 97-2003 (.xls) files. The fixtures are synthetic (tests/fixtures/xls, built by make_xls.py).
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::{read_bytes, DocKind, Document, Error, Options, RenderOptions};
use std::io::Write;
use std::path::PathBuf;

fn bytes(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xls")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn read(name: &str, opts: &Options) -> Document {
    read_bytes(bytes(name), opts).unwrap()
}

fn md(name: &str, opts: &Options) -> String {
    read(name, opts).to_markdown(&RenderOptions::default())
}

#[test]
fn basic_sheet_as_excel_shows_it() {
    let doc = read("basic.xls", &Options::default());
    assert_eq!(doc.kind, DocKind::Xlsx);
    assert_eq!(
        doc.pages.len(),
        1,
        "hidden and very hidden sheets are left out"
    );
    assert_eq!(doc.pages[0].title.as_deref(), Some("Sales"));
    let want = "\
## Sales

| Item | Qty | Price OMR | Share | Date |
|---|---|---|---|---|
| Dates | 1,234,567.89 | 12.500 | 25.6% | 10/03/2024 |
| مسقط | 42.00 | 0.375 | 50.0% | 11/03/2024 |
| Salalah | 7.00 | 1000.000 | 100.0% | 12/03/2024 |
| Total | 1,234,616.89 |  |  |  |
| xy | TRUE | #DIV/0! |  |  |

Merged title

Visible after hidden row

TRUE";
    assert_eq!(doc.to_markdown(&RenderOptions::default()), want);
}

#[test]
fn rich_text_and_arabic_are_read_as_plain_cell_text() {
    let doc = read("rich.xls", &Options::default());
    let json: serde_json::Value = serde_json::from_str(&doc.to_json(false)).unwrap();
    assert_eq!(json["kind"], "xlsx");
    let text = doc.to_text(&RenderOptions::default());
    assert!(text.contains("خط عادي\tafter too"), "{text}");
    // Rich text runs are read as the plain cell text.
    assert!(text.contains("Bold and plain\tafter"), "{text}");
}

#[test]
fn hidden_content_only_with_the_hidden_option() {
    let shown = md("basic.xls", &Options::default());
    for gone in [
        "Secret row",
        "hidden column value",
        "hidden data",
        "very hidden",
    ] {
        assert!(!shown.contains(gone), "{gone} leaked:\n{shown}");
    }
    let all = md(
        "basic.xls",
        &Options {
            hidden: true,
            ..Options::default()
        },
    );
    for kept in [
        "Secret row",
        "hidden column value",
        "## Hidden sheet",
        "very hidden data",
    ] {
        assert!(all.contains(kept), "{kept} missing:\n{all}");
    }
}

#[test]
fn number_formats_match_excel() {
    let got = md("formats.xls", &Options::default());
    let want = "\
## Formats

| value | format | shown |
|---|---|---|
| 1234.5 | General | 1234.5 |
| 1234.5 | 0 | 1235 |
| 1234.5 | 0.00 | 1234.50 |
| 1234567.891 | #,##0 | 1,234,568 |
| -1234567.891 | #,##0.00 | -1,234,567.89 |
| 0.256 | 0% | 26% |
| 0.256 | 0.00% | 25.60% |
| 12.5 | 0.000 | 12.500 |
| 12.5 | \"OMR\" 0.000 | OMR 12.500 |
| 1234.5 | #,##0.00\\_);(#,##0.00) | 1,234.50 |
| -1234.5 | #,##0.00\\_);(#,##0.00) | (1,234.50) |
| 0.5 | # ?/? | 1/2 |
| 12345.678 | 0.00E+00 | 1.23E+04 |
| 45000 | DD-MMM-YY | 15-Mar-23 |
| 7 | 000 | 007 |";
    assert_eq!(got, want);
}

#[test]
fn dates_in_both_date_systems() {
    let want = "\
## Dates

| When | Format |
|---|---|
| 2024-02-29 | YYYY-MM-DD |
| 1 January 2000 | D MMMM YYYY |
| 09/03/2024 13:45:30 | DD/MM/YYYY HH:MM:SS |
| 06:05 | HH:MM |";
    assert_eq!(md("dates-1900.xls", &Options::default()), want);
    // The 1904 file stores serials four years and a day smaller; the same dates must come out.
    assert_eq!(md("dates-1904.xls", &Options::default()), want);
    let raw1900 = bytes("dates-1900.xls");
    let raw1904 = bytes("dates-1904.xls");
    assert_ne!(raw1900, raw1904);
}

#[test]
fn long_shared_string_table_spans_continue_records() {
    let doc = read("long-sst.xls", &Options::default());
    let text = doc.to_text(&RenderOptions::default());
    let lines: Vec<&str> = text.lines().filter(|l| l.contains('\t')).collect();
    assert_eq!(lines.len(), 1201, "header and 1200 rows");
    for i in [1usize, 2, 3, 600, 1198, 1199, 1200] {
        let line = lines[i].trim_end();
        assert!(line.starts_with(&format!("{i}\t")), "{line}");
        let tail = match i % 3 {
            0 => format!("سطر رقم {i} {}", "مرحبا بالعالم ".repeat(5).trim_end()),
            1 => format!("row {i} {}", "lorem ipsum dolor ".repeat(4).trim_end()),
            _ => format!("row {i} {}{} end", "abc ".repeat(10), "é".repeat(10)),
        };
        assert!(line.ends_with(&tail), "row {i}: {line:?} vs {tail:?}");
    }
}

#[test]
fn empty_workbook_reads_as_no_pages() {
    let doc = read("empty.xls", &Options::default());
    assert!(doc.pages.is_empty());
}

#[test]
fn encrypted_workbook_is_refused() {
    let err = read_bytes(bytes("encrypted.xls"), &Options::default()).unwrap_err();
    assert!(matches!(err, Error::Invalid(_)));
    assert!(err.to_string().contains("Password-protected"), "{err}");
}

#[test]
fn cell_limit_cuts_off_and_says_so() {
    let mut o = Options::default();
    o.limits.max_cells = 10;
    let doc = read("basic.xls", &o);
    assert_eq!(doc.warnings.len(), 1);
    assert!(doc.warnings[0].contains("more than 10 non-empty cells"));
}

#[test]
fn truncated_files_are_errors_never_panics() {
    let err = read_bytes(bytes("truncated-record.xls"), &Options::default()).unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    // Every prefix of a real file, and of the stream inside it.
    for name in ["basic.xls", "formats.xls", "rich.xls"] {
        let data = bytes(name);
        for cut in (0..data.len()).step_by(37) {
            assert!(read_bytes(data[..cut].to_vec(), &Options::default()).is_err());
        }
    }
}

#[test]
fn damaged_files_never_panic() {
    // Deterministic byte damage across the container and the records.
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let opts = Options {
        hidden: true,
        ..Options::default()
    };
    for name in ["basic.xls", "long-sst.xls", "rich.xls", "dates-1904.xls"] {
        let data = bytes(name);
        for _ in 0..300 {
            let mut d = data.clone();
            for _ in 0..1 + next() % 8 {
                let at = (next() % d.len() as u64) as usize;
                d[at] = next() as u8;
            }
            let _ = read_bytes(d, &opts);
        }
    }
}

/// An OLE container holding the named (empty) streams, as a .doc, .ppt or encrypted .xlsx would.
fn container(streams: &[&str]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
    for s in streams {
        let mut st = cf.create_stream(format!("/{s}")).unwrap();
        st.write_all(b"data").unwrap();
    }
    cf.flush().unwrap();
    cf.into_inner().into_inner()
}

#[test]
fn other_ole_files_are_refused_with_a_clear_message() {
    let cases = [
        ("WordDocument", ".doc"),
        ("PowerPoint Document", ".ppt"),
        ("EncryptedPackage", "Password-protected"),
        ("Contents", "Not a supported Office file"),
    ];
    for (stream, said) in cases {
        let err = read_bytes(container(&[stream]), &Options::default()).unwrap_err();
        assert!(matches!(err, Error::Invalid(_)));
        assert!(err.to_string().contains(said), "{stream}: {err}");
    }
}

#[test]
fn garbage_after_the_ole_signature_is_an_error() {
    let mut d = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    d.extend_from_slice(&[0xFF; 600]);
    assert!(read_bytes(d, &Options::default()).is_err());
    // A workbook stream that is not BIFF.
    assert!(read_bytes(container(&["Workbook"]), &Options::default()).is_err());
}

#[test]
fn expanded_size_limit_applies_to_the_stream() {
    let mut o = Options::default();
    o.limits.max_uncompressed_mb = 0;
    let err = read_bytes(bytes("basic.xls"), &o).unwrap_err();
    assert!(matches!(err, Error::TooLarge(_)), "{err}");
}

#[test]
fn cell_addresses_are_read_from_an_xls_workbook() {
    let sheets = fetlar::cells::read_cells(bytes("basic.xls"), &Options::default()).unwrap();
    assert_eq!(sheets.len(), 1, "hidden sheets are left out");
    assert_eq!(sheets[0].name, "Sales");
    let at = |a: &str| {
        sheets[0]
            .cells
            .iter()
            .find(|c| c.address() == a)
            .map(|c| c.value.as_str())
    };
    assert_eq!(at("A1"), Some("Item"));
    assert_eq!(at("B2"), Some("1,234,567.89"));
    assert_eq!(at("E4"), Some("12/03/2024"));
    // Rows and columns come in order, left to right.
    let pos: Vec<_> = sheets[0].cells.iter().map(|c| (c.row, c.col)).collect();
    assert!(pos.windows(2).all(|w| w[0] < w[1]));
}
