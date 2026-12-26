//! Noise handshakes and the encrypted session (design §4.2–4.3).
//!
//! - Pair: `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s`, PSK from [`pair_psk`]. A
//!   client holding the QR pins the host key and aborts on a mismatch while
//!   reading message 2, before message 3 (the first one keyed by the PSK)
//!   gives a fake host anything to guess against.
//! - Resume: `Noise_IK_25519_ChaChaPoly_BLAKE2s`. The host learns the client's
//!   key from message 1 ([`Handshake::remote_static`]) and must check it
//!   against its paired devices before replying.
//!
//! Both ends pass the prelude's exact bytes as the prologue.

use crate::frame::{self, MAX_NOISE_MESSAGE, Reassembler, TAG_LEN, Via};
use crate::identity::{Identity, KEY_LEN, blake2s};
use crate::{RemoteError, Result};

pub const PAIR_PATTERN: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
pub const RESUME_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
/// Each direction rekeys after this much ciphertext (design §4.3).
pub const REKEY_AFTER_BYTES: u64 = 1 << 30;

/// The XXpsk3 PSK for a pairing secret: the 32-byte QR secret or the typed
/// code's 60 bits, domain-separated by `via` so one can't stand in for the other.
pub fn pair_psk(via: Via, secret: &[u8]) -> [u8; 32] {
    blake2s(&[
        b"halterio-pair-v1\0",
        via.as_str().as_bytes(),
        b"\0",
        secret,
    ])
}

/// One side of a handshake in progress.
pub struct Handshake {
    state: snow::HandshakeState,
    pinned_remote: Option<[u8; KEY_LEN]>,
}

impl Handshake {
    /// Client side of pairing. `host_key` is the offer's `k` (QR only).
    pub fn pair_client(
        identity: &Identity,
        prologue: &[u8],
        psk: &[u8; 32],
        host_key: Option<&[u8; KEY_LEN]>,
    ) -> Result<Self> {
        let state = builder(PAIR_PATTERN, identity, prologue)?
            .psk(3, psk)?
            .build_initiator()?;
        Ok(Self {
            state,
            pinned_remote: host_key.copied(),
        })
    }

    /// Host side of pairing.
    pub fn pair_host(identity: &Identity, prologue: &[u8], psk: &[u8; 32]) -> Result<Self> {
        let state = builder(PAIR_PATTERN, identity, prologue)?
            .psk(3, psk)?
            .build_responder()?;
        Ok(Self {
            state,
            pinned_remote: None,
        })
    }

    /// Client side of a reconnect to a host it paired with.
    pub fn resume_client(
        identity: &Identity,
        prologue: &[u8],
        host_key: &[u8; KEY_LEN],
    ) -> Result<Self> {
        let state = builder(RESUME_PATTERN, identity, prologue)?
            .remote_public_key(host_key)?
            .build_initiator()?;
        Ok(Self {
            state,
            pinned_remote: Some(*host_key),
        })
    }

    /// Host side of a reconnect.
    pub fn resume_host(identity: &Identity, prologue: &[u8]) -> Result<Self> {
        let state = builder(RESUME_PATTERN, identity, prologue)?.build_responder()?;
        Ok(Self {
            state,
            pinned_remote: None,
        })
    }

    /// The next handshake message, carrying `payload` (encrypted when the
    /// pattern allows it at this point).
    pub fn write(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        let mut message = vec![0u8; MAX_NOISE_MESSAGE];
        let len = self.state.write_message(payload, &mut message)?;
        message.truncate(len);
        Ok(message)
    }

    /// Read the peer's next handshake message; returns its payload.
    pub fn read(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        if message.len() > MAX_NOISE_MESSAGE {
            return Err(RemoteError::TooLarge {
                limit: MAX_NOISE_MESSAGE,
            });
        }
        let mut payload = vec![0u8; message.len()];
        let len = self.state.read_message(message, &mut payload)?;
        payload.truncate(len);
        if let (Some(pinned), Some(remote)) = (self.pinned_remote, self.remote_static())
            && pinned != remote
        {
            return Err(RemoteError::HostKeyMismatch);
        }
        Ok(payload)
    }

    /// The peer's static key, once the handshake has revealed it.
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.state
            .get_remote_static()
            .and_then(|key| key.try_into().ok())
    }

    pub fn is_my_turn(&self) -> bool {
        self.state.is_my_turn()
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// Switch to transport mode once the handshake is finished.
    pub fn into_session(self) -> Result<Session> {
        let remote_static = self
            .remote_static()
            .ok_or(RemoteError::Frame("no remote static key"))?;
        Ok(Session::new(
            self.state.into_transport_mode()?,
            remote_static,
            REKEY_AFTER_BYTES,
        ))
    }
}

fn builder<'a>(
    pattern: &str,
    identity: &'a Identity,
    prologue: &'a [u8],
) -> Result<snow::Builder<'a>> {
    let params = pattern.parse().expect("the patterns above are valid");
    Ok(snow::Builder::new(params)
        .local_private_key(identity.private_key())?
        .prologue(prologue)?)
}

/// An established Direct Link: seals envelopes into Noise messages and opens
/// them. Not `Clone`: nonces must never repeat.
pub struct Session {
    transport: snow::TransportState,
    remote_static: [u8; KEY_LEN],
    reassembler: Reassembler,
    sent: u64,
    received: u64,
    rekey_after: u64,
}

impl Session {
    fn new(
        transport: snow::TransportState,
        remote_static: [u8; KEY_LEN],
        rekey_after: u64,
    ) -> Self {
        Self {
            transport,
            remote_static,
            reassembler: Reassembler::default(),
            sent: 0,
            received: 0,
            rekey_after,
        }
    }

    /// The authenticated peer key.
    pub fn remote_static(&self) -> &[u8; KEY_LEN] {
        &self.remote_static
    }

    /// Encrypt one RPC envelope into one or more binary messages, in order.
    pub fn seal(&mut self, envelope: &[u8]) -> Result<Vec<Vec<u8>>> {
        frame::fragments(envelope)
            .map(|fragment| {
                let mut message = vec![0u8; fragment.len() + TAG_LEN];
                let len = self.transport.write_message(&fragment, &mut message)?;
                message.truncate(len);
                self.sent += len as u64;
                if self.sent >= self.rekey_after {
                    self.transport.rekey_outgoing();
                    self.sent = 0;
                }
                Ok(message)
            })
            .collect()
    }

    /// Decrypt one binary message; returns the envelope it completes, if any.
    pub fn open(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>> {
        if message.len() > MAX_NOISE_MESSAGE {
            return Err(RemoteError::TooLarge {
                limit: MAX_NOISE_MESSAGE,
            });
        }
        if message.len() <= TAG_LEN {
            return Err(RemoteError::Frame("message shorter than its tag"));
        }
        let mut fragment = vec![0u8; message.len() - TAG_LEN];
        let len = self.transport.read_message(message, &mut fragment)?;
        fragment.truncate(len);
        // Count only what decrypted, so both ends rekey after the same message.
        self.received += message.len() as u64;
        if self.received >= self.rekey_after {
            self.transport.rekey_incoming();
            self.received = 0;
        }
        self.reassembler.push(&fragment)
    }
}

#[cfg(test)]
#[path = "noise_vectors.rs"]
pub(crate) mod vectors;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::frame::{MAX_FRAGMENT, Prelude};

    /// Run a handshake to completion, `client` first.
    pub(crate) fn complete(
        mut client: Handshake,
        mut host: Handshake,
    ) -> Result<(Session, Session)> {
        let (mut writer, mut reader) = (&mut client, &mut host);
        while !(writer.is_finished() && reader.is_finished()) {
            let message = writer.write(b"")?;
            reader.read(&message)?;
            std::mem::swap(&mut writer, &mut reader);
        }
        Ok((client.into_session()?, host.into_session()?))
    }

    pub(crate) fn resumed_pair() -> (Session, Session, Identity, Identity) {
        let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let prologue = Prelude::resume().encode();
        let client =
            Handshake::resume_client(&phone, prologue.as_bytes(), desktop.public_key()).unwrap();
        let host = Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap();
        let (a, b) = complete(client, host).unwrap();
        (a, b, phone, desktop)
    }

    fn pairing(
        via: Via,
        client_secret: &[u8],
        host_secret: &[u8],
        pin: Option<[u8; 32]>,
    ) -> Result<(Session, Session)> {
        let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let prologue = Prelude::pair(via).encode();
        let pin = pin.unwrap_or(*desktop.public_key());
        let pinned = (via == Via::Qr).then_some(&pin);
        let client = Handshake::pair_client(
            &phone,
            prologue.as_bytes(),
            &pair_psk(via, client_secret),
            pinned,
        )?;
        let host =
            Handshake::pair_host(&desktop, prologue.as_bytes(), &pair_psk(via, host_secret))?;
        let (a, b) = complete(client, host)?;
        assert_eq!(a.remote_static(), desktop.public_key());
        assert_eq!(b.remote_static(), phone.public_key());
        Ok((a, b))
    }

    #[test]
    fn pairing_by_qr_and_by_code_both_authenticate() {
        pairing(Via::Qr, &[7; 32], &[7; 32], None).unwrap();
        pairing(
            Via::Code,
            &[1, 2, 3, 4, 5, 6, 7, 8],
            &[1, 2, 3, 4, 5, 6, 7, 8],
            None,
        )
        .unwrap();
    }

    #[test]
    fn a_wrong_secret_fails_the_handshake() {
        assert!(matches!(
            pairing(Via::Qr, &[7; 32], &[8; 32], None),
            Err(RemoteError::Noise(_))
        ));
    }

    #[test]
    fn a_host_that_is_not_the_offer_is_refused_before_message_three() {
        let (phone, impostor) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let offered = Identity::generate().unwrap();
        let prologue = Prelude::pair(Via::Qr).encode();
        let psk = pair_psk(Via::Qr, &[7; 32]);
        let mut client = Handshake::pair_client(
            &phone,
            prologue.as_bytes(),
            &psk,
            Some(offered.public_key()),
        )
        .unwrap();
        let mut host = Handshake::pair_host(&impostor, prologue.as_bytes(), &psk).unwrap();
        host.read(&client.write(b"").unwrap()).unwrap();
        let message_two = host.write(b"").unwrap();
        assert!(matches!(
            client.read(&message_two),
            Err(RemoteError::HostKeyMismatch)
        ));
    }

    #[test]
    fn the_same_secret_by_qr_and_by_code_gives_different_psks() {
        assert_ne!(pair_psk(Via::Qr, &[1; 8]), pair_psk(Via::Code, &[1; 8]));
    }

    #[test]
    fn a_tampered_prelude_fails_the_handshake() {
        let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let psk = pair_psk(Via::Qr, &[7; 32]);
        let client = Handshake::pair_client(
            &phone,
            Prelude::pair(Via::Qr).encode().as_bytes(),
            &psk,
            Some(desktop.public_key()),
        )
        .unwrap();
        let host =
            Handshake::pair_host(&desktop, Prelude::pair(Via::Code).encode().as_bytes(), &psk)
                .unwrap();
        assert!(complete(client, host).is_err());
    }

    #[test]
    fn the_resume_host_learns_the_client_key_from_message_one() {
        let (phone, desktop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let prologue = Prelude::resume().encode();
        let mut client =
            Handshake::resume_client(&phone, prologue.as_bytes(), desktop.public_key()).unwrap();
        let mut host = Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap();
        assert_eq!(host.remote_static(), None);
        host.read(&client.write(b"").unwrap()).unwrap();
        assert_eq!(host.remote_static(), Some(*phone.public_key()));
    }

    #[test]
    fn resuming_to_the_wrong_host_fails() {
        let (phone, desktop, other) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let prologue = Prelude::resume().encode();
        let client =
            Handshake::resume_client(&phone, prologue.as_bytes(), other.public_key()).unwrap();
        let host = Handshake::resume_host(&desktop, prologue.as_bytes()).unwrap();
        assert!(complete(client, host).is_err());
    }

    #[test]
    fn envelopes_cross_in_both_directions_and_large_ones_fragment() {
        let (mut phone, mut desktop, ..) = resumed_pair();
        let big: Vec<u8> = (0..3 * MAX_FRAGMENT + 11)
            .map(|i| (i % 251) as u8)
            .collect();
        for envelope in [
            b"{\"id\":1,\"method\":\"ListHarnesses\"}".to_vec(),
            Vec::new(),
            big,
        ] {
            let messages = phone.seal(&envelope).unwrap();
            assert!(messages.iter().all(|m| m.len() <= MAX_NOISE_MESSAGE));
            let (last, rest) = messages.split_last().unwrap();
            for message in rest {
                assert_eq!(desktop.open(message).unwrap(), None);
            }
            assert_eq!(desktop.open(last).unwrap(), Some(envelope.clone()));
            let reply = desktop.seal(&envelope).unwrap();
            let opened: Vec<_> = reply
                .iter()
                .filter_map(|m| phone.open(m).unwrap())
                .collect();
            assert_eq!(opened, vec![envelope]);
        }
    }

    #[test]
    fn tampered_replayed_and_reordered_messages_are_refused() {
        let (mut phone, mut desktop, ..) = resumed_pair();
        let mut tampered = phone.seal(b"hello").unwrap().remove(0);
        tampered[3] ^= 1;
        assert!(desktop.open(&tampered).is_err(), "tampered");

        let (mut phone, mut desktop, ..) = resumed_pair();
        let _first = phone.seal(b"one").unwrap().remove(0);
        let second = phone.seal(b"two").unwrap().remove(0);
        assert!(desktop.open(&second).is_err(), "reordered");

        let (mut phone, mut desktop, ..) = resumed_pair();
        let first = phone.seal(b"one").unwrap().remove(0);
        assert_eq!(desktop.open(&first).unwrap(), Some(b"one".to_vec()));
        assert!(desktop.open(&first).is_err(), "replayed");
    }

    #[test]
    fn both_ends_rekey_after_the_same_message() {
        let (mut phone, mut desktop, ..) = resumed_pair();
        phone.rekey_after = 100;
        desktop.rekey_after = 100;
        for round in 0..50u8 {
            let envelope = vec![round; 40];
            let messages = phone.seal(&envelope).unwrap();
            let opened: Vec<_> = messages
                .iter()
                .filter_map(|m| desktop.open(m).unwrap())
                .collect();
            assert_eq!(opened, vec![envelope], "round {round}");
        }
    }

    #[test]
    fn a_rekey_on_one_side_only_breaks_the_session() {
        let (mut phone, mut desktop, ..) = resumed_pair();
        phone.rekey_after = 1;
        desktop.open(&phone.seal(b"a").unwrap()[0]).unwrap();
        assert!(desktop.open(&phone.seal(b"b").unwrap()[0]).is_err());
    }
}
