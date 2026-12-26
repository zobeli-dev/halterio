//! What a crew row in a bug's Overview offers (docs/design/hive.md §6): open
//! it beside the bug or on its own, message it, stop it while it runs, settle
//! it. Each is a path the app already has: the side chat tab the lanes open,
//! the composer's interrupt that "Stop all" sends, and the sidebar's settle
//! with its undo.

use super::*;

/// One thing a crew row's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CrewAction {
    /// Beside the bug, as a click on the row does.
    OpenBeside,
    /// As the open session, in place of the bug.
    OpenAlone,
    /// Beside the bug, with the keyboard in its composer.
    Message,
    Stop,
    /// Out of the crew, back to the Sessions list (H4, `crew.rs`).
    Release,
    Settle,
    /// One of a bug's other conversations (H13): it opens as the session it
    /// is, never beside the bug.
    Open,
}

impl CrewAction {
    fn label(self) -> &'static str {
        match self {
            Self::OpenBeside => "Open beside",
            Self::OpenAlone => "Open as its own session",
            Self::Message => "Message",
            Self::Stop => "Stop",
            Self::Release => "Release from crew",
            Self::Settle => "Settle",
            Self::Open => "Open",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::OpenBeside => icons::SPLIT_COLUMNS,
            Self::OpenAlone => icons::ARROW_UP_RIGHT,
            Self::Message => icons::CHAT_ROUND_LINE,
            Self::Stop => icons::STOP,
            Self::Release => icons::LOGOUT_2,
            Self::Settle => icons::CHECK,
            Self::Open => icons::ARROW_UP_RIGHT,
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::OpenBeside => "open",
            Self::OpenAlone => "open-alone",
            Self::Message => "message",
            Self::Stop => "stop",
            Self::Release => "release",
            Self::Settle => "settle",
            Self::Open => "open-conversation",
        }
    }
}

/// What a crew session in `status` offers, in menu order. Stop only while it
/// runs or waits on an answer, as "Stop all" counts them.
pub(super) fn crew_actions(status: ChatIndicator) -> Vec<CrewAction> {
    let mut actions = vec![
        CrewAction::OpenBeside,
        CrewAction::OpenAlone,
        CrewAction::Message,
    ];
    if matches!(
        status,
        ChatIndicator::Working | ChatIndicator::AwaitingInput
    ) {
        actions.push(CrewAction::Stop);
    }
    actions.extend([CrewAction::Release, CrewAction::Settle]);
    actions
}

/// What one of a bug's other conversations offers (H13): open it, stop it
/// while it runs or waits, settle it.
pub(super) fn thread_actions(status: ChatIndicator) -> Vec<CrewAction> {
    let mut actions = vec![CrewAction::Open];
    if matches!(
        status,
        ChatIndicator::Working | ChatIndicator::AwaitingInput
    ) {
        actions.push(CrewAction::Stop);
    }
    actions.push(CrewAction::Settle);
    actions
}

/// A crew row's menu, where it was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct CrewMenu {
    pub(super) chat_id: String,
    pub(super) position: Point<Pixels>,
}

impl Shell {
    pub(super) fn open_crew_menu(
        &mut self,
        chat_id: String,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hive.crew_menu = Some(CrewMenu { chat_id, position });
        cx.notify();
    }

    /// The crew session `chat_id`'s status, as its row shows it.
    fn crew_status(&self, chat_id: &str, cx: &App) -> Option<ChatIndicator> {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
        Some(state.display_status_for(chat, Utc::now()))
    }

    pub(super) fn run_crew_action(
        &mut self,
        chat_id: &str,
        action: CrewAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hive.crew_menu = None;
        match action {
            CrewAction::OpenBeside => self.open_child_chat_tab(chat_id, cx),
            CrewAction::OpenAlone | CrewAction::Open => self.open_chat(chat_id.to_owned(), cx),
            CrewAction::Message => {
                self.open_child_chat_tab(chat_id, cx);
                if let Some(composer) = self.crew_composer(chat_id, cx) {
                    // A tab made just now mounts its composer on the next
                    // frame; focus it there too.
                    let handle = composer.focus_handle(cx);
                    window.focus(&handle, cx);
                    window.on_next_frame(move |window, cx| window.focus(&handle, cx));
                }
            }
            CrewAction::Stop => {
                let id = chat_id.to_owned();
                self.composer
                    .update(cx, |composer, cx| composer.interrupt_chat(id, cx));
            }
            CrewAction::Release => self.release_from_crew(chat_id.to_owned(), cx),
            CrewAction::Settle => self.settle_chats(vec![chat_id.to_owned()], cx),
        }
        cx.notify();
    }

    /// The composer of the side chat tab showing `chat_id`, once it is open.
    pub(super) fn crew_composer(&self, chat_id: &str, cx: &App) -> Option<Entity<Composer>> {
        self.side_chats
            .values()
            .find(|tab| tab.state.read(cx).selected_chat.as_deref() == Some(chat_id))
            .map(|tab| tab.composer.clone())
    }

    /// The crew row's menu, while one is up.
    pub(super) fn render_crew_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.hive.crew_menu.clone()?;
        let Some(status) = self.crew_status(&menu.chat_id, cx) else {
            // The session went (deleted, or settled elsewhere).
            self.hive.crew_menu = None;
            return None;
        };
        let theme = Theme::of(cx).for_popup();
        let mut card = popover::popover_card(&theme)
            .w(px(220.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.hive.crew_menu = None;
                cx.notify();
            }));
        let actions = if threads::is_thread(self.state.read(cx), &menu.chat_id) {
            thread_actions(status)
        } else {
            crew_actions(status)
        };
        for action in actions {
            if action == CrewAction::Release {
                card = card.child(popover::menu_separator());
            }
            let chat_id = menu.chat_id.clone();
            let selector = format!("hive-crew-menu-{}", action.selector());
            card = card.child(
                popover::menu_row(&theme, false, selector.clone())
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run_crew_action(&chat_id, action, window, cx);
                    }))
                    .child(
                        icon(action.glyph())
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(action.label()),
            );
        }
        Some(popover::menu_at(
            "hive-crew-menu",
            menu.position,
            card.into_any_element(),
            None,
        ))
    }

    /// Fixture hook: `chat_id`'s crew menu open at `position`.
    pub fn fixture_open_crew_menu(
        &mut self,
        chat_id: String,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.open_crew_menu(chat_id, position, cx);
    }
}
