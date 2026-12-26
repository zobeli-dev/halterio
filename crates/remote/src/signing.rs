//! The device's Ed25519 signing key, kept next to its X25519 Noise key
//! (docs/design/one-connection-model.md §3). It proves the device's keys to
//! the account device directory now, and signs directory changes and
//! commands later (§5.2, §6).

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_proto::signed_rows::{
    RowKind, RowSeal, SIG_V2_PREFIX, body_hash, row_message, row_message_v2,
};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use zeroize::Zeroize as _;

/// Seed and public key length.
pub const SIGNING_KEY_LEN: usize = 32;
/// Signature length.
pub const SIGNATURE_LEN: usize = 64;

/// An Ed25519 keypair from a 32-byte seed. `Debug` never shows the seed.
pub struct SigningKey {
    seed: [u8; SIGNING_KEY_LEN],
    pair: Ed25519KeyPair,
}

/// `ring` keeps its own copy of the expanded key and doesn't wipe it.
impl Drop for SigningKey {
    fn drop(&mut self) {
        self.seed.zeroize();
    }
}

impl SigningKey {
    /// The keypair for `seed`. Any 32 bytes are a valid seed.
    pub fn from_seed(seed: [u8; SIGNING_KEY_LEN]) -> Self {
        let pair =
            Ed25519KeyPair::from_seed_unchecked(&seed).expect("any 32 bytes are an Ed25519 seed");
        Self { seed, pair }
    }

    pub fn generate() -> crate::Result<Self> {
        Ok(Self::from_seed(crate::identity::random_bytes()?))
    }

    pub fn public_key(&self) -> [u8; SIGNING_KEY_LEN] {
        self.pair
            .public_key()
            .as_ref()
            .try_into()
            .expect("an Ed25519 public key is 32 bytes")
    }

    pub(crate) fn seed(&self) -> &[u8; SIGNING_KEY_LEN] {
        &self.seed
    }

    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_LEN] {
        self.pair
            .sign(message)
            .as_ref()
            .try_into()
            .expect("an Ed25519 signature is 64 bytes")
    }
}

impl Clone for SigningKey {
    fn clone(&self) -> Self {
        Self::from_seed(self.seed)
    }
}

impl PartialEq for SigningKey {
    fn eq(&self, other: &Self) -> bool {
        self.seed == other.seed
    }
}

impl Eq for SigningKey {}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("public", &URL_SAFE_NO_PAD.encode(self.public_key()))
            .finish_non_exhaustive()
    }
}

/// Whether `signature` is `public`'s Ed25519 signature over `message`.
pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, public)
        .verify(message, signature)
        .is_ok()
}

/// The message a device's directory `proof` signs: a fixed domain and one
/// field per line, binding the account, the device id, its kind and both of
/// its keys (base64url). The edge checks it (`edge/src/account-devices.ts`
/// `proofMessage`), so the two must stay byte for byte the same.
pub fn directory_proof_message(
    user_id: &str,
    device_id: &str,
    kind: &str,
    public_key: &[u8],
    signing_key: &[u8],
) -> String {
    [
        "halterio-account-device-v1",
        user_id,
        device_id,
        kind,
        &URL_SAFE_NO_PAD.encode(public_key),
        &URL_SAFE_NO_PAD.encode(signing_key),
    ]
    .join("\n")
}

/// Seal a row this device writes (docs/design/one-connection-model.md §5.2):
/// `signer` is this device's id, `body` the row's body
/// ([`halterio_proto::signed_rows`]).
pub fn seal_row(
    key: &SigningKey,
    signer: &str,
    kind: RowKind,
    chat_id: &str,
    row_id: &str,
    body: &serde_json::Value,
) -> RowSeal {
    let message = row_message(kind, chat_id, row_id, &body_hash(body));
    RowSeal {
        signer: signer.to_string(),
        sig: URL_SAFE_NO_PAD.encode(key.sign(&message)),
    }
}

/// [`seal_row`] at version 2 (`halterio_proto::signed_rows` module docs):
/// `body` is the command's [`halterio_proto::signed_rows::command_body_v2`],
/// and `sig` carries the version prefix.
pub fn seal_row_v2(
    key: &SigningKey,
    signer: &str,
    kind: RowKind,
    chat_id: &str,
    row_id: &str,
    body: &serde_json::Value,
) -> RowSeal {
    let message = row_message_v2(kind, chat_id, row_id, &body_hash(body));
    RowSeal {
        signer: signer.to_string(),
        sig: format!("{SIG_V2_PREFIX}{}", URL_SAFE_NO_PAD.encode(key.sign(&message))),
    }
}

/// Whether `seal` is `public`'s signature over the row (`body_hash` of its
/// stored body, or of its version 2 body when the seal is version 2). A
/// signature that isn't base64url of 64 bytes is false.
pub fn verify_row(
    public: &[u8],
    seal: &RowSeal,
    kind: RowKind,
    chat_id: &str,
    row_id: &str,
    body_hash: &[u8; 32],
) -> bool {
    let (encoded, message) = match seal.sig.strip_prefix(SIG_V2_PREFIX) {
        Some(encoded) => (encoded, row_message_v2(kind, chat_id, row_id, body_hash)),
        None => (
            seal.sig.as_str(),
            row_message(kind, chat_id, row_id, body_hash),
        ),
    };
    let Ok(sig) = URL_SAFE_NO_PAD.decode(encoded.as_bytes()) else {
        return false;
    };
    sig.len() == SIGNATURE_LEN && verify(public, &message, &sig)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW_SEAL_VECTOR: &str =
        "C0ac_7Ug7CGjJDCyKAYxRLzGWuj2BhZySbfB8EyKVTRirEB_w1ub4194o-dXFTfjePpxMaBsbe_jxsOxZ8RBCg";

    #[test]
    fn signatures_verify_only_for_their_key_and_message() {
        let key = SigningKey::generate().unwrap();
        let other = SigningKey::generate().unwrap();
        let sig = key.sign(b"hello");
        assert!(verify(&key.public_key(), b"hello", &sig));
        assert!(!verify(&key.public_key(), b"hellO", &sig));
        assert!(!verify(&other.public_key(), b"hello", &sig));
        assert_eq!(SigningKey::from_seed(*key.seed()), key);
    }

    #[test]
    fn the_proof_message_is_the_edge_s() {
        // edge/src/account-devices.ts `proofMessage`, with the keys as
        // base64url: one field per line under a fixed domain.
        let message = directory_proof_message("user_1", "mac-1", "computer", &[0; 32], &[255; 32]);
        assert_eq!(
            message,
            "halterio-account-device-v1\nuser_1\nmac-1\ncomputer\n\
             AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n\
             __________________________________________8"
        );
    }

    /// The cross-language vector (`tests/vectors/directory-proof.json`):
    /// the web app and the edge check the same message, id and signature.
    #[test]
    fn directory_proof_vectors() {
        use crate::identity::{Identity, blake2s, fingerprint, hex};
        let seed = blake2s(&[b"halterio-test-vector\0", b"browser signing"]);
        let noise =
            Identity::from_private(blake2s(&[b"halterio-test-vector\0", b"browser static"]));
        let signing = SigningKey::from_seed(seed);
        let device_id = format!(
            "browser-{}",
            fingerprint(noise.public_key()).replace('-', "")
        );
        let message = directory_proof_message(
            "user_01JVECTOR",
            &device_id,
            "browser",
            noise.public_key(),
            &signing.public_key(),
        );
        let proof = signing.sign(message.as_bytes());
        assert!(verify(&signing.public_key(), message.as_bytes(), &proof));
        crate::noise::vectors::check_vector(
            "directory-proof.json",
            &serde_json::json!({
                "userId": "user_01JVECTOR",
                "deviceId": device_id,
                "kind": "browser",
                "noisePrivate": hex(&blake2s(&[b"halterio-test-vector\0", b"browser static"])),
                "publicKey": URL_SAFE_NO_PAD.encode(noise.public_key()),
                "signingSeed": hex(&seed),
                "signingKey": URL_SAFE_NO_PAD.encode(signing.public_key()),
                "message": message,
                "proof": URL_SAFE_NO_PAD.encode(proof),
            }),
        );
    }

    #[test]
    fn row_seals_verify_only_for_their_row() {
        let key = SigningKey::from_seed([3; 32]);
        let body = serde_json::json!({ "kind": "interrupt" });
        let seal = seal_row(&key, "mac-1", RowKind::Command, "chat-1", "c1", &body);
        assert_eq!(seal.signer, "mac-1");
        let hash = body_hash(&body);
        let public = key.public_key();
        assert!(verify_row(
            &public,
            &seal,
            RowKind::Command,
            "chat-1",
            "c1",
            &hash
        ));
        // Another chat, id, kind or body, or another key: no.
        assert!(!verify_row(
            &public,
            &seal,
            RowKind::Command,
            "chat-2",
            "c1",
            &hash
        ));
        assert!(!verify_row(
            &public,
            &seal,
            RowKind::Command,
            "chat-1",
            "c2",
            &hash
        ));
        assert!(!verify_row(
            &public,
            &seal,
            RowKind::Queued,
            "chat-1",
            "c1",
            &hash
        ));
        let other = body_hash(&serde_json::json!({ "kind": "steer", "prompt": "rm -rf ~" }));
        assert!(!verify_row(
            &public,
            &seal,
            RowKind::Command,
            "chat-1",
            "c1",
            &other
        ));
        let stranger = SigningKey::from_seed([4; 32]).public_key();
        assert!(!verify_row(
            &stranger,
            &seal,
            RowKind::Command,
            "chat-1",
            "c1",
            &hash
        ));
        let garbled = RowSeal {
            sig: "not base64!".into(),
            ..seal.clone()
        };
        assert!(!verify_row(
            &public,
            &garbled,
            RowKind::Command,
            "chat-1",
            "c1",
            &hash
        ));
    }

    /// The signature for a fixed seed and row, for other implementations
    /// (the web app's WebCrypto signer, P3). Ed25519 is deterministic.
    #[test]
    fn row_seal_vector() {
        let key = SigningKey::from_seed([1; 32]);
        let body = serde_json::json!({ "kind": "steer", "prompt": "hello", "messageId": "m1" });
        let seal = seal_row(&key, "phone-1", RowKind::Command, "chat-1", "cmd-1", &body);
        assert_eq!(seal.sig, ROW_SEAL_VECTOR);
    }

    /// RC-2: a version 2 seal verifies only as version 2, and a version 1
    /// signature can't be relabelled as one.
    #[test]
    fn version_two_seals_verify_only_as_version_two() {
        let key = SigningKey::from_seed([2; 32]);
        let public = key.public_key();
        let body = serde_json::json!({ "agent": null, "expiresAt": 9, "payload": {} });
        let hash = body_hash(&body);
        let v2 = seal_row_v2(&key, "d", RowKind::Command, "chat-1", "c1", &body);
        assert_eq!(v2.version(), 2);
        assert!(verify_row(&public, &v2, RowKind::Command, "chat-1", "c1", &hash));
        let stripped = RowSeal {
            sig: v2.sig.trim_start_matches(SIG_V2_PREFIX).to_string(),
            ..v2.clone()
        };
        assert!(!verify_row(&public, &stripped, RowKind::Command, "chat-1", "c1", &hash));
        let v1 = seal_row(&key, "d", RowKind::Command, "chat-1", "c1", &body);
        let relabelled = RowSeal {
            sig: format!("{SIG_V2_PREFIX}{}", v1.sig),
            ..v1.clone()
        };
        assert!(verify_row(&public, &v1, RowKind::Command, "chat-1", "c1", &hash));
        assert!(!verify_row(&public, &relabelled, RowKind::Command, "chat-1", "c1", &hash));
    }

    #[test]
    fn debug_never_prints_the_seed() {
        let key = SigningKey::from_seed([7; 32]);
        assert!(!format!("{key:?}").contains("0707"));
    }
}
