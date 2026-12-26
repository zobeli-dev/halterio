//! "Cloud" chats run on the person's Cloud computer (HC11,
//! docs/design/cloud-computer.md §2, "Agents on a Cloud computer").
//!
//! A Cloud computer is a paired Direct Link host with its own agent sign-ins.
//! `createChat {cloud: true}` (the composer's Cloud row, an agent's
//! `create_chat {cloud: true}`) never makes a machine per chat:
//!
//! - **The first one.** The person's own first Cloud chat, with no Cloud
//!   computer on the account, sets one up
//!   ([`EngineRpc::first_cloud_computer`]), when the send says they agreed to
//!   it (`firstComputer`, [`cloud_chats::FirstComputer`]): their provider
//!   bills them for it. Without that it is refused with
//!   [`cloud_chats::FIRST_COMPUTER_NEEDED`]. An agent's never makes one.
//! - **Which computer.** The one named by `cloudComputerId` (the
//!   `CloudComputers` id) or `deviceId` (id or name), else the least busy
//!   ([`halterio_proto::cloud_chats::pick_computer`]). A computer that isn't
//!   up yet is still a target: an asleep one is started through the edge and
//!   dialed ([`EngineRpc::wake_cloud_host`]); one still being set up, or not
//!   yet paired with this engine, is waited for and paired
//!   ([`EngineRpc::bring_up_computer`]). Only a failed or departing computer
//!   refuses ([`cloud_chats::bring_up`]), or the person's cloud provider
//!   account: none connected
//!   ([`halterio_proto::CLOUD_PROVIDER_NEEDED`], before any wait), or the
//!   provider saying no.
//! - **Agents.** The computer's own: refused, saying what to do, when the
//!   chat's agent has neither a sign-in on the machine nor an API key saved
//!   for Cloud.
//! - **Repository.** Cloned on the computer once (`CloneRepo`, into its
//!   `~/.halterio/repos/<name>`; GitHub access comes from the vault through the
//!   computer's own identity, for the repositories this engine allowed it:
//!   [`EngineRpc::allow_cloud_repo`]), fetched before every chat, and added there as a
//!   project. The repository is the project's (`spaceId`), or a GitHub
//!   repository the person has no project for (`githubRepo`, checked against
//!   what the Halterio GitHub App reaches first). The chat runs in a fresh
//!   worktree of it
//!   ([`halterio_proto::cloud_chats::CloudChatPlacement`]), so parallel chats
//!   don't share files.
//!
//! Chats on the old per-chat Cloud machines keep working as before; only new
//! chats come here.

use super::*;
use halterio_proto::cloud_chats::{
    self, CloudChatPlacement, CloudComputerTarget, ComputerCandidate,
};
use halterio_proto::{CloudProviderState, HarnessId};

pub(super) fn handles(method: &str) -> bool {
    method == methods::RESOLVE_CLOUD_COMPUTER
}

/// How long a just-made project may take to show in the computer's rows.
const SPACE_SETTLE: Duration = Duration::from_secs(10);
/// `ListHarnesses` / `ListAgentAccounts` on the computer.
const CATALOG_DEADLINE: Duration = Duration::from_secs(30);
/// Everything a Cloud `createChat` may take here: bringing the computer up,
/// pairing, its link, the clone. Comfortably under what the apps wait (15
/// minutes), so the chat is never made after the caller gave up on it.
const PLACE_DEADLINE: Duration = Duration::from_secs(13 * 60);
/// Of that, how long a computer that is being set up or started may take to
/// run. A new one installs Halterio first (minutes).
const BRING_UP_DEADLINE: Duration = Duration::from_secs(12 * 60);
/// How often its state is read while waiting.
const BRING_UP_POLL: Duration = Duration::from_secs(3);
/// Reads of the list that may fail in a row (the edge or the network for a
/// moment) before the wait gives up.
const READ_FAILURES: u32 = 5;
/// A just-paired computer's link coming up.
const LINK_DEADLINE: Duration = Duration::from_secs(90);

/// One bring-up per Cloud computer at a time, so two chats sent to the same
/// computer that isn't up share its start and its pairing.
static BRING_UPS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(Default::default);

fn bring_up_lock(key: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    BRING_UPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(key.to_string())
        .or_default()
        .clone()
}

fn too_long(name: &str) -> RpcError {
    RpcError::Failed(format!(
        "Couldn\u{2019}t start the chat: {name} took too long to get ready. Try again in a minute, or check it in Settings \u{2192} Cloud."
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveParams {
    #[serde(default)]
    device_id: Option<String>,
    /// A `CloudComputers` id (`cc-…`): also one not paired here yet.
    #[serde(default)]
    cloud_computer_id: Option<String>,
    #[serde(default)]
    harness: Option<HarnessId>,
    #[serde(default = "yes")]
    wake: bool,
    /// The project the chat is for: computers with its repository first.
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    agent_origin: Option<serde_json::Value>,
}

fn yes() -> bool {
    true
}

/// `createChat {cloud: true}`'s fields this module reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateParams {
    chat_id: String,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
    /// A `CloudComputers` id (`cc-…`): also one not up or not paired yet.
    #[serde(default)]
    cloud_computer_id: Option<String>,
    /// `owner/name`: a GitHub repository with no project, cloned on the
    /// computer. `spaceId` wins when both are given.
    #[serde(default)]
    github_repo: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    config: Option<ChatConfig>,
    /// The person agreed to their first Cloud computer
    /// ([`cloud_chats::FIRST_COMPUTER_PARAM`]).
    #[serde(default)]
    first_computer: Option<cloud_chats::FirstComputer>,
    #[serde(default)]
    agent_origin: Option<serde_json::Value>,
}

impl EngineRpc {
    /// `CloudComputers`, noting which paired hosts are Cloud computers
    /// ([`crate::remote_peers::RemotePeers::set_cloud_computers`]) for the
    /// paired devices that may reach them.
    pub(super) async fn cloud_computers(&self) -> Result<RpcReply, RpcError> {
        let list = self
            .cloud()
            .computers()
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if list.available
            && let Some(peers) = &self.peers
        {
            peers.set_cloud_computers(&list);
        }
        RpcReply::value(&list)
    }

    /// `ResolveCloudComputer`.
    pub(super) async fn resolve_cloud_computer(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let p: ResolveParams = parse_params(params)?;
        let target = self
            .cloud_computer_target(
                p.device_id.as_deref(),
                p.cloud_computer_id.as_deref(),
                p.repo.as_deref(),
                p.wake,
                p.agent_origin.is_some(),
                tokio::time::Instant::now() + PLACE_DEADLINE,
            )
            .await?;
        if let Some(harness) = p.harness
            && (p.wake || !target.ready_harnesses.is_empty())
            && let Some(refusal) = if p.agent_origin.is_some() {
                cloud_chats::harness_refusal_for_agent(
                    harness,
                    &target.ready_harnesses,
                    &target.name,
                )
            } else {
                cloud_chats::harness_refusal(harness, &target.ready_harnesses, &target.name)
            }
        {
            return Err(RpcError::Failed(refusal));
        }
        RpcReply::value(&target)
    }

    /// `createChat {cloud: true}` from this computer: placed on a Cloud
    /// computer (module docs). `None`: not one for this path (a retry of a
    /// chat already on an old Cloud machine), handled as before.
    pub(super) async fn create_chat_on_cloud_computer(
        &self,
        params: &serde_json::Value,
    ) -> Option<Result<RpcReply, RpcError>> {
        let p: CreateParams = match parse_params(params.clone()) {
            Ok(p) => p,
            Err(error) => return Some(Err(error)),
        };
        if self
            .workspace
            .chat(&p.chat_id)
            .ok()
            .flatten()
            .is_some_and(|chat| {
                chat.device_id
                    .starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
            })
        {
            return None;
        }
        Some(Box::pin(self.place_cloud_chat(params, p)).await)
    }

    async fn place_cloud_chat(
        &self,
        params: &serde_json::Value,
        p: CreateParams,
    ) -> Result<RpcReply, RpcError> {
        let deadline = tokio::time::Instant::now() + PLACE_DEADLINE;
        let space = match p.space_id.as_deref() {
            Some(id) => Some(
                self.any_space(id)
                    .ok_or_else(|| RpcError::Failed("That project no longer exists.".into()))?,
            ),
            None => None,
        };
        let repo = match &space {
            Some(space) => space.github_repo.clone(),
            None => match p
                .github_repo
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
            {
                Some(repo) => {
                    if cloud_chats::github_clone_url(repo).is_none() {
                        return Err(RpcError::Failed(format!(
                            "Couldn\u{2019}t open {repo:?}: that isn\u{2019}t a GitHub repository name (owner/name)."
                        )));
                    }
                    // Before any computer is started for it.
                    self.github_reach_check(repo).await?;
                    Some(repo.to_string())
                }
                None => None,
            },
        };
        // The person's first Cloud chat sets up their first Cloud computer,
        // and asks for the Claude plan before waiting for it.
        let created = p.agent_origin.is_none()
            && self
                .first_cloud_computer(
                    p.config.as_ref().map(|c| c.harness),
                    p.first_computer.as_ref(),
                )
                .await?;
        // A computer the composer still named had gone (deleted elsewhere):
        // the one just set up is the chat's.
        let (named_device, named_computer_id) = if created {
            (None, None)
        } else {
            (p.device_id.clone(), p.cloud_computer_id.clone())
        };
        // A project already on one of the computers runs there.
        let named = named_device.or_else(|| {
            space
                .as_ref()
                .filter(|s| {
                    self.peers
                        .as_ref()
                        .is_some_and(|peers| peers.is_host(&s.device_id))
                })
                .map(|s| s.device_id.clone())
        });
        let target = self
            .cloud_computer_target(
                named.as_deref(),
                named_computer_id.as_deref(),
                repo.as_deref(),
                true,
                p.agent_origin.is_some(),
                deadline,
            )
            .await?;
        if let Some(harness) = p.config.as_ref().map(|c| c.harness)
            && let Some(refusal) =
                cloud_chats::harness_refusal(harness, &target.ready_harnesses, &target.name)
        {
            return Err(RpcError::Failed(refusal));
        }
        let device = target.device_id.clone();
        let mut forward = params.clone();
        let Some(map) = forward.as_object_mut() else {
            return Err(RpcError::BadParams(
                "createChat params must be an object".into(),
            ));
        };
        map.remove("cloud");
        map.remove("cloudComputerId");
        map.remove(cloud_chats::FIRST_COMPUTER_PARAM);
        map.remove("githubRepo");
        map.insert("deviceId".into(), serde_json::json!(device));
        let (space_id, path) = match (&space, &repo) {
            (Some(space), _) if space.device_id == device => (space.id.clone(), space.path.clone()),
            (_, Some(repo)) => tokio::time::timeout_at(
                deadline,
                self.computer_checkout(&device, &target.name, repo),
            )
            .await
            .map_err(|_| too_long(&target.name))??,
            (Some(space), None) => {
                return Err(RpcError::Failed(cloud_chats::no_repository(
                    &space.display_name(),
                    &target.name,
                )));
            }
            (None, None) => {
                // No project: the computer's own scratch folder, as on any device.
                map.remove("spaceId");
                // Never after the caller has given up on the chat.
                if tokio::time::Instant::now() >= deadline {
                    return Err(too_long(&target.name));
                }
                self.call_computer(&device, methods::MUTATE, forward)
                    .await?;
                self.note_placed(&p.chat_id, &device);
                return RpcReply::value(&serde_json::json!({ "ok": true, "deviceId": device }));
            }
        };
        map.insert("spaceId".into(), serde_json::json!(space_id));
        map.insert("cwd".into(), serde_json::json!(path));
        // Never after the caller has given up on the chat.
        if tokio::time::Instant::now() >= deadline {
            return Err(too_long(&target.name));
        }
        self.call_computer(&device, methods::MUTATE, forward)
            .await?;
        self.note_placed(&p.chat_id, &device);
        let placement = CloudChatPlacement {
            device_id: device,
            cwd: path.clone(),
            space_id: space_id.clone(),
            worktree: halterio_proto::WorktreeSpec {
                repo_path: path,
                base: cloud_chats::worktree_base(p.branch.as_deref()),
                space_id: Some(space_id),
            },
        };
        let mut reply =
            serde_json::to_value(&placement).map_err(|e| RpcError::Failed(e.to_string()))?;
        reply["ok"] = serde_json::json!(true);
        Ok(RpcReply::Value(reply))
    }

    /// The person's own Cloud chat (not an agent's, not a paired device's):
    /// with no Cloud computer on the account, sets up the first one at the
    /// provider they `agreed` to, at its default size, which the chat then
    /// waits for like any computer being set up
    /// (docs/design/cloud-computer.md §2, "The first Cloud chat"). Refused at
    /// once with no provider connected, and without their agreement: what the
    /// app knew of the account may be out of date, and the machine is billed.
    ///
    /// Then Claude Code, with no Claude plan or Anthropic key saved for
    /// Cloud while every computer is still being set up (nobody can have
    /// signed in on one), is refused with
    /// [`cloud_chats::CLAUDE_PLAN_NEEDED`] before the wait: the app connects
    /// the plan while the computer is set up, then sends again. Not when
    /// one of them starts with the person's sign-ins at the provider. `true`: this
    /// send set the computer up.
    async fn first_cloud_computer(
        &self,
        harness: Option<HarnessId>,
        agreed: Option<&cloud_chats::FirstComputer>,
    ) -> Result<bool, RpcError> {
        let Some(peers) = &self.peers else {
            return Ok(false);
        };
        if !peers.may_pair() || !peers.reaches_cloud() {
            return Ok(false);
        }
        let lock = bring_up_lock(&format!(
            "{}:{}",
            self.doc_host.device_id(),
            cloud_chats::FIRST_COMPUTER_LOCK
        ));
        let (computers, created) = {
            // Two sends at once make one computer.
            let _one_at_a_time = lock.lock().await;
            let mut list = self.cloud_computers_read().await?;
            if !list.available {
                // The target says Cloud isn't available.
                return Ok(false);
            }
            let created = list.computers.is_empty();
            if created {
                let Some(agreed) = agreed else {
                    return Err(RpcError::Failed(cloud_chats::FIRST_COMPUTER_NEEDED.into()));
                };
                tracing::info!("setting up the first Cloud computer for a chat");
                let computer = self
                    .cloud()
                    .add_computer(None, agreed.provider.as_deref())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                list.computers.push(computer);
                peers.set_cloud_computers(&list);
            }
            (list.computers, created)
        };
        // One that starts with the person's sign-ins at the provider is asked
        // once it runs: nobody here knows which those are.
        if harness == Some(HarnessId::ClaudeCode)
            && computers
                .iter()
                .all(|c| c.state == "provisioning" && !c.sign_ins)
            && crate::cloud_accounts::ready_harnesses(&self.cloud())
                .await
                .is_some_and(|ready| !ready.contains(&HarnessId::ClaudeCode))
        {
            return Err(RpcError::Failed(cloud_chats::CLAUDE_PLAN_NEEDED.into()));
        }
        Ok(created)
    }

    /// A project row from this engine's registry or a paired host's.
    fn any_space(&self, space_id: &str) -> Option<halterio_proto::Space> {
        if let Some(space) = self.workspace.space(space_id).ok().flatten() {
            return Some(space);
        }
        self.peers
            .as_ref()?
            .overlay()
            .spaces
            .iter()
            .find(|s| s.id == space_id)
            .cloned()
    }

    /// The computer a Cloud chat goes to, awake (`wake`) with its ready
    /// agents. Refuses with what the person has to do when there is none.
    ///
    /// With `wake`, a computer that isn't up yet is a target too: named by
    /// `computer_id` (or by a `deviceId` this engine isn't paired with), or
    /// the only kind there is. It is started if it sleeps, waited for while
    /// it is set up or starting, and paired with this engine when it isn't
    /// yet ([`Self::bring_up_computer`]), all before `deadline`. Only the
    /// person at this computer or the account's relay may make it pair: a
    /// paired device's call (Direct Link) only reaches computers paired
    /// already ([`crate::remote_peers::PeerView::may_pair`]).
    async fn cloud_computer_target(
        &self,
        named: Option<&str>,
        computer_id: Option<&str>,
        repo: Option<&str>,
        wake: bool,
        for_agent: bool,
        deadline: tokio::time::Instant,
    ) -> Result<CloudComputerTarget, RpcError> {
        let list = self.cloud_computers_read().await?;
        if list.available
            && let Some(peers) = &self.peers
        {
            peers.set_cloud_computers(&list);
        }
        if !list.available {
            return Err(RpcError::Failed(cloud_chats::CLOUD_UNAVAILABLE.into()));
        }
        if list.computers.is_empty() {
            return Err(RpcError::Failed(cloud_chats::NO_CLOUD_COMPUTER.into()));
        }
        let Some(peers) = self.peers.clone() else {
            return Err(RpcError::Failed(
                cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED.into(),
            ));
        };
        // A paired device reaches Cloud only with the `cloud` scope (§5.3a).
        if !peers.reaches_cloud() {
            return Err(RpcError::Failed(
                "Cloud chats start from the computer your Cloud computer is connected to.".into(),
            ));
        }
        let refused = |c: &halterio_proto::CloudComputer| computer_refused(c, &peers);
        // The computer the caller named, as the edge lists it.
        let listed = named_computer(&list, computer_id.or(named)).cloned();
        if computer_id.is_some() && listed.is_none() {
            return Err(RpcError::Failed(
                "Couldn\u{2019}t start the chat: that Cloud computer is no longer on your account."
                    .into(),
            ));
        }
        if let Some(computer) = &listed
            && refused(computer)
        {
            return Err(RpcError::Failed(cloud_chats::computer_refusal(
                &computer.name,
                &computer.state,
                computer.error.as_deref(),
            )));
        }
        let paired = |c: &halterio_proto::CloudComputer| {
            c.device_id.as_deref().is_some_and(|d| peers.is_host(d))
        };
        // Starting and pairing one that isn't paired here yet: the person's
        // own send only (an agent's goes to the paired ones below).
        let may_bring_up = wake && !for_agent && peers.may_pair();
        let mut list = list;
        let mut named = match &listed {
            Some(computer) if paired(computer) => computer.device_id.clone(),
            Some(computer) if may_bring_up => {
                let device = self.bring_up_computer(&peers, computer, deadline).await?;
                list = self
                    .list_after_bring_up(list.clone(), &computer.id, &device)
                    .await;
                Some(device)
            }
            Some(_) if computer_id.is_some() => {
                return Err(RpcError::Failed(
                    cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED.into(),
                ));
            }
            _ => named.map(str::to_owned),
        };
        let candidates = match computer_candidates(&list, &peers, repo) {
            Ok(candidates) => candidates,
            // None paired with this engine yet: the first one that can come
            // up is the person's Cloud computer (Settings' Connect, done for
            // them).
            Err(error) if may_bring_up && named.is_none() => {
                let Some(computer) = list
                    .computers
                    .iter()
                    .filter(|c| !refused(c))
                    .min_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)))
                    .cloned()
                else {
                    return Err(error);
                };
                let device = self.bring_up_computer(&peers, &computer, deadline).await?;
                list = self.list_after_bring_up(list, &computer.id, &device).await;
                named = Some(device);
                computer_candidates(&list, &peers, repo)?
            }
            Err(error) => return Err(error),
        };
        // Mesh (M3): an agent never starts work on a computer the person
        // kept from agents.
        let allowed: Vec<ComputerCandidate> = if for_agent {
            let settings = self.workspace.mesh_settings();
            let (allowed, refused): (Vec<_>, Vec<_>) = candidates
                .into_iter()
                .partition(|c| settings.refusal(&c.device_id, &c.name).is_none());
            if allowed.is_empty()
                && let Some(first) = refused.first()
                && let Some(refusal) = settings.refusal(&first.device_id, &first.name)
            {
                return Err(RpcError::Failed(refusal));
            }
            allowed
        } else {
            candidates
        };
        let picked = cloud_chats::pick_computer(&allowed, named.as_deref())
            .map_err(RpcError::Failed)?
            .clone();
        // A failed computer isn't restarted for a chat (the person retries
        // it in Settings → Cloud); one that still runs is used.
        if let Some(computer) = list
            .computers
            .iter()
            .find(|c| c.device_id.as_deref() == Some(picked.device_id.as_str()))
            && refused(computer)
        {
            return Err(RpcError::Failed(cloud_chats::computer_refusal(
                &computer.name,
                &computer.state,
                computer.error.as_deref(),
            )));
        }
        let online = match peers.client(&picked.device_id) {
            Some(_) => true,
            None if wake => {
                match tokio::time::timeout_at(
                    deadline,
                    self.wake_cloud_host(&peers, &picked.device_id),
                )
                .await
                .map_err(|_| too_long(&picked.name))??
                {
                    Some(_) => true,
                    None => return Err(peers.unreachable(&picked.device_id)),
                }
            }
            None => false,
        };
        let ready_harnesses = if online {
            match self
                .computer_ready_harnesses(&picked.device_id, &picked.name, wake)
                .await
            {
                Ok(ready) => ready,
                Err(error) if wake => return Err(error),
                // Only asking where a chat would go: nothing is known yet.
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        Ok(CloudComputerTarget {
            device_id: picked.device_id,
            name: picked.name,
            ready_harnesses,
        })
    }

    /// `CloudComputers` for a chat: a read that fails (or says Cloud is
    /// unavailable while this engine is signed in) is asked again a few
    /// times, so a moment's trouble at the edge doesn't fail the chat. With
    /// nothing connected it is refused at once: connect a provider, or (where
    /// the edge has none to connect) there is no Cloud.
    async fn cloud_computers_read(&self) -> Result<halterio_proto::CloudComputers, RpcError> {
        let cloud = self.cloud();
        let mut tries = 1;
        loop {
            match cloud.computers().await {
                Ok(list) if list.available || !cloud.is_available() => return Ok(list),
                // Nothing to wait for: no cloud provider is connected.
                Ok(_)
                    if cloud
                        .status()
                        .await
                        .is_ok_and(|s| s.provider == Some(CloudProviderState::None)) =>
                {
                    return Err(RpcError::Failed(cloud.nothing_connected_text().await.into()));
                }
                Ok(list) if tries >= READ_FAILURES => return Ok(list),
                Err(error) if tries >= READ_FAILURES => {
                    return Err(RpcError::Failed(error.to_string()));
                }
                Ok(_) => tracing::warn!(tries, "Cloud computers: Cloud read as unavailable"),
                Err(error) => tracing::warn!(%error, tries, "Cloud computers: reading failed"),
            }
            tries += 1;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// The account's computers after `id` came up as `device`: read again
    /// (its pairing is new), or `list` with that noted when the edge doesn't
    /// answer this once or hasn't recorded the device yet.
    async fn list_after_bring_up(
        &self,
        list: halterio_proto::CloudComputers,
        id: &str,
        device: &str,
    ) -> halterio_proto::CloudComputers {
        let mut list = match self.cloud().computers().await {
            Ok(fresh) if fresh.available => fresh,
            _ => list,
        };
        for computer in &mut list.computers {
            if computer.id == id {
                computer.device_id = Some(device.to_string());
                if computer.state != "ready" {
                    computer.state = "ready".into();
                }
            }
        }
        if let Some(peers) = &self.peers {
            peers.set_cloud_computers(&list);
        }
        list
    }

    /// Computer `id` as the edge lists it now (`None`: gone), noted for
    /// [`crate::remote_peers::RemotePeers::set_cloud_computers`]. `Err`: the
    /// edge didn't answer (worth asking again).
    async fn read_computer(
        &self,
        id: &str,
    ) -> Result<Option<halterio_proto::CloudComputer>, String> {
        let list = self.cloud().computers().await.map_err(|e| e.to_string())?;
        if !list.available {
            return Err("Cloud didn\u{2019}t answer".into());
        }
        if let Some(peers) = &self.peers {
            peers.set_cloud_computers(&list);
        }
        Ok(list.computers.into_iter().find(|c| c.id == id))
    }

    /// Bring `computer` up for a chat and return its device id, linked:
    /// started if it sleeps, waited for while it is set up, started, updated
    /// or stopping, then paired with this engine when it isn't yet, and
    /// dialed; all before `deadline`. Two chats for the same computer share
    /// this (one start, one pairing). A failed read of the list is asked
    /// again ([`READ_FAILURES`]). Refuses a computer that fails or is
    /// deleted meanwhile, and whatever the edge says to a start (the cloud
    /// provider refusing it).
    pub(super) async fn bring_up_computer(
        &self,
        peers: &crate::remote_peers::PeerView,
        computer: &halterio_proto::CloudComputer,
        deadline: tokio::time::Instant,
    ) -> Result<String, RpcError> {
        let lock = bring_up_lock(&format!("{}:{}", self.doc_host.device_id(), computer.id));
        let _one_at_a_time = tokio::time::timeout_at(deadline, lock.lock())
            .await
            .map_err(|_| too_long(&computer.name))?;
        let gone = || {
            RpcError::Failed(format!(
                "Couldn\u{2019}t start the chat: {} is no longer on your account.",
                computer.name
            ))
        };
        let cloud = self.cloud();
        let stage_deadline = deadline.min(tokio::time::Instant::now() + BRING_UP_DEADLINE);
        // Another chat may have brought it up while this one waited.
        let mut current = match self.read_computer(&computer.id).await {
            Ok(Some(current)) => current,
            Ok(None) => return Err(gone()),
            Err(_) => computer.clone(),
        };
        let mut started = false;
        let mut failures = 0;
        loop {
            let linked = current
                .device_id
                .as_deref()
                .is_some_and(|d| peers.client(d).is_some());
            match cloud_chats::bring_up(&current.state) {
                cloud_chats::BringUp::Ready => break,
                // `error` from a failed stop or update: it may still run.
                cloud_chats::BringUp::Refuse if current.state == "error" && linked => break,
                cloud_chats::BringUp::Refuse => {
                    return Err(RpcError::Failed(cloud_chats::computer_refusal(
                        &current.name,
                        &current.state,
                        current.error.as_deref(),
                    )));
                }
                cloud_chats::BringUp::Start if !started => {
                    started = true;
                    tracing::info!(computer = %current.id, "starting the Cloud computer for a chat");
                    current = cloud
                        .computer_action(&current.id, crate::cloud_client::ComputerAction::Start)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    continue;
                }
                cloud_chats::BringUp::Start | cloud_chats::BringUp::Wait => {}
            }
            if tokio::time::Instant::now() >= stage_deadline {
                return Err(too_long(&current.name));
            }
            tokio::time::sleep(BRING_UP_POLL).await;
            match self.read_computer(&computer.id).await {
                Ok(Some(fresh)) => {
                    current = fresh;
                    failures = 0;
                }
                Ok(None) => return Err(gone()),
                Err(error) => {
                    failures += 1;
                    tracing::warn!(%error, failures, computer = %current.id, "Cloud computer: reading its state failed");
                    if failures >= READ_FAILURES {
                        return Err(RpcError::Failed(format!(
                            "Couldn\u{2019}t check on {}: {error}. Try again in a minute.",
                            current.name
                        )));
                    }
                }
            }
        }
        let device = match current.device_id.as_deref() {
            Some(device) if peers.is_host(device) => device.to_string(),
            _ => {
                tracing::info!(computer = %current.id, "pairing with the Cloud computer for a chat");
                tokio::time::timeout_at(deadline, self.pair_cloud_computer(&current.id))
                    .await
                    .map_err(|_| too_long(&current.name))??
            }
        };
        let link_deadline = deadline.min(tokio::time::Instant::now() + LINK_DEADLINE);
        if peers.client(&device).is_none() {
            peers.wake(&device);
        }
        loop {
            if peers.client(&device).is_some() {
                return Ok(device);
            }
            if tokio::time::Instant::now() >= link_deadline {
                return Err(RpcError::Failed(cloud_chats::unreachable(&current.name)));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// `createChat {githubRepo}` with no project: refused before any
    /// computer starts when the Halterio GitHub App doesn't reach `repo` or
    /// GitHub isn't connected. When the vault can't say, the clone does.
    async fn github_reach_check(&self, repo: &str) -> Result<(), RpcError> {
        match self.cloud().github_repos(Some(repo)).await {
            Ok(repos) if repos.iter().any(|r| r.full_name.eq_ignore_ascii_case(repo)) => Ok(()),
            Ok(_) => Err(RpcError::Failed(cloud_chats::github_unreachable(repo))),
            Err(error) if error.to_string().contains("github_not_connected:") => {
                Err(RpcError::Failed(cloud_chats::github_not_connected(repo)))
            }
            Err(error) => {
                tracing::warn!(%error, repo, "Cloud chat: couldn't check GitHub access; cloning anyway");
                Ok(())
            }
        }
    }

    /// Agents that can run on the computer: enabled there, and signed in on
    /// the machine or covered by an API key saved for Cloud. When the
    /// computer can't say who is signed in, every enabled agent counts (the
    /// run then says what's missing).
    ///
    /// `Err`: the computer didn't answer. That is not "nobody is signed in":
    /// a computer that has only just stopped still looks connected until its
    /// link is found silent (about 20 s), and the first call on that link
    /// fails. With `retry` the list is asked for once more, which starts the
    /// computer when the link is gone by then.
    async fn computer_ready_harnesses(
        &self,
        device: &str,
        computer: &str,
        retry: bool,
    ) -> Result<Vec<HarnessId>, RpcError> {
        let target = serde_json::json!({ "targetDeviceId": device });
        let unreachable = || RpcError::Failed(cloud_chats::unreachable(computer));
        let harnesses = match self.computer_harnesses(device).await {
            Some(harnesses) => harnesses,
            None if retry => self
                .computer_harnesses(device)
                .await
                .ok_or_else(unreachable)?,
            None => return Err(unreachable()),
        };
        let mut accounts_params = target;
        accounts_params["forceUsage"] = serde_json::json!(false);
        let accounts = tokio::time::timeout(
            CATALOG_DEADLINE,
            self.call_computer(device, methods::LIST_AGENT_ACCOUNTS, accounts_params),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|v| serde_json::from_value::<halterio_proto::AgentAccountsSnapshot>(v).ok());
        let keys = crate::cloud_accounts::ready_harnesses(&self.cloud())
            .await
            .unwrap_or_default();
        Ok(harnesses
            .iter()
            .filter(|d| d.installed && crate::registry::descriptor_enabled(d))
            .filter(|d| {
                let Some(snapshot) = &accounts else {
                    return true;
                };
                !halterio_proto::providers::signs_in(d.id)
                    || keys.contains(&d.id)
                    || snapshot
                        .accounts
                        .iter()
                        .any(|a| a.harness == d.id && a.active)
            })
            .map(|d| d.id)
            .collect())
    }

    /// The computer's own agent list; `None` when it didn't answer.
    async fn computer_harnesses(
        &self,
        device: &str,
    ) -> Option<Vec<crate::registry::HarnessDescriptor>> {
        let target = serde_json::json!({ "targetDeviceId": device });
        tokio::time::timeout(
            CATALOG_DEADLINE,
            self.call_computer(device, methods::LIST_HARNESSES, target),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|v| serde_json::from_value(v).ok())
    }

    /// The computer's clone of `repo` and its project there: cloned once
    /// (GitHub access through the computer's vault identity), fetched before
    /// every chat so a worktree starts from what GitHub has now.
    async fn computer_checkout(
        &self,
        device: &str,
        computer: &str,
        repo: &str,
    ) -> Result<(String, String), RpcError> {
        let url = cloud_chats::github_clone_url(repo)
            .ok_or_else(|| RpcError::Failed(format!("{repo:?} isn't a GitHub repository name.")))?;
        self.allow_cloud_repo(device, repo).await;
        let known = self.computer_space(device, |s| {
            s.github_repo
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        });
        let path = match &known {
            Some(space) => space.path.clone(),
            None => {
                let cloned = self
                    .call_computer(
                        device,
                        methods::CLONE_REPO,
                        serde_json::json!({
                            "url": url,
                            "targetDeviceId": device,
                            // `acme/app` beside `me/app`, not refused.
                            "ownerFallback": true,
                        }),
                    )
                    .await
                    .map_err(|e| {
                        RpcError::Failed(cloud_chats::clone_refusal(
                            computer,
                            repo,
                            &rpc_message(&e),
                        ))
                    })?;
                serde_json::from_value::<halterio_proto::Repo>(cloned)
                    .map_err(|e| {
                        RpcError::Failed(format!("{computer} answered the clone oddly: {e}"))
                    })?
                    .path
            }
        };
        if let Err(error) = self
            .call_computer(
                device,
                methods::FETCH_ALL,
                serde_json::json!({ "repoPath": path, "targetDeviceId": device }),
            )
            .await
        {
            // The worktree then starts from what the clone had.
            tracing::warn!(error = %rpc_message(&error), repo, "Cloud computer: fetching the repository failed");
        }
        if let Some(space) = known {
            return Ok((space.id, path));
        }
        if let Some(space) = self.computer_space(device, |s| s.path == path) {
            return Ok((space.id, path));
        }
        let minted = uuid::Uuid::new_v4().to_string();
        self.call_computer(
            device,
            methods::MUTATE,
            serde_json::json!({
                "op": "createSpace",
                "spaceId": minted,
                "deviceId": device,
                "path": path,
                "gitDetected": true,
            }),
        )
        .await?;
        // A project already at that path keeps its id: use the row the
        // computer shows.
        let deadline = tokio::time::Instant::now() + SPACE_SETTLE;
        loop {
            if let Some(space) = self.computer_space(device, |s| s.path == path) {
                return Ok((space.id, path));
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok((minted, path));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The chat now lives on `device`: until the computer's rows show it,
    /// calls for it (a delete right after placement) still go there.
    fn note_placed(&self, chat_id: &str, device: &str) {
        if let Some(peers) = &self.peers {
            peers.note_placed(chat_id, device);
        }
    }

    fn computer_space(
        &self,
        device: &str,
        matches: impl Fn(&halterio_proto::Space) -> bool,
    ) -> Option<halterio_proto::Space> {
        self.peers
            .as_ref()?
            .overlay()
            .spaces
            .iter()
            .filter(|s| s.device_id == device && matches(s))
            .min_by_key(|s| (s.created_at, s.id.clone()))
            .cloned()
    }

    /// One call to the computer over its Direct Link (woken if it slept).
    async fn call_computer(
        &self,
        device: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, RpcError> {
        let Some(peers) = &self.peers else {
            return Err(RpcError::Failed(
                "Direct Link isn't available on this engine.".into(),
            ));
        };
        let client = match peers.client(device) {
            Some(client) => client,
            None => match self.wake_cloud_host(peers, device).await? {
                Some(client) => client,
                None => return Err(peers.unreachable(device)),
            },
        };
        match tokio::time::timeout(forward_deadline(method), client.call(method, params)).await {
            Ok(reply) => reply,
            Err(_) => Err(RpcError::Transport(format!(
                "no reply from device {device} for {method}"
            ))),
        }
    }
}

fn rpc_message(error: &RpcError) -> String {
    match error {
        RpcError::Failed(message) | RpcError::BadParams(message) | RpcError::Transport(message) => {
            message.clone()
        }
        other => other.to_string(),
    }
}

/// The computer `named` (a `CloudComputers` id, or a device id) as the edge
/// lists it.
fn named_computer<'a>(
    list: &'a halterio_proto::CloudComputers,
    named: Option<&str>,
) -> Option<&'a halterio_proto::CloudComputer> {
    let named = named.map(str::trim).filter(|n| !n.is_empty())?;
    list.computers
        .iter()
        .find(|c| c.id == named || c.device_id.as_deref() == Some(named))
}

/// A computer a chat can't go to: being deleted, or failed and not running
/// (`error` after a failed stop or update can still run: then it's used).
fn computer_refused(
    computer: &halterio_proto::CloudComputer,
    peers: &crate::remote_peers::PeerView,
) -> bool {
    cloud_chats::bring_up(&computer.state) == cloud_chats::BringUp::Refuse
        && !(computer.state == "error"
            && computer
                .device_id
                .as_deref()
                .is_some_and(|d| peers.client(d).is_some()))
}

/// The account's Cloud computers this engine is paired with, but those it
/// can't use ([`computer_refused`]).
fn computer_candidates(
    list: &halterio_proto::CloudComputers,
    peers: &crate::remote_peers::PeerView,
    repo: Option<&str>,
) -> Result<Vec<ComputerCandidate>, RpcError> {
    let overlay = peers.overlay();
    let candidates: Vec<ComputerCandidate> = list
        .computers
        .iter()
        .filter(|c| !computer_refused(c, peers))
        .filter_map(|computer| {
            let device = computer.device_id.clone()?;
            if !peers.is_host(&device) {
                return None;
            }
            let running = overlay
                .sessions
                .iter()
                .filter(|s| {
                    s.device_id == device && s.status == halterio_proto::SessionStatus::Working
                })
                .count();
            let last_used = overlay
                .chats
                .iter()
                .filter(|chat| chat.device_id == device)
                .map(|chat| chat.last_message_at.unwrap_or(chat.created_at))
                .max();
            let has_repo = repo.is_some_and(|repo| {
                overlay.spaces.iter().any(|s| {
                    s.device_id == device
                        && s.github_repo
                            .as_deref()
                            .is_some_and(|r| r.eq_ignore_ascii_case(repo))
                })
            });
            Some(ComputerCandidate {
                online: peers.client(&device).is_some(),
                device_id: device,
                name: computer.name.clone(),
                running,
                last_used,
                has_repo,
            })
        })
        .collect();
    if candidates.is_empty() {
        return Err(RpcError::Failed(
            cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED.into(),
        ));
    }
    Ok(candidates)
}
