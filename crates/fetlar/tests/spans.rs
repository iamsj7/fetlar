//! Merged cells: every reader fills the table's spans from the file, markdown switches to HTML tables only for
//! tables that have them, JSON carries them, and the Word and Excel exports write them as real merges.
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::write::docx::DocxOptions;
use fetlar::write::xlsx::XlsxOptions;
use fetlar::{
    read_bytes, read_bytes_as, Block, DocKind, Document, InputFormat, Kind, MdTables, Options,
    RenderOptions, Span,
};
use std::io::Write;
use zip::write::SimpleFileOptions;

const CT: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#;
const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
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

/// A workbook of one sheet. `grid` is the rows of text ("" is no cell), `merges` the `mergeCell` references.
fn xlsx(grid: &[&[&str]], merges: &[&str]) -> Vec<u8> {
    let mut rows = String::new();
    for (i, r) in grid.iter().enumerate() {
        rows.push_str(&format!(r#"<row r="{}">"#, i + 1));
        for (j, c) in r.iter().enumerate() {
            if c.is_empty() {
                continue;
            }
            let col = char::from(b'A' + j as u8);
            rows.push_str(&format!(
                r#"<c r="{col}{}" t="inlineStr"><is><t xml:space="preserve">{c}</t></is></c>"#,
                i + 1
            ));
        }
        rows.push_str("</row>");
    }
    let merged = if merges.is_empty() {
        String::new()
    } else {
        format!(
            r#"<mergeCells count="{}">{}</mergeCells>"#,
            merges.len(),
            merges
                .iter()
                .map(|m| format!(r#"<mergeCell ref="{m}"/>"#))
                .collect::<String>()
        )
    };
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Data" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[rel("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{S}"><sheetData>{rows}</sheetData>{merged}</worksheet>"#),
        ),
    ])
}

fn docx(body: &str) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#),
        ),
    ])
}

fn pptx(table: &str) -> Vec<u8> {
    package(&[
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
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree><p:graphicFrame><a:graphic><a:graphicData><a:tbl>{table}</a:tbl></a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ])
}

fn md(doc: &Document, md_tables: MdTables) -> String {
    doc.to_markdown(&RenderOptions {
        md_tables,
        ..RenderOptions::default()
    })
}

fn tables(doc: &Document) -> Vec<&Block> {
    doc.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter(|b| b.kind == Kind::Table)
        .collect()
}

fn sp(row: usize, col: usize, rowspan: usize, colspan: usize) -> Span {
    Span {
        row,
        col,
        rowspan,
        colspan,
    }
}

// ------------------------------------------------------------------------------------------------ readers

#[test]
fn xlsx_merges_become_spans_and_the_table_is_html() {
    // A group label over B:C, a label down two rows, then data.
    let data = xlsx(
        &[
            &["Region", "Units", "", "Share"],
            &["", "Q1", "Q2", "of total"],
            &["North", "10", "12", "0.4"],
            &["South", "15", "18", "0.6"],
        ],
        &["A1:A2", "B1:C1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let t = tables(&doc);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1), sp(0, 1, 1, 2)]);
    let auto = md(&doc, MdTables::Auto);
    assert!(auto.contains("<table dir=\"ltr\">"), "{auto}");
    assert!(
        auto.contains(
            "<tr><th rowspan=\"2\">Region</th><th colspan=\"2\">Units</th><th>Share</th></tr>"
        ),
        "{auto}"
    );
    // The row under the merged label has no cell for the covered column.
    assert!(
        auto.contains("<tr><th>Q1</th><th>Q2</th><th>of total</th></tr>"),
        "{auto}"
    );
    assert!(auto.contains("<tbody>\n<tr><td>North</td>"), "{auto}");
}

#[test]
fn pipe_mode_keeps_pipe_tables_for_merged_cells() {
    let data = xlsx(
        &[
            &["Units", "", "Share"],
            &["Q1", "Q2", "of total"],
            &["1", "2", "3"],
        ],
        &["A1:B1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let pipe = md(&doc, MdTables::Pipe);
    assert_eq!(
        pipe,
        "## Data\n\n| Units |  | Share |\n|---|---|---|\n| Q1 | Q2 | of total |\n| 1 | 2 | 3 |"
    );
    assert!(md(&doc, MdTables::Html).contains("<th colspan=\"2\">Units</th>"));
}

#[test]
fn tables_without_merges_stay_pipe_tables() {
    let data = xlsx(&[&["a", "b"], &["1", "2"]], &[]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    assert!(tables(&doc)[0].spans.is_empty());
    assert_eq!(
        md(&doc, MdTables::Auto),
        "## Data\n\n| a | b |\n|---|---|\n| 1 | 2 |"
    );
    assert!(!doc.to_json(false).contains("spans"));
}

#[test]
fn json_carries_spans_only_when_there_are_some() {
    let data = xlsx(&[&["Units", "", "x"], &["Q1", "Q2", "y"]], &["A1:B1"]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&doc.to_json(false)).unwrap();
    let table = &v["pages"][0]["blocks"][1];
    assert_eq!(table["type"], "table");
    assert_eq!(
        table["spans"],
        serde_json::json!([{"row": 0, "col": 0, "rowspan": 1, "colspan": 2}])
    );
    // The covered cell is still an empty string in rows.
    assert_eq!(table["rows"][0], serde_json::json!(["Units", "", "x"]));
}

#[test]
fn xlsx_grouped_header_keeps_every_label_in_its_own_header_row() {
    // The Electric Power Monthly layout: a header row of group labels over a header row of column labels,
    // then a section row merged over the full width. Every label of the second row must be in the head.
    let labels: Vec<String> = [
        "Period", "Coal", "Gas", "Nuclear", "Solar", "Wind", "Other", "Total",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let l: Vec<&str> = labels.iter().map(String::as_str).collect();
    let data = xlsx(
        &[
            &["", "Utility Scale", "", "", "", "", "", "Small Scale"],
            &l,
            &["Annual Totals", "", "", "", "", "", "", ""],
            &["2024", "1", "2", "3", "4", "5", "6", "7"],
            &["2025", "1", "2", "3", "4", "5", "6", "7"],
        ],
        &["B1:G1", "A3:H3"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let t = tables(&doc)[0];
    assert_eq!(t.header_rows, 2, "{:?}", t.rows);
    assert_eq!(t.rows.as_ref().unwrap()[1].len(), 8);
    let html = md(&doc, MdTables::Auto);
    let head = html.split("</thead>").next().unwrap();
    assert!(
        head.contains(
            "<th>Nuclear</th><th>Solar</th><th>Wind</th><th>Other</th><th>Total</th></tr>"
        ),
        "{html}"
    );
    assert!(head.contains("<th colspan=\"6\">Utility Scale</th><th>Small Scale</th>"));
    // The section row is a body row over the full width.
    assert!(
        html.contains("<tbody>\n<tr><td colspan=\"8\">Annual Totals</td></tr>"),
        "{html}"
    );
}

#[test]
fn empty_cells_are_empty_not_a_line_break() {
    // A cell that holds only a line break (Excel keeps those) shows as empty, in pipe and HTML tables.
    let data = xlsx(
        &[&["Total", "", "B"], &["\n", "x", "y"], &["1", "2", "3"]],
        &["A1:B1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    for mode in [MdTables::Auto, MdTables::Pipe, MdTables::Html] {
        let out = md(&doc, mode);
        assert!(!out.contains("<br>"), "{mode:?}: {out}");
    }
    assert!(md(&doc, MdTables::Pipe).contains("|  | x | y |"));
}

#[test]
fn spans_survive_the_dropping_of_blank_rows_and_columns() {
    // Column C is empty everywhere and row 2 is blank text: the span over A:C and the span over rows 1-3
    // shrink by what is dropped.
    let data = xlsx(
        &[
            &["Title", "", "", "x"],
            &["Sub", "p", "", "q"],
            &["a", "b", "", "c"],
        ],
        &["A1:C1", "D1:D3"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let t = tables(&doc)[0];
    assert_eq!(t.rows.as_ref().unwrap()[0].len(), 3, "empty column dropped");
    assert_eq!(t.spans, vec![sp(0, 0, 1, 2), sp(0, 2, 3, 1)]);
}

#[test]
fn merges_do_not_cross_a_blank_row_between_two_tables() {
    let data = xlsx(
        &[&["a", "b"], &["1", "2"], &[], &["c", "d"], &["3", "4"]],
        &["A1:A2", "A4:B4"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let t = tables(&doc);
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1)]);
    assert_eq!(t[1].spans, vec![sp(0, 0, 1, 2)]);
}

#[test]
fn overlapping_or_outside_merges_are_ignored() {
    let data = xlsx(
        &[&["a", "b", "c"], &["1", "2", "3"]],
        &["A1:B2", "B1:C1", "A1:A2", "Z9:Z10", "A1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    assert_eq!(tables(&doc)[0].spans, vec![sp(0, 0, 2, 2)]);
}

#[test]
fn xls_merged_cells() {
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xls/merged.xls");
    let doc = read_bytes(std::fs::read(path).unwrap(), &Options::default()).unwrap();
    assert_eq!(doc.kind, DocKind::Xlsx);
    let t = tables(&doc);
    assert_eq!(t.len(), 1, "the title row is a paragraph");
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1), sp(0, 1, 1, 2)]);
    assert_eq!(t[0].header_rows, 2);
    let html = md(&doc, MdTables::Auto);
    assert!(
        html.contains("<th rowspan=\"2\">Region</th><th colspan=\"2\">Units</th><th>Share</th>"),
        "{html}"
    );
}

#[test]
fn docx_grid_span_and_vertical_merge() {
    let cell = |text: &str, pr: &str| {
        format!(r#"<w:tc><w:tcPr>{pr}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
    };
    let body = format!(
        "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr></w:tbl>",
        cell("Region", r#"<w:vMerge w:val="restart"/>"#),
        cell("Units sold", r#"<w:gridSpan w:val="2"/>"#),
        cell("", "<w:vMerge/>"),
        cell("Q1", ""),
        cell("Q2", ""),
        cell("North", ""),
        cell("1", ""),
        cell("2", ""),
    );
    let extra = "<w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:tr>".repeat(3);
    let body = body.replace("</w:tbl>", &format!("{extra}</w:tbl>"));
    let doc = read_bytes(docx(&body), &Options::default()).unwrap();
    let t = tables(&doc);
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1), sp(0, 1, 1, 2)]);
    let html = md(&doc, MdTables::Auto);
    assert!(
        html.contains("<tr><th rowspan=\"2\">Region</th><th colspan=\"2\">Units sold</th></tr>"),
        "{html}"
    );
}

#[test]
fn pptx_table_spans() {
    let tc = |text: &str, attrs: &str| {
        format!(
            r#"<a:tc {attrs}><a:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody></a:tc>"#
        )
    };
    let table = format!(
        "<a:tr>{}{}{}</a:tr><a:tr>{}{}{}</a:tr>",
        tc("Name", r#"rowSpan="2""#),
        tc("Scores", r#"gridSpan="2""#),
        tc("", r#"hMerge="1""#),
        tc("", r#"vMerge="1""#),
        tc("A", ""),
        tc("B", ""),
    );
    let doc = read_bytes(pptx(&table), &Options::default()).unwrap();
    let t = tables(&doc);
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1), sp(0, 1, 1, 2)]);
    assert!(md(&doc, MdTables::Auto).contains("<th colspan=\"2\">Scores</th>"));
}

#[test]
fn html_input_spans() {
    let html = "<table><tr><th rowspan=2>Region</th><th colspan=2>Units</th></tr>\
                <tr><th>Q1</th><th>Q2</th></tr><tr><td>North</td><td>1</td><td>2</td></tr></table>";
    let doc = read_bytes_as(
        html.as_bytes().to_vec(),
        InputFormat::Html,
        &Options::default(),
    )
    .unwrap();
    let t = tables(&doc);
    assert_eq!(t[0].spans, vec![sp(0, 0, 2, 1), sp(0, 1, 1, 2)]);
    assert_eq!(t[0].header_rows, 2);
    let out = md(&doc, MdTables::Auto);
    assert!(
        out.contains("<th rowspan=\"2\">Region</th><th colspan=\"2\">Units</th>"),
        "{out}"
    );
}

// ------------------------------------------------------------------------------------------------ writers

fn merged_doc() -> Document {
    let data = xlsx(
        &[
            &["Period", "Utility Scale", "", "", "Share"],
            &["", "Coal", "Gas", "Solar", ""],
            &["2024", "100", "200", "30", "0.4"],
            &["2025", "90", "210", "40", "0.41"],
        ],
        &["A1:A2", "B1:D1", "E1:E2"],
    );
    read_bytes(data, &Options::default()).unwrap()
}

#[test]
fn docx_export_writes_real_merges_and_reads_back_the_same() {
    let doc = merged_doc();
    let bytes = doc.to_docx(&DocxOptions::default()).unwrap();
    let xml = {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut s)
            .unwrap();
        s
    };
    assert!(xml.contains(r#"<w:gridSpan w:val="3"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:vMerge w:val="restart"/>"#));
    assert!(xml.contains("<w:vMerge/>"));
    let back = read_bytes(bytes, &Options::default()).unwrap();
    let (a, b) = (tables(&doc), tables(&back));
    assert_eq!(a[0].spans, b[0].spans);
    assert_eq!(a[0].rows, b[0].rows);
}

#[test]
fn xlsx_export_writes_merge_cells_and_reads_back_the_same() {
    let doc = merged_doc();
    let bytes = doc.to_xlsx(&XlsxOptions::default()).unwrap();
    let xml = {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut s)
            .unwrap();
        s
    };
    assert!(xml.contains("<mergeCells count=\"3\">"), "{xml}");
    for r in ["A1:A2", "B1:D1", "E1:E2"] {
        assert!(
            xml.contains(&format!("<mergeCell ref=\"{r}\"/>")),
            "{r}: {xml}"
        );
    }
    let back = read_bytes(bytes, &Options::default()).unwrap();
    let (a, b) = (tables(&doc), tables(&back));
    assert_eq!(a[0].spans, b[0].spans);
    assert_eq!(a[0].rows, b[0].rows);
}

#[test]
fn exports_of_tables_without_merges_have_no_merges() {
    let data = xlsx(&[&["a", "b"], &["1", "2"]], &[]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    let docx = doc.to_docx(&DocxOptions::default()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut s).unwrap();
    assert!(!s.contains("gridSpan") && !s.contains("vMerge"));
    let xlsx = doc.to_xlsx(&XlsxOptions::default()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(xlsx)).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut s)
        .unwrap();
    assert!(!s.contains("mergeCell"));
}

#[test]
fn preview_html_uses_spans() {
    let doc = merged_doc();
    let (html, _) = doc.to_html("t", 1 << 20);
    assert!(html.contains("<th rowspan=\"2\""), "{html}");
    assert!(html.contains("<th colspan=\"3\""), "{html}");
}

#[test]
fn text_output_is_unchanged_by_merges() {
    let doc = merged_doc();
    let text = doc.to_text(&RenderOptions::default());
    assert!(text.contains("Period\tUtility Scale\t\t\tShare"), "{text}");
}

// ------------------------------------------------------------------------------------- hostile and shapes

/// A one-column sheet of `rows` rows with `merges` raw `mergeCell` elements.
fn hostile(rows: usize, merges: &str) -> Vec<u8> {
    let mut data = String::new();
    for r in 1..=rows {
        data.push_str(&format!(
            r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>x{r}</t></is></c><c r="B{r}" t="inlineStr"><is><t>y</t></is></c></row>"#
        ));
    }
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
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{S}"><sheetData>{data}</sheetData><mergeCells>{merges}</mergeCells></worksheet>"#
            ),
        ),
    ])
}

#[test]
fn hundreds_of_thousands_of_identical_merges_stay_fast() {
    let rows = 20_000;
    let merges = r#"<mergeCell ref="A1:A20000"/>"#.repeat(300_000);
    let t0 = std::time::Instant::now();
    let doc = read_bytes(hostile(rows, &merges), &Options::default()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(tables(&doc)[0].spans, vec![sp(0, 0, rows, 1)]);
}

#[test]
fn many_distinct_overlapping_merges_stay_fast_and_the_timeout_works() {
    let rows = 20_000;
    // Distinct ranges that all overlap the first, each ending at the last row.
    let merges: String = (1..=60_000usize)
        .map(|i| format!(r#"<mergeCell ref="A{}:B20000"/>"#, 1 + i % 10_000))
        .collect();
    let data = hostile(rows, &merges);
    let t0 = std::time::Instant::now();
    read_bytes(data.clone(), &Options::default()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t0.elapsed()
    );
    let opts = Options {
        deadline: Some(std::time::Instant::now()),
        ..Options::default()
    };
    let t0 = std::time::Instant::now();
    assert!(read_bytes(data, &opts).is_err());
    assert!(t0.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn merge_references_with_dollar_signs_are_read() {
    let data = xlsx(&[&["Units", "", "x"], &["Q1", "Q2", "y"]], &["$A$1:$B$1"]);
    let doc = read_bytes(data, &Options::default()).unwrap();
    assert_eq!(tables(&doc)[0].spans, vec![sp(0, 0, 1, 2)]);
}

#[test]
fn formatted_numbers_and_marks_are_data_not_header_labels() {
    // A merged group label over text and formatted-number rows: only the first label row joins the header.
    let data = xlsx(
        &[
            &["Place", "Population", ""],
            &["", "2024", "2025"],
            &["Ohio", "1,781,060", "12%"],
            &["Iowa", "393 594", "(X)"],
            &["Utah", "(1,200)", "$5.00"],
            &["Maine", "NA", "-"],
        ],
        &["B1:C1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    assert_eq!(tables(&doc)[0].header_rows, 2);
}

#[test]
fn a_text_table_with_a_merged_label_does_not_become_all_header() {
    let data = xlsx(
        &[
            &["Name", "Contact", ""],
            &["Alice", "alice@example.com", "Sales"],
            &["Bob", "bob@example.com", "Support"],
            &["Cara", "cara@example.com", "Legal"],
            &["Dev", "dev@example.com", "Ops"],
        ],
        &["B1:C1"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    // At most the row right under the group label; never the data rows after it.
    assert!(tables(&doc)[0].header_rows <= 2);
}

#[test]
fn a_side_label_merged_down_the_table_does_not_make_it_all_header() {
    let data = xlsx(
        &[
            &["Basics", "Name", "Ali"],
            &["", "Age", "30"],
            &["", "City", "Muscat"],
            &["", "Job", "Clerk"],
        ],
        &["A1:A4"],
    );
    let doc = read_bytes(data, &Options::default()).unwrap();
    let t = tables(&doc)[0];
    assert_eq!(t.spans, vec![sp(0, 0, 4, 1)]);
    assert_eq!(t.header_rows, 1);
    let docx = doc.to_docx(&DocxOptions::default()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut s).unwrap();
    assert_eq!(s.matches("<w:tblHeader").count(), 1, "{s}");
}

#[test]
fn docx_export_survives_overlapping_public_spans() {
    // Block::spans is public: overlapping or huge spans must not panic or write a broken table.
    let mut doc = merged_doc();
    for p in &mut doc.pages {
        for b in &mut p.blocks {
            if b.kind == Kind::Table {
                b.spans = vec![
                    sp(0, 0, 2, 2),
                    sp(1, 1, 2, 2),
                    sp(0, usize::MAX, usize::MAX, usize::MAX),
                ];
            }
        }
    }
    let bytes = doc.to_docx(&DocxOptions::default()).unwrap();
    assert!(read_bytes(bytes, &Options::default()).is_ok());
}
