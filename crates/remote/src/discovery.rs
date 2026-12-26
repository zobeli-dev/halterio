//! mDNS discovery (design §3 `discovery.rs`, RC3b): a listening host
//! advertises `_halterio._tcp.local.` on its local-network interfaces, and a
//! controller browses for it, so nobody types an address on the same network.
//!
//! An advertisement carries the device id, its name and its key fingerprint,
//! never a secret. Nothing in it is authenticated: anyone on the network can
//! advertise any id. That is fine because an address only says where to dial;
//! the Noise handshake still checks the pinned host key (resume) or the
//! pairing secret (pair). Callers treat an advertised address as a hint: tried
//! after the known ones, and never written to disk until a link through it
//! works.
//!
//! Tailnet addresses are left out of an advertisement: tailnets don't carry
//! multicast, and a tailnet peer is reached by its tailnet name anyway.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use tokio::sync::watch;

use crate::hosts::MAX_HOST_ADDRS;
use crate::listener::is_tailnet;
use crate::offer::clean_label;
use crate::store::MAX_DEVICE_NAME;
use crate::{RemoteError, Result};

/// The DNS-SD service type.
pub const SERVICE_TYPE: &str = "_halterio._tcp.local.";
/// The advertisement format; a browser ignores other versions.
const TXT_VERSION: &str = "1";
/// Device ids are uuids; anything much longer isn't one of ours.
const MAX_ID: usize = 128;
/// Hosts a browser keeps at once, so a noisy network can't grow the list
/// without bound.
pub const MAX_NEARBY: usize = 32;

/// What a host advertises about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advert {
    pub device_id: String,
    pub name: String,
    pub fingerprint: String,
}

/// A host seen on the local network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyHost {
    pub id: String,
    pub name: String,
    pub fingerprint: String,
    /// `host:port` candidates, IPv4 first.
    pub addresses: Vec<String>,
}

fn daemon() -> Result<ServiceDaemon> {
    ServiceDaemon::new().map_err(mdns_error)
}

fn mdns_error(err: mdns_sd::Error) -> RemoteError {
    RemoteError::Io(std::io::Error::other(format!("mdns: {err}")))
}

/// The addresses worth advertising out of the listener's: not loopback,
/// link-local or tailnet.
pub fn advertisable(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    addrs
        .iter()
        .copied()
        .filter(|a| {
            let ip = a.ip();
            !ip.is_loopback() && !ip.is_unspecified() && !is_link_local(ip) && !is_tailnet(ip)
        })
        .collect()
}

fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// A host's advertisement, withdrawn on [`Advertiser::stop`] or drop.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Advertiser {
    /// Advertise `advert` at `addrs` (the listener's advertised addresses).
    /// `None` when none of them is on a network mDNS reaches.
    pub fn start(advert: &Advert, addrs: &[SocketAddr]) -> Result<Option<Advertiser>> {
        let addrs = advertisable(addrs);
        let Some(port) = addrs.first().map(SocketAddr::port) else {
            return Ok(None);
        };
        let ips: Vec<IpAddr> = addrs
            .iter()
            .filter(|a| a.port() == port)
            .map(SocketAddr::ip)
            .collect();
        let info = service_info(advert, &ips, port)?;
        let fullname = info.get_fullname().to_string();
        let daemon = daemon()?;
        daemon.register(info).map_err(mdns_error)?;
        tracing::info!(?ips, port, "remote: advertising on the local network");
        Ok(Some(Advertiser { daemon, fullname }))
    }

    /// Withdraw the advertisement (a goodbye packet) and stop the daemon.
    pub fn stop(self) {
        // Drop does it.
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            // The goodbye goes out before the daemon stops; don't wait long.
            let _ = done.recv_timeout(std::time::Duration::from_millis(500));
        }
        let _ = self.daemon.shutdown();
    }
}

fn service_info(advert: &Advert, ips: &[IpAddr], port: u16) -> Result<ServiceInfo> {
    let short: String = advert.device_id.chars().take(12).collect();
    let instance = format!("halterio-{short}");
    let host_name = format!("{instance}.local.");
    let name: String = clean_label(&advert.name, MAX_DEVICE_NAME).unwrap_or_default();
    let properties = [
        ("v", TXT_VERSION),
        ("id", advert.device_id.as_str()),
        ("fp", advert.fingerprint.as_str()),
        ("n", name.as_str()),
    ];
    let mut info = ServiceInfo::new(
        SERVICE_TYPE,
        &instance,
        &host_name,
        ips,
        port,
        &properties[..],
    )
    .map_err(mdns_error)?;
    info.set_interfaces(ips.iter().map(|ip| IfKind::Addr(*ip)).collect());
    Ok(info)
}

/// Browses for hosts while it lives; the list is [`Browser::watch`].
pub struct Browser {
    daemon: ServiceDaemon,
    nearby: watch::Receiver<Vec<NearbyHost>>,
}

impl Browser {
    /// Start browsing. Adverts for `own_id` (this device) are skipped. The
    /// list holds [`MAX_NEARBY`] instances; when it is full, one of a device
    /// `wanted` names (a paired one) takes the place of a stranger's, so a
    /// network full of adverts can't hide a paired computer (D-09).
    pub fn start(
        own_id: &str,
        wanted: impl Fn(&str) -> bool + Send + 'static,
    ) -> Result<Browser> {
        let daemon = daemon()?;
        let events = daemon.browse(SERVICE_TYPE).map_err(mdns_error)?;
        let (tx, nearby) = watch::channel(Vec::new());
        let own_id = own_id.to_string();
        // mdns-sd hands events over a blocking channel; one thread per
        // browser, ending when the daemon shuts down.
        std::thread::Builder::new()
            .name("halterio-mdns-browse".into())
            .spawn(move || {
                let mut seen = Seen::default();
                while let Ok(event) = events.recv() {
                    let changed = match event {
                        ServiceEvent::ServiceResolved(service) => {
                            let addrs: Vec<IpAddr> = service
                                .get_addresses()
                                .iter()
                                .map(|ip| ip.to_ip_addr())
                                .collect();
                            let props = service.get_properties();
                            let host = parse_advert(
                                |key| props.get_property_val_str(key),
                                &addrs,
                                service.get_port(),
                            );
                            match host {
                                Some(host) if host.id != own_id => {
                                    seen.insert(service.get_fullname(), host, &wanted)
                                }
                                _ => false,
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => seen.remove(&fullname),
                        ServiceEvent::SearchStopped(_) => break,
                        _ => false,
                    };
                    if changed && tx.send(seen.list()).is_err() {
                        break;
                    }
                }
            })
            .map_err(RemoteError::Io)?;
        Ok(Browser { daemon, nearby })
    }

    pub fn watch(&self) -> watch::Receiver<Vec<NearbyHost>> {
        self.nearby.clone()
    }

    pub fn nearby(&self) -> Vec<NearbyHost> {
        self.nearby.borrow().clone()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
    }
}

/// Resolved adverts by service instance name.
#[derive(Default)]
struct Seen {
    hosts: HashMap<String, NearbyHost>,
}

impl Seen {
    fn insert(&mut self, fullname: &str, host: NearbyHost, wanted: impl Fn(&str) -> bool) -> bool {
        if self.hosts.get(fullname) == Some(&host) {
            return false;
        }
        if !self.hosts.contains_key(fullname) && self.hosts.len() >= MAX_NEARBY {
            if !wanted(&host.id) {
                return false;
            }
            let Some(stranger) = self
                .hosts
                .iter()
                .find(|(_, seen)| !wanted(&seen.id))
                .map(|(name, _)| name.clone())
            else {
                return false;
            };
            self.hosts.remove(&stranger);
        }
        self.hosts.insert(fullname.to_string(), host);
        true
    }

    fn remove(&mut self, fullname: &str) -> bool {
        self.hosts.remove(fullname).is_some()
    }

    /// One row per device id (a host may be seen under two instance names
    /// briefly, after a restart), by name.
    fn list(&self) -> Vec<NearbyHost> {
        let mut by_id: HashMap<&str, NearbyHost> = HashMap::new();
        for host in self.hosts.values() {
            by_id
                .entry(host.id.as_str())
                .and_modify(|row| {
                    for addr in &host.addresses {
                        if row.addresses.len() < MAX_HOST_ADDRS && !row.addresses.contains(addr) {
                            row.addresses.push(addr.clone());
                        }
                    }
                })
                .or_insert_with(|| host.clone());
        }
        let mut list: Vec<NearbyHost> = by_id.into_values().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        list
    }
}

/// A resolved advertisement as a [`NearbyHost`], or `None` when it isn't a
/// v1 Halterio host with at least one usable address.
fn parse_advert<'a>(
    property: impl Fn(&str) -> Option<&'a str>,
    ips: &[IpAddr],
    port: u16,
) -> Option<NearbyHost> {
    if property("v")? != TXT_VERSION || port == 0 {
        return None;
    }
    let id = property("id")?.trim();
    if id.is_empty() || id.len() > MAX_ID || !id.chars().all(|c| c.is_ascii_graphic()) {
        return None;
    }
    let fingerprint = property("fp")?.trim();
    if !valid_fingerprint(fingerprint) {
        return None;
    }
    let name = property("n")
        .and_then(|n| clean_label(n, MAX_DEVICE_NAME))
        .unwrap_or_else(|| "Computer".into());
    let mut ips: Vec<IpAddr> = ips
        .iter()
        .copied()
        .filter(|ip| !ip.is_unspecified() && !ip.is_multicast() && !is_link_local(*ip))
        .collect();
    ips.sort_by_key(|ip| (ip.is_ipv6(), *ip));
    ips.dedup();
    let addresses: Vec<String> = ips
        .into_iter()
        .take(MAX_HOST_ADDRS)
        .map(|ip| SocketAddr::new(ip, port).to_string())
        .collect();
    if addresses.is_empty() {
        return None;
    }
    Some(NearbyHost {
        id: id.to_string(),
        name,
        fingerprint: fingerprint.to_string(),
        addresses,
    })
}

/// `1a2b-3c4d-5e6f-7a8b`, as [`crate::fingerprint`] writes it.
fn valid_fingerprint(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 4
        && groups
            .iter()
            .all(|g| g.len() == 4 && g.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "1a2b-3c4d-5e6f-7a8b";

    fn props<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<&'a str> {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn an_advert_becomes_a_nearby_host_with_ipv4_first() {
        let pairs = [("v", "1"), ("id", "dev-1"), ("fp", FP), ("n", "Studio")];
        let host = parse_advert(
            props(&pairs),
            &[
                ip("fd00::2"),
                ip("192.168.1.20"),
                ip("fe80::1"),
                ip("192.168.1.20"),
            ],
            28655,
        )
        .unwrap();
        assert_eq!(host.id, "dev-1");
        assert_eq!(host.name, "Studio");
        assert_eq!(host.fingerprint, FP);
        assert_eq!(host.addresses, ["192.168.1.20:28655", "[fd00::2]:28655"]);
    }

    #[test]
    fn adverts_that_arent_ours_are_ignored() {
        let addrs = [ip("192.168.1.20")];
        let cases: &[&[(&str, &str)]] = &[
            &[("id", "dev-1"), ("fp", FP)],
            &[("v", "2"), ("id", "dev-1"), ("fp", FP)],
            &[("v", "1"), ("fp", FP)],
            &[("v", "1"), ("id", "has space"), ("fp", FP)],
            &[("v", "1"), ("id", "dev-1"), ("fp", "not-a-fingerprint")],
            &[("v", "1"), ("id", "dev-1")],
        ];
        for pairs in cases {
            assert_eq!(parse_advert(props(pairs), &addrs, 28655), None, "{pairs:?}");
        }
        let pairs = [("v", "1"), ("id", "dev-1"), ("fp", FP)];
        assert_eq!(parse_advert(props(&pairs), &addrs, 0), None);
        assert_eq!(parse_advert(props(&pairs), &[ip("fe80::1")], 28655), None);
        // A missing or unprintable name is just "Computer".
        let named = [("v", "1"), ("id", "dev-1"), ("fp", FP), ("n", "\u{7}")];
        assert_eq!(
            parse_advert(props(&named), &addrs, 28655).unwrap().name,
            "Computer"
        );
    }

    #[test]
    fn only_local_network_addresses_are_advertised() {
        let addrs: Vec<SocketAddr> = [
            "127.0.0.1:28655",
            "192.168.1.20:28655",
            "100.96.31.50:28655",
            "[fe80::1]:28655",
            "[fd00::2]:28655",
            "0.0.0.0:28655",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        let kept: Vec<String> = advertisable(&addrs).iter().map(|a| a.to_string()).collect();
        assert_eq!(kept, ["192.168.1.20:28655", "[fd00::2]:28655"]);
        let advert = Advert {
            device_id: "dev-1".into(),
            name: "Studio".into(),
            fingerprint: FP.into(),
        };
        let loopback = ["127.0.0.1:28655".parse().unwrap()];
        assert!(Advertiser::start(&advert, &loopback).unwrap().is_none());
    }

    #[test]
    fn the_txt_record_carries_id_name_and_fingerprint() {
        let advert = Advert {
            device_id: "0f8e4c1a-6b2d-4e8f-9a1b-2c3d4e5f6a7b".into(),
            name: "Studio".into(),
            fingerprint: FP.into(),
        };
        let info = service_info(&advert, &[ip("192.168.1.20")], 28655).unwrap();
        assert_eq!(
            info.get_fullname(),
            "halterio-0f8e4c1a-6b2._halterio._tcp.local."
        );
        let host = parse_advert(
            |key| info.get_property_val_str(key),
            &[ip("192.168.1.20")],
            info.get_port(),
        )
        .unwrap();
        assert_eq!(host.id, advert.device_id);
        assert_eq!(host.name, "Studio");
        assert_eq!(host.fingerprint, FP);
    }

    #[test]
    fn the_list_merges_instances_of_one_device_and_is_bounded() {
        let host = |id: &str, name: &str, addr: &str| NearbyHost {
            id: id.into(),
            name: name.into(),
            fingerprint: FP.into(),
            addresses: vec![addr.into()],
        };
        let mut seen = Seen::default();
        let paired = |id: &str| id.starts_with("paired-");
        assert!(seen.insert("a", host("dev-2", "Studio", "10.0.0.2:28655"), paired));
        assert!(!seen.insert("a", host("dev-2", "Studio", "10.0.0.2:28655"), paired));
        assert!(seen.insert("b", host("dev-2", "Studio", "10.0.0.3:28655"), paired));
        assert!(seen.insert("c", host("dev-1", "Attic", "10.0.0.4:28655"), paired));
        let list = seen.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Attic");
        assert_eq!(list[1].addresses.len(), 2);
        assert!(seen.remove("c"));
        assert!(!seen.remove("c"));

        for n in 0..MAX_NEARBY * 2 {
            seen.insert(
                &format!("x{n}"),
                host(&format!("d{n}"), "X", "10.0.0.9:1"),
                paired,
            );
        }
        assert_eq!(seen.hosts.len(), MAX_NEARBY);

        // Full of strangers: a paired computer still gets in, and stays.
        assert!(!seen.insert("late", host("d999", "X", "10.0.0.9:1"), paired));
        assert!(seen.insert("mine", host("paired-1", "Studio", "10.0.0.5:1"), paired));
        assert_eq!(seen.hosts.len(), MAX_NEARBY);
        assert!(seen.list().iter().any(|h| h.id == "paired-1"));
        for n in 0..MAX_NEARBY * 2 {
            seen.insert(
                &format!("p{n}"),
                host(&format!("paired-x{n}"), "X", "10.0.0.9:1"),
                paired,
            );
        }
        assert_eq!(seen.hosts.len(), MAX_NEARBY);
        assert!(seen.list().iter().any(|h| h.id == "paired-1"));
    }

    /// Needs a local-network interface and multicast:
    /// `cargo test -p halterio-remote discovery -- --ignored`.
    #[test]
    #[ignore]
    fn a_browser_finds_an_advertised_host() {
        let lan = crate::listener::local_interfaces()
            .into_iter()
            .find(|ip| crate::listener::is_lan(*ip) && ip.is_ipv4())
            .expect("a local-network IPv4 address");
        let advert = Advert {
            device_id: format!("test-{}", uuid::Uuid::new_v4()),
            name: "Discovery test".into(),
            fingerprint: FP.into(),
        };
        let browser = Browser::start("someone-else", |_| false).unwrap();
        let _advertiser = Advertiser::start(&advert, &[SocketAddr::new(lan, 40123)])
            .unwrap()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(host) = browser
                .nearby()
                .into_iter()
                .find(|h| h.id == advert.device_id)
            {
                assert_eq!(host.name, "Discovery test");
                assert_eq!(host.addresses, [format!("{lan}:40123")]);
                return;
            }
            assert!(std::time::Instant::now() < deadline, "not found");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
