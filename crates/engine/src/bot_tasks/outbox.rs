//! Events to the edge (docs/design/halterio-bot.md §11.4): `POST reply.url`
//! with `Authorization: Bearer <reply.token>`.
//!
//! A session never waits on the edge: an event is queued and sent by the
//! task's own worker, in order, retried with a backoff while the edge is
//! unreachable or failing (`seq` makes a retry safe). An answer that says the
//! token is no good (401, 403, 404, 410) ends the task's sending. The token
//! is never logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use halterio_proto::bot_tasks::BotTaskEvent;
use tokio::sync::mpsc;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const FIRST_RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// Attempts per event before it is given up (about a quarter of an hour).
const MAX_ATTEMPTS: u32 = 20;
/// A worker with nothing to send this long ends.
const IDLE: Duration = Duration::from_secs(10 * 60);

struct Outgoing {
    url: String,
    token: String,
    event: BotTaskEvent,
}

#[derive(Clone)]
pub(crate) struct Outbox {
    http: reqwest::Client,
    workers: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Outgoing>>>>,
}

impl Outbox {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            workers: Arc::default(),
        }
    }

    /// Queue `event` for task `task_id`. Returns at once.
    pub fn send(&self, task_id: &str, url: &str, token: &str, event: BotTaskEvent) {
        let mut outgoing = Outgoing {
            url: url.to_string(),
            token: token.to_string(),
            event,
        };
        let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tx) = workers.get(task_id) {
            match tx.send(outgoing) {
                Ok(()) => return,
                // The worker just ended: start another.
                Err(mpsc::error::SendError(back)) => outgoing = back,
            }
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(outgoing);
        workers.insert(task_id.to_string(), tx);
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::spawn(worker(
            self.http.clone(),
            self.workers.clone(),
            task_id.to_string(),
            rx,
        ));
    }
}

async fn worker(
    http: reqwest::Client,
    workers: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Outgoing>>>>,
    task_id: String,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
) {
    let mut gone = false;
    loop {
        let next = match tokio::time::timeout(IDLE, rx.recv()).await {
            Ok(Some(next)) => next,
            Ok(None) | Err(_) => {
                // Idle: leave under the lock senders take, unless something
                // came in meanwhile.
                let mut map = workers.lock().unwrap_or_else(PoisonError::into_inner);
                match rx.try_recv() {
                    Ok(next) => next,
                    Err(_) => {
                        map.remove(&task_id);
                        return;
                    }
                }
            }
        };
        if gone {
            continue;
        }
        if let Delivery::TokenRefused = deliver(&http, &task_id, &next).await {
            gone = true;
        }
    }
}

enum Delivery {
    Sent,
    GaveUp,
    TokenRefused,
}

async fn deliver(http: &reqwest::Client, task_id: &str, out: &Outgoing) -> Delivery {
    let mut wait = FIRST_RETRY;
    for attempt in 1..=MAX_ATTEMPTS {
        let sent = http
            .post(&out.url)
            .bearer_auth(&out.token)
            .json(&out.event)
            .send()
            .await;
        match sent {
            Ok(response) if response.status().is_success() => return Delivery::Sent,
            // A repeated `seq` the edge already has.
            Ok(response) if response.status().as_u16() == 409 => return Delivery::Sent,
            Ok(response) if matches!(response.status().as_u16(), 401 | 403 | 404 | 410) => {
                tracing::info!(task = %task_id, status = response.status().as_u16(), seq = out.event.seq,
                    "bot task: the edge no longer takes this task's events");
                return Delivery::TokenRefused;
            }
            Ok(response) if response.status().is_client_error() => {
                tracing::warn!(task = %task_id, status = response.status().as_u16(), seq = out.event.seq,
                    "bot task: the edge refused an event");
                return Delivery::GaveUp;
            }
            Ok(response) => {
                tracing::debug!(task = %task_id, attempt, status = response.status().as_u16(),
                    "bot task: event not taken; retrying");
            }
            Err(error) => {
                // reqwest's error names the URL, never the header.
                tracing::debug!(task = %task_id, attempt, error = %error.without_url(),
                    "bot task: event not sent; retrying");
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(MAX_RETRY);
    }
    tracing::warn!(task = %task_id, seq = out.event.seq, "bot task: gave up sending an event");
    Delivery::GaveUp
}
