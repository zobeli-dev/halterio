//! Connectors (IM9, docs/design/connectors.md): MCP servers set up once on
//! this computer, which every new session here gets through its Halterio MCP
//! server (`halterio_mcp`'s proxy), the way automation runs get their tools.
//!
//! Two files in the profile, both owner-only (0600 on Unix; the per-user
//! ACL of the data folder on Windows): `connectors.json` holds the list
//! (commands, the projects each one is off in) with every `env` value
//! empty, and `connector-secrets.json` holds the values. A value leaves the
//! secrets file only for `GetSessionConnectors`, which the session's own MCP
//! server asks over local IPC; views carry values empty with a `ready` flag,
//! and an empty value on save keeps the stored one. Nothing here logs a
//! value, and a parse error is never logged (serde quotes its input).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use halterio_proto::McpServer;
use halterio_proto::connectors::{
    Connector, ConnectorsSnapshot, MAX_CONNECTOR_ENV, MAX_CONNECTOR_VALUE_BYTES, MAX_CONNECTORS,
    valid_connector_env_key, valid_connector_name,
};
use halterio_rpc::{RpcError, RpcReply, methods};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize as _;

use crate::EngineError;

const DEFS_FILE: &str = "connectors.json";
const SECRETS_FILE: &str = "connector-secrets.json";
const VERSION: u32 = 1;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefsFile {
    version: u32,
    #[serde(default)]
    connectors: Vec<Connector>,
}

/// Connector name → env key → value.
type Secrets = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecretsFile {
    version: u32,
    #[serde(default)]
    secrets: Secrets,
}

impl Drop for SecretsFile {
    fn drop(&mut self) {
        for env in self.secrets.values_mut() {
            for value in env.values_mut() {
                value.zeroize();
            }
        }
    }
}

struct State {
    connectors: Vec<Connector>,
    secrets: SecretsFile,
}

struct Inner {
    defs_path: PathBuf,
    secrets_path: PathBuf,
    state: Mutex<State>,
}

/// This profile's connectors.
#[derive(Clone)]
pub struct Connectors {
    inner: Arc<Inner>,
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_CONNECTORS
            | methods::SAVE_CONNECTOR
            | methods::REMOVE_CONNECTOR
            | methods::GET_SESSION_CONNECTORS
    )
}

impl Connectors {
    pub fn open(profile_store_root: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(profile_store_root)?;
        let defs_path = profile_store_root.join(DEFS_FILE);
        let secrets_path = profile_store_root.join(SECRETS_FILE);
        let defs: DefsFile = read(&defs_path, "connectors")?.unwrap_or_default();
        let secrets: SecretsFile = read(&secrets_path, "connector tokens")?.unwrap_or_default();
        let mut connectors = defs.connectors;
        // The list never holds a value, even one a hand edit put there.
        for connector in &mut connectors {
            blank(&mut connector.tool.env);
            connector.tool.ready = false;
        }
        Ok(Self {
            inner: Arc::new(Inner {
                defs_path,
                secrets_path,
                state: Mutex::new(State {
                    connectors,
                    secrets,
                }),
            }),
        })
    }

    /// The views: values empty, `ready` when every value is stored.
    pub fn snapshot(&self) -> ConnectorsSnapshot {
        let state = lock(&self.inner.state);
        ConnectorsSnapshot {
            connectors: state
                .connectors
                .iter()
                .map(|c| view(c, &state.secrets.secrets))
                .collect(),
        }
    }

    /// Add or replace (by name) one connector. Its values move into the
    /// secrets file; an empty value keeps the stored one, and keys that are
    /// gone are dropped with their values.
    pub fn save(&self, mut connector: Connector) -> Result<ConnectorsSnapshot, EngineError> {
        normalize(&mut connector)?;
        let mut state = lock(&self.inner.state);
        let name = connector.tool.name.clone();
        let exists = state.connectors.iter().any(|c| c.tool.name == name);
        if !exists && state.connectors.len() >= MAX_CONNECTORS {
            return Err(other(format!(
                "A computer can have at most {MAX_CONNECTORS} connectors"
            )));
        }
        let old = state.secrets.secrets.get(&name);
        let mut kept = BTreeMap::new();
        for (key, value) in &mut connector.tool.env {
            let typed = std::mem::take(value);
            let typed = typed.trim();
            if !typed.is_empty() {
                kept.insert(key.clone(), typed.to_string());
            } else if let Some(stored) = old.and_then(|o| o.get(key)) {
                kept.insert(key.clone(), stored.clone());
            }
        }
        connector.tool.ready = false;
        let mut connectors = state.connectors.clone();
        match connectors.iter_mut().find(|c| c.tool.name == name) {
            Some(slot) => *slot = connector,
            None => connectors.push(connector),
        }
        let mut secrets = state.secrets.secrets.clone();
        if kept.is_empty() {
            secrets.remove(&name);
        } else {
            secrets.insert(name, kept);
        }
        self.persist(&mut state, connectors, secrets)?;
        drop(state);
        Ok(self.snapshot())
    }

    /// Remove one, and its values.
    pub fn remove(&self, name: &str) -> Result<ConnectorsSnapshot, EngineError> {
        let mut state = lock(&self.inner.state);
        if !state.connectors.iter().any(|c| c.tool.name == name) {
            return Err(other("That connector isn’t set up any more"));
        }
        let connectors = state
            .connectors
            .iter()
            .filter(|c| c.tool.name != name)
            .cloned()
            .collect();
        let mut secrets = state.secrets.secrets.clone();
        secrets.remove(name);
        self.persist(&mut state, connectors, secrets)?;
        drop(state);
        Ok(self.snapshot())
    }

    /// The servers a session in `space_id` starts, values included: those
    /// that are on, not off in its project, and have every value they need.
    pub fn servers_for(&self, space_id: Option<&str>) -> Vec<McpServer> {
        let state = lock(&self.inner.state);
        state
            .connectors
            .iter()
            .filter(|c| c.applies_to(space_id))
            .filter_map(|c| {
                let stored = state.secrets.secrets.get(&c.tool.name);
                let mut env = BTreeMap::new();
                for key in c.tool.env.keys() {
                    let value = stored.and_then(|s| s.get(key)).filter(|v| !v.is_empty())?;
                    env.insert(key.clone(), value.clone());
                }
                Some(McpServer {
                    name: c.tool.name.clone(),
                    command: c.tool.command.clone(),
                    args: c.tool.args.clone(),
                    env,
                })
            })
            .collect()
    }

    /// Write the secrets first: a list that names a value the file lacks
    /// only reads as "Needs a token", never the reverse.
    fn persist(
        &self,
        state: &mut State,
        connectors: Vec<Connector>,
        secrets: Secrets,
    ) -> Result<(), EngineError> {
        let next_secrets = SecretsFile {
            version: VERSION,
            secrets,
        };
        let mut bytes = serde_json::to_vec_pretty(&next_secrets)
            .map_err(|_| other("Couldn’t write the connector tokens"))?;
        let written = crate::runner::write_private_atomic(&self.inner.secrets_path, &bytes);
        bytes.zeroize();
        written?;
        let defs = DefsFile {
            version: VERSION,
            connectors: connectors.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&defs)
            .map_err(|err| other(format!("serialize connectors: {err}")))?;
        crate::runner::write_private_atomic(&self.inner.defs_path, &bytes)?;
        state.connectors = connectors;
        state.secrets = next_secrets;
        Ok(())
    }
}

/// The store's own RPCs. `GetSessionConnectors` needs the chat's project and
/// is answered in `rpc/connectors.rs`.
pub async fn dispatch(
    connectors: &Connectors,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    #[derive(Deserialize)]
    struct SaveParams {
        connector: Connector,
    }
    #[derive(Deserialize)]
    struct NameParams {
        name: String,
    }
    let failed = |err: EngineError| RpcError::Failed(err.to_string());
    let store = connectors.clone();
    let snapshot = match method {
        methods::LIST_CONNECTORS => connectors.snapshot(),
        methods::SAVE_CONNECTOR => {
            // Never quote the params back: they hold the token.
            let p: SaveParams = serde_json::from_value(params)
                .map_err(|_| RpcError::BadParams("SaveConnector needs {connector}".into()))?;
            tokio::task::spawn_blocking(move || store.save(p.connector))
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(failed)?
        }
        methods::REMOVE_CONNECTOR => {
            let p: NameParams = serde_json::from_value(params)
                .map_err(|err| RpcError::BadParams(err.to_string()))?;
            tokio::task::spawn_blocking(move || store.remove(&p.name))
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(failed)?
        }
        other => return Err(RpcError::UnknownMethod(other.to_string())),
    };
    RpcReply::value(&snapshot)
}

fn view(connector: &Connector, secrets: &Secrets) -> Connector {
    let mut out = connector.clone();
    let stored = secrets.get(&out.tool.name);
    out.tool.ready = out
        .tool
        .env
        .keys()
        .all(|k| stored.and_then(|s| s.get(k)).is_some_and(|v| !v.is_empty()));
    blank(&mut out.tool.env);
    out
}

fn blank(env: &mut BTreeMap<String, String>) {
    for value in env.values_mut() {
        value.zeroize();
        value.clear();
    }
}

/// Trim and check a connector from the page (or a paired device).
fn normalize(c: &mut Connector) -> Result<(), EngineError> {
    let fail = |m: &str| Err(other(m));
    c.tool.name = c.tool.name.trim().to_lowercase();
    c.tool.kind = c.tool.kind.trim().to_string();
    c.tool.command = c.tool.command.trim().to_string();
    if !valid_connector_name(&c.tool.name) {
        return fail(
            "A connector’s name is up to 24 lowercase letters, digits, - and _ (not halterio)",
        );
    }
    if c.tool.kind.is_empty() {
        c.tool.kind = "custom".into();
    }
    if c.tool.command.is_empty() {
        return fail("A connector needs the command that starts its server");
    }
    if c.tool.command.contains(['\n', '\r']) {
        return fail("A connector’s command is one line");
    }
    if c.tool.env.len() > MAX_CONNECTOR_ENV {
        return Err(other(format!(
            "A connector can have at most {MAX_CONNECTOR_ENV} tokens"
        )));
    }
    let mut env = BTreeMap::new();
    for (key, value) in std::mem::take(&mut c.tool.env) {
        let key = key.trim().to_string();
        if !valid_connector_env_key(&key) {
            return Err(other(format!(
                "{key:?} can’t be a connector’s variable: use letters, digits and _"
            )));
        }
        if value.len() > MAX_CONNECTOR_VALUE_BYTES {
            return fail("That token is too long");
        }
        if value.trim().contains(['\n', '\r']) {
            return fail("A token is one line");
        }
        env.insert(key, value);
    }
    c.tool.env = env;
    c.off_projects.retain(|p| !p.trim().is_empty());
    c.off_projects.sort();
    c.off_projects.dedup();
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> Result<Option<T>, EngineError> {
    match std::fs::read(path) {
        Ok(mut bytes) => {
            let parsed = serde_json::from_slice::<T>(&bytes).ok();
            bytes.zeroize();
            if parsed.is_none() {
                tracing::warn!(path = %path.display(), "unreadable {what}; starting empty");
            }
            Ok(parsed)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::{AutomationTool, tool_from_preset};

    fn stub(name: &str, token: &str) -> Connector {
        Connector {
            tool: AutomationTool {
                kind: "custom".into(),
                name: name.into(),
                command: "sh".into(),
                args: vec!["-c".into(), "cat".into()],
                env: BTreeMap::from([("STUB_TOKEN".to_string(), token.to_string())]),
                ready: false,
            },
            enabled: true,
            off_projects: Vec::new(),
        }
    }

    #[test]
    fn tokens_are_write_only_and_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        let snapshot = store.save(stub("stub", "s3cret-token")).unwrap();
        let view = &snapshot.connectors[0];
        assert!(view.tool.ready);
        assert_eq!(view.tool.env["STUB_TOKEN"], "");
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("s3cret"));

        // The list file holds no value; the secrets file does, owner-only.
        let defs = std::fs::read_to_string(dir.path().join(DEFS_FILE)).unwrap();
        assert!(defs.contains("\"stub\""));
        assert!(!defs.contains("s3cret"));
        let secrets = std::fs::read_to_string(dir.path().join(SECRETS_FILE)).unwrap();
        assert!(secrets.contains("s3cret-token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in [DEFS_FILE, SECRETS_FILE] {
                let mode = std::fs::metadata(dir.path().join(file))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o600, "{file}");
            }
        }

        // An empty value on save keeps the stored one; reopening keeps both.
        store.save(stub("stub", "")).unwrap();
        let reopened = Connectors::open(dir.path()).unwrap();
        assert!(reopened.snapshot().connectors[0].tool.ready);
        assert_eq!(
            reopened.servers_for(None)[0].env["STUB_TOKEN"],
            "s3cret-token"
        );
        // A new value replaces it.
        reopened.save(stub("stub", " other ")).unwrap();
        assert_eq!(reopened.servers_for(None)[0].env["STUB_TOKEN"], "other");
    }

    #[test]
    fn a_value_written_into_the_list_by_hand_is_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let mut leaked = stub("stub", "typed-in-the-list");
        leaked.tool.ready = true;
        let file = DefsFile {
            version: VERSION,
            connectors: vec![leaked],
        };
        std::fs::write(
            dir.path().join(DEFS_FILE),
            serde_json::to_vec(&file).unwrap(),
        )
        .unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        let snapshot = serde_json::to_string(&store.snapshot()).unwrap();
        assert!(!snapshot.contains("typed-in-the-list"), "{snapshot}");
        assert!(!store.snapshot().connectors[0].tool.ready);
        // And it isn't started without a stored token.
        assert!(store.servers_for(None).is_empty());
    }

    #[test]
    fn sessions_get_what_is_on_for_their_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        let mut a = stub("alpha", "a");
        a.off_projects = vec!["space-off".into()];
        store.save(a).unwrap();
        let mut b = stub("beta", "b");
        b.enabled = false;
        store.save(b).unwrap();
        // A preset still waiting for its token isn't started.
        let mut sentry = Connector {
            tool: tool_from_preset("sentry").unwrap(),
            enabled: true,
            off_projects: Vec::new(),
        };
        sentry.tool.name = "sentry".into();
        store.save(sentry).unwrap();

        let names = |space: Option<&str>| -> Vec<String> {
            store
                .servers_for(space)
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        assert_eq!(names(Some("space-on")), vec!["alpha"]);
        assert!(names(Some("space-off")).is_empty());
        assert_eq!(names(None), vec!["alpha"]);
        let snapshot = store.snapshot();
        assert_eq!(snapshot.connectors.len(), 3);
        assert!(!snapshot.connectors[2].tool.ready);
    }

    #[test]
    fn remove_deletes_the_token_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        store.save(stub("stub", "s3cret")).unwrap();
        let snapshot = store.remove("stub").unwrap();
        assert!(snapshot.connectors.is_empty());
        let secrets = std::fs::read_to_string(dir.path().join(SECRETS_FILE)).unwrap();
        assert!(!secrets.contains("s3cret"));
        assert!(store.remove("stub").is_err());
    }

    #[test]
    fn bad_connectors_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        for bad in [
            stub("Halterio", "x"),
            stub("a__b", "x"),
            {
                let mut c = stub("ok", "x");
                c.tool.command = " ".into();
                c
            },
            {
                let mut c = stub("ok", "x");
                c.tool.env = BTreeMap::from([("PATH".to_string(), "/tmp".to_string())]);
                c
            },
            {
                let mut c = stub("ok", "x");
                c.tool.env = BTreeMap::from([("T".to_string(), "a\nb".to_string())]);
                c
            },
        ] {
            assert!(store.save(bad).is_err());
        }
        assert!(store.snapshot().connectors.is_empty());
        assert!(!dir.path().join(DEFS_FILE).exists());
        for i in 0..MAX_CONNECTORS {
            store.save(stub(&format!("s{i}"), "x")).unwrap();
        }
        let err = store.save(stub("one-more", "x")).unwrap_err();
        assert!(err.to_string().contains("at most"), "{err}");
        // Replacing one at the limit still works.
        store.save(stub("s0", "y")).unwrap();
    }

    #[tokio::test]
    async fn the_save_rpc_never_quotes_its_params() {
        let dir = tempfile::tempdir().unwrap();
        let store = Connectors::open(dir.path()).unwrap();
        let Err(err) = dispatch(
            &store,
            methods::SAVE_CONNECTOR,
            serde_json::json!({ "connector": { "name": 7, "env": { "T": "s3cret" } } }),
        )
        .await
        else {
            panic!("a bad connector is refused")
        };
        assert!(!format!("{err:?}").contains("s3cret"), "{err:?}");
        let saved = dispatch(
            &store,
            methods::SAVE_CONNECTOR,
            serde_json::json!({ "connector": stub("stub", "s3cret") }),
        )
        .await
        .unwrap();
        let RpcReply::Value(value) = saved else {
            panic!("a value")
        };
        assert!(!value.to_string().contains("s3cret"), "{value}");
        assert_eq!(value["connectors"][0]["ready"], true);
    }
}
