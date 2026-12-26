#![no_main]
//! Any text as a scanned pairing link or a typed code: parsing never panics,
//! and whatever parses round-trips.

use halterio_remote::{Offer, PairingCode};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(offer) = Offer::parse(text) {
        assert_eq!(Offer::parse(&offer.to_uri()).unwrap(), offer);
    }
    if let Ok(code) = PairingCode::parse(text) {
        assert_eq!(PairingCode::parse(&code.to_string()).unwrap(), code);
    }
});
