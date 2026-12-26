//! The Direct Link listener (design §5.1): which addresses it binds, the
//! per-address rate limit, and the accept loop with its connection caps
//! ([`crate::slots`]).
//!
//! The listener only gates sockets. What happens on a connection is
//! [`crate::host::RemoteHost::serve`].

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tokio::net::TcpListener;
use tokio::time::Instant;

use crate::host::RemoteHost;

/// The default Direct Link port. The local IPC port is 28654.
pub const DEFAULT_PORT: u16 = 28655;
/// From accept to a finished handshake (and, when pairing, the request).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Failed handshakes an address may have within [`FAILURE_WINDOW`]...
pub const MAX_FAILURES: usize = 5;
pub const FAILURE_WINDOW: Duration = Duration::from_secs(60);
/// ...before it is refused for this long.
pub const BLOCK_FOR: Duration = Duration::from_secs(15 * 60);
/// Addresses the limiter remembers before it drops quiet ones.
const MAX_TRACKED: usize = 4096;

/// Which local addresses the listener binds (design §5.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BindMode {
    /// Private interface addresses: RFC 1918 and IPv6 ULA, tailnet excluded.
    #[default]
    Lan,
    /// Tailscale / Headscale addresses: `100.64.0.0/10`, `fd7a:115c:a1e0::/48`.
    Tailnet,
    /// Every interface. The UI asks before choosing it.
    All,
    /// One address.
    Ip(IpAddr),
}

impl BindMode {
    /// The addresses to bind out of this machine's interface addresses.
    pub fn select(self, interfaces: &[IpAddr]) -> Vec<IpAddr> {
        match self {
            BindMode::Lan => interfaces
                .iter()
                .copied()
                .filter(|ip| is_lan(*ip))
                .collect(),
            BindMode::Tailnet => interfaces
                .iter()
                .copied()
                .filter(|ip| is_tailnet(*ip))
                .collect(),
            BindMode::All => vec![
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            ],
            BindMode::Ip(ip) => vec![ip],
        }
    }
}

impl BindMode {
    /// Whether this binds every interface: `all`, or an explicit `0.0.0.0` or
    /// `::`. The UI and CLI ask before choosing either (design §5.1).
    pub fn is_wildcard(self) -> bool {
        match self {
            BindMode::All => true,
            BindMode::Ip(ip) => ip.is_unspecified(),
            BindMode::Lan | BindMode::Tailnet => false,
        }
    }
}

impl fmt::Display for BindMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindMode::Lan => f.write_str("lan"),
            BindMode::Tailnet => f.write_str("tailnet"),
            BindMode::All => f.write_str("all"),
            BindMode::Ip(ip) => ip.fmt(f),
        }
    }
}

impl FromStr for BindMode {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "lan" => Ok(BindMode::Lan),
            "tailnet" => Ok(BindMode::Tailnet),
            "all" => Ok(BindMode::All),
            other => other.parse().map(BindMode::Ip).map_err(|_| {
                format!("bind must be lan, tailnet, all or an IP address, not {other:?}")
            }),
        }
    }
}

impl Serialize for BindMode {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for BindMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// RFC 1918 or IPv6 ULA, minus the tailnet range.
pub fn is_lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00 && !is_tailnet(ip),
    }
}

/// Tailscale's CGNAT range or its IPv6 ULA prefix.
pub fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (b & 0xc0) == 64
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// This machine's interface addresses, loopback excluded.
pub fn local_interfaces() -> Vec<IpAddr> {
    match if_addrs::get_if_addrs() {
        Ok(interfaces) => interfaces
            .into_iter()
            .map(|interface| interface.ip())
            .filter(|ip| !ip.is_loopback())
            .collect(),
        Err(err) => {
            tracing::warn!(error = %err, "remote: listing network interfaces failed");
            Vec::new()
        }
    }
}

/// Failed handshakes per address. IPv6 peers are keyed by their /64, so
/// rotating addresses within one network doesn't reset the count.
#[derive(Debug, Default)]
pub struct RateLimiter {
    peers: HashMap<IpAddr, Peer>,
}

#[derive(Debug, Default)]
struct Peer {
    failures: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `ip` is refused right now.
    pub fn is_blocked(&self, ip: IpAddr, now: Instant) -> bool {
        self.peers
            .get(&peer_key(ip))
            .and_then(|peer| peer.blocked_until)
            .is_some_and(|until| now < until)
    }

    /// Count a failed handshake from `ip`; returns true when that blocks it.
    /// It never remembers more than [`MAX_TRACKED`] addresses (R-14): past
    /// that, quiet ones go first, then the one whose last failure (or block)
    /// is oldest.
    pub fn record_failure(&mut self, ip: IpAddr, now: Instant) -> bool {
        let key = peer_key(ip);
        if self.peers.len() >= MAX_TRACKED && !self.peers.contains_key(&key) {
            self.forget_quiet(now);
            if self.peers.len() >= MAX_TRACKED {
                self.forget_oldest();
            }
        }
        let peer = self.peers.entry(key).or_default();
        while peer
            .failures
            .front()
            .is_some_and(|at| now.duration_since(*at) >= FAILURE_WINDOW)
        {
            peer.failures.pop_front();
        }
        peer.failures.push_back(now);
        if peer.failures.len() >= MAX_FAILURES {
            peer.failures.clear();
            peer.blocked_until = Some(now + BLOCK_FOR);
            return true;
        }
        false
    }

    /// Drop the eighth of the addresses seen longest ago: blocks that end
    /// first, then the oldest last failures.
    fn forget_oldest(&mut self) {
        let mut seen: Vec<(Option<Instant>, IpAddr)> = self
            .peers
            .iter()
            .map(|(addr, peer)| (peer.blocked_until.or(peer.failures.back().copied()), *addr))
            .collect();
        seen.sort_unstable();
        for (_, addr) in seen.into_iter().take((MAX_TRACKED / 8).max(1)) {
            self.peers.remove(&addr);
        }
    }

    /// Drop addresses with no recent failure and no block.
    fn forget_quiet(&mut self, now: Instant) {
        self.peers.retain(|_, peer| {
            peer.blocked_until.is_some_and(|until| now < until)
                || peer
                    .failures
                    .back()
                    .is_some_and(|at| now.duration_since(*at) < FAILURE_WINDOW)
        });
    }
}

/// What limits count `ip` as: IPv4-mapped addresses as IPv4, IPv6 by /64.
pub(crate) fn peer_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

/// A running listener. [`Listener::shutdown`] (or dropping it) stops
/// accepting; connections already served keep going until
/// [`RemoteHost::disconnect_all`].
pub struct Listener {
    addrs: Vec<SocketAddr>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Listener {
    /// Bind every address `mode` selects on `port` (0 picks a free port, the
    /// same one on every address when possible) and start accepting.
    pub async fn start(
        host: Arc<RemoteHost>,
        mode: BindMode,
        port: u16,
    ) -> std::io::Result<Listener> {
        let ips = mode.select(&local_interfaces());
        Self::start_on(host, &ips, port).await
    }

    /// [`Listener::start`] on explicit addresses.
    pub async fn start_on(
        host: Arc<RemoteHost>,
        ips: &[IpAddr],
        port: u16,
    ) -> std::io::Result<Listener> {
        let mut sockets = Vec::new();
        let mut port = port;
        let mut last_err = None;
        for ip in ips {
            match TcpListener::bind((*ip, port)).await {
                Ok(socket) => {
                    if port == 0 {
                        port = socket.local_addr()?.port();
                    }
                    sockets.push(socket);
                }
                // `::` may already cover IPv4 (dual-stack), so `0.0.0.0`
                // after it can fail; keep whatever did bind.
                Err(err) => {
                    tracing::warn!(%ip, port, error = %err, "remote: bind failed");
                    last_err = Some(err);
                }
            }
        }
        if sockets.is_empty() {
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    "no network interface matches the bind mode",
                )
            }));
        }
        let addrs = sockets
            .iter()
            .map(|s| s.local_addr())
            .collect::<std::io::Result<Vec<_>>>()?;
        let tasks = sockets
            .into_iter()
            .map(|socket| tokio::spawn(accept_loop(socket, host.clone())))
            .collect();
        tracing::info!(?addrs, "remote: Direct Link listening");
        Ok(Listener { addrs, tasks })
    }

    /// The bound addresses.
    pub fn addrs(&self) -> &[SocketAddr] {
        &self.addrs
    }

    pub fn port(&self) -> u16 {
        self.addrs.first().map_or(0, |a| a.port())
    }

    /// Stop accepting and wait until the sockets are closed, so the port can
    /// be bound again right away. Dropping only schedules that.
    pub async fn shutdown(mut self) {
        let tasks = std::mem::take(&mut self.tasks);
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
    }

    /// `host:port` candidates for a pairing offer: the bound addresses, with
    /// a wildcard bind expanded to this machine's interface addresses.
    pub fn advertised(&self) -> Vec<String> {
        self.advertised_addrs()
            .iter()
            .map(SocketAddr::to_string)
            .collect()
    }

    /// [`Listener::advertised`], as socket addresses.
    pub fn advertised_addrs(&self) -> Vec<SocketAddr> {
        advertised(&self.addrs, &local_interfaces())
    }
}

fn advertised(bound: &[SocketAddr], interfaces: &[IpAddr]) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for addr in bound {
        let candidates: Vec<IpAddr> = if addr.ip().is_unspecified() {
            interfaces
                .iter()
                .copied()
                .filter(|ip| ip.is_ipv4() == addr.is_ipv4() && !is_link_local(*ip))
                .collect()
        } else {
            vec![addr.ip()]
        };
        for ip in candidates {
            let candidate = SocketAddr::new(ip, addr.port());
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    // IPv4 first: the likelier route on a home network.
    out.sort_by_key(|a| a.is_ipv6());
    out.truncate(crate::offer::MAX_ADDRS);
    out
}

/// A link-local address needs a zone id no other device can use.
fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

async fn accept_loop(socket: TcpListener, host: Arc<RemoteHost>) {
    loop {
        let (stream, peer) = match socket.accept().await {
            Ok(accepted) => accepted,
            Err(err) => {
                tracing::warn!(error = %err, "remote: accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // A loopback peer may be a relay for many clients: each is checked
        // once its request names it (`RemoteHost::serve`).
        if !peer.ip().is_loopback() && host.is_blocked(peer.ip()) {
            tracing::debug!(%peer, "remote: refusing a rate-limited address");
            continue;
        }
        // A relay on this machine carries many clients: its connections
        // count against the client it names, once the request is read
        // (`HandshakeSlot::rekey`, D-04).
        let slot = if peer.ip().is_loopback() {
            host.slots().try_proxied_handshake()
        } else {
            host.slots().try_handshake(peer.ip())
        };
        let slot = match slot {
            Ok(slot) => slot,
            Err(full) => {
                tracing::warn!(%peer, %full, "remote: refusing a connection");
                continue;
            }
        };
        let host = host.clone();
        tokio::spawn(async move { host.serve(stream, peer, slot).await });
    }
}

/// The shared limiter a [`RemoteHost`] keeps.
pub(crate) type SharedLimiter = Mutex<RateLimiter>;

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn bind_modes_pick_the_right_interfaces() {
        let interfaces = [
            ip("192.168.1.20"),
            ip("10.0.0.5"),
            ip("172.20.1.1"),
            ip("100.101.102.103"),
            ip("203.0.113.9"),
            ip("fd12:3456::1"),
            ip("fd7a:115c:a1e0::42"),
            ip("2001:db8::1"),
            ip("fe80::1"),
        ];
        assert_eq!(
            BindMode::Lan.select(&interfaces),
            [
                ip("192.168.1.20"),
                ip("10.0.0.5"),
                ip("172.20.1.1"),
                ip("fd12:3456::1")
            ]
        );
        assert_eq!(
            BindMode::Tailnet.select(&interfaces),
            [ip("100.101.102.103"), ip("fd7a:115c:a1e0::42")]
        );
        assert_eq!(BindMode::All.select(&interfaces), [ip("0.0.0.0"), ip("::")]);
        assert_eq!(
            BindMode::Ip(ip("203.0.113.9")).select(&interfaces),
            [ip("203.0.113.9")]
        );
        // 100.64/10 ends at 100.127.255.255.
        assert!(!is_tailnet(ip("100.128.0.1")));
        assert!(!is_tailnet(ip("100.63.255.255")));
        assert!(!is_lan(ip("172.32.0.1")));
    }

    #[test]
    fn wildcard_binds_advertise_interface_addresses() {
        let interfaces = [
            ip("fd12::1"),
            ip("192.168.1.20"),
            ip("fe80::1"),
            ip("169.254.3.3"),
            ip("100.101.102.103"),
        ];
        let bound: [SocketAddr; 2] = [
            "0.0.0.0:28655".parse().unwrap(),
            "[::]:28655".parse().unwrap(),
        ];
        let strings = |addrs: Vec<SocketAddr>| -> Vec<String> {
            addrs.iter().map(SocketAddr::to_string).collect()
        };
        assert_eq!(
            strings(advertised(&bound, &interfaces)),
            [
                "192.168.1.20:28655",
                "100.101.102.103:28655",
                "[fd12::1]:28655"
            ]
        );
        let bound: [SocketAddr; 1] = ["192.168.1.20:4000".parse().unwrap()];
        assert_eq!(
            strings(advertised(&bound, &interfaces)),
            ["192.168.1.20:4000"]
        );
    }

    #[test]
    fn bind_modes_round_trip_as_strings() {
        for (text, mode) in [
            ("lan", BindMode::Lan),
            ("tailnet", BindMode::Tailnet),
            ("all", BindMode::All),
            ("192.168.1.20", BindMode::Ip(ip("192.168.1.20"))),
            ("fd12::1", BindMode::Ip(ip("fd12::1"))),
        ] {
            assert_eq!(text.parse::<BindMode>().unwrap(), mode);
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            assert_eq!(serde_json::from_str::<BindMode>(&json).unwrap(), mode);
        }
        assert!("everywhere".parse::<BindMode>().is_err());
        for (text, wildcard) in [
            ("all", true),
            ("0.0.0.0", true),
            ("::", true),
            ("lan", false),
            ("tailnet", false),
            ("192.168.1.20", false),
        ] {
            assert_eq!(
                text.parse::<BindMode>().unwrap().is_wildcard(),
                wildcard,
                "{text}"
            );
        }
        assert!(serde_json::from_str::<BindMode>("\"\"").is_err());
    }

    #[test]
    fn five_failures_in_a_minute_block_for_fifteen() {
        let mut limiter = RateLimiter::new();
        let start = Instant::now();
        let peer = ip("192.168.1.50");
        for i in 0..4 {
            assert!(!limiter.record_failure(peer, start + Duration::from_secs(i)));
        }
        assert!(!limiter.is_blocked(peer, start + Duration::from_secs(4)));
        assert!(limiter.record_failure(peer, start + Duration::from_secs(5)));
        assert!(limiter.is_blocked(peer, start + Duration::from_secs(6)));
        assert!(limiter.is_blocked(peer, start + Duration::from_secs(5 + 899)));
        assert!(!limiter.is_blocked(peer, start + Duration::from_secs(5 + 900)));
        assert!(!limiter.is_blocked(ip("192.168.1.51"), start));
    }

    #[test]
    fn failures_outside_the_window_are_forgotten() {
        let mut limiter = RateLimiter::new();
        let start = Instant::now();
        let peer = ip("10.0.0.9");
        for i in 0..20 {
            // One failure every 15 s: never five within a minute.
            assert!(!limiter.record_failure(peer, start + Duration::from_secs(15 * i)));
        }
        assert!(!limiter.is_blocked(peer, start + Duration::from_secs(300)));
    }

    #[test]
    fn ipv6_peers_share_their_slash_64() {
        let mut limiter = RateLimiter::new();
        let now = Instant::now();
        for i in 1..=5u16 {
            let addr = IpAddr::V6(Ipv6Addr::new(0xfd12, 0, 0, 1, 0, 0, 0, i));
            limiter.record_failure(addr, now);
        }
        assert!(limiter.is_blocked(ip("fd12:0:0:1::ffff"), now));
        assert!(!limiter.is_blocked(ip("fd12:0:0:2::1"), now));
        // An IPv4-mapped peer counts as its IPv4 address.
        for _ in 0..5 {
            limiter.record_failure(ip("::ffff:192.168.1.7"), now);
        }
        assert!(limiter.is_blocked(ip("192.168.1.7"), now));
    }

    #[test]
    fn the_limiter_stays_bounded() {
        let mut limiter = RateLimiter::new();
        let start = Instant::now();
        for i in 0..MAX_TRACKED as u32 {
            limiter.record_failure(IpAddr::V4(Ipv4Addr::from(i)), start);
        }
        let later = start + FAILURE_WINDOW;
        limiter.record_failure(ip("192.168.9.9"), later);
        assert_eq!(limiter.peers.len(), 1);
    }

    #[test]
    fn a_flood_of_new_addresses_cant_grow_the_limiter() {
        // R-14: every address failing within the window used to be kept.
        let mut limiter = RateLimiter::new();
        let start = Instant::now();
        let blocked = ip("192.168.9.9");
        for i in 0..MAX_FAILURES as u64 {
            limiter.record_failure(blocked, start + Duration::from_millis(i));
        }
        assert!(limiter.is_blocked(blocked, start));
        for i in 0..(2 * MAX_TRACKED) as u32 {
            let now = start + Duration::from_millis(10 + u64::from(i));
            limiter.record_failure(IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + i)), now);
            assert!(limiter.peers.len() <= MAX_TRACKED);
        }
        // The newest stay counted.
        let last = IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + 2 * MAX_TRACKED as u32 - 1));
        assert!(limiter.peers.contains_key(&last));
    }
}
