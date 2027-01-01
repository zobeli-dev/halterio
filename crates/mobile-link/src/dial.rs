//! Reaching one computer the fastest way that works
//! (docs/design/mobile-app.md §6.3).
//!
//! A computer may be reachable at the addresses it was paired at, at those
//! the account directory lists, and through the account relay. Which of them
//! work depends on the network the phone is on now, and a dead one says
//! nothing until it times out. So they don't wait for each other: the
//! addresses are dialed side by side ([`client::resume_fastest`]), and the
//! relay joins after [`RELAY_HEAD_START`], or as soon as no address is left.
//!
//! What was never dialed still isn't: a pairing whose key the account lists
//! differently (F1-14), and plaintext to a computer that speaks Direct Link
//! (WB-1).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use halterio_remote::{Identity, client};
use halterio_rpc::methods;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::account::{Account, Inner};
use crate::account_directory::{
    NOT_SECURE, RelayPlan, account_device_id, direct_route, listed_host_key, relay_plan,
    takes_plaintext,
};
use crate::{Link, LinkError, identity, on_runtime};

/// How long the direct addresses have the dial to themselves: direct is end
/// to end and usually the shorter way.
const RELAY_HEAD_START: Duration = Duration::from_millis(500);
/// How long a pairing waits for the directory's word on its key...
const PAIRING_CHECK: Duration = Duration::from_secs(5);
/// ...and how long when an earlier reading can stand in for it.
const PAIRING_CHECK_KNOWN: Duration = Duration::from_secs(1);
/// How long a Cloud session's machine waits for the directory, which it
/// doesn't need.
const PLAIN_DIRECTORY_WAIT: Duration = Duration::from_secs(3);
/// How long a computer waits for the directory: without it there is no key to
/// dial it with, and plaintext isn't an option.
const DIRECTORY_WAIT: Duration = Duration::from_secs(15);
/// How long a resumed link gets for its first answer.
const FIRST_ANSWER: Duration = Duration::from_secs(5);

/// How this phone was paired with a computer.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PairedRoute {
    /// Most recently successful first.
    pub addresses: Vec<String>,
    pub host_key: Vec<u8>,
}

/// Whether the account has a way to one computer: set while the account lists
/// it as online. A dial under way takes it up: when the app opens, the pairing
/// is dialed before the account has said anything.
#[derive(uniffi::Object)]
pub struct AccountRoute(watch::Sender<Option<Arc<Account>>>);

#[uniffi::export]
impl AccountRoute {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(AccountRoute(watch::Sender::new(None)))
    }

    /// The account when the computer is online there, else nothing.
    pub fn set(&self, account: Option<Arc<Account>>) {
        self.0.send_replace(account);
    }
}

/// Connect to computer `device_id` through the fastest way that works:
/// `paired` when this phone is paired with it, and the account's ways (Direct
/// Link at the listed addresses, the relay) as long as `route` has them.
/// `account` is the one signed in, whether or not it lists the computer.
/// Starts over by itself when the network changes meanwhile.
///
/// `Revoked` when the computer turned the pairing down and nothing else
/// worked; when something else did, [`Link::pairing_refused`] says so.
#[uniffi::export]
pub async fn connect_computer(
    device_id: String,
    private_key: Vec<u8>,
    paired: Option<PairedRoute>,
    account: Option<Arc<Account>>,
    route: Arc<AccountRoute>,
) -> Result<Arc<Link>, LinkError> {
    let own_id = account_device_id(private_key.clone())?;
    let identity = identity(&private_key)?;
    let paired = paired
        .map(|route| {
            let key = route.host_key.as_slice().try_into();
            key.map(|key| (key, route.addresses))
                .map_err(|_| LinkError::Failed {
                    message: "a host key is 32 bytes".into(),
                })
        })
        .transpose()?;
    let dial = Dial {
        device_id,
        own_id,
        identity,
        paired,
        account,
        route,
    };
    on_runtime(async move { crate::wake::until_fresh(|| dial.run()).await }).await
}

struct Dial {
    device_id: String,
    own_id: String,
    identity: Identity,
    paired: Option<([u8; 32], Vec<String>)>,
    account: Option<Arc<Account>>,
    route: Arc<AccountRoute>,
}

impl Dial {
    async fn run(&self) -> Result<Arc<Link>, LinkError> {
        let relay_at = Instant::now() + RELAY_HEAD_START;
        let refused = AtomicBool::new(false);
        // How many direct ways are still being tried.
        let direct = watch::Sender::new(1usize);
        let over = || direct.send_modify(|left| *left -= 1);

        let paired = async {
            let link = self.paired_link(&refused).await;
            if link.is_err() {
                over();
            }
            link
        };
        let account = async {
            let mut route = self.route.0.subscribe();
            let mut left = direct.subscribe();
            let account = tokio::select! {
                biased;
                Ok(account) = route.wait_for(Option::is_some) => account.clone(),
                _ = left.wait_for(|left| *left == 0) => None,
            };
            let Some(account) = &account else {
                return Err(None);
            };
            direct.send_modify(|left| *left += 1);
            let (listed, plan) = self.account_ways(&account.inner).await;
            let listed = async {
                let link = match listed {
                    Some((key, addresses)) => self.direct_link(&key, &addresses).await,
                    None => Err(unreachable()),
                };
                if link.is_err() {
                    over();
                }
                link
            };
            let relay = async {
                // Nothing to wait for when the relay is no way at all.
                if !matches!(plan, RelayPlan::Refuse(_)) {
                    let _ = tokio::time::timeout_at(relay_at, left.wait_for(|left| *left == 0)).await;
                }
                self.relay_link(account, plan).await
            };
            first(listed, relay).await.map_err(|(_, relay)| Some(relay))
        };
        match first(paired, account).await {
            Ok(link) => {
                link.pairing_refused
                    .store(refused.load(Ordering::Acquire), Ordering::Release);
                Ok(link.live())
            }
            Err(_) if refused.load(Ordering::Acquire) => Err(LinkError::Revoked),
            Err((_, Some(account))) => Err(account),
            Err((paired, None)) => Err(paired),
        }
    }

    async fn paired_link(&self, refused: &AtomicBool) -> Result<Link, LinkError> {
        let Some((key, addresses)) = &self.paired else {
            return Err(unreachable());
        };
        if let Some(account) = &self.account
            && self
                .listed_key(&account.inner)
                .await
                .is_some_and(|listed| listed != *key)
        {
            return Err(unreachable());
        }
        let link = self.direct_link(key, addresses).await;
        if matches!(link, Err(LinkError::Revoked)) {
            refused.store(true, Ordering::Release);
        }
        link
    }

    /// The key the account lists for this computer (F1-14). When the directory
    /// doesn't answer, the one it listed last; with neither, the pairing
    /// stands.
    async fn listed_key(&self, account: &Arc<Inner>) -> Option<[u8; 32]> {
        let known = account.directory_known();
        let wait = if known.is_some() {
            PAIRING_CHECK_KNOWN
        } else {
            PAIRING_CHECK
        };
        let read = tokio::time::timeout(wait, account.directory_shared()).await;
        let listing = read.ok().flatten().or(known)?;
        listed_host_key(&listing, &self.device_id)
    }

    /// The account's ways to this computer: addresses to dial it at directly
    /// (without those the pairing is dialing already), and the relay.
    async fn account_ways(
        &self,
        account: &Arc<Inner>,
    ) -> (Option<([u8; 32], Vec<String>)>, RelayPlan) {
        let id = &self.device_id;
        let advertised = crate::account::lock(&account.relay_noise).get(id).copied();
        if advertised == Some(true) {
            account.pin_dl(id);
        }
        let pinned = account.is_dl_pinned(id);
        let wait = if pinned || !takes_plaintext(id) {
            DIRECTORY_WAIT
        } else {
            PLAIN_DIRECTORY_WAIT
        };
        let listing = tokio::time::timeout(wait, account.directory_shared())
            .await
            .ok()
            .flatten();
        let plan = relay_plan(listing.as_deref(), id, &self.own_id, advertised, pinned);
        if matches!(plan, RelayPlan::Dl(_)) {
            account.pin_dl(id);
        }
        let listed = listing
            .and_then(|listing| direct_route(&listing, id, &self.own_id))
            .map(|(key, mut addresses)| {
                if let Some((paired, dialing)) = &self.paired
                    && *paired == key
                {
                    addresses.retain(|address| !dialing.contains(address));
                }
                (key, addresses)
            })
            .filter(|(_, addresses)| !addresses.is_empty());
        (listed, plan)
    }

    async fn direct_link(&self, key: &[u8; 32], addresses: &[String]) -> Result<Link, LinkError> {
        let (link, address) = client::resume_fastest(addresses, &self.identity, key).await?;
        // Fail fast on a revoked key: the host drops it right after the handshake.
        let first = link
            .client()
            .call(methods::ENGINE_INFO, serde_json::json!({}));
        let asked = Instant::now();
        match tokio::time::timeout(FIRST_ANSWER, first).await {
            Ok(Ok(_)) => Ok(Link::direct(link, address, asked.elapsed())),
            Ok(Err(halterio_rpc::RpcError::Closed)) => Err(LinkError::Revoked),
            Ok(Err(err)) => Err(err.into()),
            Err(_) => Err(LinkError::Unreachable {
                message: "it took too long to answer".into(),
            }),
        }
    }

    async fn relay_link(&self, account: &Arc<Account>, plan: RelayPlan) -> Result<Link, LinkError> {
        let host_key = match plan {
            RelayPlan::Plain => {
                // `relay_plan` says so only for a Cloud session's machine.
                return account.inner.relay_link(&self.device_id, None).await;
            }
            RelayPlan::Refuse(message) => return Err(LinkError::Failed { message }),
            RelayPlan::Dl(key) => key,
        };
        let target = self.device_id.clone();
        let keys: halterio_remote::relay::HostKeys =
            Arc::new(move |id: &str| (id == target).then_some(host_key));
        let dialer = halterio_remote::relay::RelayDialer::new(self.identity.clone(), keys);
        match account
            .inner
            .relay_link(&self.device_id, Some(&dialer))
            .await
        {
            Err(err @ (LinkError::Unreachable { .. } | LinkError::SignedOut)) => Err(err),
            // WB-1: never plaintext to a computer that speaks Direct Link.
            Err(err) => {
                tracing::warn!(error = %err, "account: Direct Link through the relay failed");
                Err(LinkError::Failed {
                    message: NOT_SECURE.into(),
                })
            }
            link => link,
        }
    }
}

fn unreachable() -> LinkError {
    LinkError::Unreachable {
        message: "no address".into(),
    }
}

/// The first of two to succeed, dropping the other; both errors when neither
/// does.
async fn first<T, A, B>(
    a: impl Future<Output = Result<T, A>>,
    b: impl Future<Output = Result<T, B>>,
) -> Result<T, (A, B)> {
    let (mut a, mut b) = (std::pin::pin!(a), std::pin::pin!(b));
    tokio::select! {
        done = &mut a => match done {
            Ok(link) => Ok(link),
            Err(a) => b.await.map_err(|b| (a, b)),
        },
        done = &mut b => match done {
            Ok(link) => Ok(link),
            Err(b) => a.await.map_err(|a| (a, b)),
        },
    }
}
