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
