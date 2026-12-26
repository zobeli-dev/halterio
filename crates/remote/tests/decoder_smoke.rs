//! Stable-Rust stand-in for the fuzz targets in `fuzz/`: a fixed-seed stream
//! of random inputs through every decoder that reads peer bytes. None may
//! panic, and nothing forged may decrypt.

use halterio_remote::{Handshake, Identity, Offer, PairingCode, Prelude, Reassembler};

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let len = (self.next() as usize) % (max + 1);
        (0..len).map(|_| self.next() as u8).collect()
    }
}

#[test]
fn random_preludes_never_panic() {
    let mut rng = XorShift(0x9e37_79b9_7f4a_7c15);
    let seeds = [
        r#"{"v":1,"mode":"pair","via":"qr"}"#,
        r#"{"v":1,"mode":"resume"}"#,
    ];
    for i in 0..20_000 {
        let mut bytes = if i % 2 == 0 {
            seeds[i % 4 / 2].as_bytes().to_vec()
        } else {
            rng.bytes(160)
        };
        if !bytes.is_empty() {
            let at = rng.next() as usize % bytes.len();
            bytes[at] = rng.next() as u8;
        }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let _ = Prelude::decode(text);
        }
    }
}

#[test]
fn random_fragments_never_panic_or_exceed_the_cap() {
    let mut rng = XorShift(42);
    for _ in 0..2_000 {
        let mut joiner = Reassembler::new(1024);
        for _ in 0..16 {
            let mut fragment = rng.bytes(600);
            if let Some(header) = fragment.first_mut() {
                *header %= 3;
            }
            match joiner.push(&fragment) {
                Ok(Some(envelope)) => assert!(envelope.len() <= 1024),
                Ok(None) => {}
                Err(_) => break,
            }
        }
    }
}

#[test]
fn random_transport_messages_never_decrypt() {
    let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let prologue = Prelude::resume().encode();
    let mut client =
        Handshake::resume_client(&phone, prologue.as_bytes(), desktop.public_key()).unwrap();
    let mut host = Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap();
    host.read(&client.write(b"").unwrap()).unwrap();
    client.read(&host.write(b"").unwrap()).unwrap();
    let mut session = host.into_session().unwrap();
    let mut rng = XorShift(7);
    for _ in 0..5_000 {
        assert!(session.open(&rng.bytes(200)).is_err());
    }
}

#[test]
fn random_handshake_messages_never_panic() {
    let desktop = Identity::generate().unwrap();
    let prologue = Prelude::resume().encode();
    let mut rng = XorShift(99);
    for _ in 0..2_000 {
        let mut host = Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap();
        assert!(host.read(&rng.bytes(200)).is_err());
    }
}

#[test]
fn random_offers_and_codes_never_panic() {
    let seed = "halterio://pair?v=1&d=dev-1&n=Mac%20mini&k=AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM\
                &s=CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk&a=192.168.1.20:28655&e=1800000000";
    assert!(Offer::parse(seed).is_ok());
    let mut rng = XorShift(0x0ffe_4000);
    for i in 0..20_000 {
        let mut bytes = if i % 2 == 0 {
            seed.as_bytes().to_vec()
        } else {
            rng.bytes(300)
        };
        for _ in 0..1 + rng.next() % 3 {
            if !bytes.is_empty() {
                let at = rng.next() as usize % bytes.len();
                bytes[at] = rng.next() as u8;
            }
        }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Ok(offer) = Offer::parse(text) {
                assert_eq!(Offer::parse(&offer.to_uri()).unwrap(), offer);
            }
            if let Ok(code) = PairingCode::parse(text) {
                assert_eq!(PairingCode::parse(&code.to_string()).unwrap(), code);
            }
        }
    }
}

/// Like the `handshake` fuzz target: flip one byte of one real handshake
/// message, for each role, and the handshake must not finish on both ends.
#[test]
fn a_flipped_handshake_byte_never_completes() {
    use halterio_remote::{Via, pair_psk};
    let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let mut rng = XorShift(0x5eed);
    for round in 0..600u32 {
        let (mut client, mut host) = if round % 2 == 0 {
            let prologue = Prelude::pair(Via::Qr).encode();
            let psk = pair_psk(Via::Qr, &[9; 32]);
            (
                Handshake::pair_client(
                    &phone,
                    prologue.as_bytes(),
                    &psk,
                    Some(desktop.public_key()),
                )
                .unwrap(),
                Handshake::pair_host(&desktop, prologue.as_bytes(), &psk).unwrap(),
            )
        } else {
            let prologue = Prelude::resume().encode();
            (
                Handshake::resume_client(&phone, prologue.as_bytes(), desktop.public_key())
                    .unwrap(),
                Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap(),
            )
        };
        let messages = if round % 2 == 0 { 3 } else { 2 };
        let target = (rng.next() % messages) as usize;
        let mut completed = true;
        for step in 0..messages as usize {
            let (writer, reader) = if step % 2 == 0 {
                (&mut client, &mut host)
            } else {
                (&mut host, &mut client)
            };
            let mut message = writer.write(b"").unwrap();
            if step == target {
                let at = rng.next() as usize % message.len();
                message[at] ^= 1 << (rng.next() % 8);
            }
            if reader.read(&message).is_err() {
                completed = false;
                break;
            }
        }
        assert!(
            !(completed && client.is_finished() && host.is_finished()),
            "round {round}: a flipped byte in message {target} went unnoticed"
        );
    }
}

/// Like the `pairing` fuzz target: random JSON as a `PairRequest` and a
/// `PairResult` never panics.
#[test]
fn random_pairing_json_never_panics() {
    use halterio_remote::{PairRequest, PairResult};
    let seeds = [
        r#"{"name":"iPad","platform":"ipados","appVersion":"1.0","requestedScopes":["observe"]}"#,
        r#"{"status":"approved","deviceId":"h","hostName":"Mac","grantedScopes":["drive"]}"#,
    ];
    let mut rng = XorShift(0xc0de);
    for i in 0..20_000 {
        let mut bytes = seeds[i % 2].as_bytes().to_vec();
        for _ in 0..1 + rng.next() % 3 {
            let at = rng.next() as usize % bytes.len();
            bytes[at] = rng.next() as u8;
        }
        let _ = serde_json::from_slice::<PairRequest>(&bytes);
        let _ = serde_json::from_slice::<PairResult>(&bytes);
    }
}

/// The account relay's `dl` frames reach [`halterio_remote::RemoteHost::serve_frames`]
/// from anyone holding the account's token: random conns (a real prelude or
/// junk first, then junk, empty close frames, oversized frames) never panic,
/// never become a session, and give every relay slot back.
#[tokio::test(flavor = "multi_thread")]
async fn random_relayed_conns_never_panic_or_get_a_session() {
    use std::sync::Arc;
    use std::time::Duration;

    use halterio_remote::store::{NewDevice, PairedDevices};
    use halterio_remote::{Audit, HandshakeLimits, RemoteHost, Scopes};
    use halterio_rpc::{DlFrames, RpcError, RpcReply, RpcService};

    struct Refuse;
    #[async_trait::async_trait]
    impl RpcService for Refuse {
        async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            panic!("{method} reached the engine");
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let phone = Identity::generate().unwrap();
    let mut store = PairedDevices::load(dir.path()).unwrap();
    store
        .add(
            NewDevice {
                name: "Phone".into(),
                platform: "ios".into(),
                public_key: *phone.public_key(),
                scopes: Scopes::phone(),
            },
            1,
        )
        .unwrap();
    let host = RemoteHost::new(
        Identity::generate().unwrap(),
        store,
        Arc::new(Audit::in_memory()),
        "desktop-1".into(),
        "Desk".into(),
        Arc::new(Refuse),
        HandshakeLimits {
            handshake: Duration::from_millis(200),
            ..HandshakeLimits::default()
        },
    );
    let resume = Prelude::resume().encode();
    let replayed = Handshake::resume_client(&phone, resume.as_bytes(), host.public_key())
        .unwrap()
        .write(b"")
        .unwrap();
    let mut rng = XorShift(0xd1);
    for round in 0..400 {
        let (host_end, client) = DlFrames::pipe();
        let serving = tokio::spawn(host.clone().serve_frames(host_end));
        let first = match round % 4 {
            0 => resume.clone().into_bytes(),
            1 => br#"{"v":1,"mode":"pair","via":"qr"}"#.to_vec(),
            _ => rng.bytes(200),
        };
        let mut messages = vec![first];
        for _ in 0..(rng.next() % 4) {
            messages.push(match rng.next() % 6 {
                0 => Vec::new(),
                1 => vec![0; 70_000],
                2 => replayed.clone(),
                _ => rng.bytes(300),
            });
        }
        for message in messages {
            if client.outbound.send(message).await.is_err() {
                break;
            }
        }
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(2), serving)
            .await
            .expect("every relayed conn ends");
        assert_eq!(host.devices()[0].connections, 0);
    }
    assert_eq!(host.relay_slots().counts(), (0, 0, 0));
}
