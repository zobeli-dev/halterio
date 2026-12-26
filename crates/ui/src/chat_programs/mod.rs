//! A session's programs (DAN-113): the dev servers, `docker compose up`s and
//! watchers its agent starts with `terminal_run`. Each runs in a managed
//! terminal on the session's host, tied to the session, so it shows here as
//! one of the session's terminal tabs instead of a window outside Halterio.
//!
//! - [`model`]: the words and the matching, pure and tested without a window.
//! - [`ProgramsStore`] (in [`AppState::chat_programs`]): each watched
//!   session's latest snapshot, which failures were looked at, which Stops
//!   are on their way. One watcher writes it (`shell/chat_programs.rs`,
//!   `WatchChatPrograms`); the line, the tabs, the titlebar toggle and the
//!   transcript read it.
//! - [`line`]: the quiet line above the composer.
//! - [`widgets`]: the state dot, the small Stop/Show button, the tooltip.
//!
//! The tabs are in the bottom terminal drawer (`terminal/panel/programs.rs`
//! adopts them); the transcript rows of the agent's calls are in
//! `transcript/program_card.rs`.

pub mod line;
pub mod model;
pub mod widgets;

use std::collections::{HashMap, HashSet};

use gpui::{App, Entity};
use halterio_proto::{ChatProgram, ChatProgramsSnapshot};
use halterio_rpc::methods;

use crate::state::AppState;

/// The programs of the sessions the app follows. Memory only: what was
/// looked at starts over with the app, and a program that had already
/// ended when the app first learned of it counts as looked at, so old
/// failures don't shout after a restart.
#[derive(Debug, Default)]
pub struct ProgramsStore {
    /// Per chat id, oldest first as the host sends them.
    snapshots: HashMap<String, Vec<ChatProgram>>,
    /// Every terminal id ever seen.
    known: HashSet<String>,
    /// Failed programs the person has seen (their tab shown, or Show).
    looked_at: HashSet<String>,
    /// Programs whose Stop is on its way.
    stopping: HashSet<String>,
    /// Programs the person stopped from here (their tab says "Stopped"
    /// even when the stream's end beats the record).
    stopped_here: HashSet<String>,
}

impl ProgramsStore {
    /// `chat_id`'s programs, oldest first; empty when not followed.
    pub fn programs(&self, chat_id: &str) -> &[ChatProgram] {
        self.snapshots
            .get(chat_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Whether the store holds a snapshot of `chat_id`.
    pub fn has(&self, chat_id: &str) -> bool {
        self.snapshots.contains_key(chat_id)
    }

    /// Store a snapshot; whether anything changed.
    pub fn apply(&mut self, chat_id: &str, snapshot: ChatProgramsSnapshot) -> bool {
        for program in &snapshot.programs {
            if self.known.insert(program.terminal_id.clone()) && !program.is_running() {
                self.looked_at.insert(program.terminal_id.clone());
            }
            if !program.is_running() {
                self.stopping.remove(&program.terminal_id);
            }
        }
        if self.snapshots.get(chat_id) == Some(&snapshot.programs) {
            return false;
        }
        self.snapshots.insert(chat_id.to_owned(), snapshot.programs);
        true
    }

    /// One program as `StopChatProgram` answered it, ahead of the next
    /// snapshot.
    pub fn update_program(&mut self, program: ChatProgram) {
        if !program.is_running() {
            self.stopping.remove(&program.terminal_id);
        }
        if let Some(slot) = self
            .snapshots
            .get_mut(&program.chat_id)
            .and_then(|programs| {
                programs
                    .iter_mut()
                    .find(|p| p.terminal_id == program.terminal_id)
            })
        {
            *slot = program;
        }
    }

    /// The program in terminal `terminal_id`, in any followed session.
    pub fn find(&self, terminal_id: &str) -> Option<&ChatProgram> {
        self.snapshots
            .values()
            .flatten()
            .find(|p| p.terminal_id == terminal_id)
    }

    pub fn any_running(&self, chat_id: &str) -> bool {
        self.programs(chat_id).iter().any(ChatProgram::is_running)
    }

    /// Sessions with a program running.
    pub fn running_chats(&self) -> impl Iterator<Item = &str> {
        self.snapshots
            .iter()
            .filter(|(_, programs)| programs.iter().any(ChatProgram::is_running))
            .map(|(chat, _)| chat.as_str())
    }

    pub fn looked_at(&self) -> &HashSet<String> {
        &self.looked_at
    }

    /// The person saw `terminal_id`'s failure; whether that is news.
    pub fn mark_looked_at(&mut self, terminal_id: &str) -> bool {
        self.looked_at.insert(terminal_id.to_owned())
    }

    pub fn is_stopping(&self, terminal_id: &str) -> bool {
        self.stopping.contains(terminal_id)
    }

    pub fn stopped_here(&self, terminal_id: &str) -> bool {
        self.stopped_here.contains(terminal_id)
    }
}

impl AppState {
    /// The selected session's programs, oldest first (none on the canvas).
    pub fn selected_chat_programs(&self) -> &[ChatProgram] {
        match self.selected_chat_row() {
            Some(chat) => self.chat_programs.programs(&chat.id),
            None => &[],
        }
    }
}

/// End a program (and what it started) on its session's host; its tab and
/// output stay. While the call is out its Stop buttons are disabled; a
/// failure is a toast.
pub fn stop_program(state: &Entity<AppState>, chat_id: &str, terminal_id: &str, cx: &mut App) {
    let (engine, target) = {
        let state = state.read(cx);
        (
            state.engine().cloned(),
            state.terminal_target_device(chat_id),
        )
    };
    let Some(engine) = engine else {
        crate::user_error::toast_engine_unavailable(state, cx);
        return;
    };
    let terminal_id = terminal_id.to_owned();
    let started = state.update(cx, |state, cx| {
        let store = &mut state.chat_programs;
        if !store.stopping.insert(terminal_id.clone()) {
            return false;
        }
        store.stopped_here.insert(terminal_id.clone());
        cx.notify();
        true
    });
    if !started {
        return;
    }
    let state = state.clone();
    cx.spawn(async move |cx| {
        let result = engine
            .client()
            .call_as::<ChatProgram>(
                methods::STOP_CHAT_PROGRAM,
                stop_params(&terminal_id, target.as_deref()),
            )
            .await;
        state.update(cx, |state, cx| {
            let store = &mut state.chat_programs;
            store.stopping.remove(&terminal_id);
            match result {
                Ok(program) => store.update_program(program),
                Err(error) => {
                    store.stopped_here.remove(&terminal_id);
                    crate::toast::error(cx, crate::user_error::rpc("stop the program", &error));
                }
            }
            cx.notify();
        });
    })
    .detach();
}

/// `StopChatProgram`'s params, with the session's host when it isn't this
/// computer.
pub fn stop_params(terminal_id: &str, target_device_id: Option<&str>) -> serde_json::Value {
    let mut params = serde_json::json!({ "terminalId": terminal_id });
    if let Some(target) = target_device_id {
        params["targetDeviceId"] = target.into();
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::ChatProgramState;

    fn program(id: &str, state: ChatProgramState, exit_code: Option<i32>) -> ChatProgram {
        ChatProgram {
            terminal_id: id.into(),
            chat_id: "chat".into(),
            name: id.into(),
            command: "pnpm dev".into(),
            cwd: "/w".into(),
            shell: "zsh".into(),
            state,
            exit_code,
            started_at: 1,
            ended_at: None,
        }
    }

    fn snapshot(programs: Vec<ChatProgram>) -> ChatProgramsSnapshot {
        ChatProgramsSnapshot { programs }
    }

    #[test]
    fn programs_that_had_ended_before_the_app_knew_them_count_as_looked_at() {
        let mut store = ProgramsStore::default();
        assert!(store.apply(
            "chat",
            snapshot(vec![
                program("old-fail", ChatProgramState::Exited, Some(1)),
                program("run", ChatProgramState::Running, None),
            ])
        ));
        assert!(store.looked_at().contains("old-fail"));
        assert!(!store.looked_at().contains("run"));
        // It fails later, while the app watches: unseen.
        store.apply(
            "chat",
            snapshot(vec![
                program("old-fail", ChatProgramState::Exited, Some(1)),
                program("run", ChatProgramState::Exited, Some(1)),
            ]),
        );
        assert!(!store.looked_at().contains("run"));
        assert!(store.mark_looked_at("run"));
        assert!(!store.mark_looked_at("run"));
        // The same snapshot again changes nothing.
        assert!(!store.apply("chat", snapshot(store.programs("chat").to_vec())));
    }

    #[test]
    fn running_chats_and_updates() {
        let mut store = ProgramsStore::default();
        store.apply(
            "a",
            snapshot(vec![program("t1", ChatProgramState::Running, None)]),
        );
        store.apply(
            "b",
            snapshot(vec![program("t2", ChatProgramState::Stopped, None)]),
        );
        assert!(store.any_running("a"));
        assert!(!store.any_running("b"));
        assert!(!store.any_running("c"));
        assert_eq!(store.running_chats().collect::<Vec<_>>(), ["a"]);
        store.stopping.insert("t1".into());
        let mut stopped = program("t1", ChatProgramState::Stopped, None);
        stopped.chat_id = "a".into();
        store.update_program(stopped);
        assert!(!store.is_stopping("t1"));
        assert!(!store.any_running("a"));
        assert_eq!(store.find("t2").unwrap().state, ChatProgramState::Stopped);
    }

    /// Stop goes to the session's host, keeps the button disabled while it
    /// is out, and takes the answer ahead of the next snapshot.
    #[gpui::test]
    fn stop_calls_the_sessions_host(cx: &mut gpui::TestAppContext) {
        use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
        use std::sync::{Arc, Mutex};

        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let seen: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Default::default();
        let calls = seen.clone();
        let rpc = ScriptedRpc::new(move |method, params| {
            calls.lock().unwrap().push((method, params.clone()));
            async move {
                let mut stopped = program("term-1", ChatProgramState::Stopped, None);
                stopped.chat_id = "remote".into();
                Ok(halterio_rpc::RpcReply::Value(
                    serde_json::to_value(stopped).unwrap(),
                ))
            }
        });
        let state = cx.update(|cx| {
            let state = fixture::state(cx, Some(rpc.client()));
            state.update(cx, |state, _| {
                state.local_device_id = Some("laptop".into());
                state.chats = ["remote", "here"]
                    .into_iter()
                    .zip(["studio", "laptop"])
                    .map(|(id, device)| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "title": id, "deviceId": device, "archived": false,
                            "createdAt": chrono::Utc::now(),
                        }))
                        .unwrap()
                    })
                    .collect();
                let mut running = program("term-1", ChatProgramState::Running, None);
                running.chat_id = "remote".into();
                state.chat_programs.apply("remote", snapshot(vec![running]));
            });
            stop_program(&state, "remote", "term-1", cx);
            stop_program(&state, "remote", "term-1", cx);
            assert!(state.read(cx).chat_programs.is_stopping("term-1"));
            state
        });
        rpc.settle(cx, &runtime, |cx| {
            cx.update(|cx| !state.read(cx).chat_programs.is_stopping("term-1"))
        });
        let seen = seen.lock().unwrap().clone();
        // Once, though pressed twice, at the session's host.
        assert_eq!(
            seen,
            [(
                methods::STOP_CHAT_PROGRAM.to_string(),
                serde_json::json!({ "terminalId": "term-1", "targetDeviceId": "studio" })
            )]
        );
        cx.update(|cx| {
            let store = &state.read(cx).chat_programs;
            assert!(!store.any_running("remote"));
            assert!(store.stopped_here("term-1"));
        });
    }

    #[gpui::test]
    fn a_failed_stop_is_a_toast(cx: &mut gpui::TestAppContext) {
        use crate::pull_request_test_support::{self as fixture, ScriptedRpc};

        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let rpc = ScriptedRpc::new(|_, _| async move {
            Err(halterio_rpc::RpcError::Failed("Terminal not found".into()))
        });
        let state = cx.update(|cx| {
            let state = fixture::state(cx, Some(rpc.client()));
            stop_program(&state, "chat", "term-1", cx);
            state
        });
        rpc.settle(cx, &runtime, |cx| {
            cx.update(|cx| !state.read(cx).chat_programs.is_stopping("term-1"))
        });
        cx.update(|cx| {
            let toasts = crate::toast::messages(cx);
            assert_eq!(toasts.len(), 1, "{toasts:?}");
            assert!(
                toasts[0].starts_with("Couldn\u{2019}t stop the program"),
                "{toasts:?}"
            );
            assert!(!state.read(cx).chat_programs.stopped_here("term-1"));
        });
    }

    #[test]
    fn stop_params_name_the_host() {
        assert_eq!(
            stop_params("term-1", None),
            serde_json::json!({ "terminalId": "term-1" })
        );
        assert_eq!(
            stop_params("term-1", Some("studio")),
            serde_json::json!({ "terminalId": "term-1", "targetDeviceId": "studio" })
        );
    }
}
