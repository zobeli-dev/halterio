#![no_main]
//! Any sequence of fragment plaintexts: the reassembler never panics and never
//! returns an envelope over its cap.

use halterio_remote::Reassembler;
use libfuzzer_sys::fuzz_target;

const CAP: usize = 4096;

fuzz_target!(|fragments: Vec<Vec<u8>>| {
    let mut joiner = Reassembler::new(CAP);
    for fragment in &fragments {
        match joiner.push(fragment) {
            Ok(Some(envelope)) => assert!(envelope.len() <= CAP),
            Ok(None) => {}
            Err(_) => return,
        }
    }
});
