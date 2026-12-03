//! Word writer features from the 0.5.4 audit, end to end: pictures as data URIs, numbered headings,
//! watermarks, text boxes, and what Markdown input keeps or warns about.
#![allow(clippy::unwrap_used)]

mod common;
use common::TempDir;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

fn exe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
}

fn tmp(name: &str) -> TempDir {
    TempDir::at(std::env::temp_dir().join(format!("fetlar-docxf-{}-{name}", std::process::id())))
}

fn run(args: &[&str], dir: &Path) -> (i32, String, String) {
    let o = exe()
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Write `doc` (JSON) as `out.docx` in `d`.
fn write(d: &Path, doc: &Value) -> (i32, String) {
    std::fs::write(d.join("in.json"), doc.to_string()).unwrap();
    let (code, _, err) = run(&["write", "in.json", "-o", "out.docx"], d);
    (code, err)
}

fn read_back(d: &Path) -> String {
    let (code, md, err) = run(&["out.docx"], d);
    assert_eq!(code, 0, "{err}");
    md
}

fn part(docx: &Path, name: &str) -> String {
    let f = std::fs::File::open(docx).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn names(docx: &Path) -> Vec<String> {
    let f = std::fs::File::open(docx).unwrap();
    let z = zip::ZipArchive::new(f).unwrap();
    z.file_names()
        .filter_map(|n| n.ok().map(|c| c.into_owned()))
        .collect()
}

// ------------------------------------------------------------------------------------- W1 and W8

#[test]
fn the_picture_example_of_the_format_text_writes_from_the_cli() {
    let d = tmp("example");
    let (code, text, err) = run(&["write", "--format", "docx"], &d);
    assert_eq!(code, 0, "{err}");
    // The last json block is the example with a picture.
    let start = text.rfind("```json\n").unwrap() + 8;
    let end = start + text[start..].find("\n```").unwrap();
    std::fs::write(d.join("example.json"), &text[start..end]).unwrap();
    let (code, _, err) = run(&["write", "example.json", "-o", "example.docx"], &d);
    assert_eq!(code, 0, "{err}");
    assert!(
        names(&d.join("example.docx"))
            .iter()
            .any(|n| n.starts_with("word/media/")),
        "the picture is in the file"
    );
    let md = run(&["example.docx"], &d).1;
    assert!(md.contains("# Summary"), "{md}");
}

#[test]
fn a_data_uri_picture_is_written_and_a_bad_one_is_named() {
    let d = tmp("data");
    let img = json!({"type": "image", "src": PNG, "width_in": 1, "alt": "dot"});
    let (code, err) = write(&d, &json!({"blocks": [img]}));
    assert_eq!(code, 0, "{err}");
    assert!(names(&d.join("out.docx"))
        .iter()
        .any(|n| n.starts_with("word/media/")));
    for (src, want) in [
        ("data:image/png;base64", "data: picture looks like"),
        ("data:image/png,AAAA", "only base64"),
        ("data:image/png;base64,@@@@", "not valid base64"),
    ] {
        let (code, err) = write(&d, &json!({"blocks": [{"type": "image", "src": src}]}));
        assert_eq!(code, 65, "{src}: {err}");
        assert!(err.contains(want), "{src}: {err}");
    }
}

#[test]
fn a_picture_url_says_it_is_not_fetched_and_what_to_do() {
    let d = tmp("url");
    let (code, err) = write(
        &d,
        &json!({"blocks": [{"type": "image", "src": "https://example.com/a.png"}]}),
    );
    assert_eq!(code, 3, "{err}");
    assert!(
        err.contains("not fetched") && err.contains("data URI"),
        "{err}"
    );
    assert!(!err.contains("No such file"), "{err}");
    assert!(!d.join("out.docx").exists());
}

#[test]
fn refusals_name_a_way_out() {
    let d = tmp("hints");
    for (block, want) in [
        (json!({"type": "chart"}), "table"),
        (json!({"type": "callout"}), "text_box"),
        (json!({"type": "equation"}), "text"),
        (
            json!({"type": "image", "src": PNG, "float": "left"}),
            "table",
        ),
    ] {
        let (code, err) = write(&d, &json!({"blocks": [block.clone()]}));
        assert_eq!(code, 3, "{block}: {err}");
        assert!(err.contains(want) && err.contains(". "), "{block}: {err}");
    }
}

// --------------------------------------------------------------------------------------------- W4

fn numbered_doc(style: Value) -> Value {
    json!({"heading_numbers": style, "blocks": [
        {"type": "toc", "levels": "1-3"},
        {"type": "heading", "level": 1, "text": "Introduction"},
        {"type": "paragraph", "text": "text"},
        {"type": "heading", "level": 2, "text": "Background"},
        {"type": "heading", "level": 2, "text": "Scope"},
        {"type": "heading", "level": 3, "text": "Details"},
        {"type": "heading", "level": 1, "text": "Abstract", "numbered": false},
        {"type": "heading", "level": 1, "text": "Results"},
        {"type": "heading", "level": 2, "text": "Wrap up"},
    ]})
}

#[test]
fn numbered_headings_are_word_numbering_read_back_and_in_the_toc() {
    let d = tmp("numbers");
    let (code, err) = write(&d, &numbered_doc(json!("1.1")));
    assert_eq!(code, 0, "{err}");
    let md = read_back(&d);
    for want in [
        "# 1 Introduction",
        "## 1.1 Background",
        "## 1.2 Scope",
        "### 1.2.1 Details",
        "# Abstract\n",
        "# 2 Results",
        "## 2.1 Wrap up",
    ] {
        assert!(md.contains(want), "{want} in {md}");
    }
    // The table of contents lists the numbers too (entries are before the headings).
    let toc = md.split("# 1 Introduction").next().unwrap();
    assert!(
        toc.contains("1.2.1 Details") && toc.contains("2.1 Wrap up"),
        "{toc}"
    );
    // Linked to the heading styles, in the file: styles carry the numbering; levels name their style.
    let styles = part(&d.join("out.docx"), "word/styles.xml");
    let h1 = &styles[styles.find("w:styleId=\"Heading1\"").unwrap()..];
    assert!(
        h1[..h1.find("</w:style>").unwrap()].contains("<w:numPr>"),
        "{styles}"
    );
    let numbering = part(&d.join("out.docx"), "word/numbering.xml");
    assert!(
        numbering.contains("<w:pStyle w:val=\"Heading1\"/>"),
        "{numbering}"
    );
    assert!(
        numbering.contains("<w:lvlText w:val=\"%1.%2.%3\"/>"),
        "{numbering}"
    );
    // The unnumbered heading opts out with numId 0.
    let doc = part(&d.join("out.docx"), "word/document.xml");
    assert!(doc.contains("<w:numId w:val=\"0\"/>"), "{doc}");
}

#[test]
fn heading_number_styles() {
    let d = tmp("number-styles");
    for (style, first, second) in [
        (
            json!("chapter"),
            "# Chapter 1 Introduction",
            "## 1.1 Background",
        ),
        (json!("A."), "# A. Introduction", "## A.1 Background"),
        (json!("I."), "# I. Introduction", "## I.1 Background"),
        (json!("I.A.1"), "# I. Introduction", "## A. Background"),
        (
            json!("arabic-indic"),
            "# \u{661} Introduction",
            "## \u{661}.\u{661} Background",
        ),
        (
            json!("abjad"),
            "# \u{623}. Introduction",
            "## \u{623}.\u{661} Background",
        ),
        (json!("1.1."), "# 1. Introduction", "## 1.1. Background"),
        (
            json!({"style": "1.1", "start": 3, "levels": 2}),
            "# 3 Introduction",
            "## 3.1 Background",
        ),
    ] {
        let (code, err) = write(&d, &numbered_doc(style.clone()));
        assert_eq!(code, 0, "{style}: {err}");
        let md = read_back(&d);
        assert!(md.contains(first), "{style}: {first} in {md}");
        assert!(md.contains(second), "{style}: {second} in {md}");
    }
    // `levels` leaves deeper headings unnumbered.
    let (code, _) = write(&d, &numbered_doc(json!({"levels": 2})));
    assert_eq!(code, 0);
    let md = read_back(&d);
    assert!(
        md.contains("### Details") && md.contains("## 1.2 Scope"),
        "{md}"
    );
}

#[test]
fn rtl_documents_get_numbered_headings_too() {
    let d = tmp("number-rtl");
    let doc = json!({"rtl": true, "heading_numbers": "arabic-indic", "blocks": [
        {"type": "heading", "level": 1, "text": "المقدمة"},
        {"type": "heading", "level": 2, "text": "الخلفية"},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let md = read_back(&d);
    assert!(
        md.contains("# \u{661} المقدمة") && md.contains("## \u{661}.\u{661} الخلفية"),
        "{md}"
    );
}

#[test]
fn heading_keys_that_are_not_honoured_exit_3() {
    let d = tmp("heading-keys");
    for (block, want) in [
        (
            json!({"type": "heading", "level": 1, "text": "A", "num_format": "decimal"}),
            "heading_numbers",
        ),
        (
            json!({"type": "heading", "level": 1, "text": "A", "ordered": true}),
            "heading_numbers",
        ),
        (
            json!({"type": "heading", "level": 1, "text": "A", "list": 1}),
            "heading_numbers",
        ),
        (
            json!({"type": "heading", "level": 1, "text": "A", "numbered": true}),
            "heading_numbers",
        ),
        (
            json!({"type": "heading", "level": 1, "text": "A", "bogus": 1}),
            "Valid keys",
        ),
        (
            json!({"type": "paragraph", "text": "A", "num_format": "decimal"}),
            "list_item",
        ),
    ] {
        for numbers in [Value::Null, json!("1.1")] {
            // `numbered: true` is fine once headings are numbered.
            if block["numbered"] == json!(true) && !numbers.is_null() {
                continue;
            }
            let mut doc = json!({"blocks": [block.clone()]});
            if !numbers.is_null() {
                doc["heading_numbers"] = numbers;
            }
            let (code, err) = write(&d, &doc);
            assert_eq!(code, 3, "{block}: {err}");
            assert!(err.contains(want), "{block}: {err}");
        }
    }
    let (code, err) = write(&d, &json!({"heading_numbers": "roman-ish", "blocks": []}));
    assert_eq!(code, 65, "{err}");
    assert!(err.contains("not a heading number style"), "{err}");
}

// --------------------------------------------------------------------------------------------- W7

fn header_xml(docx: &Path) -> Vec<String> {
    names(docx)
        .into_iter()
        .filter(|n| n.starts_with("word/header"))
        .map(|n| part(docx, &n))
        .collect()
}

#[test]
fn a_watermark_goes_in_the_header_like_word_writes_it() {
    let d = tmp("watermark");
    let doc = json!({"watermark": "CONFIDENTIAL", "headers": {"default": "Quarterly"}, "blocks": [
        {"type": "paragraph", "text": "Body"}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let headers = header_xml(&d.join("out.docx"));
    assert_eq!(headers.len(), 1);
    let h = &headers[0];
    assert!(
        h.contains("PowerPlusWaterMarkObject") && h.contains("string=\"CONFIDENTIAL\""),
        "{h}"
    );
    assert!(
        h.contains("rotation:315") && h.contains("fillcolor=\"#C0C0C0\""),
        "{h}"
    );
    assert!(h.contains("Quarterly"), "{h}");
    // The header text is still read back.
    assert!(read_back(&d).contains("Quarterly"));
    // Options: colour, opacity, horizontal.
    let doc = json!({"watermark": {"text": "DRAFT", "color": "FF0000", "opacity": 0.25, "diagonal": false},
        "blocks": [{"type": "paragraph", "text": "Body"}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let h = &header_xml(&d.join("out.docx"))[0];
    assert!(
        h.contains("fillcolor=\"#FF0000\"") && h.contains("opacity=\"0.25\""),
        "{h}"
    );
    assert!(!h.contains("rotation"), "{h}");
}

#[test]
fn a_section_can_have_its_own_watermark_or_none() {
    let d = tmp("watermark-sections");
    let doc = json!({"watermark": "DRAFT", "sections": [
        {"blocks": [{"type": "paragraph", "text": "one"}]},
        {"watermark": "COPY", "blocks": [{"type": "paragraph", "text": "two"}]},
        {"watermark": false, "blocks": [{"type": "paragraph", "text": "three"}]},
        {"blocks": [{"type": "paragraph", "text": "four"}]},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let headers = header_xml(&d.join("out.docx"));
    // One header each for DRAFT, COPY and the blank one; the last section has the DRAFT one again.
    assert_eq!(headers.len(), 4, "{headers:?}");
    assert!(headers[0].contains("string=\"DRAFT\""));
    assert!(headers[1].contains("string=\"COPY\""));
    assert!(!headers[2].contains("PowerPlus"));
    assert!(headers[3].contains("string=\"DRAFT\""));
}

#[test]
fn a_watermark_on_a_first_page_header_too() {
    let d = tmp("watermark-first");
    let doc = json!({"watermark": "DRAFT", "sections": [{"title_page": true,
        "headers": {"default": "Body header", "first": "Cover"},
        "blocks": [{"type": "paragraph", "text": "one"}]}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let headers = header_xml(&d.join("out.docx"));
    assert_eq!(headers.len(), 2);
    assert!(
        headers.iter().all(|h| h.contains("string=\"DRAFT\"")),
        "{headers:?}"
    );
}

#[test]
fn bad_watermarks_are_refused() {
    let d = tmp("watermark-bad");
    for (wm, code_want) in [
        (json!({"text": "X", "angle": 3}), 3),
        (json!({"colour": "red", "text": "X"}), 3),
        (json!({"text": "X", "opacity": 2}), 65),
        (json!(""), 65),
        (json!(12), 65),
    ] {
        let (code, err) = write(&d, &json!({"watermark": wm, "blocks": []}));
        assert_eq!(code, code_want, "{wm}: {err}");
    }
}

fn callout() -> Value {
    json!({"type": "text_box", "width_in": 3.5, "shading": "FFF2CC", "border": {"color": "BF9000", "width": 1.5},
    "blocks": [
        {"type": "paragraph", "runs": [{"text": "Note: ", "bold": true}, {"text": "mind the gap"}]},
        {"type": "list_item", "text": "first point"},
        {"type": "table", "rows": [["a", "b"], ["1", "2"]]},
    ]})
}

#[test]
fn a_text_box_is_anchored_drawingml_and_fetlar_reads_its_text_back() {
    let d = tmp("textbox");
    let doc = json!({"blocks": [
        {"type": "paragraph", "text": "Before"},
        callout(),
        {"type": "paragraph", "text": "After"},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    for want in [
        "<wps:txbx><w:txbxContent>",
        "<wp:anchor",
        "<wp:wrapTopAndBottom/>",
        "<a:srgbClr val=\"FFF2CC\"/>",
        "<a:srgbClr val=\"BF9000\"/>",
        "<wps:cNvSpPr txBox=\"1\"/>",
        "<a:spAutoFit/>",
    ] {
        assert!(xml.contains(want), "{want} in {xml}");
    }
    let md = read_back(&d);
    for want in [
        "Before",
        "Note: mind the gap",
        "first point",
        "| a | b |",
        "After",
    ] {
        assert!(md.contains(want), "{want} in {md}");
    }
    assert_eq!(
        md.matches("mind the gap").count(),
        1,
        "once, not twice: {md}"
    );
}

#[test]
fn a_text_box_can_float_and_take_a_height_or_plain_text() {
    let d = tmp("textbox-float");
    let doc = json!({"blocks": [
        {"type": "text_box", "text": "Side note", "float": "right", "width_in": 2, "height_in": 1, "border": false},
        {"type": "paragraph", "text": "Body text that wraps around the box."},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert!(
        xml.contains("<wp:wrapSquare wrapText=\"bothSides\"/>"),
        "{xml}"
    );
    assert!(xml.contains("<wp:align>right</wp:align>"), "{xml}");
    assert!(xml.contains("<a:ln><a:noFill/></a:ln>"), "{xml}");
    assert!(xml.contains("cy=\"914400\""), "one inch high: {xml}");
    assert!(read_back(&d).contains("Side note"));
}

#[test]
fn text_box_mistakes_are_refused() {
    let d = tmp("textbox-bad");
    for (block, code_want, want) in [
        (
            json!({"type": "text_box", "blocks": [], "colour": "red"}),
            3,
            "Valid keys",
        ),
        (json!({"type": "text_box"}), 65, "needs"),
        (
            json!({"type": "text_box", "blocks": [], "text": "x"}),
            65,
            "either",
        ),
        (
            json!({"type": "text_box", "blocks": [], "width_in": 40}),
            65,
            "inches wide",
        ),
        (
            json!({"type": "text_box", "blocks": [{"type": "text_box", "text": "in"}]}),
            65,
            "another text box",
        ),
        (
            json!({"type": "text_box", "text": "x", "float": "up"}),
            65,
            "left, right or none",
        ),
    ] {
        let (code, err) = write(&d, &json!({"blocks": [block.clone()]}));
        assert_eq!(code, code_want, "{block}: {err}");
        assert!(err.contains(want), "{block}: {err}");
    }
}

#[test]
fn a_text_box_in_a_table_cell_and_its_height_in_the_toc_scan() {
    // The first pass (table of contents) knows the box; a box in a cell is allowed.
    let d = tmp("textbox-toc");
    let doc = json!({"heading_numbers": true, "blocks": [
        {"type": "toc"},
        {"type": "heading", "level": 1, "text": "One"},
        callout(),
        {"type": "heading", "level": 1, "text": "Two"},
        {"type": "table", "rows": [[{"blocks": [{"type": "heading", "level": 2, "text": "in a cell"}]}, "x"]]},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let md = read_back(&d);
    assert!(md.contains("# 1 One") && md.contains("# 2 Two"), "{md}");
    // A heading in a table cell is not numbered.
    assert!(
        md.contains("in a cell") && !md.contains("2.1 in a cell"),
        "{md}"
    );
}

// --------------------------------------------------------------------------------------------- W3

fn md_to_docx(d: &Path, md: &str) -> (i32, String) {
    std::fs::write(d.join("in.md"), md).unwrap();
    let (code, _, err) = run(&["write", "in.md", "-o", "out.docx"], d);
    (code, err)
}

#[test]
fn markdown_footnotes_become_word_footnotes() {
    let d = tmp("md-notes");
    let (code, err) = md_to_docx(
        &d,
        "Text with a note[^a] and another[^2].\n\n[^a]: The first note.\n[^2]: The second,\n    continued here.\n",
    );
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("warning"), "no warnings: {err}");
    let notes = part(&d.join("out.docx"), "word/footnotes.xml");
    assert!(
        notes.contains("The first note.") && notes.contains("The second, continued here."),
        "{notes}"
    );
    let md = read_back(&d);
    assert!(md.contains("[^1]") && md.contains("[^2]"), "{md}");
    assert!(md.contains("The first note."), "{md}");
    assert!(!md.contains("[^a]"), "{md}");
}

#[test]
fn markdown_footnote_problems_warn() {
    let d = tmp("md-notes-warn");
    let (code, err) = md_to_docx(
        &d,
        "A[^1] and B[^ghost].\n\n[^1]: with *emphasis*\n[^unused]: nobody cites me\n",
    );
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("[^1] keeps its text only"), "{err}");
    assert!(err.contains("[^ghost] has no definition"), "{err}");
    assert!(
        err.contains("[^unused] is defined but never referenced"),
        "{err}"
    );
    assert!(read_back(&d).contains("ghost"));
}

#[test]
fn markdown_html_tables_become_tables_with_merges() {
    let d = tmp("md-html-table");
    let html = "Before\n\n<table>\n<caption>Sales</caption>\n<thead><tr><th>Region</th><th colspan=\"2\">Sales</th></tr></thead>\n<tr><td rowspan=\"2\">North</td><td>Q1</td><td><b>10</b></td></tr>\n<tr><td>Q2</td><td align=\"right\">12 <a href=\"https://example.com/x\">link</a></td></tr>\n<tr><td>South</td><td colspan=\"2\">n/a<br>soon</td></tr>\n</table>\n\nAfter\n";
    let (code, err) = md_to_docx(&d, html);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("warning"), "{err}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert!(
        xml.matches("<w:gridSpan w:val=\"2\"/>").count() == 2,
        "{xml}"
    );
    assert!(
        xml.contains("<w:vMerge w:val=\"restart\"/>") && xml.contains("<w:vMerge/>"),
        "{xml}"
    );
    assert!(
        xml.contains("<w:tblHeader/>"),
        "the thead row repeats: {xml}"
    );
    let md = read_back(&d);
    for want in [
        "Region", "Sales", "North", "Q1", "Q2", "South", "n/a", "soon", "Before", "After",
    ] {
        assert!(md.contains(want), "{want} in {md}");
    }
    assert!(xml.contains("<w:hyperlink"), "{xml}");
}

#[test]
fn markdown_html_that_cannot_be_kept_warns() {
    let d = tmp("md-html-warn");
    let (code, err) = md_to_docx(
        &d,
        "Some <span>spanned</span> text and <!-- hidden --> a comment.\n\n<table><tr><td>outer <table><tr><td>inner</td></tr></table></td><td><img src=\"x.png\" alt=\"pic\"></td></tr></table>\n",
    );
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("<span> is dropped"), "{err}");
    assert!(err.contains("table inside a table cell"), "{err}");
    assert!(
        err.contains("<img>") && err.contains("alt text is kept"),
        "{err}"
    );
    assert!(!err.contains("comment"), "a comment is not content: {err}");
    let md = read_back(&d);
    assert!(
        md.contains("spanned") && md.contains("inner") && md.contains("pic"),
        "{md}"
    );
    assert!(!md.contains("hidden"), "{md}");
}

#[test]
fn markdown_heading_ids_and_internal_links_become_bookmarks_and_links() {
    let d = tmp("md-anchors");
    let (code, err) = md_to_docx(
        &d,
        "# Top {#top}\n\nSee [results](#results), [methods](#Methods-and-Data) and [again](#methods-and-data-1).\n\n## Methods and Data\n\n## Results {#results}\n\n## Methods and Data\n\nBack to [top](#top).\n",
    );
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("warning"), "{err}");
    let xml = part(&d.join("out.docx"), "word/document.xml");
    for name in ["top", "results", "methods_and_data", "methods_and_data_1"] {
        assert!(
            xml.contains(&format!("w:name=\"{name}\"")),
            "bookmark {name}: {xml}"
        );
        assert!(
            xml.contains(&format!("w:anchor=\"{name}\"")),
            "link to {name}: {xml}"
        );
    }
    let md = read_back(&d);
    assert!(md.contains("# Top\n"), "the id is not shown: {md}");
    assert!(!md.contains("{#"), "{md}");
    // A link to nowhere keeps its text and says so.
    let (code, err) = md_to_docx(&d, "# A\n\n[gone](#nowhere) and [file](notes.md)\n");
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("#nowhere: no heading has that id"), "{err}");
    assert!(err.contains("notes.md"), "{err}");
    assert!(read_back(&d).contains("gone and file"));
}

#[test]
fn markdown_picture_urls_warn_and_keep_the_alt_text() {
    let d = tmp("md-url-image");
    let (code, err) = md_to_docx(
        &d,
        "![Company logo](https://example.com/logo.png)\n\n| a |\n|---|\n| ![cell](x.png) |\n",
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("never downloaded") && err.contains("Company logo"),
        "{err}"
    );
    assert!(err.contains("in a table cell is not supported"), "{err}");
    let md = read_back(&d);
    assert!(md.contains("Company logo") && md.contains("cell"), "{md}");
}

#[test]
fn markdown_style_takes_heading_numbers_and_a_watermark() {
    let d = tmp("md-style");
    std::fs::write(
        d.join("style.json"),
        r#"{"heading_numbers": "1.1", "watermark": "DRAFT"}"#,
    )
    .unwrap();
    std::fs::write(d.join("in.md"), "# One\n\n## Two\n").unwrap();
    let (code, _, err) = run(
        &["write", "in.md", "-o", "out.docx", "--style", "style.json"],
        &d,
    );
    assert_eq!(code, 0, "{err}");
    let md = read_back(&d);
    assert!(md.contains("# 1 One") && md.contains("## 1.1 Two"), "{md}");
    assert!(header_xml(&d.join("out.docx"))[0].contains("DRAFT"));
}

// ------------------------------------------------------------------------------------------ MCP

#[test]
fn the_mcp_reply_lists_markdown_warnings_and_takes_the_new_blocks() {
    let d = tmp("mcp");
    let mut child = exe()
        .arg("mcp")
        .current_dir(&d)
        .env_remove("FETLAR_MCP_WRITE_ROOTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
    writeln!(stdin, "{init}").unwrap();
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let mut call = |id: i64, args: Value| -> (bool, String) {
        let req = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "write_office_file", "arguments": args}});
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let r: Value = serde_json::from_str(&line).unwrap();
        (
            r["result"]["isError"].as_bool().unwrap(),
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string(),
        )
    };
    let (err, text) = call(
        1,
        json!({"path": "md.docx", "markdown": "Hi[^1] ![logo](https://example.com/l.png)\n\n[^1]: note\n"}),
    );
    assert!(!err, "{text}");
    assert!(
        text.contains("Warnings (1)") && text.contains("never downloaded"),
        "{text}"
    );
    let (err, text) = call(
        2,
        json!({"path": "box.docx", "content": {"heading_numbers": "1.1", "watermark": "DRAFT", "blocks": [
            {"type": "heading", "level": 1, "text": "Intro"},
            {"type": "text_box", "text": "boxed", "width_in": 2},
            {"type": "image", "src": PNG, "alt": "dot"}]}}),
    );
    assert!(!err, "{text}");
    assert!(text.contains("1 Intro") && text.contains("boxed"), "{text}");
    let (err, text) = call(
        3,
        json!({"path": "url.docx", "content": {"blocks": [{"type": "image", "src": "https://example.com/a.png"}]}}),
    );
    assert!(err && text.contains("not fetched"), "{text}");
    drop(stdin);
    let _ = child.wait();
    let mut rest = String::new();
    let _ = out.read_to_string(&mut rest);
}

#[test]
fn top_level_rtl_makes_paragraphs_and_tables_right_to_left() {
    let d = tmp("rtl-all");
    let doc = json!({"rtl": true, "blocks": [
        {"type": "paragraph", "text": "مرحبا بكم"},
        {"type": "paragraph", "rtl": false, "text": "English"},
        {"type": "table", "rows": [["أ", "ب"]]},
        {"type": "table", "rtl": false, "rows": [["a", "b"]]},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let styles = part(&d.join("out.docx"), "word/styles.xml");
    assert!(
        styles.contains("<w:pPrDefault><w:pPr><w:bidi/>"),
        "{styles}"
    );
    let xml = part(&d.join("out.docx"), "word/document.xml");
    assert_eq!(xml.matches("<w:bidiVisual/>").count(), 1, "{xml}");
    assert!(xml.contains("<w:bidi w:val=\"0\"/>"), "{xml}");
    assert!(read_back(&d).contains("مرحبا بكم"));
}

// -------------------------------------------------------------------------------- round 8 writer

#[test]
fn toc_numbers_match_the_document_with_title_styles_and_nested_headings() {
    let d = tmp("numbers-mixed");
    let doc = json!({"heading_numbers": "1.1", "blocks": [
        {"type": "toc", "levels": "1-3"},
        {"type": "heading", "level": 1, "text": "Cover title", "style": "Title"},
        {"type": "heading", "level": 1, "text": "Alpha"},
        {"type": "text_box", "width_in": 3, "blocks": [
            {"type": "paragraph", "text": "Boxed", "style": "Heading1"}]},
        {"type": "heading", "level": 1, "text": "Beta"},
        {"type": "paragraph", "text": "Styled", "style": "Heading2"},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let md = read_back(&d);
    let toc = md.split("# Cover title").next().unwrap();
    assert!(toc.contains("1 Alpha") && toc.contains("2 Beta"), "{toc}");
    assert!(toc.contains("2.1 Styled"), "{toc}");
    assert!(md.contains("# 1 Alpha") && md.contains("# 2 Beta"), "{md}");
    assert!(md.contains("2.1 Styled"), "{md}");
    // The heading in the text box is not numbered.
    assert!(
        md.contains("Boxed") && !md.contains("2 Boxed") && !md.contains("1 Boxed"),
        "{md}"
    );
}

#[test]
fn a_later_section_with_only_a_first_header_keeps_the_inherited_default() {
    let d = tmp("wm-inherit");
    let doc = json!({"watermark": "DRAFT", "sections": [
        {"headers": {"default": "Alpha"}, "blocks": [{"type": "paragraph", "text": "one"}]},
        {"headers": {"first": "Cover"}, "blocks": [{"type": "paragraph", "text": "two"}]},
    ]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let headers = header_xml(&d.join("out.docx"));
    assert_eq!(headers.len(), 2, "{headers:?}");
    assert!(headers[0].contains("Alpha"));
    assert!(headers[1].contains("Cover"));
    // The first section still gets a blank default when it only gives a first page header.
    let doc = json!({"watermark": "DRAFT", "headers": {"first": "Cover"},
        "blocks": [{"type": "paragraph", "text": "one"}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let headers = header_xml(&d.join("out.docx"));
    assert_eq!(headers.len(), 2, "{headers:?}");
}

#[test]
fn rtl_sets_the_complex_script_language_only() {
    let d = tmp("rtl-lang");
    let doc = json!({"rtl": true, "blocks": [{"type": "paragraph", "text": "hello"}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let styles = part(&d.join("out.docx"), "word/styles.xml");
    assert!(styles.contains("w:bidi=\"ar-SA\""), "{styles}");
    assert!(!styles.contains("w:val=\"ar-SA\""), "{styles}");
    let doc = json!({"rtl": true, "defaults": {"bidi_lang": "he-IL"},
        "blocks": [{"type": "paragraph", "text": "shalom"}]});
    let (code, err) = write(&d, &doc);
    assert_eq!(code, 0, "{err}");
    let styles = part(&d.join("out.docx"), "word/styles.xml");
    assert!(
        styles.contains("w:bidi=\"he-IL\"") && !styles.contains("ar-SA"),
        "{styles}"
    );
}
