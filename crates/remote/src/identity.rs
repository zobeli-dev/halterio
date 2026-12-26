//! The device's long-term keys: the X25519 static key that paired devices
//! pin, and the Ed25519 signing key next to it ([`SigningKey`], for the
//! account device directory, docs/design/one-connection-model.md §3).
//!
//! Stored in `{data_dir}/remote/identity.key`, owner-only and replaced
//! atomically ([`halterio_rpc::ipc_auth::write_token`]): the X25519 private
//! key as 64 hex characters on the first line, the Ed25519 seed on the second.
//! A file from before the signing key has one line; loading it adds a fresh
//! signing key as the second line and keeps the first exactly as it was. v1
//! has no OS keychain backend (design §11, change 6). Public keys are derived
//! on load, so the file can't hold a mismatched pair.
//!
//! A file that exists but doesn't parse is an error, never a reason to mint a
//! new key: a new X25519 key silently orphans every paired device.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use snow::params::{DHChoice, HashChoice};
use snow::resolvers::{CryptoResolver, DefaultResolver};
use zeroize::Zeroize as _;

use crate::signing::SigningKey;
use crate::{RemoteError, Result};

/// X25519 key length, private and public.
pub const KEY_LEN: usize = 32;
/// File name inside `{data_dir}/remote/`.
pub const IDENTITY_FILE: &str = "identity.key";

/// `{data_dir}/remote/identity.key`.
pub fn identity_path(data_dir: &Path) -> PathBuf {
    data_dir.join("remote").join(IDENTITY_FILE)
}

/// A device's keys. `Debug` shows the fingerprint, never a private key.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    private: [u8; KEY_LEN],
    public: [u8; KEY_LEN],
    signing: SigningKey,
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.private.zeroize();
    }
}

impl Identity {
    /// Fresh keys from the OS CSPRNG.
    pub fn generate() -> Result<Self> {
        Ok(Self::from_parts(random_bytes()?, SigningKey::generate()?))
    }

    /// The keys for `private`. X25519 clamps any 32 bytes into a valid key.
    /// The signing key is derived from it, for callers that keep only the
    /// X25519 key (tests, fuzzing); a stored identity has its own
    /// ([`Self::from_parts`]).
    pub fn from_private(private: [u8; KEY_LEN]) -> Self {
        let seed = blake2s(&[b"halterio-signing-from-x25519-v1\0", &private]);
        Self::from_parts(private, SigningKey::from_seed(seed))
    }

    /// The X25519 key `private` with the signing key `signing`.
    pub fn from_parts(private: [u8; KEY_LEN], signing: SigningKey) -> Self {
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .expect("snow's default resolver has Curve25519");
        dh.set(&private);
        let mut public = [0u8; KEY_LEN];
        public.copy_from_slice(dh.pubkey());
        Self {
            private,
            public,
            signing,
        }
    }

    /// Load `{data_dir}/remote/identity.key`, creating it on first use and
    /// adding a signing key to a file from before it had one.
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        let path = identity_path(data_dir);
        match std::fs::read_to_string(&path) {
            Ok(text) => match Self::parse(&text, &path)? {
                Parsed::Both(identity) => Ok(identity),
                Parsed::NoSigningKey(private) => {
                    // Keep the X25519 line byte for byte and append the new
                    // seed, in one atomic replace.
                    let first = text.lines().next().unwrap_or_default().trim();
                    debug_assert_eq!(unhex::<KEY_LEN>(first), Some(private));
                    let signing = SigningKey::generate()?;
                    halterio_rpc::ipc_auth::write_token(
                        &path,
                        &format!("{first}\n{}", hex(signing.seed())),
                    )?;
                    // Re-read: a second start upgrading the same file at the
                    // same time agrees on whichever seed won the rename.
                    Self::reload(&path)
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let identity = Self::generate()?;
                halterio_rpc::ipc_auth::write_token(
                    &path,
                    &format!(
                        "{}\n{}",
                        hex(&identity.private),
                        hex(identity.signing.seed())
                    ),
                )?;
                // Re-read so two first starts racing on one data dir agree on
                // whichever key won the rename.
                Self::reload(&path)
            }
            Err(err) => Err(err.into()),
        }
    }

    fn reload(path: &Path) -> Result<Self> {
        match Self::parse(&std::fs::read_to_string(path)?, path)? {
            Parsed::Both(identity) => Ok(identity),
            Parsed::NoSigningKey(_) => Err(not_an_identity(path).into()),
        }
    }

    fn parse(text: &str, path: &Path) -> Result<Parsed> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let private = lines
            .next()
            .and_then(unhex::<KEY_LEN>)
            .ok_or_else(|| not_an_identity(path))?;
        let parsed = match lines.next() {
            None => Parsed::NoSigningKey(private),
            Some(line) => {
                let seed = unhex::<KEY_LEN>(line).ok_or_else(|| not_an_identity(path))?;
                Parsed::Both(Self::from_parts(private, SigningKey::from_seed(seed)))
            }
        };
        if lines.next().is_some() {
            return Err(not_an_identity(path).into());
        }
        Ok(parsed)
    }

    pub fn public_key(&self) -> &[u8; KEY_LEN] {
        &self.public
    }

    /// The Ed25519 key that signs for this device.
    pub fn signing(&self) -> &SigningKey {
        &self.signing
    }

    pub(crate) fn private_key(&self) -> &[u8; KEY_LEN] {
        &self.private
    }

    /// [`fingerprint`] of this device's public key.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.public)
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

enum Parsed {
    Both(Identity),
    /// A file from before the signing key: its X25519 key alone.
    NoSigningKey([u8; KEY_LEN]),
}

fn not_an_identity(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} is not a remote identity key", path.display()),
    )
}

/// A short, stable label for a public key, for people to compare across
/// screens: `1a2b-3c4d-5e6f-7a8b` (64 bits of a domain-separated BLAKE2s).
pub fn fingerprint(public: &[u8; KEY_LEN]) -> String {
    let digest = blake2s(&[b"halterio-fingerprint-v1\0", public]);
    hex(&digest[..8])
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).expect("hex is ascii"))
        .collect::<Vec<_>>()
        .join("-")
}

/// `N` bytes from the OS CSPRNG.
pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut rng = DefaultResolver
        .resolve_rng()
        .ok_or(RemoteError::Frame("no random source"))?;
    let mut bytes = [0u8; N];
    rng.try_fill_bytes(&mut bytes)?;
    Ok(bytes)
}

/// BLAKE2s-256 over the concatenation of `parts`.
pub(crate) fn blake2s(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = DefaultResolver
        .resolve_hash(&HashChoice::Blake2s)
        .expect("snow's default resolver has BLAKE2s");
    hash.reset();
    for part in parts {
        hash.input(part);
    }
    let mut out = [0u8; 32];
    hash.result(&mut out);
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_created_once_and_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let first = Identity::load_or_create(dir.path()).unwrap();
        let again = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(first, again);
        assert_eq!(
            first,
            Identity::from_parts(*first.private_key(), first.signing().clone())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_key_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        Identity::load_or_create(dir.path()).unwrap();
        let mode = std::fs::metadata(identity_path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_damaged_key_file_is_an_error_not_a_new_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = identity_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not hex").unwrap();
        assert!(Identity::load_or_create(dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not hex");
    }

    #[test]
    fn a_one_line_file_keeps_its_key_and_gains_a_signing_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = identity_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = Identity::generate().unwrap();
        let line = hex(old.private_key());
        std::fs::write(&path, format!("{line}\n")).unwrap();

        let upgraded = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(upgraded.public_key(), old.public_key());
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], line);
        assert_eq!(lines[1], hex(upgraded.signing().seed()));
        // Loading again changes nothing.
        let again = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(again, upgraded);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_new_file_has_both_keys() {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create(dir.path()).unwrap();
        let text = std::fs::read_to_string(identity_path(dir.path())).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert_ne!(identity.signing().public_key(), *identity.public_key());
    }

    #[test]
    fn a_damaged_signing_line_is_an_error_not_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = identity_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let line = hex(Identity::generate().unwrap().private_key());
        for text in [
            format!("{line}\nnot hex\n"),
            format!("{line}\n{line}\n{line}\n"),
        ] {
            std::fs::write(&path, &text).unwrap();
            assert!(Identity::load_or_create(dir.path()).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn debug_never_prints_the_private_key() {
        let identity = Identity::generate().unwrap();
        let debug = format!("{identity:?}");
        assert!(!debug.contains(&hex(identity.private_key())));
        assert!(debug.contains(&identity.fingerprint()));
    }

    #[test]
    fn fingerprints_are_four_groups_and_differ_per_key() {
        let a = Identity::generate().unwrap().fingerprint();
        let b = Identity::generate().unwrap().fingerprint();
        assert_eq!(a.len(), 19);
        assert_eq!(a.split('-').count(), 4);
        assert_ne!(a, b);
    }
}
