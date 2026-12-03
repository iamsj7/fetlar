//! Filling Word templates.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::template::{fill_docx, FillOptions, Missing, Template};
use fetlar::{Kind, Options};
use serde_json::json;
use std::io::{Cursor, Read, Write};

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing""#;

/// A minimal .docx around `body` (the content of `w:body`), with optional extra parts and relationships.
fn docx(body: &str, extra: &[(&str, String)], rels: &str) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, data: &str| {
        z.start_file(name, o).unwrap();
        z.write_all(data.as_bytes()).unwrap();
    };
    put(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
    );
    put(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
    );
    put(
        "word/_rels/document.xml.rels",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        ),
    );
    put(
        "word/document.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{body}</w:body></w:document>"#
        ),
    );
    for (n, d) in extra {
        put(n, d);
    }
    z.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn texts(bytes: &[u8]) -> Vec<String> {
    let d = fetlar::read_bytes(bytes.to_vec(), &Options::default()).unwrap();
    d.pages[0]
        .blocks
        .iter()
        .filter(|b| !matches!(b.kind, Kind::Header | Kind::Footer))
        .map(|b| match &b.rows {
            Some(rows) => rows
                .iter()
                .map(|r| r.join("|"))
                .collect::<Vec<_>>()
                .join("\n"),
            None => b.text.clone(),
        })
        .collect()
}

fn p(s: &str) -> String {
    format!("<w:p><w:r><w:t>{s}</w:t></w:r></w:p>")
}

fn fill(t: &[u8], data: serde_json::Value) -> Vec<u8> {
    fill_docx(t, &data, &FillOptions::default()).unwrap()
}

fn err(t: &[u8], data: serde_json::Value) -> String {
    fill_docx(t, &data, &FillOptions::default())
        .unwrap_err()
        .to_string()
}

#[test]
fn a_variable_is_replaced_and_escaped() {
    let t = docx(&p("Dear {{name}}, you owe {{amount}}."), &[], "");
    let out = fill(&t, json!({"name": "A & <b>B</b>", "amount": 12.5}));
    assert_eq!(texts(&out), ["Dear A & <b>B</b>, you owe 12.5."]);
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains("A &amp; &lt;b&gt;B&lt;/b&gt;"));
}

#[test]
fn data_is_never_evaluated_again() {
    let t = docx(&p("{{a}}"), &[], "");
    let out = fill(&t, json!({"a": "{{b}} {{#x}} \\{{ =cmd() \u{0}"}));
    assert_eq!(texts(&out), ["{{b}} {{#x}} \\{{ =cmd() "]);
}

#[test]
fn a_placeholder_split_over_runs_keeps_the_first_runs_formatting() {
    let body = "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hi {{na</w:t></w:r><w:proofErr w:type=\"spellStart\"/><w:r><w:rPr><w:i/></w:rPr><w:t>me</w:t></w:r><w:r><w:t xml:space=\"preserve\">}} and {{</w:t></w:r><w:r><w:t>other}}!</w:t></w:r></w:p>";
    let t = docx(body, &[], "");
    let out = fill(&t, json!({"name": "Sara", "other": "Omar"}));
    assert_eq!(texts(&out), ["Hi Sara and Omar!"]);
    let xml = part(&out, "word/document.xml");
    assert!(
        xml.contains("<w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Hi Sara</w:t>"),
        "{xml}"
    );
    // The italic run lost its text but is still there and well formed.
    assert!(xml.contains("<w:rPr><w:i/></w:rPr>"));
}

#[test]
fn a_table_row_repeats_with_its_formatting() {
    let row = |a: &str, b: &str| {
        format!(
            "<w:tr><w:trPr><w:cantSplit/></w:trPr><w:tc><w:tcPr><w:shd w:fill=\"EEEEEE\"/></w:tcPr>{}</w:tc><w:tc>{}</w:tc></w:tr>",
            p(a),
            p(b)
        )
    };
    let body = format!(
        "<w:tbl><w:tblPr/><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid>{}{}</w:tbl>{}",
        row("Item", "Price"),
        row("{{#items}}{{name}}", "{{price}}{{/items}}"),
        p("Total: {{total}}")
    );
    let t = docx(&body, &[], "");
    let out = fill(
        &t,
        json!({"items": [{"name": "Pen", "price": 1.5}, {"name": "قلم", "price": 2}], "total": 3.5}),
    );
    assert_eq!(
        texts(&out),
        ["Item|Price\nPen|1.5\nقلم|2", "Total: 3.5"].map(String::from)
    );
    let xml = part(&out, "word/document.xml");
    assert_eq!(xml.matches("<w:cantSplit/>").count(), 3);
    assert_eq!(xml.matches("EEEEEE").count(), 3);
    // An empty list leaves the header row only.
    let out = fill(&t, json!({"items": [], "total": 0}));
    assert_eq!(texts(&out)[0], "Item|Price");
}

#[test]
fn paragraphs_between_control_paragraphs_repeat() {
    let body = format!(
        "{}{}{}{}{}",
        p("Before"),
        p("{{#people}}"),
        p("Name: {{name}}"),
        p("{{/people}}"),
        p("After")
    );
    let t = docx(&body, &[], "");
    let out = fill(
        &t,
        json!({"people": [{"name": "A"}, {"name": "B"}, {"name": "C"}]}),
    );
    assert_eq!(
        texts(&out),
        ["Before", "Name: A", "Name: B", "Name: C", "After"]
    );
    let out = fill(&t, json!({"people": []}));
    assert_eq!(texts(&out), ["Before", "After"]);
}

#[test]
fn conditionals_else_and_comparisons() {
    let body = format!(
        "{}{}{}{}{}{}{}{}",
        p("{{?paid}}"),
        p("Paid"),
        p("{{else}}"),
        p("Due {{due}}"),
        p("{{/paid}}"),
        p("{{^paid}}"),
        p("Reminder"),
        p("{{/paid}}")
    );
    let t = docx(&body, &[], "");
    assert_eq!(texts(&fill(&t, json!({"paid": true, "due": 1}))), ["Paid"]);
    assert_eq!(
        texts(&fill(&t, json!({"paid": false, "due": 7}))),
        ["Due 7", "Reminder"]
    );
    let t = docx(
        &p("Status: {{?total > 100}}big{{else}}small{{/total}}."),
        &[],
        "",
    );
    assert_eq!(texts(&fill(&t, json!({"total": 500}))), ["Status: big."]);
    assert_eq!(texts(&fill(&t, json!({"total": 5}))), ["Status: small."]);
}

#[test]
fn inline_loops_repeat_text() {
    let t = docx(&p("Tags: {{#tags}}[{{.}}] {{/tags}}done"), &[], "");
    assert_eq!(
        texts(&fill(&t, json!({"tags": ["a", "b"]}))),
        ["Tags: [a] [b] done"]
    );
}

#[test]
fn arabic_values_get_right_to_left_run_properties() {
    let body = "<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val=\"28\"/></w:rPr><w:t>{{name}}</w:t></w:r><w:r><w:t xml:space=\"preserve\"> {{latin}}</w:t></w:r></w:p>";
    let t = docx(body, &[], "");
    let out = fill(&t, json!({"name": "محمد", "latin": "John"}));
    let xml = part(&out, "word/document.xml");
    assert!(
        xml.contains(
            "<w:rPr><w:b/><w:bCs/><w:sz w:val=\"28\"/><w:szCs w:val=\"28\"/><w:rtl/></w:rPr>"
        ),
        "{xml}"
    );
    // The Latin value does not change its run.
    assert_eq!(xml.matches("<w:rtl/>").count(), 1);
    assert_eq!(texts(&out), ["محمد John"]);
}

#[test]
fn all_missing_names_are_reported_together() {
    let t = docx(
        &format!("{}{}", p("{{a}} {{b.c}}"), p("{{#rows}}{{x}}{{/rows}}")),
        &[],
        "",
    );
    let e = err(&t, json!({}));
    assert!(
        e.contains("{{a}}") && e.contains("{{b.c}}") && e.contains("{{#rows}}"),
        "{e}"
    );
    assert!(
        e.contains("paragraph 1") && e.contains("document.xml"),
        "{e}"
    );
    let leave = FillOptions::default().missing(Missing::Leave);
    let out = fill_docx(&docx(&p("x {{a}} y"), &[], ""), &json!({}), &leave).unwrap();
    assert_eq!(texts(&out), ["x {{a}} y"]);
    let empty = FillOptions::default().missing(Missing::Empty);
    let out = fill_docx(&docx(&p("x {{a}} y"), &[], ""), &json!({}), &empty).unwrap();
    assert_eq!(texts(&out), ["x  y"]);
}

#[test]
fn hostile_templates_get_clear_errors() {
    for (body, needle) in [
        (p("{{#a}}x"), "never closed"),
        (p("x{{/a}}"), "closes nothing"),
        (
            format!(
                "{}{}{}{}",
                p("{{#a}}"),
                p("{{#b}}"),
                p("{{/a}}"),
                p("{{/b}}")
            ),
            "does not match",
        ),
        (p("{{a"), "never closed"),
        (p("{{a | nope}}"), "unknown formatter"),
        (p("{{else}}"), "outside any block"),
        (p("{{}}"), "empty tag"),
    ] {
        let t = docx(&body, &[], "");
        let e = Template::open(t).unwrap_err().to_string();
        assert!(e.contains(needle), "{needle}: {e}");
        assert!(e.contains("document.xml"), "{e}");
    }
    let deep: String = (0..70)
        .map(|i| format!("{{{{#a{i}}}}}"))
        .collect::<String>();
    let t = docx(&p(&deep), &[], "");
    assert!(Template::open(t)
        .unwrap_err()
        .to_string()
        .contains("nested more than"));
}

#[test]
fn headers_footers_and_notes_are_filled() {
    let hdr = format!(
        "<?xml version=\"1.0\"?><w:hdr {NS}><w:p><w:r><w:t>Ref {{{{ref}}}}</w:t></w:r></w:p></w:hdr>"
    );
    let rels = r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>"#;
    let t = docx(&p("Body {{x}}"), &[("word/header1.xml", hdr)], rels);
    let out = fill(&t, json!({"ref": "R-1", "x": "ok"}));
    assert!(part(&out, "word/header1.xml").contains("Ref R-1"));
    assert_eq!(texts(&out), ["Body ok"]);
}

#[test]
fn untouched_parts_are_copied_byte_for_byte() {
    let t = docx(&p("{{x}}"), &[("word/styles.xml", "<styles/>".into())], "");
    let out = fill(&t, json!({"x": 1}));
    let raw = |b: &[u8]| {
        let mut z = zip::ZipArchive::new(Cursor::new(b.to_vec())).unwrap();
        let f = z.by_name("word/styles.xml").unwrap();
        (f.crc32(), f.compressed_size())
    };
    assert_eq!(raw(&t), raw(&out));
}

#[test]
fn a_template_fills_the_same_every_time() {
    let t = Template::open(docx(&p("{{#a}}{{.}}{{/a}}"), &[], "")).unwrap();
    let d = json!({"a": [1, 2, 3]});
    let o = FillOptions::default();
    assert_eq!(t.fill(&d, &o).unwrap(), t.fill(&d, &o).unwrap());
    assert_eq!(t.names(), ["a"]);
}

#[test]
fn ids_are_unique_in_repeated_content() {
    let body = "<w:p><w:bookmarkStart w:id=\"3\" w:name=\"mark\"/><w:r><w:t>{{#a}}x</w:t></w:r><w:bookmarkEnd w:id=\"3\"/></w:p><w:p><w:r><w:t>{{/a}}</w:t></w:r></w:p>";
    // The opening paragraph is repeated with the bookmark in it: each copy gets its own id and name.
    let t = docx(body, &[], "");
    let out = fill(&t, json!({"a": [1, 2]}));
    let xml = part(&out, "word/document.xml");
    assert_eq!(xml.matches("bookmarkStart").count(), 2, "{xml}");
    let body = format!(
        "{}<w:p><w:bookmarkStart w:id=\"3\" w:name=\"mark\"/><w:r><w:t>{{{{n}}}}</w:t></w:r><w:bookmarkEnd w:id=\"3\"/></w:p>{}",
        p("{{#a}}"),
        p("{{/a}}")
    );
    let t = docx(&body, &[], "");
    let out = fill(&t, json!({"a": [{"n": 1}, {"n": 2}, {"n": 3}]}));
    let xml = part(&out, "word/document.xml");
    let ids: Vec<&str> = xml
        .split("bookmarkStart w:id=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    let names: Vec<&str> = xml
        .split("w:name=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        3,
        "{xml}"
    );
    assert_eq!(
        names.iter().collect::<std::collections::HashSet<_>>().len(),
        3,
        "{xml}"
    );
    for (i, id) in ids.iter().enumerate() {
        assert!(
            xml.contains(&format!("<w:bookmarkEnd w:id=\"{id}\"/>")),
            "{i} {xml}"
        );
    }
}

#[test]
fn a_template_with_hundreds_of_thousands_of_tags_compiles_fast() {
    // Variables in one paragraph, and many sibling blocks: linear time, no quadratic scans.
    let many_vars: String = "{{a}}".repeat(200_000);
    let t0 = std::time::Instant::now();
    let t = Template::open(docx(&p(&many_vars), &[], "")).unwrap();
    let out = t.fill(&json!({"a": "x"}), &FillOptions::default()).unwrap();
    assert!(texts(&out)[0].len() == 200_000);
    let blocks: String = (0..50_000).map(|_| p("{{#a}}") + &p("{{/a}}")).collect();
    let t = Template::open(docx(&blocks, &[], "")).unwrap();
    t.fill(&json!({"a": []}), &FillOptions::default()).unwrap();
    assert!(t0.elapsed().as_secs() < 20, "{:?}", t0.elapsed());
    // Over the cap: a clear error.
    let too_many: String = (0..210_000).map(|_| p("{{#a}}") + &p("{{/a}}")).collect();
    let e = Template::open(docx(&too_many, &[], ""))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("blocks in one part") || e.contains("too large"),
        "{e}"
    );
}

#[test]
fn a_block_with_nothing_in_it_is_fine() {
    let t = docx(
        &format!(
            "{}{}{}{}{}",
            p("a"),
            p("{{#x}}"),
            p("{{/x}}"),
            p("{{?y}}{{/y}}"),
            p("b")
        ),
        &[],
        "",
    );
    assert_eq!(
        texts(&fill(&t, json!({"x": [1, 2], "y": true}))),
        ["a", "b"]
    );
}

#[test]
fn text_boxes_and_nested_tables_are_filled() {
    let boxed = format!(
        "<w:p><w:r><w:pict xmlns:v=\"urn:schemas-microsoft-com:vml\"><v:shape><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>",
        p("Box {{x}}")
    );
    let t = docx(&boxed, &[], "");
    let out = fill(&t, json!({"x": 5}));
    assert!(part(&out, "word/document.xml").contains("Box 5"));
    // A table inside a cell, with its own row loop.
    let inner = format!(
        "<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>",
        p("{{#r}}{{.}}{{/r}}")
    );
    // The loop is inside one cell: inline.
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid><w:tr><w:tc>{inner}{}</w:tc></w:tr></w:tbl>{}",
        p("end"),
        p("after")
    );
    let out = fill(&docx(&body, &[], ""), json!({"r": ["a", "b"]}));
    assert!(texts(&out).join("\n").contains("ab"));
}

#[test]
fn a_picture_comes_from_bytes_the_caller_allowed_and_nowhere_else() {
    let png = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 8, 0, 0, 0, 4, 8, 2, 0, 0, 0],
    ]
    .concat();
    let hdr = format!("<?xml version=\"1.0\"?><w:hdr {NS}><w:p><w:r><w:t>{{{{%logo | width:\"2cm\"}}}}</w:t></w:r></w:p></w:hdr>");
    let rels = r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>"#;
    let t = docx(&p("Body"), &[("word/header1.xml", hdr)], rels);
    let tpl = Template::open(t).unwrap();
    let allowed = FillOptions::default()
        .images(fetlar::template::ImageAccess::new().named("logo.png", png.clone()));
    let out = tpl.fill(&json!({"logo": "logo.png"}), &allowed).unwrap();
    let h = part(&out, "word/header1.xml");
    assert!(
        h.contains("<wp:inline") && h.contains("r:embed=\"rIdFetlar1\""),
        "{h}"
    );
    assert!(part(&out, "word/_rels/header1.xml.rels").contains("media/fetlar1.png"));
    assert!(part(&out, "[Content_Types].xml").contains("Extension=\"png\""));
    let z = zip::ZipArchive::new(Cursor::new(out.clone())).unwrap();
    assert!(z
        .file_names()
        .any(|n| n.ok().is_some_and(|n| n == "word/media/fetlar1.png")));
    // The same picture twice is stored once.
    let hdr2 = format!("<?xml version=\"1.0\"?><w:hdr {NS}><w:p><w:r><w:t>{{{{%a}}}}{{{{%b}}}}</w:t></w:r></w:p></w:hdr>");
    let t2 = Template::open(docx(&p("Body"), &[("word/header1.xml", hdr2)], rels)).unwrap();
    let both = FillOptions::default().images(fetlar::template::ImageAccess::new().named("p", png));
    let out2 = t2.fill(&json!({"a": "p", "b": "p"}), &both).unwrap();
    assert_eq!(
        zip::ZipArchive::new(Cursor::new(out2))
            .unwrap()
            .file_names()
            .filter(|n| n.as_ref().is_ok_and(|n| n.contains("media/")))
            .count(),
        1
    );
    // Anything else is refused, with the name of the placeholder.
    for bad in [
        "/etc/passwd",
        "../x.png",
        "http://example.com/a.png",
        "nothere.png",
    ] {
        let e = tpl
            .fill(&json!({"logo": bad}), &FillOptions::default())
            .unwrap_err()
            .to_string();
        assert!(e.contains("{{%logo"), "{e}");
    }
}

#[test]
fn tags_at_different_levels_are_refused() {
    let body = "<w:p><w:r><w:t>{{#a}}x</w:t></w:r><w:hyperlink><w:r><w:t>{{/a}}</w:t></w:r></w:hyperlink></w:p>";
    let e = Template::open(docx(body, &[], "")).unwrap_err().to_string();
    assert!(e.contains("same level"), "{e}");
}

#[test]
fn a_table_whose_rows_all_repeat_disappears_with_an_empty_list() {
    let body = format!(
        "{}<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>{}",
        p("before"),
        p("{{#rows}}{{.}}"),
        p("{{/rows}}"),
        p("after")
    );
    let t = docx(&body, &[], "");
    assert_eq!(texts(&fill(&t, json!({"rows": []}))), ["before", "after"]);
    let xml = part(&fill(&t, json!({"rows": []})), "word/document.xml");
    assert!(!xml.contains("<w:tbl>"), "{xml}");
    assert_eq!(
        texts(&fill(&t, json!({"rows": ["a", "b"]}))),
        ["before", "a\nb", "after"]
    );
}

fn fixture_t(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/template/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn zpart(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

#[test]
fn a_footnote_in_a_loop_gets_a_note_per_copy_filled_with_its_item() {
    let data = serde_json::json!({"items": ["a", "b", "c"], "fnv": "X"});
    let out =
        fetlar::template::fill_docx(&fixture_t("notes_loop.docx"), &data, &Default::default())
            .unwrap();
    let d = zpart(&out, "word/document.xml");
    let n = zpart(&out, "word/footnotes.xml");
    for id in ["1", "2", "3"] {
        assert!(
            d.contains(&format!("footnoteReference w:id=\"{id}\"")),
            "{d}"
        );
        assert!(n.contains(&format!("<w:footnote w:id=\"{id}\"")), "{n}");
    }
    for t in ["Note for a (X)", "Note for b (X)", "Note for c (X)"] {
        assert!(n.contains(t), "{n}");
    }
}

#[test]
fn an_arabic_value_gets_its_own_run_and_the_literal_keeps_its_properties() {
    let data = serde_json::json!({"v": "مرحبا 123"});
    let out =
        fetlar::template::fill_docx(&fixture_t("arabic_in_run.docx"), &data, &Default::default())
            .unwrap();
    let d = zpart(&out, "word/document.xml");
    assert!(d.contains("<w:t xml:space=\"preserve\">Latin literal (1): </w:t></w:r><w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space=\"preserve\">مرحبا 123</w:t></w:r><w:r><w:t xml:space=\"preserve\"> end.</w:t>"), "{d}");
    // Bold switched off stays off; bold on gets its complex-script twin.
    assert!(!d.contains("<w:bCs w:val=\"0\"/>") && !d.contains("<w:bCs/><w:rtl/></w:rPr><w:t xml:space=\"preserve\">مرحبا 123</w:t></w:r><w:r><w:rPr><w:b w:val=\"0\"/>"), "{d}");
    assert!(d.contains("<w:b/><w:bCs/>"), "{d}");
}

#[test]
fn filling_a_filled_file_again_with_pictures_picks_unused_names_and_ids() {
    use std::io::{Read, Write};
    let png = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 8, 0, 0, 0, 4, 8, 2, 0, 0, 0],
    ]
    .concat();
    let hdr = format!(
        "<?xml version=\"1.0\"?><w:hdr {NS}><w:p><w:r><w:t>{{{{%logo}}}}</w:t></w:r></w:p></w:hdr>"
    );
    let rels = r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>"#;
    let opts = FillOptions::default().images(fetlar::template::ImageAccess::new().named("p", png));
    let first = Template::open(docx(&p("Body"), &[("word/header1.xml", hdr)], rels))
        .unwrap()
        .fill(&json!({"logo": "p"}), &opts)
        .unwrap();
    // Make the filled file a template again: one more picture placeholder in the header.
    let mut z = zip::ZipArchive::new(Cursor::new(first)).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().into_owned();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        if name == "word/header1.xml" {
            let t = String::from_utf8(b)
                .unwrap()
                .replace("</w:p>", "<w:r><w:t>{{%logo}}</w:t></w:r></w:p>");
            b = t.into_bytes();
        }
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(&b).unwrap();
    }
    let again = w.finish().unwrap().into_inner();
    let out = fetlar::template::fill_docx(&again, &json!({"logo": "p"}), &opts).unwrap();
    let z = zip::ZipArchive::new(Cursor::new(out.clone())).unwrap();
    let names: Vec<String> = z
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "{names:?}");
    let r = part(&out, "word/_rels/header1.xml.rels");
    let ids: Vec<&str> = r
        .split(" Id=\"")
        .skip(1)
        .map(|c| c.split('"').next().unwrap())
        .collect();
    let mut u = ids.clone();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), ids.len(), "{r}");
}

fn rewrite_ct(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut z = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().into_owned();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        if name == "[Content_Types].xml" {
            b = String::from_utf8(b).unwrap().replace(from, to).into_bytes();
        }
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(&b).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn a_dotx_fills_into_a_document_and_macro_files_are_refused() {
    let base = docx(&p("Hi {{n}}"), &[], "");
    let dotx = rewrite_ct(&base, "document.main+xml", "template.main+xml");
    let out = fetlar::template::fill_docx(&dotx, &json!({"n": "x"}), &Default::default()).unwrap();
    let ct = part(&out, "[Content_Types].xml");
    assert!(
        ct.contains("wordprocessingml.document.main+xml") && !ct.contains("template.main"),
        "{ct}"
    );
    let docm = rewrite_ct(&base, "document.main+xml", "document.macroEnabled.main+xml");
    let e =
        fetlar::template::fill_docx(&docm, &json!({"n": "x"}), &Default::default()).unwrap_err();
    assert!(e.to_string().contains("Macro-enabled"), "{e}");
}

#[test]
fn thousands_of_small_parts_with_placeholders_fail_fast_with_a_clear_error() {
    let t0 = std::time::Instant::now();
    let e = Template::open(fixture_t("many_headers.docx"))
        .unwrap_err()
        .to_string();
    assert!(e.contains("too large to fill"), "{e}");
    assert!(t0.elapsed().as_secs() < 10, "{:?}", t0.elapsed());
}

#[test]
fn placeholders_in_word_comments_are_reported() {
    let comments = format!("<?xml version=\"1.0\"?><w:comments {NS}><w:comment w:id=\"0\"><w:p><w:r><w:t>{{{{x}}}}</w:t></w:r></w:p></w:comment></w:comments>");
    let t = Template::open(docx(&p("Hi {{x}}"), &[("word/comments.xml", comments)], "")).unwrap();
    let (_, report) = t
        .fill_report(&json!({"x": 1}), &FillOptions::default())
        .unwrap();
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert_eq!(report.warnings[0].part, "word/comments.xml");
}

fn with_parts(base: &[u8], extra: &[(&str, &str)]) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut z = zip::ZipArchive::new(Cursor::new(base.to_vec())).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().into_owned();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(&b).unwrap();
    }
    for (n, c) in extra {
        w.start_file(*n, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(c.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn external_references_are_reported_and_can_be_stripped_or_refused() {
    let settings = format!("<?xml version=\"1.0\"?><w:settings {NS}><w:zoom w:percent=\"100\"/><w:attachedTemplate r:id=\"rId1\"/></w:settings>");
    let srels = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate\" Target=\"file:///C:/x.dotm\" TargetMode=\"External\"/></Relationships>";
    let t = with_parts(
        &docx(
            &p("Hi {{x}}"),
            &[],
            "<Relationship Id=\"rIdS\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" Target=\"settings.xml\"/>",
        ),
        &[
            ("word/settings.xml", &settings),
            ("word/_rels/settings.xml.rels", srels),
        ],
    );
    let tpl = Template::open(t).unwrap();
    let (out, rep) = tpl
        .fill_report(&json!({"x": 1}), &FillOptions::default())
        .unwrap();
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.kind == fetlar::template::WarningKind::External),
        "{rep:?}"
    );
    assert!(zpart(&out, "word/settings.xml").contains("attachedTemplate"));
    let (out, rep) = tpl
        .fill_report(
            &json!({"x": 1}),
            &FillOptions::default().strip_external(true),
        )
        .unwrap();
    assert!(!zpart(&out, "word/settings.xml").contains("attachedTemplate"));
    assert!(!zpart(&out, "word/_rels/settings.xml.rels").contains("attachedTemplate"));
    assert!(
        rep.warnings.iter().any(|w| w.message.contains("removed")),
        "{rep:?}"
    );
    // A field that reads another file is refused.
    let body = "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText> DDEAUTO cmd \"x\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>";
    let tpl = Template::open(docx(&format!("{body}{}", p("{{x}}")), &[], "")).unwrap();
    assert!(tpl.fill(&json!({"x": 1}), &FillOptions::default()).is_ok());
    let e = tpl
        .fill(
            &json!({"x": 1}),
            &FillOptions::default().strip_external(true),
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("DDEAUTO"), "{e}");
}
