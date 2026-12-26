#![no_main]
//! Handshake messages from an attacker, against each of the four roles: the
//! host pairing (XXpsk3) or resuming (IK), and the client pairing with a
//! pinned key or resuming. The other end is real; the fuzzer either replaces
//! its messages or XORs into them (so parsing gets past the length checks).
//! Nothing may panic, and a handshake with any changed byte must never
//! finish on both ends.

use std::sync::LazyLock;

use halterio_remote::{Handshake, Identity, Prelude, Via, pair_psk};
use libfuzzer_sys::fuzz_target;

static KEYS: LazyLock<(Identity, Identity)> = LazyLock::new(|| {
    (
        Identity::from_private([1; 32]),
        Identity::from_private([2; 32]),
    )
});

fn handshakes(role: u8) -> (Handshake, Handshake) {
    let (phone, desktop) = &*KEYS;
    if role & 2 == 0 {
        let via = if role & 4 == 0 { Via::Qr } else { Via::Code };
        let prologue = Prelude::pair(via).encode();
        let psk = pair_psk(via, &[9; 32]);
        let pin = (via == Via::Qr).then_some(desktop.public_key());
        (
            Handshake::pair_client(phone, prologue.as_bytes(), &psk, pin).unwrap(),
            Handshake::pair_host(desktop, prologue.as_bytes(), &psk).unwrap(),
        )
    } else {
        let prologue = Prelude::resume().encode();
        (
            Handshake::resume_client(phone, prologue.as_bytes(), desktop.public_key()).unwrap(),
            Handshake::resume_host(desktop, prologue.as_bytes()).unwrap(),
        )
    }
}

fuzz_target!(|input: (u8, Vec<Vec<u8>>)| {
    let (role, edits) = input;
    let (mut client, mut host) = handshakes(role);
    // Bit 0: the fuzzer plays the client (against the real host) or the host.
    let attacker_is_client = role & 1 == 0;
    // Bit 3: replace the attacker's messages instead of XORing into them.
    let replace = role & 8 != 0;
    let mut edits = edits.into_iter();
    let mut changed = false;
    let mut client_turn = true;
    while !(client.is_finished() && host.is_finished()) {
        let (writer, reader) = if client_turn {
            (&mut client, &mut host)
        } else {
            (&mut host, &mut client)
        };
        let Ok(mut message) = writer.write(b"") else {
            return;
        };
        if client_turn == attacker_is_client {
            let edit = edits.next().unwrap_or_default();
            if replace {
                changed |= edit != message;
                message = edit;
            } else {
                for (i, byte) in edit.iter().enumerate() {
                    if let Some(m) = message.get_mut(i) {
                        *m ^= byte;
                        changed |= *byte != 0;
                    } else {
                        message.push(*byte);
                        changed = true;
                    }
                }
            }
        }
        if reader.read(&message).is_err() {
            return;
        }
        client_turn = !client_turn;
    }
    assert!(!changed, "a handshake finished with a forged message");
});
