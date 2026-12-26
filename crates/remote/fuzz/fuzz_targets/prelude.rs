#![no_main]
//! Any bytes as the opening text message: decode never panics, and whatever
//! decodes re-encodes to a prelude that decodes to the same value.

use halterio_remote::Prelude;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(prelude) = Prelude::decode(text) {
        assert_eq!(Prelude::decode(&prelude.encode()).unwrap(), prelude);
    }
});
