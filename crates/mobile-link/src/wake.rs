//! The phone came back or changed network (docs/design/mobile-app.md §6.3).
//!
//! A phone sleeps with its sockets open and moves from Wi-Fi to cellular
//! without closing them, so afterwards nothing says which ones are dead: a
//! link finds out only after its silence lease (25 s), a dial after its
//! timeout. The apps say when it happened ([`app_returned`],
//! [`network_changed`]), and everything that may be stuck is settled here:
//!
//! - kept HTTP connections to the edge are let go of;
//! - dials and reads under way start over ([`until_fresh`]);
//! - every live [`Link`] must answer within [`ANSWER_WITHIN`], or it ends with
//!   the reason `stale` and the app dials again at once ([`watch_link`]).

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use halterio_rpc::methods;
use tokio::sync::watch;

use crate::{Link, RUNTIME, Transport};

/// How long a live link gets to answer after a wake.
const ANSWER_WITHIN: Duration = Duration::from_secs(2);
/// The same while something large is being sent: it may be ahead of the
/// question on a slow connection, and ending the link would lose it. Small
/// calls don't count: the apps send a few at every return.
const ANSWER_WITHIN_UPLOADING: Duration = Duration::from_secs(8);
/// What a call sends from here on is large.
const LARGE: usize = 16 * 1024;
/// A dial this new began after the app came back, or just before: it stands.
const NEW_DIAL: Duration = Duration::from_secs(2);

/// How often each happened. Counts, not events: a watcher that looks late
/// still sees both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Wakes {
    returned: u64,
    network: u64,
}

static WAKES: LazyLock<watch::Sender<Wakes>> = LazyLock::new(|| watch::channel(Wakes::default()).0);

/// The app came back to the foreground. Cheap when everything still works.
#[uniffi::export]
pub fn app_returned() {
    crate::account::forget_connections();
    WAKES.send_modify(|wakes| wakes.returned += 1);
}

/// The phone's default network is another one than before (not the first one
/// the app sees).
#[uniffi::export]
pub fn network_changed() {
    crate::account::forget_connections();
    WAKES.send_modify(|wakes| wakes.network += 1);
}

/// Run `attempt`, and start it over when the network changes under it, or the
/// app comes back to one begun before it left. Only for what may safely run
/// twice: the attempt is dropped wherever it is.
pub(crate) async fn until_fresh<T, F: Future<Output = T>>(mut attempt: impl FnMut() -> F) -> T {
    let mut wakes = WAKES.subscribe();
    loop {
        let seen = *wakes.borrow_and_update();
        // The wall clock: the monotonic one stands still while a phone sleeps.
        let begun = SystemTime::now();
        let outdated = wakes.wait_for(|now| {
            now.network != seen.network
                || (now.returned != seen.returned
                    && begun.elapsed().is_ok_and(|age| age >= NEW_DIAL))
        });
        tokio::select! {
            done = attempt() => return done,
            _ = outdated => {}
        }
    }
}

/// A link's large calls under way.
#[derive(Default)]
pub(crate) struct Uploads(Arc<()>);

impl Uploads {
    /// One that sends `bytes`; it lasts as long as what this returns.
    pub(crate) fn begin(&self, bytes: usize) -> Option<Arc<()>> {
        (bytes >= LARGE).then(|| self.0.clone())
    }

    fn any(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
}

/// Check `link` at every wake until it ends. Holds it only while asking.
pub(crate) fn watch_link(link: &Arc<Link>) {
    let client = link.client.clone();
    let link = Arc::downgrade(link);
    let mut wakes = WAKES.subscribe();
    RUNTIME.spawn(async move {
        loop {
            tokio::select! {
                _ = client.closed() => return,
                changed = wakes.changed() => if changed.is_err() { return },
            }
            let Some(link) = link.upgrade() else { return };
            if !answers(&link).await {
                tracing::info!("link: no answer after a wake; letting go of it");
                link.stale.store(true, Ordering::Release);
                link.disconnect();
                return;
            }
        }
    });
}

/// Whether the computer answers on `link` in time. A refusal is an answer.
async fn answers(link: &Link) -> bool {
    let within = if link.uploads.any() {
        ANSWER_WITHIN_UPLOADING
    } else {
        ANSWER_WITHIN
    };
    // A Cloud session's machine, on plaintext frames, must not take this for
    // the person's activity; it knows the relay's readiness probe.
    let plaintext = match link.transport.lock().expect("transport lock").as_ref() {
        Some(Transport::Relay(relay)) => !relay.is_end_to_end(),
        Some(Transport::Direct(_)) => false,
        None => return false,
    };
    let (method, params) = if plaintext {
        let probe = halterio_rpc::device_room::READINESS_PROBE_PARAM;
        (methods::LIST_HARNESSES, serde_json::json!({ probe: true }))
    } else {
        (methods::ENGINE_INFO, serde_json::json!({}))
    };
    matches!(
        tokio::time::timeout(within, link.client.call(method, params)).await,
        Ok(Ok(_) | Err(halterio_rpc::RpcError::Failed(_)))
    )
}
