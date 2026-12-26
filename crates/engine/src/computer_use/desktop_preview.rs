//! What the side pane shows while the `desktop` tool works.
//!
//! agent-desktop answers in text, so most of its commands come back with no
//! image for the pane. This keeps a picture of the app in use anyway: while a
//! command runs and for a few seconds after, a worker captures the app's window
//! about once a second and publishes it to the Computer Use view. The images go
//! only to the user; the agent sees what it asked for.
//!
//! The rules hold because of what reaches [`Preview::follow`]: only an app the
//! `desktop` tool has already let through. A frame is published only while the
//! switch is on and the caller still holds Computer Use in that app, and
//! [`Preview::stop`] waits for the worker, so nothing is captured after the user
//! turns it off and stored state can't reappear after it is deleted.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;
use halterio_agent_desktop::{App, Envelope, Sidecar};
use serde_json::Value;
use tokio::sync::watch;

use super::desktop_tool::{png_in, png_size};
use super::{ComputerUseView, FrameKind, ViewFrame};

/// Time between captures. A capture takes about a third of a second.
const INTERVAL: Duration = Duration::from_secs(1);
/// How long after a command the pane keeps updating: apps finish drawing, and
/// pages finish loading, after the command that started them has returned.
const TAIL: Duration = Duration::from_secs(4);
const CAPTURE_LIMIT: Duration = Duration::from_secs(5);
/// Preview frames count up from here, apart from the ids of frames agents saw.
const FIRST_ID: u64 = 1 << 52;

/// The window being watched, and for whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Subject {
    pub caller: String,
    pub app: App,
    /// The window a command named; otherwise the app's own choice.
    pub window: Option<String>,
}

#[derive(Default)]
struct Job {
    subject: Option<Subject>,
    /// Capture without waiting for the next tick.
    due: bool,
    next: Option<Instant>,
    until: Option<Instant>,
    running: bool,
}

struct Shared {
    view: watch::Sender<ComputerUseView>,
    /// Computer Use is off: nothing starts, and a running capture is killed.
    stopped: AtomicBool,
    next_id: AtomicU64,
    job: Mutex<Job>,
    wake: Condvar,
}

pub(super) struct Preview {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Preview {
    pub fn new(view: watch::Sender<ComputerUseView>) -> Self {
        Preview {
            shared: Arc::new(Shared {
                view,
                stopped: AtomicBool::new(true),
                next_id: AtomicU64::new(FIRST_ID),
                job: Mutex::new(Job::default()),
                wake: Condvar::new(),
            }),
            worker: Mutex::new(None),
        }
    }

    /// Computer Use was turned on.
    pub fn start(&self) {
        self.shared.stopped.store(false, Ordering::SeqCst);
    }

    /// Computer Use was turned off. Returns once no capture is running.
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        {
            let mut job = self.shared.job.lock().unwrap();
            *job = Job {
                running: job.running,
                ..Job::default()
            };
        }
        self.shared.wake.notify_all();
        // Not while holding the lock: `follow` may be waiting on it with the
        // job locked, and the worker needs the job to finish.
        let worker = self.worker.lock().unwrap().take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    /// Watch `subject` for as long as a command may run. The pane drops the
    /// previous app's image at once, since it would be labelled with this one.
    pub fn follow(&self, sidecar: &Arc<Sidecar>, subject: Subject, limit: Duration) {
        self.shared.view.send_if_modified(|view| {
            if view.app.as_deref() == Some(subject.app.name.as_str()) {
                return false;
            }
            view.app = Some(subject.app.name.clone());
            view.frame = None;
            true
        });
        let mut job = self.shared.job.lock().unwrap();
        if self.shared.stopped.load(Ordering::SeqCst) {
            return;
        }
        job.subject = Some(subject);
        job.until = Some(Instant::now() + limit);
        job.due = true;
        if !job.running {
            job.running = true;
            let shared = self.shared.clone();
            let sidecar = sidecar.clone();
            let worker = std::thread::Builder::new()
                .name("desktop-preview".into())
                .spawn(move || run(&shared, &sidecar));
            match worker {
                Ok(worker) => *self.worker.lock().unwrap() = Some(worker),
                Err(_) => job.running = false,
            }
        }
        drop(job);
        self.shared.wake.notify_all();
    }

    /// The command finished: look now, and keep looking a little longer.
    pub fn settle(&self) {
        let mut job = self.shared.job.lock().unwrap();
        if job.subject.is_some() {
            job.until = Some(Instant::now() + TAIL);
            job.due = true;
        }
        drop(job);
        self.shared.wake.notify_all();
    }
}

/// The next window to capture, once it's due; `None` when the watch is over.
fn next(shared: &Shared) -> Option<Subject> {
    let mut job = shared.job.lock().unwrap();
    loop {
        let now = Instant::now();
        let finish = |job: &mut Job| job.running = false;
        if shared.stopped.load(Ordering::SeqCst) {
            finish(&mut job);
            return None;
        }
        let Some(until) = job.until.filter(|_| job.subject.is_some()) else {
            finish(&mut job);
            return None;
        };
        if job.due || job.next.is_some_and(|next| now >= next && now < until) {
            job.due = false;
            job.next = Some(now + INTERVAL);
            return job.subject.clone();
        }
        if now >= until {
            *job = Job::default();
            return None;
        }
        let wake_at = job.next.map_or(until, |next| next.min(until));
        job = shared.wake.wait_timeout(job, wake_at - now).unwrap().0;
    }
}

fn run(shared: &Shared, sidecar: &Sidecar) {
    let mut last: Option<(Subject, u64)> = None;
    while let Some(subject) = next(shared) {
        let Some(png) = capture(shared, sidecar, &subject) else {
            continue;
        };
        let mut hasher = DefaultHasher::new();
        png.hash(&mut hasher);
        let print = hasher.finish();
        if last
            .as_ref()
            .is_some_and(|(seen, same)| *seen == subject && *same == print)
        {
            continue;
        }
        if publish(shared, &subject, &png) {
            last = Some((subject, print));
        }
    }
}

fn capture(shared: &Shared, sidecar: &Sidecar, subject: &Subject) -> Option<Vec<u8>> {
    let scope = match &subject.window {
        Some(window) => format!("--window-id={window}"),
        None => format!("--app={}", subject.app.name),
    };
    let seen = shoot(shared, sidecar, scope)?;
    if seen.error_code() == Some("AMBIGUOUS_TARGET") {
        let window = front_window(&seen)?;
        return png_in(&shoot(shared, sidecar, format!("--window-id={window}"))?);
    }
    png_in(&seen)
}

fn shoot(shared: &Shared, sidecar: &Sidecar, scope: String) -> Option<Envelope> {
    let stop = || shared.stopped.load(Ordering::SeqCst);
    sidecar
        .run(&["screenshot".to_string(), scope], CAPTURE_LIMIT, &stop)
        .ok()
}

/// An app with several windows can't be captured by name, and the refusal lists
/// them: the focused one, or else the first the user could see.
fn front_window(seen: &Envelope) -> Option<&str> {
    let candidates = seen.0.get("error")?.get("details")?.get("candidates")?;
    let candidates = candidates.as_array()?;
    let flag = |window: &&Value, key: &str| window.get(key).and_then(Value::as_bool) == Some(true);
    candidates
        .iter()
        .filter(|window| flag(window, "visible"))
        .max_by_key(|window| flag(window, "is_focused"))?
        .get("id")?
        .as_str()
}

/// Show `png`, as long as it still answers what the pane is showing.
fn publish(shared: &Shared, subject: &Subject, png: &[u8]) -> bool {
    let Some((width, height)) = png_size(png) else {
        return false;
    };
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let mut encoded = Some(base64::engine::general_purpose::STANDARD.encode(png));
    shared.view.send_if_modified(|view| {
        let current = view.enabled
            && view.owner.as_deref() == Some(subject.caller.as_str())
            && view.app.as_deref() == Some(subject.app.name.as_str());
        match encoded.take().filter(|_| current) {
            Some(png) => {
                view.frame = Some(ViewFrame {
                    id,
                    kind: FrameKind::App,
                    width,
                    height,
                    png,
                });
                true
            }
            None => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_front_window_is_focused_or_else_visible() {
        let refused = |candidates: Value| {
            Envelope(json!({
                "ok": false,
                "error": { "code": "AMBIGUOUS_TARGET", "details": { "candidates": candidates } },
            }))
        };
        let seen = refused(json!([
            { "id": "w-1", "visible": false, "is_focused": true },
            { "id": "w-2", "visible": true, "is_focused": false },
            { "id": "w-3", "visible": true, "is_focused": true },
        ]));
        assert_eq!(front_window(&seen), Some("w-3"));
        let seen = refused(json!([
            { "id": "w-1", "visible": false, "is_focused": false },
            { "id": "w-2", "visible": true, "is_focused": false },
        ]));
        assert_eq!(front_window(&seen), Some("w-2"));
        let seen = refused(json!([{ "id": "w-1", "visible": false, "is_focused": false }]));
        assert_eq!(front_window(&seen), None);
    }
}
