//! Write workbooks with `fetlar::write::xlsx` and read them back with Fetlar's own reader and the zip.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::write::xlsx::{
    BorderStyle, Column, Range, RowOptions, SheetOptions, SheetState, StringMode, Style,
    XlsxOptions, XlsxWriter,
};
use fetlar::write::{Cached, Cell, DateTime};
use fetlar::{Document, Options};
use std::io::Read;

fn r(a: u32, b: u32, c: u32, d: u32) -> Range {
    Range::new(a, b, c, d).unwrap()
}

fn new(opts: XlsxOptions) -> XlsxWriter<Vec<u8>> {
    XlsxWriter::new(Vec::new(), opts).unwrap()
}

fn read(bytes: Vec<u8>) -> Document {
    fetlar::read_bytes(bytes, &Options::default()).unwrap()
}

/// Every row of every table and every paragraph line of a page, as the reader shows them.
fn rows(doc: &Document, page: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for b in &doc.pages[page].blocks {
        if b.kind == fetlar::Kind::Heading {
            continue;
        }
        match &b.rows {
            Some(r) => out.extend(
                r.iter()
                    .map(|r| r.iter().filter(|c| !c.is_empty()).cloned().collect()),
            ),
            None => out.push(vec![b.text.clone()]),
        }
    }
    out
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn names(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    z.file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect()
}

#[test]
fn basic_roundtrip_both_string_modes() {
    for mode in [StringMode::Inline, StringMode::Shared] {
        let mut w = new(XlsxOptions::default().strings(mode));
        w.add_sheet("Data", SheetOptions::new()).unwrap();
        w.write_cells([Cell::Text("name"), Cell::Text("qty"), Cell::Text("ok")])
            .unwrap();
        w.write_cells([Cell::Text("a"), Cell::Int(3), Cell::Bool(true)])
            .unwrap();
        w.write_cells([Cell::Text("a"), Cell::Float(2.5), Cell::Bool(false)])
            .unwrap();
        w.write_cells([Cell::Text("b"), Cell::Number("1250.50"), Cell::Empty])
            .unwrap();
        let doc = read(w.finish().unwrap());
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(
            rows(&doc, 0),
            vec![
                vec!["name", "qty", "ok"],
                vec!["a", "3", "TRUE"],
                vec!["a", "2.5", "FALSE"],
                vec!["b", "1250.5"],
            ]
        );
    }
}

#[test]
fn arabic_rtl_sheet() {
    let mut w = new(XlsxOptions::default());
    let money = w.add_style(&Style::new().num_format("#,##0")).unwrap();
    w.add_sheet("الميزانية", SheetOptions::new().rtl()).unwrap();
    w.write_cells([Cell::Text("البند"), Cell::Text("المبلغ")])
        .unwrap();
    w.write_styled_cells([
        (Cell::Text("الرواتب"), Default::default()),
        (Cell::Int(250_000), money),
    ])
    .unwrap();
    let bytes = w.finish().unwrap();
    assert!(part(&bytes, "xl/worksheets/sheet1.xml").contains("rightToLeft=\"1\""));
    assert!(part(&bytes, "xl/workbook.xml").contains("name=\"الميزانية\""));
    let doc = read(bytes);
    assert_eq!(doc.pages[0].title.as_deref(), Some("الميزانية"));
    assert_eq!(
        rows(&doc, 0),
        vec![vec!["البند", "المبلغ"], vec!["الرواتب", "250,000"]]
    );
}

#[test]
fn text_edge_cases_roundtrip() {
    let texts = [
        "a < b & c > d \"quoted\" 'x'",
        "bell\u{7}char",
        "  padded  ",
        "line one\nline two",
        "cr\r\nlf",
        "emoji 👍🏽 and 𝑋",
        "007",
        "=not a formula",
        "1e5",
        "_x0041_ literal",
        "_x000D_",
        "tab\there",
        "\u{FFFE}\u{FFFF}",
        "]]>",
        "الاسم \u{200F}(abc)",
    ];
    for mode in [StringMode::Inline, StringMode::Shared] {
        let mut w = new(XlsxOptions::default().strings(mode));
        w.add_sheet("S", SheetOptions::new()).unwrap();
        for t in texts {
            w.write_cells([Cell::Text(t)]).unwrap();
        }
        let doc = read(w.finish().unwrap());
        let got = rows(&doc, 0);
        let want: Vec<String> = texts
            .iter()
            .map(|t| {
                // Excel shows nothing for control characters.
                t.chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
                    .collect()
            })
            .collect();
        let got: Vec<String> = got
            .into_iter()
            .map(|r| r.into_iter().next().unwrap_or_default())
            .collect();
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(
                g.replace("\r\n", "\n").replace('\r', "\n"),
                w.replace("\r\n", "\n").replace('\r', "\n")
            );
        }
    }
}

#[test]
fn text_is_never_a_number_or_formula() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("007"), Cell::Text("=1+1"), Cell::Text("TRUE")])
        .unwrap();
    let bytes = w.finish().unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert_eq!(sheet.matches("t=\"inlineStr\"").count(), 3);
    assert!(!sheet.contains("<f>"));
}

#[test]
fn limits() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    let ok = "x".repeat(32_767);
    w.write_cells([Cell::Text(&ok)]).unwrap();
    let long = "x".repeat(32_768);
    assert!(w.write_cells([Cell::Text(&long)]).is_err());
    // Emoji count as two characters.
    let emoji = "😀".repeat(16_384);
    assert!(w.write_cells([Cell::Text(&emoji)]).is_err());
    // The failed cells wrote nothing and the writer goes on.
    w.write_cells([Cell::Text("after")]).unwrap();
    // Rows and columns.
    assert!(w
        .write_cell(1_048_576, 0, Cell::Int(1), Default::default())
        .is_err());
    w.write_cell(1_048_575, 16_383, Cell::Int(1), Default::default())
        .unwrap();
    let mut w2 = new(XlsxOptions::default());
    w2.add_sheet("S", SheetOptions::new()).unwrap();
    assert!(w2
        .write_cell(0, 16_384, Cell::Int(1), Default::default())
        .is_err());
    assert!(w2
        .write_cell(0, 0, Cell::Float(f64::NAN), Default::default())
        .is_err());
    assert!(w2
        .write_cell(0, 0, Cell::Number("abc"), Default::default())
        .is_err());
    let bytes = w.finish().unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("r=\"XFD1048576\""));
    read(bytes);
}

#[test]
fn order_is_enforced() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cell(5, 3, Cell::Int(1), Default::default())
        .unwrap();
    assert!(w
        .write_cell(5, 3, Cell::Int(2), Default::default())
        .is_err());
    assert!(w
        .write_cell(5, 2, Cell::Int(2), Default::default())
        .is_err());
    assert!(w
        .write_cell(4, 9, Cell::Int(2), Default::default())
        .is_err());
    w.write_cell(5, 4, Cell::Int(2), Default::default())
        .unwrap();
    w.write_cell(7, 0, Cell::Int(3), Default::default())
        .unwrap();
    assert!(w.set_row(7, RowOptions::new().height(30.0)).is_err());
    w.finish().unwrap();
}

#[test]
fn sheet_names() {
    let bad = [
        "",
        "a[b",
        "a]b",
        "a:b",
        "a*b",
        "a?b",
        "a/b",
        "a\\b",
        "'quoted",
        "quoted'",
        "History",
        "HISTORY",
        &"x".repeat(32),
        "tab\there",
    ];
    for n in bad {
        let mut w = new(XlsxOptions::default());
        assert!(w.add_sheet(n, SheetOptions::new()).is_err(), "{n:?}");
    }
    let good = [
        "x".repeat(31),
        "it's".to_string(),
        "a b".into(),
        "<&>".into(),
        "ورقة".into(),
        "😀".repeat(15),
    ];
    for n in &good {
        let mut w = new(XlsxOptions::default());
        w.add_sheet(n, SheetOptions::new()).unwrap();
        w.write_cells([Cell::Int(1)]).unwrap();
        let bytes = w.finish().unwrap();
        let doc = read(bytes);
        assert_eq!(doc.pages.len(), 1);
    }
    // 16 emoji are 32 UTF-16 units.
    assert!(new(XlsxOptions::default())
        .add_sheet(&"😀".repeat(16), SheetOptions::new())
        .is_err());
    let mut w = new(XlsxOptions::default());
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    assert!(w.add_sheet("data", SheetOptions::new()).is_err());
    assert!(w.add_sheet("ÄB", SheetOptions::new()).is_ok());
    assert!(w.add_sheet("äb", SheetOptions::new()).is_err());
}

#[test]
fn dates() {
    let d = |s: &str| Cell::DateTime(DateTime::parse(s).unwrap());
    for d1904 in [false, true] {
        let mut w = new(XlsxOptions::default().date1904(d1904));
        w.add_sheet("S", SheetOptions::new()).unwrap();
        if !d1904 {
            w.write_cells([
                d("1900-01-01"),
                d("1900-02-28"),
                d("1900-02-29"),
                d("1900-03-01"),
            ])
            .unwrap();
        }
        w.write_cells([d("2026-03-01"), d("2026-03-01 13:45:30"), d("1970-01-01")])
            .unwrap();
        let bytes = w.finish().unwrap();
        let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
        let doc = read(bytes);
        let got = rows(&doc, 0);
        if d1904 {
            assert!(sheet.contains("<v>44620</v>"), "{sheet}");
            assert_eq!(
                got,
                vec![vec!["2026-03-01", "2026-03-01 13:45:30", "1970-01-01"]]
            );
        } else {
            assert!(sheet.contains("<v>46082</v>"));
            assert!(sheet.contains("<v>60</v>"));
            assert_eq!(got[0][0], "1900-01-01");
            assert_eq!(got[0][1], "1900-02-28");
            assert_eq!(got[0][3], "1900-03-01");
            assert_eq!(
                got[1],
                vec!["2026-03-01", "2026-03-01 13:45:30", "1970-01-01"]
            );
        }
    }
    // Before the epoch.
    let mut w = new(XlsxOptions::default().date1904(true));
    w.add_sheet("S", SheetOptions::new()).unwrap();
    assert!(w.write_cells([d("1900-01-01")]).is_err());
}

#[test]
fn date_keeps_own_number_format() {
    let mut w = new(XlsxOptions::default());
    let st = w
        .add_style(&Style::new().num_format("dd/mm/yyyy").bold())
        .unwrap();
    let plain = w.add_style(&Style::new().bold()).unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    let d = Cell::DateTime(DateTime::date(2026, 3, 1).unwrap());
    w.write_styled_cells([(d, st), (d, plain), (d, Default::default())])
        .unwrap();
    let doc = read(w.finish().unwrap());
    assert_eq!(
        rows(&doc, 0),
        vec![vec!["01/03/2026", "2026-03-01", "2026-03-01"]]
    );
}

#[test]
fn formulas_keep_their_result() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Int(1), Cell::Int(2)]).unwrap();
    w.write_cells([
        Cell::Formula {
            formula: "SUM(A1:B1)",
            cached: Cached::Number("3"),
        },
        Cell::Formula {
            formula: "=A1&\"<x>\"",
            cached: Cached::Text("1<x>"),
        },
        Cell::Formula {
            formula: "A1=1",
            cached: Cached::Bool(true),
        },
    ])
    .unwrap();
    let bytes = w.finish().unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<f>SUM(A1:B1)</f><v>3</v>"));
    assert!(sheet.contains("t=\"str\"><f>A1&amp;\"&lt;x&gt;\"</f><v>1&lt;x&gt;</v>"));
    assert!(sheet.contains("t=\"b\"><f>A1=1</f><v>1</v>"));
    assert!(!part(&bytes, "xl/workbook.xml").contains("fullCalcOnLoad"));
    let doc = read(bytes);
    assert_eq!(
        rows(&doc, 0),
        vec![vec!["1", "2"], vec!["3", "1<x>", "TRUE"]]
    );

    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Formula {
        formula: "1+1",
        cached: Cached::None,
    }])
    .unwrap();
    assert!(part(&w.finish().unwrap(), "xl/workbook.xml").contains("fullCalcOnLoad=\"1\""));
}

#[test]
fn styles_are_deduplicated() {
    let mut w = new(XlsxOptions::default());
    let a = w.add_style(&Style::new().bold().num_format("0.0")).unwrap();
    let b = w.add_style(&Style::new().bold().num_format("0.0")).unwrap();
    let c = w
        .add_style(&Style::new().bold().num_format("0.00"))
        .unwrap();
    let d = w.add_style(&Style::new().bold()).unwrap();
    let e = w
        .add_style(
            &Style::new()
                .italic()
                .fill_rgb(0xFF0000)
                .border(BorderStyle::Thin, None),
        )
        .unwrap();
    let f = w
        .add_style(
            &Style::new()
                .fill_rgb(0xFF0000)
                .italic()
                .border(BorderStyle::Thin, None),
        )
        .unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_ne!(a, d);
    assert_eq!(e, f);
    assert_eq!(w.add_style(&Style::new()).unwrap(), Default::default());
    // Same font, so one font entry for a, c and d.
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cell(0, 0, Cell::Int(1), a).unwrap();
    let bytes = w.finish().unwrap();
    let st = part(&bytes, "xl/styles.xml");
    assert_eq!(st.matches("<font>").count(), 3); // Normal, bold, italic
    assert_eq!(st.matches("<fill>").count(), 3); // none, gray125, red
    assert!(st.contains("<cellXfs count=\"5\">")); // Normal, a, c, d, e
    assert!(st.contains("formatCode=\"0.0\""));
    // 0.00 is built in.
    assert!(!st.contains("formatCode=\"0.00\""));
    assert!(st.contains("numFmtId=\"2\""));
}

#[test]
fn style_features_are_written() {
    let mut w = new(XlsxOptions::default());
    let st = Style::new()
        .bold()
        .italic()
        .strike()
        .underline(fetlar::write::xlsx::Underline::Double)
        .font_size(13.5)
        .font_name("Arial")
        .font_rgb(0x112233)
        .fill_rgb(0xFFEECC)
        .border(
            BorderStyle::Medium,
            Some(fetlar::write::xlsx::Color::rgb(0xFF0000)),
        )
        .align(fetlar::write::xlsx::HAlign::Right)
        .valign(fetlar::write::xlsx::VAlign::Top)
        .wrap()
        .indent(2)
        .rotation(45)
        .rtl();
    let id = w.add_style(&st).unwrap();
    let neg = w.add_style(&Style::new().rotation(-30)).unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cell(0, 0, Cell::Text("x"), id).unwrap();
    w.write_cell(0, 1, Cell::Text("y"), neg).unwrap();
    let bytes = w.finish().unwrap();
    let s = part(&bytes, "xl/styles.xml");
    for needle in [
        "<b/>",
        "<i/>",
        "<strike/>",
        "<u val=\"double\"/>",
        "<sz val=\"13.5\"/>",
        "<name val=\"Arial\"/>",
        "<color rgb=\"FF112233\"/>",
        "<fgColor rgb=\"FFFFEECC\"/>",
        "<left style=\"medium\"><color rgb=\"FFFF0000\"/></left>",
        "horizontal=\"right\"",
        "vertical=\"top\"",
        "wrapText=\"1\"",
        "indent=\"2\"",
        "textRotation=\"45\"",
        "readingOrder=\"2\"",
        "textRotation=\"120\"",
    ] {
        assert!(s.contains(needle), "{needle} in {s}");
    }
    read(bytes);
}

#[test]
fn named_styles() {
    let mut w = new(XlsxOptions::default());
    let title = w
        .add_named_style("Report title", &Style::new().bold().font_size(16.0))
        .unwrap();
    assert!(w.add_named_style("report TITLE", &Style::new()).is_err());
    let id = w
        .add_style(&Style::new().based_on(title).fill_rgb(0xCCCCCC))
        .unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cell(0, 0, Cell::Text("Q1"), id).unwrap();
    let bytes = w.finish().unwrap();
    let s = part(&bytes, "xl/styles.xml");
    assert!(s.contains("<cellStyle name=\"Report title\" xfId=\"1\"/>"));
    assert!(s.contains("<cellStyleXfs count=\"2\">"));
    // The cell format inherits the bold 16 pt font of the named style.
    assert!(s.contains("<sz val=\"16\"/>"));
    assert!(s.contains("xfId=\"1\""));
    read(bytes);
}

#[test]
fn sheet_features() {
    let mut w = new(XlsxOptions::default().compression(1));
    w.add_sheet(
        "Summary",
        SheetOptions::new()
            .freeze(1, 1)
            .column(Column::range(0, 0).width(20.0))
            .column(Column::range(2, 3).width(12.0).hidden())
            .tab_color(fetlar::write::xlsx::Color::rgb(0x00FF00))
            .hide_gridlines(),
    )
    .unwrap();
    w.set_row(0, RowOptions::new().height(30.0)).unwrap();
    w.write_cells([Cell::Text("Quarterly report")]).unwrap();
    w.set_row(1, RowOptions::new().hidden()).unwrap();
    w.write_cells([Cell::Text("hidden row")]).unwrap();
    w.write_cells([Cell::Text("Region"), Cell::Text("Q1")])
        .unwrap();
    w.set_row(5, RowOptions::new().height(40.0)).unwrap(); // no cells, written as an empty row
    w.write_cell(8, 0, Cell::Text("late"), Default::default())
        .unwrap();
    w.merge(r(0, 0, 0, 2)).unwrap();
    w.autofilter(r(2, 0, 8, 1)).unwrap();
    w.add_sheet("Hidden one", SheetOptions::new().state(SheetState::Hidden))
        .unwrap();
    w.write_cells([Cell::Text("secret")]).unwrap();
    w.add_sheet("Last", SheetOptions::new()).unwrap();
    let bytes = w.finish().unwrap();
    let s = part(&bytes, "xl/worksheets/sheet1.xml");
    for needle in [
        "<pane xSplit=\"1\" ySplit=\"1\" topLeftCell=\"B2\" activePane=\"bottomRight\" state=\"frozen\"/>",
        "<col min=\"1\" max=\"1\" width=\"20.7109375\" customWidth=\"1\"/>",
        "<col min=\"3\" max=\"4\" width=\"12.7109375\" hidden=\"1\" customWidth=\"1\"/>",
        "<row r=\"1\" ht=\"30\" customHeight=\"1\">",
        "<row r=\"2\" hidden=\"1\">",
        "<row r=\"6\" ht=\"40\" customHeight=\"1\"/>",
        "<mergeCell ref=\"A1:C1\"/>",
        "<autoFilter ref=\"A3:B9\"/>",
        "showGridLines=\"0\"",
        "<tabColor rgb=\"FF00FF00\"/>",
    ] {
        assert!(s.contains(needle), "{needle} in {s}");
    }
    let wb = part(&bytes, "xl/workbook.xml");
    assert!(wb.contains("state=\"hidden\""));
    assert!(wb.contains("_xlnm._FilterDatabase"));
    assert!(wb.contains("'Summary'!$A$3:$B$9"));
    let doc = read(bytes);
    // The hidden sheet and the empty one stay out of the reading.
    assert_eq!(doc.pages.len(), 1);
    assert!(!doc.to_text(&Default::default()).contains("hidden row"));
}

#[test]
fn merge_rules() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    assert!(w.merge(r(0, 0, 0, 0)).is_err());
    assert!(w
        .merge(Range {
            first_row: 2,
            first_col: 0,
            last_row: 1,
            last_col: 0
        })
        .is_err());
    assert!(w
        .merge(Range {
            first_row: 0,
            first_col: 0,
            last_row: 1_048_576,
            last_col: 1
        })
        .is_err());
    w.merge(r(0, 0, 1, 1)).unwrap();
    w.merge(r(5, 0, 6, 1)).unwrap();
    assert!(w.merge(r(1, 1, 3, 3)).is_err()); // overlaps the first at B2
    w.finish().unwrap();
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.merge(r(0, 0, 1, 1)).unwrap();
    w.merge(r(0, 2, 1, 3)).unwrap();
    w.merge(r(2, 0, 2, 3)).unwrap();
    w.finish().unwrap();
}

#[test]
fn needs_a_visible_sheet() {
    assert!(new(XlsxOptions::default()).finish().is_err());
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new().state(SheetState::Hidden))
        .unwrap();
    assert!(w.finish().is_err());
    let mut w = new(XlsxOptions::default());
    w.add_sheet("A", SheetOptions::new().state(SheetState::Hidden))
        .unwrap();
    w.add_sheet("B", SheetOptions::new()).unwrap();
    let bytes = w.finish().unwrap();
    let wb = part(&bytes, "xl/workbook.xml");
    assert!(wb.contains("activeTab=\"1\""));
    assert!(part(&bytes, "xl/worksheets/sheet2.xml").contains("tabSelected=\"1\""));
    assert!(!part(&bytes, "xl/worksheets/sheet1.xml").contains("tabSelected"));
}

#[test]
fn package_parts() {
    let mut w = new(XlsxOptions::default()
        .strings(StringMode::Shared)
        .properties(
            fetlar::write::xlsx::DocProperties::default()
                .title("T <1>")
                .author("Sara")
                .created(DateTime::parse("2026-03-01T10:20:30").unwrap()),
        ));
    w.add_sheet("A", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("x"), Cell::Text("x")]).unwrap();
    let bytes = w.finish().unwrap();
    let n = names(&bytes);
    for p in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/sharedStrings.xml",
        "xl/worksheets/sheet1.xml",
        "docProps/core.xml",
        "docProps/app.xml",
    ] {
        assert!(n.iter().any(|x| x == p), "{p} in {n:?}");
    }
    assert!(part(&bytes, "xl/sharedStrings.xml").contains("count=\"2\" uniqueCount=\"1\""));
    let core = part(&bytes, "docProps/core.xml");
    assert!(core.contains("<dc:title>T &lt;1&gt;</dc:title>"));
    assert!(core.contains("<dc:creator>Sara</dc:creator>"));
    assert!(core.contains("2026-03-01T10:20:30Z"));
    // Every part is well formed.
    for name in &n {
        let text = part(&bytes, name);
        roxmltree::Document::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[test]
fn output_is_deterministic() {
    let make = || {
        let mut w = new(XlsxOptions::default());
        w.add_sheet("S", SheetOptions::new()).unwrap();
        w.write_cells([Cell::Text("x"), Cell::Float(1.5)]).unwrap();
        w.finish().unwrap()
    };
    assert_eq!(make(), make());
}

#[test]
fn write_errors_poison() {
    struct Fail;
    impl std::io::Write for Fail {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut w = XlsxWriter::new(Fail, XlsxOptions::default()).unwrap();
    let mut err = w.add_sheet("S", SheetOptions::new()).err();
    for i in 0..200_000 {
        if err.is_some() {
            break;
        }
        if let Err(e) = w.write_cells([Cell::Int(i), Cell::Text("some text to fill the buffer")]) {
            err = Some(e);
        }
    }
    let e = err.expect("a write error");
    assert!(
        matches!(
            e,
            fetlar::Error::Io {
                kind: std::io::ErrorKind::BrokenPipe,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(w.write_cells([Cell::Int(1)]).is_err());
    assert!(w.finish().is_err());
}

#[test]
fn abandon_and_drop_write_nothing_more() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Int(1)]).unwrap();
    w.abandon();
}

#[test]
fn options_validate() {
    assert!(XlsxWriter::new(Vec::new(), XlsxOptions::default().compression(10)).is_err());
    let mut w = new(XlsxOptions::default());
    assert!(w.add_style(&Style::new().rotation(91)).is_err());
    assert!(w.add_style(&Style::new().num_format_id(5)).is_err());
    assert!(w.add_style(&Style::new().font_size(0.0)).is_err());
    assert!(w.write_cells([Cell::Int(1)]).is_err()); // no sheet
}

#[test]
fn many_rows_and_sheets() {
    let mut w = new(XlsxOptions::default());
    for s in 0..3 {
        w.add_sheet(&format!("Sheet {s}"), SheetOptions::new())
            .unwrap();
        for i in 0..2000 {
            w.write_cells([
                Cell::Int(i),
                Cell::Text("row"),
                Cell::Float(f64::from(i as i32) * 0.25),
            ])
            .unwrap();
        }
    }
    let doc = read(w.finish().unwrap());
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(rows(&doc, 2).len(), 2000);
}

#[test]
fn extras_are_written_and_wired() {
    use fetlar::write::xlsx::{
        Color, Compare, CondRule, Highlight, LinkTarget, PrintSetup, Table, Validation,
        ValidationKind,
    };
    let mut w = new(XlsxOptions::default());
    w.define_name("TaxRate", "Notes!$B$1").unwrap();
    assert!(w.define_name("taxrate", "x").is_err());
    for bad in ["A1", "R1C1", "has space", "TRUE", "false", "1abc", ""] {
        assert!(w.define_name(bad, "x").is_err(), "{bad}");
    }
    w.add_sheet(
        "Data",
        SheetOptions::new().outline_levels(2).print(
            PrintSetup::new()
                .landscape()
                .paper(9)
                .fit_width()
                .repeat_rows(0, 0)
                .area(r(0, 0, 11, 3))
                .header("&CTitle")
                .footer("&P of &N"),
        ),
    )
    .unwrap();
    w.add_table(
        Table::new(r(0, 0, 2, 1), "Orders", &["Item", "Qty"]).style("Table Style Medium 9"),
    )
    .unwrap();
    assert!(w
        .add_table(Table::new(r(0, 0, 2, 1), "orders", &["Item", "Qty"]))
        .is_err());
    assert!(w
        .add_table(Table::new(r(5, 0, 7, 1), "T2", &["Item"]))
        .is_err());
    assert!(w
        .add_table(Table::new(r(5, 0, 7, 1), "T3", &["x", "X"]))
        .is_err());
    assert!(w
        .add_table(Table::new(r(5, 0, 7, 1), "TRUE", &["x", "y"]))
        .is_err());
    w.write_cells(["Item", "Qty"].map(Cell::Text)).unwrap();
    w.set_row(1, RowOptions::new().outline_level(2).collapsed())
        .unwrap();
    w.write_cells([Cell::Text("a"), Cell::Int(5)]).unwrap();
    w.write_cells([Cell::Text("b"), Cell::Int(500)]).unwrap();
    w.add_hyperlink(
        0,
        0,
        LinkTarget::Url("https://example.com/a b?a=1&b=2&c=ä".into()),
    )
    .unwrap();
    w.add_hyperlink(
        0,
        1,
        LinkTarget::Cell {
            sheet: "Notes".into(),
            cell: "A1".into(),
        },
    )
    .unwrap();
    assert!(w
        .add_hyperlink(
            0,
            1,
            LinkTarget::Cell {
                sheet: "Notes".into(),
                cell: "zz".into()
            }
        )
        .is_err());
    w.add_comment(1, 1, "check <this>").unwrap();
    assert!(w.add_comment(1, 1, "again").is_err());
    w.add_validation(Validation::new(
        r(5, 1, 5, 1),
        ValidationKind::List(vec!["Open".into(), "Closed".into()]),
    ))
    .unwrap();
    assert!(w
        .add_validation(Validation::new(
            r(5, 1, 5, 1),
            ValidationKind::List(vec!["a,b".into()])
        ))
        .is_err());
    assert!(w
        .add_validation(Validation::new(
            r(5, 1, 5, 1),
            ValidationKind::Whole { min: 5, max: 1 }
        ))
        .is_err());
    w.add_conditional_format(
        r(1, 1, 2, 1),
        CondRule::Cell {
            compare: Compare::Greater,
            value: "100".into(),
            value2: None,
            highlight: Highlight::new()
                .font_color(Color::rgb(0x9C0006))
                .fill(Color::rgb(0xFFC7CE)),
        },
    )
    .unwrap();
    assert!(w
        .add_conditional_format(r(1, 1, 2, 1), CondRule::ColorScale(vec![Color::RED]))
        .is_err());
    w.add_sheet("Notes", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("x")]).unwrap();
    let bytes = w.finish().unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<row r=\"2\" outlineLevel=\"2\" collapsed=\"1\">"));
    assert!(sheet.contains("outlineLevelRow=\"2\""));
    assert!(
        sheet.contains("<pageSetup paperSize=\"9\" fitToHeight=\"0\" orientation=\"landscape\"/>")
    );
    assert!(sheet.contains("<oddFooter>&amp;P of &amp;N</oddFooter>"));
    assert!(sheet.contains("<hyperlink ref=\"B1\" location=\"'Notes'!A1\""));
    assert!(sheet.contains("<tablePart r:id=\"rId4\"/>"));
    let rels = part(&bytes, "xl/worksheets/_rels/sheet1.xml.rels");
    assert!(rels.contains(
        "Target=\"https://example.com/a%20b?a=1&amp;b=2&amp;c=%C3%A4\" TargetMode=\"External\""
    ));
    assert!(rels.contains("Target=\"../tables/table1.xml\""));
    assert!(part(&bytes, "xl/comments1.xml").contains("check &lt;this&gt;"));
    assert!(part(&bytes, "xl/drawings/vmlDrawing1.vml")
        .contains("<x:Row>1</x:Row><x:Column>1</x:Column>"));
    assert!(part(&bytes, "xl/tables/table1.xml").contains("name=\"TableStyleMedium9\""));
    let wb = part(&bytes, "xl/workbook.xml");
    assert!(wb.contains("<definedName name=\"TaxRate\">Notes!$B$1</definedName>"));
    assert!(wb.contains("'Data'!$A$1:$D$12"));
    assert!(wb.contains("'Data'!$1:$1"));
    assert!(part(&bytes, "xl/styles.xml").contains("<dxfs count=\"1\">"));
    let ct = part(&bytes, "[Content_Types].xml");
    assert!(
        ct.contains("Extension=\"vml\"")
            && ct.contains("/xl/tables/table1.xml")
            && ct.contains("/xl/comments1.xml")
    );
    for name in names(&bytes) {
        if name.ends_with(".xml") || name.ends_with(".rels") || name.ends_with(".vml") {
            roxmltree::Document::parse(&part(&bytes, &name))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    read(bytes);
}

#[test]
fn table_header_cells_must_match() {
    use fetlar::write::xlsx::Table;
    let table = |w: &mut XlsxWriter<Vec<u8>>| {
        w.add_table(Table::new(r(0, 0, 2, 2), "T", &["1", "2", "3"]))
            .unwrap();
    };
    // Numbers where the names are text: refused (Excel would repair the file).
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    table(&mut w);
    assert!(w
        .write_cells([Cell::Int(1), Cell::Int(2), Cell::Int(3)])
        .is_err());
    w.write_cells(["1", "2", "3"].map(Cell::Text)).unwrap();
    w.write_cells([Cell::Int(1), Cell::Int(2), Cell::Int(3)])
        .unwrap();
    w.write_cells([Cell::Int(1), Cell::Int(2), Cell::Int(3)])
        .unwrap();
    w.finish().unwrap();
    // Wrong text, an empty cell and a skipped header cell.
    for header in [
        vec![Cell::Text("1"), Cell::Text("x"), Cell::Text("3")],
        vec![Cell::Text("1"), Cell::Empty, Cell::Text("3")],
    ] {
        let mut w = new(XlsxOptions::default());
        w.add_sheet("S", SheetOptions::new()).unwrap();
        table(&mut w);
        assert!(w.write_cells(header).is_err());
    }
    // Never written, or only partly: the sheet can't end.
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    table(&mut w);
    w.write_cells(["1", "2"].map(Cell::Text)).unwrap();
    let e = w.finish().unwrap_err().to_string();
    assert!(e.contains("header cell for column \"3\""), "{e}");
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    table(&mut w);
    assert!(w.finish().is_err());
    // A table can't be added once its header row has started.
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells(["1", "2", "3"].map(Cell::Text)).unwrap();
    assert!(w
        .add_table(Table::new(r(0, 0, 2, 2), "T", &["1", "2", "3"]))
        .is_err());
}

#[test]
fn tables_merges_and_filters_do_not_overlap() {
    use fetlar::write::xlsx::Table;
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.merge(r(1, 0, 1, 1)).unwrap();
    // Duplicate and overlapping merges are errors you can recover from.
    assert!(w.merge(r(1, 0, 1, 1)).is_err());
    assert!(w.merge(r(0, 1, 2, 2)).is_err());
    w.merge(r(3, 0, 3, 1)).unwrap();
    assert!(w
        .add_table(Table::new(r(0, 0, 5, 2), "T", &["a", "b", "c"]))
        .is_err());
    w.autofilter(r(0, 5, 4, 6)).unwrap();
    assert!(w
        .add_table(Table::new(r(0, 6, 5, 7), "T", &["a", "b"]))
        .is_err());
    w.add_table(Table::new(r(10, 0, 12, 1), "T", &["a", "b"]))
        .unwrap();
    assert!(w.merge(r(11, 0, 11, 1)).is_err());
    assert!(w.autofilter(r(9, 0, 12, 0)).is_err());
    w.write_cells([Cell::Text("x")]).unwrap();
    w.skip_rows(9).unwrap();
    w.write_cells(["a", "b"].map(Cell::Text)).unwrap();
    w.finish().unwrap();
}

#[test]
fn custom_format_limit_is_an_error() {
    let mut w = new(XlsxOptions::default());
    let mut made = 0;
    let mut failed = None;
    for i in 0..400 {
        match w.add_style(&Style::new().num_format(&format!("0.00\"u{i}\""))) {
            Ok(_) => made += 1,
            Err(e) => {
                failed = Some(e.to_string());
                break;
            }
        }
    }
    assert_eq!(made, 206);
    assert!(failed.unwrap().contains("custom number formats"));
}

#[test]
fn names_clash_the_way_excel_compares_them() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("Straße", SheetOptions::new()).unwrap();
    assert!(w.add_sheet("STRASSE", SheetOptions::new()).is_err());
    assert!(w.add_sheet("Strasse", SheetOptions::new()).is_err());
    w.add_sheet("İstanbul", SheetOptions::new()).unwrap();
    w.add_sheet("istanbul", SheetOptions::new()).unwrap();
    let mut w = new(XlsxOptions::default());
    w.add_sheet("Strasse", SheetOptions::new()).unwrap();
    assert!(w.add_sheet("STRAẞE", SheetOptions::new()).is_err());
}

#[test]
fn formulas_get_future_prefixes_and_escapes() {
    let f = |formula, cached| Cell::Formula { formula, cached };
    for future in [true, false] {
        let mut w = new(XlsxOptions::default().future_functions(future));
        w.add_sheet("S", SheetOptions::new()).unwrap();
        w.write_cells([
            f("XLOOKUP(1,A:A,B:B)", Cached::Int(5)),
            f("\"_x0041_\"&\"\r\nx\"", Cached::Text("_x0041_")),
            f("1/0", Cached::Error("#DIV/0!")),
            f("1/3", Cached::Float(1.0 / 3.0)),
        ])
        .unwrap();
        assert!(w
            .write_cells([f("1/0", Cached::Error("#DIV/ZERO"))])
            .is_err());
        let bytes = w.finish().unwrap();
        let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
        assert_eq!(sheet.contains("<f>_xlfn.XLOOKUP("), future);
        assert!(
            sheet.contains("<f>\"_x005F_x0041_\"&amp;\"\nx\"</f><v>_x005F_x0041_</v>"),
            "{sheet}"
        );
        assert!(sheet.contains("t=\"e\"><f>1/0</f><v>#DIV/0!</v>"));
        assert!(sheet.contains("<v>0.3333333333333333</v>"));
    }
}

#[test]
fn subnormal_numbers_are_zero() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    w.write_cells([
        Cell::Float(5e-324),
        Cell::Number("1e-320"),
        Cell::Float(1e-300),
    ])
    .unwrap();
    let sheet = part(&w.finish().unwrap(), "xl/worksheets/sheet1.xml");
    assert!(sheet
        .contains("<c r=\"A1\"><v>0</v></c><c r=\"B1\"><v>0</v></c><c r=\"C1\"><v>1e-300</v></c>"));
}

#[test]
fn foreign_styles_are_refused() {
    let mut a = new(XlsxOptions::default());
    let mut b = new(XlsxOptions::default());
    let id = a.add_style(&Style::new().bold()).unwrap();
    b.add_sheet("S", SheetOptions::new()).unwrap();
    assert!(b.write_cell(0, 0, Cell::Int(1), id).is_err());
    b.write_cell(0, 0, Cell::Int(1), Default::default())
        .unwrap();
}

#[test]
fn many_comments_get_their_own_shape_ids() {
    let mut w = new(XlsxOptions::default().comment_author("Sara"));
    for name in ["A", "B"] {
        w.add_sheet(name, SheetOptions::new()).unwrap();
        for i in 0..1100 {
            w.write_cell(i, 0, Cell::Int(i64::from(i)), Default::default())
                .unwrap();
            w.add_comment(i, 0, "note").unwrap();
        }
    }
    let bytes = w.finish().unwrap();
    let vml = part(&bytes, "xl/drawings/vmlDrawing1.vml");
    assert!(vml.contains("data=\"1,2\""));
    let ids = |v: &str| -> Vec<String> {
        v.split("<v:shape id=\"")
            .skip(1)
            .map(|x| x.split('"').next().unwrap().to_string())
            .collect()
    };
    let (a, b) = (ids(&vml), ids(&part(&bytes, "xl/drawings/vmlDrawing2.vml")));
    let mut all: Vec<&String> = a.iter().chain(&b).collect();
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!(n, 2200);
    assert_eq!(all.len(), 2200);
    assert!(part(&bytes, "xl/comments1.xml").contains("<author>Sara</author>"));
}

#[test]
fn text_error_names_the_cell() {
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new()).unwrap();
    let long = "x".repeat(32_768);
    let e = w
        .write_cell(4, 2, Cell::Text(&long), Default::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("C5") && e.contains("32768"), "{e}");
}

#[test]
fn page_breaks_are_zero_based() {
    use fetlar::write::xlsx::PrintSetup;
    let mut p = PrintSetup::new();
    p.row_breaks = vec![5];
    p.col_breaks = vec![1];
    let mut w = new(XlsxOptions::default());
    w.add_sheet("S", SheetOptions::new().print(p)).unwrap();
    w.write_cells([Cell::Int(1)]).unwrap();
    let s = part(&w.finish().unwrap(), "xl/worksheets/sheet1.xml");
    assert!(s.contains("<rowBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"6\""));
    assert!(s.contains("<colBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"2\""));
}

#[test]
fn io_error_prints_nothing_and_second_failure_is_quiet() {
    struct Fail(usize);
    impl std::io::Write for Fail {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
            }
            self.0 -= 1;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for allowed in [0, 3, 10, 40] {
        let mut w = XlsxWriter::new(Fail(allowed), XlsxOptions::default()).unwrap();
        let _ = w.add_sheet("S", SheetOptions::new());
        let _ = w.write_cells([Cell::Int(1)]);
        assert!(w.finish().is_err());
    }
}

#[test]
fn no_zip64_entries_unless_asked() {
    for large in [false, true] {
        let mut w = new(XlsxOptions::default()
            .strings(StringMode::Shared)
            .large_file(large));
        w.add_sheet("Data", SheetOptions::new()).unwrap();
        w.write_cells([Cell::Text("a"), Cell::Int(1)]).unwrap();
        let bytes = w.finish().unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut any = false;
        for i in 0..z.len() {
            let f = z.by_index(i).unwrap();
            any |= f
                .extra_data()
                .unwrap_or_default()
                .windows(2)
                .any(|w| w == [1, 0]);
        }
        assert_eq!(any, large, "large_file = {large}");
        assert_eq!(read(bytes).pages.len(), 1);
    }
}
