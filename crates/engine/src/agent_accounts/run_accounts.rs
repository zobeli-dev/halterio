//! Which account a run uses (Q11, docs/design/quality-of-life.md "Q11").
//! Claude Code and Codex keep each account in a config home of its own
//! ([`super::claude_homes`], [`super::codex_homes`]), so two runs on two
//! accounts of one agent can go at the same time. A run's account is, in
//! order:
//!
//! 1. the one its session picked in the model picker (`ChatConfig::account`,
//!    or the run request's own `account`),
//! 2. the one its project is pinned to on this device (`projects.json`),
//! 3. the one in use (Settings → Accounts' switch).
//!
//! A pick that names an account this device no longer has falls through to
//! the next. There is no switching between subscription accounts on a
//! limit: a run stays on the account it resolved to
//! (docs/design/agent-sign-in.md §2, rule 6).

use std::collections::BTreeMap;

use halterio_proto::{ProjectAccount, runs_accounts_side_by_side};

use super::claude_homes::{DEFAULT_HOME_ID, HomesFile, valid_home_id};
use super::*;

const PROJECTS_FILE: &str = "projects.json";

/// `projects.json`: project key → agent → account id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectsFile {
    #[serde(default)]
    pins: BTreeMap<String, HashMap<HarnessId, String>>,
}

/// The config variable each side-by-side agent reads its home from.
pub(super) fn home_var(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::ClaudeCode => Some("CLAUDE_CONFIG_DIR"),
        HarnessId::Codex => Some("CODEX_HOME"),
        _ => None,
    }
}

impl AgentAccounts {
    fn homes_file(&self, harness: HarnessId) -> Option<HomesFile> {
        match harness {
            HarnessId::ClaudeCode => Some(self.read_homes()),
            HarnessId::Codex => Some(self.read_codex_homes()),
            _ => None,
        }
    }

    fn projects_file(&self) -> ProjectsFile {
        std::fs::read_to_string(self.inner.config.root_dir().join(PROJECTS_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn write_projects_file(&self, file: &ProjectsFile) -> Result<(), EngineError> {
        let path = self.inner.config.private_root()?.join(PROJECTS_FILE);
        let json = serde_json::to_vec_pretty(file)
            .map_err(|e| EngineError::Other(format!("serialize project accounts: {e}")))?;
        write_file_atomic(&path, &json, false)
    }

    /// The account `harness`'s run uses: `explicit` (the session's pick),
    /// else `project`'s pin, else the one in use — each only when this
    /// device has that account. `None` for agents with one login per device.
    pub fn run_account(
        &self,
        harness: HarnessId,
        explicit: Option<&str>,
        project: Option<&str>,
    ) -> Option<String> {
        if !runs_accounts_side_by_side(harness) {
            return None;
        }
        let homes = self.homes_file(harness)?;
        let known =
            |id: &str| id == DEFAULT_HOME_ID || homes.accounts.iter().any(|record| record.id == id);
        if let Some(id) = explicit.filter(|id| known(id)) {
            return Some(id.to_string());
        }
        if let Some(project) = project
            && let Some(id) = self
                .projects_file()
                .pins
                .get(project)
                .and_then(|pins| pins.get(&harness))
                .filter(|id| known(id))
        {
            return Some(id.clone());
        }
        Some(
            homes
                .in_use
                .filter(|id| known(id))
                .unwrap_or_else(|| DEFAULT_HOME_ID.to_string()),
        )
    }

    /// The config variable and home a run on `account` gets (`None`
    /// account: the one in use). `None` leaves the CLI's own default home:
    /// the device's own login, or an agent without homes.
    pub fn run_home(
        &self,
        harness: HarnessId,
        account: Option<&str>,
    ) -> Option<(&'static str, PathBuf)> {
        let var = home_var(harness)?;
        let account = match account {
            Some(id) => id.to_string(),
            None => self.run_account(harness, None, None)?,
        };
        let dir = match harness {
            HarnessId::ClaudeCode => (account != DEFAULT_HOME_ID && valid_home_id(&account))
                .then(|| self.claude_home_dir(&account))?,
            HarnessId::Codex => codex_homes::home_dir_of(&self.inner.config, &account)?,
            _ => return None,
        };
        Some((var, dir))
    }

    /// The config dir `harness`'s runs use for the account in use; `None`
    /// keeps the CLI's own default.
    pub fn run_config_dir(&self, harness: HarnessId) -> Option<PathBuf> {
        self.run_home(harness, None).map(|(_, dir)| dir)
    }

    /// The pins of accounts this device still has, for the list.
    pub(super) fn project_accounts(&self) -> Vec<ProjectAccount> {
        let homes: Vec<(HarnessId, HomesFile)> = [HarnessId::ClaudeCode, HarnessId::Codex]
            .into_iter()
            .filter_map(|harness| Some((harness, self.homes_file(harness)?)))
            .collect();
        let known = |harness: HarnessId, id: &str| {
            homes.iter().any(|(h, file)| {
                *h == harness && (id == DEFAULT_HOME_ID || file.accounts.iter().any(|r| r.id == id))
            })
        };
        self.projects_file()
            .pins
            .into_iter()
            .flat_map(|(project, pins)| {
                pins.into_iter()
                    .map(move |(harness, account_id)| ProjectAccount {
                        project: project.clone(),
                        harness,
                        account_id,
                    })
            })
            .filter(|pin| known(pin.harness, &pin.account_id))
            .collect()
    }

    /// Pin `project` to `account_id` of `harness` on this device (`None`
    /// unpins: its sessions follow the account in use).
    pub async fn set_project_account(
        &self,
        project: &str,
        harness: HarnessId,
        account_id: Option<&str>,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if project.is_empty() || project.len() > 512 {
            return Err(EngineError::Other("Unknown project.".into()));
        }
        if !runs_accounts_side_by_side(harness) {
            return Err(EngineError::Other(format!(
                "{} runs one account per device, so a project can't pick one.",
                stores::cli_name(harness)
            )));
        }
        let _ops = self.inner.ops.lock().await;
        let mut file = self.projects_file();
        match account_id.filter(|id| !id.is_empty()) {
            Some(id) => {
                let homes = self.homes_file(harness).unwrap_or_default();
                if id != DEFAULT_HOME_ID && !homes.accounts.iter().any(|r| r.id == id) {
                    return Err(EngineError::Other(
                        "That account no longer exists — refresh and try again.".into(),
                    ));
                }
                file.pins
                    .entry(project.to_string())
                    .or_default()
                    .insert(harness, id.to_string());
            }
            None => {
                if let Some(pins) = file.pins.get_mut(project) {
                    pins.remove(&harness);
                    if pins.is_empty() {
                        file.pins.remove(project);
                    }
                }
            }
        }
        self.write_projects_file(&file)?;
        self.list_locked(false).await
    }

    /// Drop every pin to a removed account. Caller holds [`Inner::ops`].
    pub(super) fn unpin_account(&self, harness: HarnessId, account_id: &str) {
        let mut file = self.projects_file();
        let before = file.pins.values().map(HashMap::len).sum::<usize>();
        for pins in file.pins.values_mut() {
            if pins.get(&harness).is_some_and(|id| id == account_id) {
                pins.remove(&harness);
            }
        }
        file.pins.retain(|_, pins| !pins.is_empty());
        if file.pins.values().map(HashMap::len).sum::<usize>() != before
            && let Err(err) = self.write_projects_file(&file)
        {
            tracing::warn!(error = %err, "couldn't unpin a removed account");
        }
    }
}

impl crate::registry::AccountHomes for AgentAccounts {
    fn resolve(
        &self,
        harness: HarnessId,
        explicit: Option<&str>,
        project: Option<&str>,
    ) -> Option<String> {
        self.run_account(harness, explicit, project)
    }

    fn home(&self, harness: HarnessId, account: Option<&str>) -> Option<(&'static str, PathBuf)> {
        self.run_home(harness, account)
    }
}
