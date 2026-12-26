#![no_main]
//! Any bytes as a transport message on an established session: open never
//! panics, and nothing forged decrypts.

use std::sync::LazyLock;

use halterio_remote::{Handshake, Identity, Prelude};
use libfuzzer_sys::fuzz_target;

static KEYS: LazyLock<(Identity, Identity)> =
    LazyLock::new(|| (Identity::from_private([1; 32]), Identity::from_private([2; 32])));

fuzz_target!(|data: &[u8]| {
    let (phone, desktop) = &*KEYS;
    let prologue = Prelude::resume().encode();
    let mut client = Handshake::resume_client(phone, prologue.as_bytes(), desktop.public_key()).unwrap();
    let mut host = Handshake::resume_host(desktop, prologue.as_bytes()).unwrap();
    host.read(&client.write(b"").unwrap()).unwrap();
    client.read(&host.write(b"").unwrap()).unwrap();
    let mut session = host.into_session().unwrap();
    assert!(session.open(data).is_err(), "a forged message decrypted");
});
