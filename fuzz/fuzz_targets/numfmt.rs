//! Excel number formats: any value with any format code must format without panicking.
#![no_main]

use arbitrary::Arbitrary;
use fetlar::numfmt;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Input<'a> {
    value: f64,
    date1904: bool,
    builtin: i64,
    code: &'a str,
}

fuzz_target!(|i: Input| {
    let _ = numfmt::general(i.value);
    let _ = numfmt::format_number(i.value, i.code, i.date1904);
    let _ = numfmt::Format::new(i.code).apply(i.value, i.date1904);
    if let Some(code) = numfmt::builtin(i.builtin) {
        let _ = numfmt::format_number(i.value, code, i.date1904);
    }
});
