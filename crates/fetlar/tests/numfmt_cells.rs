//! Number formats as the reader applies them to cells of a workbook (the padding Excel adds around a
//! number is dropped from the cell text; the rest is what Excel shows).
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::{read_bytes, Options, RenderOptions};
use std::io::Write;
use zip::write::SimpleFileOptions;

const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// A one-column workbook: each cell is (value, number format code).
fn workbook(cells: &[(f64, &str)]) -> Vec<u8> {
    let fmts: String = cells
        .iter()
        .enumerate()
        .map(|(i, (_, code))| {
            format!(
                r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
                200 + i,
                xml_escape(code)
            )
        })
        .collect();
    let xfs: String = (0..cells.len())
        .map(|i| format!(r#"<xf numFmtId="{}"/>"#, 200 + i))
        .collect();
    let styles = format!(
        r#"<styleSheet xmlns="{S}"><numFmts count="{}">{fmts}</numFmts><cellXfs count="{}">{xfs}</cellXfs></styleSheet>"#,
        cells.len(),
        cells.len()
    );
    let rows: String = cells
        .iter()
        .enumerate()
        .map(|(i, (v, _))| {
            format!(
                r#"<row r="{n}"><c r="A{n}" s="{i}"><v>{v}</v></c></row>"#,
                n = i + 1
            )
        })
        .collect();
    let sheet = format!(r#"<worksheet xmlns="{S}"><sheetData>{rows}</sheetData></worksheet>"#);
    let parts = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#.to_string(),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="S" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            z.start_file(name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

/// The text of the cells, one per line (Excel's text for each value, from the reader).
fn read(cells: &[(f64, &str)]) -> Vec<String> {
    let doc = read_bytes(workbook(cells), &Options::default()).unwrap();
    doc.to_text(&RenderOptions::default())
        .lines()
        .skip(1) // the sheet name
        .map(str::to_string)
        .filter(|l| !l.trim().is_empty())
        .collect()
}

#[test]
fn cells_show_what_excel_shows() {
    let got = read(&[
        (1234.5, "#,##0.00_)"),
        (3.75, "# ?/4"),
        (0.3333333, "# ??/??"),
        (46082.0, "B2dd/mm/yyyy"),
        (46082.0, "[$-1060401]dd/mm/yyyy"),
        (46082.0, "[$-401]dddd mmmm"),
        (46082.0, "[$-2000401]dd/mm/yyyy"),
        (60.0, "dd/mm/yyyy"),
        (46082.5, "hh:mm:ss.000"),
        (1e-320, "General"),
        (-0.001, "0.00"),
        (0.0, "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)"),
    ]);
    // Excel pads `_)` with a space and `# ??/??` with spaces; the cell text is trimmed.
    assert_eq!(
        got,
        [
            "1,234.50",
            "3 3/4",
            "1/3",
            "13/09/1447",
            "13/09/1447",
            "الأحد مارس",
            "٠١/٠٣/٢٠٢٦",
            "29/02/1900",
            "12:00:00.000",
            "0",
            "0.00",
            "-",
        ]
    );
}
