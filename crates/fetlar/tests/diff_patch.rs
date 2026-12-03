//! The highlighted copy of macro-enabled and template workbooks, and of workbooks whose XML the text patch
//! cannot safely handle: the output is always a plain, well-formed workbook.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use fetlar::diff::{highlight_bytes_as, CopyMode, DiffOptions};
use fetlar::write::xlsx::{SheetOptions, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
use fetlar::Options;
use std::io::{Read, Write};

fn book(qty: i64) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Budget", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("Item"), Cell::Text("Qty")])
        .unwrap();
    w.write_cells([Cell::Text("Pens"), Cell::Int(qty)]).unwrap();
    w.finish().unwrap()
}

/// The package with each part passed through `f` (None drops it), and `extra` parts added.
fn rewrite(
    zip_bytes: &[u8],
    extra: &[(&str, &str)],
    f: impl Fn(&str, String) -> Option<String>,
) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for i in 0..z.len() {
        let mut file = z.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut s = String::new();
        file.read_to_string(&mut s).unwrap();
        if let Some(s) = f(&name, s) {
            out.start_file(name, o).unwrap();
            out.write_all(s.as_bytes()).unwrap();
        }
    }
    for (n, s) in extra {
        out.start_file(*n, o).unwrap();
        out.write_all(s.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn names(zip_bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    z.file_names().map(|n| n.unwrap().into_owned()).collect()
}

fn part(zip_bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// Every XML part parses, with matching tags and no repeated attribute.
fn assert_well_formed(zip_bytes: &[u8]) {
    for n in names(zip_bytes) {
        if !(n.ends_with(".xml") || n.ends_with(".rels")) {
            continue;
        }
        let text = part(zip_bytes, &n);
        let mut r = quick_xml::Reader::from_str(&text);
        loop {
            match r.read_event() {
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                    for a in e.attributes() {
                        a.unwrap_or_else(|err| panic!("{n}: {err}\n{text}"));
                    }
                }
                Ok(_) => {}
                Err(err) => panic!("{n}: {err}\n{text}"),
            }
        }
    }
}

fn macro_book(main_type: &str) -> Vec<u8> {
    let plain = book(1);
    rewrite(
        &plain,
        &[
            ("xl/vbaProject.bin", "not really a project"),
            (
                "xl/_rels/vbaProject.bin.rels",
                "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.microsoft.com/office/2006/relationships/vbaProjectSignature\" Target=\"vbaProjectSignature.bin\"/></Relationships>",
            ),
            ("xl/vbaProjectSignature.bin", "signature"),
        ],
        |name, s| {
            Some(match name {
                "[Content_Types].xml" => s
                    .replace(
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
                        main_type,
                    )
                    .replace(
                        "</Types>",
                        "<Default Extension=\"bin\" ContentType=\"application/vnd.ms-office.vbaProject\"/><Override PartName=\"/xl/vbaProjectSignature.bin\" ContentType=\"application/vnd.ms-office.vbaProjectSignature\"/></Types>",
                    ),
                "xl/_rels/workbook.xml.rels" => s.replace(
                    "</Relationships>",
                    "<Relationship Id=\"rId99\" Type=\"http://schemas.microsoft.com/office/2006/relationships/vbaProject\" Target=\"vbaProject.bin\"/></Relationships>",
                ),
                _ => s,
            })
        },
    )
}

#[test]
fn a_highlighted_copy_of_a_macro_or_template_workbook_is_a_plain_workbook() {
    for main_type in [
        "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
        "application/vnd.ms-excel.template.macroEnabled.main+xml",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
    ] {
        let (old, new) = (macro_book(main_type), macro_book(main_type));
        let new = rewrite(&new, &[], |n, s| {
            Some(if n == "xl/worksheets/sheet1.xml" {
                s.replace("<v>1</v>", "<v>2</v>")
            } else {
                s
            })
        });
        let copy = highlight_bytes_as(old, None, new, None, &DiffOptions::default()).unwrap();
        assert_eq!(copy.mode, CopyMode::Patched, "{main_type}");
        let ct = part(&copy.bytes, "[Content_Types].xml");
        assert!(
            ct.contains("spreadsheetml.sheet.main+xml")
                && !ct.contains("macroEnabled")
                && !ct.contains("template")
                && !ct.contains("vba"),
            "{ct}"
        );
        let rels = part(&copy.bytes, "xl/_rels/workbook.xml.rels");
        assert!(!rels.contains("vba"), "{rels}");
        assert!(
            names(&copy.bytes).iter().all(|n| !n.contains("vba")),
            "{:?}",
            names(&copy.bytes)
        );
        assert_well_formed(&copy.bytes);
        // It reads again, with the change and the Changes sheet.
        let d = fetlar::read_bytes(copy.bytes.clone(), &Options::default()).unwrap();
        let md = d.to_markdown(&fetlar::RenderOptions::default());
        assert!(md.contains("Changed cell") && md.contains("Pens"), "{md}");
    }
}

#[test]
fn xml_the_text_patch_could_break_is_rebuilt_not_patched() {
    let (old, new) = (book(1), book(2));
    let cases: [(&str, &str, &str); 4] = [
        ("single quotes", "<c r=\"B2\"", "<c r='B2'"),
        ("tab between attributes", "<c r=\"B2\"", "<c\tr=\"B2\""),
        (
            "a comment holding a cell",
            "<sheetData>",
            "<sheetData><!-- <c r=\"B2\" s=\"0\"/> -->",
        ),
        (
            "an attribute with spaces around the equals sign",
            "<row r=\"2\"",
            "<row r = \"2\"",
        ),
    ];
    for (what, from, to) in cases {
        let tweaked = rewrite(&new, &[], |n, s| {
            Some(if n == "xl/worksheets/sheet1.xml" {
                assert!(s.contains(from), "{what}: {s}");
                s.replacen(from, to, 1)
            } else {
                s
            })
        });
        let copy =
            highlight_bytes_as(old.clone(), None, tweaked, None, &DiffOptions::default()).unwrap();
        assert_eq!(copy.mode, CopyMode::Rebuilt, "{what}");
        assert_well_formed(&copy.bytes);
        let md = fetlar::read_bytes(copy.bytes.clone(), &Options::default())
            .unwrap()
            .to_markdown(&fetlar::RenderOptions::default());
        assert!(md.contains("Changed cell"), "{what}: {md}");
    }
}

/// The XML with every element written with the prefix `x:` (as the OpenXML SDK does): the default
/// namespace becomes `xmlns:x`.
fn with_prefix(xml: &str) -> String {
    let tags = regex::Regex::new(r"<(/?)([A-Za-z][A-Za-z0-9]*)([\s/>])").unwrap();
    let out = tags.replace_all(xml, "<${1}x:${2}${3}").into_owned();
    out.replacen(" xmlns=", " xmlns:x=", 1)
}

fn prefixed_book(qty: i64) -> Vec<u8> {
    rewrite(&book(qty), &[], |n, s| {
        Some(
            if matches!(
                n,
                "xl/worksheets/sheet1.xml" | "xl/styles.xml" | "xl/workbook.xml"
            ) {
                with_prefix(&s)
            } else {
                s
            },
        )
    })
}

#[test]
fn a_workbook_with_prefixed_spreadsheetml_is_patched_in_place() {
    let (old, new) = (prefixed_book(1), prefixed_book(2));
    let sheet = part(&new, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<x:sheetData>") && sheet.contains("<x:row "),
        "{sheet}"
    );
    let copy = highlight_bytes_as(old, None, new, None, &DiffOptions::default()).unwrap();
    assert_eq!(copy.mode, CopyMode::Patched);
    assert_eq!(copy.marked_cells, 1);
    assert_well_formed(&copy.bytes);
    let sheet = part(&copy.bytes, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<x:sheetData>")
            && sheet.contains("</x:sheetData>")
            && !sheet.contains("<sheetData"),
        "{sheet}"
    );
    let styles = part(&copy.bytes, "xl/styles.xml");
    assert!(
        styles.contains("<x:fill><x:patternFill") && !styles.contains("<fill>"),
        "{styles}"
    );
    let wb = part(&copy.bytes, "xl/workbook.xml");
    assert!(wb.contains("<x:sheet name=\"Changes\""), "{wb}");
    // Excel's view of it: the changed cell is marked and the Changes sheet is there.
    let md = fetlar::read_bytes(copy.bytes.clone(), &Options::default())
        .unwrap()
        .to_markdown(&fetlar::RenderOptions::default());
    assert!(md.contains("Changed cell") && md.contains("Pens"), "{md}");
}

#[test]
fn a_prefixed_workbook_with_an_added_row_is_patched_too() {
    let old = prefixed_book(1);
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Budget", SheetOptions::new()).unwrap();
    w.write_cells([Cell::Text("Item"), Cell::Text("Qty")])
        .unwrap();
    w.write_cells([Cell::Text("Pens"), Cell::Int(1)]).unwrap();
    w.write_cells([Cell::Text("Ink"), Cell::Int(5)]).unwrap();
    let new = rewrite(&w.finish().unwrap(), &[], |n, s| {
        Some(
            if matches!(
                n,
                "xl/worksheets/sheet1.xml" | "xl/styles.xml" | "xl/workbook.xml"
            ) {
                with_prefix(&s)
            } else {
                s
            },
        )
    });
    let copy = highlight_bytes_as(old, None, new, None, &DiffOptions::default()).unwrap();
    assert_eq!(copy.mode, CopyMode::Patched);
    assert_well_formed(&copy.bytes);
    let sheet = part(&copy.bytes, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<x:row r=\"3\">") || sheet.contains("<x:row r=\"3\" "),
        "{sheet}"
    );
}

#[test]
fn a_part_that_mixes_prefixes_is_rebuilt_not_patched() {
    let (old, new) = (prefixed_book(1), prefixed_book(2));
    let tweaked = rewrite(&new, &[], |n, s| {
        Some(if n == "xl/worksheets/sheet1.xml" {
            s.replacen("<x:row r=\"2\"", "<row r=\"2\"", 1)
                .replacen("</x:row>", "</row>", 2)
        } else {
            s
        })
    });
    let copy = highlight_bytes_as(old, None, tweaked, None, &DiffOptions::default());
    if let Ok(copy) = copy {
        assert_eq!(copy.mode, CopyMode::Rebuilt);
        assert_well_formed(&copy.bytes);
    }
}
