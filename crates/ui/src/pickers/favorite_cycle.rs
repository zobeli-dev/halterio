//! Step the composer through the starred models without opening the picker
//! (`NextModel` / `PrevModel`, Mod+Shift+. and Mod+Shift+, by default),
//! wrapping around. A session whose agent can't change right now steps
//! through its own agent's stars only. With no stars it does nothing.
//!
//! Picking a model, by click or by this shortcut, brings back the effort and
//! options last used with it ([`ComposerDefaults::reasoning_by_model`],
//! `model_options_by_model`): on the new-session canvas that already held,
//! and for an existing session [`Pickers::remembered_for_model`] now applies
//! it too. Effort and option picks in a session are remembered per model as
//! well, so the memory follows the model wherever it was last tuned.

use super::*;
use crate::settings::composer::{FavoriteModel, ModelOptions};

/// The star after (or before) `current` in starring order, wrapping around.
/// When `current` isn't starred: the first star going forward, the last
/// going back.
pub(crate) fn next_favorite<'a>(
    favorites: &'a [FavoriteModel],
    current: Option<(HarnessId, &str)>,
    forward: bool,
) -> Option<&'a FavoriteModel> {
    let count = favorites.len();
    if count == 0 {
        return None;
    }
    let at = current.and_then(|(harness, model)| {
        favorites
            .iter()
            .position(|f| f.harness == harness && f.model == model)
    });
    let next = match (at, forward) {
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    };
    favorites.get(next)
}

impl Pickers {
    /// Move to the next (`forward`) or previous starred model. `false` when
    /// there was nothing to move to.
    pub fn cycle_favorite_model(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.title.is_some() {
            return false;
        }
        // Stars may have been added from another picker since.
        self.reload_defaults();
        let effective = self.effective_harness(cx);
        let favorites: Vec<FavoriteModel> = if self.harness_locked(cx) {
            self.defaults
                .favorites
                .iter()
                .filter(|f| Some(f.harness) == effective)
                .cloned()
                .collect()
        } else {
            self.defaults.favorites.clone()
        };
        let current = effective.zip(self.effective_model_id(cx));
        let Some(next) = next_favorite(&favorites, current, forward).cloned() else {
            return false;
        };
        if current == Some((next.harness, next.model.as_str())) {
            return false;
        }
        if effective != Some(next.harness) {
            self.pick_harness(next.harness, cx);
        }
        self.pick_model(next.model, cx);
        self.active = self.selected_model_index(cx);
        true
    }

    /// What `model` was last run at: its effort and option picks, if any were
    /// remembered for it.
    pub(super) fn remembered_for_model(
        &self,
        harness: HarnessId,
        model: &str,
    ) -> (Option<ReasoningLevel>, Option<ModelOptions>) {
        (
            self.defaults
                .reasoning_by_model
                .get(&harness)
                .and_then(|models| models.get(model))
                .copied(),
            self.defaults.model_options_for(harness, model).cloned(),
        )
    }

    /// A session switching to `next`: remember the effort the current model
    /// ran at here, so cycling back finds it as it was left.
    pub(super) fn remember_leaving_model(&mut self, next: &str, cx: &App) {
        let resolved = self.resolved(cx);
        let (Some(harness), Some(model), Some(level)) =
            (resolved.harness, resolved.model, resolved.reasoning)
        else {
            return;
        };
        if model == next {
            return;
        }
        self.reload_defaults();
        self.defaults
            .reasoning_by_model
            .entry(harness)
            .or_default()
            .insert(model, level);
        self.save_defaults();
    }

    /// An effort picked in a session: remember it for the session's model
    /// (not as the canvas's fallback for every model).
    pub(super) fn remember_session_reasoning(&mut self, level: ReasoningLevel, cx: &App) {
        let (Some(harness), Some(model)) = (
            self.effective_harness(cx),
            self.effective_model_id(cx).map(str::to_owned),
        ) else {
            return;
        };
        self.reload_defaults();
        self.defaults
            .reasoning_by_model
            .entry(harness)
            .or_default()
            .insert(model, level);
        self.save_defaults();
    }

    /// An option picked in a session: remember the session model's picks,
    /// validated against its catalog row like the canvas's.
    pub(super) fn remember_session_option(
        &mut self,
        option_id: &str,
        choice_id: &str,
        default: bool,
        cx: &App,
    ) {
        let Some(harness) = self.effective_harness(cx) else {
            return;
        };
        let Some(model) = self
            .selected_model(cx)
            .filter(|m| m.options.iter().any(|o| o.id == option_id))
            .map(|m| m.id.clone())
        else {
            return;
        };
        self.reload_defaults();
        let options = self.defaults.model_options_mut(harness, &model);
        if default {
            options.remove(option_id);
        } else {
            options.insert(
                option_id.to_string(),
                serde_json::Value::String(choice_id.to_string()),
            );
        }
        self.save_defaults();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            label: id.into(),
            description: None,
            reasoning_levels: vec![ReasoningLevel::Low, ReasoningLevel::High],
            options: Vec::new(),
        }
    }

    /// A saved session on Claude Opus at High whose computer can't switch
    /// agents, with three stars across two agents.
    fn session(cx: &mut App) -> Entity<Pickers> {
        let parent = cx.new(|_| AppState::new());
        let chat = serde_json::from_value(serde_json::json!({
            "id": "side", "parentChatId": "main", "deviceId": "local",
            "cwd": "/tmp/main", "branch": "main", "archived": false,
            "createdAt": chrono::Utc::now(),
            "config": {
                "harness": "claude-code", "model": "opus", "reasoning": "high",
                "modelOptions": {}, "sandbox": "read-only"
            }
        }))
        .unwrap();
        let state = cx.new(|cx| AppState::side_chat_state(&parent, chat, false, cx));
        let pickers = cx.new(|cx| Pickers::new(state, cx));
        pickers.update(cx, |pickers, _| {
            pickers.models.insert(
                HarnessId::ClaudeCode,
                Loadable::Ready(vec![model("opus"), model("haiku")]),
            );
            pickers.defaults.favorites = vec![
                star(HarnessId::ClaudeCode, "opus"),
                star(HarnessId::Codex, "gpt"),
                star(HarnessId::ClaudeCode, "haiku"),
            ];
            pickers.defaults.remember_reasoning(
                HarnessId::ClaudeCode,
                Some("haiku"),
                ReasoningLevel::Low,
            );
        });
        pickers
    }

    #[gpui::test]
    fn a_session_cycles_its_own_agent_s_stars_and_each_keeps_its_effort(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let pickers = session(cx);
            pickers.update(cx, |pickers, cx| {
                let now = |pickers: &Pickers, cx: &App| {
                    let resolved = pickers.resolved(cx);
                    (resolved.model.unwrap(), resolved.reasoning.unwrap())
                };
                assert!(pickers.harness_locked(cx));
                // Codex's star is skipped: this session can't change agent.
                assert!(pickers.cycle_favorite_model(true, cx));
                assert_eq!(now(pickers, cx), ("haiku".into(), ReasoningLevel::Low));
                assert!(pickers.cycle_favorite_model(true, cx), "wraps");
                assert_eq!(
                    now(pickers, cx),
                    ("opus".into(), ReasoningLevel::High),
                    "Opus kept the effort it was left at"
                );
                assert!(pickers.cycle_favorite_model(false, cx));
                assert_eq!(now(pickers, cx), ("haiku".into(), ReasoningLevel::Low));

                // An effort picked in the session is remembered for its model.
                pickers.pick_reasoning(ReasoningLevel::High, cx);
                pickers.cycle_favorite_model(true, cx);
                pickers.cycle_favorite_model(true, cx);
                assert_eq!(now(pickers, cx), ("haiku".into(), ReasoningLevel::High));

                pickers.defaults.favorites.clear();
                assert!(!pickers.cycle_favorite_model(true, cx), "no stars");
                assert_eq!(now(pickers, cx).0, "haiku");
            });
        });
    }

    fn star(harness: HarnessId, model: &str) -> FavoriteModel {
        FavoriteModel {
            harness,
            model: model.into(),
        }
    }

    #[test]
    fn the_shortcuts_are_free_rebindable_and_default_in_older_files() {
        use crate::settings::{KeymapConfig, ShortcutId};
        let keymap: KeymapConfig = serde_json::from_str(r#"{"openModelPicker": "mod-/"}"#).unwrap();
        assert_eq!(keymap.get(ShortcutId::NextModel), "mod-shift-.");
        assert_eq!(keymap.get(ShortcutId::PrevModel), "mod-shift-,");
        for mac in [true, false] {
            for id in [ShortcutId::NextModel, ShortcutId::PrevModel] {
                let combo = id.default_combo_on(mac);
                let taken: Vec<_> = ShortcutId::ALL
                    .iter()
                    .filter(|other| **other != id && other.default_combo_on(mac) == combo)
                    .collect();
                assert!(taken.is_empty(), "{combo} is also {taken:?}");
                // Not the fixed ones either: Settings, the palette.
                assert!(!["mod-,", "mod-k"].contains(&combo));
            }
        }
        let mut keymap = KeymapConfig::default();
        keymap.set(ShortcutId::NextModel, "mod-alt-m".into());
        assert_eq!(keymap.get(ShortcutId::NextModel), "mod-alt-m");
    }

    #[test]
    fn cycling_follows_starring_order_and_wraps() {
        let stars = [
            star(HarnessId::ClaudeCode, "opus"),
            star(HarnessId::Codex, "gpt"),
            star(HarnessId::ClaudeCode, "haiku"),
        ];
        let at = |harness, model| Some((harness, model));
        let next = |current, forward| {
            next_favorite(&stars, current, forward).map(|f| (f.harness, f.model.as_str()))
        };
        assert_eq!(
            next(at(HarnessId::ClaudeCode, "opus"), true),
            Some((HarnessId::Codex, "gpt"))
        );
        assert_eq!(
            next(at(HarnessId::ClaudeCode, "haiku"), true),
            Some((HarnessId::ClaudeCode, "opus")),
            "wraps forward"
        );
        assert_eq!(
            next(at(HarnessId::ClaudeCode, "opus"), false),
            Some((HarnessId::ClaudeCode, "haiku")),
            "wraps back"
        );
        // Same id under another agent is another star.
        assert_eq!(
            next(at(HarnessId::Codex, "opus"), true),
            Some((HarnessId::ClaudeCode, "opus"))
        );
        assert_eq!(next(None, false), Some((HarnessId::ClaudeCode, "haiku")));
        assert_eq!(next_favorite(&[], None, true), None, "no stars, no move");
    }
}
