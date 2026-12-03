//! Edit in place: PowerPoint.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod support;
use fetlar::edit::{edit, Edit, EditOptions};
use fetlar::{Options, RenderOptions};
use support::*;

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";

fn replace(find: &str, with: &str) -> Edit {
    Edit::Replace {
        find: find.into(),
        with: with.into(),
        expect: None,
        slide: None,
        notes: false,
    }
}

fn deck() -> Vec<u8> {
    let ns = format!(r#"xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}""#);
    let slide1 = format!(
        r#"<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="en-US" b="1"/><a:t>Revenue in 20</a:t></a:r><a:r><a:rPr lang="en-US" i="1"/><a:t>25</a:t></a:r><a:r><a:rPr lang="en-US"/><a:t> grew</a:t></a:r></a:p></p:txBody></p:sp><p:graphicFrame><a:graphic><a:graphicData uri="t"><a:tbl><a:tr><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="en-US"/><a:t>Cell 2025</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#
    );
    let slide2 = format!(
        r#"<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Plan 2025 &amp; beyond</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    );
    let notes = format!(
        r#"<p:notes {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Mention 2025 results</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#
    );
    package(&[
        (
            "_rels/.rels",
            rels(&[rel("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[
                rel("rId1", "slide", "slides/slide1.xml"),
                rel("rId2", "slide", "slides/slide2.xml"),
            ]),
        ),
        ("ppt/slides/slide1.xml", slide1),
        ("ppt/slides/slide2.xml", slide2),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&[rel("rId1", "notesSlide", "../notesSlides/notesSlide1.xml")]),
        ),
        ("ppt/notesSlides/notesSlide1.xml", notes),
    ])
}

fn text_of(bytes: &[u8]) -> String {
    fetlar::read_bytes(bytes.to_vec(), &Options::default())
        .unwrap()
        .to_text(&RenderOptions::default())
}

#[test]
fn replace_in_slide_shape() {
    let d = deck();
    let (out, rep) = edit(
        &d,
        None,
        &[replace("Revenue in 2025", "Sales in 2026")],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(rep.applied[0].location, "slide 1");
    let xml = part(&out, "ppt/slides/slide1.xml");
    // The new text is in the first run, with its formatting; the rest of the match is gone.
    assert!(xml.contains(r#"<a:r><a:rPr lang="en-US" b="1"/><a:t>Sales in 2026</a:t></a:r><a:r><a:rPr lang="en-US"/><a:t> grew</a:t></a:r>"#), "{xml}");
    assert!(text_of(&out).contains("Sales in 2026 grew"));
    roxmltree::Document::parse(&xml).unwrap();
    same_entries_except(&d, &out, &["ppt/slides/slide1.xml"]);
}

#[test]
fn replace_in_table_cell() {
    let d = deck();
    let (out, _) = edit(
        &d,
        None,
        &[replace("Cell 2025", "Cell 2026")],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(part(&out, "ppt/slides/slide1.xml").contains("<a:t>Cell 2026</a:t>"));
    assert!(text_of(&out).contains("Cell 2026"));
}

#[test]
fn replace_in_notes_only_with_notes_flag() {
    let d = deck();
    let e = Edit::Replace {
        find: "2025".into(),
        with: "2026".into(),
        expect: Some(1),
        slide: None,
        notes: true,
    };
    let (out, rep) = edit(&d, None, &[e], &EditOptions::default()).unwrap();
    assert_eq!(rep.applied[0].location, "slide 1 notes");
    assert!(part(&out, "ppt/notesSlides/notesSlide1.xml").contains("Mention 2026 results"));
    same_entries_except(&d, &out, &["ppt/notesSlides/notesSlide1.xml"]);
    // Without the flag the notes are part of the scope too: the slides, tables and notes all count.
    let all = Edit::Replace {
        find: "2025".into(),
        with: "2026".into(),
        expect: Some(4),
        slide: None,
        notes: false,
    };
    let (out, rep) = edit(&d, None, &[all], &EditOptions::default()).unwrap();
    assert_eq!(rep.applied[0].count, 4);
    assert!(!text_of(&out).contains("2025"));
    assert!(text_of(&out).contains("Plan 2026 & beyond"));
}

#[test]
fn slide_filter() {
    let d = deck();
    let e = Edit::Replace {
        find: "2025".into(),
        with: "2026".into(),
        expect: None,
        slide: Some(2),
        notes: false,
    };
    let (out, rep) = edit(&d, None, &[e], &EditOptions::default()).unwrap();
    assert_eq!(rep.applied[0].count, 1);
    same_entries_except(&d, &out, &["ppt/slides/slide2.xml"]);
    let part2 = part(&out, "ppt/slides/slide2.xml");
    assert!(part2.contains("Plan 2026 &amp; beyond"), "{part2}");
    let too_far = Edit::Replace {
        find: "2025".into(),
        with: "x".into(),
        expect: None,
        slide: Some(3),
        notes: false,
    };
    let e = edit(&d, None, &[too_far], &EditOptions::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("2 slides"), "{e}");
}

#[test]
fn report_says_untracked() {
    let d = deck();
    let (_, rep) = edit(
        &d,
        None,
        &[replace("Plan", "Roadmap")],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(!rep.tracked);
    assert!(
        rep.notes.iter().any(|n| n.contains("no tracked changes")),
        "{:?}",
        rep.notes
    );
}

#[test]
fn no_match_and_wrong_ops_fail() {
    let d = deck();
    assert!(edit(&d, None, &[replace("absent", "x")], &EditOptions::default()).is_err());
    assert!(edit(&d, None, &[Edit::AcceptChanges], &EditOptions::default()).is_err());
    assert!(edit(
        &d,
        None,
        &[replace("Plan", "a\nb")],
        &EditOptions::default()
    )
    .is_err());
}

#[test]
fn real_fixture_deck() {
    let bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pptx-features.pptx"),
    )
    .unwrap();
    let text = text_of(&bytes);
    let word = text
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| w.chars().count() >= 4)
        .unwrap()
        .to_string();
    let (out, rep) = edit(
        &bytes,
        None,
        &[replace(&word, "ZZEDITED")],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(rep.applied[0].count >= 1);
    assert!(text_of(&out).contains("ZZEDITED"));
    for (k, v) in entries(&out) {
        if k.ends_with(".xml") && k.starts_with("ppt/slides/") {
            roxmltree::Document::parse(&String::from_utf8(v).unwrap()).unwrap();
        }
    }
}
