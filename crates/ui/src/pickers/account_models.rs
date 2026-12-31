//! DAN-119: the model list belongs to the account the session runs on.
//! Claude Code and Codex keep several accounts signed in, and a plan or a
//! workspace decides which models each has. So a slot of `Pickers::models`
//! is one account's list: a pick in the Account row, a switch in Settings →
//! Accounts, another session or another sign-in swaps it for the new
//! account's, from here when it was loaded before and from the computer the
//! session runs on otherwise.
//!
//! A model picked on one account can be missing on the next. When this
//! account's own list says so and another account's has it, the session runs
//! on this account's default instead: the chip names it, the picker says why
//! ([`Pickers::missing_model_note`]) and a toast does while the picker is
//! closed. The pick itself is kept, so going back brings it back. A model no
//! list has (a retired one, an id an agent chose) stays as it is.

use super::*;
use crate::settings::accounts::AccountsSnapshotCache;
use halterio_proto::model_list::{ModelList, ModelListReply};
use halterio_proto::runs_accounts_side_by_side;

/// Shown over the agent's usual models when the account's can't be loaded.
const USUAL_MODELS: &str = "Couldn’t load this account’s models. These are the usual ones.";

/// An account as the lists know it: its id, and who is signed in there (the
/// same id can sign in again as someone else).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ListAccount {
    id: String,
    who: Option<String>,
}

/// Whose list each model slot holds, and the lists of the other accounts.
/// All of one computer's: another one starts over ([`Self::forget`]).
#[derive(Default)]
pub(super) struct AccountModels {
    shown: HashMap<HarnessId, ListAccount>,
    /// The lists the host named the account of. Only these can tell that an
    /// account lacks a model: an older host's reply, or the agent's usual
    /// models while it can't be asked, can't.
    known: HashMap<(HarnessId, ListAccount), Vec<Model>>,
    /// Other accounts already asked where a missing model is from.
    asked: HashSet<(HarnessId, ListAccount)>,
    /// Counts each slot's swaps: a reply asked for before one isn't for it.
    swaps: HashMap<HarnessId, u64>,
    /// (account, model) pairs a toast already spoke of.
    told: HashSet<(String, String)>,
}

impl AccountModels {
    /// The computer changed: its accounts are others.
    pub(super) fn forget(&mut self) {
        self.shown.clear();
        self.known.clear();
        self.asked.clear();
    }

    /// An open picker asks again what failed before.
    pub(super) fn ask_again(&mut self) {
        self.asked.clear();
    }

    pub(super) fn swaps(&self, harness: HarnessId) -> u64 {
        self.swaps.get(&harness).copied().unwrap_or_default()
    }
}

/// A `ListModels` answer, read.
pub(super) struct LoadedModels {
    pub(super) rows: Loadable<Vec<Model>>,
    /// The account the host says the rows are, when they are really its.
    account: Option<String>,
    /// The rows are the agent's usual ones, not this account's.
    usual: bool,
}

/// Read a `ListModels` reply: a [`ModelList`], or an older host's array.
pub(super) fn read_reply(harness: HarnessId, value: serde_json::Value) -> LoadedModels {
    match serde_json::from_value::<ModelListReply>(value) {
        Ok(ModelListReply::Plain(models)) => {
            unnamed(Loadable::Ready(normalize_model_rows(harness, models)))
        }
        Ok(ModelListReply::Detailed(ModelList {
            models,
            account,
            fallback,
        })) => LoadedModels {
            rows: Loadable::Ready(normalize_model_rows(harness, models)),
            account: account.filter(|_| !fallback),
            // Claude Code's usual models are its list, signed in or not.
            usual: fallback && harness == HarnessId::Codex,
        },
        Err(err) => unnamed(Loadable::Error(crate::user_error::describe(
            "load the models",
            &err,
        ))),
    }
}

/// Rows (or an error) of an account the host didn't name.
pub(super) fn unnamed(rows: Loadable<Vec<Model>>) -> LoadedModels {
    LoadedModels {
        rows,
        account: None,
        usual: false,
    }
}

impl Pickers {
    /// What `ListModels` needs to answer for the session's account; nothing
    /// for an agent with one login per device.
    pub(super) fn name_list_account(
        &self,
        harness: HarnessId,
        params: &mut serde_json::Map<String, serde_json::Value>,
        cx: &App,
    ) {
        if !runs_accounts_side_by_side(harness) {
            return;
        }
        params.insert("detail".into(), true.into());
        if let Some(account) = self.list_account(harness, cx) {
            params.insert("account".into(), account.id.into());
        }
        // Until the accounts are known here, the host finds the default.
        // Titles run on the account in use, whatever session is open.
        if self.title.is_none()
            && let Some(project) = self.account_project(cx)
        {
            params.insert("project".into(), project.into());
        }
    }

    /// The account the session runs `harness` on, as the host would resolve
    /// it: its pick, its project's pin, the account in use. `None` while the
    /// computer's accounts aren't known here and nothing is picked.
    fn list_account(&self, harness: HarnessId, cx: &App) -> Option<ListAccount> {
        if !runs_accounts_side_by_side(harness) {
            return None;
        }
        let composer = self.title.is_none();
        let picked = self.picked_account(Some(harness), cx).filter(|_| composer);
        let snapshot = cx
            .try_global::<AccountsSnapshotCache>()
            .and_then(|cache| cache.0.get(&self.space_target(cx)));
        let Some(snapshot) = snapshot else {
            return picked.map(|id| ListAccount { id, who: None });
        };
        let find = |id: &str| {
            snapshot
                .accounts
                .iter()
                .find(|a| a.harness == harness && a.id == id)
        };
        let pinned = || {
            let project = self.account_project(cx).filter(|_| composer)?;
            let pin = snapshot
                .project_accounts
                .iter()
                .find(|pin| pin.project == project && pin.harness == harness)?;
            find(&pin.account_id)
        };
        picked
            .as_deref()
            .and_then(find)
            .or_else(pinned)
            .or_else(|| {
                snapshot
                    .accounts
                    .iter()
                    .find(|a| a.harness == harness && a.active)
            })
            .map(|account| ListAccount {
                id: account.id.clone(),
                who: Some(account::account_label(account)),
            })
    }

    /// Give every slot the list of the account its agent runs on now.
    pub(super) fn sync_account_models(&mut self, cx: &mut Context<Self>) {
        let harnesses: Vec<HarnessId> = self.models.keys().copied().collect();
        for harness in harnesses {
            let Some(now) = self.list_account(harness, cx) else {
                continue;
            };
            let same = match self.account_models.shown.get(&harness) {
                // Loaded before the accounts were known: this account's.
                None => true,
                Some(shown) => {
                    shown.id == now.id
                        && (shown.who == now.who || shown.who.is_none() || now.who.is_none())
                }
            };
            if !same {
                self.swap_account_list(harness, now, cx);
            } else if now.who.is_some() || !self.account_models.shown.contains_key(&harness) {
                // A list that landed first goes under the name it has now.
                let nameless = ListAccount {
                    id: now.id.clone(),
                    who: None,
                };
                if now.who.is_some()
                    && let Some(list) = self.account_models.known.remove(&(harness, nameless))
                {
                    self.account_models
                        .known
                        .insert((harness, now.clone()), list);
                }
                self.account_models.shown.insert(harness, now);
            }
        }
        if let Some(harness) = self.effective_harness(cx) {
            self.ask_other_accounts(harness, cx);
        }
    }

    fn swap_account_list(
        &mut self,
        harness: HarnessId,
        account: ListAccount,
        cx: &mut Context<Self>,
    ) {
        *self.account_models.swaps.entry(harness).or_default() += 1;
        self.models_need_sign_in.remove(&harness);
        self.model_refresh_errors.remove(&harness);
        self.stale_models.remove(&harness);
        self.revalidating.remove(&harness);
        let known = self
            .account_models
            .known
            .get(&(harness, account.clone()))
            .cloned();
        self.account_models.shown.insert(harness, account);
        match known {
            // Shown at once.
            Some(models) => self.models.insert(harness, Loadable::Ready(models)),
            // Never the other account's rows under this one's name.
            None => self.models.remove(&harness),
        };
        self.catalog_rev += 1;
        // As of now: the list the computer saved for an account can be older
        // than the model picked, and would say the account lacks it.
        self.ensure_models(harness, true, cx);
        self.after_list_change(harness, cx);
    }

    /// A reply that was asked for `swaps` swaps in.
    pub(super) fn land_account_models(
        &mut self,
        harness: HarnessId,
        swaps: u64,
        loaded: LoadedModels,
        cx: &mut Context<Self>,
    ) {
        if swaps != self.account_models.swaps(harness) {
            // Its account isn't the one shown any more; the list is still
            // that account's.
            self.remember_list(harness, &loaded, cx);
            return;
        }
        if loaded.usual {
            // Real rows from before outlive a guess.
            let real = matches!(self.models.get(&harness), Some(Loadable::Ready(_)))
                && !self.stale_models.contains(&harness);
            let rows = if real {
                Loadable::Error(USUAL_MODELS.into())
            } else {
                loaded.rows
            };
            self.land_model_reload(harness, rows, cx);
            let message = if real {
                "Couldn’t refresh this account’s models."
            } else {
                USUAL_MODELS
            };
            self.model_refresh_errors.insert(harness, message.into());
            return;
        }
        self.remember_list(harness, &loaded, cx);
        self.land_model_reload(harness, loaded.rows, cx);
        self.after_list_change(harness, cx);
    }

    /// Keep a list the host named the account of.
    fn remember_list(&mut self, harness: HarnessId, loaded: &LoadedModels, cx: &App) {
        let (Some(id), Loadable::Ready(models)) = (&loaded.account, &loaded.rows) else {
            return;
        };
        let who = cx
            .try_global::<AccountsSnapshotCache>()
            .and_then(|cache| cache.0.get(&self.space_target(cx)))
            .and_then(|snapshot| {
                snapshot
                    .accounts
                    .iter()
                    .find(|a| a.harness == harness && &a.id == id)
            })
            .map(account::account_label);
        self.account_models.known.insert(
            (
                harness,
                ListAccount {
                    id: id.clone(),
                    who,
                },
            ),
            models.clone(),
        );
    }

    fn after_list_change(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        self.ask_other_accounts(harness, cx);
        self.tell_missing_model(cx);
        if self.open_kind() == Some(PickerKind::HarnessModel)
            && self.effective_harness(cx) == Some(harness)
        {
            self.active = self.selected_model_index(cx);
        }
        cx.notify();
    }

    /// The list of the account shown, when it is known to be its own.
    fn known_list(&self, harness: HarnessId) -> Option<(&ListAccount, &Vec<Model>)> {
        let account = self.account_models.shown.get(&harness)?;
        let list = self.account_models.known.get(&(harness, account.clone()))?;
        Some((account, list))
    }

    /// The model `chosen` isn't on the session's account but is on another:
    /// what this account runs instead.
    pub(super) fn stand_in_model(&self, chosen: &str, cx: &App) -> Option<&Model> {
        if self.title.is_some() {
            return None;
        }
        let harness = self.effective_harness(cx)?;
        let (account, list) = self.known_list(harness)?;
        if list.iter().any(|model| model.id == chosen) {
            return None;
        }
        self.account_models
            .known
            .iter()
            .any(|((h, other), models)| {
                *h == harness && other != account && models.iter().any(|m| m.id == chosen)
            })
            .then(|| default_model(list))
            .flatten()
    }

    /// The chosen model this account lacks, and its stand-in, by name.
    fn missing_model(&self, cx: &App) -> Option<(String, String)> {
        let chosen = self.chosen_model_id(cx)?;
        let stand_in = self.stand_in_model(chosen, cx)?;
        let name = self.label_on_any_account(chosen, cx).unwrap_or(chosen);
        Some((name.to_owned(), stand_in.label.clone()))
    }

    /// What some account's list calls `model`: its name while this account's
    /// list loads, or when it isn't there.
    pub(super) fn label_on_any_account(&self, model: &str, cx: &App) -> Option<&str> {
        let harness = self.effective_harness(cx)?;
        self.account_models
            .known
            .iter()
            .filter(|((h, _), _)| *h == harness)
            .flat_map(|(_, models)| models)
            .find(|m| m.id == model)
            .map(|m| m.label.as_str())
    }

    /// The picker's note about it: the line, and its tooltip.
    pub(super) fn missing_model_note(&self, cx: &App) -> Option<(String, String)> {
        let (missing, stand_in) = self.missing_model(cx)?;
        Some((
            format!("{missing} isn’t on this account"),
            format!(
                "This session runs on {stand_in} instead. {missing} comes back with its account."
            ),
        ))
    }

    /// Say it once per account and model. The open picker's note says it
    /// where the change was made; the compact card has no notes.
    fn tell_missing_model(&mut self, cx: &mut Context<Self>) {
        let Some((missing, stand_in)) = self.missing_model(cx) else {
            return;
        };
        let Some(account) = self
            .effective_harness(cx)
            .and_then(|harness| self.account_models.shown.get(&harness))
        else {
            return;
        };
        if self
            .account_models
            .told
            .insert((account.id.clone(), missing.clone()))
            && !(self.open_kind() == Some(PickerKind::HarnessModel)
                && !self.compact_model_picker(cx))
        {
            say_stand_in(&missing, &stand_in, cx);
        }
    }

    /// Before a send: the session keeps the stand-in it is about to run on,
    /// so what the host reads from its settings (a queued message, a retry)
    /// is what the chip said.
    pub(crate) fn keep_stand_in_model(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).selected_chat.is_none() {
            return;
        }
        if let Some((missing, stand_in)) = self.missing_model(cx) {
            self.update_chat_config(cx, |_| {});
            say_stand_in(&missing, &stand_in, cx);
        }
    }

    /// A chosen model this account's list doesn't have, and no other list
    /// here does either: ask the computer's other accounts once, to tell
    /// "another account's" from "gone everywhere".
    fn ask_other_accounts(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if self.title.is_some() || self.effective_harness(cx) != Some(harness) {
            return;
        }
        let Some(chosen) = self.chosen_model_id(cx).map(str::to_owned) else {
            return;
        };
        let Some((shown, _)) = self.known_list(harness) else {
            return;
        };
        let shown = shown.clone();
        let has = |models: &Vec<Model>| models.iter().any(|model| model.id == chosen);
        if self
            .account_models
            .known
            .iter()
            .any(|((h, _), models)| *h == harness && has(models))
        {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let target = self.space_target(cx);
        let others: Vec<ListAccount> = cx
            .try_global::<AccountsSnapshotCache>()
            .and_then(|cache| cache.0.get(&target))
            .into_iter()
            .flat_map(|snapshot| &snapshot.accounts)
            .filter(|a| a.harness == harness && a.switchable && !a.sign_in_needed)
            .map(|a| ListAccount {
                id: a.id.clone(),
                who: Some(account::account_label(a)),
            })
            .filter(|a| *a != shown)
            .collect();
        let generation = self.target_generation;
        for other in others {
            if self
                .account_models
                .known
                .contains_key(&(harness, other.clone()))
                || !self.account_models.asked.insert((harness, other.clone()))
            {
                continue;
            }
            let mut params = serde_json::json!({
                "harness": harness, "account": other.id, "detail": true,
            });
            if let Some(target) = &target {
                params["targetDeviceId"] = target.clone().into();
            }
            let engine = engine.clone();
            cx.spawn(async move |this, cx| {
                let Ok(value) = engine.client().call(methods::LIST_MODELS, params).await else {
                    return;
                };
                let loaded = read_reply(harness, value);
                this.update(cx, |pickers, cx| {
                    if pickers.target_generation == generation {
                        pickers.remember_list(harness, &loaded, cx);
                        pickers.catalog_rev += 1;
                        pickers.after_list_change(harness, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(feature = "compact-picker-fixture")]
impl Pickers {
    /// `account` picked for `harness`, `chosen` its model, and the
    /// `lists` that have loaded.
    pub fn fixture_account_models(
        &mut self,
        harness: HarnessId,
        chosen: &str,
        account: Option<&str>,
        lists: Vec<(String, Vec<Model>)>,
        cx: &mut Context<Self>,
    ) {
        self.config.harness = Some(harness);
        self.config.model = Some(chosen.to_owned());
        self.config.account = account.map(|id| (harness, id.to_owned()));
        self.account_models = AccountModels::default();
        for (id, models) in lists {
            let loaded = LoadedModels {
                rows: Loadable::Ready(models),
                account: Some(id),
                usual: false,
            };
            self.remember_list(harness, &loaded, cx);
        }
        self.models.remove(&harness);
        if let Some(account) = self.list_account(harness, cx) {
            self.swap_account_list(harness, account, cx);
        }
    }

    /// The account's list couldn't be loaded.
    pub fn fixture_usual_models(
        &mut self,
        harness: HarnessId,
        models: Vec<Model>,
        cx: &mut Context<Self>,
    ) {
        let loaded = LoadedModels {
            rows: Loadable::Ready(models),
            account: None,
            usual: true,
        };
        let swaps = self.account_models.swaps(harness);
        self.land_account_models(harness, swaps, loaded, cx);
    }
}

fn say_stand_in(missing: &str, stand_in: &str, cx: &mut App) {
    let message = format!("{missing} isn’t on this session’s account. Using {stand_in}.");
    // Not mid-render: a list can land while the composer paints.
    cx.defer(move |cx| crate::toast::info(cx, message));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
    use crate::state::EngineHandle;
    use halterio_rpc::RpcReply;
    use std::sync::{Arc, Mutex};

    const OWN: &str = "own";
    const WORK: &str = "work";

    fn model(id: &str) -> Model {
        serde_json::from_value(serde_json::json!({
            "id": id, "label": id.to_uppercase(), "reasoningLevels": ["low", "high"],
        }))
        .unwrap()
    }

    fn accounts(in_use: &str) -> halterio_proto::AgentAccountsSnapshot {
        let account = |id: &str| {
            serde_json::json!({
                "id": id, "harness": "codex", "email": format!("{id}@example.com"),
                "planLabel": null, "active": id == in_use, "switchable": true,
            })
        };
        serde_json::from_value(serde_json::json!({
            "accounts": [account(OWN), account(WORK)], "warnings": [],
        }))
        .unwrap()
    }

    fn sign_in(snapshot: halterio_proto::AgentAccountsSnapshot, cx: &mut App) {
        cx.default_global::<AccountsSnapshotCache>()
            .0
            .insert(None, snapshot);
    }

    fn ids(pickers: &Pickers) -> Vec<&str> {
        pickers.models[&HarnessId::Codex]
            .ready()
            .map(|models| models.iter().map(|m| m.id.as_str()).collect())
            .unwrap_or_default()
    }

    /// Codex's descriptor, a new session, and an engine that answers
    /// `ListModels` with `reply(account)`. The parameters it saw come back.
    fn composer(
        cx: &mut gpui::TestAppContext,
        reply: impl Fn(&str) -> serde_json::Value + Send + Sync + 'static,
    ) -> (
        Entity<AppState>,
        Entity<Pickers>,
        Arc<ScriptedRpc>,
        Arc<Mutex<Vec<serde_json::Value>>>,
    ) {
        let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let rpc = ScriptedRpc::new({
            let seen = seen.clone();
            let reply = Arc::new(reply);
            move |method, params| {
                let (seen, reply) = (seen.clone(), reply.clone());
                async move {
                    if method != methods::LIST_MODELS {
                        return Ok(RpcReply::Value(serde_json::json!({})));
                    }
                    let account = params["account"].as_str().unwrap_or(OWN).to_owned();
                    seen.lock().unwrap().push(params);
                    Ok(RpcReply::Value(reply(&account)))
                }
            }
        });
        let client = rpc.client();
        let (state, pickers) = cx.update(|cx| {
            cx.set_global(Theme::dark());
            sign_in(accounts(OWN), cx);
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("local".into());
                state.set_test_engine(EngineHandle::from_test_client(client));
                state
            });
            let pickers = cx.new(|cx| {
                let mut pickers = Pickers::new(state.clone(), cx);
                pickers.defaults = ComposerDefaults::default();
                pickers.config.harness = Some(HarnessId::Codex);
                pickers.config.model = Some("plus".into());
                pickers
            });
            (state, pickers)
        });
        (state, pickers, rpc, seen)
    }

    fn list(account: &str, models: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "models": models.iter().map(|id| model(id)).collect::<Vec<_>>(),
            "account": account,
        })
    }

    /// The person's plan has both models, the workspace one.
    fn by_account(account: &str) -> serde_json::Value {
        match account {
            WORK => list(WORK, &["team"]),
            _ => list(OWN, &["plus", "team"]),
        }
    }

    #[gpui::test]
    fn another_account_brings_its_own_list_and_its_own_default(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (_state, pickers, rpc, seen) = composer(cx, by_account);
        cx.update(|cx| {
            pickers.update(cx, |pickers, cx| {
                pickers.ensure_models(HarnessId::Codex, false, cx);
                pickers.sync_account_models(cx);
            })
        });
        rpc.settle(cx, &runtime, |cx| {
            pickers.read_with(cx, |pickers, _| ids(pickers) == ["plus", "team"])
        });
        assert_eq!(seen.lock().unwrap()[0]["account"], OWN);

        cx.update(|cx| pickers.update(cx, |pickers, cx| pickers.pick_account(WORK.into(), cx)));
        // Not the last account's rows while the new one's are on their way.
        cx.update(|cx| {
            let pickers = pickers.read(cx);
            assert!(ids(pickers).is_empty());
            assert_eq!(pickers.model_name(cx), ModelName::Named("PLUS".into()));
        });
        rpc.settle(cx, &runtime, |cx| {
            pickers.read_with(cx, |pickers, _| ids(pickers) == ["team"])
        });
        cx.run_until_parked();
        {
            let seen = seen.lock().unwrap();
            let asked = seen.last().unwrap();
            assert_eq!(asked["account"], WORK);
            // Not the list the computer saved for it some time ago.
            assert_eq!(asked["revalidate"], true);
        }
        cx.update(|cx| {
            pickers.read_with(cx, |pickers, cx| {
                // Its model isn't there: the default stands in, and says so.
                let resolved = pickers.resolved(cx);
                assert_eq!(resolved.model.as_deref(), Some("team"));
                assert_eq!(resolved.account.as_deref(), Some(WORK));
                assert_eq!(pickers.model_name(cx), ModelName::Named("TEAM".into()));
                let (note, _) = pickers.missing_model_note(cx).unwrap();
                assert_eq!(note, "PLUS isn’t on this account");
            });
            let toasts = crate::toast::messages(cx);
            assert_eq!(
                toasts,
                ["PLUS isn’t on this session’s account. Using TEAM."]
            );
        });

        // Back on the first account: its list at once, and the model picked.
        cx.update(|cx| {
            pickers.update(cx, |pickers, cx| {
                pickers.pick_account(String::new(), cx);
                assert_eq!(ids(pickers), ["plus", "team"]);
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("plus"));
                assert!(pickers.missing_model_note(cx).is_none());
            })
        });
    }

    #[gpui::test]
    fn a_switch_in_settings_swaps_the_list_and_drops_the_late_answer(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (_state, pickers, _rpc, _seen) = composer(cx, by_account);
        cx.update(|cx| {
            pickers.update(cx, |pickers, cx| {
                pickers.models.insert(HarnessId::Codex, Loadable::Loading);
                pickers.sync_account_models(cx);
            });
            let asked = pickers.read(cx).account_models.swaps(HarnessId::Codex);
            sign_in(accounts(WORK), cx);
            pickers.update(cx, |pickers, cx| {
                pickers.sync_account_models(cx);
                let late = read_reply(HarnessId::Codex, by_account(OWN));
                pickers.land_account_models(HarnessId::Codex, asked, late, cx);
                assert!(ids(pickers).is_empty(), "the other account's rows");
                let swaps = pickers.account_models.swaps(HarnessId::Codex);
                assert_ne!(swaps, asked);
                let own = read_reply(HarnessId::Codex, by_account(WORK));
                pickers.land_account_models(HarnessId::Codex, swaps, own, cx);
                assert_eq!(ids(pickers), ["team"]);
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("team"));
            });
        });
        // Someone else signed in under the same id: another account.
        cx.update(|cx| {
            let mut snapshot = accounts(WORK);
            snapshot.accounts[1].email = Some("new@example.com".into());
            sign_in(snapshot, cx);
            pickers.update(cx, |pickers, cx| {
                pickers.sync_account_models(cx);
                assert!(ids(pickers).is_empty());
            });
        });
    }

    #[gpui::test]
    fn a_saved_session_keeps_what_it_is_sent_on(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (state, pickers, _rpc, _seen) = composer(cx, by_account);
        cx.update(|cx| {
            state.update(cx, |state, _| {
                state.chats.push(
                    serde_json::from_value(serde_json::json!({
                        "id": "chat", "deviceId": "local", "archived": false,
                        "createdAt": "2026-12-01T00:00:00Z",
                        "config": {
                            "harness": "codex", "model": "plus", "account": WORK,
                            "reasoning": "high", "sandbox": "workspace-write",
                            "modelOptions": {"serviceTier": "fast"},
                        },
                    }))
                    .unwrap(),
                );
                state.selected_chat = Some("chat".into());
            });
            pickers.update(cx, |pickers, cx| {
                pickers.config.model = None;
                for account in [OWN, WORK] {
                    let loaded = read_reply(HarnessId::Codex, by_account(account));
                    pickers.remember_list(HarnessId::Codex, &loaded, cx);
                }
                pickers
                    .models
                    .insert(HarnessId::Codex, Loadable::Ready(vec![model("team")]));
                pickers.sync_account_models(cx);
                let resolved = pickers.resolved(cx);
                assert_eq!(resolved.model.as_deref(), Some("team"));
                // Picked for the other model, which had a fast tier.
                assert!(resolved.model_options.is_empty());
                pickers.keep_stand_in_model(cx);
            });
            let chat = state.read(cx).selected_chat_row().unwrap();
            let config = chat.config.as_ref().unwrap();
            assert_eq!(config.model.as_deref(), Some("team"));
            assert_eq!(config.account.as_deref(), Some(WORK));
        });
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(crate::toast::messages(cx).len(), 1));
    }

    #[gpui::test]
    fn back_on_its_account_the_model_has_its_effort_and_options(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (state, pickers, _rpc, _seen) = composer(cx, by_account);
        cx.update(|cx| {
            state.update(cx, |state, _| {
                state.chats.push(
                    serde_json::from_value(serde_json::json!({
                        "id": "chat", "deviceId": "local", "archived": false,
                        "createdAt": "2026-12-01T00:00:00Z",
                        "config": {
                            "harness": "codex", "model": "plus", "account": WORK,
                            "reasoning": "xhigh", "sandbox": "workspace-write",
                            "modelOptions": {"serviceTier": "fast"},
                        },
                    }))
                    .unwrap(),
                );
                state.selected_chat = Some("chat".into());
            });
            pickers.update(cx, |pickers, cx| {
                pickers.config.model = None;
                for account in [OWN, WORK] {
                    let loaded = read_reply(HarnessId::Codex, by_account(account));
                    pickers.remember_list(HarnessId::Codex, &loaded, cx);
                }
                pickers
                    .models
                    .insert(HarnessId::Codex, Loadable::Ready(vec![model("team")]));
                pickers.sync_account_models(cx);
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("team"));
                pickers.pick_account(OWN.into(), cx);
            });
            let chat = state.read(cx).selected_chat_row().unwrap();
            let config = chat.config.as_ref().unwrap();
            assert_eq!(config.model.as_deref(), Some("plus"));
            assert_eq!(config.account.as_deref(), Some(OWN));
            assert_eq!(config.reasoning, Some(ReasoningLevel::XHigh));
            assert_eq!(config.model_options["serviceTier"], "fast");
        });
    }

    #[gpui::test]
    fn only_a_list_known_to_be_the_accounts_replaces_a_model(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (_state, pickers, _rpc, _seen) = composer(cx, by_account);
        cx.update(|cx| {
            pickers.update(cx, |pickers, cx| {
                let own = read_reply(HarnessId::Codex, by_account(OWN));
                pickers.remember_list(HarnessId::Codex, &own, cx);
                pickers.config.account = Some((HarnessId::Codex, WORK.into()));
                pickers.models.insert(HarnessId::Codex, Loadable::Loading);
                pickers.sync_account_models(cx);
                let swaps = pickers.account_models.swaps(HarnessId::Codex);
                // An older host: a bare list, of its own login.
                let old = read_reply(HarnessId::Codex, serde_json::json!([model("team")]));
                pickers.land_account_models(HarnessId::Codex, swaps, old, cx);
                assert_eq!(ids(pickers), ["team"]);
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("plus"));
                // The agent couldn't be asked: rows and a note, or the rows
                // there were.
                let mut usual = list(WORK, &["team", "old"]);
                usual["fallback"] = true.into();
                let usual = read_reply(HarnessId::Codex, usual);
                pickers.models.insert(HarnessId::Codex, Loadable::Loading);
                pickers.land_account_models(HarnessId::Codex, swaps, usual, cx);
                assert_eq!(ids(pickers), ["team", "old"]);
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("plus"));
                assert_eq!(
                    pickers.model_refresh_errors[&HarnessId::Codex],
                    USUAL_MODELS
                );
                // Its own list: a model nobody here has stays as it is.
                let real = read_reply(HarnessId::Codex, by_account(WORK));
                pickers.land_account_models(HarnessId::Codex, swaps, real, cx);
                assert!(!pickers.model_refresh_errors.contains_key(&HarnessId::Codex));
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("team"));
                pickers.config.model = Some("custom".into());
                assert_eq!(pickers.resolved(cx).model.as_deref(), Some("custom"));
                assert!(pickers.missing_model_note(cx).is_none());
            });
        });
    }

    #[gpui::test]
    fn a_model_only_another_account_has_is_looked_for_there(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        let (_state, pickers, rpc, seen) = composer(cx, by_account);
        // A start on the work account: the other list never loaded here.
        cx.update(|cx| {
            pickers.update(cx, |pickers, cx| {
                pickers.config.account = Some((HarnessId::Codex, WORK.into()));
                pickers.ensure_models(HarnessId::Codex, false, cx);
                pickers.sync_account_models(cx);
            })
        });
        rpc.settle(cx, &runtime, |cx| {
            cx.update(|cx| pickers.read(cx).missing_model_note(cx).is_some())
        });
        let asked: Vec<_> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|params| params["account"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(asked, [WORK, OWN]);
    }
}
