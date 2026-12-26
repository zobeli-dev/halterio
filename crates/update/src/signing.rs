//! Release manifest signatures (SC-1).
//!
//! `scripts/publish-release.sh` signs `manifest.json` (and the per-version
//! `manifest-<v>.json`) with the offline release key and uploads the detached
//! signature beside it as `manifest.json.sig`: one base64 Ed25519 signature
//! per line, over the manifest's exact bytes. Several lines let a release be
//! signed by an old and a new key while a key rotates. A manifest is trusted
//! only when one line verifies with one of [`PINNED_RELEASE_KEYS`]; only then
//! are its sha256 values worth checking downloads against.
//!
//! The same keys are pinned in the shell installers (`edge/src/install.sh`,
//! `edge/src/release-keys.ts`); an edge test checks the lists agree.

use anyhow::{Context as _, bail};
use base64::Engine as _;
use ring::signature::{ED25519, UnparsedPublicKey};

/// Raw 32-byte Ed25519 public keys, base64. The private half of the first
/// lives only in the release Mac's login Keychain (service
/// `halterio-release-signing`). The second is a backup kept offline: if the
/// first is lost, releases signed by it still reach every install that pins
/// both (review F1-7). To rotate: add the new key here, ship a release signed
/// by both, then drop the old one a release later.
pub const PINNED_RELEASE_KEYS: &[&str] = &[
    "Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw=",
    "YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI=",
];

/// Extra trusted keys for development builds only (comma- or
/// whitespace-separated base64), for a local feed signed with a throwaway
/// key. Release builds ignore it.
pub const DEV_KEYS_ENV: &str = "HALTERIO_RELEASE_PUBLIC_KEYS";

/// Signatures are tiny: a handful of base64 lines.
pub(crate) const SIGNATURE_MAX_BYTES: usize = 4096;

fn decode_key(text: &str) -> anyhow::Result<[u8; 32]> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .context("release key is not base64")?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("release key is not 32 bytes"))
}

/// The keys this build trusts.
pub(crate) fn trusted_keys() -> Vec<[u8; 32]> {
    let mut keys: Vec<[u8; 32]> = PINNED_RELEASE_KEYS
        .iter()
        .map(|key| decode_key(key).expect("pinned release keys are valid"))
        .collect();
    if cfg!(debug_assertions)
        && let Ok(extra) = std::env::var(DEV_KEYS_ENV)
    {
        for key in extra
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|key| !key.is_empty())
        {
            match decode_key(key) {
                Ok(key) => keys.push(key),
                Err(err) => tracing::warn!(error = %err, "ignoring a bad {DEV_KEYS_ENV} entry"),
            }
        }
    }
    #[cfg(test)]
    keys.push(tests::test_public_key());
    keys
}

/// Check `signature` (the `.sig` file's bytes) over `manifest` against `keys`.
pub(crate) fn verify_with(
    manifest: &[u8],
    signature: &[u8],
    keys: &[[u8; 32]],
) -> anyhow::Result<()> {
    let text = std::str::from_utf8(signature).context("release signature is not text")?;
    let mut lines = 0;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        lines += 1;
        let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(line) else {
            continue;
        };
        if sig.len() != 64 {
            continue;
        }
        if keys.iter().any(|key| {
            UnparsedPublicKey::new(&ED25519, key)
                .verify(manifest, &sig)
                .is_ok()
        }) {
            return Ok(());
        }
    }
    if lines == 0 {
        bail!("the release signature is empty");
    }
    bail!("the release manifest’s signature doesn’t match Halterio’s release key")
}

/// [`verify_with`] against the keys this build trusts.
pub(crate) fn verify(manifest: &[u8], signature: &[u8]) -> anyhow::Result<()> {
    verify_with(manifest, signature, &trusted_keys())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    /// A throwaway key for tests; never a release key.
    pub(crate) fn test_key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }

    pub(crate) fn test_public_key() -> [u8; 32] {
        test_key().public_key().as_ref().try_into().unwrap()
    }

    /// The `.sig` file a release signed with the test key would carry.
    pub(crate) fn sign(manifest: &[u8]) -> Vec<u8> {
        let sig = test_key().sign(manifest);
        format!(
            "{}\n",
            base64::engine::general_purpose::STANDARD.encode(sig.as_ref())
        )
        .into_bytes()
    }

    #[test]
    fn the_pinned_keys_decode() {
        for key in PINNED_RELEASE_KEYS {
            decode_key(key).unwrap();
        }
        assert!(!PINNED_RELEASE_KEYS.is_empty());
    }

    /// F1-7: the release key and an offline backup are both pinned, so
    /// losing one Keychain doesn't strand every install.
    #[test]
    fn a_backup_key_is_pinned_beside_the_release_key() {
        let keys: Vec<[u8; 32]> = PINNED_RELEASE_KEYS
            .iter()
            .map(|key| decode_key(key).unwrap())
            .collect();
        assert!(keys.len() >= 2, "a backup key is pinned");
        assert_ne!(keys[0], keys[1]);
        assert!(PINNED_RELEASE_KEYS.contains(&"Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw="));
        assert!(PINNED_RELEASE_KEYS.contains(&"YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI="));
    }

    #[test]
    fn a_signature_verifies_only_over_the_signed_bytes_and_key() {
        let manifest = br#"{"version":"1.2.3","files":{}}"#;
        let sig = sign(manifest);
        verify_with(manifest, &sig, &[test_public_key()]).unwrap();
        verify(manifest, &sig).unwrap();

        // One changed byte.
        let tampered = br#"{"version":"1.2.4","files":{}}"#;
        assert!(verify_with(tampered, &sig, &[test_public_key()]).is_err());

        // The production key alone doesn't accept the test signature.
        let pinned: Vec<[u8; 32]> = PINNED_RELEASE_KEYS
            .iter()
            .map(|k| decode_key(k).unwrap())
            .collect();
        let error = verify_with(manifest, &sig, &pinned).unwrap_err();
        assert!(error.to_string().contains("doesn’t match"), "{error}");
    }

    #[test]
    fn any_line_may_carry_the_signature_for_key_rotation() {
        let manifest = b"{}";
        let other = Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
        let other_line =
            base64::engine::general_purpose::STANDARD.encode(other.sign(manifest).as_ref());
        let mut file = format!("{other_line}\nnot base64!\n").into_bytes();
        file.extend(sign(manifest));
        verify_with(manifest, &file, &[test_public_key()]).unwrap();
        // Only the other key's line: refused.
        assert!(verify_with(manifest, other_line.as_bytes(), &[test_public_key()]).is_err());
    }

    #[test]
    fn empty_or_garbage_signatures_are_refused() {
        let keys = [test_public_key()];
        assert!(
            verify_with(b"{}", b"", &keys)
                .unwrap_err()
                .to_string()
                .contains("empty")
        );
        assert!(verify_with(b"{}", b"\n \n", &keys).is_err());
        assert!(verify_with(b"{}", b"AAAA", &keys).is_err());
        assert!(verify_with(b"{}", &[0xff, 0xfe], &keys).is_err());
    }

    /// A signature made the way publish-release.sh makes it (OpenSSL
    /// `pkeyutl -sign -rawin`, base64) verifies here. Skips without OpenSSL 3.
    #[test]
    fn openssl_signatures_verify() {
        let dir = tempfile::tempdir().unwrap();
        let openssl = [
            "/opt/homebrew/bin/openssl",
            "/usr/local/bin/openssl",
            "openssl",
        ]
        .into_iter()
        .find(|bin| {
            std::process::Command::new(bin)
                .args(["genpkey", "-algorithm", "ed25519", "-out"])
                .arg(dir.path().join("key.pem"))
                .output()
                .is_ok_and(|out| out.status.success())
        });
        let Some(openssl) = openssl else {
            eprintln!("skipping: no OpenSSL with Ed25519");
            return;
        };
        let manifest = dir.path().join("manifest.json");
        std::fs::write(&manifest, br#"{"version":"1.0.0","files":{}}"#).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new(openssl)
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        };
        run(&[
            "pkeyutl",
            "-sign",
            "-inkey",
            "key.pem",
            "-rawin",
            "-in",
            "manifest.json",
            "-out",
            "sig.bin",
        ]);
        let sig = run(&["base64", "-A", "-in", "sig.bin"]);
        let der = run(&["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"]);
        // SPKI DER for Ed25519: a 12-byte prefix, then the raw key.
        let key: [u8; 32] = der[der.len() - 32..].try_into().unwrap();
        verify_with(&std::fs::read(&manifest).unwrap(), &sig, &[key]).unwrap();
    }
}
