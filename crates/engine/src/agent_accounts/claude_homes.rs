//! Claude Code accounts as config homes (SI2, docs/design/agent-sign-in.md
//! §3.1). Each Claude account is its own `CLAUDE_CONFIG_DIR`, signed in by
//! the CLI itself (`claude auth login`, [`super::claude_cli`]). Halterio never
//! copies, swaps or refreshes a Claude login.
//!
//! - **The device's own login** is the default home: `~/.claude` with
//!   `~/.claude.json`, or the engine's own `$CLAUDE_CONFIG_DIR`. It is listed
//!   as it is, renewed by running the CLI's sign-in there, and never signed
//!   out from Halterio (`device_login`): that's `claude auth logout` in a
//!   terminal.
//! - **Other accounts** each live in `agent-accounts/claude-code/homes/<id>/`.
//!   The user's own configuration and transcripts are linked in from the
//!   default home ([`SHARED_ENTRIES`], Unix), so a chat behaves the same and
//!   resumes whichever account runs it.
//! - **Switching** picks the home Claude runs get as `CLAUDE_CONFIG_DIR`
//!   ([`AgentAccounts::run_home`]); a run may name another account
//!   ([`super::run_accounts`], Q11). No credential is written.
//! - **Usage** reads a home's access token (its Keychain item on macOS, else
//!   its `.credentials.json`) for Anthropic's usage endpoint only, on a
//!   forced list. An expired token isn't sent: only the CLI refreshes it, the
//!   next time it runs there. A token the endpoint rejects before its expiry
//!   asks for a new sign-in.
//! - **Upgrade.** Builds before SI2 kept saved logins as token copies (slot
//!   files). The first list after the upgrade turns every slot except the
//!   device's own login into a "Sign in again" row, and every slot file is
//!   shredded. The device's own login keeps working: it never left the CLI.
//!
//! `accounts.json` (the registry) lists the other homes in creation order,
//! with the account each was last signed in as, and which home is in use.

use super::*;

/// The row id of the device's own login.
pub(super) const DEFAULT_HOME_ID: &str = "0000000000000000";
const REGISTRY_FILE: &str = "accounts.json";
const HOMES_DIR: &str = "homes";

/// What every other home shares with the default one: the user's own
/// configuration and the transcripts `--resume` reads (`true`: a
/// directory, created in the default home when missing so both write to
/// the same place). Logins and `.claude.json` stay per home.
pub(super) const SHARED_ENTRIES: &[(&str, bool)] = &[
    ("projects", true),
    ("settings.json", false),
    ("CLAUDE.md", false),
    ("agents", true),
    ("commands", true),
    ("skills", true),
    ("plugins", true),
    ("output-styles", true),
];

/// `accounts.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HomesFile {
    /// The home Claude runs use; `None` is the device's own login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) in_use: Option<String>,
    #[serde(default)]
    pub(super) accounts: Vec<HomeRecord>,
    /// The pre-SI2 slot files were migrated.
    #[serde(default)]
    pub(super) slots_migrated: bool,
}

/// One home besides the default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HomeRecord {
    pub(super) id: String,
    pub(super) created_at: i64,
    /// The account it was last signed in as (a migrated slot: the account
    /// it held), shown while it is signed out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) account_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) profile: Option<SlotProfile>,
}

/// A Claude config home, resolved.
#[derive(Debug, Clone)]
pub(super) struct ClaudeHome {
    pub(super) id: String,
    /// `CLAUDE_CONFIG_DIR` for the CLI there; `None` leaves it unset.
    pub(super) env_dir: Option<PathBuf>,
    pub(super) config_dir: PathBuf,
    pub(super) config_file: PathBuf,
    /// The CLI's Keychain item for this home (macOS).
    pub(super) keychain_service: Option<String>,
}

impl ClaudeHome {
    pub(super) fn is_default(&self) -> bool {
        self.id == DEFAULT_HOME_ID
    }

    /// Who the CLI is signed in as here (`.claude.json`'s `oauthAccount`,
    /// which `claude auth logout` removes).
    pub(super) fn identity(&self) -> Option<(String, SlotProfile)> {
        let oauth = read_json(&self.config_file)?.get("oauthAccount")?.clone();
        claude_cli::claude_identity(&oauth)
    }

    /// The CLI's stored login here, read for the usage endpoint only. `None`
    /// with a warning: a login exists but its secret couldn't be read.
    ///
    /// Same precedence as Claude Code itself (secure storage with a
    /// plaintext fallback): the Keychain first, the `.credentials.json` file
    /// only when the Keychain holds nothing. A stale file routinely sits
    /// next to a live Keychain login.
    pub(super) async fn read_credentials(&self) -> (Option<serde_json::Value>, Option<String>) {
        let file = self.config_dir.join(".credentials.json");
        #[cfg(target_os = "macos")]
        if let Some(service) = &self.keychain_service {
            let (creds, warning) = keychain::read_credentials(service).await;
            if creds.is_some() {
                return (creds, None);
            }
            return (read_json(&file).filter(|_| warning.is_none()), warning);
        }
        (read_json(&file), None)
    }
}

/// A row of a config-home agent's list (Claude Code, Codex), with the
/// transient slot its usage probe and row rendering go through (never
/// written to disk).
pub(super) struct HomeRow {
    pub(super) slot: Slot,
    pub(super) signed_in: bool,
    pub(super) device_login: bool,
    pub(super) active: bool,
}

fn claude_root_of(config: &AgentAccountsConfig) -> PathBuf {
    config.root_dir().join(harness_slug(HarnessId::ClaudeCode))
}

fn homes_root_of(config: &AgentAccountsConfig) -> PathBuf {
    claude_root_of(config).join(HOMES_DIR)
}

fn read_registry(config: &AgentAccountsConfig) -> HomesFile {
    std::fs::read_to_string(claude_root_of(config).join(REGISTRY_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// A home id: 16 lowercase hex, as every account row id. It becomes a path.
pub(super) fn valid_home_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Startup sweep: a home no record names was left by a sign-in that never
/// finished (the process died first). It may hold a fresh login.
pub(super) fn sweep_orphan_homes(config: &AgentAccountsConfig) {
    let Ok(entries) = std::fs::read_dir(homes_root_of(config)) else {
        return;
    };
    let file = read_registry(config);
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if file.accounts.iter().any(|record| record.id == name) {
            continue;
        }
        let dir = entry.path();
        if config.claude_keychain_service.is_some() {
            delete_keychain_item(&claude_keychain_service(Some(&dir)));
        }
        shred_dir(&dir);
    }
}

/// Delete the CLI's Keychain item for a home Halterio made (macOS; nothing
/// elsewhere). Never the device's own login's item. Synchronous, so a
/// guard dropped in an aborted task cleans up too.
pub(super) fn delete_keychain_item(service: &str) {
    if service == claude_keychain_service(None) {
        return;
    }
    #[cfg(target_os = "macos")]
    if !crate::runner::is_cloud_platform() {
        let _ = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", service])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Removes a home a sign-in created when that sign-in doesn't finish (error,
/// cancel, timeout, shutdown): its directory and its Keychain item.
/// [`Self::keep`] once the home is recorded.
pub(super) struct NewHomeGuard {
    home: Option<ClaudeHome>,
}

impl NewHomeGuard {
    pub(super) fn new(home: Option<ClaudeHome>) -> Self {
        Self { home }
    }

    pub(super) fn keep(&mut self) {
        self.home = None;
    }
}

impl Drop for NewHomeGuard {
    fn drop(&mut self) {
        if let Some(home) = self.home.take() {
            remove_home_files(&home);
        }
    }
}

/// A home's login and files, gone: its Keychain item, then its directory
/// (shredded; links into the default home are removed, never followed).
fn remove_home_files(home: &ClaudeHome) {
    if home.is_default() {
        return;
    }
    if let Some(service) = &home.keychain_service {
        delete_keychain_item(service);
    }
    shred_dir(&home.config_dir);
}

/// Overwrite then delete one file (a token copy).
pub(super) fn shred_file(file: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(file)
        && meta.is_file()
    {
        let _ = std::fs::write(file, vec![0u8; meta.len() as usize]);
    }
    let _ = std::fs::remove_file(file);
}

impl AgentAccounts {
    fn claude_root(&self) -> Result<PathBuf, EngineError> {
        self.slots_dir(HarnessId::ClaudeCode)
    }

    pub(super) fn default_claude_home(&self) -> ClaudeHome {
        let config = &self.inner.config;
        ClaudeHome {
            id: DEFAULT_HOME_ID.into(),
            env_dir: config.claude_config_env.clone(),
            config_dir: config.claude_config_dir.clone(),
            config_file: config.claude_config_file.clone(),
            keychain_service: config.claude_keychain_service.clone(),
        }
    }

    /// Another home by id (not necessarily on disk yet).
    pub(super) fn extra_claude_home(&self, id: &str) -> Result<ClaudeHome, EngineError> {
        if !valid_home_id(id) || id == DEFAULT_HOME_ID {
            return Err(EngineError::Other("Unknown account.".into()));
        }
        let root = self.claude_root()?.join(HOMES_DIR);
        private_dir(&root)?;
        let dir = root.join(id);
        Ok(ClaudeHome {
            id: id.into(),
            env_dir: Some(dir.clone()),
            config_file: dir.join(".claude.json"),
            keychain_service: self
                .inner
                .config
                .claude_keychain_service
                .is_some()
                .then(|| claude_keychain_service(Some(&dir))),
            config_dir: dir,
        })
    }

    pub(super) fn read_homes(&self) -> HomesFile {
        read_registry(&self.inner.config)
    }

    /// Persist the registry: runs read the home in use from it.
    pub(super) fn write_homes(&self, file: &HomesFile) -> Result<(), EngineError> {
        let path = self.claude_root()?.join(REGISTRY_FILE);
        let json = serde_json::to_vec_pretty(file)
            .map_err(|e| EngineError::Other(format!("serialize accounts: {e}")))?;
        write_file_atomic(&path, &json, true)
    }

    /// The directory of another home, for a run's `CLAUDE_CONFIG_DIR`.
    pub(super) fn claude_home_dir(&self, id: &str) -> PathBuf {
        homes_root_of(&self.inner.config).join(id)
    }

    /// Link the default home's shared entries into `home` (Unix). An entry
    /// the home already has is left alone.
    pub(super) fn link_shared_entries(&self, home: &ClaudeHome) {
        #[cfg(unix)]
        {
            if home.is_default() {
                return;
            }
            let source = &self.inner.config.claude_config_dir;
            for (name, dir) in SHARED_ENTRIES {
                let target = source.join(name);
                let link = home.config_dir.join(name);
                if std::fs::symlink_metadata(&link).is_ok() {
                    continue;
                }
                if *dir && !target.exists() && *name == "projects" {
                    let _ = std::fs::create_dir_all(&target);
                }
                if !target.exists() {
                    continue;
                }
                if let Err(err) = std::os::unix::fs::symlink(&target, &link) {
                    tracing::warn!(entry = name, error = %err, "couldn't share Claude config");
                }
            }
        }
        #[cfg(not(unix))]
        let _ = home;
    }

    /// Turn the pre-SI2 slot files into rows (once) and shred them (every
    /// time: a crash between the two must not leave token copies behind).
    /// Caller holds [`Inner::ops`].
    pub(super) fn migrate_claude_slots(&self) -> Result<(), EngineError> {
        let slots = self.read_slots(HarnessId::ClaudeCode);
        let mut file = self.read_homes();
        if !file.slots_migrated {
            let live = self.default_claude_home().identity().map(|(key, _)| key);
            for slot in &slots {
                let known = live.as_deref() == Some(slot.account_key.as_str())
                    || file.accounts.iter().any(|record| {
                        record.id == slot.id
                            || record.account_key.as_deref() == Some(&slot.account_key)
                    });
                if known || !valid_home_id(&slot.id) {
                    continue;
                }
                file.accounts.push(HomeRecord {
                    id: slot.id.clone(),
                    created_at: slot.created_at.unwrap_or(slot.saved_at),
                    account_key: Some(slot.account_key.clone()),
                    profile: Some(slot.profile.clone()),
                });
            }
            file.accounts
                .sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
            file.slots_migrated = true;
            self.write_homes(&file)?;
        }
        if !slots.is_empty() {
            let dir = self.claude_root()?;
            for slot in &slots {
                shred_file(&dir.join(format!("{}.json", slot.id)));
            }
        }
        Ok(())
    }

    /// The Claude rows: the device's own login (when signed in), then every
    /// other home in creation order. `read_tokens` reads each signed-in
    /// home's login for the usage probe. Caller holds [`Inner::ops`].
    pub(super) async fn claude_rows(
        &self,
        read_tokens: bool,
        warnings: &mut Vec<AgentAccountWarning>,
    ) -> Result<Vec<HomeRow>, EngineError> {
        self.migrate_claude_slots()?;
        let mut file = self.read_homes();
        let mut rows = Vec::new();
        let mut homes = Vec::new();
        let default = self.default_claude_home();
        if let Some(identity) = default.identity() {
            homes.push((default, Some(identity), 0, None));
        }
        let mut changed = false;
        for record in file.accounts.iter_mut() {
            let home = self.extra_claude_home(&record.id)?;
            let identity = home.identity();
            if identity.is_some() {
                // Shared files the user made since the home was signed in.
                self.link_shared_entries(&home);
            }
            if let Some((key, profile)) = &identity
                && (record.account_key.as_deref() != Some(key.as_str())
                    || record.profile.as_ref().map(|p| &p.email) != Some(&profile.email))
            {
                record.account_key = Some(key.clone());
                record.profile = Some(profile.clone());
                changed = true;
            }
            let shown = identity
                .clone()
                .or_else(|| Some((record.account_key.clone()?, record.profile.clone()?)));
            let Some(shown) = shown else { continue };
            homes.push((
                home,
                identity.map(|_| shown.clone()),
                record.created_at,
                Some(shown),
            ));
        }
        if changed {
            self.write_homes(&file)?;
        }
        for (home, signed_in, created_at, last_known) in homes {
            let Some((account_key, profile)) = signed_in.clone().or(last_known) else {
                continue;
            };
            let mut credentials = serde_json::Value::Null;
            if read_tokens && signed_in.is_some() {
                let (read, warning) = home.read_credentials().await;
                if let Some(message) = warning {
                    warnings.push(AgentAccountWarning {
                        harness: HarnessId::ClaudeCode,
                        message,
                    });
                }
                credentials = read.unwrap_or(serde_json::Value::Null);
            }
            let active = match &file.in_use {
                None => home.is_default(),
                Some(id) => *id == home.id,
            };
            rows.push(HomeRow {
                slot: Slot {
                    id: home.id.clone(),
                    harness: HarnessId::ClaudeCode,
                    account_key,
                    profile,
                    credentials,
                    claude_config: None,
                    saved_at: created_at,
                    created_at: Some(created_at),
                    store_key: None,
                },
                signed_in: signed_in.is_some(),
                device_login: home.is_default(),
                active,
            });
        }
        Ok(rows)
    }

    /// Use `id`'s home for Claude runs from now on.
    pub(super) fn activate_claude_home(&self, id: &str) -> Result<(), EngineError> {
        let mut file = self.read_homes();
        if id == DEFAULT_HOME_ID {
            if self.default_claude_home().identity().is_none() {
                return Err(EngineError::Other(
                    "Claude Code isn't signed in on this device — sign in first.".into(),
                ));
            }
            file.in_use = None;
        } else {
            if !file.accounts.iter().any(|record| record.id == id) {
                return Err(EngineError::Other(
                    "That saved login no longer exists — refresh and try again.".into(),
                ));
            }
            if self.extra_claude_home(id)?.identity().is_none() {
                return Err(EngineError::Other(
                    "That Claude account is signed out — sign in to it again first.".into(),
                ));
            }
            file.in_use = Some(id.into());
        }
        self.write_homes(&file)
    }

    /// Remove another home: its record, its Keychain item and its files.
    /// The device's own login isn't Halterio's to sign out.
    pub(super) fn forget_claude_home(&self, id: &str) -> Result<(), EngineError> {
        if id == DEFAULT_HOME_ID {
            return Err(EngineError::Other(
                "This is Claude Code's own login on this device. Sign it out with `claude auth \
                 logout` in a terminal."
                    .into(),
            ));
        }
        let home = self.extra_claude_home(id)?;
        let mut file = self.read_homes();
        file.accounts.retain(|record| record.id != id);
        if file.in_use.as_deref() == Some(id) {
            file.in_use = None;
        }
        self.write_homes(&file)?;
        remove_home_files(&home);
        Ok(())
    }

    /// Record what a finished `claude auth login` signed `home` in as.
    /// Another home of the same account is retired (the new login replaces
    /// it); a new home of the device's own account isn't kept. With no
    /// working login in use, the new one goes into use: adding an account
    /// must mean it works. Caller holds [`Inner::ops`].
    pub(super) fn record_claude_sign_in(
        &self,
        home: &ClaudeHome,
        guard: &mut NewHomeGuard,
    ) -> Result<(), EngineError> {
        let Some((account_key, profile)) = home.identity() else {
            return Err(EngineError::Other(
                "Claude Code signed in but didn't record which account — try again.".into(),
            ));
        };
        if home.is_default() {
            guard.keep();
            return Ok(());
        }
        let mut file = self.read_homes();
        let default = self.default_claude_home();
        let default_key = default.identity().map(|(key, _)| key);
        if default_key.as_deref() == Some(account_key.as_str()) {
            // Already this device's own login: nothing to add. A record
            // being signed in again goes too, its home with it.
            file.accounts.retain(|record| record.id != home.id);
            if file.in_use.as_deref() == Some(home.id.as_str()) {
                file.in_use = None;
            }
            self.write_homes(&file)?;
            remove_home_files(home);
            guard.keep();
            return Ok(());
        }
        let retired: Vec<String> = file
            .accounts
            .iter()
            .filter(|record| {
                record.id != home.id && record.account_key.as_deref() == Some(&account_key)
            })
            .map(|record| record.id.clone())
            .collect();
        file.accounts.retain(|record| !retired.contains(&record.id));
        match file.accounts.iter_mut().find(|record| record.id == home.id) {
            Some(record) => {
                record.account_key = Some(account_key);
                record.profile = Some(profile);
            }
            None => {
                let floor = file
                    .accounts
                    .iter()
                    .map(|record| record.created_at + 1)
                    .max()
                    .unwrap_or(0);
                file.accounts.push(HomeRecord {
                    id: home.id.clone(),
                    created_at: now_ms().max(floor),
                    account_key: Some(account_key),
                    profile: Some(profile),
                });
            }
        }
        let in_use_works = match file.in_use.as_deref() {
            None => default_key.is_some(),
            Some(id) if retired.iter().any(|r| r == id) => false,
            Some(id) => self
                .extra_claude_home(id)
                .is_ok_and(|home| home.identity().is_some()),
        };
        if !in_use_works {
            file.in_use = Some(home.id.clone());
        }
        self.write_homes(&file)?;
        guard.keep();
        for id in retired {
            if let Ok(old) = self.extra_claude_home(&id) {
                remove_home_files(&old);
            }
        }
        Ok(())
    }
}
