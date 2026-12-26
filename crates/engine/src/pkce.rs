//! PKCE (RFC 7636, S256) for the sign-ins that end in this app.
//!
//! The browser gets the challenge, the verifier stays here until the code is
//! exchanged. A code another program caught on its way back (a loopback port,
//! a pasted code, a browser's history) is worth nothing without it.

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// 32 random bytes from two v4 uuids (the OS random source), as 43 URL-safe
/// characters: a verifier, or a `state`.
pub(crate) fn random() -> String {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    b64(&bytes)
}

/// The `code_challenge` (S256) that goes with `verifier`.
pub(crate) fn challenge(verifier: &str) -> String {
    b64(&Sha256::digest(verifier.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_rfc_7636s() {
        // RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_verifier_is_long_enough_and_never_the_same() {
        let (a, b) = (random(), random());
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
    }
}
