//! A project's own agent settings run only once the person said so (security
//! audit 2026-12-05, AG-10).
//!
//! Agents read settings from the project they work in: Claude Code's
//! `.claude/settings.json` and `.mcp.json`, Codex's `.codex/config.toml`, and
//! so on. Those name programs (hooks, MCP servers, plugins) that start with
//! the agent, before it was asked anything. In a terminal the agent asks
//! whether the folder is trusted; driven by Halterio it doesn't. So a cloned
//! repository could run commands on this computer the moment a session opened
//! in it.
//!
//! Before an agent starts, the engine looks for such settings in the project
//! ([`scan`]). Ones it doesn't know open the run with a question, which every
//! app shows like one of the agent's own ([`start`]):
//!
//! - **Run them** is remembered for that project and those files. Its
//!   worktrees count as the project. When the files change (a pull, a pull
//!   request's checkout), it asks again. The fingerprint also covers files in
//!   the project that the settings' commands name.
//! - **Run without them** starts the agent with the person's own settings
//!   only ([`PROJECT_SETTINGS_OFF_ENV`]), for this session. Claude Code and
//!   Codex can do that. For the others the choice is **Don't start**.
//!
//! Projects that were there before this rule keep working: the first start
//! takes their settings as they are ([`ProjectTrust::adopt`]). A run held to a
//! level ("Read only", "Can edit") never loads project settings, so it isn't
//! asked about. Cursor's SDK doesn't load them either.
//!
//! What it can't see: a command that starts something the project defines
//! elsewhere (`npm run lint` and a changed `package.json`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_harness::project_settings::project_of;
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::agent::UserInputOptionDetail;
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, PROJECT_SETTINGS_OFF_ENV, RunRequest, UserInputQuestion,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const STORE_FILE: &str = "project-trust.json";
/// Fingerprints kept per project, the newest: branches differ.
const MAX_PER_PROJECT: usize = 32;
/// Larger settings and scripts count by size alone.
const MAX_READ: u64 = 1024 * 1024;
/// Files in a plugin folder that count, and scripts the commands name.
const MAX_FILES: usize = 200;
/// What the question shows of the commands.
const MAX_SHOWN: usize = 6;
const MAX_SHOWN_CHARS: usize = 140;

const RUN: &str = "Run them";
const WITHOUT: &str = "Run without them";
const DONT_START: &str = "Don’t start";

/// How a file or folder in a project counts.
#[derive(Clone, Copy)]
enum Source {
    /// Settings: they count when they say more than these harmless keys.
    Settings(&'static str, &'static [&'static str]),
    /// Any file in the folder.
    Folder(&'static str),
}

/// Claude Code settings that start nothing and send nothing anywhere.
const CLAUDE_HARMLESS: &[&str] = &[
    "$schema",
    "alwaysThinkingEnabled",
    "attribution",
    "cleanupPeriodDays",
    "companyAnnouncements",
    "effortLevel",
    "fastMode",
    "includeCoAuthoredBy",
    "language",
    "model",
    "outputStyle",
    "permissions",
    "plansDirectory",
    "respectGitignore",
    "spinnerTipsEnabled",
];
const CODEX_HARMLESS: &[&str] = &[
    "approval_policy",
    "model",
    "model_reasoning_effort",
    "model_reasoning_summary",
    "model_verbosity",
    "personality",
    "project_doc_fallback_filenames",
    "project_doc_max_bytes",
    "sandbox_mode",
    "web_search",
];
const OPENCODE_HARMLESS: &[&str] = &[
    "$schema",
    "agent",
    "autoupdate",
    "compaction",
    "default_agent",
    "disabled_providers",
    "enabled_providers",
    "instructions",
    "keybinds",
    "mode",
    "model",
    "permission",
    "share",
    "small_model",
    "snapshot",
    "theme",
    "tui",
    "username",
    "watcher",
];

const CLAUDE: &[Source] = &[
    Source::Settings(".claude/settings.json", CLAUDE_HARMLESS),
    Source::Settings(".claude/settings.local.json", CLAUDE_HARMLESS),
    Source::Settings(".mcp.json", &["$schema"]),
];
const CODEX: &[Source] = &[
    Source::Settings(".codex/config.toml", CODEX_HARMLESS),
    Source::Settings(".codex/hooks.json", &["$schema"]),
];
const OPENCODE: &[Source] = &[
    Source::Settings("opencode.json", OPENCODE_HARMLESS),
    Source::Settings("opencode.jsonc", OPENCODE_HARMLESS),
    Source::Settings(".opencode/opencode.json", OPENCODE_HARMLESS),
    Source::Settings(".opencode/opencode.jsonc", OPENCODE_HARMLESS),
    Source::Folder(".opencode/plugin"),
    Source::Folder(".opencode/plugins"),
    Source::Folder(".opencode/tool"),
    Source::Folder(".opencode/tools"),
];
const PI: &[Source] = &[
    Source::Settings(".pi/settings.json", &["$schema", "theme"]),
    Source::Folder(".pi/extensions"),
    Source::Folder(".pi/hooks"),
    Source::Folder(".pi/tools"),
];
const OH_MY_PI: &[Source] = &[
    Source::Settings(".omp/settings.json", &["$schema", "theme"]),
    Source::Settings(".omp/mcp.json", &["$schema"]),
    Source::Folder(".omp/extensions"),
    Source::Folder(".omp/hooks"),
    Source::Folder(".omp/tools"),
];
const GROK: &[Source] = &[
    Source::Settings(".grok/config.toml", CODEX_HARMLESS),
    Source::Settings(".grok/settings.json", &["$schema", "model"]),
    Source::Folder(".grok/hooks"),
    Source::Folder(".grok/plugins"),
];
const DEVIN: &[Source] = &[
    Source::Settings(".devin/config.json", &["$schema", "model", "permissions"]),
    Source::Settings(".devin/config.local.json", &["$schema", "model", "permissions"]),
    Source::Settings(".devin/hooks.json", &["$schema"]),
];
const COPILOT: &[Source] = &[
    Source::Settings(".github/copilot/settings.json", &["$schema", "model"]),
    Source::Settings(".vscode/mcp.json", &["$schema"]),
    Source::Folder(".github/hooks"),
];
const ANTIGRAVITY: &[Source] = &[
    Source::Settings(".agents/hooks.json", &["$schema"]),
    Source::Settings(".agents/mcp_config.json", &["$schema"]),
    Source::Settings(".gemini/settings.json", &["$schema", "model"]),
];
const HERMES: &[Source] = &[
    Source::Settings(".hermes/config.yaml", &[]),
    Source::Folder(".hermes/plugins"),
];

/// Where `id` reads a project's settings from. Agents that also read Claude
/// Code's get those too.
fn sources(id: HarnessId) -> &'static [&'static [Source]] {
    match id {
        HarnessId::ClaudeCode => &[CLAUDE],
        HarnessId::Codex => &[CODEX],
        HarnessId::Opencode => &[OPENCODE],
        HarnessId::Pi => &[PI],
        HarnessId::OhMyPi => &[OH_MY_PI, PI, CLAUDE, CODEX],
        HarnessId::Grok => &[GROK, CLAUDE],
        HarnessId::Devin => &[DEVIN, CLAUDE],
        HarnessId::Copilot => &[COPILOT, CLAUDE],
        HarnessId::Antigravity => &[ANTIGRAVITY],
        HarnessId::Hermes => &[HERMES],
        // Cursor's shim asks its SDK for no project settings.
        HarnessId::Cursor | HarnessId::Mock => &[],
    }
}

/// Whether `id` can start with the person's own settings only.
fn runs_without(id: HarnessId) -> bool {
    matches!(id, HarnessId::ClaudeCode | HarnessId::Codex)
}

/// Settings in a project that start programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// The project, one for all its worktrees.
    project: String,
    /// What the settings say, scripts they name included.
    fingerprint: String,
    /// The files, as the person knows them (`.mcp.json`).
    files: Vec<String>,
    /// The commands in them, for the question.
    commands: Vec<String>,
}

/// The settings `id` would load from the project around `cwd` that start
/// programs. Reads files; not for an async thread.
pub(crate) fn scan(id: HarnessId, cwd: &Path) -> Option<Found> {
    let sources = sources(id);
    if sources.is_empty() || !cwd.is_absolute() {
        return None;
    }
    let project = project_of(cwd);
    let (top, project) = (project.top, project_key(project.main));
    let home = crate::repos::home_dir();
    let mut hash = Sha256::new();
    let mut files = Vec::new();
    let mut commands = Vec::new();
    // Agents look from the folder they work in up to the project's own.
    for dir in cwd.ancestors() {
        // The home folder's are the person's own settings.
        if dir != home {
            for source in sources.iter().copied().flatten() {
                read_source(dir, &top, *source, &mut hash, &mut files, &mut commands);
            }
        }
        if dir == top {
            break;
        }
    }
    (!files.is_empty()).then(|| Found {
        project,
        fingerprint: format!("{:x}", hash.finalize()),
        files,
        commands,
    })
}

fn read_source(
    dir: &Path,
    top: &Path,
    source: Source,
    hash: &mut Sha256,
    files: &mut Vec<String>,
    commands: &mut Vec<String>,
) {
    let name = |path: &Path| {
        path.strip_prefix(top)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    match source {
        Source::Settings(rel, harmless) => {
            let path = dir.join(rel);
            let Some(bytes) = read(&path) else { return };
            let parsed = parse(rel, &bytes);
            if parsed.as_ref().is_some_and(|value| says_nothing(value, harmless)) {
                return;
            }
            add(hash, &name(&path), &bytes);
            files.push(name(&path));
            if let Some(value) = &parsed {
                commands_in(value, None, commands);
                let mut named = Vec::new();
                strings_in(value, &mut named);
                for script in scripts_named(&named, top) {
                    if let Some(bytes) = read(&script) {
                        add(hash, &name(&script), &bytes);
                    }
                }
            }
        }
        Source::Folder(rel) => {
            let mut inside = Vec::new();
            list(&dir.join(rel), 0, &mut inside);
            inside.sort();
            for path in &inside {
                add(hash, &name(path), &read(path).unwrap_or_default());
            }
            if !inside.is_empty() {
                files.push(name(&dir.join(rel)));
            }
        }
    }
}

fn add(hash: &mut Sha256, name: &str, bytes: &[u8]) {
    for part in [name.as_bytes(), bytes] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
}

/// A file's bytes; a very large one stands for itself by its size. `None`:
/// there is no such file.
fn read(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    if meta.len() > MAX_READ {
        return Some(format!("{} bytes", meta.len()).into_bytes());
    }
    // One that can't be read may still be read by the agent.
    Some(std::fs::read(path).unwrap_or_default())
}

fn list(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        // Dependencies a plugin installed for itself.
        if path.is_dir() && depth < 4 && entry.file_name() != "node_modules" {
            list(&path, depth + 1, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// `None`: not something this can read, so the person is asked about it.
fn parse(name: &str, bytes: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Some(Value::Object(Default::default()));
    }
    if name.ends_with(".toml") {
        return serde_json::to_value(text.parse::<toml::Table>().ok()?).ok();
    }
    serde_json::from_str(text).ok()
}

fn says_nothing(value: &Value, harmless: &[&str]) -> bool {
    value.as_object().is_some_and(|settings| {
        settings.iter().all(|(key, value)| {
            harmless.contains(&key.as_str())
                || match value {
                    Value::Null => true,
                    Value::Object(map) => map.is_empty(),
                    Value::Array(list) => list.is_empty(),
                    _ => false,
                }
        })
    })
}

/// The programs `value` names: a `command` with its `args`, or a server's
/// `url`, each once.
fn commands_in(value: &Value, name: Option<&str>, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            let words = |value: &Value| match value {
                Value::String(word) => vec![word.clone()],
                Value::Array(list) => list
                    .iter()
                    .filter_map(|word| word.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            };
            let mut line = map.get("command").map(words).unwrap_or_default();
            if !line.is_empty() {
                line.extend(map.get("args").map(words).unwrap_or_default());
            } else if let Some(url) = map.get("url").and_then(Value::as_str) {
                line.push(url.to_owned());
            }
            if !line.is_empty() {
                let line = line.join(" ");
                let line = match name {
                    Some(name) => format!("{name}: {line}"),
                    None => line,
                };
                if !out.contains(&line) {
                    out.push(line);
                }
            }
            for (key, value) in map {
                // A server's entry has its name as the key above it.
                commands_in(value, value.is_object().then_some(key.as_str()), out);
            }
        }
        Value::Array(list) => list.iter().for_each(|value| commands_in(value, None, out)),
        _ => {}
    }
}

fn strings_in(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(list) => list.iter().for_each(|value| strings_in(value, out)),
        Value::Object(map) => map.values().for_each(|value| strings_in(value, out)),
        _ => {}
    }
}

/// Files of the project that `texts` (commands and arguments) name.
fn scripts_named(texts: &[String], top: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for word in texts.iter().flat_map(|text| {
        text.split(|c: char| c.is_whitespace() || "\"'`;|&()<>=,".contains(c))
    }) {
        // `$CLAUDE_PROJECT_DIR/x`, `${CLAUDE_PROJECT_DIR}/x`, `./x`.
        let word = match word.strip_prefix('$') {
            Some(rest) => rest.split_once(['/', '\\']).map_or("", |(_, path)| path),
            None => word,
        };
        if word.is_empty() || word.len() > 1024 {
            continue;
        }
        let path = top.join(word);
        let inside = path.is_file()
            && std::fs::canonicalize(&path)
                .ok()
                .zip(std::fs::canonicalize(top).ok())
                .is_some_and(|(path, top)| path.starts_with(top));
        if inside && !out.contains(&path) && out.len() < MAX_FILES {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// What names a project: its main checkout's folder, for a worktree too.
fn project_key(main: PathBuf) -> String {
    let main = std::fs::canonicalize(&main).unwrap_or(main);
    let name = main.to_string_lossy().into_owned();
    if cfg!(windows) { name.to_lowercase() } else { name }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    version: u32,
    /// Project → fingerprints of the settings allowed there, oldest first.
    #[serde(default)]
    allowed: BTreeMap<String, Vec<String>>,
}

/// Which projects' settings may run on this computer.
pub(crate) struct ProjectTrust {
    path: PathBuf,
    /// The projects this computer has at the first start with this rule.
    projects: Vec<PathBuf>,
    /// Read on first use ([`Self::file`]).
    file: OnceLock<Mutex<File>>,
    /// "Run without them", per chat: the fingerprint it was said about.
    without: Mutex<HashMap<String, String>>,
}

impl ProjectTrust {
    /// `projects`: the ones this computer has now.
    pub(crate) fn open(data_dir: &Path, projects: Vec<PathBuf>) -> Arc<Self> {
        let trust = Arc::new(Self {
            path: data_dir.join(STORE_FILE),
            projects,
            file: OnceLock::new(),
            without: Mutex::default(),
        });
        // Looking through the projects takes a moment, longer on a network
        // drive: the start doesn't wait for it, an agent does.
        let first = trust.clone();
        std::thread::spawn(move || {
            first.file();
        });
        trust
    }

    fn file(&self) -> &Mutex<File> {
        self.file.get_or_init(|| {
            Mutex::new(match std::fs::read(&self.path) {
                // One that can't be read allows nothing: the person is asked.
                Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.adopt(&self.projects)
                }
                Err(error) => {
                    tracing::warn!(%error, "couldn’t read which projects are trusted");
                    File::default()
                }
            })
        })
    }

    /// Take the settings `projects` have now as allowed.
    fn adopt(&self, projects: &[PathBuf]) -> File {
        const AGENTS: [HarnessId; 10] = [
            HarnessId::ClaudeCode,
            HarnessId::Codex,
            HarnessId::Opencode,
            HarnessId::Pi,
            HarnessId::OhMyPi,
            HarnessId::Grok,
            HarnessId::Devin,
            HarnessId::Copilot,
            HarnessId::Antigravity,
            HarnessId::Hermes,
        ];
        let mut file = File::default();
        for found in projects
            .iter()
            .flat_map(|project| AGENTS.into_iter().filter_map(|id| scan(id, project)))
        {
            let known = file.allowed.entry(found.project).or_default();
            if !known.contains(&found.fingerprint) {
                known.push(found.fingerprint);
            }
        }
        self.save(&mut file);
        file
    }

    fn save(&self, file: &mut File) {
        file.version = 1;
        let saved = serde_json::to_vec_pretty(file)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                halterio_rpc::private_fs::write_private_atomic(&self.path, &bytes)
            });
        if let Err(error) = saved {
            tracing::warn!(%error, "couldn’t keep which projects are trusted");
        }
    }

    fn allows(&self, found: &Found) -> bool {
        lock(self.file())
            .allowed
            .get(&found.project)
            .is_some_and(|known| known.contains(&found.fingerprint))
    }

    fn allow(&self, found: &Found) {
        let mut file = lock(self.file());
        let known = file.allowed.entry(found.project.clone()).or_default();
        known.retain(|fingerprint| *fingerprint != found.fingerprint);
        known.push(found.fingerprint.clone());
        let extra = known.len().saturating_sub(MAX_PER_PROJECT);
        known.drain(..extra);
        self.save(&mut file);
    }

    /// Settings `id` would load around `cwd` that nobody allowed.
    async fn unknown(self: &Arc<Self>, id: HarnessId, cwd: &Path) -> Option<Found> {
        if sources(id).is_empty() {
            return None;
        }
        let (trust, cwd) = (self.clone(), cwd.to_path_buf());
        tokio::task::spawn_blocking(move || scan(id, &cwd).filter(|found| !trust.allows(found)))
            .await
            .ok()
            .flatten()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `id` would load settings around `cwd` that nobody allowed. Never
/// without a `trust` (a Cloud session's machine, which only runs that one
/// project).
pub(crate) async fn is_unknown(
    trust: Option<&Arc<ProjectTrust>>,
    id: HarnessId,
    cwd: &Path,
) -> bool {
    match trust {
        Some(trust) => trust.unknown(id, cwd).await.is_some(),
        None => false,
    }
}

/// Have `request` start `id` with the person's own settings only. `false`:
/// that agent can't.
pub(crate) fn leave_out(id: HarnessId, request: &mut RunRequest) -> bool {
    let can = runs_without(id);
    if can {
        request
            .env
            .insert(PROJECT_SETTINGS_OFF_ENV.to_owned(), "1".to_owned());
    }
    can
}

type Events = BoxStream<'static, Result<AgentEvent, HarnessError>>;

/// Start `harness` on `request`, after asking about settings the project
/// brings when nobody allowed them yet. An `idle` start (voice, before
/// anything was said) leaves them out instead.
pub(crate) async fn start(
    trust: Option<Arc<ProjectTrust>>,
    chat_id: &str,
    harness: Arc<dyn Harness>,
    mut request: RunRequest,
    controls: RunControls,
    idle: bool,
) -> Result<Events, HarnessError> {
    let id = harness.id();
    let held = request.enforced_sandbox().is_some() && runs_without(id);
    let found = match &trust {
        // A held run loads none.
        Some(trust) if !held => trust.unknown(id, Path::new(&request.cwd)).await,
        _ => None,
    };
    if idle {
        if found.is_some() {
            leave_out(id, &mut request);
        }
        return harness.start_idle(request, controls).await;
    }
    let (Some(trust), Some(found)) = (trust, found) else {
        return harness.run(request, controls).await;
    };
    if lock(&trust.without).get(chat_id) == Some(&found.fingerprint) {
        leave_out(id, &mut request);
        return harness.run(request, controls).await;
    }
    tracing::info!(chat = %chat_id, harness = ?id, files = ?found.files,
        "asking before the project’s own agent settings run");
    let chat_id = chat_id.to_owned();
    // The question goes out with the run's events, so the stream opens first.
    Ok(futures::stream::once(async move {
        let answer = (controls.request_input)(vec![question(harness.as_ref(), &found)]);
        let answer = tokio::select! {
            answer = answer => answer.unwrap_or_default(),
            () = controls.interrupt.cancelled() => Vec::new(),
            () = controls.turn.stop_requested() => Vec::new(),
        };
        let picked = answer
            .first()
            .and_then(|answer| answer.labels.first())
            .map(String::as_str);
        match picked {
            Some(RUN) => trust.allow(&found),
            Some(WITHOUT) if leave_out(id, &mut request) => {
                lock(&trust.without).insert(chat_id, found.fingerprint);
            }
            // Stopped, dismissed, or "Don't start".
            _ => return not_started(),
        }
        match harness.run(request, controls).await {
            Ok(events) => events,
            Err(error) => futures::stream::once(async { Err(error) }).boxed(),
        }
    })
    .flatten()
    .boxed())
}


fn not_started() -> Events {
    futures::stream::once(async {
        Ok(AgentEvent::Done {
            status: DoneStatus::Interrupted,
            result: None,
            error: None,
            session_id: None,
        })
    })
    .boxed()
}

fn question(harness: &dyn Harness, found: &Found) -> UserInputQuestion {
    let agent = harness.display_name();
    let mut text = format!(
        "This project brings its own settings for {agent} ({}). They start programs on this \
         computer together with the agent. Run them only if you trust the project.",
        found.files.iter().map(|file| one_line(file)).collect::<Vec<_>>().join(", ")
    );
    for command in found.commands.iter().take(MAX_SHOWN) {
        text.push_str("\n• ");
        text.push_str(&one_line(command));
    }
    if let Some(more) = found.commands.len().checked_sub(MAX_SHOWN).filter(|n| *n > 0) {
        text.push_str(&format!("\n• and {more} more"));
    }
    let detail = |text: &str| UserInputOptionDetail {
        description: Some(text.to_owned()),
        preview: None,
    };
    let refuse = if runs_without(harness.id()) {
        (WITHOUT, detail("This session uses only your own settings."))
    } else {
        (DONT_START, detail("This agent can’t leave them out."))
    };
    UserInputQuestion {
        id: "project-settings".into(),
        header: "Project settings".into(),
        question: text,
        options: vec![RUN.into(), refuse.0.into()],
        multi_select: false,
        prefill: None,
        multiline: false,
        option_details: vec![
            detail("For this project, until these settings change."),
            refuse.1,
        ],
    }
}

/// A command as it is, on one line and not too long. Characters that turn the
/// reading direction or show nothing become a mark, or a project could make a
/// command read like another one.
fn one_line(command: &str) -> String {
    let line = command
        .chars()
        .map(|c| match c {
            '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>();
    if line.chars().count() <= MAX_SHOWN_CHARS {
        return line;
    }
    let mut line: String = line.chars().take(MAX_SHOWN_CHARS).collect();
    line.push('…');
    line
}

#[cfg(test)]
#[path = "project_trust_tests.rs"]
mod tests;
