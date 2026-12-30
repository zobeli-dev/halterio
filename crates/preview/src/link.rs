//! Previews of a computer this device reaches over Direct Link (a Cloud
//! computer, a paired computer): the same mux as between account devices,
//! carried by the link's RPC instead of a WebRTC DataChannel
//! (docs/design/cloud-computer.md, "Pages the session runs").
//!
//! The viewer opens one tunnel per computer, on the first request for a page
//! there. The computer sends its frames as items of that stream; the viewer
//! sends its own with calls, one in flight at a time so they stay in order,
//! each carrying whatever queued up meanwhile. A tunnel reaches the dev servers
//! the computer discovered, by service id, and its loopback ports
//! ([`crate::ports`]).
use crate::mux::{BoxIo, Connector, Mux, Stream, Transport};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Most bytes one item or call carries, before its text encoding.
const MAX_BATCH: usize = 256 * 1024;
/// Batches that wait at either end before the sender does.
const QUEUE: usize = 16;
/// Tunnels one device may hold: one per window of it that restarted, not more.
const MAX_TUNNELS_PER_DEVICE: usize = 4;

/// Frames joined for one message: each after its length.
fn join(frames: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut batch = Vec::new();
    for frame in frames {
        batch.extend((frame.len() as u32).to_be_bytes());
        batch.extend(frame);
    }
    batch
}

/// [`join`] undone.
fn split(batch: &[u8]) -> anyhow::Result<Vec<Vec<u8>>> {
    let mut rest = batch;
    let mut frames = Vec::new();
    while !rest.is_empty() {
        let (length, tail) = rest
            .split_first_chunk::<4>()
            .ok_or_else(|| anyhow::anyhow!("truncated preview batch"))?;
        let length = u32::from_be_bytes(*length) as usize;
        anyhow::ensure!(length <= tail.len(), "truncated preview batch");
        let (frame, tail) = tail.split_at(length);
        frames.push(frame.to_vec());
        rest = tail;
    }
    Ok(frames)
}

/// Collects the frames a mux sends into batches.
pub struct Batches(mpsc::Receiver<Vec<u8>>);
impl Batches {
    /// The next frame and every one already waiting, up to [`MAX_BATCH`].
    /// None once the mux is gone. Cancel safe.
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        let first = self.0.recv().await?;
        let mut size = first.len();
        let mut frames = vec![first];
        while size < MAX_BATCH
            && let Ok(frame) = self.0.try_recv()
        {
            size += frame.len();
            frames.push(frame);
        }
        Some(join(frames))
    }
}

/// Takes the batches the other end sent.
#[derive(Clone)]
pub struct Incoming(mpsc::Sender<Vec<u8>>);
impl Incoming {
    pub async fn deliver(&self, batch: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(batch.len() <= 2 * MAX_BATCH, "oversized preview batch");
        for frame in split(batch)? {
            self.0
                .send(frame)
                .await
                .map_err(|_| anyhow::anyhow!("preview tunnel closed"))?;
        }
        Ok(())
    }
}

/// A mux transport whose frames travel as [`Batches`] and [`Incoming`].
pub struct LinkTransport {
    outgoing: mpsc::Sender<Vec<u8>>,
    incoming: tokio::sync::Mutex<mpsc::Receiver<Vec<u8>>>,
}
impl LinkTransport {
    pub fn new() -> (Self, Batches, Incoming) {
        let (outgoing, batches) = mpsc::channel(QUEUE * 8);
        let (deliver, incoming) = mpsc::channel(QUEUE * 8);
        (
            Self {
                outgoing,
                incoming: tokio::sync::Mutex::new(incoming),
            },
            Batches(batches),
            Incoming(deliver),
        )
    }
}
#[async_trait::async_trait]
impl Transport for LinkTransport {
    async fn send(&self, bytes: &[u8]) -> anyhow::Result<()> {
        self.outgoing
            .send(bytes.to_vec())
            .await
            .map_err(|_| anyhow::anyhow!("preview tunnel closed"))
    }
    async fn receive(&self) -> anyhow::Result<Vec<u8>> {
        self.incoming
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("preview tunnel closed"))
    }
}

// ── the computer whose pages are viewed ─────────────────────────────────────

type TunnelKey = (String, String);

/// The tunnels paired devices opened to this computer.
#[derive(Clone, Default)]
pub struct HostTunnels(Arc<Mutex<HashMap<TunnelKey, Incoming>>>);

/// One open tunnel: ends, with every page it carries, when dropped.
pub struct HostTunnel {
    batches: Batches,
    key: TunnelKey,
    tunnels: HostTunnels,
    mux: Mux,
}
impl HostTunnel {
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        tokio::select! {
            _ = self.mux.closed() => None,
            batch = self.batches.next() => batch,
        }
    }
}
impl Drop for HostTunnel {
    fn drop(&mut self) {
        self.mux.close();
        self.tunnels.lock().remove(&self.key);
    }
}

impl HostTunnels {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TunnelKey, Incoming>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Open `device`'s tunnel `id` to what `connector` reaches. The caller
    /// sends what [`HostTunnel::next`] gives and drops it when the device goes.
    pub(crate) fn open(
        &self,
        device: &str,
        id: &str,
        connector: Arc<dyn Connector>,
        stop: CancellationToken,
    ) -> anyhow::Result<HostTunnel> {
        anyhow::ensure!((1..=64).contains(&id.len()), "invalid preview tunnel id");
        let key = (device.to_owned(), id.to_owned());
        let (transport, batches, incoming) = LinkTransport::new();
        {
            let mut tunnels = self.lock();
            anyhow::ensure!(!tunnels.contains_key(&key), "preview tunnel already open");
            anyhow::ensure!(
                tunnels.keys().filter(|(owner, _)| owner == device).count()
                    < MAX_TUNNELS_PER_DEVICE,
                "too many preview tunnels"
            );
            tunnels.insert(key.clone(), incoming);
        }
        let mux = Mux::start(Arc::new(transport), connector, false, stop);
        Ok(HostTunnel {
            batches,
            key,
            tunnels: self.clone(),
            mux,
        })
    }
    /// A batch `device` sent on its tunnel `id`.
    pub async fn deliver(&self, device: &str, id: &str, batch: &[u8]) -> anyhow::Result<()> {
        let incoming = self
            .lock()
            .get(&(device.to_owned(), id.to_owned()))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no such preview tunnel"))?;
        incoming.deliver(batch).await
    }
}

// ── the device viewing them ─────────────────────────────────────────────────

/// Opens a tunnel to one computer. The transport ends when the link does.
#[async_trait::async_trait]
pub trait Dialer: Send + Sync + 'static {
    async fn dial(&self) -> anyhow::Result<Arc<dyn Transport>>;
}

struct Linked {
    dialer: Arc<dyn Dialer>,
    mux: tokio::sync::Mutex<Option<Mux>>,
    stop: CancellationToken,
}
impl Linked {
    async fn open(&self, service: &str, websocket: bool) -> anyhow::Result<Stream> {
        // Held while dialing, so a page's first requests share one tunnel.
        let mut slot = self.mux.lock().await;
        let mux = match slot.as_ref().filter(|mux| !mux.is_closed()) {
            Some(mux) => mux.clone(),
            None => {
                let transport =
                    tokio::time::timeout(std::time::Duration::from_secs(15), self.dialer.dial())
                        .await
                        .map_err(|_| anyhow::anyhow!("the other computer didn't answer"))??;
                let mux = Mux::start(transport, Arc::new(Nothing), true, self.stop.child_token());
                *slot = Some(mux.clone());
                mux
            }
        };
        drop(slot);
        mux.open(service, websocket).await
    }
}

/// The computers this device reaches over Direct Link.
#[derive(Clone, Default)]
pub struct Links(Arc<Mutex<HashMap<String, Arc<Linked>>>>);
impl Links {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Linked>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(crate) fn insert(&self, device: &str, dialer: Arc<dyn Dialer>, stop: CancellationToken) {
        let linked = Arc::new(Linked {
            dialer,
            mux: tokio::sync::Mutex::new(None),
            stop,
        });
        if let Some(old) = self.lock().insert(device.to_owned(), linked) {
            old.stop.cancel();
        }
    }
    pub(crate) fn has(&self, device: &str) -> bool {
        self.lock().contains_key(device)
    }
    pub(crate) fn remove(&self, device: &str) {
        if let Some(old) = self.lock().remove(device) {
            old.stop.cancel();
        }
    }
    /// A stream to `service` on `device`. None when no link reaches it.
    pub async fn open(
        &self,
        device: &str,
        service: &str,
        websocket: bool,
    ) -> Option<anyhow::Result<Stream>> {
        let linked = self.lock().get(device).cloned()?;
        Some(linked.open(service, websocket).await)
    }
}

/// What the viewed computer may open back here: nothing.
struct Nothing;
#[async_trait::async_trait]
impl Connector for Nothing {
    async fn connect(&self, _: &str) -> anyhow::Result<BoxIo> {
        anyhow::bail!("this device serves nothing on a preview tunnel")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn a_batch_keeps_its_frames_apart() {
        let frames = vec![vec![1, 2, 3], Vec::new(), vec![9; 5000]];
        assert_eq!(split(&join(frames.clone())).unwrap(), frames);
        assert!(split(&[0, 0, 0, 9, 1]).is_err(), "a cut frame is refused");
        assert!(split(&[0, 0]).is_err(), "a cut length is refused");
    }

    /// Echoes what it reads, for service "echo" only.
    struct Echo;
    #[async_trait::async_trait]
    impl Connector for Echo {
        async fn connect(&self, service: &str) -> anyhow::Result<BoxIo> {
            anyhow::ensure!(service == "echo", "unknown service");
            let (near, far) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let (mut read, mut write) = tokio::io::split(far);
                let _ = tokio::io::copy(&mut read, &mut write).await;
                let _ = write.shutdown().await;
            });
            Ok(Box::new(near))
        }
    }

    /// Dials [`HostTunnels`] in process, as the engine does over RPC.
    struct InProcess {
        host: HostTunnels,
        dials: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl Dialer for InProcess {
        async fn dial(&self) -> anyhow::Result<Arc<dyn Transport>> {
            let id = self.dials.fetch_add(1, Ordering::SeqCst).to_string();
            let mut tunnel =
                self.host
                    .open("viewer", &id, Arc::new(Echo), CancellationToken::new())?;
            let (transport, mut batches, incoming) = LinkTransport::new();
            let host = self.host.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        down = tunnel.next() => {
                            let Some(down) = down else { break };
                            if incoming.deliver(&down).await.is_err() { break }
                        }
                        up = batches.next() => {
                            let Some(up) = up else { break };
                            if host.deliver("viewer", &id, &up).await.is_err() { break }
                        }
                    }
                }
            });
            Ok(Arc::new(transport))
        }
    }

    #[tokio::test]
    async fn pages_share_a_tunnel_and_it_ends_with_the_link() {
        let host = HostTunnels::default();
        let dialer = Arc::new(InProcess {
            host: host.clone(),
            dials: AtomicUsize::new(0),
        });
        let links = Links::default();
        assert!(links.open("cloud", "echo", false).await.is_none());
        links.insert("cloud", dialer.clone(), CancellationToken::new());

        let body: Vec<u8> = (0..700_000u32).map(|n| n as u8).collect();
        let pages = (0..6).map(|_| {
            let (links, body) = (links.clone(), body.clone());
            async move {
                let stream = links.open("cloud", "echo", false).await.unwrap().unwrap();
                let (mut read, mut write) = tokio::io::split(stream);
                let sent = body.clone();
                let sending = async move {
                    write.write_all(&sent).await.unwrap();
                    write.shutdown().await.unwrap();
                };
                let mut got = Vec::new();
                let (_, read) = tokio::join!(sending, read.read_to_end(&mut got));
                read.unwrap();
                assert!(got == body, "a page arrives whole and in order");
            }
        });
        futures::future::join_all(pages).await;
        assert_eq!(dialer.dials.load(Ordering::SeqCst), 1);
        assert_eq!(host.lock().len(), 1);

        assert!(
            links.open("cloud", "22", false).await.unwrap().is_err(),
            "only what the computer serves is reachable"
        );

        links.remove("cloud");
        assert!(links.open("cloud", "echo", false).await.is_none());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !host.lock().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the computer lets go of the tunnel");
    }

    #[tokio::test]
    async fn a_device_uses_only_its_own_tunnels() {
        let host = HostTunnels::default();
        let open = |device: &str, id: &str| {
            host.open(device, id, Arc::new(Echo), CancellationToken::new())
        };
        let _mine = open("a", "1").unwrap();
        assert!(open("a", "1").is_err());
        assert!(host.deliver("b", "1", &[]).await.is_err());
        assert!(host.deliver("a", "1", &[]).await.is_ok());
        let _more: Vec<_> = ["2", "3", "4"].map(|id| open("a", id).unwrap()).into();
        assert!(open("a", "5").is_err(), "a device's tunnels are bounded");
        assert!(open("b", "1").is_ok());
    }
}
