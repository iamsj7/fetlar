//! Edit in place: the API, edit scripts and batches.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, parse_script, CellValue, Edit, EditOptions};
use support::*;

#[test]
fn script_parses_all_ops() {
    let e = parse_script(
        r#"[
        {"op":"replace","find":"a","with":"b","expect":2,"slide":3,"notes":true},
        {"op":"set","cell":"Budget!B3","value":125000},
        {"op":"set","cell":"B4","formula":"=SUM(B1:B2)"},
        {"op":"set","cell":"B5","value":"007"},
        {"op":"insert_paragraph_after","find":"x","text":"y"},
        {"op":"delete_paragraph","find":"x"},
        {"op":"insert_row_after","find":"x","cells":["a","b",3]},
        {"op":"comment","find":"x","text":"note"},
        {"op":"accept_changes"},
        {"op":"reject_changes"}]"#,
    )
    .unwrap();
    assert_eq!(e.len(), 10);
    assert_eq!(
        e[0],
        Edit::Replace {
            find: "a".into(),
            with: "b".into(),
            expect: Some(2),
            slide: Some(3),
            notes: true
        }
    );
    assert_eq!(
        e[1],
        Edit::Set {
            cell: "Budget!B3".into(),
            value: CellValue::Number(125000.0)
        }
    );
    assert_eq!(
        e[2],
        Edit::Set {
            cell: "B4".into(),
            value: CellValue::Formula("SUM(B1:B2)".into())
        }
    );
    assert_eq!(
        e[3],
        Edit::Set {
            cell: "B5".into(),
            value: CellValue::Text("007".into())
        }
    );
    assert_eq!(
        e[6],
        Edit::InsertRowAfter {
            find: "x".into(),
            cells: vec!["a".into(), "b".into(), "3".into()]
        }
    );
    assert_eq!(e[8], Edit::AcceptChanges);
    assert_eq!(e[9], Edit::RejectChanges);
    // An object with an "edits" list works too.
    assert_eq!(
        parse_script(r#"{"edits":[{"op":"accept_changes"}]}"#).unwrap(),
        vec![Edit::AcceptChanges]
    );
}

#[test]
fn unknown_op_rejected() {
    let e = parse_script(r#"[{"op":"explode"}]"#)
        .unwrap_err()
        .to_string();
    assert!(e.contains("unknown op"), "{e}");
    let e = parse_script(r#"[{"op":"replace","find":"a","with":"b","bogus":1}]"#)
        .unwrap_err()
        .to_string();
    assert!(e.contains("bogus"), "{e}");
    assert!(parse_script(r#"[{"op":"replace","find":"","with":"b"}]"#).is_err());
}

#[test]
fn more_than_10000_edits_rejected() {
    let one = r#"{"op":"accept_changes"}"#;
    let many = format!("[{}]", vec![one; 10_001].join(","));
    assert!(parse_script(&many).is_err());
    let ok = format!("[{}]", vec![one; 10_000].join(","));
    assert_eq!(parse_script(&ok).unwrap().len(), 10_000);
    // The library refuses it too.
    let edits = vec![Edit::AcceptChanges; 10_001];
    let d = docx("<w:p><w:r><w:t>x</w:t></w:r></w:p>");
    assert!(edit(&d, None, &edits, &EditOptions::default()).is_err());
}

#[test]
fn wrong_format_for_op() {
    let d = docx("<w:p><w:r><w:t>x</w:t></w:r></w:p>");
    let e = edit(
        &d,
        None,
        &[Edit::Set {
            cell: "A1".into(),
            value: CellValue::Number(1.0),
        }],
        &EditOptions::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("does not apply to a Word file"), "{e}");
    // Text formats cannot be edited.
    let e = edit(
        b"a,b\n1,2\n",
        Some(fetlar::InputFormat::Csv),
        &[Edit::AcceptChanges],
        &EditOptions::default(),
    );
    assert!(e.is_err());
    assert!(edit(&d, None, &[], &EditOptions::default()).is_err());
}

#[test]
fn signed_file_is_refused_without_force() {
    let signed = package(&[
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
        ("_xmlsignatures/sig1.xml", "<Signature/>".to_string()),
    ]);
    let edits = [Edit::AcceptChanges];
    let e = edit(&signed, None, &edits, &EditOptions::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("digitally signed"), "{e}");
    let forced = EditOptions {
        force: true,
        ..EditOptions::default()
    };
    // With force the signature check is skipped (accept_changes itself is tested with the Word edits).
    if let Err(e) = edit(&signed, None, &edits, &forced) {
        assert!(!e.to_string().contains("digitally signed"), "{e}");
    }
}

#[test]
fn characters_xml_cannot_hold_are_refused() {
    let d = docx("<w:p><w:r><w:t>Pay in 30 days</w:t></w:r></w:p>");
    let replace = |with: &str| Edit::Replace {
        find: "30".into(),
        with: with.into(),
        expect: None,
        slide: None,
        notes: false,
    };
    // Not control characters, but not XML 1.0 characters either.
    for bad in ["x\u{FFFF}", "\u{FFFE}y"] {
        let e = edit(&d, None, &[replace(bad)], &EditOptions::default())
            .unwrap_err()
            .to_string();
        assert!(e.contains("cannot hold"), "{e}");
        for other in [
            Edit::InsertParagraphAfter {
                find: "30".into(),
                text: bad.into(),
            },
            Edit::Comment {
                find: "30".into(),
                text: bad.into(),
            },
        ] {
            assert!(edit(&d, None, &[other], &EditOptions::default()).is_err());
        }
    }
    // The author goes into every tracked change: a control character there made a file that does not open.
    for author in ["A\u{1}", "A\u{FFFF}", "A\tB"] {
        let o = EditOptions {
            author: author.into(),
            ..EditOptions::default()
        };
        let e = edit(&d, None, &[replace("45")], &o)
            .unwrap_err()
            .to_string();
        assert!(e.contains("author"), "{e}");
    }
    // Characters above U+FFFF are fine.
    let o = EditOptions {
        author: "Sara \u{1F600}".into(),
        ..EditOptions::default()
    };
    let (out, _) = edit(&d, None, &[replace("4\u{1F600}5")], &o).unwrap();
    let xml = part(&out, "word/document.xml");
    assert!(roxmltree::Document::parse(&xml).is_ok());
}
