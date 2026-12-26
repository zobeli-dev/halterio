//! HTTP client for edge sync requests that a loop awaits one at a time: the
//! registry pull/push and diff sidecar publishes.
//!
//! Those loops send the next request only when the last one finishes, so a
//! request that never finishes stalls them until restart, and on a weak
//! network a connection that dies without a reset looks exactly like that.
//! Connecting is bounded, and so is any silence while waiting on the response;
//! a slow transfer that keeps making progress still completes. Same bounds as
//! the chat transport's client in `doc_host`.

use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that accepts and then never answers fails the request
    /// instead of holding the caller forever.
    #[tokio::test(start_paused = true)]
    async fn a_silent_server_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let _server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let request = client().get(format!("http://{address}/rows")).send();
        let result = tokio::time::timeout(READ_TIMEOUT * 2, request).await;
        assert!(matches!(result, Ok(Err(_))), "{result:?}");
    }
}
