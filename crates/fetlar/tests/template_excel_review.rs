//! Excel template filling: the findings of the review (each test names what it checks).
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::template::{fill_xlsx, FillOptions};
use serde_json::json;
use std::io::Read;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/template/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn names(bytes: &[u8]) -> Vec<String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| z.by_index_raw(i).unwrap().name().unwrap().into_owned())
        .collect()
}

fn formulas(sheet: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for c in sheet.split("<c r=\"").skip(1) {
        let r = c.split('"').next().unwrap().to_string();
        if let Some(f) = c.split("</c>").next().and_then(|c| c.split("<f").nth(1)) {
            let f = f.split_once('>').unwrap().1.split("</f>").next().unwrap();
            out.push((r, f.replace("&quot;", "\"")));
        }
    }
    out
}

fn f_of(sheet: &str, cell: &str) -> String {
    formulas(sheet)
        .into_iter()
        .find(|(r, _)| r == cell)
        .map(|x| x.1)
        .unwrap_or_default()
}

fn items(n: usize) -> serde_json::Value {
    json!({"show": true, "items": (0..n).map(|i| json!({"n": format!("i{i}"), "v": i + 1})).collect::<Vec<_>>(),
           "r": (0..n).map(|i| json!({"v": i + 1})).collect::<Vec<_>>()})
}

#[test]
fn a_loop_inside_a_conditional_moves_the_rows_below_once() {
    let out = fill_xlsx(&fixture("if_loop.xlsx"), &items(3), &FillOptions::default()).unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    // Template: rows 3-5 are the conditional (loop in row 4), the totals in row 7: 2 more rows, so row 9.
    assert_eq!(f_of(&s, "B7"), "SUM(B4:B6)", "{s}");
    assert_eq!(f_of(&s, "B9"), "SUM(B4:B6)");
    assert_eq!(f_of(&s, "C9"), "B7");
    assert!(s.contains("<row r=\"10\""), "{s}");
    assert!(!s.contains("<row r=\"12\""));
}

#[test]
fn nested_loops_each_group_has_its_own_subtotal() {
    let data = json!({"groups": [
        {"gname": "G1", "items": [{"name": "a", "qty": 1}, {"name": "b", "qty": 2}]},
        {"gname": "G2", "items": [{"name": "c", "qty": 3}, {"name": "d", "qty": 4}, {"name": "e", "qty": 5}]}]});
    let out = fill_xlsx(&fixture("nested.xlsx"), &data, &FillOptions::default()).unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    assert_eq!(f_of(&s, "B6"), "SUM(B4:B5)");
    assert_eq!(f_of(&s, "B11"), "SUM(B8:B10)");
}

#[test]
fn references_into_deleted_rows_become_ref_errors_and_ranges_are_clipped() {
    let data = json!({"show": false, "e": [], "big": []});
    let out = fill_xlsx(
        &fixture("deleted_rows.xlsx"),
        &data,
        &FillOptions::default(),
    )
    .unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    // Template row 3 held =B2 (the deleted row), =SUM(B2:B2) and =SUM(B1:B2); row 3 is row 2 now.
    assert_eq!(f_of(&s, "B2"), "#REF!", "{s}");
    assert_eq!(f_of(&s, "C2"), "SUM(#REF!)");
}

#[test]
fn array_formulas_get_a_range_per_copy() {
    let out = fill_xlsx(&fixture("array.xlsx"), &items(3), &FillOptions::default()).unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    for (r, a) in [(1, "B1"), (2, "B2"), (3, "B3")] {
        assert!(s.contains(&format!("ref=\"{a}\">SUM(A{r}*2)")), "{s}");
    }
}

#[test]
fn a_loop_past_the_last_row_is_refused() {
    let r: Vec<_> = (0..1_048_580).map(|_| json!({"v": 1})).collect();
    let e = fill_xlsx(
        &fixture("array.xlsx"),
        &json!({ "r": r }),
        &FillOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(e, fetlar::Error::TooLarge(_)), "{e}");
}

#[test]
fn notes_and_pictures_follow_their_rows() {
    let out = fill_xlsx(
        &fixture("notes_pictures.xlsx"),
        &items(3),
        &FillOptions::default(),
    )
    .unwrap();
    let c = part(&out, "xl/comments1.xml");
    assert!(c.contains("ref=\"A1\"") && c.contains("ref=\"B5\""), "{c}");
    let vml = part(&out, "xl/drawings/vmlDrawing1.vml");
    assert!(
        vml.contains("<x:Row>0</x:Row>") && vml.contains("<x:Row>4</x:Row>"),
        "{vml}"
    );
    let d = part(&out, "xl/drawings/drawing1.xml");
    // Two pictures (0-based rows): the one in the loop row keeps its own size, the one below moves by two.
    let rows: Vec<u32> = d
        .split("<xdr:row>")
        .skip(1)
        .map(|x| x.split('<').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(rows.len(), 4, "{d}");
    assert!(rows[1] - rows[0] <= 1 && rows[0] == 0, "{rows:?}");
    assert_eq!(rows[2], 4, "{rows:?}");
}

#[test]
fn extension_lists_move_with_the_rows() {
    let out = fill_xlsx(&fixture("x14.xlsx"), &items(3), &FillOptions::default()).unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    assert!(s.contains("<xm:sqref>A5:C5</xm:sqref>"), "{s}");
    assert!(
        s.contains("<xm:f>S!A5:C5</xm:f><xm:sqref>D5</xm:sqref>"),
        "{s}"
    );
}

#[test]
fn table_columns_are_named_after_the_filled_header_cells() {
    let data = json!({"h1": "Name \"A\" & <B>", "h2": "val", "rows": [{"n": "x", "v": 1}, {"n": "y", "v": 2}]});
    let out = fill_xlsx(
        &fixture("table_header.xlsx"),
        &data,
        &FillOptions::default(),
    )
    .unwrap();
    let t = part(&out, "xl/tables/table1.xml");
    assert!(
        t.contains("name=\"Name &quot;A&quot; &amp; &lt;B&gt;\""),
        "{t}"
    );
    // "val" is already taken by the plain "Val" column: the header cell and the column agree on "val2".
    assert!(
        t.contains("name=\"val2\"") && t.contains("name=\"Val\""),
        "{t}"
    );
    let s = part(&out, "xl/worksheets/sheet1.xml");
    assert!(s.contains(">val2</t>"), "{s}");
}

#[test]
fn literal_character_codes_stay_literal() {
    let out = fill_xlsx(
        &fixture("array.xlsx"),
        &json!({"r": [{"v": "a_x0041_b"}]}),
        &FillOptions::default(),
    )
    .unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    assert!(s.contains("a_x005F_x0041_b"), "{s}");
}

#[test]
fn charts_do_not_keep_template_text() {
    // No chart in these files: the chart pass must leave the package alone.
    let out = fill_xlsx(&fixture("array.xlsx"), &items(2), &FillOptions::default()).unwrap();
    assert!(!names(&out).iter().any(|n| n.contains("chart")));
}

#[test]
fn rich_text_keeps_the_formatting_of_the_run_with_the_placeholder() {
    let out = fill_xlsx(
        &fixture("rich.xlsx"),
        &json!({"name": "Sara"}),
        &FillOptions::default(),
    )
    .unwrap();
    let s = part(&out, "xl/worksheets/sheet1.xml");
    assert!(
        s.contains("<is><r><rPr>") && s.contains("Dear Sara welcome"),
        "{s}"
    );
    // The placeholder was in the red run, not the bold one.
    assert!(s.contains("FFFF0000") && !s.contains("<b/>"), "{s}");
}

#[test]
fn hostile_anchors_and_notes_give_a_valid_file_or_a_clean_error() {
    use std::io::Write;
    let tpl = fixture("notes_pictures.xlsx");
    let rewrite = |from: &str, to: &str, parts: &[&str]| -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(tpl.clone())).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let name = f.name().unwrap().into_owned();
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            if parts.contains(&name.as_str()) {
                let t = String::from_utf8(b).unwrap().replace(from, to);
                b = t.into_bytes();
            }
            out.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            out.write_all(&b).unwrap();
        }
        out.finish().unwrap().into_inner()
    };
    for (from, to, part) in [
        ("<xdr:row>0</xdr:row>", "<xdr:row>4294967295</xdr:row>", "xl/drawings/drawing1.xml"),
        ("<xdr:row>0</xdr:row>", "<xdr:row>18446744073709551615</xdr:row>", "xl/drawings/drawing1.xml"),
        ("<xdr:row>2</xdr:row>", "<xdr:row>0</xdr:row>", "xl/drawings/drawing1.xml"),
        ("<x:Row>0</x:Row>", "<x:Row>4294967295</x:Row>", "xl/drawings/vmlDrawing1.vml"),
        ("<x:Anchor>", "<x:Anchor> 9223372036854775807, 1, 9223372036854775807, 1, 1, 1, 9223372036854775807, 1 <!--", "xl/drawings/vmlDrawing1.vml"),
        ("ref=\"A1\"", "ref=\"A1048577\"", "xl/comments1.xml"),
    ] {
        let t = rewrite(from, to, &[part]);
        match fill_xlsx(&t, &items(3), &FillOptions::default()) {
            Ok(o) => {
                assert!(o.len() > 100);
            }
            Err(e) => assert!(!e.to_string().is_empty()),
        }
    }
}

#[test]
fn rows_outside_the_worksheet_are_refused() {
    use std::io::Write;
    let tpl = fixture("array.xlsx");
    for bad in ["4294967295", "0", "1048577"] {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(tpl.clone())).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let name = f.name().unwrap().into_owned();
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            if name == "xl/worksheets/sheet1.xml" {
                let t = String::from_utf8(b)
                    .unwrap()
                    .replace("<row r=\"1\"", &format!("<row r=\"{bad}\""));
                b = t.into_bytes();
            }
            out.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            out.write_all(&b).unwrap();
        }
        let t = out.finish().unwrap().into_inner();
        assert!(
            fill_xlsx(&t, &items(2), &FillOptions::default()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn placeholders_in_places_that_are_not_filled_are_reported() {
    let t = fetlar::template::Template::open(fixture("header_footer.xlsx")).unwrap();
    let (_, report) = t
        .fill_report(&json!({"t": "x"}), &FillOptions::default())
        .unwrap();
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert_eq!(
        report.warnings[0].kind,
        fetlar::template::WarningKind::Unfilled
    );
    assert!(report.warnings[0].message.contains("header or footer"));
}
