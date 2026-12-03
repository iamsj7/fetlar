//! Template parsing and filling: a committed fixture with one part replaced by fuzzer bytes (so it always
//! gets past the zip layer), compiled as a template and filled with data that has every kind of value.
//!
//! Input: `[seed, entry, part bytes...]`. The part bytes are tried as they are and with placeholders and
//! blocks prepended to their text, so the placeholder code is reached from the first run.
//!
//! With the high bit of `seed` set the part bytes are not a replacement but are written into a relationship,
//! a content type or a field, so the package audit (relationship allowlist, macros, fields, reachability) is
//! reached with well-formed packages: the bytes become the Type, Target, TargetMode, PartName, ContentType or
//! instruction text, in either quote style, with `strip_external` on and off and with a formula screen.
#![no_main]

use fetlar::template::{FillOptions, FormulaScreen, Missing, Template};
use libfuzzer_sys::fuzz_target;

fn options() -> FillOptions {
    let mut o = FillOptions::default().missing(Missing::Empty);
    o.max_iterations = 10_000;
    o.max_output_mb = 8;
    o.max_value_chars = 10_000;
    o
}

const TYPES: [&str; 10] = [
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles",
    "http://schemas.microsoft.com/office/2006/relationships/vbaProject",
    "http://schemas.microsoft.com/office/2007/relationships/ui/extensibility",
    "http://example.com/other",
];

/// A package with the fuzzer's bytes put into a relationship, content type or field.
fn audited(seed: &fetlar_fuzz::Seed, mode: u8, part: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(part).replace(['<', '>'], "");
    let (b0, b1) = (
        part.first().copied().unwrap_or(0),
        part.get(1).copied().unwrap_or(0),
    );
    let q = if b1 & 1 == 0 { '"' } else { '\'' };
    let ty = TYPES[b0 as usize % TYPES.len()];
    let tm = [
        "",
        " TargetMode=\"External\"",
        " TargetMode='external'",
        " TargetMode=\"Internal\"",
    ][(b1 >> 1) as usize % 4];
    let rel = format!(
        "<Relationship Id={q}rIdF{q} Type={q}{ty}{q} Target={q}{}{q}{tm}/>",
        text.replace(q, "")
    );
    let field = format!(
        "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>{}</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p><w:p><w:fldSimple w:instr={q}{}{q}><w:r/></w:fldSimple></w:p>",
        text.replace('&', ""),
        text.replace(q, "").replace('&', "")
    );
    let over = format!(
        "<Override PartName=\"/{}\" ContentType=\"{}\"/>",
        text.replace('"', ""),
        text.replace('"', "").chars().rev().collect::<String>()
    );
    let entries: Vec<(String, Vec<u8>)> = seed
        .entries
        .iter()
        .enumerate()
        .map(|(i, (name, b))| {
            let mut t = String::from_utf8_lossy(b).into_owned();
            let rels = name.to_ascii_lowercase().ends_with(".rels");
            let hit = i % 3 == mode as usize % 3;
            match mode >> 4 & 3 {
                0 if rels && hit => {
                    t = t.replacen("</Relationships>", &format!("{rel}</Relationships>"), 1)
                }
                1 if name == "[Content_Types].xml" => {
                    t = t.replacen("</Types>", &format!("{over}</Types>"), 1)
                }
                2 if name.ends_with("document.xml") => {
                    t = t.replacen("</w:body>", &format!("{field}</w:body>"), 1)
                }
                _ => return (name.clone(), b.clone()),
            }
            (name.clone(), t.into_bytes())
        })
        .collect();
    let mut entries = entries;
    if b0 & 0x80 != 0 {
        entries.push((text.chars().take(40).collect(), part.to_vec()));
    }
    fetlar_fuzz::build_zip(entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())))
}

fuzz_target!(|data: &[u8]| {
    let [s, e, part @ ..] = data else {
        return;
    };
    let seeds = fetlar_fuzz::seeds();
    let seed = &seeds[(*s & 0x7f) as usize % seeds.len()];
    if *s & 0x80 != 0 {
        let zip = audited(seed, *e, part);
        if let Ok(t) = Template::open(zip) {
            let json = serde_json::json!({"a": "x", "items": [{"a": 1}]});
            let _ = t.fill(&json, &options());
            let screen = FormulaScreen::new(|f, _| f.contains('!').then(|| "x".to_string()));
            let _ = t.fill(
                &json,
                &options().strip_external(true).screen_formulas(screen),
            );
        }
        return;
    }
    let pick = *e as usize % seed.entries.len();
    let json = serde_json::json!({
        "a": "x", "b": 1.5, "c": true, "d": null, "n": "2026-03-01", "name": "علي",
        "items": [{"a": 1, "b": [1, 2]}, {"a": "y", "b": []}, 3, "z"],
        "o": {"p": {"q": [0, 1]}}
    });
    for prefix in [
        &b""[..],
        &b"{{a}}{{#items}}{{a}}{{?b}}{{/b}}{{/items}}{{n | date:\"d mmmm yyyy\"}}"[..],
    ] {
        let mut body = prefix.to_vec();
        body.extend_from_slice(part);
        let zip = fetlar_fuzz::build_zip(seed.entries.iter().enumerate().map(|(i, (name, b))| {
            let b: &[u8] = if i == pick { &body } else { b };
            (name.as_str(), b)
        }));
        if let Ok(t) = Template::open(zip) {
            let _ = t.names();
            let _ = t.fill(&json, &options());
        }
    }
});
