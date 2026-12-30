//! Credential bytes are hashed locally and never included in diagnostics or disk catalogs.
use crate::{HarnessError, ModelContext};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use halterio_proto::HarnessId;

pub(crate) fn root(variable: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback)
}

pub(crate) fn context(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
) -> Result<ModelContext, HarnessError> {
    context_in(id, binary, extra, None)
}

/// [`context`] for the account whose config home is `account` (`None`: the
/// CLI's own default home).
pub(crate) fn context_in(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
    account: Option<&Path>,
) -> Result<ModelContext, HarnessError> {
    let home = crate::executable::home_or_current_dir();
    let config = |variable: &str, default: &str| match account {
        Some(dir) => dir.to_owned(),
        None => root(variable, home.join(default)),
    };
    let files = match id {
        HarnessId::Codex => vec![config("CODEX_HOME", ".codex").join("auth.json")],
        HarnessId::ClaudeCode => {
            let root = config("CLAUDE_CONFIG_DIR", ".claude");
            vec![root.join("settings.json"), root.join(".credentials.json")]
        }
        HarnessId::Cursor => vec![home.join(".cursor/sdk/auth.json")],
        HarnessId::Opencode => {
            let data = root("XDG_DATA_HOME", home.join(".local/share"));
            let config = root("XDG_CONFIG_HOME", home.join(".config"));
            let cwd = std::env::current_dir()?;
            let mut files = vec![
                data.join("opencode/auth.json"),
                config.join("opencode/opencode.json"),
                config.join("opencode/opencode.jsonc"),
            ];
            for dir in cwd.ancestors() {
                for name in [
                    "opencode.json",
                    "opencode.jsonc",
                    ".opencode/opencode.json",
                    ".opencode/opencode.jsonc",
                ] {
                    files.push(dir.join(name));
                }
            }
            if let Some(path) = std::env::var_os("OPENCODE_CONFIG") {
                files.push(path.into());
            }
            files
        }
        HarnessId::Grok => {
            let root = root("GROK_HOME", home.join(".grok"));
            vec![root.join("auth.json"), root.join("config.toml")]
        }
        HarnessId::Hermes => {
            let root = root("HERMES_HOME", home.join(".hermes"));
            vec![
                root.join("auth.json"),
                root.join(".env"),
                root.join("config.yaml"),
            ]
        }
        HarnessId::Pi => {
            vec![root("PI_CODING_AGENT_DIR", home.join(".pi/agent")).join("auth.json")]
        }
        // The token is in the OS credential store; `config.json` names the
        // signed-in user and `settings.json` the default model.
        HarnessId::Copilot => {
            let root = root("COPILOT_HOME", home.join(".copilot"));
            vec![root.join("config.json"), root.join("settings.json")]
        }
        // omp's state lives in `$HOME/$PI_CONFIG_DIR` (default `.omp`):
        // logins in `agent/agent.db`, the default model in `config.yml`.
        HarnessId::OhMyPi => {
            let dir = std::env::var_os("PI_CONFIG_DIR").unwrap_or_else(|| ".omp".into());
            let agent = home.join(dir).join("agent");
            vec![agent.join("agent.db"), agent.join("config.yml")]
        }
        HarnessId::Devin => {
            let data = root("XDG_DATA_HOME", home.join(".local/share"));
            let mut files = vec![data.join("devin/credentials.toml")];
            if cfg!(target_os = "macos") {
                files.push(home.join("Library/Application Support/devin/credentials.toml"));
            }
            if cfg!(windows) {
                files.push(
                    root("APPDATA", home.join("AppData/Roaming")).join("devin/credentials.toml"),
                );
            }
            files
        }
        _ => vec![],
    };
    let binary = binary
        .canonicalize()
        .unwrap_or_else(|_| binary.to_path_buf());
    let version = crate::executable::binary_version(&binary).map(|v| v.to_string());
    let mut hash = Sha256::new();
    field(&mut hash, binary.as_os_str().as_encoded_bytes());
    field(
        &mut hash,
        version.as_deref().unwrap_or("unknown").as_bytes(),
    );
    // Unknown-version executables must still invalidate on replacement.
    if let Ok(metadata) = binary.metadata() {
        field(
            &mut hash,
            format!("{:?}:{}", metadata.modified().ok(), metadata.len()).as_bytes(),
        );
    }
    hash_files(&mut hash, files.iter().chain(extra))?;
    if id == HarnessId::ClaudeCode {
        // On a Mac its login is in the Keychain. Who it is signed in as is in
        // `.claude.json`, among much that changes all the time.
        let file = match account {
            Some(dir) => dir.join(".claude.json"),
            None => root("CLAUDE_CONFIG_DIR", home.clone()).join(".claude.json"),
        };
        field(&mut hash, claude_login(&file).as_bytes());
    }
    let prefixes: &[&str] = match id {
        HarnessId::Codex => &["CODEX_", "OPENAI_"],
        HarnessId::ClaudeCode => &["CLAUDE_", "ANTHROPIC_", "AWS_"],
        HarnessId::Opencode => &["OPENCODE_", "OPENAI_", "ANTHROPIC_", "GOOGLE_"],
        HarnessId::Grok => &["GROK_", "XAI_"],
        HarnessId::Hermes => &["HERMES_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Pi => &["PI_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Devin => &["DEVIN_"],
        HarnessId::Antigravity => &["GEMINI_", "GOOGLE_"],
        HarnessId::Cursor => &["CURSOR_"],
        HarnessId::Copilot => &["COPILOT_", "GH_", "GITHUB_TOKEN"],
        HarnessId::OhMyPi => &["PI_", "OMP_", "OPENAI_", "ANTHROPIC_", "GEMINI_", "GOOGLE_"],
        _ => &[],
    };
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| {
            prefixes
                .iter()
                .any(|prefix| key.to_string_lossy().starts_with(prefix))
        })
        .collect();
    env.sort();
    for (key, value) in env {
        field(&mut hash, key.as_encoded_bytes());
        field(&mut hash, value.as_encoded_bytes());
    }
    Ok(ModelContext {
        hash: format!("{:x}", hash.finalize()),
        binary_path: binary,
        binary_version: version,
    })
}

/// The account and organization a `.claude.json` names; empty when signed out.
fn claude_login(file: &Path) -> String {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Config {
        oauth_account: Option<Login>,
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Login {
        account_uuid: Option<String>,
        organization_uuid: Option<String>,
    }
    let config: Config = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    config.oauth_account.map_or_else(String::new, |login| {
        format!(
            "{} {}",
            login.account_uuid.unwrap_or_default(),
            login.organization_uuid.unwrap_or_default()
        )
    })
}

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}
fn hash_files<'a>(
    hash: &mut Sha256,
    files: impl Iterator<Item = &'a PathBuf>,
) -> Result<(), HarnessError> {
    for path in files {
        field(hash, path.as_os_str().as_encoded_bytes());
        match std::fs::read(path) {
            Ok(bytes) => {
                hash.update([1]);
                field(hash, &bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

impl ModelContext {
    pub(crate) fn key(&self) -> [u8; 32] {
        Sha256::digest(self.hash.as_bytes()).into()
    }
    pub(crate) fn log(&self) {
        tracing::info!(binary_path = %self.binary_path.display(), binary_version = self.binary_version.as_deref().unwrap_or("unknown"), "Model discovery binary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_login_is_told_by_its_account_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        assert_eq!(claude_login(&file), "");
        let login = |account: &str, started: u32| {
            let config = serde_json::json!({
                "numStartups": started,
                "oauthAccount": {"accountUuid": account, "organizationUuid": "team"},
            });
            std::fs::write(&file, config.to_string()).unwrap();
            claude_login(&file)
        };
        let first = login("one", 1);
        assert_eq!(login("one", 2), first);
        assert_ne!(login("two", 2), first);
    }

    #[test]
    fn content_changes_and_missing_files_invalidate_without_exposing_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        let key = || {
            let mut hash = Sha256::new();
            hash_files(&mut hash, std::iter::once(&file)).unwrap();
            format!("{:x}", hash.finalize())
        };
        let missing = key();
        std::fs::write(&file, "account-one").unwrap();
        let first = key();
        std::fs::write(&file, "account-two").unwrap();
        assert_ne!(first, key());
        assert_ne!(missing, first);
        assert!(!first.contains("account"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(key(), missing);
    }
}
