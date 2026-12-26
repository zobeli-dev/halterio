//! Resumable, verified downloads of the model's files.
//!
//! The model is 670 MB, and on a weak connection a transfer that drops
//! partway used to start its file over from zero. Now a dropped transfer
//! keeps its `.part` file: the next request asks only for the rest (`Range`),
//! and failures that look transient retry with backoff before the download
//! gives up. A later download resumes from the same `.part`. Cancelling, a
//! wrong size or a checksum mismatch still discard it.

use crate::Artifact;
use anyhow::{Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// How long to wait between attempts at one file; one entry per retry.
pub(crate) const BACKOFF: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(8),
    Duration::from_secs(15),
];
/// Longest wait for response headers or the next body chunk.
const STALL: Duration = Duration::from_secs(30);

enum Failure {
    /// Worth another attempt from where the `.part` file ends.
    Transient(anyhow::Error),
    /// The `.part` file is wrong or unwanted: discard it.
    Fatal(anyhow::Error),
}

/// Download `file` from `url` into `staging`, verified against its size and
/// SHA-256, resuming any bytes `staging` already holds. `on_bytes` hears each
/// byte count the file gains, including what an earlier attempt left.
pub(crate) async fn fetch(
    client: &reqwest::Client,
    url: &str,
    staging: &Path,
    file: &Artifact,
    cancel: &AtomicBool,
    backoff: &[Duration],
    mut on_bytes: impl FnMut(u64),
) -> Result<()> {
    let mut reported = 0;
    for attempt in 0.. {
        match fetch_once(client, url, staging, file, cancel, &mut reported, &mut on_bytes).await {
            Ok(()) => return Ok(()),
            Err(Failure::Fatal(error)) => {
                let _ = std::fs::remove_file(staging);
                return Err(error);
            }
            Err(Failure::Transient(error)) => {
                let Some(delay) = backoff.get(attempt) else {
                    return Err(error);
                };
                tokio::select! {
                    _ = crate::cancelled(cancel) => {
                        let _ = std::fs::remove_file(staging);
                        bail!("Download cancelled")
                    }
                    _ = tokio::time::sleep(*delay) => {}
                }
            }
        }
    }
    unreachable!()
}

async fn fetch_once(
    client: &reqwest::Client,
    url: &str,
    staging: &Path,
    file: &Artifact,
    cancel: &AtomicBool,
    reported: &mut u64,
    on_bytes: &mut impl FnMut(u64),
) -> Result<(), Failure> {
    let fatal = |error: anyhow::Error| Failure::Fatal(error);
    let mut held = std::fs::metadata(staging).map_or(0, |m| m.len());
    if held > file.size {
        std::fs::remove_file(staging).map_err(|e| fatal(e.into()))?;
        held = 0;
    }
    let mut hash = Sha256::new();
    if held > 0 {
        let mut part = std::fs::File::open(staging).map_err(|e| fatal(e.into()))?;
        let mut buffer = vec![0; 1 << 20];
        loop {
            let read = part.read(&mut buffer).map_err(|e| fatal(e.into()))?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
        }
    }
    let mut out = if held == file.size {
        None
    } else {
        let mut request = client.get(url);
        if held > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={held}-"));
        }
        let response = tokio::select! {
            _ = crate::cancelled(cancel) => return Err(fatal(anyhow!("Download cancelled"))),
            response = tokio::time::timeout(STALL, request.send()) => response,
        };
        let response = response
            .map_err(|_| Failure::Transient(anyhow!("The download server did not answer")))?
            .map_err(|e| Failure::Transient(e.into()))?;
        let status = response.status();
        let resumed = held > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let _ = std::fs::remove_file(staging);
            return Err(Failure::Transient(anyhow!("Download restarted")));
        }
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(Failure::Transient(anyhow!("Download server error {status}")));
        }
        if !status.is_success() {
            return Err(fatal(anyhow!("Model download failed: {status}")));
        }
        let mut out = if resumed {
            std::fs::OpenOptions::new().append(true).open(staging)
        } else {
            // A full body: whatever the file held starts over.
            held = 0;
            hash = Sha256::new();
            std::fs::File::create(staging)
        }
        .map_err(|e| fatal(e.into()))?;
        if held > *reported {
            on_bytes(held - *reported);
            *reported = held;
        }
        let mut response = response;
        loop {
            let chunk = tokio::select! {
                _ = crate::cancelled(cancel) => return Err(fatal(anyhow!("Download cancelled"))),
                chunk = tokio::time::timeout(STALL, response.chunk()) => chunk,
            };
            let chunk = chunk
                .map_err(|_| Failure::Transient(anyhow!("The download stalled")))?
                .map_err(|e| Failure::Transient(e.into()))?;
            let Some(chunk) = chunk else { break };
            held += chunk.len() as u64;
            if held > file.size {
                return Err(fatal(anyhow!("Unexpected model size")));
            }
            hash.update(&chunk);
            out.write_all(&chunk).map_err(|e| fatal(e.into()))?;
            if held > *reported {
                on_bytes(held - *reported);
                *reported = held;
            }
        }
        Some(out)
    };
    if held != file.size {
        // The body ended early: the connection dropped. Resume from here.
        return Err(Failure::Transient(anyhow!("The download was interrupted")));
    }
    if format!("{:x}", hash.finalize()) != file.sha256 {
        return Err(fatal(anyhow!("Model checksum verification failed")));
    }
    if let Some(out) = out.as_mut() {
        out.sync_all().map_err(|e| fatal(e.into()))?;
    }
    if cancel.load(Ordering::Acquire) {
        return Err(fatal(anyhow!("Download cancelled")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn payload() -> Vec<u8> {
        (0..200_000u32).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn artifact(bytes: &[u8]) -> Artifact {
        Artifact {
            name: "encoder.onnx".into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        }
    }

    /// Serves `bytes` with `Range` support unless `ranges` is false; the
    /// first `drops` responses close the connection after `cut` body bytes.
    /// Records each request's `Range` header.
    async fn serve(
        bytes: Vec<u8>,
        ranges: bool,
        drops: usize,
        cut: usize,
    ) -> (String, Arc<Mutex<Vec<Option<String>>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for served in 0.. {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let read = socket.read(&mut buffer).await.unwrap();
                    request.extend_from_slice(&buffer[..read]);
                }
                let request = String::from_utf8_lossy(&request).to_lowercase();
                let range = request
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .map(|rest| rest.trim().to_string());
                log.lock().unwrap().push(range.clone());
                let start = range
                    .filter(|_| ranges)
                    .and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                let body = &bytes[start.unwrap_or(0)..];
                let head = match start {
                    Some(start) => format!(
                        "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\ncontent-range: bytes {start}-{}/{}\r\nconnection: close\r\n\r\n",
                        body.len(),
                        bytes.len() - 1,
                        bytes.len()
                    ),
                    None => format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    ),
                };
                socket.write_all(head.as_bytes()).await.unwrap();
                let sent = if served < drops { cut.min(body.len()) } else { body.len() };
                let _ = socket.write_all(&body[..sent]).await;
                let _ = socket.shutdown().await;
            }
        });
        (url, seen)
    }

    const QUICK: [Duration; 4] = [Duration::from_millis(10); 4];

    #[tokio::test]
    async fn a_dropped_transfer_resumes_where_it_stopped() {
        let bytes = payload();
        let (url, seen) = serve(bytes.clone(), true, 2, 50_000).await;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("encoder.onnx.part");
        let mut progress = 0;
        fetch(
            &reqwest::Client::new(),
            &url,
            &staging,
            &artifact(&bytes),
            &AtomicBool::new(false),
            &QUICK,
            |n| progress += n,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&staging).unwrap(), bytes);
        assert_eq!(progress, bytes.len() as u64);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![None, Some("50000-".into()), Some("100000-".into())]
        );
    }

    #[tokio::test]
    async fn a_server_ignoring_ranges_restarts_the_file() {
        let bytes = payload();
        let (url, _) = serve(bytes.clone(), false, 0, 0).await;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("encoder.onnx.part");
        std::fs::write(&staging, &bytes[..70_000]).unwrap();
        fetch(
            &reqwest::Client::new(),
            &url,
            &staging,
            &artifact(&bytes),
            &AtomicBool::new(false),
            &QUICK,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&staging).unwrap(), bytes);
    }

    #[tokio::test]
    async fn a_corrupt_partial_fails_verification_and_is_discarded() {
        let bytes = payload();
        let (url, _) = serve(bytes.clone(), true, 0, 0).await;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("encoder.onnx.part");
        std::fs::write(&staging, vec![0u8; 70_000]).unwrap();
        let error = fetch(
            &reqwest::Client::new(),
            &url,
            &staging,
            &artifact(&bytes),
            &AtomicBool::new(false),
            &QUICK,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("checksum"), "{error}");
        assert!(!staging.exists());
    }

    #[tokio::test]
    async fn retries_end_and_keep_the_partial_for_next_time() {
        let bytes = payload();
        let (url, seen) = serve(bytes.clone(), true, usize::MAX, 10_000).await;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("encoder.onnx.part");
        assert!(
            fetch(
                &reqwest::Client::new(),
                &url,
                &staging,
                &artifact(&bytes),
                &AtomicBool::new(false),
                &QUICK[..2],
                |_| {},
            )
            .await
            .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert_eq!(std::fs::metadata(&staging).unwrap().len(), 30_000);
    }
}
