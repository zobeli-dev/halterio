//! A session's programs as tabs of its bottom drawer (DAN-113,
//! `crate::chat_programs`): the shell's watcher hands each snapshot to
//! [`TerminalPanel::sync_programs`], which adds a tab for every program
//! that has none (quietly: the drawer doesn't open and focus stays where
//! it is), keeps the tabs' records current, and remembers the ones the
//! person closed so a later snapshot doesn't bring them back. A program
//! the host forgot keeps its tab and output as ended.
//!
//! A program tab has a state mark for its glyph and the program's name for
//! its title; hovering it says what runs where; with it active, the strip's
//! right end says who started it and when, with Stop while it runs. When
//! its terminal ends, its last line says how ("Ended · exit code 1 · 3 s",
//! "Stopped · 4 min") in place of the generic exit line.

use std::collections::HashSet;

use halterio_proto::ChatProgram;

use super::*;
use crate::chat_programs::{model, widgets};

/// How long a program tab whose terminal ended waits for the host's record
/// (exited or stopped) before it writes its last line from the exit code.
const END_LINE_WAIT: Duration = Duration::from_millis(1500);

/// How often the strip's "Started by the agent · 4 min" ticks.
const META_TICK: Duration = Duration::from_secs(15);

/// The program a tab shows.
pub(super) struct TabProgram {
    pub record: ChatProgram,
    /// The host no longer keeps it (forgotten, or closed elsewhere).
    pub gone: bool,
    /// Its terminal ended: with this exit code, when the stream said.
    pub ended: Option<Option<i32>>,
    /// Its last line is written.
    pub end_written: bool,
}

#[derive(Default)]
pub(super) struct PanelPrograms {
    /// Programs whose tab the person closed: never adopted again.
    closed: HashSet<String>,
    /// The strip's meta clock, while a running program's tab shows.
    tick: Option<Task<()>>,
    /// Per tab key, the wait for the record before the last line.
    end_waits: HashMap<u64, Task<()>>,
}

impl TerminalPanel {
    /// A snapshot of `chat`'s programs (oldest first) from its host:
    /// adopt the new ones as tabs, update the rest. `target`: the host when
    /// it isn't this computer.
    pub fn sync_programs(
        &mut self,
        chat: &str,
        programs: &[ChatProgram],
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self.chats.get_mut(chat) {
            for tab in &mut entry.tabs {
                let Some(program) = tab.program.as_mut() else {
                    continue;
                };
                match programs
                    .iter()
                    .find(|p| p.terminal_id == program.record.terminal_id)
                {
                    Some(record) => {
                        program.record = record.clone();
                        program.gone = false;
                    }
                    None => program.gone = true,
                }
            }
        }
        let before = self.chats.get(chat).map(|entry| entry.active);
        let mut adopted = false;
        for program in programs {
            if self.programs.closed.contains(&program.terminal_id)
                || self.program_tab(chat, &program.terminal_id).is_some()
            {
                continue;
            }
            self.adopt_program(chat, program, target.clone(), cx);
            adopted = true;
        }
        // Adding a tab selects it; an adopted one is selected only when the
        // session had no tab of its own.
        if adopted && let Some(entry) = self.chats.get_mut(chat) {
            entry.active = before.unwrap_or(0).min(entry.tabs.len().saturating_sub(1));
        }
        let keys: Vec<u64> = self
            .chats
            .get(chat)
            .map(|entry| entry.tabs.iter().map(|tab| tab.key).collect())
            .unwrap_or_default();
        for key in keys {
            self.write_program_end(chat, key, false, cx);
        }
        self.note_program_seen(cx);
        cx.notify();
    }

    /// The tab key showing terminal `terminal_id` in `chat`.
    pub fn program_tab(&self, chat: &str, terminal_id: &str) -> Option<u64> {
        self.chats.get(chat)?.tabs.iter().find_map(|tab| {
            (tab.terminal_id.as_deref() == Some(terminal_id)
                || tab
                    .program
                    .as_ref()
                    .is_some_and(|p| p.record.terminal_id == terminal_id))
            .then_some(tab.key)
        })
    }

    /// Make the program's tab the shown one of the selected session.
    pub fn select_program(&mut self, terminal_id: &str, cx: &mut Context<Self>) -> bool {
        let chat = self.selected_chat(cx);
        let Some(key) = self.program_tab(&chat, terminal_id) else {
            return false;
        };
        self.select_tab_by_key(key, cx);
        true
    }

    fn adopt_program(
        &mut self,
        chat: &str,
        program: &ChatProgram,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let key = self.reserve_tab_for_chat(chat.to_owned(), program.name.clone(), cx);
        if let Some(tab) = self.tab_mut(chat, key) {
            // Set now, not when the stream task first runs: the next
            // snapshot must find the tab.
            tab.terminal_id = Some(program.terminal_id.clone());
            tab.target_device_id = target.clone();
            tab.program = Some(TabProgram {
                record: program.clone(),
                gone: false,
                ended: None,
                end_written: false,
            });
        }
        let session = TerminalSession {
            id: program.terminal_id.clone(),
            cwd: program.cwd.clone(),
            shell: program.shell.clone(),
        };
        // From the start: SubscribeTerminal replays what it printed.
        self.attach_reserved_session(chat, key, session, target, cx);
    }

    /// The person closed a tab: a program's isn't adopted again (closing
    /// it ended the program and forgot its output).
    pub(super) fn program_tab_closed(&mut self, tab: &TerminalTab) {
        if let Some(program) = &tab.program {
            self.programs
                .closed
                .insert(program.record.terminal_id.clone());
        }
        self.programs.end_waits.remove(&tab.key);
    }

    /// A program tab's terminal ended (`exit_code` when the stream said;
    /// `None` when the host no longer had it). Its last line waits briefly
    /// for the record to say how.
    pub(super) fn program_terminal_ended(
        &mut self,
        chat: &str,
        key: u64,
        exit_code: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        let Some(program) = self.tab_mut(chat, key).and_then(|tab| tab.program.as_mut()) else {
            return;
        };
        program.ended = Some(exit_code);
        if self.write_program_end(chat, key, false, cx) {
            return;
        }
        let chat = chat.to_owned();
        let wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(END_LINE_WAIT).await;
            let _ = this.update(cx, |panel, cx| {
                panel.programs.end_waits.remove(&key);
                panel.write_program_end(&chat, key, true, cx);
            });
        });
        self.programs.end_waits.insert(key, wait);
    }

    /// Write a program tab's last line once its terminal ended and the
    /// record says how (or `force`, after the wait). Whether it's written.
    fn write_program_end(
        &mut self,
        chat: &str,
        key: u64,
        force: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let Some(terminal_id) = self
            .tab_mut(chat, key)
            .and_then(|tab| tab.program.as_ref())
            .map(|program| program.record.terminal_id.clone())
        else {
            return false;
        };
        let stopped_here = self.state.read(cx).chat_programs.stopped_here(&terminal_id);
        let Some(tab) = self.tab_mut(chat, key) else {
            return false;
        };
        let Some(program) = tab.program.as_mut() else {
            return false;
        };
        let Some(exit_code) = program.ended else {
            return false;
        };
        if program.end_written {
            return true;
        }
        let settled = !program.record.is_running() || program.gone || stopped_here;
        if !settled && !force {
            return false;
        }
        let mut record = program.record.clone();
        if record.is_running() && stopped_here {
            record.state = halterio_proto::ChatProgramState::Stopped;
        }
        let text = model::end_line(&record, exit_code, now_ms);
        program.end_written = true;
        tab.emulator.feed(&model::end_line_bytes(&text));
        self.programs.end_waits.remove(&key);
        cx.notify();
        true
    }

    /// The shown tab is a failed program's: the person has seen it.
    pub(super) fn note_program_seen(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.embedded {
            return;
        }
        let Some(terminal_id) = self
            .active_tab(cx)
            .and_then(|tab| tab.program.as_ref())
            .filter(|program| program.record.failed())
            .map(|program| program.record.terminal_id.clone())
        else {
            return;
        };
        if self
            .state
            .read(cx)
            .chat_programs
            .looked_at()
            .contains(&terminal_id)
        {
            return;
        }
        self.state.update(cx, |state, cx| {
            if state.chat_programs.mark_looked_at(&terminal_id) {
                cx.notify();
            }
        });
    }

    /// A tab's mark and tooltip, when it shows a program.
    pub(super) fn program_look(
        &self,
        tab: &TerminalTab,
        cx: &App,
    ) -> Option<(model::Mark, model::Tooltip)> {
        let program = tab.program.as_ref()?;
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let state = self.state.read(cx);
        let folder = state
            .chats
            .iter()
            .find(|chat| chat.id == program.record.chat_id)
            .and_then(|chat| chat.cwd.clone());
        let mut record = program.record.clone();
        // Forgotten while it still said running: it ended.
        if program.gone && record.is_running() {
            record.state = halterio_proto::ChatProgramState::Stopped;
        }
        Some((
            model::mark(&record),
            model::tooltip(&record, folder.as_deref(), now_ms),
        ))
    }

    /// The strip's right end while a program's tab is active: "Started by
    /// the agent · 4 min", and Stop while it runs.
    pub(super) fn render_program_meta(
        &mut self,
        chat: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let program = self
            .chats
            .get(chat)
            .and_then(|entry| entry.tabs.get(entry.active))
            .and_then(|tab| tab.program.as_ref())
            .filter(|program| !program.gone)
            .map(|program| program.record.clone());
        let running = program.as_ref().is_some_and(|program| program.is_running());
        self.tick_program_meta(self.open && running, cx);
        let program = program?;
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let stopping = self
            .state
            .read(cx)
            .chat_programs
            .is_stopping(&program.terminal_id);
        let chat_id = program.chat_id.clone();
        let terminal_id = program.terminal_id.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .debug_selector(|| "terminal-program-meta".into())
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(theme.text_faint)
                        .child(SharedString::from(model::tab_meta(&program, now_ms))),
                )
                .when(running, |row| {
                    row.child(
                        widgets::small_button(widgets::ButtonKind::Stop, stopping, theme)
                            .id("terminal-program-stop")
                            .debug_selector(|| "terminal-program-stop".into())
                            .aria_label("Stop the program")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !stopping {
                                    crate::chat_programs::stop_program(
                                        &this.state,
                                        &chat_id,
                                        &terminal_id,
                                        cx,
                                    );
                                }
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn tick_program_meta(&mut self, ticking: bool, cx: &mut Context<Self>) {
        if !ticking {
            self.programs.tick = None;
            return;
        }
        if self.programs.tick.is_some() {
            return;
        }
        self.programs.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(META_TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    /// Fixture hook: a program's tab showing `bytes`, with no engine
    /// behind it.
    #[doc(hidden)]
    pub fn fixture_program_tab(
        &mut self,
        program: &ChatProgram,
        bytes: &[u8],
        cx: &mut Context<Self>,
    ) -> u64 {
        let chat = program.chat_id.clone();
        let before = self.chats.get(&chat).map(|entry| entry.active);
        let key = self.reserve_tab_for_chat(chat.clone(), program.name.clone(), cx);
        if let Some(tab) = self.tab_mut(&chat, key) {
            tab.terminal_id = Some(program.terminal_id.clone());
            tab.program = Some(TabProgram {
                record: program.clone(),
                gone: false,
                ended: None,
                end_written: false,
            });
            tab.emulator.feed(bytes);
            if !program.is_running() {
                tab.exited = Some(program.exit_code.unwrap_or(-1));
            }
        }
        if let (Some(before), Some(entry)) = (before, self.chats.get_mut(&chat)) {
            entry.active = before;
        }
        if !program.is_running() {
            self.program_terminal_ended(&chat, key, program.exit_code, cx);
        }
        key
    }

    /// Fixture hook: the program's terminal stream ends with `exit_code`,
    /// as the engine's exit event would.
    #[doc(hidden)]
    pub fn fixture_program_exit(
        &mut self,
        chat: &str,
        terminal_id: &str,
        exit_code: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.program_tab(chat, terminal_id) else {
            return;
        };
        if let Some(tab) = self.tab_mut(chat, key) {
            tab.exited = Some(exit_code.unwrap_or(-1));
        }
        self.program_terminal_ended(chat, key, exit_code, cx);
    }

    /// Fixture hook: make tab `key` of `chat` the shown one.
    #[doc(hidden)]
    pub fn fixture_select(&mut self, chat: &str, key: u64, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .chats
            .get(chat)
            .and_then(|entry| entry.tabs.iter().position(|tab| tab.key == key))
        {
            self.select_tab(chat, ix, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::{ChatProgramState, ChatProgramsSnapshot};

    fn program(id: &str, state: ChatProgramState) -> ChatProgram {
        ChatProgram {
            terminal_id: id.into(),
            chat_id: "chat".into(),
            name: format!("{id} name"),
            command: "pnpm dev".into(),
            cwd: "/w".into(),
            shell: "zsh".into(),
            state,
            exit_code: None,
            started_at: 1,
            ended_at: None,
        }
    }

    fn panel(cx: &mut gpui::TestAppContext) -> Entity<TerminalPanel> {
        use gpui::AppContext;
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        cx.new(|cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("chat".into());
                state
            });
            TerminalPanel::new(state, cx)
        })
    }

    fn titles(panel: &TerminalPanel, chat: &str) -> Vec<String> {
        panel
            .chats
            .get(chat)
            .map(|entry| {
                entry
                    .tabs
                    .iter()
                    .map(|tab| TerminalPanel::display_title(tab).to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[gpui::test]
    fn programs_are_adopted_quietly_and_closed_ones_stay_closed(cx: &mut gpui::TestAppContext) {
        let panel = panel(cx);
        cx.update(|cx| {
            panel.update(cx, |panel, cx| {
                let programs = vec![
                    program("t1", ChatProgramState::Running),
                    program("t2", ChatProgramState::Running),
                ];
                panel.sync_programs("chat", &programs, None, cx);
                // Two tabs, the drawer still closed, the first selected.
                assert!(!panel.is_open());
                assert_eq!(titles(panel, "chat"), ["t1 name", "t2 name"]);
                assert_eq!(panel.chats["chat"].active, 0);
                assert_eq!(
                    panel.chats["chat"].tabs[1].terminal_id.as_deref(),
                    Some("t2")
                );
                // The same snapshot again adds nothing.
                panel.sync_programs("chat", &programs, None, cx);
                assert_eq!(titles(panel, "chat").len(), 2);

                // The person's own tab is active: a new program doesn't take it.
                let own = panel.reserve_tab_for_chat("chat".into(), "zsh", cx);
                let mut more = programs.clone();
                more.push(program("t3", ChatProgramState::Running));
                panel.sync_programs("chat", &more, None, cx);
                assert_eq!(
                    titles(panel, "chat"),
                    ["t1 name", "t2 name", "zsh", "t3 name"]
                );
                let active = panel.chats["chat"].active;
                assert_eq!(panel.chats["chat"].tabs[active].key, own);

                // Closed by the person: never adopted again.
                let key = panel.program_tab("chat", "t2").unwrap();
                let tab = {
                    let entry = panel.chats.get_mut("chat").unwrap();
                    let ix = entry.tabs.iter().position(|t| t.key == key).unwrap();
                    entry.tabs.remove(ix)
                };
                panel.program_tab_closed(&tab);
                panel.sync_programs("chat", &more, None, cx);
                assert_eq!(titles(panel, "chat"), ["t1 name", "zsh", "t3 name"]);

                // Forgotten by the host: the tab stays, as ended.
                panel.sync_programs("chat", &more[2..], None, cx);
                assert_eq!(titles(panel, "chat"), ["t1 name", "zsh", "t3 name"]);
                let key = panel.program_tab("chat", "t1").unwrap();
                assert!(
                    panel
                        .tab_mut("chat", key)
                        .unwrap()
                        .program
                        .as_ref()
                        .unwrap()
                        .gone
                );
            });
        });
    }

    #[gpui::test]
    fn an_ended_program_prints_how_it_ended(cx: &mut gpui::TestAppContext) {
        let panel = panel(cx);
        cx.update(|cx| {
            panel.update(cx, |panel, cx| {
                let running = program("t1", ChatProgramState::Running);
                panel.sync_programs("chat", std::slice::from_ref(&running), None, cx);
                let key = panel.program_tab("chat", "t1").unwrap();
                // The stream ends first: the line waits for the record.
                panel.program_terminal_ended("chat", key, Some(1), cx);
                assert!(
                    !panel
                        .tab_mut("chat", key)
                        .unwrap()
                        .program
                        .as_ref()
                        .unwrap()
                        .end_written
                );
                let exited = ChatProgram {
                    state: ChatProgramState::Exited,
                    exit_code: Some(1),
                    started_at: 1_000,
                    ended_at: Some(4_000),
                    ..running
                };
                panel.sync_programs("chat", &[exited], None, cx);
                let tab = panel.tab_mut("chat", key).unwrap();
                assert!(tab.program.as_ref().unwrap().end_written);
                let text: Vec<String> = (0..4).map(|row| tab.emulator.row_text(row)).collect();
                assert!(
                    text.iter()
                        .any(|row| row == "Ended \u{b7} exit code 1 \u{b7} 3 s"),
                    "{text:?}"
                );
                assert!(!text.iter().any(|row| row.contains("[process exited")));
            });
        });
    }

    #[gpui::test]
    fn a_failed_program_shown_in_the_open_drawer_is_looked_at(cx: &mut gpui::TestAppContext) {
        let panel = panel(cx);
        cx.update(|cx| {
            panel.update(cx, |panel, cx| {
                let running = program("t1", ChatProgramState::Running);
                panel.state.update(cx, |state, _| {
                    state.chat_programs.apply(
                        "chat",
                        ChatProgramsSnapshot {
                            programs: vec![running.clone()],
                        },
                    );
                });
                panel.sync_programs("chat", std::slice::from_ref(&running), None, cx);
                let failed = ChatProgram {
                    state: ChatProgramState::Exited,
                    exit_code: Some(2),
                    ..running
                };
                panel.state.update(cx, |state, _| {
                    state.chat_programs.apply(
                        "chat",
                        ChatProgramsSnapshot {
                            programs: vec![failed.clone()],
                        },
                    );
                });
                // The drawer is closed: not seen.
                panel.sync_programs("chat", std::slice::from_ref(&failed), None, cx);
                assert!(
                    !panel
                        .state
                        .read(cx)
                        .chat_programs
                        .looked_at()
                        .contains("t1")
                );
                // Opened on it: seen.
                panel.open = true;
                panel.note_program_seen(cx);
                assert!(
                    panel
                        .state
                        .read(cx)
                        .chat_programs
                        .looked_at()
                        .contains("t1")
                );
            });
        });
    }
}
