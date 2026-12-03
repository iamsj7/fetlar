//! The HTML reader (tag soup, any encoding, deep nesting). Nothing may panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fetlar_fuzz::read_and_render_as(data.to_vec(), fetlar::InputFormat::Html);
});
