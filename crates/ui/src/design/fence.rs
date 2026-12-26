//! The port behind a page's dead proxy (docs/design/inline-html.md §5).
//!
//! The proxy has to be dead, and a port number that merely has nothing on it
//! isn't: any process of this user can bind the wildcard address on any port,
//! low ones included, then read what the proxy sends. So the app holds the
//! port itself, on `127.0.0.1`, which a wildcard listener can't take from it,
//! and it holds it for as long as the app runs, past every page's data store.
//!
//! Only a page should ever arrive, and only if it got past both fences inside
//! WebContent. But anything local can connect: T3 Code and the Dev engine probe
//! listeners, and a user can connect in a loop. So what counts is a client that
//! speaks SOCKS, whose first byte is 5. Everything is dropped without an answer,
//! which fails a load at once where silence would stall it, and the log is
//! limited, so a flood can't rotate away the first line, the one that matters.

use std::{
    collections::VecDeque,
    io::{ErrorKind, Read},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// A SOCKS client's first byte.
const SOCKS: u8 = 5;
/// A client that says nothing for this long is dropped, uncounted.
const SILENCE: Duration = Duration::from_millis(200);
/// Clients waiting for their first byte. A silent crowd can't grow past this.
const MAX_WAITING: usize = 16;
/// How often the first bytes are looked for while any client is waiting.
const POLL: Duration = Duration::from_millis(5);
/// After the first connection, the log says so at most this often.
const LOG_EVERY: Duration = Duration::from_secs(60);

static PORT: OnceLock<Option<u16>> = OnceLock::new();
static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

/// The fence's port, bound on first use. `None` if it couldn't be, and no page
/// may run then: a proxy pointed at a port nobody holds is what this replaces.
pub(super) fn port() -> Option<u16> {
    *PORT.get_or_init(|| {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        // Leaked, so a panic in the thread can't free the port while `PORT`
        // still names it: connections would stall, and no rival could take it.
        let listener: &'static TcpListener = Box::leak(Box::new(listener));
        std::thread::Builder::new()
            .name("page-fence".into())
            .spawn(move || drop_connections(listener))
            .ok()?;
        Some(port)
    })
}

/// SOCKS clients the fence has seen since the app started.
pub fn connections() -> usize {
    CONNECTIONS.load(Ordering::Relaxed)
}

/// Runs for as long as the app does, on one thread, so a silent client can't
/// hold up the next one or pile threads up. It blocks while nobody is waiting.
fn drop_connections(listener: &'static TcpListener) {
    let mut waiting: VecDeque<(TcpStream, SocketAddr, Instant)> = VecDeque::new();
    let mut log = Log::default();
    loop {
        if listener.set_nonblocking(!waiting.is_empty()).is_err() {
            std::thread::sleep(POLL);
            continue;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                if stream.set_nonblocking(true).is_ok() {
                    if waiting.len() == MAX_WAITING {
                        waiting.pop_front();
                    }
                    waiting.push_back((stream, peer, Instant::now()));
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => std::thread::sleep(POLL),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        waiting.retain_mut(|(stream, peer, since)| match first_byte(stream) {
            First::Byte(SOCKS) => {
                log.socks_client(*peer);
                false
            }
            First::Byte(_) | First::Gone => false,
            First::Nothing => since.elapsed() < SILENCE,
        });
    }
}

enum First {
    Byte(u8),
    Nothing,
    Gone,
}

fn first_byte(stream: &mut TcpStream) -> First {
    let mut byte = [0u8; 1];
    match stream.read(&mut byte) {
        Ok(1) => First::Byte(byte[0]),
        Err(error) if error.kind() == ErrorKind::WouldBlock => First::Nothing,
        _ => First::Gone,
    }
}

#[derive(Default)]
struct Log {
    last: Option<Instant>,
    since_last: usize,
}

impl Log {
    /// The first one at once, then a count at most every [`LOG_EVERY`].
    fn socks_client(&mut self, peer: SocketAddr) {
        CONNECTIONS.fetch_add(1, Ordering::Relaxed);
        self.since_last += 1;
        if self.last.is_none_or(|last| last.elapsed() >= LOG_EVERY) {
            let count = std::mem::take(&mut self.since_last);
            self.last = Some(Instant::now());
            tracing::warn!(%peer, count, "a page reached the dead proxy: a WebContent fence failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn client(port: u16, first: &[u8]) -> Option<usize> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(first).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        // No SOCKS reply, whatever was said: the other end just goes.
        let mut reply = [0u8; 2];
        stream.read(&mut reply).ok()
    }

    #[test]
    fn the_port_is_held() {
        let port = port().expect("a loopback port");
        assert_eq!(super::port(), Some(port));
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn a_socks_client_is_counted_and_dropped_unanswered() {
        let port = port().unwrap();
        let before = connections();
        assert!(matches!(client(port, &[SOCKS, 1, 0]), None | Some(0)));
        // Anything else connected at the same time only adds to this.
        assert!(connections() >= before + 1);
    }

    #[test]
    fn anything_else_is_dropped_uncounted() {
        // `Log` is the only thing that counts, so a client that isn't SOCKS
        // never reaching it is what's asserted, on a fence of the test's own.
        let listener: &'static TcpListener =
            Box::leak(Box::new(TcpListener::bind(("127.0.0.1", 0)).unwrap()));
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || drop_connections(listener));
        let before = connections();
        assert!(matches!(
            client(port, b"HEAD / HTTP/1.1\r\n\r\n"),
            None | Some(0)
        ));
        // Silent: dropped after `SILENCE`, without holding up anyone else.
        let silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let started = Instant::now();
        assert!(matches!(client(port, b"x"), None | Some(0)));
        assert!(started.elapsed() < SILENCE);
        drop(silent);
        // Other tests' SOCKS clients may land meanwhile, on the real fence.
        assert!(connections() <= before + 1);
    }

    #[test]
    fn a_crowd_of_silent_clients_stays_bounded() {
        let listener: &'static TcpListener =
            Box::leak(Box::new(TcpListener::bind(("127.0.0.1", 0)).unwrap()));
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || drop_connections(listener));
        let crowd: Vec<_> = (0..MAX_WAITING * 3)
            .map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap())
            .collect();
        // Still answering: a client that speaks gets dropped at once.
        let started = Instant::now();
        assert!(matches!(client(port, b"x"), None | Some(0)));
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(crowd);
    }

    #[test]
    fn a_panicking_thread_leaves_the_port_held() {
        let listener: &'static TcpListener =
            Box::leak(Box::new(TcpListener::bind(("127.0.0.1", 0)).unwrap()));
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let _listener = listener;
            panic!("in the accept loop");
        });
        assert!(thread.join().is_err());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn the_log_says_the_first_then_counts() {
        let peer: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let mut log = Log::default();
        log.socks_client(peer);
        assert_eq!(log.since_last, 0);
        for _ in 0..1000 {
            log.socks_client(peer);
        }
        assert_eq!(log.since_last, 1000);
    }
}
