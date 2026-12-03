//! `fetlar::diff`: documents built in the tests (no real files), changed in one way each, and compared.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::diff::{diff_bytes, diff_bytes_as, ChangeKind, DiffOptions, DiffReport, SpanOp};
use fetlar::write::docx::{
    CellFormat, DocxOptions, DocxWriter, HeaderFooterRefs, ParaFormat, RowFormat, RunFormat,
    SectionProps, TableFormat,
};
use fetlar::write::xlsx::{SheetOptions, SheetState, Style, XlsxOptions, XlsxWriter};
use fetlar::write::{Cached, Cell};

/// What a test document is made of.
#[derive(Clone)]
enum B {
    H(u8, &'static str),
    P(&'static str),
    Table(Vec<Vec<&'static str>>),
}
use B::{Table, H, P};

fn docx(blocks: &[B]) -> Vec<u8> {
    docx_with(blocks, None, None)
}

fn docx_with(blocks: &[B], header: Option<&'static str>, footer: Option<&'static str>) -> Vec<u8> {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    if header.is_some() || footer.is_some() {
        let mut refs = SectionProps::new();
        if let Some(h) = header {
            let id = w
                .define_header(|w| w.text_paragraph(&ParaFormat::new(), h, &RunFormat::new()))
                .unwrap();
            refs = refs.headers(HeaderFooterRefs::new().default_page(id));
        }
        if let Some(f) = footer {
            let id = w
                .define_footer(|w| w.text_paragraph(&ParaFormat::new(), f, &RunFormat::new()))
                .unwrap();
            refs = refs.footers(HeaderFooterRefs::new().default_page(id));
        }
        w.set_section(refs).unwrap();
    }
    for b in blocks {
        match b {
            H(level, t) => w.heading(*level, t).unwrap(),
            P(t) => w
                .text_paragraph(&ParaFormat::new(), t, &RunFormat::new())
                .unwrap(),
            Table(rows) => {
                let cols = rows.iter().map(Vec::len).max().unwrap();
                w.begin_table(&TableFormat::with_columns(cols)).unwrap();
                for r in rows {
                    w.begin_row(&RowFormat::new()).unwrap();
                    for c in r {
                        w.begin_cell(&CellFormat::new()).unwrap();
                        w.text_paragraph(&ParaFormat::new(), c, &RunFormat::new())
                            .unwrap();
                        w.end_cell().unwrap();
                    }
                    w.end_row().unwrap();
                }
                w.end_table().unwrap();
            }
        }
    }
    w.finish().unwrap()
}

fn diff(a: Vec<u8>, b: Vec<u8>) -> DiffReport {
    diff_bytes(a, b, &DiffOptions::default()).unwrap()
}

fn kinds(r: &DiffReport) -> Vec<ChangeKind> {
    r.changes.iter().map(|c| c.kind).collect()
}

fn contract() -> Vec<B> {
    vec![
        H(1, "1 Scope"),
        P("This agreement covers the supply of goods."),
        H(1, "4.2 Payment terms"),
        P("Payment within 30 days of invoice."),
        P("Late payments bear interest."),
        H(1, "9 Termination"),
        P("Either party may terminate with notice."),
    ]
}

fn with(blocks: &[B], f: impl FnOnce(&mut Vec<B>)) -> Vec<B> {
    let mut v = blocks.to_vec();
    f(&mut v);
    v
}

#[test]
fn identical_word_files_have_no_changes() {
    let r = diff(docx(&contract()), docx(&contract()));
    assert!(r.is_identical());
    assert_eq!(r.to_text(), "");
}

#[test]
fn edited_paragraph_shows_the_changed_words_under_its_section() {
    let new = with(&contract(), |v| {
        v[3] = P("Payment within 60 days of invoice.");
    });
    let r = diff(docx(&contract()), docx(&new));
    assert_eq!(kinds(&r), [ChangeKind::Edited]);
    let c = &r.changes[0];
    assert_eq!(c.location.section.as_deref(), Some("4.2 Payment terms"));
    let del: Vec<_> = c
        .spans
        .iter()
        .filter(|s| s.op == SpanOp::Delete)
        .map(|s| s.text.as_str())
        .collect();
    let ins: Vec<_> = c
        .spans
        .iter()
        .filter(|s| s.op == SpanOp::Insert)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!((del, ins), (vec!["30"], vec!["60"]));
    assert_eq!(
        r.to_text(),
        "§4.2 Payment terms\n- Payment within 30 days of invoice.\n+ Payment within 60 days of invoice.\n"
    );
    assert!(r
        .to_markdown()
        .contains("Payment within ~~30~~**60** days of invoice."));
    assert!(r.to_json(false).contains("\"kind\":\"edited\""));
}

#[test]
fn added_and_removed_paragraphs() {
    let new = with(&contract(), |v| {
        v.remove(4);
        v.insert(6, P("Notice must be in writing."));
    });
    let r = diff(docx(&contract()), docx(&new));
    assert_eq!(kinds(&r), [ChangeKind::Removed, ChangeKind::Added]);
    assert_eq!(
        r.changes[0].old.as_deref(),
        Some("Late payments bear interest.")
    );
    assert_eq!(
        r.changes[0].location.section.as_deref(),
        Some("4.2 Payment terms")
    );
    assert_eq!(
        r.changes[1].new.as_deref(),
        Some("Notice must be in writing.")
    );
    assert_eq!(
        r.changes[1].location.section.as_deref(),
        Some("9 Termination")
    );
}

#[test]
fn moved_paragraph_is_a_move_not_a_delete_and_an_add() {
    let new = with(&contract(), |v| {
        let p = v.remove(6);
        v.insert(2, p);
    });
    let r = diff(docx(&contract()), docx(&new));
    assert_eq!(kinds(&r), [ChangeKind::Moved]);
    let c = &r.changes[0];
    assert_eq!(
        c.text.as_deref(),
        Some("Either party may terminate with notice.")
    );
    assert_eq!(
        c.from.as_ref().unwrap().section.as_deref(),
        Some("9 Termination")
    );
    assert_eq!(c.location.section.as_deref(), Some("1 Scope"));
    assert_eq!(
        r.to_text(),
        "§1 Scope\nMoved: \"Either party may terminate with notice.\" was §9, now §1 (text unchanged)\n"
    );
}

/// An unchanged paragraph that moves to another section is reported as moved even when a heading around
/// it changed in the same edit.
#[test]
fn a_move_is_found_when_a_heading_next_to_it_also_changed() {
    let old = vec![
        H(1, "1 Scope"),
        P("This agreement covers the supply of goods."),
        H(1, "2 Payment terms"),
        P("Payment within 30 days of invoice."),
        P("Late payments bear interest."),
        H(1, "3 Termination"),
        P("Either party may terminate with notice."),
    ];
    // The paragraph moves from section 3 to section 1; section 3's heading is renamed.
    let new = vec![
        H(1, "1 Scope"),
        P("This agreement covers the supply of goods."),
        P("Either party may terminate with notice."),
        H(1, "2 Payment terms"),
        P("Payment within 30 days of invoice."),
        P("Late payments bear interest."),
        H(1, "3 Termination clause"),
    ];
    let r = diff(docx(&old), docx(&new));
    let moves: Vec<_> = r
        .changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Moved)
        .collect();
    assert_eq!(moves.len(), 1, "{}", r.to_text());
    assert_eq!(
        moves[0].text.as_deref(),
        Some("Either party may terminate with notice.")
    );
    assert!(
        !r.changes
            .iter()
            .any(|c| matches!(c.kind, ChangeKind::Added | ChangeKind::Removed)),
        "{}",
        r.to_text()
    );

    // Same, with the paragraph moving to the other side of the renamed heading's section.
    let new2 = vec![
        H(1, "1 Scope"),
        P("This agreement covers the supply of goods."),
        H(1, "2 Payment terms"),
        P("Payment within 30 days of invoice."),
        P("Late payments bear interest."),
        P("Either party may terminate with notice."),
        H(1, "3 Termination clause"),
    ];
    let r = diff(docx(&old), docx(&new2));
    let moves: Vec<_> = r
        .changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Moved)
        .collect();
    assert_eq!(moves.len(), 1, "{}", r.to_text());
    assert_eq!(
        moves[0].from.as_ref().unwrap().section.as_deref(),
        Some("3 Termination")
    );
    assert_eq!(
        moves[0].location.section.as_deref(),
        Some("2 Payment terms")
    );
    // The paragraph itself is neither added nor removed.
    assert!(
        !r.changes.iter().any(|c| {
            [&c.old, &c.new]
                .iter()
                .any(|t| t.as_deref().is_some_and(|t| t.contains("Either party")))
        }),
        "{}",
        r.to_text()
    );

    // A heading that is only renamed (its paragraphs stay under it), or a heading inserted in the middle of
    // a section, does not make the paragraphs below it moved.
    let renamed = with(&old, |v| v[5] = H(1, "3 Termination clause"));
    assert_eq!(
        kinds(&diff(docx(&old), docx(&renamed))),
        [ChangeKind::Edited]
    );
    let inserted = with(&old, |v| v.insert(4, H(1, "2.1 Interest")));
    let r = diff(docx(&old), docx(&inserted));
    assert!(
        !r.changes.iter().any(|c| c.kind == ChangeKind::Moved),
        "{}",
        r.to_text()
    );

    // And the paragraph moves under the heading that was renamed, from an earlier section.
    let new3 = vec![
        H(1, "1 Scope"),
        H(1, "2 Payment terms"),
        P("Payment within 30 days of invoice."),
        P("Late payments bear interest."),
        H(1, "3 Termination clause"),
        P("Either party may terminate with notice."),
        P("This agreement covers the supply of goods."),
    ];
    let r = diff(docx(&old), docx(&new3));
    assert!(
        r.changes.iter().any(|c| c.kind == ChangeKind::Moved),
        "{}",
        r.to_text()
    );
}

/// Many very long headings that do not pair in the alignment cannot make the heading pairing slow.
#[test]
fn very_long_headings_do_not_make_the_move_check_slow() {
    fn long(tag: usize, k: usize) -> &'static str {
        let words: Vec<String> = (0..20_000)
            .map(|w| format!("w{}x{}", tag, (w * 7 + k) % 5000))
            .collect();
        Box::leak(words.join(" ").into_boxed_str())
    }
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for k in 0..30 {
        old.push(H(1, long(1, k)));
        old.push(P(Box::leak(format!("old body {k}").into_boxed_str())));
        new.push(P(Box::leak(format!("old body {k}").into_boxed_str())));
        new.push(H(1, long(1, k + 100)));
    }
    let t = std::time::Instant::now();
    let _ = diff(docx(&old), docx(&new));
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

#[test]
fn table_cells_are_compared_one_by_one() {
    let table = |fee: &'static str| {
        vec![
            H(1, "5 Fees"),
            Table(vec![
                vec!["Item", "Fee"],
                vec!["Setup", fee],
                vec!["Support", "200"],
            ]),
        ]
    };
    let r = diff(docx(&table("100")), docx(&table("150")));
    assert_eq!(kinds(&r), [ChangeKind::Edited]);
    let c = &r.changes[0];
    assert_eq!(
        (c.location.table, c.location.row, c.location.column),
        (Some(1), Some(2), Some(2))
    );
    assert_eq!(
        (c.old.as_deref(), c.new.as_deref()),
        (Some("100"), Some("150"))
    );
    assert_eq!(
        r.to_text(),
        "§5 Fees\n  Table 1, row 2, column 2: 100 → 150\n"
    );
}

#[test]
fn table_row_added() {
    let a = vec![Table(vec![vec!["a", "1"], vec!["b", "2"]])];
    let b = vec![Table(vec![vec!["a", "1"], vec!["b", "2"], vec!["c", "3"]])];
    let r = diff(docx(&a), docx(&b));
    assert_eq!(kinds(&r), [ChangeKind::RowAdded]);
    assert_eq!(r.changes[0].new.as_deref(), Some("c | 3"));
}

#[test]
fn headers_and_footers_are_compared() {
    let body = [P("Body text.")];
    let a = docx_with(&body, Some("Annual Report 2026"), Some("Confidential"));
    let b = docx_with(&body, Some("Annual Report 2027"), Some("Confidential"));
    let r = diff(a, b);
    assert_eq!(kinds(&r), [ChangeKind::Edited]);
    assert_eq!(
        r.to_text(),
        "Header\n- Annual Report 2026\n+ Annual Report 2027\n"
    );
}

#[test]
fn formatting_changes_only_when_asked() {
    let a = vec![P("Introduction"), P("Text.")];
    let b = vec![H(1, "Introduction"), P("Text.")];
    assert!(diff(docx(&a), docx(&b)).is_identical());
    let opts = DiffOptions {
        ignore_formatting: false,
        ..DiffOptions::default()
    };
    let r = diff_bytes(docx(&a), docx(&b), &opts).unwrap();
    assert_eq!(kinds(&r), [ChangeKind::FormatChanged]);
    assert_eq!(r.changes[0].new.as_deref(), Some("heading 1"));
}

#[test]
fn arabic_text_is_never_reordered_or_normalized() {
    let old = "الدفع خلال 30 يوما من تاريخ الفاتورة \u{200F}(المادة 4)";
    let new = "الدفع خلال 60 يوما من تاريخ الفاتورة \u{200F}(المادة 4)";
    let a = vec![H(1, "٤ الدفع"), P(old)];
    let b = vec![H(1, "٤ الدفع"), P(new)];
    let r = diff(docx(&a), docx(&b));
    assert_eq!(kinds(&r), [ChangeKind::Edited]);
    let c = &r.changes[0];
    assert_eq!((c.old.as_deref(), c.new.as_deref()), (Some(old), Some(new)));
    let equal_and_deleted: String = c
        .spans
        .iter()
        .filter(|s| s.op != SpanOp::Insert)
        .map(|s| s.text.as_str())
        .collect();
    let equal_and_inserted: String = c
        .spans
        .iter()
        .filter(|s| s.op != SpanOp::Delete)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(
        (equal_and_deleted.as_str(), equal_and_inserted.as_str()),
        (old, new)
    );
    assert!(c
        .spans
        .iter()
        .any(|s| s.op == SpanOp::Delete && s.text == "30"));
    assert!(r.to_text().contains(old) && r.to_text().contains(new));
}

#[test]
fn arabic_paragraph_moved_and_unchanged_arabic_is_identical() {
    let a = vec![
        H(1, "أولا"),
        P("نص الفقرة الأولى."),
        H(1, "ثانيا"),
        P("نص الفقرة الثانية."),
    ];
    assert!(diff(docx(&a), docx(&a)).is_identical());
    let b = vec![
        H(1, "أولا"),
        P("نص الفقرة الثانية."),
        P("نص الفقرة الأولى."),
        H(1, "ثانيا"),
    ];
    let r = diff(docx(&a), docx(&b));
    assert!(r.changes.iter().any(|c| c.kind == ChangeKind::Moved));
}

// ---- Excel ----

struct Sheet {
    name: &'static str,
    state: SheetState,
    rows: Vec<Vec<X>>,
}

#[derive(Clone)]
enum X {
    T(&'static str),
    N(i64),
    /// A number shown as `#,##0`.
    Money(i64),
    /// Formula and its cached value.
    F(&'static str, i64),
}

fn sheet(name: &'static str, rows: Vec<Vec<X>>) -> Sheet {
    Sheet {
        name,
        state: SheetState::Visible,
        rows,
    }
}

fn xlsx(sheets: &[Sheet]) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    let money = w.add_style(&Style::new().num_format("#,##0")).unwrap();
    for s in sheets {
        w.add_sheet(s.name, SheetOptions::new().state(s.state))
            .unwrap();
        for r in &s.rows {
            let cells: Vec<_> = r
                .iter()
                .map(|x| match x {
                    X::T(t) => (Cell::Text(t), Default::default()),
                    X::N(n) => (Cell::Int(*n), Default::default()),
                    X::Money(n) => (Cell::Int(*n), money),
                    X::F(f, v) => (
                        Cell::Formula {
                            formula: f,
                            cached: Cached::Int(*v),
                        },
                        Default::default(),
                    ),
                })
                .collect();
            w.write_styled_cells(cells).unwrap();
        }
    }
    w.finish().unwrap()
}

/// A budget sheet of `n` data rows below a header.
fn budget(n: i64, tweak: impl Fn(i64) -> Option<Vec<X>>) -> Vec<Vec<X>> {
    let mut rows = vec![vec![X::T("Line"), X::T("Owner"), X::T("Amount")]];
    for i in 1..=n {
        rows.push(tweak(i).unwrap_or_else(|| {
            vec![
                X::T(Box::leak(format!("Item {i}").into_boxed_str())),
                X::T("Ops"),
                X::Money(i * 1000),
            ]
        }));
    }
    rows
}

#[test]
fn identical_workbooks_have_no_changes() {
    let s = [sheet("Budget 2027", budget(20, |_| None))];
    assert!(diff(xlsx(&s), xlsx(&s)).is_identical());
}

#[test]
fn changed_cell_is_reported_by_its_displayed_value() {
    // Row 14 of the sheet is data row 13 (the header is row 1).
    let old = [sheet(
        "Budget 2027",
        budget(20, |i| {
            (i == 13).then(|| vec![X::T("Item 13"), X::T("Ops"), X::Money(125_000)])
        }),
    )];
    let new = [sheet(
        "Budget 2027",
        budget(20, |i| {
            (i == 13).then(|| vec![X::T("Item 13"), X::T("Ops"), X::Money(131_250)])
        }),
    )];
    let r = diff(xlsx(&old), xlsx(&new));
    assert_eq!(kinds(&r), [ChangeKind::CellChanged]);
    assert_eq!(r.changes[0].location.cell.as_deref(), Some("C14"));
    assert_eq!(
        r.to_text(),
        "Sheet \"Budget 2027\"  C14  125,000 → 131,250\n"
    );
}

#[test]
fn an_inserted_row_does_not_shift_the_rows_below_it() {
    let old = [sheet("Budget 2027", budget(30, |_| None))];
    let mut rows = budget(30, |_| None);
    rows.insert(11, vec![X::T("New line"), X::T("Legal"), X::Money(5_000)]);
    let new = [sheet("Budget 2027", rows)];
    let r = diff(xlsx(&old), xlsx(&new));
    assert_eq!(kinds(&r), [ChangeKind::RowAdded]);
    assert_eq!(r.changes[0].location.row, Some(12));
    assert_eq!(
        r.changes[0].new.as_deref(),
        Some("New line | Legal | 5,000")
    );
    assert!(r
        .to_text()
        .contains("row 12 inserted: New line | Legal | 5,000"));
    // And deleting it again.
    let back = diff(xlsx(&new), xlsx(&old));
    assert_eq!(kinds(&back), [ChangeKind::RowRemoved]);
}

#[test]
fn row_inserted_and_a_cell_edited_below_it() {
    let old = [sheet("S", budget(30, |_| None))];
    let mut rows = budget(30, |i| {
        (i == 20).then(|| vec![X::T("Item 20"), X::T("Ops"), X::Money(1)])
    });
    rows.insert(5, vec![X::T("New"), X::T("Ops"), X::Money(7)]);
    let r = diff(xlsx(&old), xlsx(&[sheet("S", rows)]));
    assert_eq!(kinds(&r), [ChangeKind::RowAdded, ChangeKind::CellChanged]);
    let c = &r.changes[1];
    assert_eq!(c.location.cell.as_deref(), Some("C22"));
    assert_eq!(c.from.as_ref().unwrap().cell.as_deref(), Some("C21"));
}

#[test]
fn formula_changes_are_reported() {
    let rows = |f: &'static str| {
        vec![
            vec![X::T("a"), X::N(1)],
            vec![X::T("b"), X::N(2)],
            vec![X::T("c"), X::N(3)],
            vec![X::T("Total"), X::F(f, 6)],
        ]
    };
    let r = diff(
        xlsx(&[sheet("S", rows("SUM(B1:B3)"))]),
        xlsx(&[sheet("S", rows("SUM(B1:B2)+B3"))]),
    );
    assert_eq!(kinds(&r), [ChangeKind::CellChanged]);
    let c = &r.changes[0];
    assert_eq!(c.location.cell.as_deref(), Some("B4"));
    assert_eq!(c.old_formula.as_deref(), Some("=SUM(B1:B3)"));
    assert_eq!(c.new_formula.as_deref(), Some("=SUM(B1:B2)+B3"));
    assert!(r
        .to_text()
        .contains("=SUM(B1:B3) → =SUM(B1:B2)+B3  (still 6)"));
}

#[test]
fn sheets_added_removed_renamed_and_hidden() {
    let old = [
        sheet("Q1", budget(10, |_| None)),
        sheet("Notes", vec![vec![X::T("old notes")]]),
        sheet("Data", budget(12, |_| None)),
        sheet("Lookup", vec![vec![X::T("k"), X::N(1)]]),
    ];
    let mut data = sheet("Data", budget(12, |_| None));
    data.state = SheetState::Hidden;
    let new = [
        sheet("Q1 2027", budget(10, |_| None)), // renamed
        // "Notes" removed
        data, // hidden
        sheet("Lookup", vec![vec![X::T("k"), X::N(1)]]),
        sheet("Summary", vec![vec![X::T("new")]]), // added
    ];
    let r = diff(xlsx(&old), xlsx(&new));
    assert_eq!(
        kinds(&r),
        [
            ChangeKind::SheetRenamed,
            ChangeKind::SheetVisibilityChanged,
            ChangeKind::SheetAdded,
            ChangeKind::SheetRemoved
        ]
    );
    let t = r.to_text();
    assert!(t.contains("Sheet renamed: \"Q1\" → \"Q1 2027\""), "{t}");
    assert!(t.contains("Sheet \"Data\"  visible → hidden"), "{t}");
    assert!(t.contains("Sheet added: \"Summary\""), "{t}");
    assert!(t.contains("Sheet removed: \"Notes\""), "{t}");
}

#[test]
fn arabic_sheet_cells() {
    let rows = |v| {
        vec![
            vec![X::T("البند"), X::T("المبلغ")],
            vec![X::T("الرواتب"), X::Money(v)],
        ]
    };
    let r = diff(
        xlsx(&[sheet("الميزانية", rows(250_000))]),
        xlsx(&[sheet("الميزانية", rows(260_000))]),
    );
    assert_eq!(r.to_text(), "Sheet \"الميزانية\"  B2  250,000 → 260,000\n");
}

// ---- errors ----

#[test]
fn mixing_kinds_is_a_clear_error() {
    let e = diff_bytes(
        docx(&contract()),
        xlsx(&[sheet("S", vec![vec![X::T("a")]])]),
        &DiffOptions::default(),
    )
    .unwrap_err();
    let m = e.to_string();
    assert!(m.contains("docx") && m.contains("xlsx"), "{m}");
}

#[test]
fn not_an_office_file_is_an_error() {
    assert!(diff_bytes(
        b"hello".to_vec(),
        docx(&contract()),
        &DiffOptions::default()
    )
    .is_err());
}

// ---- CSV, TSV and old .xls ----

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/xls/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn csv(a: Vec<u8>, b: Vec<u8>) -> DiffReport {
    let f = Some(fetlar::InputFormat::Csv);
    diff_bytes_as(a, f, b, f, &DiffOptions::default()).unwrap()
}

#[test]
fn old_excel_files_compare_with_themselves_and_with_xlsx() {
    let x = fixture("basic.xls");
    assert!(diff(x.clone(), x.clone()).is_identical());
    // basic.xls has a sheet "Sales"; an .xlsx with one changed cell is compared cell by cell.
    let r = diff(x.clone(), fixture("formats.xls"));
    assert!(!r.is_identical());
    let a = xlsx(&[sheet(
        "Sales",
        vec![
            vec![X::T("Item"), X::T("Qty")],
            vec![X::T("Dates"), X::T("5")],
        ],
    )]);
    let r = diff(x, a);
    assert!(r
        .changes
        .iter()
        .any(|c| c.location.sheet.as_deref() == Some("Sales")));
}

#[test]
fn csv_compares_cell_by_cell() {
    let r = csv(
        b"name,qty\napple,3\npear,4\n".to_vec(),
        b"name,qty\napple,3\npear,5\n".to_vec(),
    );
    assert_eq!(r.kind, fetlar::DocKind::Csv);
    assert_eq!(r.changes.len(), 1, "{:?}", r.changes);
    let c = &r.changes[0];
    assert_eq!(c.kind, ChangeKind::CellChanged);
    assert_eq!(c.location.cell.as_deref(), Some("B3"));
    assert_eq!((c.old.as_deref(), c.new.as_deref()), (Some("4"), Some("5")));
    assert!(csv(b"a,b\n1,2\n".to_vec(), b"a,b\n1,2\n".to_vec()).is_identical());
}

#[test]
fn csv_row_inserted_does_not_shift_the_rest() {
    let r = csv(
        b"id,v\n1,a\n2,b\n3,c\n".to_vec(),
        b"id,v\n1,a\n9,z\n2,b\n3,c\n".to_vec(),
    );
    assert_eq!(kinds(&r), vec![ChangeKind::RowAdded]);
}

#[test]
fn csv_and_tsv_compare_whatever_the_delimiter() {
    let r = diff_bytes_as(
        b"a,b\n1,2\n".to_vec(),
        Some(fetlar::InputFormat::Csv),
        b"a\tb\n1\t3\n".to_vec(),
        Some(fetlar::InputFormat::Tsv),
        &DiffOptions::default(),
    )
    .unwrap();
    assert_eq!(r.kind, fetlar::DocKind::Tsv);
    assert_eq!(r.changes.len(), 1);
    assert_eq!(r.changes[0].location.cell.as_deref(), Some("B2"));
}

#[test]
fn csv_reads_arabic_in_windows_1256_and_utf8_alike() {
    let (utf8, _, _) = ("الاسم,المبلغ\nمسقط,10\n".as_bytes().to_vec(), 0, 0);
    let (legacy, _, _) = encoding_rs::WINDOWS_1256.encode("الاسم,المبلغ\nمسقط,10\n");
    assert!(csv(utf8.clone(), legacy.into_owned()).is_identical());
    let changed = "الاسم,المبلغ\nمسقط,12\n".as_bytes().to_vec();
    let r = csv(utf8, changed);
    assert_eq!(r.changes.len(), 1);
    assert_eq!(r.changes[0].new.as_deref(), Some("12"));
}

#[test]
fn csv_with_a_workbook_or_word_names_the_formats_that_compare() {
    let x = xlsx(&[sheet("S", vec![vec![X::T("a")]])]);
    for other in [x, docx(&contract())] {
        let e = diff_bytes(b"a,b\n1,2\n".to_vec(), other, &DiffOptions::default()).unwrap_err();
        let m = e.to_string();
        assert!(m.contains("CSV") && m.contains("Files that compare"), "{m}");
        assert!(!m.contains("bad zip"), "{m}");
    }
}

#[test]
fn plain_text_is_refused_with_the_list_of_formats_not_a_zip_error() {
    let e = diff_bytes(
        b"just a sentence, nothing more".to_vec(),
        docx(&contract()),
        &DiffOptions::default(),
    )
    .unwrap_err();
    let m = e.to_string();
    assert!(
        m.contains("Files that compare") && !m.contains("bad zip"),
        "{m}"
    );
}

#[test]
fn diff_paths_uses_the_extension_to_tell_tsv() {
    let dir = std::env::temp_dir().join(format!("fetlar-diff-ext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.tsv"), dir.join("b.tsv"));
    std::fs::write(&a, "one\ntwo\n").unwrap();
    std::fs::write(&b, "one\nthree\n").unwrap();
    let r = fetlar::diff::diff_paths(&a, &b, &DiffOptions::default());
    let _ = std::fs::remove_dir_all(&dir);
    let r = r.unwrap();
    assert_eq!(r.kind, fetlar::DocKind::Tsv);
    assert_eq!(r.changes.len(), 1);
}
// ---- scale, formulas, limits ----

/// A minimal workbook around one worksheet's XML.
fn raw_xlsx(sheet_xml: &str) -> Vec<u8> {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    let parts = [
        (
            "[Content_Types].xml",
            "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/></Types>",
        ),
        (
            "_rels/.rels",
            "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>",
        ),
        (
            "xl/workbook.xml",
            "<?xml version=\"1.0\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
        ),
    ];
    for (n, c) in parts {
        z.start_file(n, o).unwrap();
        z.write_all(c.as_bytes()).unwrap();
    }
    z.start_file("xl/worksheets/sheet1.xml", o).unwrap();
    z.write_all(
        format!("<?xml version=\"1.0\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{sheet_xml}</sheetData></worksheet>")
            .as_bytes(),
    )
    .unwrap();
    z.finish().unwrap().into_inner()
}

#[test]
fn a_flood_of_empty_cells_is_not_held_in_memory_and_real_cells_are_limited() {
    // 400,000 empty <c/> elements: skipped as they stream by, never stored or counted.
    let empty = format!("<row r=\"1\">{}</row>", "<c/>".repeat(400_000));
    let bomb = raw_xlsx(&empty);
    let mut opts = DiffOptions::default();
    opts.read.limits.max_cells = 100;
    assert!(diff_bytes(bomb.clone(), bomb, &opts)
        .unwrap()
        .is_identical());
    // More real cells than the limit is an error, not unbounded work.
    let many = format!("<row r=\"1\">{}</row>", "<c><v>1</v></c>".repeat(1000));
    let big = raw_xlsx(&many);
    let e = diff_bytes(big.clone(), big, &opts).unwrap_err();
    assert!(matches!(e, fetlar::Error::TooLarge(_)), "{e}");
}

#[test]
fn shared_formulas_are_expanded_per_cell() {
    let shared = raw_xlsx(
        "<row r=\"2\"><c r=\"A2\"><v>1</v></c><c r=\"B2\"><f t=\"shared\" ref=\"B2:B3\" si=\"0\">A2*2</f><v>2</v></c></row>\
         <row r=\"3\"><c r=\"A3\"><v>2</v></c><c r=\"B3\"><f t=\"shared\" si=\"0\"/><v>4</v></c></row>",
    );
    let typed = raw_xlsx(
        "<row r=\"2\"><c r=\"A2\"><v>1</v></c><c r=\"B2\"><f t=\"shared\" ref=\"B2:B3\" si=\"0\">A2*2</f><v>2</v></c></row>\
         <row r=\"3\"><c r=\"A3\"><v>2</v></c><c r=\"B3\"><v>4</v></c></row>",
    );
    assert!(diff(shared.clone(), shared.clone()).is_identical());
    let r = diff(shared, typed);
    assert_eq!(kinds(&r), [ChangeKind::CellChanged]);
    let c = &r.changes[0];
    assert_eq!(c.location.cell.as_deref(), Some("B3"));
    assert_eq!(c.old_formula.as_deref(), Some("=A3*2"));
    assert_eq!(c.new_formula, None);
}

#[test]
fn formulas_below_an_inserted_row_are_not_changes() {
    let rows = |n: i64, insert_at: Option<usize>| {
        let mut rows = Vec::new();
        for i in 1..=n {
            // Row r (1-based) holds =A{r}*2; leaked because the test fixtures want 'static text.
            let r = i as usize + usize::from(insert_at.is_some_and(|at| i as usize >= at));
            let f: &'static str = Box::leak(format!("A{r}*2").into_boxed_str());
            rows.push(vec![X::N(i), X::F(f, i * 2)]);
        }
        if let Some(at) = insert_at {
            let f: &'static str = Box::leak(format!("A{at}*2").into_boxed_str());
            rows.insert(at - 1, vec![X::N(-1), X::F(f, -2)]);
        }
        rows
    };
    let r = diff(
        xlsx(&[sheet("S", rows(1000, None))]),
        xlsx(&[sheet("S", rows(1000, Some(5)))]),
    );
    assert_eq!(kinds(&r), [ChangeKind::RowAdded]);
}

#[test]
fn a_big_sheet_with_one_inserted_row_is_one_change() {
    let old = xlsx(&[sheet("S", budget(20_000, |_| None))]);
    let mut rows = budget(20_000, |_| None);
    rows.insert(10_000, vec![X::T("New"), X::T("Ops"), X::Money(1)]);
    let r = diff(old, xlsx(&[sheet("S", rows)]));
    assert_eq!(kinds(&r), [ChangeKind::RowAdded]);
}

#[test]
fn many_edits_in_a_long_document_are_edits_not_moves() {
    let text = |i: usize, revised: bool| -> &'static str {
        Box::leak(
            format!(
                "Paragraph {i} is about topic {i} and its own distinct subject {}{}.",
                i * 7,
                if revised { " as revised" } else { "" }
            )
            .into_boxed_str(),
        )
    };
    let old: Vec<B> = (0..3000).map(|i| P(text(i, false))).collect();
    let new: Vec<B> = (0..3000).map(|i| P(text(i, i % 5 == 0))).collect();
    let r = diff(docx(&old), docx(&new));
    assert_eq!(r.changes.len(), 600);
    assert!(r.changes.iter().all(|c| c.kind == ChangeKind::Edited));
}

#[test]
fn a_spent_deadline_stops_the_comparison() {
    let a = fetlar::read_bytes(docx(&contract()), &fetlar::Options::default()).unwrap();
    let mut opts = DiffOptions::default();
    opts.read.deadline = Some(std::time::Instant::now());
    let e = fetlar::diff::diff_documents(&a, &a, &opts).unwrap_err();
    assert!(matches!(e, fetlar::Error::Timeout(_)), "{e}");
}

#[test]
fn markdown_escapes_markup_and_html() {
    let a = vec![P("Use *stars* and <b>tags</b> | here.")];
    let b = vec![P("Use *stars* and <b>tags</b> | there.")];
    let md = diff(docx(&a), docx(&b)).to_markdown();
    assert!(
        md.contains("\\*stars\\*") && md.contains("&lt;b&gt;tags&lt;/b&gt; \\|"),
        "{md}"
    );
    assert!(!md.contains("<b>"), "{md}");
}

#[test]
fn hidden_rows_are_compared_only_when_asked() {
    let book = |v: i64| {
        let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
        w.add_sheet("S", SheetOptions::new()).unwrap();
        w.write_cells([Cell::Text("a"), Cell::Int(1)]).unwrap();
        w.set_row(1, fetlar::write::xlsx::RowOptions::new().hidden())
            .unwrap();
        w.write_cells([Cell::Text("secret"), Cell::Int(v)]).unwrap();
        w.finish().unwrap()
    };
    assert!(diff(book(1), book(2)).is_identical());
    let mut opts = DiffOptions::default();
    opts.read.hidden = true;
    let r = diff_bytes(book(1), book(2), &opts).unwrap();
    assert_eq!(kinds(&r), [ChangeKind::CellChanged]);
}

#[test]
fn a_long_shared_formula_over_many_rows_stays_bounded() {
    // One 8,000-character master shared by 60,000 cells: stored once, not once per cell.
    let master = "A2+".repeat(2660) + "A2";
    let mut rows = format!(
        "<row r=\"2\"><c r=\"B2\"><f t=\"shared\" ref=\"B2:B60001\" si=\"0\">{master}</f><v>1</v></c></row>"
    );
    for r in 3..=60_001 {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"B{r}\"><f t=\"shared\" si=\"0\"/><v>1</v></c></row>"
        ));
    }
    let a = raw_xlsx(&rows);
    let start = std::time::Instant::now();
    assert!(diff(a.clone(), a).is_identical());
    assert!(start.elapsed().as_secs() < 30);
    // Over Excel's limit of 8,192 characters is refused.
    let too_long = raw_xlsx(&format!(
        "<row r=\"1\"><c r=\"A1\"><f>{}</f><v>1</v></c></row>",
        "1+".repeat(5000) + "1"
    ));
    let e = diff_bytes(too_long.clone(), too_long, &DiffOptions::default()).unwrap_err();
    assert!(matches!(e, fetlar::Error::TooLarge(_)), "{e}");
}

#[test]
fn wide_table_rows_with_long_cells_do_not_blow_the_pairing_budget() {
    let row = |i: usize, tag: &str| -> Vec<&'static str> {
        (0..12)
            .map(|c| -> &'static str {
                Box::leak(format!("{tag}{i}x{c} {}", "word ".repeat(300)).into_boxed_str())
            })
            .collect()
    };
    let old = vec![Table((0..40).map(|i| row(i, "a")).collect())];
    let new = vec![Table((0..60).map(|i| row(i, "b")).collect())];
    let start = std::time::Instant::now();
    let r = diff(docx(&old), docx(&new));
    assert!(!r.is_identical());
    assert!(start.elapsed().as_secs() < 30);
}

#[test]
fn the_report_cannot_outgrow_the_size_limit() {
    // One 8,000-character shared formula on 400 rows, replaced by plain values: every change would carry
    // the whole old formula, 3 MB of text against a 1 MB limit.
    let master = "A2+".repeat(2660) + "A2";
    let mut with = format!(
        "<row r=\"2\"><c r=\"B2\"><f t=\"shared\" ref=\"B2:B401\" si=\"0\">{master}</f><v>1</v></c></row>"
    );
    let mut without = "<row r=\"2\"><c r=\"B2\"><v>1</v></c></row>".to_string();
    for r in 3..=401 {
        with.push_str(&format!(
            "<row r=\"{r}\"><c r=\"B{r}\"><f t=\"shared\" si=\"0\"/><v>1</v></c></row>"
        ));
        without.push_str(&format!("<row r=\"{r}\"><c r=\"B{r}\"><v>1</v></c></row>"));
    }
    let (a, b) = (raw_xlsx(&with), raw_xlsx(&without));
    let mut opts = DiffOptions::default();
    opts.read.limits.max_uncompressed_mb = 1;
    let e = diff_bytes(a.clone(), b.clone(), &opts).unwrap_err();
    assert!(matches!(e, fetlar::Error::TooLarge(_)), "{e}");
    // With the default limit it is reported in full.
    let r = diff(a, b);
    assert_eq!(r.changes.len(), 400);
}

#[test]
fn a_footer_with_new_text_is_one_edit() {
    let old = docx_with(&contract(), None, Some("Draft"));
    let new = docx_with(&contract(), None, Some("Final"));
    let r = diff(old, new);
    assert_eq!(kinds(&r), vec![ChangeKind::Edited], "{r:?}");
    let c = &r.changes[0];
    assert_eq!(c.old.as_deref(), Some("Draft"));
    assert_eq!(c.new.as_deref(), Some("Final"));
    // Several footer paragraphs are still aligned as before.
    let old = docx_with(&contract(), Some("Confidential"), None);
    let new = docx_with(&contract(), Some("Internal"), None);
    assert_eq!(kinds(&diff(old, new)), vec![ChangeKind::Edited]);
}
