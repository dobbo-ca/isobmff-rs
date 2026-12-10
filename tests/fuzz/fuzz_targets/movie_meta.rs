#![no_main]
use libfuzzer_sys::fuzz_target;

#[path = "../common.rs"]
mod common;

// data = the payload of a `meta` box (its first word included), scanned as a child of a `trak`.
fuzz_target!(|data: &[u8]| {
    let _ = isobmff::__fuzz::meta(data, &common::small_limits());
});
