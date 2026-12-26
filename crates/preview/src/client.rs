//! Who is asking the preview proxy (security audit 2026-12-05, LO-10).
//!
//! The proxy listens on loopback, where every user signed in to this computer
//! can connect. A preview that runs here they could open without it. One on
//! another of the person's computers they couldn't, so for those the program
//! that connects has to run as the same user.
//!
//! Linux keeps the user in its connection tables; Windows names the owning
//! process. macOS isn't checked: it needs a lookup of its own.

use std::net::SocketAddr;

/// Shown in place of the preview.
pub const REFUSED: &str = "This preview runs on another computer of someone else signed in here. \
     Open it from their own user account.";

/// Whether the program at `peer`, connected to the proxy at `local`, runs as
/// this user. Also when the system can't say: the lookup itself failed.
pub async fn is_this_user(local: SocketAddr, peer: SocketAddr) -> bool {
    tokio::task::spawn_blocking(move || same_user(plain(local), plain(peer)))
        .await
        .unwrap_or(false)
}

/// `::ffff:127.0.0.1` and `127.0.0.1` are one address.
fn plain(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

/// Both ends of a connection here have a row; the client's has its own
/// address first.
#[cfg(target_os = "linux")]
fn same_user(local: SocketAddr, peer: SocketAddr) -> bool {
    let tables: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .collect();
    if tables.is_empty() {
        return true;
    }
    // SAFETY: plain call.
    let own = unsafe { libc::geteuid() };
    tables
        .iter()
        .find_map(|table| owner(table, peer, local))
        // Root reads everything anyway.
        .is_some_and(|uid| uid == own || uid == 0)
}

#[cfg(windows)]
fn same_user(local: SocketAddr, peer: SocketAddr) -> bool {
    crate::discovery::windows::client_is_this_user(local, peer)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn same_user(_: SocketAddr, _: SocketAddr) -> bool {
    true
}

/// The user id in the row of a `/proc/net/tcp` table (or `tcp6`) that goes
/// `from` … `to`.
#[cfg(any(target_os = "linux", test))]
fn owner(table: &str, from: SocketAddr, to: SocketAddr) -> Option<u32> {
    table.lines().skip(1).find_map(|line| {
        let mut parts = line.split_whitespace().skip(1);
        let ends = (address(parts.next()?)?, address(parts.next()?)?);
        // After the state, the queues, the timer and the retransmits.
        (ends == (from, to)).then(|| parts.nth(4)?.parse().ok())?
    })
}

/// `0100007F:1CA3`: the address in the machine's byte order, by 32 bits.
#[cfg(any(target_os = "linux", test))]
fn address(value: &str) -> Option<SocketAddr> {
    let (host, port) = value.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let mut bytes = Vec::with_capacity(16);
    for at in (0..host.len()).step_by(8) {
        let word = u32::from_str_radix(host.get(at..at + 8)?, 16).ok()?;
        bytes.extend(word.to_ne_bytes());
    }
    let ip = match bytes.len() {
        4 => std::net::IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?),
        16 => std::net::IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?),
        _ => return None,
    };
    Some(plain(SocketAddr::new(ip, port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_of_this_user_is_recognized() {
        for ip in ["127.0.0.1", "::1"] {
            let Ok(listener) = tokio::net::TcpListener::bind((ip, 0)).await else {
                continue;
            };
            let local = listener.local_addr().unwrap();
            let client = tokio::net::TcpStream::connect(local).await.unwrap();
            let (_held, peer) = listener.accept().await.unwrap();
            assert!(is_this_user(local, peer).await, "{ip}");
            // Nobody has this connection: not taken for this user's.
            if cfg!(any(target_os = "linux", windows)) {
                let nobody = SocketAddr::new(peer.ip(), 1);
                assert!(!is_this_user(local, nobody).await, "{ip}");
            }
            drop(client);
        }
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn the_owner_of_a_connection_is_read_from_the_tables() {
        let v4 = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
             \x20  0: 0100007F:1CA3 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 100\n\
             \x20  1: 0100007F:D431 0100007F:1CA3 01 00000000:00000000 00:00000000 00000000  1001        0 101\n";
        let at = |text: &str| text.parse::<SocketAddr>().unwrap();
        let (proxy, client) = (at("127.0.0.1:7331"), at("127.0.0.1:54321"));
        assert_eq!(owner(v4, client, proxy), Some(1001));
        assert_eq!(owner(v4, proxy, client), Some(1000));
        assert_eq!(owner(v4, at("127.0.0.1:54322"), proxy), None);
        // A browser's IPv6 socket on an IPv4 address.
        let v6 = "  sl  local_address remote_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode\n\
             \x20  0: 0000000000000000FFFF00000100007F:D431 0000000000000000FFFF00000100007F:1CA3 01 \
             00000000:00000000 00:00000000 00000000  1001        0 101\n\
             \x20  1: 00000000000000000000000001000000:D432 00000000000000000000000001000000:1CA3 01 \
             00000000:00000000 00:00000000 00000000  1002        0 102\n";
        assert_eq!(owner(v6, client, proxy), Some(1001));
        assert_eq!(owner(v6, at("[::1]:54322"), at("[::1]:7331")), Some(1002));
    }
}
