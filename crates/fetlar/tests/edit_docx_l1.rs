//! Edit in place: Word text-box fallbacks, property-change and move markup, macro warning input.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, Edit, EditOptions};
use support::*;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

fn doc(body: &str) -> Vec<u8> {
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#),
        ),
    ])
}

fn opts(track: bool) -> EditOptions {
    EditOptions {
        track,
        date: Some("2026-12-03T10:00:00Z".into()),
        ..EditOptions::default()
    }
}

fn replace(find: &str, with: &str) -> Edit {
    Edit::Replace {
        find: find.into(),
        with: with.into(),
        expect: None,
        slide: None,
        notes: false,
    }
}

const BOX: &str = r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Pay in 30 days</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Pay in 30 days</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#;

#[test]
fn fallback_copy_of_a_text_box_is_edited_too() {
    for track in [true, false] {
        let d = doc(BOX);
        let (out, rep) = edit(&d, None, &[replace("30 days", "60 days")], &opts(track)).unwrap();
        // The count is of the real text box, not of its second copy.
        assert_eq!(rep.applied[0].count, 1, "{:?}", rep.applied);
        let xml = part(&out, "word/document.xml");
        roxmltree::Document::parse(&xml).unwrap();
        let choice = xml.split("<mc:Fallback>").next().unwrap();
        let fallback = xml.split("<mc:Fallback>").nth(1).unwrap();
        for copy in [choice, fallback] {
            assert!(copy.contains("60 days"), "{copy}");
            assert_eq!(copy.contains("<w:del "), track, "{copy}");
        }
        if !track {
            assert!(!xml.contains("30 days"), "{xml}");
        }
    }
}
