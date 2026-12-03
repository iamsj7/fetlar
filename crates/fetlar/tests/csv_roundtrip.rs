//! Write tricky rows with `fetlar::write::csv`, parse them back with the `csv` crate.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use fetlar::write::csv::{CsvOptions, CsvWriter, Encoding, LineEnding};

const PIECES: &[&str] = &[
    "",
    " ",
    "a",
    "Z9",
    ",",
    ";",
    "\t",
    "|",
    "\"",
    "\"\"",
    "'",
    "\n",
    "\r",
    "\r\n",
    "=",
    "+",
    "-",
    "@",
    "-3",
    "1.5e3",
    "ID",
    "الاسم",
    "علي",
    "\u{200F}",
    "(abc)",
    "😀",
    "𝄞",
    "e\u{301}",
    "=HYPERLINK(\"x\")",
    " lead",
    "trail ",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize
    }
}

fn rows(seed: u64) -> Vec<Vec<String>> {
    let mut r = Rng(seed);
    (0..60)
        .map(|_| {
            // At least one field: a row with no fields is an empty line, which parsers skip.
            (0..1 + r.next() % 5)
                .map(|_| {
                    (0..r.next() % 4)
                        .map(|_| PIECES[r.next() % PIECES.len()])
                        .collect::<String>()
                })
                .collect()
        })
        .collect()
}

fn decode(bytes: &[u8], enc: Encoding, bom: bool) -> String {
    match enc {
        Encoding::Utf8 => {
            let b = if bom {
                bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap()
            } else {
                bytes
            };
            String::from_utf8(b.to_vec()).unwrap()
        }
        _ => {
            let b = if bom {
                bytes.strip_prefix(&[0xFF, 0xFE][..]).unwrap()
            } else {
                bytes
            };
            let u: Vec<u16> = b
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&u).unwrap()
        }
    }
}

#[test]
fn round_trip() {
    for seed in 1..=20u64 {
        let data = rows(seed);
        for &delim in b",;\t|'" {
            for guard in [false, true] {
                if guard && delim == b'\'' {
                    continue;
                }
                for enc in [Encoding::Utf8, Encoding::Utf16Le] {
                    for (bom, le) in [(true, LineEnding::Crlf), (false, LineEnding::Lf)] {
                        let o = CsvOptions::default()
                            .delimiter(delim)
                            .guard_formulas(guard)
                            .encoding(enc)
                            .bom(bom)
                            .line_ending(le);
                        let mut w = CsvWriter::new(Vec::new(), o).unwrap();
                        for r in &data {
                            w.write_row(r).unwrap();
                        }
                        let text = decode(&w.finish().unwrap(), enc, bom);
                        let mut rd = csv::ReaderBuilder::new()
                            .delimiter(delim)
                            .has_headers(false)
                            .flexible(true)
                            .from_reader(text.as_bytes());
                        let back: Vec<Vec<String>> = rd
                            .records()
                            .map(|r| r.unwrap().iter().map(String::from).collect())
                            .collect();
                        assert_eq!(
                            back.len(),
                            data.len(),
                            "seed {seed} delim {delim} guard {guard}"
                        );
                        for (got, want) in back.iter().zip(&data) {
                            assert_eq!(got.len(), want.len());
                            for (g, w) in got.iter().zip(want) {
                                if guard && g != w {
                                    // Only the guard's prefix may differ, and only for formula starts.
                                    assert_eq!(g, &format!("'{w}"));
                                    assert!(
                                        w.starts_with(['=', '+', '-', '@', '\t', '\r']),
                                        "{w:?}"
                                    );
                                } else {
                                    assert_eq!(g, w, "seed {seed} delim {delim} guard {guard}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
