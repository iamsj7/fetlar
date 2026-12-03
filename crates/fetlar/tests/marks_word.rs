//! `Options::marks` on Word files. Fixtures are built here (all content fictional).
// Test code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use fetlar::{read_bytes, Options};
use support::*;

fn run(rpr: &str, text: &str) -> String {
    format!(r#"<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn para(inner: &str) -> String {
    format!("<w:p>{inner}</w:p>")
}

fn external(id: &str, typ: &str, target: &str) -> String {
    format!(
        r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}" TargetMode="External"/>"#
    )
}

#[test]
fn highlight_colour_and_bold_in_markdown_and_json() {
    let body = para(&format!(
        "{}{}{}",
        run("", "Plain "),
        run(r#"<w:highlight w:val="blue"/>"#, "blue point"),
        run(r#"<w:color w:val="FF0000"/><w:b/>"#, " red bold")
    ));
    let d = read_bytes(docx(&body), &marks()).unwrap();
    assert_eq!(
        md(&d),
        "Plain <mark data-color=\"blue\">blue point</mark> <span data-text-color=\"FF0000 red\">**red bold**</span>"
    );
    let b = block(&d, 0);
    assert_eq!(b["text"], "Plain blue point red bold");
    let m = &b["marks"];
    assert_eq!(m[0]["highlight"], "blue");
    assert_eq!(
        (m[0]["start"].as_u64(), m[0]["end"].as_u64()),
        (Some(6), Some(16))
    );
    assert_eq!(m[0]["text"], "blue point");
    assert_eq!(m[1]["color"], "FF0000");
    assert_eq!(m[1]["bold"], true);
}

#[test]
fn run_shading_italic_and_auto_or_black_colours() {
    let body = para(&format!(
        "{}{}{}",
        run(
            r#"<w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/><w:i/>"#,
            "shaded"
        ),
        run(r#"<w:color w:val="auto"/>"#, " auto"),
        run(r#"<w:color w:val="000000"/><w:b w:val="0"/>"#, " black")
    ));
    let d = read_bytes(docx(&body), &marks()).unwrap();
    assert_eq!(
        md(&d),
        "<mark data-fill=\"D9D9D9 light grey\">*shaded*</mark> auto black"
    );
    assert_eq!(block(&d, 0)["marks"].as_array().unwrap().len(), 1);
}

#[test]
fn arabic_text_keeps_its_marks_and_direction() {
    let body = format!(
        "<w:p><w:pPr><w:bidi/></w:pPr>{}{}</w:p>",
        run(r#"<w:highlight w:val="yellow"/>"#, "النقطة المهمة"),
        run("", " عادي")
    );
    let d = read_bytes(docx(&body), &marks()).unwrap();
    assert_eq!(
        md(&d),
        "<mark data-color=\"yellow\">النقطة المهمة</mark> عادي"
    );
    let b = block(&d, 0);
    assert_eq!(b["rtl"], true);
    assert_eq!(b["marks"][0]["text"], "النقطة المهمة");
    assert_eq!(b["marks"][0]["end"], 13);
}

#[test]
fn table_cell_shading_is_a_status() {
    let cell = |text: &str, fill: &str| {
        let shd = if fill.is_empty() {
            String::new()
        } else {
            format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#)
        };
        format!(r#"<w:tc><w:tcPr>{shd}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
    };
    let body = format!(
        "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell("Task", ""),
        cell("Status", ""),
        cell("Pay", ""),
        cell("Late", "FF0000"),
        cell("Ship", ""),
        cell("Done", "00B050"),
    );
    let d = read_bytes(docx(&body), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("| Pay | Late [fill:FF0000 red] |"), "{m}");
    assert!(m.contains("| Ship | Done [fill:00B050 green] |"), "{m}");
    let b = block(&d, 0);
    assert_eq!(b["cell_marks"][0]["row"], 1);
    assert_eq!(b["cell_marks"][0]["col"], 1);
    assert_eq!(b["cell_marks"][0]["fill"], "FF0000");
    assert_eq!(b["cell_marks"][0]["fill_name"], "red");
    // Without marks the table is as it was.
    let plain = read_bytes(docx(&body), &Options::default()).unwrap();
    assert!(!md(&plain).contains("fill:"));
    assert!(block(&plain, 0).get("cell_marks").is_none());
}

#[test]
fn highlighted_text_inside_a_cell_of_an_html_table() {
    let cell = |inner: &str| format!("<w:tc><w:p>{inner}</w:p></w:tc>");
    let body = format!(
        "<w:tbl><w:tblPr><w:bidiVisual/></w:tblPr><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell(&run("", "a")),
        cell(&run("", "b")),
        cell(&run(r#"<w:highlight w:val="red"/>"#, "نقطة")),
        cell(&run("", "d")),
    );
    let d = read_bytes(docx(&body), &marks()).unwrap();
    let m = md(&d);
    assert!(
        m.contains("<td><mark data-color=\"red\">نقطة</mark></td>"),
        "{m}"
    );
    assert_eq!(
        block(&d, 0)["cell_marks"][0]["marks"][0]["highlight"],
        "red"
    );
}

#[test]
fn comments_with_author_date_and_the_text_they_cover() {
    let body = format!(
        r#"<w:p>{}<w:commentRangeStart w:id="0"/>{}<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>{}</w:p>"#,
        run("", "The total is "),
        run("", "1,200"),
        run("", " dirhams.")
    );
    let comments = r#"<w:comment w:id="0" w:author="Ann Lee" w:date="2026-03-02T09:30:00Z" w:initials="AL"><w:p><w:r><w:t>Check this figure</w:t></w:r></w:p></w:comment>"#;
    let d = read_bytes(docx_with(&body, Some(comments)), &marks()).unwrap();
    let m = md(&d);
    assert!(m.starts_with("The total is 1,200[^c1] dirhams."), "{m}");
    assert!(
        m.contains("[^c1]: Ann Lee (2026-03-02): Check this figure (on: “1,200”)"),
        "{m}"
    );
    let j = json(&d);
    let page = &j["pages"][0];
    assert_eq!(page["comments"][0]["id"], "c1");
    assert_eq!(page["comments"][0]["author"], "Ann Lee");
    assert_eq!(page["comments"][0]["date"], "2026-03-02T09:30:00Z");
    assert_eq!(page["comments"][0]["text"], "Check this figure");
    assert_eq!(page["comments"][0]["anchor"], "1,200");
    // The comment is in `comments`, not among the blocks; the mark says where it is anchored.
    assert_eq!(page["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(page["blocks"][0]["marks"][0]["comment"], "c1");
    assert_eq!(page["blocks"][0]["marks"][0]["start"], 13);
    assert_eq!(page["blocks"][0]["marks"][0]["end"], 18);
    // Without marks comments stay out.
    let plain = read_bytes(docx_with(&body, Some(comments)), &Options::default()).unwrap();
    assert_eq!(md(&plain), "The total is 1,200 dirhams.");
}

#[test]
fn a_comment_across_paragraphs_marks_each() {
    let body = format!(
        r#"<w:p><w:commentRangeStart w:id="7"/>{}</w:p><w:p>{}<w:commentRangeEnd w:id="7"/></w:p>"#,
        run("", "First part."),
        run("", "Second part.")
    );
    let comments = r#"<w:comment w:id="7" w:author="Bo"><w:p><w:r><w:t>Merge these</w:t></w:r></w:p></w:comment>"#;
    let d = read_bytes(docx_with(&body, Some(comments)), &marks()).unwrap();
    let j = json(&d);
    assert_eq!(j["pages"][0]["blocks"][0]["marks"][0]["comment"], "c1");
    assert_eq!(j["pages"][0]["blocks"][1]["marks"][0]["comment"], "c1");
    assert_eq!(
        j["pages"][0]["comments"][0]["anchor"],
        "First part. Second part."
    );
}

#[test]
fn tracked_insertions_and_deletions() {
    let body = format!(
        r#"<w:p>{}<w:del w:id="1" w:author="Ann" w:date="2026-03-02T10:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="Bo" w:date="2026-03-03T10:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins>{}</w:p>"#,
        run("", "Pay the "),
        run("", " invoice")
    );
    let d = read_bytes(docx(&body), &marks()).unwrap();
    assert_eq!(
        md(&d),
        "Pay the <del data-author=\"Ann\" data-date=\"2026-03-02T10:00:00Z\">old </del><ins data-author=\"Bo\" data-date=\"2026-03-03T10:00:00Z\">new</ins> invoice"
    );
    let b = block(&d, 0);
    assert_eq!(b["text"], "Pay the new invoice");
    let ms = b["marks"].as_array().unwrap();
    let del = ms.iter().find(|m| m["change"]["kind"] == "del").unwrap();
    assert_eq!(del["text"], "old ");
    assert_eq!(del["change"]["author"], "Ann");
    assert_eq!(
        (del["start"].as_u64(), del["end"].as_u64()),
        (Some(8), Some(8))
    );
    let ins = ms.iter().find(|m| m["change"]["kind"] == "ins").unwrap();
    assert_eq!(ins["text"], "new");
    assert_eq!(ins["change"]["date"], "2026-03-03T10:00:00Z");
    // Default output is the final text, as before.
    let plain = read_bytes(docx(&body), &Options::default()).unwrap();
    assert_eq!(md(&plain), "Pay the new invoice");
}

#[test]
fn form_check_boxes_show_their_state_even_without_marks() {
    let check = |inner: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="c"/><w:checkBox><w:sizeAuto/>{inner}</w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    };
    let body = para(&format!(
        "{}{}{}{}{}{}",
        check(r#"<w:default w:val="0"/><w:checked/>"#),
        run("", " Agreed "),
        check(r#"<w:default w:val="0"/>"#),
        run("", " Refused "),
        check(r#"<w:default w:val="1"/>"#),
        run("", " Default"),
    ));
    for o in [Options::default(), marks()] {
        let d = read_bytes(docx(&body), &o).unwrap();
        assert_eq!(md(&d), "☑ Agreed ☐ Refused ☑ Default");
    }
}

#[test]
fn content_control_check_box_without_a_glyph() {
    let sdt = |checked: &str| {
        format!(
            r#"<w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="{checked}"/></w14:checkbox></w:sdtPr><w:sdtContent></w:sdtContent></w:sdt>"#
        )
    };
    let body = para(&format!("{}{}{}", sdt("1"), run("", " yes "), sdt("0")));
    let d = read_bytes(docx(&body), &Options::default()).unwrap();
    assert_eq!(md(&d), "☑ yes ☐");
}

#[test]
fn picture_alt_text() {
    let drawing = r#"<w:r><w:drawing><wp:inline><wp:extent cx="1" cy="1"/><wp:docPr id="1" name="Picture 1" descr="Bar chart: sales rise in Q3"/><a:graphic><a:graphicData><a:blip r:embed="rId9"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;
    let body = para(&format!("{}{}", run("", "See below."), drawing));
    let d = read_bytes(docx(&body), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("![Bar chart: sales rise in Q3]()"), "{m}");
    let blocks = json(&d)["pages"][0]["blocks"].clone();
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["alt"], "Bar chart: sales rise in Q3");
    // Not asked for: nothing about the picture.
    let plain = read_bytes(docx(&body), &Options::default()).unwrap();
    assert_eq!(md(&plain), "See below.");
}

#[test]
fn hyperlink_targets_are_in_the_json_marks() {
    let body = format!(
        r#"<w:p>{}<w:hyperlink r:id="h1">{}</w:hyperlink></w:p>"#,
        run("", "Read "),
        run("", "the policy")
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[external("h1", "hyperlink", "https://example.com/policy")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#
            ),
        ),
    ]);
    let d = read_bytes(data.clone(), &marks()).unwrap();
    assert_eq!(md(&d), "Read [the policy](https://example.com/policy)");
    assert_eq!(
        block(&d, 0)["marks"][0]["link"],
        "https://example.com/policy"
    );
    let plain = read_bytes(data, &Options::default()).unwrap();
    assert_eq!(md(&plain), "Read [the policy](https://example.com/policy)");
    assert!(block(&plain, 0).get("marks").is_none());
}

#[test]
fn equations_read_as_linear_text() {
    let r = |t: &str| format!("<m:r><m:t>{t}</m:t></m:r>");
    let eq = format!(
        "<m:oMath>{}<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup></m:oMath>",
        r("E=m"),
        r("c"),
        r("2")
    );
    let frac = format!(
        "<m:oMath><m:f><m:num>{}</m:num><m:den>{}</m:den></m:f></m:oMath>",
        r("a"),
        r("b+1")
    );
    let sum = format!(
        "<m:oMath><m:nary><m:naryPr><m:chr m:val=\"∑\"/></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary></m:oMath>",
        r("i=1"),
        r("n"),
        r("i")
    );
    let rad = format!(
        "<m:oMath><m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/><m:e>{}</m:e></m:rad></m:oMath>",
        r("x+1")
    );
    let body = format!("<w:p>{eq}</w:p><w:p>{frac}</w:p><w:p>{sum}</w:p><w:p>{rad}</w:p>");
    let d = read_bytes(docx(&body), &marks()).unwrap();
    let m = md(&d);
    assert!(m.contains("E=mc^2"), "{m}");
    assert!(m.contains("(a)/(b+1)"), "{m}");
    assert!(m.contains("∑\\_(i=1)^n i"), "{m}");
    assert!(m.contains("√(x+1)"), "{m}");
}

#[test]
fn every_fixture_reads_with_marks_and_default_output_is_unchanged() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if !matches!(
            p.extension().and_then(|e| e.to_str()),
            Some("docx" | "xlsx" | "pptx")
        ) {
            continue;
        }
        let with = fetlar::read_path(&p, &marks()).unwrap();
        let without = fetlar::read_path(&p, &Options::default()).unwrap();
        // The default reading is the golden output, byte for byte (the golden test checks the same files).
        let mut golden = p.clone().into_os_string();
        golden.push(".md");
        assert_eq!(
            md(&without),
            std::fs::read_to_string(golden).unwrap(),
            "{}",
            p.display()
        );
        assert!(!md(&with).is_empty());
        n += 1;
    }
    assert!(n >= 11);
}

#[test]
fn hostile_unclosed_comment_ranges_stay_bounded_and_fast() {
    let starts: String = (0..3000)
        .map(|i| format!(r#"<w:commentRangeStart w:id="{i}"/>"#))
        .collect();
    let paras: String = (0..3000).map(|_| para(&run("", "x"))).collect();
    let body = format!("<w:p>{starts}{}</w:p>{paras}", run("", "start"));
    let t0 = std::time::Instant::now();
    let d = read_bytes(docx(&body), &marks()).unwrap();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        t0.elapsed()
    );
    let j = json(&d);
    let total: usize = j["pages"][0]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["marks"].as_array().map_or(0, Vec::len))
        .sum();
    assert!(total <= 200_000, "{total}");
    assert!(block(&d, 5)["marks"].as_array().unwrap().len() <= 256);
}

#[test]
fn default_output_has_no_marks_anywhere() {
    let body = para(&format!(
        "{}{}",
        run(r#"<w:highlight w:val="blue"/><w:b/>"#, "Marked"),
        run("", " text")
    ));
    let d = read_bytes(docx(&body), &Options::default()).unwrap();
    assert_eq!(md(&d), "Marked text");
    let j = d.to_json(false);
    assert!(
        !j.contains("marks") && !j.contains("comments") && !j.contains("alt"),
        "{j}"
    );
}

/// No line of `m` may start a heading, and every table line must keep its two columns.
fn assert_no_injection(m: &str) {
    for line in m.lines() {
        assert!(!line.starts_with('#'), "heading injected: {m}");
        if line.starts_with('|') {
            assert!(
                line.matches('|').count() == 3 || line.starts_with("| ---"),
                "table broken: {line:?} in {m}"
            );
        }
    }
    assert!(!m.contains("\n\n# "), "{m}");
}

#[test]
fn hostile_attribute_text_cannot_break_markdown_structure() {
    let evil = "Eve | x&#10;&#10;# Injected heading&#10;| y";
    let cell = |inner: &str| format!("<w:tc><w:p>{inner}</w:p></w:tc>");
    let ins = format!(
        r#"<w:ins w:id="2" w:author="{evil}" w:date="d|&#10;# D"><w:r><w:t>new</w:t></w:r></w:ins>"#
    );
    let del = format!(
        r#"<w:del w:id="3" w:author="{evil}"><w:r><w:delText>old</w:delText></w:r></w:del>"#
    );
    let coloured = run(
        r#"<w:color w:val="C0|&#10;# H"/><w:highlight w:val="y|&#10;# H"/>"#,
        "col",
    );
    let body = format!(
        "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell(&run("", "A")),
        cell(&run("", "B")),
        cell(&format!("{ins}{del}")),
        cell(&coloured)
    );
    let d = read_bytes(docx(&body), &marks()).unwrap();
    let m = md(&d);
    assert_no_injection(&m);
    assert!(m.contains("&#124;") && m.contains("&#10;"), "{m}");
    // The JSON keeps the text as it is.
    let j = json(&d).to_string();
    assert!(j.contains("Injected heading"), "{j}");
    // Outside a table too.
    let para_body = para(&format!("{ins}{}", run("", "tail")));
    let m2 = md(&read_bytes(docx(&para_body), &marks()).unwrap());
    assert!(!m2.contains('\n'), "{m2:?}");
}

#[test]
fn unsafe_link_schemes_are_dropped_with_marks() {
    let body = format!(
        r#"<w:p><w:hyperlink r:id="h1">{}</w:hyperlink> <w:hyperlink r:id="h2">{}</w:hyperlink> <w:hyperlink r:id="h3">{}</w:hyperlink></w:p>"#,
        run("", "bad"),
        run("", "mail"),
        run("", "pipe")
    );
    let data = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[
                external("h1", "hyperlink", "javascript:alert(1)"),
                external("h2", "hyperlink", "mailto:a@example.com"),
                external("h3", "hyperlink", "https://example.com/a|b"),
            ]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#
            ),
        ),
    ]);
    let d = read_bytes(data, &marks()).unwrap();
    let m = md(&d);
    assert!(!m.contains("javascript"), "{m}");
    assert!(m.contains("[mail](mailto:a@example.com)"), "{m}");
    assert!(m.contains("[pipe](https://example.com/a%7Cb)"), "{m}");
    assert!(!json(&d).to_string().contains("javascript"));
}
