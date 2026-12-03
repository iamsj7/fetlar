//! Raw bytes into `read_bytes`; on success every output format is rendered. Nothing may panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fetlar_fuzz::read_and_render(data.to_vec());
});
