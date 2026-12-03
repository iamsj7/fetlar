#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use fetlar::{Block, DocKind, Document, Kind, Page};

fn doc(kind: DocKind, pages: Vec<Page>) -> Document {
    Document {
        kind,
        pages,
        warnings: vec![],
    }
}

fn page(n: usize, title: Option<&str>, blocks: Vec<Block>) -> Page {
    Page {
        number: n,
        title: title.map(str::to_string),
        blocks,
    }
}

fn table(rows: Vec<Vec<&str>>) -> Block {
    let mut b = Block::text(Kind::Table, "", None);
    b.rows = Some(
        rows.into_iter()
            .map(|r| r.into_iter().map(str::to_string).collect())
            .collect(),
    );
    b
}

#[test]
fn hostile_text_is_escaped_everywhere() {
    let evil = "<script>alert(1)</script>\"'&";
    let mut h = Block::text(Kind::Heading, evil, None).with_level(2);
    h.level = Some(2);
    let mut t = table(vec![vec![evil, "b"], vec!["c", evil]]);
    t.title = Some(evil.into());
    let li = Block::text(Kind::ListItem, evil, None).list(0, true, Some(evil.into()));
    let mut linked = Block::from_segs(
        Kind::Paragraph,
        vec![(evil.into(), Some("javascript:alert(1)".into()))],
        None,
    );
    linked.rtl = false;
    let d = doc(
        DocKind::Xlsx,
        vec![page(
            1,
            Some(evil),
            vec![
                h,
                t,
                li,
                linked,
                Block::text(Kind::Note, evil, None),
                Block::text(Kind::Footnote, evil, None),
            ],
        )],
    );
    let r = fetlar::preview::render(&d, evil, 1 << 20);
    assert!(!r.html.contains("<script"), "{}", r.html);
    assert!(!r.html.contains("javascript:"));
    assert!(!r.html.contains("href"));
    assert!(r
        .html
        .contains("&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;"));
    assert!(r.html.contains("default-src 'none'"));
}

#[test]
fn right_to_left_blocks_and_tables() {
    let mut t = table(vec![vec!["اسم", "قيمة"], vec!["أ", "1"]]);
    t.rtl = true;
    let d = doc(
        DocKind::Docx,
        vec![page(
            1,
            None,
            vec![Block::text(Kind::Paragraph, "مرحبا بالعالم", None), t],
        )],
    );
    let r = fetlar::preview::render(&d, "t", 1 << 20);
    assert!(r.html.contains("<p dir=\"rtl\">مرحبا بالعالم</p>"));
    assert!(r.html.contains("<table dir=\"rtl\">"));
    let ltr = fetlar::preview::render(
        &doc(
            DocKind::Docx,
            vec![page(
                1,
                None,
                vec![Block::text(Kind::Paragraph, "hi", None)],
            )],
        ),
        "t",
        1 << 20,
    );
    assert!(ltr.html.contains("<p dir=\"auto\">hi</p>"));
}

#[test]
fn list_numbers_are_the_documents_own() {
    let li = Block::text(Kind::ListItem, "Scope", None).list(1, true, Some("2.1".into()));
    let d = doc(DocKind::Docx, vec![page(1, None, vec![li])]);
    let r = fetlar::preview::render(&d, "t", 1 << 20);
    assert!(r.html.contains("<span class=\"lb\">2.1</span>"));
    assert!(r.html.contains("margin-inline-start:1.6em"));
}

#[test]
fn long_tables_are_cut_with_a_note() {
    let rows: Vec<Vec<String>> = (0..600).map(|i| vec![i.to_string(), "x".into()]).collect();
    let mut b = Block::text(Kind::Table, "", None);
    b.rows = Some(rows);
    let d = doc(DocKind::Xlsx, vec![page(1, Some("S"), vec![b])]);
    let r = fetlar::preview::render(&d, "t", 8 << 20);
    assert_eq!(r.html.matches("<tr>").count(), 500);
    assert!(r.html.contains("Showing the first 500 of 600 rows"));
}

#[test]
fn wide_tables_and_huge_cells_are_cut() {
    let wide = "y".repeat(5_000);
    let mut b = Block::text(Kind::Table, "", None);
    b.rows = Some(vec![(0..60).map(|_| wide.clone()).collect()]);
    let d = doc(DocKind::Xlsx, vec![page(1, Some("S"), vec![b])]);
    let r = fetlar::preview::render(&d, "t", 8 << 20);
    assert_eq!(r.html.matches("<td").count(), 40);
    assert!(r.html.contains("40 of 60 columns"));
    assert!(!r.html.contains(&"y".repeat(1_001)));
}

#[test]
fn many_sheets_are_cut() {
    let pages = (1..=25)
        .map(|i| page(i, Some(&format!("Sheet{i}")), vec![]))
        .collect();
    let r = fetlar::preview::render(&doc(DocKind::Xlsx, pages), "t", 1 << 20);
    assert!(r.truncated);
    assert!(r.html.contains("Showing the first 20 of 25 sheets"));
    assert!(!r.html.contains("Sheet21"));
}

#[test]
fn output_size_is_capped() {
    let blocks = (0..5_000)
        .map(|i| {
            Block::text(
                Kind::Paragraph,
                format!("paragraph number {i} with some words"),
                None,
            )
        })
        .collect();
    let d = doc(DocKind::Docx, vec![page(1, None, blocks)]);
    let r = fetlar::preview::render(&d, "t", 70_000);
    assert!(r.truncated);
    assert!(r.html.len() < 70_000 + 2_000, "{}", r.html.len());
    assert!(r.html.ends_with("</html>"));
}

#[test]
fn one_huge_table_or_paragraph_stays_within_the_budget() {
    // Rows and cells are checked while they are written, not only between blocks.
    let cell = "z".repeat(900);
    let mut b = Block::text(Kind::Table, "", None);
    b.rows = Some(vec![(0..40).map(|_| cell.clone()).collect(); 500]);
    let d = doc(DocKind::Xlsx, vec![page(1, Some("S"), vec![b])]);
    let r = fetlar::preview::render(&d, "t", 70_000);
    assert!(r.truncated);
    assert!(r.html.len() < 70_000 + 8_000, "{}", r.html.len());
    assert!(r.html.ends_with("</html>"));

    let giant = Block::text(Kind::Paragraph, "w".repeat(5_000_000), None);
    let d = doc(DocKind::Docx, vec![page(1, None, vec![giant])]);
    let r = fetlar::preview::render(&d, "t", 70_000);
    assert!(r.html.contains('\u{2026}'));
    assert!(r.html.len() < 70_000 + 30_000, "{}", r.html.len());
}

#[test]
fn warnings_are_capped_in_number_and_length() {
    let mut d = doc(
        DocKind::Docx,
        vec![page(
            1,
            None,
            vec![Block::text(Kind::Paragraph, "hello", None)],
        )],
    );
    d.warnings = (0..200)
        .map(|i| format!("<b>{i}</b> {}", "ع".repeat(5000)))
        .collect();
    let (html, _) = d.to_html("t", 20_000);
    let notes = html.matches("class=\"cut\"").count();
    assert_eq!(notes, 5, "only the first five warnings are shown");
    assert!(
        html.len() < 20_000 + 1024,
        "the page stays near its limit: {}",
        html.len()
    );
    assert!(html.contains('…'), "a cut warning says so");
    assert!(!html.contains("<b>"), "warning text is escaped");
}
