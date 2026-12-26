//! The devices paired with this host: `{data_dir}/remote/paired-devices.json`
//! (design §3).
//!
//! Every change is written right away, atomically and owner-only
//! ([`halterio_rpc::ipc_auth::write_token`]). A change that can't be saved
//! isn't applied, except a revoke, which holds in memory either way. A file
//! that doesn't parse is an error and stays untouched: starting from an empty
//! list would quietly unpair every device, and overwriting it would lose them
//! for good.
//!
//! Revoked devices stay in the list, marked, so Settings and the audit log
//! can still name them; [`PairedDevices::authorize`] never returns them.
//!
//! Devices the Halterio account introduces live here too, with
//! [`Origin::Account`] and their directory id ([`PairedDevices::sync_account`],
//! docs/design/one-connection-model.md §3): one store and one policy for
//! every device, whichever way it joined.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::account::{AccountEntry, AccountKind, AccountSync, Origin};
use crate::identity::KEY_LEN;
use crate::offer::clean_label;
use crate::policy::Scopes;

/// File name inside `{data_dir}/remote/`.
pub const STORE_FILE: &str = "paired-devices.json";
const STORE_VERSION: u32 = 1;
/// Longest device name kept.
pub const MAX_DEVICE_NAME: usize = 64;

/// `{data_dir}/remote/paired-devices.json`.
pub fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("remote").join(STORE_FILE)
}

/// One paired device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    /// What the device said it runs: `ios`, `android`, `macos`, `windows`,
    /// `linux`, …
    pub platform: String,
    #[serde(with = "key_b64")]
    pub public_key: [u8; KEY_LEN],
    pub scopes: Scopes,
    /// Unix seconds.
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<u64>,
    #[serde(default)]
    pub revoked: bool,
    /// How it joined. Rows from before the account directory are `paired`.
    #[serde(default, skip_serializing_if = "Origin::is_paired")]
    pub origin: Origin,
    /// An account device's kind, from the directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AccountKind>,
    /// The person changed an account device's scopes on this host: directory
    /// refreshes keep them instead of the kind's defaults.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scopes_edited: bool,
    /// An account device's admission, from the directory (0 in rows from
    /// before P5, read as 1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub admission: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl PairedDevice {
    /// [`crate::fingerprint`] of the device's key.
    pub fn fingerprint(&self) -> String {
        crate::fingerprint(&self.public_key)
    }
}

/// What the host learned about a device while pairing it.
#[derive(Clone, Debug)]
pub struct NewDevice {
    pub name: String,
    pub platform: String,
    pub public_key: [u8; KEY_LEN],
    pub scopes: Scopes,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    devices: Vec<PairedDevice>,
}

/// The paired-device list, loaded from and saved to one file.
#[derive(Debug)]
pub struct PairedDevices {
    path: PathBuf,
    devices: Vec<PairedDevice>,
}

impl PairedDevices {
    /// Load `{data_dir}/remote/paired-devices.json`; no file is an empty list.
    pub fn load(data_dir: &Path) -> Result<PairedDevices> {
        let path = store_path(data_dir);
        let devices = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let file: File = serde_json::from_str(&text).map_err(|err| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{}: {err}", path.display()),
                    )
                })?;
                if file.version != STORE_VERSION {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{}: unknown version {}", path.display(), file.version),
                    )
                    .into());
                }
                file.devices
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err.into()),
        };
        Ok(PairedDevices { path, devices })
    }

    /// Every device, revoked ones included, oldest first.
    pub fn list(&self) -> &[PairedDevice] {
        &self.devices
    }

    pub fn get(&self, id: &str) -> Option<&PairedDevice> {
        self.devices.iter().find(|d| d.id == id)
    }

    /// The paired, unrevoked device with this key: whom a resume handshake
    /// is talking to. `None` means refuse the connection.
    pub fn authorize(&self, key: &[u8; KEY_LEN]) -> Option<&PairedDevice> {
        self.devices
            .iter()
            .find(|d| !d.revoked && &d.public_key == key)
    }

    /// Store a newly approved device. Pairing again with a key that is
    /// already paired updates that entry and keeps its id.
    pub fn add(&mut self, new: NewDevice, now: u64) -> Result<PairedDevice> {
        let name = clean_label(&new.name, MAX_DEVICE_NAME).unwrap_or_else(|| "Device".into());
        let mut devices = self.devices.clone();
        let device = if let Some(existing) = devices
            .iter_mut()
            .find(|d| !d.revoked && d.public_key == new.public_key)
        {
            existing.name = name;
            existing.platform = new.platform;
            existing.scopes = new.scopes;
            // An account device approved again with a code: its scopes are
            // now the person's choice.
            existing.scopes_edited = existing.origin == Origin::Account;
            existing.clone()
        } else {
            let device = PairedDevice {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                platform: new.platform,
                public_key: new.public_key,
                scopes: new.scopes,
                created_at: now,
                last_seen_at: None,
                revoked: false,
                origin: Origin::Paired,
                kind: None,
                scopes_edited: false,
                admission: 0,
            };
            devices.push(device.clone());
            device
        };
        self.commit(devices)?;
        Ok(device)
    }

    /// Record a connection. Returns false for an unknown or revoked device.
    pub fn touch(&mut self, id: &str, now: u64) -> Result<bool> {
        self.update(id, |d| d.last_seen_at = Some(now))
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<bool> {
        let Some(name) = clean_label(name, MAX_DEVICE_NAME) else {
            return Ok(false);
        };
        self.update(id, |d| d.name = name)
    }

    pub fn set_scopes(&mut self, id: &str, scopes: Scopes) -> Result<bool> {
        self.update(id, |d| {
            if d.scopes != scopes {
                d.scopes_edited = d.origin == Origin::Account;
            }
            d.scopes = scopes;
        })
    }

    /// Whether `id` is a device the account introduced (revoked or not). A
    /// paired or relayed id may never shadow one (D-02).
    pub fn is_account_device(&self, id: &str) -> bool {
        self.devices
            .iter()
            .any(|d| d.id == id && d.origin == Origin::Account)
    }

    /// Mirror the account device directory (`entries`, without this host's
    /// own entry) into the store:
    ///
    /// - a new live entry is added with its id and its kind's default scopes,
    ///   unless its key is already paired here (a device paired with a code
    ///   before it signed in keeps that row and its scopes);
    /// - a known one gets the directory's name and platform, and its kind's
    ///   default scopes unless the person changed them here;
    /// - an entry the directory revoked is revoked here, and one that left the
    ///   directory without a revoke is dropped, so it can come back;
    /// - a device revoked on this host stays revoked;
    /// - an entry whose key differs from the one pinned here is treated as
    ///   revoked: the directory pins keys, so a change means something is
    ///   wrong, and the old key must stop working.
    ///
    /// The caller closes the live sessions of [`AccountSync::closed`].
    pub fn sync_account(&mut self, entries: &[AccountEntry], now: u64) -> Result<AccountSync> {
        self.sync_account_with(entries, now, false)
    }

    /// [`Self::sync_account`]. With `pairings_follow`, a device paired here
    /// with a code (not from the directory) whose key the directory lists as
    /// revoked is revoked too: on a Cloud computer, where every pairing was
    /// made through the account, removing a device from the account must
    /// end its pairing there (D-05). A paired key the directory never listed
    /// is left alone. `pairings_follow` is set on Cloud computers only, so it
    /// also picks their default scopes ([`AccountEntry::default_scopes_on`]).
    pub fn sync_account_with(
        &mut self,
        entries: &[AccountEntry],
        now: u64,
        pairings_follow: bool,
    ) -> Result<AccountSync> {
        let mut devices = self.devices.clone();
        let mut sync = AccountSync::default();
        let mut listed = std::collections::HashSet::new();
        for entry in entries {
            listed.insert(entry.id.as_str());
            let name = clean_label(&entry.name, MAX_DEVICE_NAME).unwrap_or_else(|| "Device".into());
            if let Some(row) = devices.iter_mut().find(|d| d.id == entry.id) {
                if row.origin != Origin::Account {
                    // A paired row with a directory id (ids are host-minted
                    // UUIDs, so only a forged entry gets here): leave it.
                    tracing::warn!(device = %entry.id, "remote: account entry names a paired device's id");
                    continue;
                }
                if row.revoked {
                    // Only a new admission (the device signed itself out and
                    // in again) brings back a revoked row, with its kind's
                    // scopes. An older one, or a revoke made here alone, stays.
                    if !entry.revoked
                        && entry.admission > row.admission.max(1)
                        && row.public_key == entry.public_key
                    {
                        row.revoked = false;
                        row.admission = entry.admission;
                        row.name = name;
                        row.platform = entry.platform.clone();
                        row.kind = Some(entry.kind);
                        row.scopes = entry.default_scopes_on(pairings_follow);
                        row.scopes_edited = false;
                        row.created_at = now;
                        row.last_seen_at = None;
                        sync.added.push(row.id.clone());
                    }
                    continue;
                }
                if entry.revoked || row.public_key != entry.public_key {
                    row.revoked = true;
                    sync.revoked.push(row.id.clone());
                    continue;
                }
                row.name = name;
                row.platform = entry.platform.clone();
                row.kind = Some(entry.kind);
                row.admission = row.admission.max(entry.admission);
                if !row.scopes_edited {
                    row.scopes = entry.default_scopes_on(pairings_follow);
                }
                continue;
            }
            if entry.revoked {
                if pairings_follow {
                    for row in devices.iter_mut().filter(|d| {
                        d.origin != Origin::Account
                            && !d.revoked
                            && d.public_key == entry.public_key
                    }) {
                        row.revoked = true;
                        sync.revoked.push(row.id.clone());
                    }
                }
                continue;
            }
            if devices
                .iter()
                .any(|d| !d.revoked && d.public_key == entry.public_key)
            {
                continue;
            }
            devices.push(PairedDevice {
                id: entry.id.clone(),
                name,
                platform: entry.platform.clone(),
                public_key: entry.public_key,
                scopes: entry.default_scopes_on(pairings_follow),
                created_at: now,
                last_seen_at: None,
                revoked: false,
                origin: Origin::Account,
                kind: Some(entry.kind),
                scopes_edited: false,
                admission: entry.admission,
            });
            sync.added.push(entry.id.clone());
        }
        devices.retain(|d| {
            let gone = d.origin == Origin::Account && !d.revoked && !listed.contains(d.id.as_str());
            if gone {
                sync.removed.push(d.id.clone());
            }
            !gone
        });
        if devices != self.devices {
            if let Err(err) = save(&self.path, &devices) {
                // Fail closed, like a revoke: what must stop working stops
                // in memory, and nothing new is let in.
                for id in sync.closed() {
                    if let Some(d) = self.devices.iter_mut().find(|d| &d.id == id) {
                        d.revoked = true;
                    }
                }
                return Err(err);
            }
            self.devices = devices;
        }
        Ok(sync)
    }

    /// Revoke the devices paired here with a code (not from the directory)
    /// whose key `matches`: on a Cloud computer, keys the account lock
    /// doesn't approve lose a pairing made before it was on (EC-1, F3-2).
    /// Returns their ids; the caller closes their sessions.
    pub fn revoke_pairings_where(
        &mut self,
        matches: impl Fn(&[u8; KEY_LEN]) -> bool,
    ) -> Result<Vec<String>> {
        let mut devices = self.devices.clone();
        let mut revoked = Vec::new();
        for row in devices
            .iter_mut()
            .filter(|d| d.origin != Origin::Account && !d.revoked && matches(&d.public_key))
        {
            row.revoked = true;
            revoked.push(row.id.clone());
        }
        if revoked.is_empty() {
            return Ok(revoked);
        }
        if let Err(err) = save(&self.path, &devices) {
            // Fail closed: they stop working in memory either way.
            for id in &revoked {
                if let Some(d) = self.devices.iter_mut().find(|d| &d.id == id) {
                    d.revoked = true;
                }
            }
            return Err(err);
        }
        self.devices = devices;
        Ok(revoked)
    }

    /// Revoke a device: it can't resume again. The caller also closes its
    /// live connections (design §2, goal 5).
    ///
    /// Fails closed: if the file can't be written the device stays revoked
    /// in memory, and the error says it will be back after a restart.
    pub fn revoke(&mut self, id: &str) -> Result<bool> {
        let Some(device) = self.devices.iter_mut().find(|d| d.id == id && !d.revoked) else {
            return Ok(false);
        };
        device.revoked = true;
        save(&self.path, &self.devices)?;
        Ok(true)
    }

    /// Apply `change` to an unrevoked device, save, and keep it only if the
    /// save worked.
    fn update(&mut self, id: &str, change: impl FnOnce(&mut PairedDevice)) -> Result<bool> {
        let mut devices = self.devices.clone();
        let Some(device) = devices.iter_mut().find(|d| d.id == id && !d.revoked) else {
            return Ok(false);
        };
        change(device);
        self.commit(devices)?;
        Ok(true)
    }

    /// Save `devices`, then make them the list.
    fn commit(&mut self, devices: Vec<PairedDevice>) -> Result<()> {
        save(&self.path, &devices)?;
        self.devices = devices;
        Ok(())
    }
}

fn save(path: &Path, devices: &[PairedDevice]) -> Result<()> {
    let file = File {
        version: STORE_VERSION,
        devices: devices.to_vec(),
    };
    let json = serde_json::to_string_pretty(&file).expect("the store always serializes");
    halterio_rpc::ipc_auth::write_token(path, &json)?;
    Ok(())
}

/// A 32-byte key as unpadded base64url.
pub(crate) mod key_b64 {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    use crate::identity::KEY_LEN;

    pub fn serialize<S: Serializer>(key: &[u8; KEY_LEN], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(key))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; KEY_LEN], D::Error> {
        let text = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(&text)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| D::Error::custom("not a 32-byte base64url key"))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::policy::Scope;

    fn phone(key: u8) -> NewDevice {
        NewDevice {
            name: "Daniel's iPhone".into(),
            platform: "ios".into(),
            public_key: [key; KEY_LEN],
            scopes: Scopes::phone(),
        }
    }

    #[test]
    fn devices_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        assert!(store.list().is_empty());
        let device = store.add(phone(1), 100).unwrap();
        store.touch(&device.id, 150).unwrap();

        let store = PairedDevices::load(dir.path()).unwrap();
        let reloaded = store.get(&device.id).unwrap();
        assert_eq!(reloaded.last_seen_at, Some(150));
        assert_eq!(reloaded.scopes, Scopes::phone());
        assert_eq!(store.authorize(&[1; KEY_LEN]).unwrap().id, device.id);
        assert!(store.authorize(&[2; KEY_LEN]).is_none());
    }

    #[test]
    fn revoked_devices_are_kept_but_never_authorized() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let device = store.add(phone(1), 100).unwrap();
        assert!(store.revoke(&device.id).unwrap());
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        assert!(!store.touch(&device.id, 200).unwrap());
        assert!(!store.set_scopes(&device.id, Scopes::computer()).unwrap());

        let store = PairedDevices::load(dir.path()).unwrap();
        assert!(store.get(&device.id).unwrap().revoked);
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
    }

    #[test]
    fn pairing_the_same_key_again_updates_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let first = store.add(phone(1), 100).unwrap();
        let mut again = phone(1);
        again.name = "Work phone".into();
        again.scopes = Scopes::phone().with(Scope::Terminal);
        let second = store.add(again, 200).unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.created_at, 100);
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.authorize(&[1; KEY_LEN]).unwrap().name, "Work phone");

        // After a revoke, the same key pairs as a new device.
        store.revoke(&first.id).unwrap();
        let third = store.add(phone(1), 300).unwrap();
        assert_ne!(third.id, first.id);
        assert_eq!(store.list().len(), 2);
    }

    #[test]
    fn names_are_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let mut new = phone(1);
        new.name = "\u{1b}[31m  ".into();
        let device = store.add(new, 1).unwrap();
        assert_eq!(device.name, "[31m");
        assert!(!store.rename(&device.id, "   ").unwrap());
        assert!(store.rename(&device.id, " Tablet ").unwrap());
        assert_eq!(store.get(&device.id).unwrap().name, "Tablet");
    }

    #[test]
    fn a_damaged_file_is_an_error_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in [
            "{",
            r#"{"version":2,"devices":[]}"#,
            r#"{"version":1,"devices":[{"id":"x"}]}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            assert!(PairedDevices::load(dir.path()).is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    /// Make every later save fail: `remote/` becomes a file.
    pub(crate) fn break_saving(data_dir: &Path) {
        let dir = data_dir.join("remote");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "not a directory").unwrap();
    }

    #[test]
    fn a_change_that_cant_be_saved_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let device = store.add(phone(1), 100).unwrap();
        break_saving(dir.path());

        assert!(store.set_scopes(&device.id, Scopes::computer()).is_err());
        assert!(store.rename(&device.id, "Tablet").is_err());
        assert!(store.add(phone(2), 200).is_err());
        assert_eq!(store.list(), std::slice::from_ref(&device));
        assert!(store.authorize(&[2; KEY_LEN]).is_none());

        // A revoke holds in memory even though it couldn't be saved.
        assert!(store.revoke(&device.id).is_err());
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        assert!(store.get(&device.id).unwrap().revoked);
    }

    fn account_phone(id: &str, key: u8) -> AccountEntry {
        AccountEntry {
            id: id.into(),
            kind: AccountKind::Phone,
            name: "Pixel 9".into(),
            platform: "android".into(),
            public_key: [key; KEY_LEN],
            revoked: false,
            admission: 1,
        }
    }

    #[test]
    fn on_a_cloud_computer_a_pairing_ends_when_its_key_leaves_the_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        // Paired with codes before the directory: the person's phone and
        // desktop, and a key the directory never listed.
        let phone_row = store.add(phone(1), 100).unwrap();
        let desktop = store.add(phone(2), 100).unwrap();
        let unlisted = store.add(phone(3), 100).unwrap();
        let mut gone = account_phone("phone-1", 1);
        gone.revoked = true;
        let mut desk = account_phone("desk", 2);
        desk.kind = AccountKind::Computer;

        // An ordinary host keeps its own pairings whatever the account says.
        let mut plain = PairedDevices::load(tempfile::tempdir().unwrap().path()).unwrap();
        let plain_row = plain.add(phone(1), 100).unwrap();
        let sync = plain
            .sync_account(std::slice::from_ref(&gone), 200)
            .unwrap();
        assert!(sync.is_empty());
        assert!(!plain.get(&plain_row.id).unwrap().revoked);

        let sync = store
            .sync_account_with(&[gone, desk.clone()], 200, true)
            .unwrap();
        assert_eq!(sync.revoked, [phone_row.id.clone()]);
        assert!(store.get(&phone_row.id).unwrap().revoked);
        // The desktop's pairing keeps its scopes (it is listed, unrevoked)
        // and the unlisted key stays: only a revocation ends a pairing.
        assert!(!store.get(&desktop.id).unwrap().revoked);
        assert_eq!(store.get(&desktop.id).unwrap().origin, Origin::Paired);
        assert!(!store.get(&unlisted.id).unwrap().revoked);
        // The desktop leaves the account later: its pairing goes too.
        desk.revoked = true;
        let sync = store.sync_account_with(&[desk], 300, true).unwrap();
        assert_eq!(sync.revoked, [desktop.id.clone()]);
        assert!(store.authorize(&[2; KEY_LEN]).is_none());
        assert!(store.authorize(&[3; KEY_LEN]).is_some());
    }

    #[test]
    fn account_devices_are_added_with_their_kind_s_scopes_and_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let mut laptop = account_phone("laptop-c", 2);
        laptop.kind = AccountKind::Computer;
        let sync = store
            .sync_account(&[account_phone("pixel", 1), laptop.clone()], 100)
            .unwrap();
        assert_eq!(sync.added, ["pixel", "laptop-c"]);
        let pixel = store.authorize(&[1; KEY_LEN]).unwrap();
        assert_eq!(pixel.id, "pixel");
        assert_eq!(pixel.origin, Origin::Account);
        assert_eq!(pixel.scopes, AccountKind::Phone.default_scopes());
        assert_eq!(
            store.get("laptop-c").unwrap().scopes,
            AccountKind::Computer.default_scopes()
        );
        assert!(store.is_account_device("pixel"));

        // Unchanged: nothing to do, and the file is the same.
        let before = std::fs::read_to_string(store_path(dir.path())).unwrap();
        assert!(
            store
                .sync_account(&[account_phone("pixel", 1), laptop.clone()], 200)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            std::fs::read_to_string(store_path(dir.path())).unwrap(),
            before
        );

        let reloaded = PairedDevices::load(dir.path()).unwrap();
        assert_eq!(reloaded.get("pixel").unwrap().origin, Origin::Account);
        assert_eq!(
            reloaded.get("pixel").unwrap().kind,
            Some(AccountKind::Phone)
        );
    }

    /// A phone on a Cloud computer can clone the repo a Cloud session starts
    /// in: it gets `workspace` there, a row mirrored before this gets it at
    /// the next sync, and a scope edit still wins.
    #[test]
    fn account_phones_get_workspace_on_a_cloud_computer() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1), account_phone("ipad", 2)], 100)
            .unwrap();
        assert!(
            !store
                .get("pixel")
                .unwrap()
                .scopes
                .contains(Scope::Workspace)
        );
        assert!(store.set_scopes("ipad", Scopes::phone()).unwrap());

        store
            .sync_account_with(
                &[
                    account_phone("pixel", 1),
                    account_phone("ipad", 2),
                    account_phone("oneplus", 3),
                ],
                200,
                true,
            )
            .unwrap();
        for id in ["pixel", "oneplus"] {
            assert_eq!(
                store.get(id).unwrap().scopes,
                AccountKind::Phone.cloud_computer_scopes(),
                "{id}"
            );
        }
        assert_eq!(store.get("ipad").unwrap().scopes, Scopes::phone());
    }

    #[test]
    fn scope_edits_on_an_account_device_survive_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1)], 100)
            .unwrap();
        let narrow = Scopes::phone();
        assert!(store.set_scopes("pixel", narrow).unwrap());
        let mut renamed = account_phone("pixel", 1);
        renamed.name = "Work phone".into();
        store.sync_account(&[renamed], 200).unwrap();
        let pixel = store.get("pixel").unwrap();
        assert_eq!(pixel.scopes, narrow);
        assert_eq!(pixel.name, "Work phone");
        assert!(pixel.scopes_edited);
    }

    /// P5: a device that signed itself out comes back only with a higher
    /// admission, and with its kind's scopes again.
    #[test]
    fn a_revoked_account_device_comes_back_only_with_a_new_admission() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1)], 100)
            .unwrap();
        assert!(store.set_scopes("pixel", Scopes::phone()).unwrap());
        let mut out = account_phone("pixel", 1);
        out.revoked = true;
        assert_eq!(store.sync_account(&[out], 200).unwrap().revoked, ["pixel"]);
        // The same admission listed live again (an edge undoing the revoke)
        // changes nothing.
        assert!(
            store
                .sync_account(&[account_phone("pixel", 1)], 300)
                .unwrap()
                .is_empty()
        );
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        // The second admission does, with default scopes.
        let mut back = account_phone("pixel", 1);
        back.admission = 2;
        assert_eq!(
            store.sync_account(&[back.clone()], 400).unwrap().added,
            ["pixel"]
        );
        let pixel = store.authorize(&[1; KEY_LEN]).unwrap();
        assert_eq!(pixel.admission, 2);
        assert_eq!(pixel.scopes, AccountKind::Phone.default_scopes());
        assert!(!pixel.scopes_edited);
        // A row revoked here, not by the directory, stays revoked.
        assert!(store.revoke("pixel").unwrap());
        assert!(store.sync_account(&[back], 500).unwrap().is_empty());
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
    }

    #[test]
    fn revoked_or_gone_entries_stop_working() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1), account_phone("ipad", 2)], 100)
            .unwrap();
        let mut revoked = account_phone("pixel", 1);
        revoked.revoked = true;
        let sync = store.sync_account(&[revoked.clone()], 200).unwrap();
        assert_eq!(sync.revoked, ["pixel"]);
        assert_eq!(sync.removed, ["ipad"]);
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        assert!(store.get("pixel").unwrap().revoked);
        assert!(store.get("ipad").is_none());

        // A gone device may come back; a revoked one doesn't.
        let sync = store
            .sync_account(&[account_phone("pixel", 1), account_phone("ipad", 2)], 300)
            .unwrap();
        assert_eq!(sync.added, ["ipad"]);
        assert!(store.authorize(&[1; KEY_LEN]).is_none());

        // Revoked here, it stays revoked whatever the directory says.
        assert!(store.revoke("ipad").unwrap());
        store
            .sync_account(&[account_phone("ipad", 2)], 400)
            .unwrap();
        assert!(store.authorize(&[2; KEY_LEN]).is_none());
    }

    #[test]
    fn a_changed_key_revokes_the_pinned_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1)], 100)
            .unwrap();
        let sync = store
            .sync_account(&[account_phone("pixel", 9)], 200)
            .unwrap();
        assert_eq!(sync.revoked, ["pixel"]);
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        assert!(store.authorize(&[9; KEY_LEN]).is_none());
    }

    #[test]
    fn a_device_paired_with_a_code_keeps_its_row() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let paired = store.add(phone(1), 100).unwrap();
        let sync = store
            .sync_account(&[account_phone("pixel", 1)], 200)
            .unwrap();
        assert!(sync.is_empty());
        assert_eq!(store.authorize(&[1; KEY_LEN]).unwrap().id, paired.id);
        assert_eq!(store.list().len(), 1);
        assert!(!store.is_account_device(&paired.id));
        // And a directory entry can't take a paired device's id.
        let sync = store
            .sync_account(&[account_phone(&paired.id, 7)], 300)
            .unwrap();
        assert!(sync.is_empty());
        assert_eq!(store.get(&paired.id).unwrap().public_key, [1; KEY_LEN]);
    }

    #[test]
    fn a_store_from_before_origins_loads_as_paired() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"devices":[{"id":"a","name":"Phone","platform":"ios","publicKey":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE","scopes":["observe"],"createdAt":1}]}"#,
        )
        .unwrap();
        let store = PairedDevices::load(dir.path()).unwrap();
        let device = store.get("a").unwrap();
        assert_eq!(device.origin, Origin::Paired);
        assert_eq!(device.kind, None);
        assert!(!device.scopes_edited);
    }

    #[test]
    fn a_sync_that_cant_be_saved_still_closes_what_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        store
            .sync_account(&[account_phone("pixel", 1)], 100)
            .unwrap();
        break_saving(dir.path());
        assert!(
            store
                .sync_account(&[account_phone("ipad", 2)], 200)
                .is_err()
        );
        assert!(store.authorize(&[1; KEY_LEN]).is_none());
        assert!(store.authorize(&[2; KEY_LEN]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        PairedDevices::load(dir.path())
            .unwrap()
            .add(phone(1), 1)
            .unwrap();
        let mode = std::fs::metadata(store_path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
