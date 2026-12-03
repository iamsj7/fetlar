//! A Word body in bounded pieces: `word/document.xml` is cut between the top-level children of `w:body`
//! (paragraphs, tables, content controls) with a streaming tokenizer, and each piece is parsed on its own,
//! wrapped in copies of the document's and the body's start tags (so every namespace declaration applies).
//! The reader then holds the DOM of one piece at a time instead of the whole part.
//!
//! The pieces cover the body's content without gaps, and the rest of the part (the skeleton: everything but
//! the body's content) is parsed too, so the part is checked as fully as when it is parsed whole. Cutting is
//! refused (and the whole part is parsed as before) when it might not give the same result: malformed XML, a
//! DTD, no body or two of them, and a top-level `mc:AlternateContent` or `w:customXml`. The Word reader never
//! looks above or beside a top-level body child (only inside it), and reads nothing of the part outside the
//! body, so the pieces give exactly the blocks of the whole part.

use memchr::memmem;
use std::ops::Range;

/// Source bytes gathered into one piece (a single larger child is a piece of its own).
const PIECE_BYTES: usize = 256 * 1024;

/// Tags between two looks at the clock while cutting.
const TAGS_PER_CLOCK: u32 = 4096;

/// What cutting finds, in order: the wrapping tags, the pieces, and the end (only when the whole part was
/// cut cleanly; anything else means the part must be read whole).
pub(crate) enum Msg {
    /// The document's and the body's start tags as written in the part, and the matching end tags.
    Head { head: String, tail: String },
    /// A run of whole top-level body children; the runs cover the body's content.
    Piece(Range<usize>),
    /// Where the body's start tag starts, and the body's content (between its start and end tags).
    End { body_tag: usize, body: Range<usize> },
}

/// The part without the body's content: what the pieces do not cover. Its offsets up to the body's content
/// are those of the part.
pub(crate) fn skeleton(src: &str, body: &Range<usize>) -> Option<String> {
    Some(format!(
        "{}{}",
        src.get(..body.start)?,
        src.get(body.end..)?
    ))
}

/// Whether the part's root element is called `document` (whatever its namespace): only then is it cut.
pub(crate) fn root_is_document(src: &str) -> bool {
    let b = src.as_bytes();
    let mut i = 0;
    while let Some(lt) = b
        .get(i..)
        .and_then(|r| memchr::memchr(b'<', r))
        .map(|o| i + o)
    {
        match b.get(lt + 1) {
            Some(b'?' | b'!') => {
                let Some(gt) = b.get(lt..).and_then(|r| memchr::memchr(b'>', r)) else {
                    return false;
                };
                i = lt + gt + 1;
            }
            _ => return tag_name(b, lt).is_some_and(|(_, local)| local == b"document"),
        }
    }
    false
}

/// The name of a start tag that starts at `lt` (after the `<`), and its local part.
fn tag_name(b: &[u8], lt: usize) -> Option<(&[u8], &[u8])> {
    let rest = b.get(lt + 1..)?;
    let end = rest
        .iter()
        .position(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>'))?;
    let name = rest.get(..end)?;
    let local = match memchr::memrchr(b':', name) {
        Some(i) => name.get(i + 1..)?,
        None => name,
    };
    Some((name, local))
}

/// Cut the body of `word/document.xml` into pieces, handing each to `emit` as soon as it is found (`emit`
/// returns false to stop); None when the part should be parsed whole. Only the tags are
/// looked at (the root, the first element called `body` under it, and the elements under that); whether the
/// part is well-formed, and whether that element is really the document's `w:body`, is for the parser of the
/// pieces and of the skeleton to say. `over_time` stops the cutting (the whole-part reader then meets the
/// deadline).
pub(crate) fn scan(
    src: &str,
    over_time: &dyn Fn() -> bool,
    emit: &mut dyn FnMut(Msg) -> bool,
) -> Option<()> {
    let b = src.as_bytes();
    let mut depth = 0usize;
    let mut head = String::new();
    let mut root_name: &[u8] = b"";
    let mut seen_body = false;
    let mut in_body = false;
    // Where the run of children being gathered starts.
    let mut run_start = 0usize;
    let mut body_tag = 0usize;
    let mut body = 0..0;
    let mut tags = 0u32;
    // One pass over the `<` and `>` of the part; comments, CDATA and processing instructions are skipped
    // (they may hold either). `lt` is the start of the tag being read.
    let mut base = 0usize;
    let mut marks = memchr::memchr2_iter(b'<', b'>', b);
    let mut lt: Option<usize> = None;
    while let Some(at) = marks.next() {
        let p = base + at;
        if b.get(p) == Some(&b'<') {
            if lt.is_some() {
                return None; // `<` inside a tag: not well-formed
            }
            let skip = match b.get(p + 1) {
                Some(b'!') => {
                    let rest = b.get(p..)?;
                    if rest.starts_with(b"<!--") {
                        p + 4 + memmem::find(rest.get(4..)?, b"-->")? + 3
                    } else if rest.starts_with(b"<![CDATA[") {
                        p + 9 + memmem::find(rest.get(9..)?, b"]]>")? + 3
                    } else {
                        // A DTD (refused by the parser) or something else that is not plain content.
                        return None;
                    }
                }
                Some(b'?') => p + 2 + memmem::find(b.get(p + 2..)?, b"?>")? + 2,
                _ => {
                    lt = Some(p);
                    continue;
                }
            };
            base = skip;
            marks = memchr::memchr2_iter(b'<', b'>', b.get(skip..)?);
            continue;
        }
        // A `>` outside a tag is text. One inside an attribute value (legal, but Word writes `&gt;`) ends the
        // tag early: the pieces then do not parse, and the part is read whole.
        let Some(lt) = lt.take() else {
            continue;
        };
        let gt = p;
        tags = tags.wrapping_add(1);
        if tags.is_multiple_of(TAGS_PER_CLOCK) && over_time() {
            return None;
        }
        if b.get(lt + 1) == Some(&b'/') {
            depth = depth.checked_sub(1)?;
            match depth {
                // A child ends: the run so far is a piece once it is large enough.
                2 if in_body && gt + 1 - run_start >= PIECE_BYTES => {
                    if !emit(Msg::Piece(run_start..gt + 1)) {
                        return None;
                    }
                    run_start = gt + 1;
                }
                1 if in_body => {
                    in_body = false;
                    body.end = lt;
                    if lt > run_start && !emit(Msg::Piece(run_start..lt)) {
                        return None;
                    }
                }
                _ => {}
            }
            continue;
        }
        let empty = gt > lt + 1 && b.get(gt - 1) == Some(&b'/');
        // Names matter only down to the body's children.
        if depth <= 2 {
            let (name, local) = tag_name(b, lt)?;
            match depth {
                0 => {
                    if empty || !root_name.is_empty() {
                        return None;
                    }
                    root_name = name;
                    head.push_str(src.get(lt..gt + 1)?);
                }
                1 if local == b"body" => {
                    // One body, with children.
                    if seen_body || empty {
                        return None;
                    }
                    seen_body = true;
                    in_body = true;
                    head.push_str(src.get(lt..gt + 1)?);
                    body_tag = lt;
                    run_start = gt + 1;
                    body.start = gt + 1;
                    let tail = format!(
                        "</{}></{}>",
                        std::str::from_utf8(name).ok()?,
                        std::str::from_utf8(root_name).ok()?
                    );
                    if !emit(Msg::Head {
                        head: std::mem::take(&mut head),
                        tail,
                    }) {
                        return None;
                    }
                }
                2 if in_body => {
                    if matches!(local, b"AlternateContent" | b"customXml") {
                        return None;
                    }
                    if empty && gt + 1 - run_start >= PIECE_BYTES {
                        if !emit(Msg::Piece(run_start..gt + 1)) {
                            return None;
                        }
                        run_start = gt + 1;
                    }
                }
                _ => {}
            }
        }
        if !empty {
            depth += 1;
        }
    }
    if lt.is_some() {
        return None;
    }
    if depth != 0 || !seen_body || in_body {
        return None;
    }
    emit(Msg::End { body_tag, body }).then_some(())
}

/// The part cut into pieces at once: the messages of [`scan`], or None when it should be read whole.
pub(crate) fn cut(src: &str, over_time: &dyn Fn() -> bool) -> Option<Vec<Msg>> {
    let mut out = Vec::new();
    scan(src, over_time, &mut |m| {
        out.push(m);
        true
    })?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// The pieces, the wrapping tags, and the body's content.
    type Parts = (Vec<Range<usize>>, String, String, Range<usize>);

    fn parts(xml: &str) -> Option<Parts> {
        let (mut pieces, mut h, mut t, mut b) = (Vec::new(), String::new(), String::new(), None);
        for m in cut(xml, &|| false)? {
            match m {
                Msg::Head { head, tail } => (h, t) = (head, tail),
                Msg::Piece(r) => pieces.push(r),
                Msg::End { body, .. } => b = Some(body),
            }
        }
        Some((pieces, h, t, b?))
    }

    fn pieces(xml: &str) -> Option<Vec<String>> {
        let (p, head, tail, _) = parts(xml)?;
        Some(
            p.iter()
                .map(|r| format!("{head}{}{tail}", &xml[r.clone()]))
                .collect(),
        )
    }

    #[test]
    fn body_children_are_wrapped_in_the_document_and_body_tags() {
        let xml = format!(
            r#"<?xml version="1.0"?><w:document {NS}><w:body><w:p><w:r><w:t>a</w:t></w:r></w:p> <w:tbl/><w:sectPr/></w:body></w:document>"#
        );
        let p = pieces(&xml).unwrap();
        assert_eq!(
            p,
            vec![format!(
                r#"<w:document {NS}><w:body><w:p><w:r><w:t>a</w:t></w:r></w:p> <w:tbl/><w:sectPr/></w:body></w:document>"#
            )]
        );
        let (_, _, _, body) = parts(&xml).unwrap();
        assert_eq!(
            skeleton(&xml, &body).unwrap(),
            format!(r#"<?xml version="1.0"?><w:document {NS}><w:body></w:body></w:document>"#)
        );
    }

    #[test]
    fn what_the_pieces_leave_out_is_still_parsed() {
        let xml = format!(r#"<w:document {NS}><w:body><w:p/></w:body></w:document>trailing"#);
        let (_, _, _, body) = parts(&xml).unwrap();
        assert!(crate::pkg::parse_xml(&skeleton(&xml, &body).unwrap()).is_err());
    }

    #[test]
    fn comments_and_cdata_do_not_end_a_child() {
        let xml = format!(
            r#"<w:document {NS}><w:body><w:p><!-- </w:p> --><![CDATA[</w:p>]]><?pi </w:p>?></w:p></w:body></w:document>"#
        );
        assert_eq!(parts(&xml).unwrap().0.len(), 1);
        assert!(crate::pkg::parse_xml(&pieces(&xml).unwrap()[0]).is_ok());
    }

    #[test]
    fn only_a_document_root_is_cut() {
        assert!(root_is_document(&format!(
            r#"<?xml version="1.0"?><!-- c --><w:document {NS}/>"#
        )));
        assert!(!root_is_document(
            r#"<?xml version="1.0"?><p:presentation/>"#
        ));
        assert!(!root_is_document(""));
    }

    #[test]
    fn unsafe_or_malformed_parts_are_not_cut() {
        for xml in [
            format!(r#"<w:document {NS}><w:body><w:p></w:body></w:document>"#),
            format!(r#"<w:document {NS}><w:body><w:p/></w:body>"#),
            format!(r#"<w:document {NS}><w:body/></w:document>"#),
            format!(
                r#"<w:document {NS}><w:body><w:p/></w:body><w:body><w:p/></w:body></w:document>"#
            ),
            format!(
                r#"<w:document {NS}><w:body><w:customXml><w:p/></w:customXml></w:body></w:document>"#
            ),
            format!(
                r#"<w:document {NS} xmlns:mc="m"><w:body><mc:AlternateContent/></w:body></w:document>"#
            ),
            format!(r#"<!DOCTYPE x><w:document {NS}><w:body><w:p/></w:body></w:document>"#),
        ] {
            assert!(pieces(&xml).is_none(), "{xml}");
        }
    }

    #[test]
    fn large_bodies_are_cut_between_children() {
        let para = format!("<w:p><w:r><w:t>{}</w:t></w:r></w:p>", "x".repeat(1000));
        let xml = format!(
            r#"<w:document {NS}><w:body>{}</w:body></w:document>"#,
            para.repeat(1000)
        );
        let (p, _, _, _) = parts(&xml).unwrap();
        assert!(p.len() >= 3);
        // The pieces follow each other without gaps and end on a child's end.
        let joined: String = p.iter().map(|r| &xml[r.clone()]).collect();
        assert_eq!(joined, para.repeat(1000));
        for r in &p {
            assert!(xml[r.clone()].ends_with("</w:p>"));
        }
    }
}
