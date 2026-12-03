//! Templates made of real files with random damage and placeholder fragments spliced in: opening and filling
//! must end in `Ok` or an error, never a panic, hang or runaway output.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::template::{FillOptions, Missing, Template};
use serde_json::json;
use std::io::{Cursor, Read, Write};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const FRAGMENTS: [&str; 14] = [
    "{{a}}",
    "{{#items}}",
    "{{/items}}",
    "{{?b}}",
    "{{else}}",
    "{{/b}}",
    "{{^c}}",
    "{{a | number:\"0.0\"}}",
    "{{@index}}",
    "{{%pic}}",
    "\\{{",
    "{{",
    "}}",
    "{{n | hijri:\"d mmmm yyyy\"}}",
];

fn parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut d = Vec::new();
            f.read_to_end(&mut d).unwrap();
            (f.name().unwrap().to_string(), d)
        })
        .collect()
}

fn build(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, d) in parts {
        z.start_file(n, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(d).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[test]
fn damaged_templates_never_panic() {
    let seeds: [&[u8]; 4] = [
        include_bytes!("fixtures/docx-features.docx"),
        include_bytes!("fixtures/docx-form.docx"),
        include_bytes!("fixtures/docx-letter-ar.docx"),
        include_bytes!("fixtures/xlsx-features.xlsx"),
    ];
    let data = json!({"a": "x", "b": 1.5, "c": true, "n": "2026-03-01", "items": [{"a": 1}, {"a": 2}, 3], "pic": "none"});
    let mut o = FillOptions::default().missing(Missing::Empty);
    o.max_iterations = 5_000;
    o.max_output_mb = 16;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut opened, mut filled) = (0, 0);
    for seed in seeds {
        let base = parts(seed);
        for _ in 0..250 {
            let mut p = base.clone();
            let targets: Vec<usize> = p
                .iter()
                .enumerate()
                .filter(|(_, (n, _))| {
                    n.ends_with(".xml")
                        && (n.contains("document")
                            || n.contains("sheet")
                            || n.contains("shared")
                            || n.contains("header"))
                })
                .map(|(i, _)| i)
                .collect();
            if targets.is_empty() {
                continue;
            }
            let t = targets[rng.below(targets.len())];
            let body = &mut p[t].1;
            for _ in 0..1 + rng.below(6) {
                if body.is_empty() {
                    break;
                }
                let at = rng.below(body.len());
                match rng.below(4) {
                    0 => {
                        let f = FRAGMENTS[rng.below(FRAGMENTS.len())];
                        // Splice at a text position so the XML mostly stays well formed.
                        let text_at = body[at..]
                            .iter()
                            .position(|b| *b == b'>')
                            .map_or(at, |k| at + k + 1);
                        body.splice(text_at..text_at, f.bytes());
                    }
                    1 => body[at] = rng.next() as u8,
                    2 => {
                        let end = (at + rng.below(40)).min(body.len());
                        body.drain(at..end);
                    }
                    _ => {
                        let end = (at + rng.below(60)).min(body.len());
                        let chunk = body[at..end].to_vec();
                        body.splice(at..at, chunk);
                    }
                }
            }
            if let Ok(t) = Template::open(build(&p)) {
                opened += 1;
                if t.fill(&data, &o).is_ok() {
                    filled += 1;
                }
            }
        }
    }
    // Most damaged files are refused; some must get through, or the test proves nothing.
    assert!(opened > 50, "{opened} opened");
    assert!(filled > 20, "{filled} filled");
}
