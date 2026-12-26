//! Server side: dispatch loop over string frames + the WebSocket acceptor.

use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{ClientFrame, RpcError, RpcReply, RpcService, ServerFrame};

/// Serve one connection: read client frames from `inbound`, write server frames to `out`.
/// Returns when `inbound` closes; all in-flight request tasks are aborted on exit.
pub async fn serve_connection(
    service: Arc<dyn RpcService>,
    out: mpsc::Sender<String>,
    inbound: mpsc::Receiver<String>,
) {
    serve_connection_as(crate::Caller::Local, service, out, inbound).await
}

/// [`serve_connection`] for calls made by `caller` (Halterio: agents' MCP
/// servers and other devices are told apart from this device's app).
pub async fn serve_connection_as(
    caller: crate::Caller,
    service: Arc<dyn RpcService>,
    out: mpsc::Sender<String>,
    mut inbound: mpsc::Receiver<String>,
) {
    // Halterio: an agent's token reaches only what its MCP server calls.
    let service = if caller == crate::Caller::Agent {
        crate::agent_scope::scoped(service)
    } else {
        service
    };
    let mut running: HashMap<u64, tokio::task::AbortHandle> = HashMap::new();
    // Calls whose id a later call reused: no longer cancellable by id, but
    // they still end with the connection.
    let mut shadowed: Vec<tokio::task::AbortHandle> = Vec::new();
    while let Some(payload) = inbound.recv().await {
        // ndjson: a transport may batch several frames per message.
        for line in payload.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let frame: ClientFrame = match serde_json::from_str(line) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(error = %err, "rpc: dropping malformed client frame");
                    continue;
                }
            };
            running.retain(|_, task| !task.is_finished());
            shadowed.retain(|task| !task.is_finished());
            if frame.cancel {
                if let Some(task) = running.remove(&frame.id) {
                    task.abort();
                }
                continue;
            }
            let Some(method) = frame.method else {
                tracing::warn!(id = frame.id, "rpc: frame has neither method nor cancel");
                continue;
            };
            let task = tokio::spawn(crate::with_caller(
                crate::Caller::served(caller.clone(), frame.origin.as_ref()),
                handle_request(service.clone(), out.clone(), frame.id, method, frame.params),
            ));
            if let Some(earlier) = running.insert(frame.id, task.abort_handle()) {
                shadowed.push(earlier);
            }
        }
    }
    for task in running.into_values().chain(shadowed) {
        task.abort();
    }
}

async fn handle_request(
    service: Arc<dyn RpcService>,
    out: mpsc::Sender<String>,
    id: u64,
    method: String,
    params: serde_json::Value,
) {
    let send = |frame: ServerFrame| {
        let out = out.clone();
        async move {
            match serde_json::to_string(&frame) {
                Ok(json) => out.send(json).await.map_err(|_| RpcError::Closed),
                Err(err) => {
                    tracing::error!(error = %err, "rpc: failed to serialize server frame");
                    Err(RpcError::Closed)
                }
            }
        }
    };
    match service.handle(&method, params).await {
        Ok(RpcReply::Value(value)) => {
            let _ = send(ServerFrame {
                id,
                ok: Some(value),
                ..Default::default()
            })
            .await;
        }
        Ok(RpcReply::Stream(mut stream)) => {
            // Only the versioned checkout-PR stream uses an explicit readiness
            // frame. Sending it for legacy streams would make older clients remove
            // their pending stream as if it were a unary response.
            if method == crate::methods::WATCH_CHECKOUT_CHANGE_REQUEST
                && send(ServerFrame {
                    id,
                    ok: Some(serde_json::json!({ "stream": true })),
                    ..Default::default()
                })
                .await
                .is_err()
            {
                return;
            }
            while let Some(item) = stream.next().await {
                if send(ServerFrame {
                    id,
                    item: Some(item),
                    ..Default::default()
                })
                .await
                .is_err()
                {
                    return; // connection gone
                }
            }
            let _ = send(ServerFrame {
                id,
                done: true,
                ..Default::default()
            })
            .await;
        }
        Err(err) => {
            let _ = send(ServerFrame {
                id,
                err: Some(err.to_string()),
                ..Default::default()
            })
            .await;
        }
    }
}

/// Accept WebSocket connections forever, serving each with `service`.
///
/// Every handshake must present `Authorization: Bearer {token}` — the
/// per-start secret the engine published at `{data_dir}/ipc/ipc-token`
/// ([`crate::ipc_auth`]). Loopback alone is not an identity: any local
/// process (another OS user, a sandboxed app, a container sharing the host
/// network) can open this port, and the engine behind it can start agents and
/// broker vault grants.
pub async fn serve_ws_listener(listener: TcpListener, service: Arc<dyn RpcService>, token: String) {
    serve_ws_listener_scoped(listener, service, token, None).await
}

/// [`serve_ws_listener`] that also takes `agent`, the agent-scoped token
/// (`{data_dir}/ipc-token-agent`): a connection that presents it is served
/// as [`crate::Caller::Agent`] (Halterio).
pub async fn serve_ws_listener_scoped(
    listener: TcpListener,
    service: Arc<dyn RpcService>,
    token: String,
    agent: Option<String>,
) {
    let token: Arc<str> = token.into();
    let agent: Option<Arc<str>> = agent.map(Into::into);
    let nonces = Arc::new(SeenNonces::default());
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                tracing::debug!(%peer, "rpc: connection accepted");
                tokio::spawn(serve_ws_socket(
                    stream,
                    service.clone(),
                    token.clone(),
                    agent.clone(),
                    nonces.clone(),
                ));
            }
            Err(err) => {
                tracing::warn!(error = %err, "rpc: accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// Client nonces this listener has accepted (LO-9): one proof is served
/// once, so a proof seen on its way to this engine can't be used again.
/// It does NOT stop a proof a squatter captured: the client sends its proof
/// before the engine proves anything, so that nonce never reached this
/// set (review F2-16). What stops that replay is the token itself: every
/// start mints a new one before it binds the port (`serve_ipc`), and a
/// start that can't bind exits; a captured proof is only good for the
/// token it was made with. Never retry a bind with the same token. Past the
/// cap the oldest nonce is forgotten.
#[derive(Default)]
struct SeenNonces(std::sync::Mutex<(std::collections::HashSet<String>, std::collections::VecDeque<String>)>);

impl SeenNonces {
    const CAP: usize = 65_536;

    /// `true` the first time `nonce` is seen.
    fn first_use(&self, nonce: &str) -> bool {
        let mut guard = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (set, order) = &mut *guard;
        if !set.insert(nonce.to_owned()) {
            return false;
        }
        order.push_back(nonce.to_owned());
        while order.len() > Self::CAP {
            if let Some(old) = order.pop_front() {
                set.remove(&old);
            }
        }
        true
    }
}

async fn serve_ws_socket(
    stream: TcpStream,
    service: Arc<dyn RpcService>,
    token: Arc<str>,
    agent: Option<Arc<str>>,
    nonces: Arc<SeenNonces>,
) {
    // Which bearer the handshake presented: the full one or the agent's.
    let as_agent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_agent = as_agent.clone();
    // Two independent gates, both required:
    //
    // 1. Origin. Native viewports dial this socket without an `Origin`
    //    header. A browser always attaches `Origin` to a WebSocket handshake
    //    and cannot forge or suppress it from script, and WebSockets are
    //    exempt from the Same-Origin Policy — so only rejecting any handshake
    //    that carries `Origin` keeps a page the user happens to visit from
    //    reaching this local socket. Keep this check.
    // 2. Bearer. Any local process can still dial without `Origin`; only one
    //    that can read the owner-only `{data_dir}/ipc/ipc-token` knows the token.
    //    Compared in constant time; the presented value is never logged.
    //
    // The large `Err` (ErrorResponse) is the shape tungstenite's Callback
    // trait requires; it can't be boxed away here.
    #[allow(clippy::result_large_err)]
    let authorize = |req: &HandshakeRequest, resp: HandshakeResponse| {
        if let Some(origin) = req.headers().get("origin") {
            tracing::warn!(
                origin = %String::from_utf8_lossy(origin.as_bytes()),
                "rpc: rejecting handshake carrying an Origin header (cross-origin browser dial)"
            );
            let mut err = ErrorResponse::new(Some("origin not allowed on local IPC".to_string()));
            *err.status_mut() = StatusCode::FORBIDDEN;
            return Err(err);
        }
        let presented = req
            .headers()
            .get(tokio_tungstenite::tungstenite::http::header::AUTHORIZATION)
            .map(|value| value.as_bytes());
        // LO-9: a client that sends a nonce proves the token with an HMAC
        // instead of showing it, and gets the engine's proof back. One that
        // doesn't (an older app) shows the bearer, as before.
        let nonce = req
            .headers()
            .get(crate::ipc_auth::NONCE_HEADER)
            .map(|value| value.as_bytes())
            .filter(|nonce| crate::ipc_auth::valid_nonce(nonce))
            .and_then(|nonce| std::str::from_utf8(nonce).ok());
        let matches = |candidate: &str| match nonce {
            Some(nonce) => {
                crate::ipc_auth::client_proof_matches(candidate, nonce, presented)
                    || crate::ipc_auth::bearer_matches(candidate, presented)
            }
            None => crate::ipc_auth::bearer_matches(candidate, presented),
        };
        let full = matches(&token);
        let agent_token = !full && agent.as_deref().is_some_and(matches);
        saw_agent.store(agent_token, std::sync::atomic::Ordering::Release);
        if let Some(nonce) = nonce
            && (full || agent_token)
            && !nonces.first_use(nonce)
        {
            tracing::warn!("rpc: rejecting IPC handshake that reuses a nonce");
            let mut err = ErrorResponse::new(Some("IPC nonce already used".to_string()));
            *err.status_mut() = StatusCode::UNAUTHORIZED;
            return Err(err);
        }
        if !full && !agent_token {
            tracing::warn!(
                presented = presented.is_some(),
                "rpc: rejecting IPC handshake without the engine's bearer token"
            );
            let mut err = ErrorResponse::new(Some(
                "missing or wrong IPC token (see {data_dir}/ipc/ipc-token)".to_string(),
            ));
            *err.status_mut() = StatusCode::UNAUTHORIZED;
            return Err(err);
        }
        let mut resp = resp;
        if let Some(nonce) = nonce {
            let matched = if full { &*token } else { agent.as_deref().unwrap_or_default() };
            let proof = crate::ipc_auth::engine_proof(matched, nonce);
            if let Ok(value) = proof.parse() {
                resp.headers_mut().insert(crate::ipc_auth::PROOF_HEADER, value);
            }
        }
        Ok(resp)
    };
    let ws = match tokio_tungstenite::accept_hdr_async_with_config(
        stream,
        authorize,
        Some(crate::ws::config()),
    )
    .await
    {
        Ok(ws) => ws,
        Err(err) => {
            tracing::warn!(error = %err, "rpc: websocket handshake failed");
            return;
        }
    };
    let (out_tx, out_rx) = mpsc::channel::<String>(256);
    let (in_tx, in_rx) = mpsc::channel::<String>(256);

    // Pump: socket <-> string channels. Ends when either side closes.
    let pump = tokio::spawn(async move {
        if let Some(reason) = crate::ws::pump(ws, out_rx, in_tx).await {
            tracing::warn!(%reason, "rpc: lost a viewport connection");
        }
    });

    let caller = if as_agent.load(std::sync::atomic::Ordering::Acquire) {
        crate::Caller::Agent
    } else {
        crate::Caller::Local
    };
    serve_connection_as(caller, service, out_tx, in_rx).await;
    pump.abort();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::sync::mpsc;

    use super::serve_connection;
    use crate::{RpcError, RpcReply, RpcService};

    /// Streams that never yield; counts the calls started and the streams
    /// dropped.
    struct Quiet {
        started: Arc<AtomicUsize>,
        dropped: Arc<AtomicUsize>,
    }

    struct Dropped(Arc<AtomicUsize>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl RpcService for Quiet {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            self.started.fetch_add(1, Ordering::SeqCst);
            let guard = Dropped(self.dropped.clone());
            let stream = futures::stream::unfold(guard, |guard| async move {
                std::future::pending::<()>().await;
                Some((serde_json::Value::Null, guard))
            });
            Ok(RpcReply::Stream(Box::pin(stream)))
        }
    }

    /// Security review 2026-10-28 (docs/security/remote-control-review.md,
    /// R-06): a peer that reuses a request id must not leave the earlier call
    /// running after its connection ends (a revoked Direct Link device, say).
    #[tokio::test]
    async fn calls_with_a_reused_id_end_with_the_connection() {
        let (started, dropped) = (Arc::default(), Arc::<AtomicUsize>::default());
        let service = Quiet {
            started: Arc::clone(&started),
            dropped: dropped.clone(),
        };
        let (out_tx, _out_rx) = mpsc::channel(16);
        let (in_tx, in_rx) = mpsc::channel(16);
        let server = tokio::spawn(serve_connection(Arc::new(service), out_tx, in_rx));
        for _ in 0..3 {
            in_tx
                .send(r#"{"id":1,"method":"WatchChats","params":{}}"#.into())
                .await
                .unwrap();
        }
        while started.load(Ordering::SeqCst) < 3 {
            tokio::task::yield_now().await;
        }
        drop(in_tx);
        server.await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while dropped.load(Ordering::SeqCst) < 3 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("every call is aborted");
    }
}
