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

/// A zip of raw parts (no content types added).
fn raw_zip(parts: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            z.start_file(*name, o).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn macro_check_looks_inside_and_fails_closed() {
    use fetlar::edit::has_macros;
    let ct = |inner: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/>{inner}</Types>"#
        )
    };
    let rels = rels(&[rel("r1", "officeDocument", "word/document.xml")]);
    let doc = format!(r#"<w:document xmlns:w="{W}"><w:body/></w:document>"#);
    let with = |types: &[u8], extra: &[(&str, &[u8])]| {
        let mut parts: Vec<(&str, &[u8])> = vec![
            ("[Content_Types].xml", types),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", doc.as_bytes()),
        ];
        parts.extend_from_slice(extra);
        raw_zip(&parts)
    };
    let plain = ct(
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
    );
    assert!(!has_macros(&with(plain.as_bytes(), &[])).unwrap());
    // Macro-enabled main part, a VBA default, and the same written with character references.
    for inner in [
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.document.macroEnabled.main+xml"/>"#,
        r#"<Default Extension="bin" ContentType="application/vnd.ms-office.vbaProject"/>"#,
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.document.&#109;acro&#x45;nabled.main+xml"/>"#,
    ] {
        assert!(
            has_macros(&with(ct(inner).as_bytes(), &[])).unwrap(),
            "{inner}"
        );
    }
    // A VBA project part under any case, even with no content types at all.
    assert!(has_macros(&raw_zip(&[("word/VBAPROJECT.BIN", b"x")])).unwrap());
    assert!(has_macros(&with(plain.as_bytes(), &[("word/vbaProject.bin", b"x")])).unwrap());
    // A relationship of the VBA project type.
    let vba_rel = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="v" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="macros.bin"/></Relationships>"#;
    assert!(has_macros(&with(
        plain.as_bytes(),
        &[("word/_rels/document.xml.rels", vba_rel.as_bytes())]
    ))
    .unwrap());
    // Fails closed: no content types, not UTF-8, not XML, too large, not a zip.
    assert!(has_macros(&raw_zip(&[("word/document.xml", doc.as_bytes())])).unwrap());
    let mut latin = plain.clone().into_bytes();
    latin.push(0xFF);
    assert!(has_macros(&with(&latin, &[])).unwrap());
    assert!(has_macros(&with(b"<Types><Default", &[])).unwrap());
    let big = ct(&" ".repeat(17 * 1024 * 1024));
    assert!(has_macros(&with(big.as_bytes(), &[])).unwrap());
    assert!(has_macros(b"not a zip").unwrap());
}
