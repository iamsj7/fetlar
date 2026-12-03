//! Structure-aware: a committed fixture with one part replaced by fuzzer bytes, so the input always
//! gets past the zip layer and into the XML readers.
//!
//! Input: `[seed, entry, part bytes...]`. `seed` picks a fixture and `entry` one of its zip entries
//! (both modulo the count); the rest of the input becomes that entry's content.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [s, e, part @ ..] = data else {
        return;
    };
    let seeds = fetlar_fuzz::seeds();
    let seed = &seeds[*s as usize % seeds.len()];
    let pick = *e as usize % seed.entries.len();
    let zip = fetlar_fuzz::build_zip(seed.entries.iter().enumerate().map(|(i, (name, body))| {
        let body: &[u8] = if i == pick { part } else { body };
        (name.as_str(), body)
    }));
    fetlar_fuzz::read_and_render(zip);
});
