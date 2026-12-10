#![no_main]
use libfuzzer_sys::fuzz_target;

#[path = "../common.rs"]
mod common;

// data = the payload of a visual sample entry (the 78 fixed bytes, then the children), through
// parse_entry with small limits; the children counted by type equal the children walked.
fuzz_target!(|data: &[u8]| {
    if let Ok((counted, walked)) = isobmff::__fuzz::entry(data, &common::small_limits()) {
        assert_eq!(
            counted, walked,
            "ChildCounts do not sum to the children walked"
        );
    }
});
