//! Shared helpers for the fuzz targets.

use std::io::{Cursor, Read, Write};
use std::sync::OnceLock;

use fetlar::{DiagramMode, Limits, MdTables, Normalize, Options, RenderOptions};
use zip::write::SimpleFileOptions;

/// Small limits, so the fuzzer spends its time in the parsers rather than on huge expansions.
pub fn options() -> Options {
    Options {
        limits: Limits {
            max_uncompressed_mb: 16,
            max_entries: 256,
            max_cells: 20_000,
            max_pages: 32,
            max_nesting: 16,
            max_formula_mb: 4,
        },
        images: true,
        max_images: 16,
        notes: true,
        // On, so the fuzzer also covers the slide-number and hidden-content paths.
        slide_numbers: true,
        hidden: true,
        // On, so the fuzzer also covers colours, comments and tracked changes (--marks).
        marks: true,
        // On, so the fuzzer also covers formulas (--formulas) and the widest diagram reading (--diagrams all).
        formulas: true,
        diagrams: DiagramMode::All,
        deadline: None,
        // One thread: crashes reproduce on the fuzzer's thread.
        parallel: false,
    }
}

/// Read the bytes and, on success, render every output format with every option.
pub fn read_and_render(data: Vec<u8>) {
    render_all(fetlar::read_bytes(data, &options()));
}

/// [`read_and_render`] for a text format the caller names, so the fuzzer does not depend on sniffing.
pub fn read_and_render_as(data: Vec<u8>, format: fetlar::InputFormat) {
    render_all(fetlar::read_bytes_as(data, format, &options()));
}

fn render_all(doc: fetlar::Result<fetlar::Document>) {
    let Ok(doc) = doc else {
        return;
    };
    for normalize in [Normalize::None, Normalize::Llm, Normalize::Search] {
        for md_tables in [MdTables::Auto, MdTables::Pipe, MdTables::Html] {
            let o = RenderOptions {
                normalize,
                md_tables,
                formulas: true,
            };
            let _ = doc.to_markdown(&o);
            if md_tables == MdTables::Auto {
                let _ = doc.to_text(&o);
            }
        }
    }
    let _ = doc.to_json(false);
    let _ = doc.to_json(true);
}

/// A zip with these entries, stored uncompressed (cheap to build on every run).
pub fn build_zip<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in entries {
            if z.start_file(name, o).is_err() || z.write_all(body).is_err() {
                return Vec::new();
            }
        }
        if z.finish().is_err() {
            return Vec::new();
        }
    }
    buf.into_inner()
}

/// One seed Office file, unpacked.
pub struct Seed {
    pub entries: Vec<(String, Vec<u8>)>,
}

const SEED_FILES: &[&[u8]] = &[
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-features.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-features-lo.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-form.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-form-lo.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-letter-ar.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/docx-letter-ar-lo.docx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/xlsx-features.xlsx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/xlsx-features-lo.xlsx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/pptx-features.pptx"),
    include_bytes!("../../crates/fetlar/tests/fixtures/pptx-features-lo.pptx"),
];

/// The committed test fixtures, unpacked once. Entry order is the order in the zip, which
/// `seed_corpus.py` relies on.
pub fn seeds() -> &'static [Seed] {
    static SEEDS: OnceLock<Vec<Seed>> = OnceLock::new();
    SEEDS.get_or_init(|| {
        SEED_FILES
            .iter()
            .map(|bytes| {
                let mut z = zip::ZipArchive::new(Cursor::new(*bytes)).expect("seed is a zip");
                let entries = (0..z.len())
                    .map(|i| {
                        let mut f = z.by_index(i).expect("seed entry");
                        let mut data = Vec::new();
                        f.read_to_end(&mut data).expect("seed entry data");
                        (f.name().expect("seed entry name").to_string(), data)
                    })
                    .collect();
                Seed { entries }
            })
            .collect()
    })
}
