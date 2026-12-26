//! Signed rows on this host (docs/design/one-connection-model.md §5.2, P4).
//!
//! A command row (a prompt, a steer, a Stop, an answer to a question or an
//! approval) or a queued message in a synced chat doc makes the chat's host
//! act. Whoever can write the doc can write one: any token holder, and the
//! edge. So every such row carries a [`RowSeal`], the issuing device's
//! Ed25519 signature ([`halterio_proto::signed_rows`]), and the host checks
//! it before acting ([`RowGate::check`]):
//!
//! 1. The signer is this computer (its own key), or a device of the account
//!    directory, not revoked there or in the paired-device store, whose
//!    signature verifies with the directory's signing key.
//! 2. The signer holds `drive` on this host (its scopes in the paired-device
//!    store), and `workspace` when the row attaches files from this computer
//!    rather than uploads.
//! 3. The id is new: the processed-command ledger runs each command id once
//!    (`DocHost::drain_commands`), and the id and chat are in the signature.
//!
//! **Who signs what.** The engine that writes a row seals it
//! ([`RowGate::seal_for_caller`]): its own UI, its agents and its own
//! automations, and devices on Direct Link (the session is authenticated and
//! their scopes were checked here, so this computer vouches for them; a
//! QR-paired phone has no signing key of its own, and doesn't need one). A
//! caller through the plaintext account relay can't be told from any other
//! token holder, so its row is written unsigned, unless it sealed the row
//! itself: phones sign `QueueCommand` with their directory key
//! (`halterio_mobile_link::seal_queue_command`), and computers forwarding a
//! command sign theirs.
//!
//! **Older apps.** Rows without a seal, or sealed by a device this computer
//! can't look up (a directory that hasn't caught up yet, a Cloud computer
//! that doesn't mirror it), run only while "Allow older Halterio apps" is on
//! (Settings → Remote access, off unless turned on, design §8 P6). So does a
//! command with a version 1 seal, which leaves the row's expiry and Mesh
//! agent open to change (RC-2): apps since 0.11 seal version 2. A seal is
//! always checked: a bad signature, a revoked signer or one without `drive`
//! is refused with the switch on too.
//!
//! A refused row is never run. Its command is rejected with the reason, the
//! chat shows it, and the remote-access audit log records it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_doc::SealedBody;
use halterio_proto::signed_rows::{RowKind, RowSeal};
use halterio_remote::audit::{AuditEntry, Event};
use halterio_remote::{Scope, Scopes, SigningKey, seal_row, verify_row};

/// What the account directory says of a signer's signing key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectorySigner {
    /// Listed and not revoked, with this Ed25519 key.
    Live([u8; 32]),
    /// The directory revoked it.
    Revoked,
}

/// The account directory's signing keys by device id, as last read. Clones
/// share them (`account_devices.rs` fills it, [`EngineSigners`] reads it).
#[derive(Clone, Default)]
pub struct DirectorySigners(Arc<RwLock<HashMap<String, DirectorySigner>>>);

impl DirectorySigners {
    pub fn get(&self, device_id: &str) -> Option<DirectorySigner> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(device_id)
            .copied()
    }

    pub fn set(&self, signers: HashMap<String, DirectorySigner>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = signers;
    }
}

/// A signer's standing in this host's paired-device store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub name: String,
    pub scopes: Scopes,
    pub revoked: bool,
}

/// What [`RowGate::check`] looks up. The engine's is [`EngineSigners`];
/// tests bring their own.
pub trait SignerBook: Send + Sync {
    /// The directory's word on `device_id`'s signing key. `None`: not listed.
    fn directory(&self, device_id: &str) -> Option<DirectorySigner>;
    /// `device_id` in the paired-device store. `None`: not there.
    fn standing(&self, device_id: &str) -> Option<Standing>;
    /// "Allow older Halterio apps" (Settings → Remote access).
    fn allow_older_apps(&self) -> bool;
    /// Record a refusal in the remote-access audit log.
    fn audit(&self, entry: AuditEntry);
}

/// Why a row wasn't run. [`Refusal::message`] is what the chat shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No seal, and older apps aren't allowed.
    Unsigned,
    /// A command under a version 1 seal, which doesn't sign its expiry and
    /// agent (RC-2), and older apps aren't allowed.
    OldSeal { signer: String },
    /// Sealed by a device this computer doesn't know, and older apps
    /// aren't allowed.
    UnknownSigner { signer: String },
    /// The signature doesn't match the row (forged, or the row changed).
    BadSignature { signer: String },
    /// The signer was removed from the account or from this computer.
    Revoked { signer: String },
    /// The signer lacks a scope the row needs here.
    MissingScope { signer: String, scope: Scope },
}

impl Refusal {
    /// The device it names, for the audit log.
    pub fn signer(&self) -> &str {
        match self {
            Refusal::Unsigned => "",
            Refusal::OldSeal { signer }
            | Refusal::UnknownSigner { signer }
            | Refusal::BadSignature { signer }
            | Refusal::Revoked { signer }
            | Refusal::MissingScope { signer, .. } => signer,
        }
    }

    /// One line for the audit log.
    pub fn detail(&self) -> String {
        match self {
            Refusal::Unsigned => "unsigned message refused".into(),
            Refusal::OldSeal { .. } => "message with an old signature refused".into(),
            Refusal::UnknownSigner { .. } => "message from an unknown device refused".into(),
            Refusal::BadSignature { .. } => "message with a bad signature refused".into(),
            Refusal::Revoked { .. } => "message from a removed device refused".into(),
            Refusal::MissingScope { scope, .. } => {
                format!("message refused: no {} access", scope.name())
            }
        }
    }

    /// What the chat shows, naming the device as `name`.
    pub fn message(&self, name: &str) -> String {
        match self {
            Refusal::Unsigned => "This computer didn’t run this: it came from an older \
                Halterio app. Update that app, or turn on “Allow older Halterio apps” in \
                Settings → Remote access on this computer."
                .into(),
            Refusal::OldSeal { .. } => format!(
                "This computer didn’t run this: {name} runs an older Halterio app. \
                 Update it, or turn on “Allow older Halterio apps” in \
                 Settings → Remote access on this computer."
            ),
            Refusal::UnknownSigner { .. } => format!(
                "This computer didn’t run this: it doesn’t know {name}, the device that sent it."
            ),
            Refusal::BadSignature { .. } => format!(
                "This computer didn’t run this: its signature doesn’t match {name}. \
                 It may have been changed on the way."
            ),
            Refusal::Revoked { .. } => {
                format!("This computer didn’t run this: {name} was removed.")
            }
            Refusal::MissingScope {
                scope: Scope::Workspace,
                ..
            } => format!(
                "This computer didn’t run this: {name} isn’t allowed to attach this computer’s files."
            ),
            Refusal::MissingScope { .. } => format!(
                "This computer didn’t run this: {name} isn’t allowed to send messages here."
            ),
        }
    }
}

/// What [`RowGate::check`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Sealed by `signer`, who may do what the row asks here.
    Signed {
        signer: String,
    },
    /// No seal, or a signer this computer can't look up, and older apps are
    /// allowed: run it as today.
    Unverified,
    Refused(Refusal),
}

/// This host's signer and checker of rows.
pub struct RowGate {
    device_id: String,
    /// This engine's signing key, read from `identity.key` the first time a
    /// row needs it (an engine that never signs a row doesn't mint one).
    key: OnceLock<Option<SigningKey>>,
    data_dir: Option<PathBuf>,
    book: Arc<dyn SignerBook>,
}

impl RowGate {
    pub fn new(device_id: &str, key: SigningKey, book: Arc<dyn SignerBook>) -> RowGate {
        RowGate {
            device_id: device_id.to_string(),
            key: OnceLock::from(Some(key)),
            data_dir: None,
            book,
        }
    }

    /// [`Self::new`] with the key in `{data_dir}/remote/identity.key`, the
    /// one Direct Link and the account directory use.
    pub fn from_data_dir(device_id: &str, data_dir: &Path, book: Arc<dyn SignerBook>) -> RowGate {
        RowGate {
            device_id: device_id.to_string(),
            key: OnceLock::new(),
            data_dir: Some(data_dir.to_path_buf()),
            book,
        }
    }

    fn key(&self) -> Option<&SigningKey> {
        self.key
            .get_or_init(|| {
                let dir = self.data_dir.as_deref()?;
                halterio_remote::Identity::load_or_create(dir)
                    .inspect_err(|err| {
                        tracing::warn!(error = %err, "signed rows: no signing key; rows go unsigned");
                    })
                    .ok()
                    .map(|identity| identity.signing().clone())
            })
            .as_ref()
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// This computer's seal over a row. `None` without a signing key.
    pub fn seal(
        &self,
        kind: RowKind,
        chat_id: &str,
        row_id: &str,
        body: &serde_json::Value,
    ) -> Option<RowSeal> {
        Some(seal_row(
            self.key()?,
            &self.device_id,
            kind,
            chat_id,
            row_id,
            body,
        ))
    }

    /// [`Self::seal`] at version 2: `body` is the command's
    /// [`halterio_proto::signed_rows::command_body_v2`] (RC-2).
    pub fn seal_v2(
        &self,
        kind: RowKind,
        chat_id: &str,
        row_id: &str,
        body: &serde_json::Value,
    ) -> Option<RowSeal> {
        Some(halterio_remote::seal_row_v2(
            self.key()?,
            &self.device_id,
            kind,
            chat_id,
            row_id,
            body,
        ))
    }

    /// The seal for a row this engine writes for the current caller
    /// (module docs): its own for local callers, agents and Direct Link
    /// devices; none through the plaintext relay.
    pub fn seal_for_caller(
        &self,
        kind: RowKind,
        chat_id: &str,
        row_id: &str,
        body: &serde_json::Value,
    ) -> Option<RowSeal> {
        if halterio_rpc::caller().is_relay() {
            return None;
        }
        self.seal(kind, chat_id, row_id, body)
    }

    /// Check a row before acting on it (module docs). `needs_workspace`: it
    /// attaches files from this computer. A refusal is audited here.
    pub fn check(
        &self,
        kind: RowKind,
        chat_id: &str,
        row_id: &str,
        sealed: &SealedBody,
        needs_workspace: bool,
    ) -> Verdict {
        let verdict = self.decide(kind, chat_id, row_id, sealed, needs_workspace);
        match &verdict {
            Verdict::Refused(refusal) => {
                tracing::warn!(chat = %chat_id, row = %row_id, kind = kind.name(),
                    signer = refusal.signer(), reason = %refusal.detail(), "signed rows: refused");
                let entry = AuditEntry::event(now_secs(), refusal.signer(), Event::RowRefused)
                    .with_detail(&refusal.detail());
                self.book.audit(AuditEntry {
                    chat_id: Some(halterio_remote::audit::clip(chat_id).to_string()),
                    ..entry
                });
            }
            Verdict::Unverified => {
                tracing::debug!(chat = %chat_id, row = %row_id, kind = kind.name(),
                    "signed rows: unverified row allowed (older apps)");
            }
            Verdict::Signed { .. } => {}
        }
        verdict
    }

    /// "Allow older Halterio apps" (Settings → Remote access).
    pub fn allow_older_apps(&self) -> bool {
        self.book.allow_older_apps()
    }

    /// The name the chat calls `signer` by.
    pub fn name_of(&self, signer: &str) -> String {
        if signer.is_empty() {
            return "the device that sent it".into();
        }
        self.book
            .standing(signer)
            .map(|s| s.name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| signer.chars().take(16).collect())
    }

    fn decide(
        &self,
        kind: RowKind,
        chat_id: &str,
        row_id: &str,
        sealed: &SealedBody,
        needs_workspace: bool,
    ) -> Verdict {
        let older = || {
            if self.book.allow_older_apps() {
                Verdict::Unverified
            } else {
                Verdict::Refused(Refusal::Unsigned)
            }
        };
        let Some(seal) = &sealed.seal else {
            return older();
        };
        let signer = seal.signer.clone();
        let hash = sealed.hash();
        let verifies = |key: &[u8]| verify_row(key, seal, kind, chat_id, row_id, &hash);
        // RC-2. A queued row has nothing beside its body to sign, so its
        // seals stay version 1.
        let old_seal =
            kind == RowKind::Command && seal.version() < 2 && !self.book.allow_older_apps();
        if signer == self.device_id {
            return if !self.key().is_some_and(|key| verifies(&key.public_key())) {
                Verdict::Refused(Refusal::BadSignature { signer })
            } else if old_seal {
                Verdict::Refused(Refusal::OldSeal { signer })
            } else {
                Verdict::Signed { signer }
            };
        }
        let unknown = |signer: String| {
            if self.book.allow_older_apps() {
                Verdict::Unverified
            } else {
                Verdict::Refused(Refusal::UnknownSigner { signer })
            }
        };
        let key = match self.book.directory(&signer) {
            None => return unknown(signer),
            Some(DirectorySigner::Revoked) => return Verdict::Refused(Refusal::Revoked { signer }),
            Some(DirectorySigner::Live(key)) => key,
        };
        if !verifies(&key) {
            return Verdict::Refused(Refusal::BadSignature { signer });
        }
        let Some(standing) = self.book.standing(&signer) else {
            // Listed with a good signature, but not mirrored here yet.
            return unknown(signer);
        };
        if standing.revoked {
            return Verdict::Refused(Refusal::Revoked { signer });
        }
        if old_seal {
            return Verdict::Refused(Refusal::OldSeal { signer });
        }
        for scope in [Scope::Drive]
            .into_iter()
            .chain(needs_workspace.then_some(Scope::Workspace))
        {
            if !standing.scopes.contains(scope) {
                return Verdict::Refused(Refusal::MissingScope { signer, scope });
            }
        }
        Verdict::Signed { signer }
    }
}

/// Whether attachment refs name files on this computer rather than uploads
/// (`pending://` refs, or paths inside `uploads`): those need `workspace`.
pub fn attaches_local_files<'a>(
    refs: impl IntoIterator<Item = &'a String>,
    uploads: Option<&Path>,
) -> bool {
    refs.into_iter().any(|r| {
        !crate::uploads::is_pending_ref(r)
            && !uploads.is_some_and(|dir| {
                let path = Path::new(r);
                path.is_absolute() && !r.contains("..") && path.starts_with(dir)
            })
    })
}

/// The directory's signing keys, for [`DirectorySigners::set`]. An entry
/// without a signing key (a Cloud computer, an older client) isn't a signer.
pub fn directory_signers(
    devices: &[crate::account_devices::DirectoryDevice],
) -> HashMap<String, DirectorySigner> {
    devices
        .iter()
        .filter_map(|d| {
            if d.revoked_at.is_some() {
                return Some((d.device_id.clone(), DirectorySigner::Revoked));
            }
            let key: [u8; 32] = URL_SAFE_NO_PAD
                .decode(d.signing_key.as_deref()?)
                .ok()?
                .try_into()
                .ok()?;
            Some((d.device_id.clone(), DirectorySigner::Live(key)))
        })
        .collect()
}

/// The engine's [`SignerBook`]: the directory's signing keys, and the
/// paired-device store, switch and audit log of remote access. Weak: remote
/// access holds the engine's service, which holds the doc host and this
/// (a strong ref kept the engine graph alive after shutdown).
pub struct EngineSigners {
    pub directory: DirectorySigners,
    pub remote: std::sync::Weak<crate::remote_host::RemoteAccess>,
}

impl SignerBook for EngineSigners {
    fn directory(&self, device_id: &str) -> Option<DirectorySigner> {
        self.directory.get(device_id)
    }

    fn standing(&self, device_id: &str) -> Option<Standing> {
        self.remote
            .upgrade()?
            .paired_device(device_id)
            .map(|d| Standing {
                name: d.name,
                scopes: d.scopes,
                revoked: d.revoked,
            })
    }

    fn allow_older_apps(&self) -> bool {
        // Gone only while the engine shuts down; nothing runs then.
        self.remote.upgrade().is_some_and(|r| r.allow_older_apps())
    }

    fn audit(&self, entry: AuditEntry) {
        if let Some(remote) = self.remote.upgrade() {
            remote.record_audit(entry);
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
#[path = "signed_rows_tests.rs"]
mod tests;
