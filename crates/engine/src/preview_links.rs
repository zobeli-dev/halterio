//! Pages a paired computer runs, opened here (docs/design/cloud-computer.md,
//! "Pages the session runs"): the RPC between two engines that carries
//! [`halterio_preview::link`] over Direct Link.
//!
//! A Cloud computer signs in to no account, so the preview mesh between
//! account devices never reaches it. Its Direct Link does, and pairing is the
//! only authentication it takes.
//!
//! - **On the computer** ([`dispatch`]): `WatchHostPreviews` lists the dev
//!   servers it discovered, `OpenPreviewTunnel` streams what they answer and
//!   `SendPreviewTunnel` takes what the viewer sends. For a device paired over
//!   Direct Link and holding `terminal`, which can already reach those servers
//!   from a shell. Refused over the account relay
//!   ([`halterio_remote::policy::DIRECT_ONLY`]): page bytes never cross
//!   Halterio's servers.
//! - **On the viewer** ([`spawn`]): follows each connected host that serves
//!   them, so its servers join this engine's previews and open through the
//!   same local address as any other (`<device>.<server>.localhost:7331`).

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::StreamExt;
use halterio_preview::PreviewService;
use halterio_preview::link::{Dialer, LinkTransport};
use halterio_preview::mux::Transport;
use halterio_proto::capabilities;
use halterio_rpc::{Caller, RpcClient, RpcError, RpcReply, methods, parse_params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::remote_peers::RemotePeers;

/// How soon a host whose list ended or was refused is asked again.
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::WATCH_HOST_PREVIEWS
            | methods::OPEN_PREVIEW_TUNNEL
            | methods::SEND_PREVIEW_TUNNEL
            | methods::OPEN_COMPUTER_PROXY
    )
}

/// `WatchHostPreviews`' items.
#[derive(Serialize, Deserialize)]
struct HostPreviews {
    services: Vec<halterio_proto::PreviewService>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TunnelParams {
    tunnel_id: String,
    #[serde(default)]
    data: String,
}

/// `OpenComputerProxy`, for this computer's own app: an agent has the page's
/// computer to itself already, and no other device needs this one's browser.
/// The way there is open for as long as the stream.
async fn open_computer_proxy(
    previews: Option<&PreviewService>,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Params {
        device_id: String,
    }
    if !halterio_rpc::caller().is_local() {
        return Err(RpcError::Failed("Only the Halterio app opens these.".into()));
    }
    let p: Params = parse_params(params)?;
    let previews =
        previews.ok_or_else(|| RpcError::Failed("Preview discovery unavailable".into()))?;
    let (port, password, lease) = previews
        .computer_proxy(&p.device_id)
        .await
        .map_err(|err| RpcError::Failed(err.to_string()))?;
    let way = json!({
        "port": port,
        "username": halterio_preview::computer_proxy::USERNAME,
        "password": password,
    });
    let open = futures::stream::unfold(lease, |lease| async move {
        let _held = lease;
        futures::future::pending().await
    });
    Ok(RpcReply::Stream(
        futures::stream::once(async { way }).chain(open).boxed(),
    ))
}

pub async fn dispatch(
    previews: Option<&PreviewService>,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    if method == methods::OPEN_COMPUTER_PROXY {
        return open_computer_proxy(previews, params).await;
    }
    let Caller::DirectLink { device_id } = halterio_rpc::caller() else {
        return Err(RpcError::Failed(
            "Pages on this computer open only on a computer paired with it.".into(),
        ));
    };
    let previews =
        previews.ok_or_else(|| RpcError::Failed("Preview discovery unavailable".into()))?;
    let failed = |err: anyhow::Error| RpcError::Failed(err.to_string());
    match method {
        methods::WATCH_HOST_PREVIEWS => {
            let catalog = previews.catalog().clone();
            let changes = catalog.subscribe();
            let stream = futures::stream::unfold(
                (changes, catalog, None),
                |(mut changes, catalog, last)| async move {
                    loop {
                        if last.is_some() {
                            changes.changed().await.ok()?;
                        }
                        changes.borrow_and_update();
                        let services = catalog.local_services();
                        if last.as_ref() != Some(&services) {
                            let item = serde_json::to_value(HostPreviews {
                                services: services.clone(),
                            })
                            .ok()?;
                            return Some((item, (changes, catalog, Some(services))));
                        }
                    }
                },
            );
            Ok(RpcReply::Stream(stream.boxed()))
        }
        methods::OPEN_PREVIEW_TUNNEL => {
            let p: TunnelParams = parse_params(params)?;
            let tunnel = previews
                .open_host_tunnel(&device_id, &p.tunnel_id)
                .map_err(failed)?;
            // The first item says the tunnel takes frames; the viewer sends
            // none before it. Dropping the stream closes the tunnel.
            let ready = futures::stream::once(async { json!({ "data": "" }) });
            let frames = futures::stream::unfold(tunnel, |mut tunnel| async move {
                let batch = tunnel.next().await?;
                Some((json!({ "data": BASE64.encode(batch) }), tunnel))
            });
            Ok(RpcReply::Stream(ready.chain(frames).boxed()))
        }
        methods::SEND_PREVIEW_TUNNEL => {
            let p: TunnelParams = parse_params(params)?;
            let batch = BASE64
                .decode(&p.data)
                .map_err(|_| RpcError::BadParams("data isn't base64".into()))?;
            previews
                .deliver_to_host_tunnel(&device_id, &p.tunnel_id, &batch)
                .await
                .map_err(failed)?;
            RpcReply::value(&json!({ "ok": true }))
        }
        _ => Err(RpcError::UnknownMethod(method.to_string())),
    }
}

/// Opens a tunnel over one live link.
struct LinkDialer(Arc<RpcClient>);

#[async_trait::async_trait]
impl Dialer for LinkDialer {
    async fn dial(&self) -> anyhow::Result<Arc<dyn Transport>> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut down = self
            .0
            .subscribe_scoped(methods::OPEN_PREVIEW_TUNNEL, json!({ "tunnelId": id }))
            .await?;
        anyhow::ensure!(
            down.recv().await.is_some(),
            "The other computer didn't open a tunnel to its pages."
        );
        let (transport, mut up, incoming) = LinkTransport::new();
        let client = self.0.clone();
        // One task per direction, so a slow upload never holds up answers.
        // Both end with the transport: dropping it closes `up` and `incoming`,
        // and dropping `down` closes the tunnel on the computer.
        tokio::spawn(async move {
            let sending = async {
                while let Some(batch) = up.next().await {
                    let params = json!({ "tunnelId": id, "data": BASE64.encode(batch) });
                    if client
                        .call(methods::SEND_PREVIEW_TUNNEL, params)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            };
            let receiving = async {
                while let Some(item) = down.recv().await {
                    let batch = item["data"].as_str().and_then(|d| BASE64.decode(d).ok());
                    let Some(batch) = batch else { break };
                    if incoming.deliver(&batch).await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! { _ = sending => {}, _ = receiving => {} }
        });
        Ok(Arc::new(transport))
    }
}

/// Follow the paired hosts and bring what they serve into `previews`, until
/// the returned task is aborted.
pub fn spawn(peers: Arc<RemotePeers>, previews: PreviewService) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut overlay = peers.watch_overlay();
        let mut followed: HashMap<String, (Arc<RpcClient>, Follow)> = HashMap::new();
        loop {
            // The hosts themselves, connected now. A device a host relays
            // stays that host's: its id is not one this engine paired with.
            // The list is copied out first: `peers` publishes it holding its
            // own lock, which `is_host` and `client` take, so reading them
            // with the list still borrowed blocks both for good.
            let listed = overlay.borrow_and_update().clone();
            let live: HashMap<String, Arc<RpcClient>> = listed
                .devices
                .iter()
                .filter(|d| d.supports(capabilities::HOST_PREVIEWS_V1))
                .filter(|d| peers.is_host(&d.id))
                .filter_map(|d| Some((d.id.clone(), peers.client(&d.id)?)))
                .collect();
            followed.retain(|id, (client, _)| {
                live.get(id).is_some_and(|now| Arc::ptr_eq(now, client))
            });
            for (id, client) in live {
                followed.entry(id.clone()).or_insert_with(|| {
                    let follow = Follow::start(id, client.clone(), previews.clone());
                    (client, follow)
                });
            }
            if overlay.changed().await.is_err() {
                return;
            }
        }
    })
}

/// One host's servers, listed here while it lives.
struct Follow {
    task: tokio::task::JoinHandle<()>,
    host: String,
    previews: PreviewService,
}

impl Follow {
    fn start(host: String, client: Arc<RpcClient>, previews: PreviewService) -> Follow {
        let (id, listed) = (host.clone(), previews.clone());
        let task = tokio::spawn(async move {
            // Ends at once while this device lacks the scope; the host may
            // give it later on the same link. A dead link aborts this task.
            loop {
                let Ok(mut updates) = client
                    .subscribe_scoped(methods::WATCH_HOST_PREVIEWS, json!({}))
                    .await
                else {
                    return;
                };
                let mut linked = false;
                while let Some(item) = updates.recv().await {
                    let Ok(found) = serde_json::from_value::<HostPreviews>(item) else {
                        continue;
                    };
                    if !linked {
                        linked = true;
                        listed.link(&id, Arc::new(LinkDialer(client.clone())));
                    }
                    if let Err(error) = listed.catalog().set_linked(&id, found.services) {
                        tracing::warn!(host = %id, %error, "previews: refused a paired computer's list");
                    }
                }
                // What it listed is out of date from here.
                if linked {
                    listed.unlink(&id);
                }
                tokio::time::sleep(ASK_AGAIN).await;
            }
        });
        Follow {
            task,
            host,
            previews,
        }
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        self.task.abort();
        self.previews.unlink(&self.host);
    }
}
