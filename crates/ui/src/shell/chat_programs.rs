//! Following a session's programs (DAN-113, `crate::chat_programs`): one
//! `WatchChatPrograms` stream per followed session, on the session's host,
//! writing [`AppState::chat_programs`] and handing each snapshot to the
//! bottom drawer, which adopts new programs as tabs.
//!
//! The selected session is always followed; so is any session with a
//! program running, so its tabs' states stay current after switching away.
//! A stream that fails (an older engine that doesn't know the method, a
//! device offline) or ends is opened again after 2 s, doubling to a minute,
//! and changes nothing meanwhile: an older host just has no programs.
//!
//! Also here: opening the drawer on a program's tab (the line's click, the
//! transcript row's Show) and the titlebar toggle's dot.

use std::collections::{HashMap, HashSet};

#[cfg(any(test, feature = "ui-fixture"))]
use halterio_proto::ChatProgram;
use halterio_proto::ChatProgramsSnapshot;

use super::*;

/// The wait before opening a failed or ended stream again.
pub(super) fn retry_delay(attempt: u32) -> Duration {
    Duration::from_secs((2u64 << attempt.min(5)).min(60))
}

/// `WatchChatPrograms`' params, with the session's host when it isn't
/// this computer.
pub(super) fn watch_params(chat_id: &str, target: Option<&str>) -> serde_json::Value {
    let mut params = serde_json::json!({ "chatId": chat_id });
    if let Some(target) = target {
        params["targetDeviceId"] = target.into();
    }
    params
}

#[derive(Default)]
pub(super) struct ProgramWatches {
    /// Per chat id, its stream; dropping it ends the watch.
    watches: HashMap<String, Task<()>>,
    /// Fixtures inject the snapshots: nothing is watched.
    injected: bool,
}

impl Shell {
    /// Follow the selected session and the ones with a program running;
    /// let the rest go. Cheap when nothing changed (every state change
    /// calls it).
    pub(super) fn sync_program_watches(&mut self, cx: &mut Context<Self>) {
        if self.chat_programs.injected {
            return;
        }
        let wanted: HashSet<String> = {
            let state = self.state.read(cx);
            // Engine still booting: the next state change retries.
            if state.engine().is_none() {
                return;
            }
            let mut wanted: HashSet<String> = state
                .chat_programs
                .running_chats()
                .map(str::to_owned)
                .collect();
            if let Some(chat) = state.selected_chat_row() {
                wanted.insert(chat.id.clone());
            }
            wanted.retain(|id| state.chats.iter().any(|chat| &chat.id == id));
            wanted
        };
        self.chat_programs
            .watches
            .retain(|chat, _| wanted.contains(chat));
        for chat in wanted {
            if !self.chat_programs.watches.contains_key(&chat) {
                let task = self.watch_chat_programs(chat.clone(), cx);
                self.chat_programs.watches.insert(chat, task);
            }
        }
    }

    fn watch_chat_programs(&mut self, chat_id: String, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut attempt: u32 = 0;
            loop {
                // The engine now attached, and the chat's host now: an
                // update replaces the connection, a chat may move.
                let Ok(call) = this.update(cx, |shell, cx| {
                    let state = shell.state.read(cx);
                    let engine = state.engine().cloned()?;
                    let target = state.terminal_target_device(&chat_id);
                    Some((engine, watch_params(&chat_id, target.as_deref())))
                }) else {
                    return;
                };
                if let Some((engine, params)) = call {
                    match engine
                        .client()
                        .subscribe(methods::WATCH_CHAT_PROGRAMS, params)
                        .await
                    {
                        Ok(mut rx) => {
                            while let Some(value) = rx.recv().await {
                                let snapshot =
                                    match serde_json::from_value::<ChatProgramsSnapshot>(value) {
                                        Ok(snapshot) => snapshot,
                                        Err(error) => {
                                            tracing::warn!(%error, "programs: malformed snapshot");
                                            continue;
                                        }
                                    };
                                attempt = 0;
                                let alive = this.update(cx, |shell, cx| {
                                    shell.apply_chat_programs(&chat_id, snapshot, cx)
                                });
                                if alive.is_err() {
                                    return;
                                }
                            }
                        }
                        // An older engine doesn't know the method: no
                        // programs, quietly.
                        Err(error) => {
                            tracing::debug!(%error, chat = %chat_id, "WatchChatPrograms failed")
                        }
                    }
                }
                cx.background_executor().timer(retry_delay(attempt)).await;
                attempt = attempt.saturating_add(1);
            }
        })
    }

    /// A snapshot of `chat_id`'s programs: into the store, and to the
    /// drawer's tabs.
    pub(super) fn apply_chat_programs(
        &mut self,
        chat_id: &str,
        snapshot: ChatProgramsSnapshot,
        cx: &mut Context<Self>,
    ) {
        let programs = snapshot.programs.clone();
        let changed = self.state.update(cx, |state, cx| {
            let changed = state.chat_programs.apply(chat_id, snapshot);
            if changed {
                cx.notify();
            }
            changed
        });
        // The tabs take every snapshot, changed here or not: Stop's own
        // answer may have updated the store first, and the tab must follow.
        let _ = changed;
        if programs.is_empty() && self.terminal.is_none() {
            return;
        }
        let target = self.state.read(cx).terminal_target_device(chat_id);
        let panel = self.terminal_panel(cx);
        panel.update(cx, |panel, cx| {
            panel.sync_programs(chat_id, &programs, target, cx)
        });
        cx.notify();
    }

    /// Open the drawer on a program's tab (the line's click, Show): only
    /// for the shown session, and it counts as looking at it.
    pub(super) fn show_chat_program(
        &mut self,
        chat_id: &str,
        terminal_id: &str,
        cx: &mut Context<Self>,
    ) {
        if chat_id != self.active_chat {
            return;
        }
        self.state.update(cx, |state, cx| {
            if state.chat_programs.mark_looked_at(terminal_id) {
                cx.notify();
            }
        });
        let panel = self.terminal_panel(cx);
        // Not adopted yet (the snapshot came before the drawer existed).
        if panel.read(cx).program_tab(chat_id, terminal_id).is_none() {
            let (programs, target) = {
                let state = self.state.read(cx);
                (
                    state.chat_programs.programs(chat_id).to_vec(),
                    state.terminal_target_device(chat_id),
                )
            };
            panel.update(cx, |panel, cx| {
                panel.sync_programs(chat_id, &programs, target, cx)
            });
        }
        if !self.terminal_open(cx) {
            let key = self.panel_key(cx);
            let from = self.terminal_geometry.get().height;
            self.panels
                .update(&key, |panels| panels.terminal_open = true);
            self.terminal_tween = Some(WidthTween::new(from, self.terminal_target(cx)));
            panel.update(cx, |panel, cx| panel.set_open(true, cx));
            self.terminal_tween_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(
                        RESIZE.total().mul_f32(motion::speed_scale()) + Duration::from_millis(30),
                    )
                    .await;
                this.update(cx, |shell, cx| {
                    shell.terminal_tween = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        panel.update(cx, |panel, cx| panel.select_program(terminal_id, cx));
        cx.notify();
    }

    /// The titlebar's drawer toggle gets a small busy dot: the shown
    /// session has a program running and its drawer is closed.
    pub(super) fn programs_toggle_dot(&self, cx: &App) -> bool {
        programs_dot(
            !self.active_chat.is_empty()
                && self
                    .state
                    .read(cx)
                    .chat_programs
                    .any_running(&self.active_chat),
            self.terminal_open(cx),
        )
    }

    /// Fixture hook: `chat_id`'s programs as if its host sent them, with
    /// no stream (and none opened later).
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_chat_programs(
        &mut self,
        chat_id: &str,
        programs: Vec<ChatProgram>,
        cx: &mut Context<Self>,
    ) {
        self.chat_programs.injected = true;
        self.chat_programs.watches.clear();
        self.apply_chat_programs(chat_id, ChatProgramsSnapshot { programs }, cx);
    }

    /// Fixture hook: the bottom drawer's panel.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_terminal_panel(&mut self, cx: &mut Context<Self>) -> Entity<TerminalPanel> {
        self.terminal_panel(cx)
    }

    /// Fixture hook: open the drawer on a program's tab, as Show does.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_show_program(
        &mut self,
        chat_id: &str,
        terminal_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.show_chat_program(chat_id, terminal_id, cx);
    }
}

/// The dot rule: something runs and the drawer is closed.
pub(super) fn programs_dot(running: bool, drawer_open: bool) -> bool {
    running && !drawer_open
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(id: &str, state: halterio_proto::ChatProgramState) -> ChatProgram {
        ChatProgram {
            terminal_id: id.into(),
            chat_id: "a".into(),
            name: id.into(),
            command: "pnpm dev".into(),
            cwd: "/w".into(),
            shell: "zsh".into(),
            state,
            exit_code: None,
            started_at: 1,
            ended_at: None,
        }
    }

    /// A snapshot adds the session's tabs without opening the drawer or
    /// moving focus; the toggle gets its dot until the drawer opens; Show
    /// opens the drawer on the program's tab.
    #[gpui::test]
    fn programs_arrive_quietly_and_show_opens_their_tab(cx: &mut gpui::TestAppContext) {
        use halterio_proto::ChatProgramState::{Running, Stopped};

        let (_dir, shell, cx) = super::super::panel_interaction_tests::setup(cx);
        shell.update(cx, |shell, cx| {
            shell.fixture_chat_programs(
                "a",
                vec![program("t1", Running), program("t2", Running)],
                cx,
            );
            let panel = shell.terminal.clone().expect("the drawer's panel");
            assert!(!shell.terminal_open(cx));
            assert!(!panel.read(cx).is_open());
            assert!(panel.read(cx).program_tab("a", "t1").is_some());
            assert!(panel.read(cx).program_tab("a", "t2").is_some());
            assert!(shell.programs_toggle_dot(cx));

            shell.show_chat_program("a", "t2", cx);
            assert!(shell.terminal_open(cx));
            assert!(panel.read(cx).is_open());
            assert!(!shell.programs_toggle_dot(cx));
            assert!(
                shell
                    .state
                    .read(cx)
                    .chat_programs
                    .looked_at()
                    .contains("t2")
            );
        });
        // Another session's Show does nothing here.
        shell.update(cx, |shell, cx| {
            shell.show_chat_program("b", "t9", cx);
            let key = shell.panel_key(cx);
            shell
                .panels
                .update(&key, |panels| panels.terminal_open = false);
            // Nothing runs any more: no dot behind the closed drawer.
            shell.fixture_chat_programs(
                "a",
                vec![program("t1", Stopped), program("t2", Stopped)],
                cx,
            );
            assert!(!shell.programs_toggle_dot(cx));
        });
    }

    #[test]
    fn retries_back_off_to_a_minute() {
        assert_eq!(retry_delay(0), Duration::from_secs(2));
        assert_eq!(retry_delay(1), Duration::from_secs(4));
        assert_eq!(retry_delay(4), Duration::from_secs(32));
        assert_eq!(retry_delay(5), Duration::from_secs(60));
        assert_eq!(retry_delay(u32::MAX), Duration::from_secs(60));
    }

    #[test]
    fn watch_params_name_the_host() {
        assert_eq!(
            watch_params("c", None),
            serde_json::json!({ "chatId": "c" })
        );
        assert_eq!(
            watch_params("c", Some("studio")),
            serde_json::json!({ "chatId": "c", "targetDeviceId": "studio" })
        );
    }

    #[test]
    fn the_toggle_dot_shows_only_while_something_runs_behind_a_closed_drawer() {
        assert!(programs_dot(true, false));
        assert!(!programs_dot(true, true));
        assert!(!programs_dot(false, false));
        assert!(!programs_dot(false, true));
    }
}
