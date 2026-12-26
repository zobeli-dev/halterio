//! LO-9 / review F2-16: a proof a squatter captured is only good for the
//! token it was made with, so the engine mints a new token before it binds
//! the port, every time, including a start that then fails to bind.

use std::sync::Arc;

use halterio_rpc::{RpcError, RpcReply, RpcService, ipc_auth};

struct Nothing;

#[async_trait::async_trait]
impl RpcService for Nothing {
    async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
        Ok(RpcReply::Value(serde_json::Value::Null))
    }
}

fn token(dir: &std::path::Path) -> String {
    ipc_auth::read_token(&ipc_auth::token_path(dir))
        .unwrap()
        .expect("a published token")
}

#[tokio::test]
async fn every_start_rotates_the_token_before_it_binds() {
    let dir = tempfile::tempdir().unwrap();
    let first = halterio_engine::serve_ipc(0, dir.path(), Arc::new(Nothing))
        .await
        .unwrap();
    let a = token(dir.path());
    first.abort();

    // A port someone else holds: the start fails, and the token it would
    // have used is already a new one, never the last start's.
    let squatter = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = squatter.local_addr().unwrap().port();
    assert!(
        halterio_engine::serve_ipc(port, dir.path(), Arc::new(Nothing))
            .await
            .is_err()
    );
    let b = token(dir.path());
    assert_ne!(a, b, "rotated before the bind");
    assert!(ipc_auth::token_proves(&b), "an hp1- token");

    // And again on the next start.
    let again = halterio_engine::serve_ipc(0, dir.path(), Arc::new(Nothing))
        .await
        .unwrap();
    assert_ne!(token(dir.path()), b);
    again.abort();
}
