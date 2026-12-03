#![allow(clippy::unwrap_used)]

use super::*;
use serde_json::json;

fn doc(md: &str) -> Value {
    to_content(md, None).unwrap()
}

fn blocks(md: &str) -> Vec<Value> {
    doc(md)["blocks"].as_array().unwrap().clone()
}

fn runs(b: &Value) -> Vec<Value> {
    match b.get("runs") {
        Some(r) => r.as_array().unwrap().clone(),
        None => vec![json!({"text": b["text"]})],
    }
}

#[test]
fn headings_atx_and_setext() {
    let b = blocks("# One\n\nTwo\n---\n\nThree\n===\n\n### Four ###\n\n####### seven\n");
    assert_eq!(b[0]["type"], "heading");
    assert_eq!(
        (b[0]["level"].clone(), b[0]["text"].clone()),
        (json!(1), json!("One"))
    );
    assert_eq!(
        (b[1]["level"].clone(), b[1]["text"].clone()),
        (json!(2), json!("Two"))
    );
    assert_eq!(
        (b[2]["level"].clone(), b[2]["text"].clone()),
        (json!(1), json!("Three"))
    );
    assert_eq!(
        (b[3]["level"].clone(), b[3]["text"].clone()),
        (json!(3), json!("Four"))
    );
    // Seven hashes is not a heading.
    assert_eq!(b[4]["type"], "paragraph");
}

#[test]
fn emphasis_bold_italic_both_strike_and_code() {
    let b = blocks("a **b** *c* ***d*** ~~e~~ `f` _g_ __h__ snake_case_name 2*3*4\n");
    let r = runs(&b[0]);
    let find = |t: &str| {
        r.iter()
            .find(|x| x["text"] == t)
            .unwrap_or_else(|| panic!("{t} in {r:?}"))
            .clone()
    };
    assert_eq!(find("b")["bold"], true);
    assert_eq!(find("c")["italic"], true);
    let d = find("d");
    assert_eq!(
        (d["bold"].clone(), d["italic"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(find("e")["strike"], true);
    assert_eq!(find("f")["font"], "Consolas");
    assert_eq!(find("g")["italic"], true);
    assert_eq!(find("h")["bold"], true);
    // Underscores inside a word stay; stars inside a word make emphasis.
    let all: String = r.iter().map(|x| x["text"].as_str().unwrap()).collect();
    assert!(all.contains("snake_case_name"), "{all}");
    assert!(all.contains("2c4") || all.contains("234"), "{all}");
}

#[test]
fn unmatched_markers_stay_text() {
    let b = blocks("2 * 3 * 4 and a_b and **open and ~tilde~\n");
    assert_eq!(b[0]["text"], "2 * 3 * 4 and a_b and **open and ~tilde~");
}

#[test]
fn hard_breaks_soft_breaks_and_escapes() {
    let b = blocks("one  \ntwo\\\nthree\nfour \\*x\\* &amp; &#169; &copy; &nope; \\q\n");
    let r = runs(&b[0]);
    let breaks = r.iter().filter(|x| x["break"] == "line").count();
    assert_eq!(breaks, 2);
    let text: String = r.iter().filter_map(|x| x["text"].as_str()).collect();
    assert_eq!(text, "onetwothree four *x* & © © &nope; \\q");
}

#[test]
fn br_tag_breaks_and_other_html_is_dropped() {
    let b = blocks("a<br>b <span>c</span> <!-- hidden --> d\n");
    let r = runs(&b[0]);
    assert!(r.iter().any(|x| x["break"] == "line"));
    let text: String = r.iter().filter_map(|x| x["text"].as_str()).collect();
    assert_eq!(text, "ab c  d");
}

#[test]
fn only_web_and_mail_links_stay_links() {
    let b = blocks(
        "[a](https://x.org \"t\") [b](http://y.org) [c](mailto:z@x.org) [d](javascript:alert(1)) [e](ftp://h/f) [f](page.html) <https://auto.org> https://bare.org/p.\n",
    );
    let r = runs(&b[0]);
    let links: Vec<(String, String)> = r
        .iter()
        .filter_map(|x| {
            Some((
                x["text"].as_str()?.to_string(),
                x["link"].as_str()?.to_string(),
            ))
        })
        .collect();
    let pair = |t: &str, l: &str| (t.to_string(), l.to_string());
    assert_eq!(
        links,
        [
            pair("a", "https://x.org"),
            pair("b", "http://y.org"),
            pair("c", "mailto:z@x.org"),
            pair("https://auto.org", "https://auto.org"),
            pair("https://bare.org/p", "https://bare.org/p"),
        ]
    );
    // The refused links are plain text.
    let plain: String = r
        .iter()
        .filter(|x| x.get("link").is_none())
        .filter_map(|x| x["text"].as_str())
        .collect();
    assert!(plain.contains("d e f"), "{plain}");
    assert!(!plain.contains("javascript"));
}

#[test]
fn reference_links_and_definitions() {
    let b = blocks(
        "[text][r] and [r] and [x][].\n\n[r]: https://ref.org \"Title\"\n[x]: <https://x.org>\n",
    );
    assert_eq!(b.len(), 1);
    let r = runs(&b[0]);
    let links: Vec<_> = r.iter().filter_map(|x| x.get("link")).collect();
    assert_eq!(
        links,
        [
            &json!("https://ref.org"),
            &json!("https://ref.org"),
            &json!("https://x.org")
        ]
    );
}

#[test]
fn code_span_with_backticks_and_code_block() {
    let b = blocks(
        "``a ` b`` end\n\n```rust\nfn main() {\n\tlet x = 1;\n\n}\n```\n\n    indented\n    code\n",
    );
    let r = runs(&b[0]);
    assert_eq!(r[0]["text"], "a ` b");
    assert_eq!(r[0]["font"], "Consolas");
    // Four code lines (the blank one kept), then two for the indented block.
    let code: Vec<&Value> = b[1..].iter().collect();
    assert_eq!(code.len(), 6);
    assert_eq!(code[1]["text"], "    let x = 1;");
    assert_eq!(code[2]["text"], "");
    assert!(code
        .iter()
        .all(|c| c["font"] == "Consolas" && c["type"] == "paragraph"));
    assert_eq!(code[5]["text"], "code");
}

#[test]
fn bullets_numbers_nesting_start_and_tasks() {
    let b = blocks(
        "- one\n  - two\n    - three\n- back\n\n5. five\n6. six\n   1. inner\n\n- [ ] todo\n- [x] done\n",
    );
    let items: Vec<(String, i64, bool, Option<i64>)> = b
        .iter()
        .map(|x| {
            (
                x["text"].as_str().unwrap().to_string(),
                x["level"].as_i64().unwrap(),
                x["ordered"].as_bool().unwrap(),
                x.get("start").and_then(Value::as_i64),
            )
        })
        .collect();
    assert_eq!(items[0], ("one".into(), 0, false, None));
    assert_eq!(items[1].1, 1);
    assert_eq!(items[2].1, 2);
    assert_eq!(items[3].1, 0);
    assert_eq!(items[4], ("five".into(), 0, true, Some(5)));
    assert_eq!(items[5].3, None);
    assert_eq!(items[6], ("inner".into(), 1, true, None));
    assert_eq!(items[7].0, "\u{2610} todo");
    assert_eq!(items[8].0, "\u{2611} done");
    // Lists of different kinds are different lists; nested lists of the same kind share one.
    assert_eq!(b[0]["list"], b[2]["list"]);
    assert_ne!(b[0]["list"], b[4]["list"]);
    assert_eq!(b[4]["list"], b[6]["list"]);
}

#[test]
fn a_list_item_with_more_paragraphs_keeps_them_indented() {
    let b = blocks("1. first\n\n   more text\n\n2. second\n");
    assert_eq!(b.len(), 3);
    assert_eq!(b[1]["type"], "paragraph");
    assert_eq!(b[1]["indent_left"], 0.5);
    assert_eq!(b[2]["ordered"], true);
}

#[test]
fn quotes_use_the_quote_style_and_nest() {
    let b = blocks("> one\n> two\nlazy\n>\n> > deep\n");
    assert_eq!(b[0]["style"], "Quote");
    assert_eq!(b[0]["text"], "one two lazy");
    assert_eq!(b[1]["style"], "Quote");
    assert_eq!(b[1]["indent_left"], 0.4);
}

#[test]
fn rules_are_not_headings_or_lists() {
    let b = blocks("text\n\n---\n\n* * *\n\n- - -\n");
    assert_eq!(b.len(), 4);
    for r in &b[1..] {
        assert_eq!(r["tabs"][0]["leader"], "underscore");
    }
    let b = blocks("para\n---\n");
    assert_eq!(b[0]["type"], "heading");
}

#[test]
fn tables_with_alignment_escaped_pipes_and_short_rows() {
    let b = blocks("| A | B | C |\n|:--|:-:|--:|\n| 1 | `x` \\| y | **z** |\n| only |\n\nafter\n");
    let t = &b[0];
    assert_eq!(t["type"], "table");
    assert_eq!(t["header_rows"], 1);
    assert_eq!(t["rows"][0], json!(["A", "B", "C"]));
    assert_eq!(t["rows"][1][0], "1");
    assert_eq!(t["rows"][1][1]["runs"][0]["font"], "Consolas");
    assert_eq!(t["rows"][1][2]["runs"][0]["bold"], true);
    assert_eq!(t["rows"][2], json!(["only", "", ""]));
    assert_eq!(t["cell_align"]["1,1"], "center");
    assert_eq!(t["cell_align"]["0,2"], "right");
    assert_eq!(t["cell_align"]["2,0"], "left");
    assert_eq!(b[1]["text"], "after");
}

#[test]
fn a_pipe_line_without_a_delimiter_row_is_a_paragraph() {
    let b = blocks("a | b\nc | d\n");
    assert_eq!(b[0]["type"], "paragraph");
}

#[test]
fn front_matter_sets_properties() {
    let d = to_content(
        "---\ntitle: \"My: Title\"\nauthor: Me\nunknown: x\n---\n# Body\n",
        None,
    )
    .unwrap();
    assert_eq!(
        d["properties"],
        json!({"title": "My: Title", "author": "Me"})
    );
    assert_eq!(d["blocks"][0]["text"], "Body");
    // Without a closing line it is just text.
    let d = to_content("---\ntitle: x\n", None).unwrap();
    assert!(d.get("properties").is_none());
}

#[test]
fn images_local_remote_and_in_text() {
    let b =
        blocks("![logo](img/logo.png) and ![remote](https://x.org/a.png) and ![](a%20b.png) end\n");
    assert_eq!(b[0]["type"], "image");
    assert_eq!(b[0]["src"], "img/logo.png");
    assert_eq!(b[0]["alt"], "logo");
    // The text between pictures stays text; the remote picture is its alt text.
    assert_eq!(b[1]["text"], " and remote and ");
    assert_eq!(b[2]["src"], "a b.png");
    assert_eq!(b[2]["alt"], "a b.png");
    assert_eq!(b[3]["text"], " end");
}

#[test]
fn arabic_document_is_right_to_left_and_english_paragraph_is_not() {
    let d = doc("# خطة الطوارئ\n\nتهدف هذه الخطة إلى حماية الموظفين مع تقرير Q3 report للربع.\n\nOnly English here.\n\n| أ | ب |\n|--|--|\n| 1 | 2 |\n");
    assert_eq!(d["rtl"], true);
    let b = d["blocks"].as_array().unwrap();
    assert!(b[0].get("rtl").is_none());
    let r = runs(&b[1]);
    assert!(r
        .iter()
        .any(|x| x["text"].as_str().unwrap().contains("Q3") && x["lang"] == "en-US"));
    assert!(r
        .iter()
        .any(|x| x["lang"].is_null() && x["text"].as_str().unwrap().contains("تهدف")));
    assert_eq!(b[2]["rtl"], false);
    assert!(b[3].get("rtl").is_none());
}

#[test]
fn a_mostly_english_document_with_an_arabic_paragraph() {
    let d = doc("Plenty of English text in this paragraph, enough to win.\n\nمرحبا\n");
    assert!(d.get("rtl").is_none());
    assert_eq!(d["blocks"][1]["rtl"], true);
}

#[test]
fn style_is_merged_around_the_blocks() {
    let style = json!({
        "defaults": {"font": "Georgia", "size": 11},
        "properties": {"author": "Brand", "title": "Style title"},
        "footers": {"default": [{"text": "Page "}, {"field": "PAGE"}]},
        "sections": [{"page": "Letter", "margins": {"left": 1.5, "right": 1.5}}],
        "table": {"header_shading": "D9E2F3"}
    });
    let d = to_content(
        "---\ntitle: From front matter\n---\n# H\n\n| a |\n|---|\n| b |\n",
        Some(&style),
    )
    .unwrap();
    assert_eq!(d["defaults"]["font"], "Georgia");
    assert_eq!(
        d["properties"],
        json!({"author": "Brand", "title": "From front matter"})
    );
    assert_eq!(d["footers"]["default"][1]["field"], "PAGE");
    assert_eq!(d["sections"][0]["page"], "Letter");
    assert_eq!(d["sections"][0]["blocks"][0]["text"], "H");
    assert!(d.get("blocks").is_none());
    assert_eq!(d["sections"][0]["blocks"][1]["header_shading"], "D9E2F3");
    assert!(d.get("table").is_none());
}

#[test]
fn a_style_with_blocks_or_unknown_keys_is_refused() {
    let e = to_content("x", Some(&json!({"blocks": []}))).unwrap_err();
    assert!(e.contains("no \"blocks\""), "{e}");
    let e = to_content("x", Some(&json!({"colours": 1}))).unwrap_err();
    assert!(e.contains("unknown key \"colours\""), "{e}");
    let e = to_content("x", Some(&json!({"sections": [{}, {}]}))).unwrap_err();
    assert!(e.contains("one section"), "{e}");
    assert!(to_content("x", Some(&json!([1]))).is_err());
}

#[test]
fn a_code_style_in_the_style_file_replaces_the_direct_formatting() {
    let style = json!({"styles": [{"id": "Code", "name": "Code", "type": "paragraph"}]});
    let d = to_content("```\nx\n```\n", Some(&style)).unwrap();
    assert_eq!(d["blocks"][0]["style"], "Code");
    assert!(d["blocks"][0].get("font").is_none());
}

#[test]
fn empty_input_gives_an_empty_document() {
    assert_eq!(blocks("").len(), 0);
    assert_eq!(blocks("\n\n  \n").len(), 0);
}

#[test]
fn names_that_are_markdown() {
    assert!(is_markdown_name("a.md") && is_markdown_name("A.MARKDOWN"));
    assert!(!is_markdown_name("a.json") && !is_markdown_name("-"));
}

fn survives(md: &str) {
    // Nesting is capped, so a modest 2 MB stack (less than the CLI's worker thread has) is enough.
    let md = md.to_string();
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let _ = to_content(&md, None);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_quotes_do_not_crash() {
    survives(&(">".repeat(100_000) + " x"));
}

#[test]
fn deep_lists_do_not_crash() {
    survives(
        &(0..300)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect::<String>(),
    );
}

#[test]
fn deep_brackets_and_emphasis_do_not_crash() {
    survives(&("[".repeat(100_000) + "x" + &"](https://a.b)".repeat(50)));
    survives(&("*".repeat(100_000) + "x" + &"*".repeat(100_000)));
    survives(&"`".repeat(100_000));
}

#[test]
fn percent_escapes_before_multibyte_characters_do_not_crash() {
    assert_eq!(image_src("a%20b.png").as_deref(), Some("a b.png"));
    assert_eq!(image_src("a%éb.png").as_deref(), Some("a%éb.png"));
    assert_eq!(image_src("a%Aé.png").as_deref(), Some("a%Aé.png"));
}

#[test]
fn table_cells_with_formatting_are_runs_so_table_settings_reach_them() {
    let b = blocks("| **A** | b |\n|--|--|\n| `c` | d |\n");
    let t = &b[0];
    assert_eq!(t["widths"], "auto");
    assert_eq!(
        t["rows"][0][0],
        json!({"runs": [{"text": "A", "bold": true}]})
    );
    assert_eq!(t["rows"][0][1], "b");
    assert!(t["rows"][1][0].get("blocks").is_none());
    let d = to_content(
        "| a |\n|--|\n| b |\n",
        Some(&json!({"table": {"widths": [2.0]}})),
    )
    .unwrap();
    assert_eq!(d["blocks"][0]["widths"], json!([2.0]));
}

#[test]
fn the_table_style_holds_table_settings_only() {
    for k in ["rows", "type", "merges", "caption", "colours"] {
        let e = to_content("x", Some(&json!({"table": {k: 1}}))).unwrap_err();
        assert!(
            e.contains(&format!("unknown key \"{k}\" in \"table\"")),
            "{e}"
        );
    }
    assert!(to_content("x", Some(&json!({"table": 1}))).is_err());
    assert!(to_content(
        "x",
        Some(&json!({"table": {"header_bold": true, "font_size": 9}}))
    )
    .is_ok());
    assert!(to_content("x", Some(&json!({"embed_fonts": ["a.ttf"]}))).is_ok());
}

#[test]
fn hostile_inline_text_is_parsed_in_linear_time() {
    let cases = [
        "*a".repeat(100_000),
        "*a".repeat(200_000),
        "[a](".repeat(30_000),
        "_a_*".repeat(30_000),
        "![a](".repeat(30_000),
        "<a".repeat(50_000),
        "[a][".repeat(30_000),
        "`a".repeat(30_000),
        format!("http://a{}", ".".repeat(100_000)),
        "[".repeat(30_000) + &"[a](b)".repeat(30_000),
    ];
    for c in &cases {
        let t = std::time::Instant::now();
        let _ = doc(c);
        let took = t.elapsed();
        assert!(took.as_secs_f64() < 5.0, "{} bytes took {took:?}", c.len());
    }
}

fn timed(md: &str) -> (Value, Vec<String>, std::time::Duration) {
    let t = std::time::Instant::now();
    let (v, w) = to_content_with_warnings(md, None).unwrap();
    (v, w, t.elapsed())
}

#[test]
fn hostile_html_finishes_fast() {
    let limit = std::time::Duration::from_secs(2);
    for n in [45_000usize, 300_000] {
        let nested = format!("<table><tr><td>{}x</td></tr></table>\n", "<b>".repeat(n));
        let (v, w, d) = timed(&nested);
        assert!(d < limit, "nested frames n={n}: {d:?}");
        assert!(w.iter().any(|m| m.contains("nested more than")), "{w:?}");
        assert!(v.to_string().contains("\"x\""));
    }
    for n in [50_000usize, 500_000] {
        let (_, _, d) = timed(&format!(
            "<table><tr><td>{}</td></tr></table>\n",
            "<a".repeat(n)
        ));
        assert!(d < limit, "unclosed tags n={n}: {d:?}");
    }
    let (_, _, d) = timed(&format!(
        "<table><tr><td>{}x</td></tr></table>\n",
        "<br>".repeat(300_000)
    ));
    assert!(d < limit, "breaks: {d:?}");
}

#[test]
fn unclosed_table_ends_at_blank_line() {
    let (v, w) = to_content_with_warnings(
        "<table><tr><td>x</td></tr>\n\n# Heading\n\nPara after\n",
        None,
    )
    .unwrap();
    let s = v.to_string();
    assert!(s.contains("Heading") && s.contains("Para after"), "{s}");
    assert!(w.iter().any(|m| m.contains("not closed")), "{w:?}");
}

#[test]
fn kbd_samp_tt_are_code() {
    for tag in ["kbd", "samp", "tt"] {
        let md = format!("<table><tr><td>a <{tag}>Ctrl</{tag}> b</td></tr></table>\n");
        let s = doc(&md).to_string();
        assert!(s.contains("Consolas"), "{tag}: {s}");
    }
}
