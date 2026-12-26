//! The hosts this device paired with as a controller:
//! `{data_dir}/remote/paired-hosts.json` (design §3, `remote_peers.rs`; RC3).
//!
//! The mirror of [`crate::store`]: there a host lists the devices it lets in,
//! here a controller lists the hosts it may resume with. Same file rules:
//! atomic owner-only writes, a change that can't be saved isn't applied, and
//! a file that doesn't parse is an error left untouched.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::identity::KEY_LEN;
use crate::offer::clean_label;
use crate::pairing::PairedHost;
use crate::policy::Scopes;
use crate::store::MAX_DEVICE_NAME;
use crate::{RemoteError, Result};

/// File name inside `{data_dir}/remote/`.
pub const HOSTS_FILE: &str = "paired-hosts.json";
const HOSTS_VERSION: u32 = 1;
/// Address candidates kept per host.
pub const MAX_HOST_ADDRS: usize = 8;

pub fn hosts_path(data_dir: &Path) -> PathBuf {
    data_dir.join("remote").join(HOSTS_FILE)
}

/// One host this device can resume with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHost {
    /// The host's device id (its engine's id, as in its `EngineInfo`).
    pub id: String,
    /// The name the host gave when it approved, or the person's rename.
    pub name: String,
    #[serde(with = "crate::store::key_b64")]
    pub host_key: [u8; KEY_LEN],
    /// `host:port` candidates, the last one that worked first.
    pub addrs: Vec<String>,
    /// What the host granted this device.
    pub scopes: Scopes,
    /// Unix seconds.
    pub paired_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<u64>,
    /// The host told this device it was revoked. Kept so Settings can say
    /// so; never dialed again.
    #[serde(default)]
    pub revoked: bool,
    /// Whether this device paired with the host through its Halterio
    /// account's Cloud pairing (the edge opened the offer on one of the
    /// account's Cloud computers, [`PairedHosts::add_cloud`]). Only such a
    /// host counts as a Cloud computer here, whatever the edge's list says
    /// (security review 2026-11-26, D-03): that list repeats the device id
    /// the box reported itself. `None` in files written before the mark: such
    /// a host isn't a Cloud computer until [`PairedHosts::mark_cloud`] marks
    /// it once from the account directory.
    #[serde(default)]
    pub cloud: Option<bool>,
}

impl KnownHost {
    pub fn fingerprint(&self) -> String {
        crate::fingerprint(&self.host_key)
    }

    /// Paired as a Cloud computer ([`Self::cloud`]).
    pub fn is_cloud(&self) -> bool {
        self.cloud == Some(true)
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    hosts: Vec<KnownHost>,
}

#[derive(Debug)]
pub struct PairedHosts {
    path: PathBuf,
    hosts: Vec<KnownHost>,
}

impl PairedHosts {
    /// Load `{data_dir}/remote/paired-hosts.json`; no file is an empty list.
    pub fn load(data_dir: &Path) -> Result<PairedHosts> {
        let path = hosts_path(data_dir);
        let hosts = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let file: File = serde_json::from_str(&text).map_err(|err| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{}: {err}", path.display()),
                    )
                })?;
                if file.version != HOSTS_VERSION {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{}: unknown version {}", path.display(), file.version),
                    )
                    .into());
                }
                file.hosts
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err.into()),
        };
        Ok(PairedHosts { path, hosts })
    }

    /// Every host, revoked ones included, oldest first.
    pub fn list(&self) -> &[KnownHost] {
        &self.hosts
    }

    pub fn get(&self, id: &str) -> Option<&KnownHost> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// Keep a host that just approved this device. Pairing with the same
    /// host again replaces its entry (new scopes) and clears a revoke.
    ///
    /// A host whose id is already paired here with another key is refused
    /// ([`RemoteError::IdInUse`], D-02): otherwise any host the person pairs
    /// with could take over another computer's id and receive the calls meant
    /// for it. A host that really got a new key (it was reset) pairs again once
    /// the old entry is revoked or removed.
    pub fn add(&mut self, host: PairedHost, now: u64) -> Result<KnownHost> {
        self.add_as(host, now, false)
    }

    /// [`Self::add`], for a host this device paired with through its
    /// account's Cloud pairing: marked as a Cloud computer ([`KnownHost::cloud`]).
    pub fn add_cloud(&mut self, host: PairedHost, now: u64) -> Result<KnownHost> {
        self.add_as(host, now, true)
    }

    fn add_as(&mut self, host: PairedHost, now: u64, cloud: bool) -> Result<KnownHost> {
        let known = self.get(&host.device_id);
        if known.is_some_and(|known| !known.revoked && known.host_key != host.host_key) {
            return Err(RemoteError::IdInUse);
        }
        // Pairing the same box again by its plain link keeps the mark; a box
        // with another key under the id doesn't inherit it.
        let cloud =
            cloud || known.is_some_and(|known| known.host_key == host.host_key && known.is_cloud());
        let name = clean_label(&host.name, MAX_DEVICE_NAME).unwrap_or_else(|| "Computer".into());
        let mut addrs = Vec::new();
        for addr in host.addrs {
            push_addr(&mut addrs, addr);
        }
        let known = KnownHost {
            id: host.device_id,
            name,
            host_key: host.host_key,
            addrs,
            scopes: host.scopes,
            paired_at: now,
            last_connected_at: None,
            revoked: false,
            cloud: Some(cloud),
        };
        let mut hosts = self.hosts.clone();
        hosts.retain(|h| h.id != known.id);
        hosts.push(known.clone());
        self.commit(hosts)?;
        Ok(known)
    }

    /// Forget a host. Returns false when there was none.
    pub fn remove(&mut self, id: &str) -> Result<bool> {
        if self.get(id).is_none() {
            return Ok(false);
        }
        let hosts = self.hosts.iter().filter(|h| h.id != id).cloned().collect();
        self.commit(hosts)?;
        Ok(true)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<bool> {
        let Some(name) = clean_label(name, MAX_DEVICE_NAME) else {
            return Ok(false);
        };
        self.update(id, |h| h.name = name)
    }

    /// A resume through `addr` worked: try it first next time.
    pub fn connected(&mut self, id: &str, addr: &str, now: u64) -> Result<bool> {
        self.update(id, |h| {
            h.addrs.retain(|a| a != addr);
            h.addrs.insert(0, addr.to_string());
            h.addrs.truncate(MAX_HOST_ADDRS);
            h.last_connected_at = Some(now);
        })
    }

    /// Mark a host paired before [`KnownHost::cloud`] existed as a Cloud
    /// computer (the upgrade, `engine::remote_peers`). Only a host with no
    /// mark at all is changed. Returns whether it was.
    pub fn mark_cloud(&mut self, id: &str) -> Result<bool> {
        if self.get(id).is_none_or(|host| host.cloud.is_some()) {
            return Ok(false);
        }
        self.update(id, |h| h.cloud = Some(true))
    }

    /// The host said this device was revoked.
    pub fn mark_revoked(&mut self, id: &str) -> Result<bool> {
        self.update(id, |h| h.revoked = true)
    }

    fn update(&mut self, id: &str, change: impl FnOnce(&mut KnownHost)) -> Result<bool> {
        let mut hosts = self.hosts.clone();
        let Some(host) = hosts.iter_mut().find(|h| h.id == id) else {
            return Ok(false);
        };
        change(host);
        self.commit(hosts)?;
        Ok(true)
    }

    fn commit(&mut self, hosts: Vec<KnownHost>) -> Result<()> {
        let file = File {
            version: HOSTS_VERSION,
            hosts,
        };
        let json = serde_json::to_string_pretty(&file).expect("the host list always serializes");
        halterio_rpc::ipc_auth::write_token(&self.path, &json)?;
        self.hosts = file.hosts;
        Ok(())
    }
}

fn push_addr(addrs: &mut Vec<String>, addr: String) {
    if addrs.len() < MAX_HOST_ADDRS && !addr.is_empty() && !addrs.contains(&addr) {
        addrs.push(addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::break_saving;

    fn studio(key: u8) -> PairedHost {
        PairedHost {
            device_id: "host-1".into(),
            name: "Studio".into(),
            host_key: [key; KEY_LEN],
            addrs: vec!["10.0.0.2:28655".into(), "studio.tail:28655".into()],
            scopes: Scopes::computer(),
        }
    }

    #[test]
    fn hosts_survive_a_reload_and_remember_the_working_address() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = PairedHosts::load(dir.path()).unwrap();
        hosts.add(studio(1), 100).unwrap();
        assert!(hosts.connected("host-1", "studio.tail:28655", 150).unwrap());
        // An address found by mDNS is kept once a link through it works.
        assert!(hosts.connected("host-1", "10.0.0.9:28655", 160).unwrap());

        let hosts = PairedHosts::load(dir.path()).unwrap();
        let host = hosts.get("host-1").unwrap();
        assert_eq!(
            host.addrs,
            ["10.0.0.9:28655", "studio.tail:28655", "10.0.0.2:28655"]
        );
        assert_eq!(host.last_connected_at, Some(160));
        assert_eq!(host.host_key, [1; KEY_LEN]);
    }

    #[test]
    fn pairing_again_replaces_the_entry_and_clears_a_revoke() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = PairedHosts::load(dir.path()).unwrap();
        hosts.add(studio(1), 100).unwrap();
        hosts.mark_revoked("host-1").unwrap();
        assert!(hosts.get("host-1").unwrap().revoked);
        hosts.add(studio(2), 200).unwrap();
        assert_eq!(hosts.list().len(), 1);
        // Unrevoked, the id keeps its key: another key under it is refused.
        assert!(matches!(
            hosts.add(studio(3), 250),
            Err(RemoteError::IdInUse)
        ));
        assert_eq!(hosts.get("host-1").unwrap().host_key, [2; KEY_LEN]);
        hosts.add(studio(2), 260).unwrap();
        let host = hosts.get("host-1").unwrap();
        assert!(!host.revoked);
        assert_eq!(host.host_key, [2; KEY_LEN]);
        assert!(hosts.remove("host-1").unwrap());
        assert!(!hosts.remove("host-1").unwrap());
        assert!(PairedHosts::load(dir.path()).unwrap().list().is_empty());
    }

    /// Security review 2026-11-26, D-03: whether a host is a Cloud computer
    /// is recorded when this device paired with it through Cloud, saved, and
    /// kept by a plain re-pair with the same key, never given to another key.
    #[test]
    fn the_cloud_mark_comes_from_the_cloud_pairing_and_stays_with_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = PairedHosts::load(dir.path()).unwrap();
        hosts.add(studio(1), 100).unwrap();
        assert_eq!(hosts.get("host-1").unwrap().cloud, Some(false));
        assert!(!hosts.get("host-1").unwrap().is_cloud());
        hosts.add_cloud(studio(1), 110).unwrap();
        assert!(hosts.get("host-1").unwrap().is_cloud());
        // Settings' Connect form with the same box's link keeps it.
        hosts.add(studio(1), 120).unwrap();
        assert!(
            PairedHosts::load(dir.path())
                .unwrap()
                .get("host-1")
                .unwrap()
                .is_cloud()
        );
        // A box with another key under the id, once the old one is revoked,
        // starts unmarked.
        hosts.mark_revoked("host-1").unwrap();
        hosts.add(studio(2), 130).unwrap();
        assert!(!hosts.get("host-1").unwrap().is_cloud());
        // A file from before the mark loads unmarked (`None`), to be marked
        // once from the account directory (`mark_cloud`).
        let path = hosts_path(dir.path());
        let mut file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        file["hosts"][0].as_object_mut().unwrap().remove("cloud");
        std::fs::write(&path, file.to_string()).unwrap();
        let mut hosts = PairedHosts::load(dir.path()).unwrap();
        assert_eq!(hosts.get("host-1").unwrap().cloud, None);
        assert!(hosts.mark_cloud("host-1").unwrap());
        assert!(
            PairedHosts::load(dir.path())
                .unwrap()
                .get("host-1")
                .unwrap()
                .is_cloud()
        );
    }

    #[test]
    fn a_change_that_cant_be_saved_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = PairedHosts::load(dir.path()).unwrap();
        hosts.add(studio(1), 100).unwrap();
        break_saving(dir.path());
        assert!(hosts.rename("host-1", "Desk").is_err());
        assert!(hosts.remove("host-1").is_err());
        assert_eq!(hosts.get("host-1").unwrap().name, "Studio");
    }

    #[test]
    fn a_damaged_file_is_an_error_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = hosts_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in ["{", r#"{"version":2,"hosts":[]}"#] {
            std::fs::write(&path, text).unwrap();
            assert!(PairedHosts::load(dir.path()).is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
