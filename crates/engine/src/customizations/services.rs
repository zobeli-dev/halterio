//! Customizations' services: each one's `service.luau` in a VM of its own,
//! on a thread of its own (a Luau VM can't move between threads), started
//! by its first call and stopped after [`IDLE_STOP`] with nothing to do, or
//! when its files change, or when it's turned off.
//!
//! A service runs at all only once the person allowed its capabilities
//! (the caller checks: `Customizations::runnable`), and then only reaches
//! what they allowed: the programs its manifest names, held to the guard,
//! and the network under its manifest's host rules ([`super::fetch`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_customize::service::{IDLE_STOP, ServiceHost, ServiceVm, Store};
use halterio_customize::{Capabilities, Capability, guard, manifest};
use serde_json::{Value as Json, json};
use tokio::sync::oneshot;

use super::lock;

/// What a service runs as.
pub(super) struct Plan {
    pub id: String,
    pub hash: String,
    pub source: String,
    pub capabilities: Capabilities,
}

type Answer = Result<Json, (&'static str, String)>;

struct Job {
    method: String,
    args: Json,
    reply: oneshot::Sender<Answer>,
}

#[derive(Default)]
struct Info {
    methods: Vec<String>,
    load_error: Option<String>,
    logs: Vec<String>,
    calls: u64,
    last_call_ms: Option<i64>,
}

struct Running {
    hash: String,
    tx: std::sync::mpsc::Sender<Job>,
    alive: Arc<AtomicBool>,
    info: Arc<Mutex<Info>>,
}

pub(super) struct Services {
    data_dir: PathBuf,
    running: Mutex<HashMap<String, Running>>,
    idle: Mutex<Duration>,
}

impl Services {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            running: Mutex::new(HashMap::new()),
            idle: Mutex::new(IDLE_STOP),
        }
    }

    #[cfg(test)]
    pub fn set_idle(&self, idle: Duration) {
        *lock(&self.idle) = idle;
    }

    pub fn store_path(&self, id: &str) -> PathBuf {
        self.data_dir.join(format!("{id}.json"))
    }

    /// Stop `id`'s service (its thread ends once its current call does).
    pub fn stop(&self, id: &str) {
        lock(&self.running).remove(id);
    }

    /// Stop services whose customization is gone or changed (`hashes`: the
    /// current one of each id).
    pub fn retire_stale(&self, hashes: &HashMap<String, String>) {
        lock(&self.running).retain(|id, running| hashes.get(id) == Some(&running.hash));
    }

    pub fn status(&self, id: &str) -> Json {
        let running = lock(&self.running);
        match running.get(id) {
            None => json!({ "running": false }),
            Some(r) => {
                let info = lock(&r.info);
                json!({
                    "running": r.alive.load(Ordering::Acquire),
                    "methods": info.methods,
                    "loadError": info.load_error,
                    "calls": info.calls,
                    "lastCallMs": info.last_call_ms,
                    "logs": info.logs.iter().rev().take(20).rev().collect::<Vec<_>>(),
                })
            }
        }
    }

    /// Call `method` on `plan`'s service, starting it if it isn't running.
    pub async fn call(&self, plan: Plan, method: String, args: Json, timeout: Duration) -> Answer {
        let (reply, answer) = oneshot::channel();
        let job = Job { method, args, reply };
        {
            let mut running = lock(&self.running);
            let current = running
                .get(&plan.id)
                .filter(|r| r.hash == plan.hash && r.alive.load(Ordering::Acquire));
            let job = match current {
                Some(r) => match r.tx.send(job) {
                    Ok(()) => None,
                    Err(std::sync::mpsc::SendError(job)) => Some(job),
                },
                None => Some(job),
            };
            if let Some(job) = job {
                let started = self.start(&plan);
                let _ = started.tx.send(job);
                running.insert(plan.id.clone(), started);
            }
        }
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(("interrupted", "The service stopped during the call".into())),
            Err(_) => Err(("timeout", format!("The service didn't answer in {} s", timeout.as_secs()))),
        }
    }

    fn start(&self, plan: &Plan) -> Running {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let alive = Arc::new(AtomicBool::new(true));
        let info: Arc<Mutex<Info>> = Arc::default();
        let (id, source, capabilities) = (
            plan.id.clone(),
            plan.source.clone(),
            plan.capabilities.clone(),
        );
        let store_path = self.store_path(&plan.id);
        let handle = tokio::runtime::Handle::current();
        let idle = *lock(&self.idle);
        let (thread_alive, thread_info) = (alive.clone(), info.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("customization-{id}"))
            .spawn(move || {
                let host = Rc::new(EngineHost {
                    capabilities,
                    handle,
                });
                let store = std::fs::read(&store_path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or(Json::Null);
                let vm = match ServiceVm::load(&id, &source, host, Store::from_json(store)) {
                    Ok(vm) => vm,
                    Err(error) => {
                        tracing::info!(customization = %id, %error, "customization service didn't load");
                        lock(&thread_info).load_error = Some(error.clone());
                        thread_alive.store(false, Ordering::Release);
                        while let Ok(job) = rx.try_recv() {
                            let _ = job.reply.send(Err(("not_loaded", error.clone())));
                        }
                        return;
                    }
                };
                lock(&thread_info).methods = vm.methods();
                loop {
                    let job = match rx.recv_timeout(idle) {
                        Ok(job) => job,
                        Err(_) => break,
                    };
                    let answer = vm.call(&job.method, &job.args).map_err(classify);
                    if let Some(store) = vm.take_store() {
                        if let Some(dir) = store_path.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let _ = std::fs::write(&store_path, store.to_string());
                    }
                    {
                        let mut info = lock(&thread_info);
                        info.calls += 1;
                        info.last_call_ms = Some(crate::now_ms());
                        info.logs = vm.logs();
                    }
                    let _ = job.reply.send(answer);
                }
                thread_alive.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            alive.store(false, Ordering::Release);
        }
        Running {
            hash: plan.hash.clone(),
            tx,
            alive,
            info,
        }
    }
}

fn classify(error: String) -> (&'static str, String) {
    match error.strip_prefix("unknown_method: ") {
        Some(rest) => ("unknown_method", rest.to_owned()),
        None => ("failed", error),
    }
}

/// What a service reaches, held to what the person allowed.
struct EngineHost {
    capabilities: Capabilities,
    handle: tokio::runtime::Handle,
}

impl ServiceHost for EngineHost {
    fn run(&self, asked: Json) -> Result<Json, String> {
        if !self.capabilities.has(Capability::Commands) {
            return Err("This customization wasn't allowed to run programs (\"commands\")".into());
        }
        let program = asked["program"].as_str().unwrap_or_default();
        if let Some(why) = manifest::refused_program(program) {
            return Err(why);
        }
        // Hooks stay off: a customization's git never runs a repository's hooks.
        guard::commands::run(&asked, &self.capabilities.commands)
    }

    fn fetch(&self, asked: Json) -> Result<Json, String> {
        if !self.capabilities.has(Capability::Network) {
            return Err("This customization wasn't allowed to reach the network (\"network\")".into());
        }
        let policy = guard::net::Policy::new(&self.capabilities.hosts)?;
        self.handle.block_on(super::fetch::fetch(&policy, asked))
    }
}
