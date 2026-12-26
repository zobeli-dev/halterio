//! Connection slots (design §5.1, security review R-11).
//!
//! Three limits, so no one party can fill the listener:
//!
//! - **Per address**: at most [`MAX_PER_ADDRESS`] connections from one
//!   address (one /64 for IPv6), handshakes and sessions together.
//! - **Handshakes**: at most [`MAX_HANDSHAKES`] at once, from accept to a
//!   finished handshake (and, when pairing, the answer).
//! - **Sessions**: at most [`MAX_SESSIONS`] established sessions. They don't
//!   share a pool with handshakes, so paired devices can't starve pairing
//!   or each other's reconnects.
//!
//! [`crate::host::RemoteHost`] also caps the sessions of one paired device
//! ([`MAX_SESSIONS_PER_DEVICE`]).
//!
//! **Behind a relay on this machine** (a Cloud computer's public URL: Boat's
//! HTTPS proxy connects from loopback, D-04) the socket's address is the
//! proxy's, the same for everyone. Such a connection takes a slot with no
//! address ([`Slots::try_proxied_handshake`]) and is counted against the
//! client the proxy names once the request is read ([`HandshakeSlot::rekey`]),
//! so one client's sockets can't use up the slots of everyone behind the
//! proxy. Once a resume reads the device's key, the handshake also counts
//! against that device ([`HandshakeSlot::claim`], at most
//! [`MAX_HANDSHAKES_PER_DEVICE`]), as relayed ones do.
//!
//! Connections through the account relay ([`RelaySlots`]) have pools of their
//! own, so relayed devices and the listener can't crowd each other out. They
//! have no address worth counting (every one comes from the relay), so the
//! relay counts handshakes per device instead, once the handshake has read
//! the device's key: [`MAX_RELAY_HANDSHAKES_PER_DEVICE`].

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

/// Connections from one address (one /64 for IPv6).
pub const MAX_PER_ADDRESS: usize = 4;
/// Connections still in their handshake.
pub const MAX_HANDSHAKES: usize = 8;
/// Listener handshakes of one device at once, counted from when its key is
/// read.
pub const MAX_HANDSHAKES_PER_DEVICE: usize = 2;
/// Established sessions.
pub const MAX_SESSIONS: usize = 16;
/// Sessions of one paired device. A new one closes its oldest.
pub const MAX_SESSIONS_PER_DEVICE: usize = 4;
/// Relayed connections still in their handshake.
pub const MAX_RELAY_HANDSHAKES: usize = 8;
/// Relayed handshakes of one device at once, counted from when its key is
/// read.
pub const MAX_RELAY_HANDSHAKES_PER_DEVICE: usize = 2;
/// Established relayed sessions.
pub const MAX_RELAY_SESSIONS: usize = MAX_SESSIONS;

/// Which limit refused a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Full {
    #[error("too many connections from this address")]
    Address,
    #[error("too many handshakes in progress")]
    Handshakes,
    #[error("too many sessions")]
    Sessions,
    #[error("too many handshakes from this device")]
    Device,
}

/// The listener's slot counts. Clones share them.
#[derive(Clone, Debug, Default)]
pub struct Slots(Arc<Mutex<Counts>>);

#[derive(Debug, Default)]
struct Counts {
    handshakes: usize,
    sessions: usize,
    addrs: HashMap<IpAddr, usize>,
    /// Handshakes per device, once their key is read.
    devices: HashMap<String, usize>,
}

impl Counts {
    fn release_addr(&mut self, addr: Option<IpAddr>) {
        let Some(addr) = addr else { return };
        if let Some(count) = self.addrs.get_mut(&addr) {
            *count -= 1;
            if *count == 0 {
                self.addrs.remove(&addr);
            }
        }
    }

    fn release_device(&mut self, device: Option<String>) {
        let Some(device) = device else { return };
        if let Some(count) = self.devices.get_mut(&device) {
            *count -= 1;
            if *count == 0 {
                self.devices.remove(&device);
            }
        }
    }
}

impl Slots {
    pub fn new() -> Slots {
        Slots::default()
    }

    /// A slot for a new connection from `ip`, until its handshake ends.
    pub fn try_handshake(&self, ip: IpAddr) -> Result<HandshakeSlot, Full> {
        let addr = crate::listener::peer_key(ip);
        let mut counts = self.0.lock().unwrap();
        if counts.addrs.get(&addr).copied().unwrap_or(0) >= MAX_PER_ADDRESS {
            return Err(Full::Address);
        }
        if counts.handshakes >= MAX_HANDSHAKES {
            return Err(Full::Handshakes);
        }
        counts.handshakes += 1;
        *counts.addrs.entry(addr).or_default() += 1;
        Ok(HandshakeSlot {
            slots: self.clone(),
            addr: Some(addr),
            device: None,
            moved: false,
        })
    }

    /// A slot for a connection from a relay on this machine (loopback),
    /// which may carry anyone: it counts against no address until the
    /// request names its client ([`HandshakeSlot::rekey`]).
    pub fn try_proxied_handshake(&self) -> Result<HandshakeSlot, Full> {
        let mut counts = self.0.lock().unwrap();
        if counts.handshakes >= MAX_HANDSHAKES {
            return Err(Full::Handshakes);
        }
        counts.handshakes += 1;
        Ok(HandshakeSlot {
            slots: self.clone(),
            addr: None,
            device: None,
            moved: false,
        })
    }

    /// (handshakes, sessions, addresses tracked, devices in a handshake).
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let counts = self.0.lock().unwrap();
        (
            counts.handshakes,
            counts.sessions,
            counts.addrs.len(),
            counts.devices.len(),
        )
    }
}

/// A connection in its handshake. Dropping it frees the slot.
#[derive(Debug)]
pub struct HandshakeSlot {
    slots: Slots,
    /// The address it counts against; none yet for a proxied connection.
    addr: Option<IpAddr>,
    /// The device whose key the handshake read, counted against it.
    device: Option<String>,
    /// Became a session, which took over the address slot.
    moved: bool,
}

impl HandshakeSlot {
    /// Count this connection against `ip` (one /64 for IPv6) instead of
    /// the address it came in under: the client a relay on this machine
    /// forwards for. [`Full::Address`] when that client already holds
    /// [`MAX_PER_ADDRESS`]; the slot then still counts as it did, and the
    /// connection must close.
    pub fn rekey(&mut self, ip: IpAddr) -> Result<(), Full> {
        let addr = crate::listener::peer_key(ip);
        if self.addr == Some(addr) {
            return Ok(());
        }
        let mut counts = self.slots.0.lock().unwrap();
        if counts.addrs.get(&addr).copied().unwrap_or(0) >= MAX_PER_ADDRESS {
            return Err(Full::Address);
        }
        counts.release_addr(self.addr.take());
        *counts.addrs.entry(addr).or_default() += 1;
        self.addr = Some(addr);
        Ok(())
    }

    /// The handshake read `device_id`'s key: count it against that device.
    /// [`Full::Device`] when it already has [`MAX_HANDSHAKES_PER_DEVICE`]
    /// in flight.
    pub fn claim(&mut self, device_id: &str) -> Result<(), Full> {
        if self.device.as_deref() == Some(device_id) {
            return Ok(());
        }
        let mut counts = self.slots.0.lock().unwrap();
        counts.release_device(self.device.take());
        let held = counts.devices.entry(device_id.to_string()).or_default();
        if *held >= MAX_HANDSHAKES_PER_DEVICE {
            return Err(Full::Device);
        }
        *held += 1;
        self.device = Some(device_id.to_string());
        Ok(())
    }

    /// The handshake finished: move to the session pool. On
    /// [`Full::Sessions`] the slot is gone and the connection must close.
    pub fn into_session(mut self) -> Result<SessionSlot, Full> {
        {
            let mut counts = self.slots.0.lock().unwrap();
            if counts.sessions >= MAX_SESSIONS {
                return Err(Full::Sessions);
            }
            counts.sessions += 1;
            counts.handshakes -= 1;
            counts.release_device(self.device.take());
        }
        self.moved = true;
        Ok(SessionSlot {
            slots: self.slots.clone(),
            addr: self.addr.take(),
        })
    }
}

impl Drop for HandshakeSlot {
    fn drop(&mut self) {
        if self.moved {
            return;
        }
        let mut counts = self.slots.0.lock().unwrap();
        counts.handshakes -= 1;
        counts.release_addr(self.addr.take());
        counts.release_device(self.device.take());
    }
}

/// An established session. Dropping it frees the slot.
#[derive(Debug)]
pub struct SessionSlot {
    slots: Slots,
    addr: Option<IpAddr>,
}

impl Drop for SessionSlot {
    fn drop(&mut self) {
        let mut counts = self.slots.0.lock().unwrap();
        counts.sessions -= 1;
        counts.release_addr(self.addr.take());
    }
}

/// The account relay's slot counts. Clones share them.
#[derive(Clone, Debug, Default)]
pub struct RelaySlots(Arc<Mutex<RelayCounts>>);

#[derive(Debug, Default)]
struct RelayCounts {
    handshakes: usize,
    sessions: usize,
    /// Handshakes per device, once their key is read.
    devices: HashMap<String, usize>,
}

impl RelayCounts {
    fn release_device(&mut self, device: &str) {
        if let Some(count) = self.devices.get_mut(device) {
            *count -= 1;
            if *count == 0 {
                self.devices.remove(device);
            }
        }
    }
}

impl RelaySlots {
    pub fn new() -> RelaySlots {
        RelaySlots::default()
    }

    /// A slot for a new relayed conn, until its handshake ends.
    pub fn try_handshake(&self) -> Result<RelayHandshakeSlot, Full> {
        let mut counts = self.0.lock().unwrap();
        if counts.handshakes >= MAX_RELAY_HANDSHAKES {
            return Err(Full::Handshakes);
        }
        counts.handshakes += 1;
        Ok(RelayHandshakeSlot {
            slots: self.clone(),
            device: None,
            moved: false,
        })
    }

    /// (handshakes, sessions, devices in a handshake).
    pub fn counts(&self) -> (usize, usize, usize) {
        let counts = self.0.lock().unwrap();
        (counts.handshakes, counts.sessions, counts.devices.len())
    }
}

/// A relayed conn in its handshake. Dropping it frees the slot.
#[derive(Debug)]
pub struct RelayHandshakeSlot {
    slots: RelaySlots,
    /// The device whose key the handshake read, counted against it.
    device: Option<String>,
    moved: bool,
}

impl RelayHandshakeSlot {
    /// The handshake read `device_id`'s key: count it against that device.
    /// [`Full::Device`] when it already has
    /// [`MAX_RELAY_HANDSHAKES_PER_DEVICE`] in flight.
    pub fn claim(&mut self, device_id: &str) -> Result<(), Full> {
        if self.device.as_deref() == Some(device_id) {
            return Ok(());
        }
        let mut counts = self.slots.0.lock().unwrap();
        if let Some(old) = self.device.take() {
            counts.release_device(&old);
        }
        let held = counts.devices.entry(device_id.to_string()).or_default();
        if *held >= MAX_RELAY_HANDSHAKES_PER_DEVICE {
            return Err(Full::Device);
        }
        *held += 1;
        self.device = Some(device_id.to_string());
        Ok(())
    }

    /// The handshake finished: move to the session pool. On
    /// [`Full::Sessions`] the slot is gone and the conn must close.
    pub fn into_session(mut self) -> Result<RelaySessionSlot, Full> {
        {
            let mut counts = self.slots.0.lock().unwrap();
            if counts.sessions >= MAX_RELAY_SESSIONS {
                return Err(Full::Sessions);
            }
            counts.sessions += 1;
            counts.handshakes -= 1;
            if let Some(device) = self.device.take() {
                counts.release_device(&device);
            }
        }
        self.moved = true;
        Ok(RelaySessionSlot {
            slots: self.slots.clone(),
        })
    }
}

impl Drop for RelayHandshakeSlot {
    fn drop(&mut self) {
        if self.moved {
            return;
        }
        let mut counts = self.slots.0.lock().unwrap();
        counts.handshakes -= 1;
        if let Some(device) = self.device.take() {
            counts.release_device(&device);
        }
    }
}

/// An established relayed session. Dropping it frees the slot.
#[derive(Debug)]
pub struct RelaySessionSlot {
    slots: RelaySlots,
}

impl Drop for RelaySessionSlot {
    fn drop(&mut self) {
        self.slots.0.lock().unwrap().sessions -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn one_address_gets_at_most_four_connections() {
        let slots = Slots::new();
        let mut held: Vec<_> = (0..MAX_PER_ADDRESS)
            .map(|_| slots.try_handshake(ip("192.168.1.50")).unwrap())
            .collect();
        assert_eq!(
            slots.try_handshake(ip("192.168.1.50")).err(),
            Some(Full::Address)
        );
        // Another address still gets in.
        assert!(slots.try_handshake(ip("192.168.1.51")).is_ok());
        // Sessions count against the address too.
        let session = held.pop().unwrap().into_session().unwrap();
        assert_eq!(
            slots.try_handshake(ip("192.168.1.50")).err(),
            Some(Full::Address)
        );
        drop(session);
        assert!(slots.try_handshake(ip("192.168.1.50")).is_ok());
    }

    #[test]
    fn ipv6_addresses_share_their_slash_64() {
        let slots = Slots::new();
        let _held: Vec<_> = (1..=MAX_PER_ADDRESS)
            .map(|i| {
                slots
                    .try_handshake(ip(&format!("fd12:0:0:1::{i}")))
                    .unwrap()
            })
            .collect();
        assert_eq!(
            slots.try_handshake(ip("fd12:0:0:1::ffff")).err(),
            Some(Full::Address)
        );
        assert!(slots.try_handshake(ip("fd12:0:0:2::1")).is_ok());
    }

    #[test]
    fn handshakes_have_their_own_pool() {
        let slots = Slots::new();
        let held: Vec<_> = (0..MAX_HANDSHAKES)
            .map(|i| slots.try_handshake(ip(&format!("10.0.0.{i}"))).unwrap())
            .collect();
        assert_eq!(
            slots.try_handshake(ip("10.0.1.1")).err(),
            Some(Full::Handshakes)
        );
        // Finishing handshakes frees handshake slots.
        let _sessions: Vec<_> = held
            .into_iter()
            .map(|slot| slot.into_session().unwrap())
            .collect();
        assert!(slots.try_handshake(ip("10.0.1.1")).is_ok());
    }

    #[test]
    fn full_sessions_dont_block_handshakes() {
        let slots = Slots::new();
        let mut sessions = Vec::new();
        for i in 0..MAX_SESSIONS {
            let slot = slots.try_handshake(ip(&format!("10.0.0.{i}"))).unwrap();
            sessions.push(slot.into_session().unwrap());
        }
        // Pairing a new device still works...
        let extra = slots.try_handshake(ip("10.0.1.1")).unwrap();
        // ...but a 17th session doesn't start, and its slot is freed.
        assert_eq!(extra.into_session().err(), Some(Full::Sessions));
        assert_eq!(slots.counts(), (0, MAX_SESSIONS, MAX_SESSIONS, 0));
    }

    #[test]
    fn dropping_slots_frees_everything() {
        let slots = Slots::new();
        let a = slots.try_handshake(ip("10.0.0.1")).unwrap();
        let b = slots
            .try_handshake(ip("10.0.0.2"))
            .unwrap()
            .into_session()
            .unwrap();
        assert_eq!(slots.counts(), (1, 1, 2, 0));
        drop(a);
        drop(b);
        assert_eq!(slots.counts(), (0, 0, 0, 0));
    }

    #[test]
    fn proxied_connections_count_against_the_client_they_name() {
        let slots = Slots::new();
        // One client behind the proxy holds its four...
        let mut held: Vec<_> = (0..MAX_PER_ADDRESS)
            .map(|_| {
                let mut slot = slots.try_proxied_handshake().unwrap();
                slot.rekey(ip("203.0.113.7")).unwrap();
                slot
            })
            .collect();
        // ...a fifth from it is refused once the request names it...
        let mut fifth = slots.try_proxied_handshake().unwrap();
        assert_eq!(fifth.rekey(ip("203.0.113.7")), Err(Full::Address));
        drop(fifth);
        // ...and everyone else behind the same proxy still gets in.
        let mut other = slots.try_proxied_handshake().unwrap();
        other.rekey(ip("198.51.100.9")).unwrap();
        assert_eq!(slots.counts(), (MAX_PER_ADDRESS + 1, 0, 2, 0));
        // A session keeps counting against the client.
        let session = held.pop().unwrap().into_session().unwrap();
        let mut again = slots.try_proxied_handshake().unwrap();
        assert_eq!(again.rekey(ip("203.0.113.7")), Err(Full::Address));
        drop((again, held, other, session));
        assert_eq!(slots.counts(), (0, 0, 0, 0));
    }

    #[test]
    fn a_device_gets_two_listener_handshakes_at_once() {
        let slots = Slots::new();
        let mut a = slots.try_handshake(ip("10.0.0.1")).unwrap();
        let mut b = slots.try_handshake(ip("10.0.0.2")).unwrap();
        let mut c = slots.try_handshake(ip("10.0.0.3")).unwrap();
        a.claim("phone").unwrap();
        b.claim("phone").unwrap();
        assert_eq!(c.claim("phone"), Err(Full::Device));
        c.claim("laptop").unwrap();
        let session = a.into_session().unwrap();
        let mut d = slots.try_handshake(ip("10.0.0.4")).unwrap();
        d.claim("phone").unwrap();
        drop((b, c, d, session));
        assert_eq!(slots.counts(), (0, 0, 0, 0));
    }

    #[test]
    fn relayed_handshakes_have_their_own_pool_and_a_share_per_device() {
        let relay = RelaySlots::new();
        let listener = Slots::new();
        let mut held: Vec<_> = (0..MAX_RELAY_HANDSHAKES)
            .map(|_| relay.try_handshake().unwrap())
            .collect();
        assert_eq!(relay.try_handshake().err(), Some(Full::Handshakes));
        // The listener's pool is untouched.
        assert!(listener.try_handshake(ip("10.0.0.1")).is_ok());

        // One device gets two at once; a third of its own is refused, and
        // another device still gets in.
        held[0].claim("phone").unwrap();
        held[1].claim("phone").unwrap();
        assert_eq!(held[2].claim("phone"), Err(Full::Device));
        held[3].claim("laptop").unwrap();
        assert_eq!(relay.counts(), (MAX_RELAY_HANDSHAKES, 0, 2));

        // A finished handshake gives its device's share back.
        let session = held.remove(0).into_session().unwrap();
        held[1].claim("phone").unwrap();
        assert_eq!(relay.counts(), (MAX_RELAY_HANDSHAKES - 1, 1, 2));
        drop(held);
        drop(session);
        assert_eq!(relay.counts(), (0, 0, 0));
    }

    #[test]
    fn relayed_sessions_are_capped() {
        let relay = RelaySlots::new();
        let sessions: Vec<_> = (0..MAX_RELAY_SESSIONS)
            .map(|_| relay.try_handshake().unwrap().into_session().unwrap())
            .collect();
        let extra = relay.try_handshake().unwrap();
        assert_eq!(extra.into_session().err(), Some(Full::Sessions));
        assert_eq!(relay.counts(), (0, MAX_RELAY_SESSIONS, 0));
        drop(sessions);
        assert_eq!(relay.counts(), (0, 0, 0));
    }
}
