#![no_main]

use dekker_dir::fmt::format_source;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let source = String::from_utf8_lossy(data);
    if let Ok(formatted) = format_source(&source) {
        assert_eq!(
            format_source(&formatted).expect("formatted source must remain valid"),
            formatted
        );
    }
});
