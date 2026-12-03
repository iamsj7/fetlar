//! In-process timing: read + render markdown for every file given, best of N runs per file.
//!     cargo run --release --example bench -- [-n 5] FILE_OR_DIR...
// Test and example code: panicking on a bad fixture is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
use std::time::Instant;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut runs = 5;
    if args.first().map(String::as_str) == Some("-n") {
        runs = args[1].parse().unwrap();
        args.drain(..2);
    }
    let mut files = Vec::new();
    for a in args {
        let p = std::path::PathBuf::from(&a);
        if p.is_dir() {
            let mut v: Vec<_> = std::fs::read_dir(&p)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect();
            v.sort();
            files.extend(v);
        } else {
            files.push(p);
        }
    }
    let opts = fetlar::Options::default();
    let ro = fetlar::RenderOptions::default();
    let mut total = 0.0;
    let mut rows = Vec::new();
    for f in &files {
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ![
            "docx", "docm", "dotx", "xlsx", "xlsm", "xltx", "pptx", "pptm", "potx", "ppsx",
        ]
        .contains(&ext.as_str())
        {
            continue;
        }
        let data = std::fs::read(f).unwrap();
        let mut best = f64::MAX;
        for _ in 0..runs {
            let t0 = Instant::now();
            if let Ok(doc) = fetlar::read_bytes(data.clone(), &opts) {
                std::hint::black_box(doc.to_markdown(&ro));
            }
            best = best.min(t0.elapsed().as_secs_f64());
        }
        total += best;
        rows.push((best, f.file_name().unwrap().to_string_lossy().to_string()));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (t, n) in rows.iter().take(8) {
        println!("{:9.2} ms  {n}", t * 1000.0);
    }
    println!(
        "{} files, total {:.0} ms, mean {:.2} ms, median {:.2} ms",
        rows.len(),
        total * 1000.0,
        total * 1000.0 / rows.len() as f64,
        rows[rows.len() / 2].0 * 1000.0
    );
}
