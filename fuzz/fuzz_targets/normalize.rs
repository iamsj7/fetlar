//! Text normalization: every mode must handle any string without panicking.
#![no_main]

use fetlar::{normalize, Normalize};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|s: &str| {
    for n in [Normalize::None, Normalize::Llm, Normalize::Search] {
        let _ = normalize::apply(n, s);
    }
    let _ = normalize::text_llm(s);
    let _ = normalize::text_search(s);
});
