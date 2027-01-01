//! [`ScopedService`]: the engine's RPC surface as one paired device sees it.
//!
//! The host wraps its `RpcService` once per Direct Link connection. Every call
//! goes through [`policy::check`] before it reaches a handler, so handlers
//! stay as they are (design §3).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use async_trait::async_trait;
use halterio_rpc::{RpcError, RpcReply, RpcService};

// The audit and the log keep method names and chat ids cut short: both come
// from the device, and an envelope can be 16 MiB.
use crate::audit::{Audit, AuditEntry, Outcome, clip};
use crate::policy::{self, Relay, Scopes};

/// A paired device's live scopes, shared between its connections and the
/// device store. Changing them takes effect on the next call; streams already
/// running keep going until the connection drops, so revoking also closes the
/// device's connections.
#[derive(Clone, Debug)]
pub struct Grant(Arc<AtomicU8>);

impl Grant {
    pub fn new(scopes: Scopes) -> Grant {
        Grant(Arc::new(AtomicU8::new(scopes.bits())))
    }

    pub fn scopes(&self) -> Scopes {
        Scopes::from_bits(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, scopes: Scopes) {
        self.0.store(scopes.bits(), Ordering::Release);
    }

    /// Deny every further call.
    pub fn revoke(&self) {
        self.set(Scopes::NONE);
    }
}

/// `inner` filtered by the scope policy for one paired device.
pub struct ScopedService {
    inner: Arc<dyn RpcService>,
    /// What a device holding [`Scope::Cloud`](crate::Scope::Cloud) is served
    /// instead ([`Self::with_cloud`]).
    cloud: Option<Arc<dyn RpcService>>,
    host_device_id: String,
    device_id: String,
    grant: Grant,
    audit: Option<Arc<Audit>>,
    relay: Option<Relay>,
    /// The session comes through the account relay.
    relayed: bool,
}

impl ScopedService {
    /// `host_device_id` is the serving engine's own device id: calls may
    /// name it as `targetDeviceId`, never another device. `device_id` is the
    /// paired device's, for logs.
    pub fn new(
        inner: Arc<dyn RpcService>,
        host_device_id: impl Into<String>,
        device_id: impl Into<String>,
        grant: Grant,
    ) -> ScopedService {
        ScopedService {
            inner,
            cloud: None,
            host_device_id: host_device_id.into(),
            device_id: device_id.into(),
            grant,
            audit: None,
            relay: None,
            relayed: false,
        }
    }

    /// The session comes through the account relay
    /// ([`policy::DIRECT_ONLY`]).
    pub fn over_account_relay(mut self, relayed: bool) -> ScopedService {
        self.relayed = relayed;
        self
    }

    /// Let calls also name the devices `relay` says the host passes calls on
    /// to ([`policy::check_relayed`]).
    pub fn with_relay(mut self, relay: Option<Relay>) -> ScopedService {
        self.relay = relay;
        self
    }

    /// Serve `cloud` instead of the inner service on calls made while the
    /// device holds `cloud` (design §5.3a): the views and routes that also
    /// reach the host's Cloud computers. Picked per call from the live
    /// grant, so a change of scopes applies to the next call; the host
    /// closes the device's connections when `cloud` is granted or taken
    /// away, so its streams reopen in the view it now has
    /// ([`crate::RemoteHost::update_device`]).
    pub fn with_cloud(mut self, cloud: Option<Arc<dyn RpcService>>) -> ScopedService {
        self.cloud = cloud;
        self
    }

    /// Record every call in `audit`.
    pub fn with_audit(mut self, audit: Arc<Audit>) -> ScopedService {
        self.audit = Some(audit);
        self
    }

    fn record(
        &self,
        method: &str,
        chat_id: Option<String>,
        target: Option<&str>,
        outcome: Outcome,
    ) {
        let Some(audit) = &self.audit else { return };
        let entry = AuditEntry::call(
            crate::host::unix_now(),
            self.device_id.clone(),
            method,
            chat_id.as_deref(),
            outcome,
        );
        audit.record(match target {
            Some(target) => entry.with_target(target),
            None => entry,
        });
    }
}

/// A paired device starting an agent sign-in is the device whose browser
/// finishes it: name it as the requester when the call doesn't (the phone
/// calls the host directly). The host then picks a sign-in that works in a
/// browser elsewhere, such as `codex login --device-auth`
/// (docs/design/agent-sign-in.md §3.2). A requester the call names is kept:
/// a computer driving this one stamps its own id.
fn stamp_login_requester(method: &str, params: &mut serde_json::Value, device_id: &str) {
    if method != halterio_rpc::methods::START_AGENT_LOGIN {
        return;
    }
    let Some(object) = params.as_object_mut() else {
        return;
    };
    let named = object
        .get("requesterDeviceId")
        .and_then(|v| v.as_str())
        .is_some_and(|id| !id.is_empty());
    if !named {
        object.insert("requesterDeviceId".into(), serde_json::json!(device_id));
    }
}

#[async_trait]
impl RpcService for ScopedService {
    async fn handle(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let chat_id = self
            .audit
            .as_ref()
            .and_then(|_| params.get("chatId")?.as_str())
            .map(str::to_string);
        // D-07: a call passed on to another device says which.
        let target = self
            .audit
            .as_ref()
            .and_then(|_| params.get("targetDeviceId")?.as_str())
            .filter(|target| *target != self.host_device_id)
            .map(str::to_string);
        let relays = |id: &str| self.relay.as_ref().and_then(|relay| relay(id));
        let scopes = self.grant.scopes();
        let allowed = if self.relayed && policy::DIRECT_ONLY.contains(&method) {
            Err(policy::Denied::DirectOnly {
                method: method.to_string(),
            })
        } else {
            policy::check_relayed(scopes, &self.host_device_id, &relays, method, &params)
        };
        if let Err(denied) = allowed {
            let why = denied.to_string();
            tracing::info!(device = %self.device_id, method = clip(method), denied = clip(&why), "remote: call denied");
            self.record(method, chat_id, target.as_deref(), Outcome::Denied);
            return Err(RpcError::Failed(format!("forbidden: {denied}")));
        }
        stamp_login_requester(method, &mut params, &self.device_id);
        let inner = match &self.cloud {
            Some(cloud) if scopes.contains(crate::Scope::Cloud) => cloud,
            _ => &self.inner,
        };
        // The engine's handlers see who called (`halterio_rpc::caller`),
        // whatever the transport set: a paired device, never this computer's
        // own app.
        let caller = halterio_rpc::Caller::DirectLink {
            device_id: self.device_id.clone(),
        };
        // A computer's access page needs the actual grant on this connection.
        // EngineInfo is otherwise shared across clients, so add it to this
        // caller's successful reply only, after the normal policy check.
        let include_grant = method == halterio_rpc::methods::ENGINE_INFO
            && params.get("includeGrantedScopes").and_then(|v| v.as_bool()) == Some(true);
        let mut reply = halterio_rpc::narrowed_to(caller, inner.handle(method, params)).await;
        if include_grant && let Ok(RpcReply::Value(serde_json::Value::Object(info))) = &mut reply {
            info.insert("grantedScopes".into(), serde_json::json!(scopes));
        }
        let outcome = if reply.is_ok() {
            Outcome::Ok
        } else {
            Outcome::Error
        };
        self.record(method, chat_id, target.as_deref(), outcome);
        reply
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use halterio_rpc::methods;
    use serde_json::json;

    use super::*;
    use crate::policy::Scope;

    /// Records what reaches the handlers.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    #[async_trait]
    impl RpcService for Recorder {
        async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            self.0.lock().unwrap().push(method.to_string());
            Ok(RpcReply::Value(json!({ "ok": true })))
        }
    }

    fn scoped(scopes: Scopes) -> (Arc<Recorder>, Grant, ScopedService) {
        let inner = Arc::new(Recorder::default());
        let grant = Grant::new(scopes);
        let service = ScopedService::new(inner.clone(), "host-1", "phone-1", grant.clone());
        (inner, grant, service)
    }

    async fn call(
        service: &ScopedService,
        method: &str,
        params: serde_json::Value,
    ) -> Result<(), String> {
        service
            .handle(method, params)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Pages never go through Halterio's servers, whatever the scopes; the
    /// rest of the session does.
    #[tokio::test]
    async fn the_account_relay_carries_no_pages() {
        let scopes = Scopes::computer().with(Scope::Terminal);
        for method in policy::DIRECT_ONLY {
            let (inner, _, service) = scoped(scopes);
            call(&service, method, json!({})).await.unwrap();
            let service = service.over_account_relay(true);
            let refused = call(&service, method, json!({})).await.unwrap_err();
            assert!(refused.contains("direct connection"), "{refused}");
            call(&service, methods::WATCH_CHATS, json!({})).await.unwrap();
            assert_eq!(*inner.0.lock().unwrap(), [method, methods::WATCH_CHATS]);
        }
    }

    #[tokio::test]
    async fn denied_calls_never_reach_a_handler() {
        let (inner, _, service) = scoped(Scopes::phone());
        assert_eq!(
            call(&service, methods::WATCH_CHATS, json!({})).await,
            Ok(())
        );
        assert_eq!(
            call(&service, methods::READ_WORKSPACE_FILE, json!({})).await,
            Err("forbidden: ReadWorkspaceFile needs the workspace scope".into())
        );
        assert_eq!(
            call(&service, methods::SIGN_OUT, json!({})).await,
            Err("forbidden: SignOut is not available to paired devices".into())
        );
        assert_eq!(
            call(
                &service,
                methods::QUEUE_COMMAND,
                json!({"targetDeviceId": "laptop"})
            )
            .await,
            Err("forbidden: paired devices can't forward calls to other devices".into())
        );
        assert_eq!(*inner.0.lock().unwrap(), [methods::WATCH_CHATS]);
    }

    #[tokio::test]
    async fn engine_info_shows_only_this_connections_grant_when_requested() {
        async fn read(service: &ScopedService, params: serde_json::Value) -> serde_json::Value {
            let reply = service.handle(methods::ENGINE_INFO, params).await.unwrap();
            let RpcReply::Value(info) = reply else {
                panic!("EngineInfo must be a value");
            };
            info
        }
        let params = json!({"includeGrantedScopes": true});
        let (inner, grant, service) = scoped(Scopes::phone());
        assert_eq!(read(&service, json!({})).await, json!({"ok": true}));
        assert_eq!(
            read(&service, params.clone()).await["grantedScopes"],
            json!(["observe", "drive", "review"])
        );
        let browser = ScopedService::new(
            inner.clone(),
            "host-1",
            "browser",
            Grant::new(crate::AccountKind::Browser.default_scopes()),
        )
        .over_account_relay(true);
        assert_eq!(
            read(&browser, params.clone()).await["grantedScopes"],
            json!(["observe", "drive", "review", "workspace"])
        );
        grant.set(Scopes::phone().with(Scope::Cloud));
        assert_eq!(
            read(&service, params.clone()).await,
            json!({"ok": true, "grantedScopes": ["observe", "drive", "review", "cloud"]})
        );
        grant.revoke();
        assert!(call(&service, methods::ENGINE_INFO, params).await.is_err());
        assert_eq!(inner.0.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn rescoping_and_revoking_apply_to_the_next_call() {
        let (_, grant, service) = scoped(Scopes::phone());
        assert!(
            call(&service, methods::OPEN_TERMINAL, json!({}))
                .await
                .is_err()
        );
        grant.set(Scopes::phone().with(Scope::Terminal));
        assert_eq!(
            call(&service, methods::OPEN_TERMINAL, json!({})).await,
            Ok(())
        );
        grant.revoke();
        assert!(
            call(&service, methods::WATCH_CHATS, json!({}))
                .await
                .is_err()
        );
    }

    /// Security review 2026-10-28, R-04: a device with no useful scope
    /// can't grow the audit (memory and `audit.jsonl`) with huge names.
    #[tokio::test]
    async fn the_audit_keeps_short_method_names_and_chat_ids() {
        let audit = Arc::new(Audit::in_memory());
        let (_, _, service) = scoped(Scopes::NONE);
        let service = service.with_audit(audit.clone());
        let huge = "é".repeat(1 << 20);
        assert!(
            call(&service, &huge, json!({ "chatId": huge }))
                .await
                .is_err()
        );
        let entry = &audit.list(None)[0];
        assert_eq!(entry.outcome, Outcome::Denied);
        assert!(entry.method.len() <= crate::audit::MAX_FIELD && huge.starts_with(&entry.method));
        let chat = entry.chat_id.as_deref().unwrap();
        assert!(chat.len() <= crate::audit::MAX_FIELD && huge.starts_with(chat));
    }

    /// D-07: a call for another device says which in the audit; one for
    /// this computer doesn't.
    #[tokio::test]
    async fn the_audit_names_the_device_a_call_was_for() {
        let audit = Arc::new(Audit::in_memory());
        let (_, _, service) = scoped(Scopes::phone());
        let service = service.with_audit(audit.clone());
        let _ = call(
            &service,
            halterio_rpc::methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "host-1" }),
        )
        .await;
        let _ = call(
            &service,
            halterio_rpc::methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "laptop" }),
        )
        .await;
        let entries = audit.list(None);
        let targets: Vec<_> = entries
            .iter()
            .map(|e| e.target_device_id.as_deref())
            .collect();
        assert!(targets.contains(&None), "{entries:?}");
        assert!(targets.contains(&Some("laptop")), "{entries:?}");
        let laptop = entries
            .iter()
            .find(|e| e.target_device_id.is_some())
            .unwrap();
        assert!(laptop.summary().ends_with(" on laptop"), "{}", laptop.summary());
    }

    /// Answers with who called.
    struct Who;

    #[async_trait]
    impl RpcService for Who {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(json!(format!(
                "{:?}",
                halterio_rpc::caller()
            ))))
        }
    }

    /// Security review 2026-11-26, A-09: the engine's handlers tell a paired
    /// device from this computer's own app, whatever the transport set, and
    /// a call that crossed the relay first stays a relay peer.
    #[tokio::test]
    async fn handlers_see_the_paired_device_as_the_caller() {
        let service = ScopedService::new(
            Arc::new(Who),
            "host-1",
            "phone-1",
            Grant::new(Scopes::phone()),
        );
        let who = |reply: Result<RpcReply, RpcError>| match reply {
            Ok(RpcReply::Value(value)) => value,
            _ => panic!("no reply"),
        };
        let direct = "DirectLink { device_id: \"phone-1\" }";
        assert_eq!(
            who(service.handle(methods::WATCH_CHATS, json!({})).await),
            direct
        );
        let as_local = halterio_rpc::with_caller(
            halterio_rpc::Caller::Local,
            service.handle(methods::WATCH_CHATS, json!({})),
        );
        assert_eq!(who(as_local.await), direct);
        let via_relay = halterio_rpc::with_caller(
            halterio_rpc::Caller::Peer,
            service.handle(methods::WATCH_CHATS, json!({})),
        );
        assert_eq!(who(via_relay.await), "Peer");
    }

    /// Records each call's params.
    #[derive(Default)]
    struct Params(Mutex<Vec<serde_json::Value>>);

    #[async_trait]
    impl RpcService for Params {
        async fn handle(&self, _: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
            self.0.lock().unwrap().push(params);
            Ok(RpcReply::Value(json!({ "ok": true })))
        }
    }

    /// A sign-in the phone starts on the host names the phone as the device
    /// with the browser; a computer's own stamp stays.
    #[tokio::test]
    async fn a_paired_device_is_the_requester_of_its_sign_ins() {
        let inner = Arc::new(Params::default());
        let service = ScopedService::new(
            inner.clone(),
            "host-1",
            "phone-1",
            Grant::new(Scopes::phone().with(Scope::Admin)),
        );
        for params in [
            json!({ "harness": "codex" }),
            json!({ "harness": "codex", "requesterDeviceId": "" }),
            json!({ "harness": "codex", "requesterDeviceId": "laptop-1" }),
        ] {
            assert_eq!(
                call(&service, methods::START_AGENT_LOGIN, params).await,
                Ok(())
            );
        }
        assert_eq!(
            call(
                &service,
                methods::POLL_AGENT_LOGIN,
                json!({ "loginId": "l" })
            )
            .await,
            Ok(())
        );
        let seen = inner.0.lock().unwrap();
        let requesters: Vec<_> = seen
            .iter()
            .map(|p| p.get("requesterDeviceId").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(
            requesters,
            [Some("phone-1"), Some("phone-1"), Some("laptop-1"), None]
        );
    }

    /// Names what served it.
    struct Named(&'static str);

    #[async_trait]
    impl RpcService for Named {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(json!({ "by": self.0 })))
        }
    }

    async fn served_by(service: &ScopedService, method: &str) -> Result<String, String> {
        match service.handle(method, json!({})).await {
            Ok(RpcReply::Value(v)) => Ok(v["by"].as_str().unwrap().to_string()),
            Ok(RpcReply::Stream(_)) => unreachable!(),
            Err(e) => Err(e.to_string()),
        }
    }

    /// A device with `cloud` gets the Cloud build of the service, picked on
    /// every call from the live grant; without it, the plain one.
    #[tokio::test]
    async fn the_cloud_service_serves_only_while_the_device_holds_cloud() {
        let grant = Grant::new(Scopes::phone());
        let service =
            ScopedService::new(Arc::new(Named("plain")), "host-1", "phone-1", grant.clone())
                .with_cloud(Some(Arc::new(Named("cloud"))));
        assert_eq!(
            served_by(&service, methods::WATCH_CHATS).await.as_deref(),
            Ok("plain")
        );
        assert!(
            served_by(&service, methods::CLOUD_COMPUTERS)
                .await
                .unwrap_err()
                .contains("needs the cloud scope")
        );
        grant.set(Scopes::phone().with(Scope::Cloud));
        assert_eq!(
            served_by(&service, methods::WATCH_CHATS).await.as_deref(),
            Ok("cloud")
        );
        assert_eq!(
            served_by(&service, methods::CLOUD_COMPUTERS)
                .await
                .as_deref(),
            Ok("cloud")
        );
        grant.set(Scopes::phone());
        assert_eq!(
            served_by(&service, methods::WATCH_CHATS).await.as_deref(),
            Ok("plain")
        );
        // A host without a Cloud build serves the plain one either way.
        let plain = ScopedService::new(
            Arc::new(Named("plain")),
            "host-1",
            "phone-1",
            Grant::new(Scopes::phone().with(Scope::Cloud)),
        );
        assert_eq!(
            served_by(&plain, methods::WATCH_CHATS).await.as_deref(),
            Ok("plain")
        );
    }

    /// Over the real dispatch loop, a denial is an ordinary error reply.
    #[tokio::test]
    async fn denials_reach_the_client_as_errors() {
        let (_, _, service) = scoped(Scopes::phone());
        let client = halterio_rpc::memory_client(Arc::new(service));
        assert!(client.call(methods::WATCH_CHATS, json!({})).await.is_ok());
        let err = client
            .call(methods::OPEN_TERMINAL, json!({}))
            .await
            .expect_err("terminal is opt-in");
        assert!(
            err.to_string().contains("needs the terminal scope"),
            "{err}"
        );
    }
}
