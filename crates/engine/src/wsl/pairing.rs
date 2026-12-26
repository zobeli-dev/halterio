//! Pair this engine with a distro's engine, using only the RPCs a person
//! would use (design §2.5): the distro engine listens on loopback and makes
//! an offer, this engine adds it as a paired host, and the distro engine
//! approves the request that carries this engine's own key.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_rpc::{RpcClient, RpcError, RpcReply, methods};
use serde_json::{Value, json};

use crate::remote_peers::RemotePeers;

/// How long a pairing may take end to end. Both engines are on this machine,
/// so it's done in a second; the bound only catches a wedged peer.
const PAIR_TIMEOUT: Duration = Duration::from_secs(90);

/// Every scope: the person who turned the distro on owns both engines.
const EVERY_SCOPE: [&str; 6] = [
    "observe",
    "drive",
    "review",
    "workspace",
    "terminal",
    "admin",
];

/// The distro engine's IPC, as the pairing needs it. Implemented by the IPC
/// client, and by the Direct Link host itself in tests.
#[async_trait::async_trait]
pub(crate) trait Guest: Send + Sync {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError>;
    async fn watch(
        &self,
        method: &str,
        params: Value,
    ) -> Result<BoxStream<'static, Value>, RpcError>;
}

#[async_trait::async_trait]
impl Guest for RpcClient {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        RpcClient::call(self, method, params).await
    }

    async fn watch(
        &self,
        method: &str,
        params: Value,
    ) -> Result<BoxStream<'static, Value>, RpcError> {
        let subscription = self.subscribe_scoped(method, params).await?;
        Ok(
            futures::stream::unfold(subscription, |mut subscription| async move {
                let item = subscription.recv().await?;
                Some((item, subscription))
            })
            .boxed(),
        )
    }
}

/// Turn on the distro engine's Direct Link listener on `127.0.0.1:port`.
/// Idempotent: run on every start, so a listener someone turned off or
/// moved comes back where this engine dials it.
pub(crate) async fn enable_link(guest: &dyn Guest, port: u16) -> Result<(), String> {
    let status = guest
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": port }),
        )
        .await
        .map_err(|error| format!("couldn't turn on the WSL engine's link: {error}"))?;
    if status["listening"] != true {
        let reason = status["error"].as_str().unwrap_or("it isn't listening");
        return Err(format!(
            "the WSL engine couldn't listen on 127.0.0.1:{port}: {reason}"
        ));
    }
    Ok(())
}

/// Pair with the distro engine behind `guest`, whose link listens on
/// `127.0.0.1:port`. `own_fingerprint` is this engine's Direct Link key
/// fingerprint: only a request made with that key is approved. Returns the
/// paired host's device id.
pub(crate) async fn pair(
    guest: &dyn Guest,
    peers: &Arc<RemotePeers>,
    own_fingerprint: &str,
    port: u16,
) -> Result<String, String> {
    enable_link(guest, port).await?;
    let offer = guest
        .call(methods::BEGIN_PAIRING, json!({}))
        .await
        .map_err(|error| format!("the WSL engine made no pairing offer: {error}"))?;
    let link = offer["uri"]
        .as_str()
        .ok_or("the WSL engine's pairing offer has no link")?
        .to_owned();
    let requests = guest
        .watch(methods::WATCH_PAIRING_REQUESTS, json!({}))
        .await
        .map_err(|error| format!("couldn't follow the WSL engine's pairing requests: {error}"))?;
    let address = format!("127.0.0.1:{port}");
    let result = tokio::time::timeout(PAIR_TIMEOUT, async {
        tokio::select! {
            added = add_host(peers, &link, &address) => added,
            ended = approve_own_request(guest, requests, own_fingerprint) => Err(ended),
        }
    })
    .await
    .unwrap_or_else(|_| Err("pairing with the WSL engine timed out".into()));
    if result.is_err() {
        let _ = guest.call(methods::CANCEL_PAIRING, json!({})).await;
    }
    result
}

/// Add the offer's host on this engine, as Settings' Connect form does, and
/// wait for the outcome.
async fn add_host(peers: &Arc<RemotePeers>, link: &str, address: &str) -> Result<String, String> {
    let reply = peers
        .dispatch(
            methods::ADD_REMOTE_HOST,
            json!({ "link": link, "address": address }),
        )
        .await
        .map_err(|error| format!("couldn't add the WSL engine: {error}"))?;
    let RpcReply::Stream(mut events) = reply else {
        return Err("adding the WSL engine returned no progress".into());
    };
    while let Some(event) = events.next().await {
        match event["event"].as_str() {
            Some("paired") => {
                return event["host"]["id"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "the paired WSL engine has no id".into());
            }
            Some("failed") => {
                let message = event["message"].as_str().unwrap_or("pairing failed");
                return Err(format!("pairing with the WSL engine failed: {message}"));
            }
            _ => {}
        }
    }
    Err("pairing with the WSL engine stopped without an answer".into())
}

/// Approve the pending request made with `own_fingerprint` and refuse any
/// other. Runs until the stream ends, which is an error: the caller stops
/// waiting on this once the host is added.
async fn approve_own_request(
    guest: &dyn Guest,
    mut requests: BoxStream<'static, Value>,
    own_fingerprint: &str,
) -> String {
    while let Some(update) = requests.next().await {
        let pending = &update["pending"];
        let Some(request_id) = pending["requestId"].as_str() else {
            continue;
        };
        if pending["clientFingerprint"].as_str() == Some(own_fingerprint) {
            if let Err(error) = guest
                .call(
                    methods::APPROVE_PAIRING,
                    json!({ "requestId": request_id, "scopes": EVERY_SCOPE }),
                )
                .await
            {
                return format!("the WSL engine didn't approve this computer: {error}");
            }
        } else {
            tracing::warn!(
                fingerprint = ?pending["clientFingerprint"],
                "wsl: refusing a pairing request that isn't this engine's"
            );
            let _ = guest
                .call(methods::REJECT_PAIRING, json!({ "requestId": request_id }))
                .await;
            return "another program claimed the WSL engine's pairing offer".into();
        }
    }
    "the WSL engine stopped reporting pairing requests".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_host::RemoteAccess;
    use halterio_rpc::RpcService;

    struct Nothing;

    #[async_trait::async_trait]
    impl RpcService for Nothing {
        async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(json!({ "method": method })))
        }
    }

    /// The distro engine's side, called in process.
    struct Host(Arc<RemoteAccess>);

    #[async_trait::async_trait]
    impl Guest for Host {
        async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            match self.0.dispatch(method, params).await? {
                RpcReply::Value(value) => Ok(value),
                RpcReply::Stream(_) => Err(RpcError::Failed("a stream".into())),
            }
        }

        async fn watch(
            &self,
            method: &str,
            params: Value,
        ) -> Result<BoxStream<'static, Value>, RpcError> {
            match self.0.dispatch(method, params).await? {
                RpcReply::Stream(stream) => Ok(stream),
                RpcReply::Value(_) => Err(RpcError::Failed("a value".into())),
            }
        }
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn fingerprint(data_dir: &std::path::Path) -> String {
        halterio_remote::Identity::load_or_create(data_dir)
            .unwrap()
            .fingerprint()
    }

    #[tokio::test]
    async fn pairs_over_loopback_with_every_scope() {
        let host_dir = tempfile::tempdir().unwrap();
        let windows_dir = tempfile::tempdir().unwrap();
        let host = RemoteAccess::new(host_dir.path(), "wsl-ubuntu");
        host.attach(Arc::new(Nothing)).await;
        let peers = RemotePeers::new(windows_dir.path(), "windows");
        let port = free_port();

        let id = pair(
            &Host(host.clone()),
            &peers,
            &fingerprint(windows_dir.path()),
            port,
        )
        .await
        .unwrap();
        assert_eq!(id, "wsl-ubuntu");
        assert!(peers.is_host("wsl-ubuntu"));

        let devices = Host(host.clone())
            .call(methods::LIST_PAIRED_DEVICES, json!({}))
            .await
            .unwrap();
        let device = &devices["devices"][0];
        assert_eq!(
            device["fingerprint"],
            json!(fingerprint(windows_dir.path())),
            "{devices}"
        );
        assert_eq!(device["scopes"], json!(EVERY_SCOPE), "{devices}");
        peers.stop();
        host.stop().await;
    }

    #[tokio::test]
    async fn a_request_with_another_key_is_refused() {
        let host_dir = tempfile::tempdir().unwrap();
        let windows_dir = tempfile::tempdir().unwrap();
        let host = RemoteAccess::new(host_dir.path(), "wsl-ubuntu");
        host.attach(Arc::new(Nothing)).await;
        let peers = RemotePeers::new(windows_dir.path(), "windows");

        let error = pair(&Host(host.clone()), &peers, "not-this-key", free_port())
            .await
            .unwrap_err();
        // Whichever side notices first: this engine's refusal, or the
        // rejected handshake.
        assert!(
            error.contains("another program") || error.contains("failed"),
            "{error}"
        );
        assert!(!peers.is_host("wsl-ubuntu"));
        let devices = Host(host.clone())
            .call(methods::LIST_PAIRED_DEVICES, json!({}))
            .await
            .unwrap();
        assert_eq!(devices["devices"], json!([]), "{devices}");
        peers.stop();
        host.stop().await;
    }

    #[tokio::test]
    async fn a_port_the_host_cannot_bind_is_reported() {
        let host_dir = tempfile::tempdir().unwrap();
        let host = RemoteAccess::new(host_dir.path(), "wsl-ubuntu");
        host.attach(Arc::new(Nothing)).await;
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let error = enable_link(&Host(host.clone()), port).await.unwrap_err();
        assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
        host.stop().await;
    }
}
