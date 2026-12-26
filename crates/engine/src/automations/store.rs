//! Device-local storage (automations.md §4.1): definitions, their runtime
//! state and pending changes in `automations.json`, run records and the
//! de-duplication ledger in `automation-runs.sqlite3`, memory in
//! `automations/<id>/MEMORY.md`. Nothing here is synced.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, TimeDelta, Utc};
use halterio_proto::automations::{Automation, AutomationRun, PendingChange, RunStatus};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::EngineError;

const DEFS_FILE: &str = "automations.json";
const RUNS_FILE: &str = "automation-runs.sqlite3";
const DIR: &str = "automations";
/// Tool secrets (MCP server tokens), owner-only.
const SECRETS_FILE: &str = "automation-secrets.json";
/// The secrets slot for device-wide integrations (never an automation id).
const INTEGRATIONS: &str = "_integrations";
/// The key inside a webhook's secrets slot.
const WEBHOOK_SECRET_FIELD: &str = "secret";
const VERSION: u32 = 1;
/// History kept per automation.
const KEEP_DAYS: i64 = 90;
const KEEP_RUNS: i64 = 500;

/// Engine-owned state next to a definition. Patches to the definition
/// (the editor, an approved change) never touch it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutomationState {
    /// Schedule due times up to here are handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<DateTime<Utc>>,
    #[serde(default)]
    pub consecutive_failures: u32,
    /// The Error state: paused after repeated failures or a broken target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_error: Option<String>,
    /// A one-off next run a run moved (self-reschedule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_override: Option<DateTime<Utc>>,
    /// Ref → sha the last successful run saw (`no_new_commits`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seen_shas: BTreeMap<String, String>,
    /// Turned off because its stop condition was met (IM10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<halterio_proto::automations::AutomationStop>,
    /// An agent wrote the version the person approved, so Settings don't
    /// answer for it where its level doesn't hold (DAN-120). The person's
    /// own save clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_written: bool,
    /// The person was told once that it waits for their choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub choice_asked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    /// `automations.maxConcurrentRuns`, across every automation.
    #[serde(default = "two")]
    pub max_concurrent_runs: u32,
}

fn two() -> u32 {
    2
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_concurrent_runs: 2,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DefsFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub automations: Vec<Automation>,
    #[serde(default)]
    pub state: BTreeMap<String, AutomationState>,
    #[serde(default)]
    pub pending: Vec<PendingChange>,
    #[serde(default)]
    pub settings: Settings,
}

/// What a queued run needs to start, kept beside its public record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunPayload {
    /// Template variables.
    #[serde(default)]
    pub vars: serde_json::Value,
    /// Untrusted event text (`template::EventData`).
    #[serde(default)]
    pub event: serde_json::Value,
    /// The ref a worktree starts from (PR head, updated ref, else `HEAD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    /// The ref `no_new_commits` watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_ref: Option<String>,
    /// Fetched from `origin` before the worktree is made (`pull/12/head`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<String>,
    /// Commit the run started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// What `no_new_commits` saw (ref, sha); recorded when the run succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<(String, String)>,
    /// Quiet hours: don't start before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    /// The checkout the run works in, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Whether the run made its own worktree (cleanup may remove it).
    #[serde(default)]
    pub own_worktree: bool,
    /// `message_chat`: the turn marker before the send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_turn: Option<String>,
    /// The engine interrupted the run for its timeout.
    #[serde(default)]
    pub timing_out: bool,
    /// The stop condition was checked after this run (once per run).
    #[serde(default)]
    pub stop_checked: bool,
    /// Reviews the run posted on its pull request (review F2-2), at most
    /// [`halterio_proto::run_pull_requests::REVIEWS_PER_RUN`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reviews_posted: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

pub(crate) struct Store {
    root: PathBuf,
    defs_path: PathBuf,
    defs: Mutex<DefsFile>,
    runs: Mutex<rusqlite::Connection>,
    secrets_path: PathBuf,
    secrets: Mutex<Secrets>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn sql(err: rusqlite::Error) -> EngineError {
    EngineError::Other(format!("automation runs: {err}"))
}

impl Store {
    pub(crate) fn open(root: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(root)?;
        let defs_path = root.join(DEFS_FILE);
        let defs = match std::fs::read(&defs_path) {
            Ok(bytes) => match serde_json::from_slice::<DefsFile>(&bytes) {
                Ok(file) if file.version == VERSION => file,
                Ok(file) => {
                    tracing::warn!(
                        version = file.version,
                        "unsupported automations store version; starting empty"
                    );
                    preserve_unreadable(&defs_path);
                    empty()
                }
                Err(err) => {
                    tracing::warn!(error = %err, "invalid automations store; starting empty");
                    preserve_unreadable(&defs_path);
                    empty()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => empty(),
            Err(err) => return Err(err.into()),
        };
        let conn = rusqlite::Connection::open(root.join(RUNS_FILE)).map_err(sql)?;
        halterio_rpc::private_fs::restrict_sqlite_files(&root.join(RUNS_FILE));
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS runs (
                 id TEXT PRIMARY KEY,
                 automation_id TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 status TEXT NOT NULL,
                 chat_id TEXT,
                 record TEXT NOT NULL,
                 payload TEXT NOT NULL DEFAULT '{}'
             );
             CREATE INDEX IF NOT EXISTS runs_by_automation ON runs(automation_id, created_at);
             CREATE INDEX IF NOT EXISTS runs_by_status ON runs(status);
             CREATE INDEX IF NOT EXISTS runs_by_chat ON runs(chat_id);
             CREATE TABLE IF NOT EXISTS events (
                 automation_id TEXT NOT NULL,
                 event_id TEXT NOT NULL,
                 run_id TEXT,
                 at INTEGER NOT NULL,
                 PRIMARY KEY (automation_id, event_id)
             );",
        )
        .map_err(sql)?;
        Ok(Self {
            root: root.to_path_buf(),
            defs_path,
            defs: Mutex::new(defs),
            runs: Mutex::new(conn),
            secrets: Mutex::new(
                std::fs::read(root.join(SECRETS_FILE))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default(),
            ),
            secrets_path: root.join(SECRETS_FILE),
        })
    }

    // ---- definitions --------------------------------------------------

    pub(crate) fn read<T>(&self, f: impl FnOnce(&DefsFile) -> T) -> T {
        f(&lock(&self.defs))
    }

    /// Mutate a copy and persist it; the in-memory state changes only if the
    /// write succeeded.
    pub(crate) fn update<T>(
        &self,
        f: impl FnOnce(&mut DefsFile) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let mut defs = lock(&self.defs);
        let mut next = defs.clone();
        let out = f(&mut next)?;
        persist(&self.defs_path, &next)?;
        *defs = next;
        Ok(out)
    }

    pub(crate) fn automation(&self, id: &str) -> Option<Automation> {
        self.read(|d| d.automations.iter().find(|a| a.id == id).cloned())
    }

    pub(crate) fn state(&self, id: &str) -> AutomationState {
        self.read(|d| d.state.get(id).cloned().unwrap_or_default())
    }

    pub(crate) fn update_state(
        &self,
        id: &str,
        f: impl FnOnce(&mut AutomationState),
    ) -> Result<(), EngineError> {
        self.update(|d| {
            f(d.state.entry(id.to_string()).or_default());
            Ok(())
        })
    }

    pub(crate) fn settings(&self) -> Settings {
        self.read(|d| d.settings.clone())
    }

    // ---- memory -------------------------------------------------------

    fn memory_path(&self, id: &str) -> Result<PathBuf, EngineError> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(EngineError::Other("invalid automation id".into()));
        }
        Ok(self.root.join(DIR).join(id).join("MEMORY.md"))
    }

    pub(crate) fn automation_dir(&self, id: &str) -> Result<PathBuf, EngineError> {
        Ok(self
            .memory_path(id)?
            .parent()
            .expect("memory has a parent")
            .to_path_buf())
    }

    pub(crate) fn memory(&self, id: &str) -> Result<String, EngineError> {
        match std::fs::read_to_string(self.memory_path(id)?) {
            Ok(text) => Ok(text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(err) => Err(err.into()),
        }
    }

    pub(crate) fn set_memory(&self, id: &str, content: &str) -> Result<(), EngineError> {
        let path = self.memory_path(id)?;
        if content.trim().is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err.into()),
            }
        }
        write_atomic(&path, content.as_bytes())
    }

    // ---- tool secrets -------------------------------------------------

    /// Tool name → env for one automation.
    pub(crate) fn tool_secrets(&self, id: &str) -> BTreeMap<String, BTreeMap<String, String>> {
        lock(&self.secrets).get(id).cloned().unwrap_or_default()
    }

    pub(crate) fn set_tool_secrets(
        &self,
        id: &str,
        tools: BTreeMap<String, BTreeMap<String, String>>,
    ) -> Result<(), EngineError> {
        let mut secrets = lock(&self.secrets);
        let mut next = secrets.clone();
        if tools.is_empty() {
            next.remove(id);
        } else {
            next.insert(id.to_string(), tools);
        }
        if next == *secrets {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&next)
            .map_err(|e| EngineError::Other(format!("serialize secrets: {e}")))?;
        write_private(&self.secrets_path, &bytes)?;
        *secrets = next;
        Ok(())
    }

    /// A device-wide integration's secrets (the Linear API key), kept
    /// beside the tool secrets under a reserved id.
    pub(crate) fn integration(&self, name: &str) -> Option<BTreeMap<String, String>> {
        self.tool_secrets(INTEGRATIONS).remove(name)
    }

    pub(crate) fn integrations(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        self.tool_secrets(INTEGRATIONS)
    }

    pub(crate) fn set_integration(
        &self,
        name: &str,
        values: Option<BTreeMap<String, String>>,
    ) -> Result<(), EngineError> {
        let mut all = self.tool_secrets(INTEGRATIONS);
        match values {
            Some(values) => all.insert(name.to_string(), values),
            None => all.remove(name),
        };
        self.set_tool_secrets(INTEGRATIONS, all)
    }

    /// A webhook's signing key (H15), beside the tool secrets under
    /// [`halterio_proto::automations::WEBHOOK_SECRET_KEY`].
    pub(crate) fn webhook_secret(&self, id: &str) -> Option<String> {
        self.tool_secrets(id)
            .get(halterio_proto::automations::WEBHOOK_SECRET_KEY)?
            .get(WEBHOOK_SECRET_FIELD)
            .filter(|s| !s.is_empty())
            .cloned()
    }

    pub(crate) fn set_webhook_secret(
        &self,
        id: &str,
        secret: Option<&str>,
    ) -> Result<(), EngineError> {
        let mut all = self.tool_secrets(id);
        let slot = halterio_proto::automations::WEBHOOK_SECRET_KEY.to_string();
        match secret {
            Some(secret) => all.insert(
                slot,
                BTreeMap::from([(WEBHOOK_SECRET_FIELD.to_string(), secret.to_string())]),
            ),
            None => all.remove(&slot),
        };
        self.set_tool_secrets(id, all)
    }

    pub(crate) fn remove_files(&self, id: &str) {
        let _ = self.set_tool_secrets(id, BTreeMap::new());
        if let Ok(dir) = self.automation_dir(id) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Every chat a run of `automation_id`-like automations went to, with
    /// the automation: for recording chats started before enforced chats
    /// were kept.
    pub(crate) fn run_chats(&self) -> Result<Vec<(String, String)>, EngineError> {
        let conn = lock(&self.runs);
        let mut stmt = conn
            .prepare("SELECT DISTINCT chat_id, automation_id FROM runs WHERE chat_id IS NOT NULL")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(sql)?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    // ---- runs ---------------------------------------------------------

    pub(crate) fn insert_run(
        &self,
        run: &AutomationRun,
        payload: &RunPayload,
    ) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        conn.execute(
            "INSERT INTO runs (id, automation_id, created_at, status, chat_id, record, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                run.id,
                run.automation_id,
                run.created_at.timestamp_millis(),
                run.status.as_str(),
                run.chat_id,
                to_json(run)?,
                to_json(payload)?,
            ],
        )
        .map_err(sql)?;
        Ok(())
    }

    pub(crate) fn save_run(&self, run: &AutomationRun) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        conn.execute(
            "UPDATE runs SET status = ?2, chat_id = ?3, record = ?4 WHERE id = ?1",
            params![run.id, run.status.as_str(), run.chat_id, to_json(run)?],
        )
        .map_err(sql)?;
        Ok(())
    }

    pub(crate) fn save_payload(
        &self,
        run_id: &str,
        payload: &RunPayload,
    ) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        conn.execute(
            "UPDATE runs SET payload = ?2 WHERE id = ?1",
            params![run_id, to_json(payload)?],
        )
        .map_err(sql)?;
        Ok(())
    }

    pub(crate) fn run(&self, id: &str) -> Result<Option<(AutomationRun, RunPayload)>, EngineError> {
        let conn = lock(&self.runs);
        conn.query_row(
            "SELECT record, payload FROM runs WHERE id = ?1",
            params![id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(sql)?
        .map(|(record, payload)| Ok((from_json(&record)?, from_json(&payload)?)))
        .transpose()
    }

    /// The newest live (running or waiting) run in `chat_id`.
    pub(crate) fn live_run_for_chat(
        &self,
        chat_id: &str,
    ) -> Result<Option<AutomationRun>, EngineError> {
        Ok(self
            .runs_where(
                "chat_id = ?1 ORDER BY created_at DESC LIMIT 5",
                params![chat_id],
            )?
            .into_iter()
            .find(|r| r.status.is_live()))
    }

    pub(crate) fn latest_run_for_chat(
        &self,
        chat_id: &str,
    ) -> Result<Option<AutomationRun>, EngineError> {
        Ok(self
            .runs_where(
                "chat_id = ?1 ORDER BY created_at DESC LIMIT 1",
                params![chat_id],
            )?
            .into_iter()
            .next())
    }

    pub(crate) fn runs_with_status(
        &self,
        statuses: &[RunStatus],
    ) -> Result<Vec<AutomationRun>, EngineError> {
        let mut out = Vec::new();
        for status in statuses {
            out.extend(self.runs_where(
                "status = ?1 ORDER BY created_at ASC",
                params![status.as_str()],
            )?);
        }
        out.sort_by_key(|r| r.created_at);
        Ok(out)
    }

    /// Newest first.
    pub(crate) fn runs_for(
        &self,
        automation_id: &str,
        limit: usize,
    ) -> Result<Vec<AutomationRun>, EngineError> {
        self.runs_where(
            "automation_id = ?1 ORDER BY created_at DESC LIMIT ?2",
            params![automation_id, limit as i64],
        )
    }

    /// Newest first, across automations.
    pub(crate) fn recent_runs(
        &self,
        since: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<AutomationRun>, EngineError> {
        self.runs_where(
            "created_at >= ?1 ORDER BY created_at DESC LIMIT ?2",
            params![since.timestamp_millis(), limit as i64],
        )
    }

    /// Runs created or started for `automation_id` since `since` that count
    /// toward the hourly limit (skips don't).
    pub(crate) fn started_since(
        &self,
        automation_id: &str,
        since: DateTime<Utc>,
    ) -> Result<u32, EngineError> {
        let conn = lock(&self.runs);
        conn.query_row(
            "SELECT COUNT(*) FROM runs WHERE automation_id = ?1 AND created_at >= ?2 AND status != 'skipped'",
            params![automation_id, since.timestamp_millis()],
            |row| row.get::<_, u32>(0),
        )
        .map_err(sql)
    }

    fn runs_where(
        &self,
        clause: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<AutomationRun>, EngineError> {
        let conn = lock(&self.runs);
        let mut stmt = conn
            .prepare(&format!("SELECT record FROM runs WHERE {clause}"))
            .map_err(sql)?;
        let rows = stmt
            .query_map(params, |row| row.get::<_, String>(0))
            .map_err(sql)?;
        let mut out = Vec::new();
        for row in rows {
            match from_json::<AutomationRun>(&row.map_err(sql)?) {
                Ok(run) => out.push(run),
                Err(err) => tracing::warn!(error = %err, "unreadable automation run record"),
            }
        }
        Ok(out)
    }

    pub(crate) fn delete_runs(&self, automation_id: &str) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        conn.execute(
            "DELETE FROM runs WHERE automation_id = ?1",
            params![automation_id],
        )
        .map_err(sql)?;
        conn.execute(
            "DELETE FROM events WHERE automation_id = ?1",
            params![automation_id],
        )
        .map_err(sql)?;
        Ok(())
    }

    /// Keep 90 days and at most 500 runs per automation. Live and queued runs
    /// are never pruned.
    pub(crate) fn prune(&self, automation_id: &str, now: DateTime<Utc>) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        let cutoff = (now - TimeDelta::days(KEEP_DAYS)).timestamp_millis();
        conn.execute(
            "DELETE FROM runs WHERE automation_id = ?1 AND status NOT IN ('queued', 'running', 'awaitingInput')
               AND (created_at < ?2 OR id NOT IN (
                 SELECT id FROM runs WHERE automation_id = ?1 ORDER BY created_at DESC LIMIT ?3))",
            params![automation_id, cutoff, KEEP_RUNS],
        )
        .map_err(sql)?;
        conn.execute(
            "DELETE FROM events WHERE automation_id = ?1 AND at < ?2",
            params![automation_id, cutoff],
        )
        .map_err(sql)?;
        Ok(())
    }

    // ---- de-duplication -----------------------------------------------

    /// Claim `event_id` for `automation_id`. False when it already has a run,
    /// even from before a restart.
    pub(crate) fn claim_event(
        &self,
        automation_id: &str,
        event_id: &str,
        run_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, EngineError> {
        let conn = lock(&self.runs);
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO events (automation_id, event_id, run_id, at) VALUES (?1, ?2, ?3, ?4)",
                params![automation_id, event_id, run_id, now.timestamp_millis()],
            )
            .map_err(sql)?;
        Ok(inserted == 1)
    }

    /// Give `event_id` back, so the same event is taken when it comes again
    /// (a webhook call skipped for a reason that passes, H15).
    pub(crate) fn release_event(
        &self,
        automation_id: &str,
        event_id: &str,
    ) -> Result<(), EngineError> {
        let conn = lock(&self.runs);
        conn.execute(
            "DELETE FROM events WHERE automation_id = ?1 AND event_id = ?2",
            params![automation_id, event_id],
        )
        .map_err(sql)?;
        Ok(())
    }

    pub(crate) fn has_event(
        &self,
        automation_id: &str,
        event_id: &str,
    ) -> Result<bool, EngineError> {
        let conn = lock(&self.runs);
        conn.query_row(
            "SELECT 1 FROM events WHERE automation_id = ?1 AND event_id = ?2",
            params![automation_id, event_id],
            |_| Ok(()),
        )
        .optional()
        .map(|found| found.is_some())
        .map_err(sql)
    }
}

fn empty() -> DefsFile {
    DefsFile {
        version: VERSION,
        ..Default::default()
    }
}

/// Keep an unreadable store beside the fresh one instead of overwriting it.
fn preserve_unreadable(path: &Path) {
    let backup = path.with_extension(format!("json.unreadable-{}", Utc::now().timestamp()));
    if let Err(err) = std::fs::rename(path, &backup) {
        tracing::warn!(error = %err, "couldn't set the unreadable automations store aside");
    }
}

fn to_json<T: Serialize>(value: &T) -> Result<String, EngineError> {
    serde_json::to_string(value).map_err(|e| EngineError::Other(format!("serialize: {e}")))
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, EngineError> {
    serde_json::from_str(text).map_err(|e| EngineError::Other(format!("deserialize: {e}")))
}

fn persist(path: &Path, file: &DefsFile) -> Result<(), EngineError> {
    let mut bytes = serde_json::to_vec_pretty(file)
        .map_err(|err| EngineError::Other(format!("serialize automations: {err}")))?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Automation id → tool name → env.
type Secrets = BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>;

/// [`write_atomic`], readable by this user only.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), EngineError> {
    write_atomic_with(path, bytes, true)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), EngineError> {
    write_atomic_with(path, bytes, false)
}

fn write_atomic_with(path: &Path, bytes: &[u8], private: bool) -> Result<(), EngineError> {
    let parent = path
        .parent()
        .ok_or_else(|| EngineError::Other("store path has no parent".into()))?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let temp = parent.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), EngineError> {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::{RunTrigger, TriggerKind};

    fn run(id: &str, automation: &str, at: DateTime<Utc>, status: RunStatus) -> AutomationRun {
        AutomationRun {
            id: id.into(),
            automation_id: automation.into(),
            trigger: RunTrigger {
                kind: TriggerKind::Manual,
                event_id: None,
                scheduled_for: None,
                fired_at: at,
                catch_up: false,
                label: "Run now".into(),
            },
            status,
            skip_reason: None,
            outcome: None,
            summary: None,
            error: None,
            chat_id: Some(format!("chat-{id}")),
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: false,
            archived: false,
            created_at: at,
            started_at: None,
            finished_at: None,
        }
    }

    #[test]
    fn runs_round_trip_and_prune() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = Utc::now();
        let old = now - TimeDelta::days(100);
        store
            .insert_run(
                &run("old", "a", old, RunStatus::Settled),
                &RunPayload::default(),
            )
            .unwrap();
        store
            .insert_run(
                &run("live", "a", old, RunStatus::Running),
                &RunPayload::default(),
            )
            .unwrap();
        store
            .insert_run(
                &run("new", "a", now, RunStatus::Settled),
                &RunPayload::default(),
            )
            .unwrap();
        store.prune("a", now).unwrap();
        let ids: Vec<String> = store
            .runs_for("a", 10)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, vec!["new".to_string(), "live".to_string()]);
        assert_eq!(
            store.live_run_for_chat("chat-live").unwrap().map(|r| r.id),
            Some("live".into())
        );
    }

    #[test]
    fn events_are_claimed_once_across_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        {
            let store = Store::open(dir.path()).unwrap();
            assert!(store.claim_event("a", "pr:1:opened", "r1", now).unwrap());
            assert!(!store.claim_event("a", "pr:1:opened", "r2", now).unwrap());
            assert!(store.claim_event("b", "pr:1:opened", "r3", now).unwrap());
        }
        let store = Store::open(dir.path()).unwrap();
        assert!(store.has_event("a", "pr:1:opened").unwrap());
        assert!(!store.claim_event("a", "pr:1:opened", "r4", now).unwrap());
    }

    #[test]
    fn definitions_persist_and_memory_is_capped_to_the_dir() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .update_state("aut_1", |s| s.consecutive_failures = 3)
            .unwrap();
        store.set_memory("aut_1", "notes").unwrap();
        assert!(store.set_memory("../escape", "x").is_err());
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(reopened.state("aut_1").consecutive_failures, 3);
        assert_eq!(reopened.memory("aut_1").unwrap(), "notes");
        reopened.set_memory("aut_1", "").unwrap();
        assert_eq!(reopened.memory("aut_1").unwrap(), "");
    }

    #[test]
    fn tool_secrets_are_private_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let env = BTreeMap::from([("TOKEN".to_string(), "s3cret".to_string())]);
        store
            .set_tool_secrets("aut_1", BTreeMap::from([("slack".to_string(), env)]))
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(SECRETS_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(reopened.tool_secrets("aut_1")["slack"]["TOKEN"], "s3cret");
        reopened.remove_files("aut_1");
        assert!(reopened.tool_secrets("aut_1").is_empty());
    }

    #[test]
    fn an_unreadable_store_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DEFS_FILE), b"{ not json").unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert!(store.read(|d| d.automations.is_empty()));
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            names
                .iter()
                .any(|n| n.starts_with("automations.json.unreadable-"))
        );
    }
}

