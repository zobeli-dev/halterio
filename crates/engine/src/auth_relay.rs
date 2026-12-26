//! The account relay (web app, phones) never reaches this computer's
//! Halterio account: signing in or out, listing, creating or choosing an
//! organization stay with the person at the computer, as Direct Link already
//! has them (`LocalOnly` in `halterio_remote::policy`). Otherwise any signed-in
//! peer of the account could sign this computer out or move it to another
//! organization.

use std::sync::Arc;

use halterio_rpc::{RpcError, RpcReply, RpcService};
use serde_json::Value;

use crate::rpc::AuthRpc;

pub(crate) const RELAY_REFUSAL: &str =
    "Your Halterio account is only managed on the computer itself.";

/// Wrap the service the account relay serves so the whole Auth group
/// ([`AuthRpc::handles`]) is refused before it reaches the engine.
pub fn refuse_over_relay(inner: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
    struct LocalOnly(Arc<dyn RpcService>);

    #[async_trait::async_trait]
    impl RpcService for LocalOnly {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if AuthRpc::handles(method) {
                return Err(RpcError::Failed(RELAY_REFUSAL.into()));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_rpc::methods;
    use serde_json::json;
    use std::sync::Mutex;

    /// Records what reaches the engine behind the wrapper.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl RpcService for Recorder {
        async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
            self.0.lock().unwrap().push(method.to_string());
            RpcReply::value(&json!({}))
        }
    }

    const AUTH_GROUP: [&str; 8] = [
        methods::AUTH_STATUS,
        methods::SIGN_IN,
        methods::SIGN_IN_HEADLESS,
        methods::COMPLETE_SIGN_IN,
        methods::SIGN_OUT,
        methods::LIST_ORGS,
        methods::CREATE_ORG,
        methods::SELECT_ORG,
    ];

    #[tokio::test]
    async fn the_relay_refuses_the_auth_group_and_passes_the_rest() {
        let engine = Arc::new(Recorder::default());
        let relay = refuse_over_relay(engine.clone());
        for method in AUTH_GROUP {
            match relay.handle(method, json!({})).await {
                Err(RpcError::Failed(message)) => assert_eq!(message, RELAY_REFUSAL, "{method}"),
                Err(other) => panic!("{method}: unexpected error {other:?}"),
                Ok(_) => panic!("{method} crossed the relay"),
            }
        }
        assert!(
            engine.0.lock().unwrap().is_empty(),
            "a refused call reached the engine"
        );

        for method in [
            methods::MUTATE,
            methods::GET_CHANGE_REQUEST,
            methods::ENGINE_INFO,
        ] {
            assert!(relay.handle(method, json!({})).await.is_ok(), "{method}");
        }
        assert_eq!(engine.0.lock().unwrap().len(), 3);
    }

    /// The engine's own relay service carries the wrapper: what the account
    /// relay serves refuses the Auth group, while the local IPC service still
    /// reaches it.
    #[tokio::test]
    async fn the_engines_relay_service_refuses_the_auth_group() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            Arc::new(crate::registry::HarnessRegistry::new()),
            halterio_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let relay = core.relay_service();
        for method in AUTH_GROUP {
            match relay.handle(method, json!({})).await {
                Err(RpcError::Failed(message)) => assert_eq!(message, RELAY_REFUSAL, "{method}"),
                Err(other) => panic!("{method}: unexpected error {other:?}"),
                Ok(_) => panic!("{method} crossed the relay"),
            }
        }
        assert!(relay.handle(methods::ENGINE_INFO, json!({})).await.is_ok());

        // Locally the same call reaches the Auth dispatcher (which has no
        // account to act on in a local profile) instead of the refusal.
        let local = core.rpc_service();
        match local.handle(methods::SIGN_OUT, json!({})).await {
            Err(RpcError::Failed(message)) => assert_ne!(message, RELAY_REFUSAL),
            Err(_) | Ok(_) => {}
        }
        core.shutdown().await;
    }

    /// Every method the Auth dispatcher serves is in the group the relay
    /// refuses, so a method added to `AuthRpc` is refused without a second
    /// list to keep in step.
    #[test]
    fn the_auth_group_is_exactly_what_auth_rpc_handles() {
        let handled: Vec<&str> = methods::ALL
            .iter()
            .copied()
            .filter(|m| AuthRpc::handles(m))
            .collect();
        let mut expected = AUTH_GROUP.to_vec();
        expected.sort_unstable();
        let mut handled = handled;
        handled.sort_unstable();
        assert_eq!(handled, expected);
    }
}
