// The Files surface's demo checkout: a small Rust project as a session would see it on
// its computer. Every kind of file the surface treats differently is here: code in several
// languages, an image, a file too large to edit (1.3 MB), one too large to show (9.4 MB),
// a binary file, a symlink, a Git-ignored folder, and Git status on a few paths.

import type { FileEntryKind, GitFileStatus } from "../../apis/files";

export interface DemoFile {
  kind: FileEntryKind;
  /** Text content. Generated lazily for the large file. */
  text?: string | (() => string);
  /** Raw bytes (the image). */
  base64?: string;
  /** Size on disk when it is not the text's (binary and huge files). */
  size?: number;
  binary?: boolean;
  ignored?: boolean;
  /** Minutes before the demo started. */
  ageMin: number;
  crlf?: boolean;
}

/** 240 × 150 PNG: two relay nodes and a link. */
export const RELAY_PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAPAAAACWCAIAAABvmpKCAAAC80lEQVR42u3dsW3bYBSF0TeFELjwOBnCVcbICtnU8BKJKxdGINOk9OvxvgOcIoUiUddfCAeQyLpcniBGmQBBg6BB0CBoBA2CBkGDoEHQCBoEDYIGQYOgETQIGgQNggZBI2gQNAgaBA2CRtAgaBA0CBoEjaBB0CBoEDQIGkGDoEHQIGgEDYIGQYOgIS3o3z+fr/ODtHP3oL8cV9x2PkHQu/dVtp17BX1kMlnbuVHQtx1I1pN3roYrd37apJojd668iWU9eedqsnLMazWvOX7nil95ctMDd67Hrjznpe2cGfTDkxrS9Nida2BM8U1P3rlmZhTc9PCdHxB0tx98atAzj6dO8S/1758f1zlJ23ld0Lvf0pf7Hlw8rGk7rw763it/d+uXl18fx/b+53f/fcwnbR/z6b1cf56VO6/8xaManjZ2T7xj7piTtJ1XB71y5X1bj/q/YOrO1eq0ccOVt28dcJK28+qgH7Lyjq0nnJ6zdxa0oAV9npUnNG3ndkHfdeWNW08IesLOgha0oA0t6GlBt1o5uGk7C1rQgja0oAVtaEEL+r5Dv76+XfFxzNcf1srGYxa0oAUtaEELWtB+h7azoAVtZ0ELWtCGFrSgfcbAZzl8OEnQdha0oO3sGyu+seIbK77rpmnfKTS0oGODdr0IOydcl8MVfVw5KerKSRfXXOt6kr64tt2yk8fBube/hKuPXlx9dM3JY/fWaw4s5iSdt7Mr+LuCf9TO7rHiHitRx+MuWO6CFXUw7lP4lMd9Cgdt7U6y2QfgXt+ajnrpevjWa97z+lfs1vSQnWvC1jNrnrlz9dn6HhMseInTNZ29c6XOLeWZO1fPrY/scttny246b+dqPvfGmY78XVkn7Vwnmvu7tDtw58pbXKyTd66M0XVp5zMFDYJG0CBoEDQIGgSNoEHQIGgQNAgaQYOgQdAgaBA0ggZBg6BB0CBoBA2CBkGDoEHQCBoEDYIGQSNoKyBoEDQIGgSNoEHQIGgQNAgaQYOgoYl/a+gd72VV4ecAAAAASUVORK5CYII=";

const RUST_MAIN = `//! kestrel: an ingest server with a relay for live clients.

mod config;
mod relay;

use std::net::SocketAddr;

use anyhow::Context;
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let config = config::load().context("loading kestrel.toml")?;
    let addr: SocketAddr = config.listen.parse()?;
    info!(%addr, "kestrel listening");
    relay::serve_on(addr.port(), relay::RelayState::default()).await
}
`;

const RUST_RELAY = `use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::Notify;

mod reconnect;

pub use reconnect::Backoff;

/// Shared state of a running relay. Cheap to clone.
#[derive(Clone, Default)]
pub struct RelayState {
    ready: Arc<Notify>,
}

impl RelayState {
    /// Resolves once the relay accepts connections.
    pub async fn ready(&self) {
        self.ready.notified().await;
    }
}

/* Serve on a port picked by the caller. Kept for the CLI; tests
   should bind their own listener and call \`serve\`. */
pub async fn serve_on(port: u16, state: RelayState) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    serve(listener, state).await
}

pub async fn serve(listener: TcpListener, state: RelayState) -> anyhow::Result<()> {
    state.ready.notify_waiters();
    loop {
        let (socket, peer) = listener.accept().await?;
        tracing::debug!(%peer, "relay client");
        tokio::spawn(async move {
            let _ = socket;
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
    }
}
`;

const RUST_RECONNECT = `use std::time::Duration;

/// Exponential backoff with full jitter, capped at \`max\`.
#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    attempt: u32,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        Self { base, max, attempt: 0 }
    }

    /// The next delay. A reconnect that succeeds calls \`reset\`.
    pub fn next_delay(&mut self) -> Duration {
        let exp = self.base.saturating_mul(1 << self.attempt.min(16));
        self.attempt += 1;
        let capped = exp.min(self.max);
        Duration::from_millis(fastrand::u64(0..=capped.as_millis() as u64))
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_exceeds_the_cap() {
        let mut b = Backoff::new(Duration::from_millis(50), Duration::from_secs(2));
        for _ in 0..40 {
            assert!(b.next_delay() <= Duration::from_secs(2));
        }
    }
}
`;

const RUST_CONFIG = `use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Config {
    pub listen: String,
    #[serde(default = "default_max_clients")]
    pub max_clients: usize,
}

fn default_max_clients() -> usize {
    256
}

pub fn load() -> anyhow::Result<Config> {
    let text = std::fs::read_to_string("kestrel.toml")?;
    Ok(toml::from_str(&text)?)
}
`;

const TEST_COMMON = `use std::time::Duration;

use kestrel::relay::{self, RelayState};
use tokio::net::TcpListener;

pub struct TestRelay {
    pub port: u16,
    pub state: RelayState,
}

pub async fn spawn_relay() -> TestRelay {
    let state = RelayState::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(relay::serve(listener, state.clone()));
    state.ready().await;
    TestRelay { port: addr.port(), state }
}

pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}
`;

const RUST_SOCKET = `// The relay's listening socket: bound once, handed to the server task.
use std::net::SocketAddr;

use tokio::net::TcpListener;

pub struct RelaySocket {
    listener: TcpListener,
}

impl RelaySocket {
    pub async fn bind(addr: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn into_inner(self) -> TcpListener {
        self.listener
    }
}
`;

const TEST_RECONNECT = `mod common;

#[tokio::test]
async fn reconnects_after_host_restart() {
    let relay = common::spawn_relay().await;
    let client = kestrel::client::connect(relay.port).await.unwrap();
    drop(relay);
    let relay = common::spawn_relay().await;
    common::settle().await;
    assert!(client.reconnect_to(relay.port).await.is_ok());
}
`;

const TEST_BACKPRESSURE = `mod common;

#[tokio::test]
async fn drains_queue_after_reconnect() {
    let relay = common::spawn_relay().await;
    let client = kestrel::client::connect(relay.port).await.unwrap();
    for i in 0..64 {
        client.send(i).await.unwrap();
    }
    common::settle().await;
    assert_eq!(relay.state.queued(), 0);
}
`;

const CARGO = `[package]
name = "kestrel"
version = "0.9.2"
edition = "2021"

[dependencies]
anyhow = "1"
fastrand = "2"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1.48", features = ["full"] }
toml = "0.8"
tracing = "0.1"
tracing-subscriber = "0.3"
`;

const README = `# kestrel

An ingest server with a relay for live clients.

## Run it

\`\`\`sh
cargo run -- --config kestrel.toml
\`\`\`

![The relay](docs/relay.png)

## Tests

\`cargo test\` runs the unit tests and the relay's integration tests in \`tests/\`.
`;

const DASHBOARD_TS = `// The ingest dashboard's live counter.
import { connect, type RelayClient } from "./relay-client";

export interface Counter {
  events: number;
  since: Date;
}

export async function watch(url: string, onTick: (c: Counter) => void): Promise<RelayClient> {
  const client = await connect(url);
  const counter: Counter = { events: 0, since: new Date() };
  client.on("event", () => {
    counter.events += 1;
    onTick({ ...counter });
  });
  return client;
}
`;

const CI_YAML = `name: ci
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v4
      - run: cargo test --all-targets
`;

/** 1.3 MB of log lines: shown read-only, without colours. */
function ingestLog(): string {
  const lines: string[] = [];
  const kinds = ["accepted", "flushed", "retried", "dropped"];
  for (let i = 0; i < 16_000; i++) {
    const ms = 1_731_234_567_000 + i * 137;
    lines.push(`${new Date(ms).toISOString()} INFO ingest batch=${(i * 7919) % 100_000} size=${(i * 31) % 4096} status=${kinds[i % 4]} latency_ms=${(i * 13) % 250}`);
  }
  return `${lines.join("\n")}\n`;
}

export const DEMO_TREE: Readonly<Record<string, DemoFile>> = {
  ".github": { kind: "directory", ageMin: 9000 },
  ".github/workflows": { kind: "directory", ageMin: 9000 },
  ".github/workflows/ci.yml": { kind: "file", text: CI_YAML, ageMin: 9000 },
  ".gitignore": { kind: "file", text: "/target\n*.log.gz\n", ageMin: 20_000 },
  "Cargo.toml": { kind: "file", text: CARGO, ageMin: 3000 },
  "README.md": { kind: "file", text: README, ageMin: 2000 },
  docs: { kind: "directory", ageMin: 6000 },
  "docs/relay.png": { kind: "file", base64: RELAY_PNG, ageMin: 6000 },
  fixtures: { kind: "directory", ageMin: 400 },
  "fixtures/ingest-sample.log": { kind: "file", text: ingestLog, ageMin: 400 },
  "fixtures/trace-2026-11-10.json": { kind: "file", size: 9_437_184, ageMin: 400 },
  "fixtures/snapshot.bin": { kind: "file", size: 4096, binary: true, ageMin: 400 },
  "latest.log": { kind: "symlink", size: 26, ageMin: 400 },
  src: { kind: "directory", ageMin: 30 },
  "src/main.rs": { kind: "file", text: RUST_MAIN, ageMin: 3000 },
  "src/config.rs": { kind: "file", text: RUST_CONFIG, ageMin: 3000 },
  "src/relay": { kind: "directory", ageMin: 30 },
  "src/relay/mod.rs": { kind: "file", text: RUST_RELAY, ageMin: 12 },
  "src/relay/reconnect.rs": { kind: "file", text: RUST_RECONNECT, ageMin: 2400 },
  "src/relay/socket.rs": { kind: "file", text: RUST_SOCKET, ageMin: 2400 },
  target: { kind: "directory", ignored: true, ageMin: 5 },
  "target/debug": { kind: "directory", ignored: true, ageMin: 5 },
  "target/debug/kestrel": { kind: "file", size: 18_874_368, binary: true, ignored: true, ageMin: 5 },
  tests: { kind: "directory", ageMin: 10 },
  "tests/common": { kind: "directory", ageMin: 10 },
  "tests/common/mod.rs": { kind: "file", text: TEST_COMMON, ageMin: 10 },
  "tests/relay_backpressure.rs": { kind: "file", text: TEST_BACKPRESSURE, ageMin: 6 },
  "tests/relay_reconnect.rs": { kind: "file", text: TEST_RECONNECT, ageMin: 8 },
  web: { kind: "directory", ageMin: 5000 },
  "web/dashboard.ts": { kind: "file", text: DASHBOARD_TS, ageMin: 5000, crlf: true },
};

/** The checkout's Git status: the session's edits. */
export const DEMO_GIT: readonly GitFileStatus[] = [
  { path: "src/relay/mod.rs", index: "unchanged", worktree: "modified" },
  { path: "tests/common/mod.rs", index: "modified", worktree: "unchanged" },
  { path: "tests/relay_backpressure.rs", index: "unchanged", worktree: "untracked" },
  { path: "tests/relay_reconnect.rs", index: "unchanged", worktree: "modified" },
];
