//! Test vectors for other implementations of Direct Link's resume (the web
//! app's TypeScript Noise client, `apps/web/src/lib/protocol/noise.ts`):
//! a full `IK` handshake and transport transcript from fixed keys, written to
//! `crates/remote/tests/vectors/noise-ik.json`. The TypeScript tests replay
//! it: they must write the client's messages byte for byte and open the
//! host's.
//!
//! The file is checked in; this test fails when the transcript changes.
//! `HALTERIO_UPDATE_VECTORS=1 cargo test -p halterio-remote vectors` writes
//! it again.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use crate::frame::{MAX_FRAGMENT, Prelude};
use crate::identity::hex;

/// A small rekey threshold, so the transcript crosses it several times.
const VECTOR_REKEY_AFTER: u64 = 300;

fn key(label: &str) -> [u8; 32] {
    blake2s(&[b"halterio-test-vector\0", label.as_bytes()])
}

/// `len` bytes anyone can make again: byte `i` is `(i * 7 + seed) % 251`.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 7 + seed as usize) % 251) as u8)
        .collect()
}

pub(crate) fn vector_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors")
        .join(name)
}

/// Compare `value` with the checked-in vector, or write it with
/// `HALTERIO_UPDATE_VECTORS=1`.
pub(crate) fn check_vector(name: &str, value: &Value) {
    let path = vector_path(name);
    let text = serde_json::to_string_pretty(value).unwrap() + "\n";
    if std::env::var_os("HALTERIO_UPDATE_VECTORS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let saved = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing: run HALTERIO_UPDATE_VECTORS=1 cargo test -p halterio-remote vectors",
            path.display()
        )
    });
    assert!(
        saved == text,
        "{} changed: other implementations replay it. Update it with HALTERIO_UPDATE_VECTORS=1 only on purpose",
        path.display()
    );
}

fn initiator(
    client: &Identity,
    prologue: &[u8],
    host_key: &[u8; 32],
    ephemeral: &[u8; 32],
) -> Handshake {
    let state = builder(RESUME_PATTERN, client, prologue)
        .unwrap()
        .fixed_ephemeral_key_for_testing_only(ephemeral)
        .remote_public_key(host_key)
        .unwrap()
        .build_initiator()
        .unwrap();
    Handshake {
        state,
        pinned_remote: Some(*host_key),
    }
}

fn responder(host: &Identity, prologue: &[u8], ephemeral: &[u8; 32]) -> Handshake {
    let state = builder(RESUME_PATTERN, host, prologue)
        .unwrap()
        .fixed_ephemeral_key_for_testing_only(ephemeral)
        .build_responder()
        .unwrap();
    Handshake {
        state,
        pinned_remote: None,
    }
}

fn session(handshake: Handshake) -> Session {
    let remote = handshake.remote_static().unwrap();
    Session::new(
        handshake.state.into_transport_mode().unwrap(),
        remote,
        VECTOR_REKEY_AFTER,
    )
}

/// One envelope in the transcript: what it is, and the messages it seals to
/// (spelled out up to 4 KiB, as BLAKE2s digests past it: only the client's
/// multi-fragment envelope, which the other side seals and compares).
fn sealed(from: &str, envelope: &[u8], label: Value, messages: Vec<Vec<u8>>) -> Value {
    assert_eq!(
        messages.len(),
        envelope.len().div_ceil(MAX_FRAGMENT).max(1),
        "{label}"
    );
    let long = envelope.len() > 4096;
    let mut entry = json!({ "from": from, "envelope": label });
    if long {
        entry["messageLengths"] = messages.iter().map(|m| m.len()).collect::<Vec<_>>().into();
        entry["messageBlake2s"] = messages
            .iter()
            .map(|m| hex(&blake2s(&[m.as_slice()])))
            .collect::<Vec<_>>()
            .into();
    } else {
        entry["messages"] = messages.iter().map(|m| hex(m)).collect::<Vec<_>>().into();
    }
    entry
}

#[test]
fn web_client_ik_vectors() {
    let client_private = key("client static");
    let host_private = key("host static");
    let client_ephemeral = key("client ephemeral");
    let host_ephemeral = key("host ephemeral");
    let client = Identity::from_private(client_private);
    let host = Identity::from_private(host_private);
    let prologue = Prelude::resume().encode();

    let mut initiator = initiator(
        &client,
        prologue.as_bytes(),
        host.public_key(),
        &client_ephemeral,
    );
    let mut responder = responder(&host, prologue.as_bytes(), &host_ephemeral);
    let message_one = initiator.write(b"").unwrap();
    assert!(responder.read(&message_one).unwrap().is_empty());
    assert_eq!(responder.remote_static().unwrap(), *client.public_key());
    let message_two = responder.write(b"").unwrap();
    assert!(initiator.read(&message_two).unwrap().is_empty());
    assert!(initiator.is_finished() && responder.is_finished());
    let handshake_hash = hex(initiator.state.get_handshake_hash());
    assert_eq!(handshake_hash, hex(responder.state.get_handshake_hash()));
    let mut c = session(initiator);
    let mut h = session(responder);

    let echo = br#"{"remote":"echo"}"#.to_vec();
    let call = br#"{"id":1,"method":"ListHarnesses","params":{"readinessProbe":true}}"#.to_vec();
    let reply = br#"{"id":1,"ok":[{"id":"claude-code","name":"Claude Code"}]}"#.to_vec();
    let text = |bytes: &[u8]| json!({ "text": String::from_utf8(bytes.to_vec()).unwrap() });
    let big_client = pattern(MAX_FRAGMENT + 1000, 3);
    // Spelled out (the TypeScript side opens it): past the rekey threshold, one fragment.
    let big_host = pattern(2000, 11);
    // Client first: the host waits for its first transport message (R-09).
    let script: Vec<(&str, Vec<u8>, Value)> = vec![
        ("client", echo.clone(), text(&echo)),
        ("host", echo.clone(), text(&echo)),
        ("client", call.clone(), text(&call)),
        ("host", reply.clone(), text(&reply)),
        ("client", Vec::new(), json!({ "text": "" })),
        (
            "client",
            big_client.clone(),
            json!({ "pattern": { "len": big_client.len(), "seed": 3 } }),
        ),
        (
            "host",
            big_host.clone(),
            json!({ "pattern": { "len": big_host.len(), "seed": 11 } }),
        ),
        ("client", echo.clone(), text(&echo)),
        (
            "host",
            br#"{"remote":"revoked"}"#.to_vec(),
            json!({ "text": r#"{"remote":"revoked"}"# }),
        ),
    ];
    let mut transport = Vec::new();
    for (from, envelope, label) in script {
        let (sender, receiver) = if from == "client" {
            (&mut c, &mut h)
        } else {
            (&mut h, &mut c)
        };
        let messages = sender.seal(&envelope).unwrap();
        let mut opened = None;
        for message in &messages {
            assert!(opened.is_none());
            opened = receiver.open(message).unwrap();
        }
        assert_eq!(opened.as_deref(), Some(&envelope[..]), "{label}");
        transport.push(sealed(from, &envelope, label, messages));
    }

    let vector = json!({
        "pattern": RESUME_PATTERN,
        "prologue": prologue,
        "clientStaticPrivate": hex(&client_private),
        "clientStaticPublic": hex(client.public_key()),
        "hostStaticPrivate": hex(&host_private),
        "hostStaticPublic": hex(host.public_key()),
        "clientEphemeralPrivate": hex(&client_ephemeral),
        "hostEphemeralPrivate": hex(&host_ephemeral),
        "messageOne": hex(&message_one),
        "messageTwo": hex(&message_two),
        "handshakeHash": handshake_hash,
        "rekeyAfterBytes": VECTOR_REKEY_AFTER,
        "maxFragment": MAX_FRAGMENT,
        "patternRule": "byte i of a pattern envelope is (i * 7 + seed) % 251",
        "transport": transport,
    });
    check_vector("noise-ik.json", &vector);
}
