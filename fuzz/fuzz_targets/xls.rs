//! An OLE container with the fuzzer's bytes as its `Workbook` stream (and the raw bytes too), so the BIFF
//! reader is reached without the fuzzer first having to guess a valid container. Nothing may panic.
#![no_main]

use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(|data: &[u8]| {
    fetlar_fuzz::read_and_render(data.to_vec());
    let mut cf = match cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())) {
        Ok(cf) => cf,
        Err(_) => return,
    };
    match cf.create_stream("/Workbook") {
        Ok(mut s) => {
            if s.write_all(data).is_err() {
                return;
            }
        }
        Err(_) => return,
    }
    if cf.flush().is_err() {
        return;
    }
    fetlar_fuzz::read_and_render(cf.into_inner().into_inner());
});
