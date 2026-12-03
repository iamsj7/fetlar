//! Pictures and charts of the XLSX writer: the package is well formed, every part has a content type and
//! every relationship a target.
#![allow(clippy::unwrap_used)]

use fetlar::write::docx::Image;
use fetlar::write::xlsx::{
    Chart, ChartKind, ChartSeries, Legend, Picture, Placement, SheetOptions, Stacking,
    WidthTracker, XlsxOptions, XlsxWriter,
};
use fetlar::write::Cell;
use std::collections::HashMap;
use std::io::Read;

fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend_from_slice(&40u32.to_be_bytes());
    b.extend_from_slice(&20u32.to_be_bytes());
    b.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn parts(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut v = Vec::new();
        f.read_to_end(&mut v).unwrap();
        out.insert(String::from_utf8_lossy(f.name_raw()).into_owned(), v);
    }
    out
}

fn workbook() -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    for (m, v) in [("Jan", 1.5), ("Feb", 2.5), ("Mar", 4.0)] {
        w.write_cells([Cell::Text(m), Cell::Float(v)]).unwrap();
    }
    let img = Image::from_bytes(png()).unwrap();
    w.add_picture(
        Picture::new(img.clone(), Placement::at("D2").unwrap().width_px(80)).alt("A picture"),
    )
    .unwrap();
    w.add_picture(Picture::new(
        img,
        Placement::at("D8").unwrap().to("F12").unwrap(),
    ))
    .unwrap();
    // Charts of every kind, one reading a sheet that comes later.
    for kind in [
        ChartKind::Bar,
        ChartKind::Column,
        ChartKind::Line,
        ChartKind::Pie,
        ChartKind::Scatter,
        ChartKind::Area,
    ] {
        w.add_chart(
            Chart::new(kind, Placement::at("H2").unwrap())
                .title("Sales")
                .legend(Legend::Bottom)
                .series(
                    ChartSeries::new("Data!B1:B3")
                        .name("Sales")
                        .categories("Data!A1:A3"),
                ),
        )
        .unwrap();
    }
    w.add_chart(
        Chart::new(ChartKind::Column, Placement::at("H20").unwrap())
            .stacking(Stacking::Stacked)
            .series(ChartSeries::new("'Later'!A1:A2"))
            .series(ChartSeries::new("'Later'!B1:B2")),
    )
    .unwrap();
    w.add_sheet("Later", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Int(1), Cell::Int(2)]).unwrap();
    w.write_cells([Cell::Int(3), Cell::Int(4)]).unwrap();
    w.finish().unwrap()
}

#[test]
fn the_package_is_well_formed_and_complete() {
    let ps = parts(&workbook());
    // Every XML part parses.
    for (name, bytes) in &ps {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            roxmltree::Document::parse(std::str::from_utf8(bytes).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    // Every part has a content type: an override, or the default of its extension.
    let ct = String::from_utf8(ps["[Content_Types].xml"].clone()).unwrap();
    let doc = roxmltree::Document::parse(&ct).unwrap();
    let overrides: Vec<&str> = doc
        .descendants()
        .filter(|n| n.has_tag_name("Override"))
        .filter_map(|n| n.attribute("PartName"))
        .collect();
    let defaults: Vec<&str> = doc
        .descendants()
        .filter(|n| n.has_tag_name("Default"))
        .filter_map(|n| n.attribute("Extension"))
        .collect();
    for name in ps.keys().filter(|n| *n != "[Content_Types].xml") {
        let ext = name.rsplit('.').next().unwrap();
        assert!(
            overrides.contains(&format!("/{name}").as_str()) || defaults.contains(&ext),
            "{name} has no content type"
        );
    }
    for o in &overrides {
        assert!(
            ps.contains_key(o.trim_start_matches('/')),
            "{o} is not in the package"
        );
    }
    // Every relationship points at a part that exists.
    for (name, bytes) in &ps {
        if !name.ends_with(".rels") {
            continue;
        }
        let dir = name
            .replace("_rels/", "")
            .trim_end_matches(".rels")
            .rsplit_once('/')
            .map_or(String::new(), |(d, _)| d.to_string());
        let doc = roxmltree::Document::parse(std::str::from_utf8(bytes).unwrap()).unwrap();
        for r in doc.descendants().filter(|n| n.has_tag_name("Relationship")) {
            if r.attribute("TargetMode") == Some("External") {
                continue;
            }
            let t = r.attribute("Target").unwrap();
            let mut path: Vec<&str> = if t.starts_with('/') {
                Vec::new()
            } else {
                dir.split('/').filter(|s| !s.is_empty()).collect()
            };
            for seg in t.split('/') {
                match seg {
                    ".." => {
                        path.pop();
                    }
                    "." | "" => {}
                    s => path.push(s),
                }
            }
            assert!(ps.contains_key(&path.join("/")), "{name}: {t}");
        }
    }
    // Two pictures of the same image are one media part; seven charts.
    assert_eq!(ps.keys().filter(|n| n.starts_with("xl/media/")).count(), 1);
    assert_eq!(ps.keys().filter(|n| n.starts_with("xl/charts/")).count(), 7);
    // The drawing comes before the table and legacy parts in the sheet, after the page margins.
    let sheet = String::from_utf8(ps["xl/worksheets/sheet1.xml"].clone()).unwrap();
    assert!(sheet.find("<pageMargins").unwrap() < sheet.find("<drawing ").unwrap());
}

#[test]
fn a_chart_that_reads_a_missing_sheet_fails_when_the_workbook_is_finished() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Int(1)]).unwrap();
    // A sheet that may still come later is accepted ...
    w.add_chart(
        Chart::new(ChartKind::Line, Placement::at("C2").unwrap())
            .series(ChartSeries::new("Nope!A1:A3")),
    )
    .unwrap();
    // ... and found missing at the end.
    let err = w.finish().unwrap_err().to_string();
    assert!(err.contains("Nope"), "{err}");
    // Sheet names compare ignoring case, as Excel does.
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Int(1)]).unwrap();
    w.add_chart(
        Chart::new(ChartKind::Line, Placement::at("C2").unwrap())
            .series(ChartSeries::new("data!A1:A3")),
    )
    .unwrap();
    w.finish().unwrap();
}

#[test]
fn bad_pictures_and_charts_are_errors() {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    // No sheet yet.
    let img = Image::from_bytes(png()).unwrap();
    assert!(w
        .add_picture(Picture::new(img.clone(), Placement::at("A1").unwrap()))
        .is_err());
    w.add_sheet("Data", SheetOptions::new()).unwrap();
    // A BMP is not written.
    let mut bmp = vec![0u8; 30];
    bmp[0] = b'B';
    bmp[1] = b'M';
    bmp[18] = 4;
    bmp[22] = 4;
    let bmp = Image::from_bytes(bmp).unwrap();
    assert!(w
        .add_picture(Picture::new(bmp, Placement::at("A1").unwrap()))
        .is_err());
    assert!(Placement::at("A1:B2").is_err());
    assert!(w
        .add_picture(Picture::new(img, Placement::at("A1").unwrap().width_px(0)))
        .is_err());
    for chart in [
        Chart::new(ChartKind::Pie, Placement::at("A1").unwrap()),
        Chart::new(ChartKind::Line, Placement::at("A1").unwrap())
            .series(ChartSeries::new("Data!A1:B2")),
    ] {
        assert!(w.add_chart(chart).is_err());
    }
}

#[test]
fn widths_come_from_what_cells_show() {
    let mut t = WidthTracker::new();
    for text in ["id", "a long name here", "x"] {
        t.add_text(0, text, false);
    }
    t.add_cell(1, &Cell::Number("0.256"), Some("0.0%"), false);
    assert!(t.width(0).unwrap() > 12.0);
    // "25.6%" is shorter than the minimum, so the minimum holds.
    assert_eq!(t.width(1), Some(fetlar::write::xlsx::AUTO_MIN));
}
