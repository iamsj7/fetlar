//! Edit in place: Word.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, Edit, EditOptions};
use fetlar::{Options, RenderOptions};
use support::*;

fn replace(find: &str, with: &str) -> Edit {
    Edit::Replace {
        find: find.into(),
        with: with.into(),
        expect: None,
        slide: None,
        notes: false,
    }
}

fn opts() -> EditOptions {
    EditOptions {
        date: Some("2026-12-03T10:00:00Z".into()),
        ..EditOptions::default()
    }
}

fn plain_opts() -> EditOptions {
    EditOptions {
        track: false,
        ..opts()
    }
}

fn read_md(bytes: &[u8], marks_on: bool) -> String {
    let o = if marks_on {
        marks()
    } else {
        Options::default()
    };
    fetlar::read_bytes(bytes.to_vec(), &o)
        .unwrap()
        .to_markdown(&RenderOptions::default())
}

fn run(
    body: &str,
    edits: &[Edit],
    o: &EditOptions,
) -> (Vec<u8>, Vec<u8>, fetlar::edit::EditReport) {
    let d = docx(body);
    let (out, rep) = edit(&d, None, edits, o).unwrap();
    (d, out, rep)
}

fn ids_of(xml: &str) -> Vec<u32> {
    let doc = roxmltree::Document::parse(xml).unwrap();
    doc.descendants()
        .filter(|n| matches!(n.tag_name().name(), "ins" | "del") && n.has_attribute((W, "id")))
        .map(|n| n.attribute((W, "id")).unwrap().parse().unwrap())
        .collect()
}

const P1: &str = r#"<w:p><w:r><w:t>Pay within 30 days of invoice.</w:t></w:r></w:p>"#;

#[test]
fn replace_tracked() {
    let (_, out, rep) = run(P1, &[replace("30 days", "45 days")], &opts());
    assert!(rep.tracked);
    assert_eq!(rep.applied.len(), 1);
    assert_eq!(rep.applied[0].count, 1);
    assert_eq!(rep.applied[0].location, "paragraph 1");
    let md = read_md(&out, true);
    assert!(md.contains(">30 days</del><ins "), "{md}");
    assert!(md.contains(">45 days</ins> of invoice."), "{md}");
    let xml = part(&out, "word/document.xml");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    for name in ["ins", "del"] {
        let n = doc
            .descendants()
            .find(|n| n.tag_name().name() == name)
            .unwrap();
        assert_eq!(n.attribute((W, "author")), Some("Fetlar"));
        assert_eq!(n.attribute((W, "date")), Some("2026-12-03T10:00:00Z"));
        assert!(n.attribute((W, "id")).is_some());
    }
    // The plain read shows the new text only.
    assert_eq!(
        read_md(&out, false).trim(),
        "Pay within 45 days of invoice."
    );
}

#[test]
fn replace_plain() {
    let (d, out, rep) = run(P1, &[replace("30 days", "45 days")], &plain_opts());
    assert!(!rep.tracked);
    assert_eq!(
        read_md(&out, false).trim(),
        "Pay within 45 days of invoice."
    );
    assert!(!part(&out, "word/document.xml").contains("w:ins"));
    same_entries_except(&d, &out, &["word/document.xml"]);
}

#[test]
fn replace_across_runs_tracked() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">The </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>Pay</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>ment</w:t></w:r><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve"> due</w:t></w:r><w:r><w:t>.</w:t></w:r></w:p>"#;
    let (_, out, _) = run(body, &[replace("Payment due", "Invoice")], &opts());
    let xml = part(&out, "word/document.xml");
    // The new text has the first run's formatting (bold).
    assert!(
        xml.contains(
            r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Invoice</w:t></w:r></w:ins>"#
        ),
        "{xml}"
    );
    // The deleted runs keep their own.
    assert!(
        xml.contains(r#"<w:rPr><w:b/></w:rPr><w:delText xml:space="preserve">Pay</w:delText>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:rPr><w:i/></w:rPr><w:delText xml:space="preserve">ment</w:delText>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:rPr><w:u w:val="single"/></w:rPr><w:delText xml:space="preserve"> due</w:delText>"#), "{xml}");
    assert_eq!(read_md(&out, false).trim(), "The Invoice.");
    assert!(read_md(&out, true).contains("Invoice"));
}

#[test]
fn replace_inside_existing_ins() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Fee: </w:t></w:r><w:ins w:id="5" w:author="Bo" w:date="2026-03-03T10:00:00Z"><w:r><w:t>ten dollars</w:t></w:r><w:r><w:t xml:space="preserve"> plus tax</w:t></w:r></w:ins><w:del w:id="6" w:author="Bo" w:date="2026-03-03T10:00:00Z"><w:r><w:delText>ten dollars</w:delText></w:r></w:del></w:p>"#;
    let one = Edit::Replace {
        find: "ten dollars".into(),
        with: "$10".into(),
        expect: Some(1),
        slide: None,
        notes: false,
    };
    let (_, out, rep) = run(body, &[one], &opts());
    assert_eq!(rep.applied[0].count, 1, "deleted text is not matched");
    let xml = part(&out, "word/document.xml");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    // Valid nesting: no insertion inside an insertion, and the old text is a deletion inside Bo's.
    for n in doc.descendants().filter(|n| n.tag_name().name() == "ins") {
        assert!(
            !n.ancestors().skip(1).any(|a| a.tag_name().name() == "ins"),
            "nested insertion in {xml}"
        );
    }
    assert!(
        xml.contains(r#"<w:ins w:id="5" w:author="Bo" w:date="2026-03-03T10:00:00Z"><w:del "#),
        "{xml}"
    );
    let ids = ids_of(&xml);
    let mut uniq = ids.clone();
    uniq.sort_unstable();
    uniq.dedup();
    assert_eq!(uniq.len(), ids.len(), "ids repeat: {ids:?}");
    // Bo's insertion continues after the new text, so the rest keeps its author.
    assert!(xml.contains(r#"w:author="Bo" w:date="2026-03-03T10:00:00Z"><w:r><w:t xml:space="preserve"> plus tax"#), "{xml}");
    assert_eq!(read_md(&out, false).trim(), "Fee: $10 plus tax");
}

fn multi_part_docx() -> Vec<u8> {
    let body = r#"<w:p><w:r><w:t>Acme Ltd body</w:t></w:r><w:r><w:drawing><wp:inline><a:graphic><a:graphicData uri="x"><w:txbxContent><w:p><w:r><w:t>Acme in a box</w:t></w:r></w:p></w:txbxContent></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Acme cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[
                rel("h1", "header", "header1.xml"),
                rel("f1", "footnotes", "footnotes.xml"),
            ]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#
            ),
        ),
        (
            "word/header1.xml",
            format!(r#"<w:hdr xmlns:w="{W}"><w:p><w:r><w:t>Acme header</w:t></w:r></w:p></w:hdr>"#),
        ),
        (
            "word/footnotes.xml",
            format!(
                r#"<w:footnotes xmlns:w="{W}"><w:footnote w:id="1"><w:p><w:r><w:t>Acme note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
            ),
        ),
    ])
}

#[test]
fn replace_counts_headers_and_tables() {
    let d = multi_part_docx();
    let mk = |expect| Edit::Replace {
        find: "Acme".into(),
        with: "Globex".into(),
        expect: Some(expect),
        slide: None,
        notes: false,
    };
    assert!(edit(&d, None, &[mk(4)], &plain_opts()).is_err());
    let (out, rep) = edit(&d, None, &[mk(5)], &plain_opts()).unwrap();
    assert_eq!(rep.applied[0].count, 5);
    assert!(
        rep.applied[0].location.contains("header paragraph 1"),
        "{:?}",
        rep.applied
    );
    assert!(
        rep.applied[0].location.contains("footnote paragraph"),
        "{:?}",
        rep.applied
    );
    for (p, text) in [
        ("word/document.xml", "Globex Ltd body"),
        ("word/document.xml", "Globex in a box"),
        ("word/document.xml", "Globex cell"),
        ("word/header1.xml", "Globex header"),
        ("word/footnotes.xml", "Globex note"),
    ] {
        let x = part(&out, p);
        assert!(x.contains(text), "{p}: {x}");
        assert!(!x.contains("Acme"), "{p}: {x}");
    }
    same_entries_except(
        &d,
        &out,
        &[
            "word/document.xml",
            "word/header1.xml",
            "word/footnotes.xml",
        ],
    );
    // Tracked, the text in the text box inside a paragraph with a match of its own is edited too.
    let (out, _) = edit(&d, None, &[mk(5)], &opts()).unwrap();
    let x = part(&out, "word/document.xml");
    assert_eq!(x.matches("<w:ins ").count(), 3, "{x}");
    assert_eq!(x.matches("<w:del ").count(), 3, "{x}");
    roxmltree::Document::parse(&x).unwrap();
}

#[test]
fn expect_mismatch_fails() {
    let body = r#"<w:p><w:r><w:t>a b a b a</w:t></w:r></w:p>"#;
    let d = docx(body);
    let e = |n| Edit::Replace {
        find: "a".into(),
        with: "c".into(),
        expect: Some(n),
        slide: None,
        notes: false,
    };
    let err = edit(&d, None, &[e(2)], &opts()).unwrap_err().to_string();
    assert!(
        err.contains("expected 2") && err.contains("found 3"),
        "{err}"
    );
    assert!(edit(&d, None, &[e(3)], &opts()).is_ok());
}

#[test]
fn no_match_fails_and_a_batch_is_all_or_nothing() {
    let d = docx(P1);
    let err = edit(&d, None, &[replace("nothing here", "x")], &opts())
        .unwrap_err()
        .to_string();
    assert!(err.contains("no match"), "{err}");
    // The second edit fails, so the first one is not returned either.
    assert!(edit(
        &d,
        None,
        &[replace("30", "31"), replace("zzz", "y")],
        &opts()
    )
    .is_err());
    // Edits apply one after the other: the second sees the first one's result.
    let (out, rep) = edit(
        &d,
        None,
        &[replace("30", "31"), replace("31", "32")],
        &plain_opts(),
    )
    .unwrap();
    assert_eq!(rep.applied.len(), 2);
    assert_eq!(
        read_md(&out, false).trim(),
        "Pay within 32 days of invoice."
    );
}

#[test]
fn replace_rtl_keeps_bidi() {
    let body = r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/><w:lang w:bidi="ar-SA"/></w:rPr><w:t>مرحبا بالعالم الجميل</w:t></w:r></w:p>"#;
    let (_, out, _) = run(body, &[replace("بالعالم", "يا صديقي")], &opts());
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains("<w:pPr><w:bidi/></w:pPr>"), "{xml}");
    assert!(
        xml.contains(r#"<w:ins "#) && xml.contains(r#"<w:rPr><w:rtl/><w:lang w:bidi="ar-SA"/></w:rPr><w:t xml:space="preserve">يا صديقي</w:t>"#),
        "{xml}"
    );
    assert_eq!(xml.matches("<w:rtl/>").count(), 4, "{xml}");
    let (_, out, _) = run(body, &[replace("بالعالم", "يا صديقي")], &plain_opts());
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains("<w:bidi/>") && xml.contains("<w:rtl/>"));
    assert_eq!(read_md(&out, false).trim(), "مرحبا يا صديقي الجميل");
}

#[test]
fn ids_above_max() {
    let body = r#"<w:p><w:bookmarkStart w:id="41" w:name="x"/><w:r><w:t>one two</w:t></w:r><w:bookmarkEnd w:id="41"/></w:p><w:p><w:ins w:id="99" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>three</w:t></w:r></w:ins></w:p>"#;
    let (_, out, _) = run(body, &[replace("one", "1"), replace("two", "2")], &opts());
    let xml = part(&out, "word/document.xml");
    let mut ids = ids_of(&xml);
    ids.retain(|i| *i != 99);
    assert_eq!(ids.len(), 4);
    assert!(ids.iter().all(|i| *i > 99), "{ids:?}");
    let mut u = ids.clone();
    u.sort_unstable();
    u.dedup();
    assert_eq!(u.len(), ids.len());
}

#[test]
fn untouched_paragraphs_keep_their_bytes_and_text_is_escaped() {
    let odd = r#"<w:p w:rsidR="00AB12"  ><w:pPr><w:jc w:val="center"/></w:pPr><w:r w:rsidRPr="1"><w:t>Keep   me &amp; mine</w:t></w:r></w:p>"#;
    let body = format!(r#"{odd}<w:p><w:r><w:t>A&amp;B &lt;x&gt;</w:t></w:r></w:p>"#);
    let (_, out, _) = run(&body, &[replace("A&B", "C<D>&E")], &plain_opts());
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains(odd), "{xml}");
    assert!(xml.contains("C&lt;D&gt;&amp;E &lt;x&gt;"), "{xml}");
    roxmltree::Document::parse(&xml).unwrap();
    let doc = fetlar::read_bytes(out.clone(), &Options::default()).unwrap();
    assert!(doc
        .to_text(&RenderOptions::default())
        .contains("C<D>&E <x>"));
    // A line break in the new text is refused.
    let d = docx(P1);
    assert!(edit(&d, None, &[replace("30", "a\nb")], &opts()).is_err());
}

#[test]
fn hidden_text_and_fields_are_not_matched() {
    let body = r#"<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>secret</w:t></w:r><w:r><w:instrText xml:space="preserve"> PAGE secret </w:instrText></w:r><w:r><w:t>open secret</w:t></w:r></w:p>"#;
    let one = Edit::Replace {
        find: "secret".into(),
        with: "x".into(),
        expect: Some(1),
        slide: None,
        notes: false,
    };
    let (_, out, _) = run(body, &[one], &plain_opts());
    let xml = part(&out, "word/document.xml");
    assert!(
        xml.contains("<w:vanish/></w:rPr><w:t>secret</w:t>"),
        "{xml}"
    );
    assert!(xml.contains("open x"), "{xml}");
}

// ---- Task E3: paragraphs, rows, comments, accept and reject ----

const LIST: &str = r#"<w:p><w:pPr><w:pStyle w:val="ListParagraph"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>First item</w:t></w:r></w:p><w:p><w:r><w:t>Second item</w:t></w:r></w:p>"#;

fn insert_after(find: &str, text: &str) -> Edit {
    Edit::InsertParagraphAfter {
        find: find.into(),
        text: text.into(),
    }
}

#[test]
fn insert_paragraph_after_tracked() {
    let (_, out, rep) = run(LIST, &[insert_after("First item", "New item")], &opts());
    assert_eq!(rep.applied[0].count, 1);
    let xml = part(&out, "word/document.xml");
    // Same style and numbering, the paragraph mark and the run are insertions.
    let want = r#"<w:p><w:pPr><w:pStyle w:val="ListParagraph"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr><w:rPr><w:ins w:id="1" w:author="Fetlar" w:date="2026-12-03T10:00:00Z"/></w:rPr></w:pPr><w:ins w:id="2" w:author="Fetlar" w:date="2026-12-03T10:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">New item</w:t></w:r></w:ins></w:p><w:p><w:r><w:t>Second item</w:t></w:r></w:p>"#;
    assert!(xml.contains(want), "{xml}");
    let md = read_md(&out, true);
    assert!(md.contains("<ins ") && md.contains("New item"), "{md}");
    assert_eq!(read_md(&out, false).matches("item").count(), 3);
    // Plain: no marks.
    let (d, out, _) = run(
        LIST,
        &[insert_after("First item", "New item")],
        &plain_opts(),
    );
    assert!(!part(&out, "word/document.xml").contains("w:ins"));
    same_entries_except(&d, &out, &["word/document.xml"]);
}

#[test]
fn insert_paragraph_after_ambiguous_fails() {
    let body =
        r#"<w:p><w:r><w:t>Total due</w:t></w:r></w:p><w:p><w:r><w:t>Total paid</w:t></w:r></w:p>"#;
    let d = docx(body);
    let e = edit(&d, None, &[insert_after("Total", "x")], &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("2 paragraphs"), "{e}");
    assert!(edit(&d, None, &[insert_after("Total due", "x")], &opts()).is_ok());
    assert!(edit(&d, None, &[insert_after("nope", "x")], &opts()).is_err());
}

#[test]
fn delete_paragraph_tracked_and_plain() {
    let body = r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Drop this one</w:t></w:r></w:p><w:p><w:r><w:t>Keep too</w:t></w:r></w:p>"#;
    let del = Edit::DeleteParagraph {
        find: "Drop this".into(),
    };
    let (_, out, _) = run(body, std::slice::from_ref(&del), &opts());
    let xml = part(&out, "word/document.xml");
    assert!(
        xml.contains(r#"<w:jc w:val="center"/><w:rPr><w:del w:id="#),
        "{xml}"
    );
    assert!(
        xml.contains("<w:delText xml:space=\"preserve\">")
            || xml.contains("<w:delText>Drop this one"),
        "{xml}"
    );
    let md = read_md(&out, true);
    assert!(md.contains("<del ") && md.contains("Drop this one"), "{md}");
    assert!(!read_md(&out, false).contains("Drop this"));
    // Plain: the paragraph is gone.
    let (d, out, _) = run(body, std::slice::from_ref(&del), &plain_opts());
    assert!(!part(&out, "word/document.xml").contains("Drop"));
    assert_eq!(
        read_md(&out, false).split_whitespace().collect::<Vec<_>>(),
        ["Keep", "Keep", "too"]
    );
    same_entries_except(&d, &out, &["word/document.xml"]);
    // The only paragraph of a table cell cannot be removed without tracking.
    let cell =
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Alone</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let one = Edit::DeleteParagraph {
        find: "Alone".into(),
    };
    assert!(edit(&docx(cell), None, std::slice::from_ref(&one), &plain_opts()).is_err());
    assert!(edit(&docx(cell), None, &[one], &opts()).is_ok());
}

const TABLE: &str = r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Qty</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:cantSplit/></w:trPr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Widget</w:t></w:r></w:p></w:tc><w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>10</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;

#[test]
fn insert_row_after_copies_formatting() {
    let e = Edit::InsertRowAfter {
        find: "Widget".into(),
        cells: vec!["Gadget".into(), "7".into()],
    };
    let (_, out, _) = run(TABLE, std::slice::from_ref(&e), &opts());
    let xml = part(&out, "word/document.xml");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let rows: Vec<_> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "tr")
        .collect();
    assert_eq!(rows.len(), 3);
    let new = rows[2];
    let src = &xml[new.range()];
    assert!(src.contains("<w:cantSplit/><w:ins "), "{src}");
    assert!(src.contains(r#"<w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr>"#), "{src}");
    assert!(src.contains(r#"<w:jc w:val="right"/>"#), "{src}");
    assert!(
        src.contains(r#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Gadget</w:t>"#),
        "{src}"
    );
    let md = read_md(&out, false);
    assert!(md.contains("Gadget") && md.contains("Widget"), "{md}");
    // Wrong number of cells.
    let bad = Edit::InsertRowAfter {
        find: "Widget".into(),
        cells: vec!["only one".into()],
    };
    let err = edit(&docx(TABLE), None, &[bad], &opts())
        .unwrap_err()
        .to_string();
    assert!(err.contains("2 cells"), "{err}");
    // Untracked: no insertion marks.
    let (_, out, _) = run(TABLE, &[e], &plain_opts());
    assert!(!part(&out, "word/document.xml").contains("w:ins"));
}

#[test]
fn comment_added() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Pay within </w:t></w:r><w:r><w:t>30 days</w:t></w:r><w:r><w:t xml:space="preserve"> please.</w:t></w:r></w:p>"#;
    let c = Edit::Comment {
        find: "within 30 days".into(),
        text: "Check with legal".into(),
    };
    let (d, out, _) = run(body, std::slice::from_ref(&c), &opts());
    let e = entries(&out);
    assert!(e.contains_key("word/comments.xml"));
    let comments = part(&out, "word/comments.xml");
    assert!(
        comments.contains(r#"w:author="Fetlar""#) && comments.contains("Check with legal"),
        "{comments}"
    );
    roxmltree::Document::parse(&comments).unwrap();
    assert!(part(&out, "word/_rels/document.xml.rels").contains("relationships/comments"));
    assert!(part(&out, "[Content_Types].xml").contains("/word/comments.xml"));
    let xml = part(&out, "word/document.xml");
    assert!(
        xml.contains("<w:commentRangeStart") && xml.contains("<w:commentReference"),
        "{xml}"
    );
    roxmltree::Document::parse(&xml).unwrap();
    let md = read_md(&out, true);
    assert!(
        md.contains("Check with legal") && md.contains("Fetlar"),
        "{md}"
    );
    assert_eq!(read_md(&out, false).trim(), "Pay within 30 days please.");
    same_entries_except(
        &d,
        &out,
        &[
            "word/document.xml",
            "word/comments.xml",
            "word/_rels/document.xml.rels",
            "[Content_Types].xml",
        ],
    );
    // An existing comments part is extended, with ids above the existing ones.
    let existing = r#"<w:comment w:id="7" w:author="Ann" w:date="2026-01-01T00:00:00Z"><w:p><w:r><w:t>Old note</w:t></w:r></w:p></w:comment>"#;
    let d2 = docx_with(body, Some(existing));
    let (out2, _) = edit(&d2, None, &[c], &opts()).unwrap();
    let comments = part(&out2, "word/comments.xml");
    assert!(
        comments.contains("Old note") && comments.contains("Check with legal"),
        "{comments}"
    );
    assert!(comments.contains(r#"w:id="8""#), "{comments}");
    same_entries_except(&d2, &out2, &["word/document.xml", "word/comments.xml"]);
    // No match: an error.
    let none = Edit::Comment {
        find: "absent".into(),
        text: "x".into(),
    };
    assert!(edit(&d2, None, &[none], &opts()).is_err());
}

const TRACKED_DOC: &str = r#"<w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>added </w:t></w:r></w:ins><w:del w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del><w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>bold</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/><w:pPrChange w:id="4" w:author="A" w:date="2026-01-01T00:00:00Z"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:moveFrom w:id="5" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>moved away</w:delText></w:r></w:moveFrom><w:moveTo w:id="6" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>moved here</w:t></w:r></w:moveTo></w:p><w:p><w:pPr><w:rPr><w:ins w:id="7" w:author="A" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr><w:ins w:id="8" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>whole new paragraph</w:t></w:r></w:ins></w:p><w:p><w:pPr><w:rPr><w:del w:id="9" w:author="A" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr><w:del w:id="10" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>whole old paragraph</w:delText></w:r></w:del></w:p><w:p><w:r><w:t>Last</w:t></w:r></w:p>"#;

#[test]
fn accept_and_reject_all() {
    let d = docx(TRACKED_DOC);
    let acc = [Edit::AcceptChanges];
    let (out, rep) = edit(&d, None, &acc, &opts()).unwrap();
    assert!(rep.applied[0].count >= 8, "{:?}", rep.applied);
    let xml = part(&out, "word/document.xml");
    roxmltree::Document::parse(&xml).unwrap();
    for bad in [
        "<w:ins",
        "<w:del",
        "moveFrom",
        "moveTo",
        "rPrChange",
        "pPrChange",
        "delText",
    ] {
        assert!(!xml.contains(bad), "{bad} left in {xml}");
    }
    let md = read_md(&out, true);
    assert!(!md.contains("<ins") && !md.contains("<del"), "{md}");
    let text = read_md(&out, false);
    let words: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(
        words,
        [
            "Keep",
            "added",
            "bold",
            "moved",
            "here",
            "whole",
            "new",
            "paragraph",
            "Last"
        ],
        "{text}"
    );
    assert!(xml.contains(r#"<w:jc w:val="center"/>"#) && xml.contains("<w:b/>"));
    same_entries_except(&d, &out, &["word/document.xml"]);

    let rej = [Edit::RejectChanges];
    let (out, _) = edit(&d, None, &rej, &opts()).unwrap();
    let xml = part(&out, "word/document.xml");
    roxmltree::Document::parse(&xml).unwrap();
    for bad in [
        "<w:ins",
        "<w:del",
        "moveFrom",
        "moveTo",
        "rPrChange",
        "pPrChange",
        "delText",
    ] {
        assert!(!xml.contains(bad), "{bad} left in {xml}");
    }
    let text = read_md(&out, false);
    let words: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(
        words,
        [
            "Keep",
            "removed",
            "bold",
            "moved",
            "away",
            "whole",
            "old",
            "paragraph",
            "Last"
        ],
        "{text}"
    );
    // The old properties are back.
    assert!(
        xml.contains(r#"<w:jc w:val="left"/>"#) && !xml.contains(r#"<w:jc w:val="center"/>"#),
        "{xml}"
    );
    assert!(!xml.contains("<w:b/>"), "{xml}");
}

#[test]
fn accept_removes_a_tracked_row_and_reject_drops_an_inserted_one() {
    let e = Edit::InsertRowAfter {
        find: "Widget".into(),
        cells: vec!["Gadget".into(), "7".into()],
    };
    let (tracked, _) = edit(&docx(TABLE), None, &[e], &opts()).unwrap();
    let (rej, _) = edit(&tracked, None, &[Edit::RejectChanges], &opts()).unwrap();
    assert!(!read_md(&rej, false).contains("Gadget"));
    assert!(read_md(&rej, false).contains("Widget"));
    let (acc, _) = edit(&tracked, None, &[Edit::AcceptChanges], &opts()).unwrap();
    assert!(read_md(&acc, false).contains("Gadget"));
    assert!(!part(&acc, "word/document.xml").contains("<w:ins"));
}

#[test]
fn accept_after_tracked_equals_plain() {
    let body = format!("{P1}{LIST}");
    let d = docx(&body);
    let edits = [
        replace("30 days", "45 days"),
        insert_after("First item", "Inserted"),
        Edit::DeleteParagraph {
            find: "Second item".into(),
        },
    ];
    let (tracked, _) = edit(&d, None, &edits, &opts()).unwrap();
    let (plain, _) = edit(&d, None, &edits, &plain_opts()).unwrap();
    let (accepted, _) = edit(&tracked, None, &[Edit::AcceptChanges], &opts()).unwrap();
    assert_eq!(read_md(&accepted, false), read_md(&plain, false));
    assert_eq!(read_md(&accepted, true), read_md(&plain, true));
    // And rejecting gives back the original text.
    let (rejected, _) = edit(&tracked, None, &[Edit::RejectChanges], &opts()).unwrap();
    assert_eq!(read_md(&rejected, false), read_md(&d, false));
}

#[test]
fn forced_edit_of_a_signed_file() {
    let d = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>a</w:t></w:r></w:p></w:body></w:document>"#
            ),
        ),
        ("_xmlsignatures/s.xml", "<S/>".into()),
    ]);
    let forced = EditOptions {
        force: true,
        ..opts()
    };
    let (out, _) = edit(&d, None, &[replace("a", "b")], &forced).unwrap();
    same_entries_except(&d, &out, &["word/document.xml"]);
}

#[test]
fn real_fixtures_stay_well_formed_and_accept_equals_plain() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("docx") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let before = fetlar::read_bytes(bytes.clone(), &Options::default()).unwrap();
        let text = before.to_text(&RenderOptions::default());
        // A word that is in the text, long enough to be unlikely to cross a paragraph.
        let Some(word) = text
            .split(|c: char| !c.is_alphanumeric())
            .find(|w| w.chars().count() >= 4)
            .map(str::to_string)
        else {
            continue;
        };
        let e = Edit::Replace {
            find: word.clone(),
            with: "ZZEDITED".into(),
            expect: None,
            slide: None,
            notes: false,
        };
        let (tracked, rep) = edit(&bytes, None, std::slice::from_ref(&e), &opts()).unwrap();
        let (plain, _) = edit(&bytes, None, &[e], &plain_opts()).unwrap();
        assert!(rep.applied[0].count >= 1);
        roxmltree::Document::parse(&part(&tracked, "word/document.xml")).unwrap();
        roxmltree::Document::parse(&part(&plain, "word/document.xml")).unwrap();
        let (accepted, _) = edit(&tracked, None, &[Edit::AcceptChanges], &opts()).unwrap();
        let o = Options::default();
        let a = fetlar::read_bytes(accepted, &o)
            .unwrap()
            .to_text(&RenderOptions::default());
        let b = fetlar::read_bytes(plain, &o)
            .unwrap()
            .to_text(&RenderOptions::default());
        assert_eq!(a, b, "{}", path.display());
        assert!(b.contains("ZZEDITED"), "{}", path.display());
        n += 1;
    }
    assert!(n >= 3, "fixtures tested: {n}");
}

// ---- Hostile nesting (review I2): refused quickly, never a stack overflow or a quadratic walk ----

fn nested(open: &str, close: &str, n: usize, inner: &str) -> String {
    let mut s = String::with_capacity((open.len() + close.len()) * n + inner.len());
    for _ in 0..n {
        s.push_str(open);
    }
    s.push_str(inner);
    for _ in 0..n {
        s.push_str(close);
    }
    s
}

const HELLO: &str = "<w:r><w:t>hello</w:t></w:r>";

fn refused_fast(body: &str, edits: &[Edit]) {
    let d = docx(body);
    let start = std::time::Instant::now();
    let err = edit(&d, None, edits, &opts()).unwrap_err().to_string();
    // Debug builds are slow; a release build answers these in well under a second.
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    assert!(err.contains("nested more than"), "{err}");
}

#[test]
fn deeply_nested_hyperlinks_are_refused() {
    let body = format!(
        "<w:p>{}</w:p>",
        nested("<w:hyperlink>", "</w:hyperlink>", 1_000_000, HELLO)
    );
    refused_fast(&body, &[replace("hello", "bye")]);
}

#[test]
fn deeply_nested_insertions_are_refused_for_accept_and_comment() {
    let body = format!(
        "<w:p>{}</w:p>",
        nested(
            r#"<w:ins w:id="1" w:author="a">"#,
            "</w:ins>",
            500_000,
            HELLO
        )
    );
    refused_fast(&body, &[Edit::AcceptChanges]);
    refused_fast(
        &body,
        &[Edit::Comment {
            find: "hello".into(),
            text: "x".into(),
        }],
    );
}

#[test]
fn deeply_nested_content_controls_are_refused() {
    let body = nested(
        &format!("<w:sdt><w:sdtContent><w:p>{HELLO}"),
        "</w:p></w:sdtContent></w:sdt>",
        40_000,
        "",
    );
    refused_fast(&body, &[replace("hello", "bye")]);
}

#[test]
fn ordinary_nesting_is_still_edited() {
    let body = format!(
        "<w:p>{}</w:p>",
        nested("<w:hyperlink>", "</w:hyperlink>", 100, HELLO)
    );
    let (_, out, rep) = run(&body, &[replace("hello", "bye")], &plain_opts());
    assert_eq!(rep.applied[0].count, 1);
    assert!(read_md(&out, false).contains("bye"));
    let body = format!(
        "<w:p>{}</w:p>",
        nested(r#"<w:ins w:id="1" w:author="a">"#, "</w:ins>", 100, HELLO)
    );
    let (_, out, _) = run(&body, &[Edit::AcceptChanges], &opts());
    assert!(!part(&out, "word/document.xml").contains("<w:ins"));
}

#[test]
fn text_hidden_by_a_character_style_is_not_matched() {
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:style w:type="character" w:styleId="Secret"><w:rPr><w:vanish/></w:rPr></w:style><w:style w:type="character" w:styleId="Below"><w:basedOn w:val="Secret"/></w:style><w:style w:type="character" w:styleId="Shown"><w:basedOn w:val="Secret"/><w:rPr><w:vanish w:val="0"/></w:rPr></w:style><w:style w:type="character" w:styleId="Loop"><w:basedOn w:val="Loop"/></w:style></w:styles>"#
    );
    let make = |style: &str| {
        package(&[
            (
                "_rels/.rels",
                rels(&[rel("r1", "officeDocument", "word/document.xml")]),
            ),
            (
                "word/document.xml",
                format!(
                    r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:t>code 1234</w:t></w:r></w:p></w:body></w:document>"#
                ),
            ),
            (
                "word/_rels/document.xml.rels",
                rels(&[rel("s1", "styles", "styles.xml")]),
            ),
            ("word/styles.xml", styles.clone()),
        ])
    };
    for hidden in ["Secret", "Below"] {
        let e = edit(&make(hidden), None, &[replace("1234", "0000")], &opts())
            .unwrap_err()
            .to_string();
        assert!(e.contains("no match"), "{hidden}: {e}");
    }
    for shown in ["Shown", "Loop", "Missing"] {
        let (out, _) = edit(&make(shown), None, &[replace("1234", "0000")], &opts()).unwrap();
        assert!(read_md(&out, true).contains("0000"), "{shown}");
    }
}

#[test]
fn the_size_limit_covers_every_changed_part_together() {
    // Two parts of 0.9 MB that each grow to 1.1 MB: each is under a 2 MB limit, together they are not.
    let filler = "q".repeat(900_000);
    let para = format!("<w:p><w:r><w:t>{filler} MARK</w:t></w:r></w:p>");
    let file = package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{para}</w:body></w:document>"#),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[rel("h1", "header", "header1.xml")]),
        ),
        (
            "word/header1.xml",
            format!(r#"<w:hdr xmlns:w="{W}">{para}</w:hdr>"#),
        ),
    ]);
    let limits = fetlar::Limits {
        max_uncompressed_mb: 2,
        ..fetlar::Limits::default()
    };
    let o = EditOptions {
        limits,
        ..plain_opts()
    };
    let grow = replace("MARK", &"z".repeat(200_000));
    let e = edit(&file, None, std::slice::from_ref(&grow), &o)
        .unwrap_err()
        .to_string();
    assert!(e.contains("together"), "{e}");
    // A change that keeps the parts small goes through.
    let (_, rep) = edit(&file, None, &[replace("MARK", "DONE")], &o).unwrap();
    assert_eq!(rep.applied[0].count, 2);
}
