//! Codex accounts as `CODEX_HOME`s (Q11, docs/design/agent-sign-in.md §3.2):
//! the same shape as Claude Code's config homes ([`super::claude_homes`]),
//! so two Codex accounts can run at the same time.
//!
//! - **The device's own login** is the default home (`$CODEX_HOME`, else
//!   `~/.codex`). Runs on it get no `CODEX_HOME`, so a terminal's `codex`
//!   and Halterio share it. Remove signs it out (deletes its `auth.json`),
//!   as before.
//! - **Other accounts** each live in `agent-accounts/codex/homes/<id>/`.
//!   `codex login` signs in into a throwaway home; once it finishes, that
//!   home is moved (renamed, never copied) to the account's own. The user's
//!   own configuration and session files are linked in from the default home
//!   ([`SHARED_ENTRIES`], Unix), so a chat behaves the same and resumes
//!   whichever account runs it.
//! - **A sign-in of the device's own account**, or the first one on a
//!   device with no login, moves the fresh `auth.json` into the default home
//!   instead: the CLI's own login, renewed by the CLI.
//! - **Switching** records which home runs use (`accounts.json`); nothing
//!   is written to any login. Runs may also name an account of their own
//!   ([`super::run_accounts`]).
//! - **Usage** reads a home's `auth.json` for ChatGPT's usage endpoint only,
//!   on a forced list (rule 3). Halterio never refreshes a Codex token: the
//!   CLI does, in its own home.
//! - **Upgrade.** Earlier builds kept every Codex login they saw as a slot
//!   file (a token copy) and swapped it into `~/.codex`. The first list
//!   after the upgrade turns every slot but the device's own login into a
//!   "Sign in again" row, and shreds every slot file.

use super::claude_homes::{DEFAULT_HOME_ID, HomeRecord, HomeRow, HomesFile, valid_home_id};
use super::*;

const REGISTRY_FILE: &str = "accounts.json";
const HOMES_DIR: &str = "homes";

/// What every other home shares with the default one (`true`: a
/// directory, created in the default home when missing so both write to the
/// same place). Logins (`auth.json`) and Codex's own state database stay per
/// home.
pub(super) const SHARED_ENTRIES: &[(&str, bool)] = &[
    ("sessions", true),
    ("archived_sessions", true),
    ("config.toml", false),
    ("AGENTS.md", false),
    ("prompts", true),
    ("skills", true),
    ("rules", true),
];

fn codex_root_of(config: &AgentAccountsConfig) -> PathBuf {
    config.root_dir().join(harness_slug(HarnessId::Codex))
}

fn homes_root_of(config: &AgentAccountsConfig) -> PathBuf {
    codex_root_of(config).join(HOMES_DIR)
}

pub(super) fn read_registry(config: &AgentAccountsConfig) -> HomesFile {
    std::fs::read_to_string(codex_root_of(config).join(REGISTRY_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// The run home of `id` (`None`: the default home, no `CODEX_HOME`).
pub(super) fn home_dir_of(config: &AgentAccountsConfig, id: &str) -> Option<PathBuf> {
    (id != DEFAULT_HOME_ID && valid_home_id(id)).then(|| homes_root_of(config).join(id))
}

/// Who `dir/auth.json` is signed in as.
fn identity_in(dir: &Path) -> Option<Detected> {
    read_json(&dir.join("auth.json")).and_then(parse_codex_auth)
}

/// Startup sweep: a home no record names was left by a move that never got
/// recorded (the process died first).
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
        shred_dir(&entry.path());
    }
}

impl AgentAccounts {
    fn codex_root(&self) -> Result<PathBuf, EngineError> {
        self.slots_dir(HarnessId::Codex)
    }

    pub(super) fn read_codex_homes(&self) -> HomesFile {
        read_registry(&self.inner.config)
    }

    pub(super) fn write_codex_homes(&self, file: &HomesFile) -> Result<(), EngineError> {
        let path = self.codex_root()?.join(REGISTRY_FILE);
        let json = serde_json::to_vec_pretty(file)
            .map_err(|e| EngineError::Other(format!("serialize accounts: {e}")))?;
        write_file_atomic(&path, &json, true)
    }

    /// The directory of the home `id` (the default one included).
    fn codex_home(&self, id: &str) -> Result<PathBuf, EngineError> {
        if id == DEFAULT_HOME_ID {
            return Ok(self.inner.config.codex_home.clone());
        }
        if !valid_home_id(id) {
            return Err(EngineError::Other("Unknown account.".into()));
        }
        let root = self.codex_root()?.join(HOMES_DIR);
        private_dir(&root)?;
        Ok(root.join(id))
    }

    /// Link the default home's shared entries into `dir` (Unix). An entry
    /// the home already has is left alone.
    fn link_codex_shared(&self, dir: &Path) {
        #[cfg(unix)]
        {
            let source = &self.inner.config.codex_home;
            for (name, is_dir) in SHARED_ENTRIES {
                let target = source.join(name);
                let link = dir.join(name);
                if std::fs::symlink_metadata(&link).is_ok() {
                    continue;
                }
                if *is_dir && !target.exists() && *name == "sessions" {
                    let _ = std::fs::create_dir_all(&target);
                }
                if !target.exists() {
                    continue;
                }
                if let Err(err) = std::os::unix::fs::symlink(&target, &link) {
                    tracing::warn!(entry = name, error = %err, "couldn't share Codex config");
                }
            }
        }
        #[cfg(not(unix))]
        let _ = dir;
    }

    /// Turn the pre-Q11 slot files into rows (once) and shred them (every
    /// time: a crash between the two must not leave token copies behind).
    /// Caller holds [`Inner::ops`].
    fn migrate_codex_slots(&self) -> Result<(), EngineError> {
        let slots = self.read_slots(HarnessId::Codex);
        let mut file = self.read_codex_homes();
        if !file.slots_migrated {
            let live = identity_in(&self.inner.config.codex_home).map(|d| d.account_key);
            for slot in &slots {
                // Older builds keyed Team seats by workspace only.
                let key = parse_codex_auth(slot.credentials.clone())
                    .map(|d| d.account_key)
                    .unwrap_or_else(|| slot.account_key.clone());
                let id = slot_id_for(HarnessId::Codex, &key);
                let known = live.as_deref() == Some(key.as_str())
                    || file.accounts.iter().any(|record| {
                        record.id == id || record.account_key.as_deref() == Some(key.as_str())
                    });
                if known {
                    continue;
                }
                file.accounts.push(HomeRecord {
                    id,
                    created_at: slot.created_at.unwrap_or(slot.saved_at),
                    account_key: Some(key),
                    profile: Some(slot.profile.clone()),
                });
            }
            file.accounts
                .sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
            file.slots_migrated = true;
            self.write_codex_homes(&file)?;
        }
        if !slots.is_empty() {
            let dir = self.codex_root()?;
            for slot in &slots {
                super::claude_homes::shred_file(&dir.join(format!("{}.json", slot.id)));
            }
        }
        Ok(())
    }

    /// The Codex rows: the device's own login (when signed in), then every
    /// other home in creation order. `read_tokens` keeps each signed-in
    /// home's `auth.json` on its row for the usage probe. Caller holds
    /// [`Inner::ops`].
    pub(super) fn codex_rows(&self, read_tokens: bool) -> Result<Vec<HomeRow>, EngineError> {
        self.migrate_codex_slots()?;
        let mut file = self.read_codex_homes();
        let mut found: Vec<(String, Option<Detected>, i64, Option<(String, SlotProfile)>)> =
            Vec::new();
        if let Some(own) = identity_in(&self.inner.config.codex_home) {
            found.push((DEFAULT_HOME_ID.into(), Some(own), 0, None));
        }
        let mut changed = false;
        for record in file.accounts.iter_mut() {
            let dir = self.codex_home(&record.id)?;
            let identity = identity_in(&dir);
            if identity.is_some() {
                self.link_codex_shared(&dir);
            }
            if let Some(d) = &identity
                && (record.account_key.as_deref() != Some(d.account_key.as_str())
                    || record.profile.as_ref().map(|p| &p.email) != Some(&d.profile.email))
            {
                record.account_key = Some(d.account_key.clone());
                record.profile = Some(d.profile.clone());
                changed = true;
            }
            let last_known = record.account_key.clone().zip(record.profile.clone());
            if identity.is_none() && last_known.is_none() {
                continue;
            }
            found.push((record.id.clone(), identity, record.created_at, last_known));
        }
        if changed {
            self.write_codex_homes(&file)?;
        }
        let mut rows = Vec::new();
        for (id, identity, created_at, last_known) in found {
            let signed_in = identity.is_some();
            let (account_key, profile, credentials) = match identity {
                Some(d) => (
                    d.account_key,
                    d.profile,
                    d.credentials
                        .filter(|_| read_tokens)
                        .unwrap_or(serde_json::Value::Null),
                ),
                None => {
                    let (key, profile) = last_known.expect("listed with a known account");
                    (key, profile, serde_json::Value::Null)
                }
            };
            let active = match &file.in_use {
                None => id == DEFAULT_HOME_ID,
                Some(in_use) => *in_use == id,
            };
            rows.push(HomeRow {
                slot: Slot {
                    id,
                    harness: HarnessId::Codex,
                    account_key,
                    profile,
                    credentials,
                    claude_config: None,
                    saved_at: created_at,
                    created_at: Some(created_at),
                    store_key: None,
                },
                signed_in,
                // Codex's own login is removable: Remove signs it out.
                device_login: false,
                active,
            });
        }
        Ok(rows)
    }

    /// Use `id`'s home for Codex runs from now on.
    pub(super) fn activate_codex_home(&self, id: &str) -> Result<(), EngineError> {
        let mut file = self.read_codex_homes();
        if id == DEFAULT_HOME_ID {
            if identity_in(&self.inner.config.codex_home).is_none() {
                return Err(EngineError::Other(
                    "Codex isn't signed in on this device — sign in first.".into(),
                ));
            }
            file.in_use = None;
        } else {
            if !file.accounts.iter().any(|record| record.id == id) {
                return Err(EngineError::Other(
                    "That saved login no longer exists — refresh and try again.".into(),
                ));
            }
            if identity_in(&self.codex_home(id)?).is_none() {
                return Err(EngineError::Other(
                    "That Codex account is signed out — sign in to it again first.".into(),
                ));
            }
            file.in_use = Some(id.into());
        }
        self.write_codex_homes(&file)
    }

    /// Remove a Codex account: the device's own login is signed out (its
    /// `auth.json` deleted, as `codex logout` does); another home goes with
    /// its record.
    pub(super) fn forget_codex_home(&self, id: &str) -> Result<(), EngineError> {
        let mut file = self.read_codex_homes();
        if id == DEFAULT_HOME_ID {
            remove_if_exists(&self.inner.config.codex_auth_file())?;
            return Ok(());
        }
        let dir = self.codex_home(id)?;
        file.accounts.retain(|record| record.id != id);
        if file.in_use.as_deref() == Some(id) {
            file.in_use = None;
        }
        self.write_codex_homes(&file)?;
        shred_dir(&dir);
        Ok(())
    }

    /// Keep what a finished `codex login` wrote into `login_home` (see the
    /// module docs). Caller holds [`Inner::ops`].
    pub(super) fn record_codex_sign_in(
        &self,
        login_home: &Path,
        detected: &Detected,
    ) -> Result<(), EngineError> {
        let default_dir = self.inner.config.codex_home.clone();
        let own = identity_in(&default_dir).map(|d| d.account_key);
        let mut file = self.read_codex_homes();
        if own.is_none() || own.as_deref() == Some(detected.account_key.as_str()) {
            // The device's own login (or its first one): the CLI's own home.
            std::fs::create_dir_all(&default_dir)?;
            move_file(
                &login_home.join("auth.json"),
                &default_dir.join("auth.json"),
            )?;
            // A home of the same account signed in earlier goes.
            let retired: Vec<String> = file
                .accounts
                .iter()
                .filter(|record| record.account_key.as_deref() == Some(&detected.account_key))
                .map(|record| record.id.clone())
                .collect();
            if !retired.is_empty() {
                file.accounts.retain(|record| !retired.contains(&record.id));
                if file.in_use.as_ref().is_some_and(|id| retired.contains(id)) {
                    file.in_use = None;
                }
                self.write_codex_homes(&file)?;
                for id in retired {
                    shred_dir(&self.codex_home(&id)?);
                }
            }
            return Ok(());
        }
        let id = file
            .accounts
            .iter()
            .find(|record| record.account_key.as_deref() == Some(&detected.account_key))
            .map(|record| record.id.clone())
            .unwrap_or_else(|| slot_id_for(HarnessId::Codex, &detected.account_key));
        let dir = self.codex_home(&id)?;
        // The old home of a row signed in again holds at most a dead login
        // and links.
        shred_dir(&dir);
        std::fs::rename(login_home, &dir)?;
        self.link_codex_shared(&dir);
        match file.accounts.iter_mut().find(|record| record.id == id) {
            Some(record) => {
                record.account_key = Some(detected.account_key.clone());
                record.profile = Some(detected.profile.clone());
            }
            None => {
                let floor = file
                    .accounts
                    .iter()
                    .map(|record| record.created_at + 1)
                    .max()
                    .unwrap_or(0);
                file.accounts.push(HomeRecord {
                    id: id.clone(),
                    created_at: now_ms().max(floor),
                    account_key: Some(detected.account_key.clone()),
                    profile: Some(detected.profile.clone()),
                });
            }
        }
        self.write_codex_homes(&file)
    }
}

/// Move `from` over `to` (rename; across filesystems a private write, then
/// the source shredded).
fn move_file(from: &Path, to: &Path) -> Result<(), EngineError> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let bytes = std::fs::read(from)?;
    write_file_atomic(to, &bytes, true)?;
    super::claude_homes::shred_file(from);
    Ok(())
}
