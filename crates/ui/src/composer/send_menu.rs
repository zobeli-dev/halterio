//! The send menu (IM14, docs/design/send-later.md): a caret beside the send
//! button, or a right-click on it, offers every way to send what's in the
//! composer. It gathers what was already there rather than adding second
//! ways to do it:
//!
//! - **Send** (idle) or **Queue** (a turn runs): what Enter does.
//! - **Send in background** on the new-session canvas: ⌘↩ (T6).
//! - **Save as draft**: ⌘S, the drafts tray (T8).
//! - **Send later**: in 5 or 10 minutes, in an hour, tomorrow morning, or a
//!   picked time (the snooze picker). The last choice is remembered.
//!
//! Send later queues the message with a time (`QueueMessage { sendAt }`); the
//! session's host holds it in the queue until then, with or without a
//! window (`crate::send_later` in the engine). The same menu changes a
//! scheduled message's time from its queue row. Sessions only: a new
//! session's first message starts the session, so it can't wait in a queue.

use chrono::Local;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use halterio_doc::QueuedMessage;
use halterio_proto::capabilities;
use halterio_rpc::methods;

use super::send_later_time::{self, LaterChoice, PRESETS, Remembered};
use super::{Composer, SaveDraft};
use crate::icons::{self, icon};
use crate::popover;
use crate::shell::snooze_pick::{PickStep, SnoozePick, pick_steppers};
use crate::theme::Theme;

/// The caret's width beside the send button, and the gap between them.
pub(crate) const CARET_WIDTH: f32 = 16.0;
pub(crate) const CARET_GAP: f32 = 2.0;
/// What the caret adds to the send button's slot.
pub(crate) const CARET_SLOT: f32 = CARET_WIDTH + CARET_GAP;
/// Below this composer width the caret would squeeze the one-line
/// composer's draft, so it hides; a right-click on Send still opens the menu.
pub(crate) const CARET_MIN_COMPOSER_WIDTH: f32 = 520.0;

/// What the caret adds beside Send in a composer `available` wide.
pub(crate) fn caret_slot(available: f32) -> f32 {
    if available >= CARET_MIN_COMPOSER_WIDTH {
        CARET_SLOT
    } else {
        0.0
    }
}

/// Which page of the menu is showing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SendMenuPage {
    Root,
    Later,
    Pick(SnoozePick),
}

/// What the menu acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SendMenuFor {
    /// What's in the composer.
    Composer,
    /// A scheduled message in the queue: its time changes.
    Row(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SendMenuState {
    pub page: SendMenuPage,
    pub target: SendMenuFor,
}

/// Why Send later isn't offered here, as the menu says it.
fn later_unavailable(
    in_session: bool,
    host_supports: bool,
    editing: bool,
    has_content: bool,
) -> Option<&'static str> {
    if !in_session {
        None
    } else if !host_supports {
        Some("Update Halterio on the session’s computer to send later")
    } else if editing {
        Some("Finish editing first")
    } else if !has_content {
        Some("Write a message first")
    } else {
        None
    }
}

/// The note under the choices when the session runs on a Cloud machine,
/// which stops when idle and isn't woken to send.
pub(crate) const CLOUD_NOTE: &str =
    "If the Cloud computer has stopped by then, it sends when the computer next starts.";

impl Composer {
    fn remembered_later(&self, cx: &gpui::App) -> Option<Remembered> {
        crate::settings::data_dir(cx).and_then(|dir| send_later_time::read_remembered(&dir))
    }

    /// Whether the session in this composer runs on a Cloud machine.
    fn session_on_cloud(&self, cx: &gpui::App) -> bool {
        self.state
            .read(cx)
            .selected_chat_row()
            .is_some_and(|chat| halterio_proto::is_cloud_device(&chat.device_id, ""))
    }

    /// The host of the selected session holds scheduled messages.
    fn host_sends_later(&self, cx: &gpui::App) -> bool {
        let state = self.state.read(cx);
        let Some(chat_id) = state.selected_chat.as_deref() else {
            return false;
        };
        state.chat_host_supports(chat_id, capabilities::SEND_LATER_V1)
            && state
                .engine()
                .is_none_or(|engine| engine.engine_info().supports(capabilities::SEND_LATER_V1))
    }

    fn open_send_menu(&mut self, state: SendMenuState, cx: &mut Context<Self>) {
        self.send_menu.open(state);
        cx.notify();
    }

    pub(crate) fn close_send_menu(&mut self, cx: &mut Context<Self>) {
        if self.send_menu.begin_close() {
            popover::reap_popup(cx, |this: &mut Self| &mut this.send_menu);
        }
        cx.notify();
    }

    fn set_send_menu_page(&mut self, page: SendMenuPage, cx: &mut Context<Self>) {
        if let Some(menu) = self.send_menu.open_mut() {
            menu.page = page;
            cx.notify();
        }
    }

    /// Open "Pick a time…" where the remembered pick, or the snooze picker,
    /// starts.
    fn open_later_pick(&mut self, cx: &mut Context<Self>) {
        let now = Local::now();
        let pick = match self.remembered_later(cx) {
            Some(remembered) => remembered.pick_start(now),
            None => SnoozePick::starting(now),
        };
        self.set_send_menu_page(SendMenuPage::Pick(pick), cx);
    }

    /// Send later with `choice`, or the picker's time for
    /// [`LaterChoice::Picked`]. A time that has passed by now changes
    /// nothing, and the picker stays up to be corrected.
    fn choose_later(&mut self, choice: LaterChoice, cx: &mut Context<Self>) {
        let Some(menu) = self.send_menu.as_open().cloned() else {
            return;
        };
        let now = Local::now();
        let (at, picked) = match (choice, menu.page) {
            (LaterChoice::Picked, SendMenuPage::Pick(pick)) => match pick.check(now) {
                Ok(at) => (at, Some((pick.hour, pick.minute))),
                Err(_) => {
                    cx.notify();
                    return;
                }
            },
            (LaterChoice::Picked, _) => return,
            (choice, _) => match choice.at(&now) {
                Some(at) => (at, None),
                None => return,
            },
        };
        if let Some(dir) = crate::settings::data_dir(cx) {
            send_later_time::remember(&dir, Remembered { choice, picked });
        }
        self.close_send_menu(cx);
        let at_ms = at.timestamp_millis();
        match menu.target {
            SendMenuFor::Composer => self.send_later(at_ms, cx),
            SendMenuFor::Row(id) => self.set_queued_time(id, Some(at_ms), cx),
        }
    }

    /// Queue what's in the composer to go at `at_ms`. It doesn't ask before
    /// resuming a large idle session (IM1): nobody is there to answer when
    /// it goes.
    pub(crate) fn send_later(&mut self, at_ms: i64, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let in_session = self.state.read(cx).selected_chat.is_some();
        if let Some(reason) = later_unavailable(
            in_session,
            self.host_sends_later(cx),
            self.editing_queued.is_some() || self.message_edit.is_some(),
            self.has_sendable_content(cx),
        ) {
            crate::toast::show(cx, crate::toast::ToastKind::Error, reason);
            return;
        }
        if !in_session
            || self.send_blocked(cx)
            || self.refuse_later_handoff(&text, cx)
            || self.hold_for_cloud(false, cx)
        {
            return;
        }
        let label = send_later_time::due_label(at_ms, Local::now());
        // Written now, so it's in the prompt library now (IM21).
        self.note_typed_prompt(&text, cx);
        self.send_routed_at(text, true, false, Some(at_ms), cx);
        crate::toast::show(
            cx,
            crate::toast::ToastKind::Success,
            format!("Scheduled for {label}"),
        );
    }

    /// Change a queued message's time, or with `None` make it an ordinary
    /// queued message. The row changes here at once; the host reads the doc.
    pub(crate) fn set_queued_time(
        &mut self,
        id: String,
        send_at: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            if let Some(row) = state.queue.iter_mut().find(|row| row.id == id) {
                row.send_at = send_at;
                cx.notify();
            }
        });
        self.queue_rpc(
            methods::SET_QUEUED_MESSAGE_TIME,
            serde_json::json!({ "id": id, "sendAt": send_at }),
            "change when the message sends",
            cx,
        );
    }

    /// The caret beside the send button that opens the menu, and the menu
    /// itself while it is open for the composer. A composer too narrow for
    /// the caret ([`caret_slot`]) still shows the menu, from a right-click.
    pub(crate) fn render_send_caret(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let open = self
            .send_menu
            .get()
            .is_some_and(|menu| menu.target == SendMenuFor::Composer);
        let available = self
            .last_available_width
            .unwrap_or(super::COMPOSER_MAX_WIDTH);
        if caret_slot(available) == 0.0 {
            // Out of the row's flow: no width and no gap beside Send.
            return div()
                .absolute()
                .top_0()
                .right_0()
                .size_0()
                .children(open.then(|| {
                    popover::anchored_menu_above_end(
                        "composer-send-menu",
                        self.render_send_menu(&theme, cx),
                        self.send_menu.closing_since(),
                    )
                }))
                .into_any_element();
        }
        let menu = open.then(|| {
            popover::anchored_menu_above_end(
                "composer-send-menu",
                self.render_send_menu(&theme, cx),
                self.send_menu.closing_since(),
            )
        });
        div()
            .id("composer-send-caret")
            .debug_selector(|| "composer-send-caret".into())
            .relative()
            .flex_none()
            .w(px(CARET_WIDTH))
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.06)))
            .when(open, |el| el.bg(crate::theme::ink(0.06)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.send_menu
                        .note_trigger_press_matching(|menu| menu.target == SendMenuFor::Composer)
                }),
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_send_menu(cx)))
            .tooltip(crate::settings::widgets::text_tooltip("More ways to send"))
            .child(
                icon(icons::ALT_ARROW_UP)
                    .size(px(11.0))
                    .text_color(theme.text_muted),
            )
            .children(menu)
            .into_any_element()
    }

    /// Caret click or right-click on Send: open the menu on its first page,
    /// or close it.
    pub(crate) fn toggle_send_menu(&mut self, cx: &mut Context<Self>) {
        if self.send_menu.take_press_was_open() || self.send_menu.is_open() {
            self.close_send_menu(cx);
            return;
        }
        self.open_send_menu(
            SendMenuState {
                page: SendMenuPage::Root,
                target: SendMenuFor::Composer,
            },
            cx,
        );
    }

    fn render_send_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = self.send_menu.get().cloned() else {
            return div().into_any_element();
        };
        let card = popover::popover_card(theme)
            .w(px(260.0))
            .debug_selector(|| "send-menu".into())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_send_menu(cx)));
        let card = match menu.page {
            SendMenuPage::Root => self.render_send_menu_root(card, theme, cx),
            SendMenuPage::Later => self.render_later_page(card, &menu.target, theme, cx),
            SendMenuPage::Pick(pick) => self.render_later_pick(card, &menu.target, pick, theme, cx),
        };
        card.into_any_element()
    }

    fn render_send_menu_root(
        &self,
        card: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let in_session = self.state.read(cx).selected_chat.is_some();
        let has_content = self.has_sendable_content(cx);
        let live = self.run_live(cx);
        let blocked = self.send_blocked(cx) || !has_content;
        let later_reason = later_unavailable(
            in_session,
            self.host_sends_later(cx),
            self.editing_queued.is_some() || self.message_edit.is_some(),
            has_content,
        );
        let remembered = self.remembered_later(cx);
        let hint = |text: String| {
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child(SharedString::from(text))
        };
        let row = |id: &'static str, glyph: &'static str, label: &'static str, enabled: bool| {
            popover::menu_row(theme, false, id)
                .id(id)
                .debug_selector(move || id.to_string())
                .when(!enabled, |el| el.opacity(0.45).cursor_default())
                .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
                .child(div().flex_1().child(SharedString::from(label)))
        };

        let send = row(
            "send-menu-send",
            icons::QUEUE_SEND,
            if live { "Queue" } else { "Send" },
            !blocked,
        )
        .when(live, |el| el.child(hint("After this turn".into())))
        .when(!blocked, |el| {
            el.on_click(cx.listener(|this, _, _, cx| {
                this.close_send_menu(cx);
                this.submit(false, cx);
            }))
        });
        let mut card = card.child(send);
        if !in_session {
            card = card.child(
                row(
                    "send-menu-background",
                    icons::QUEUE_SEND,
                    "Send in background",
                    !blocked,
                )
                .child(hint(
                    crate::settings::shortcuts::modifier_send_label(cfg!(target_os = "macos"))
                        .into(),
                ))
                .when(!blocked, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.close_send_menu(cx);
                        this.submit(true, cx);
                    }))
                }),
            );
        }
        card = card.child(
            row(
                "send-menu-draft",
                icons::DOCUMENT_ADD,
                "Save as draft",
                has_content,
            )
            .child(hint(
                if cfg!(target_os = "macos") {
                    "⌘ S"
                } else {
                    "Ctrl S"
                }
                .into(),
            ))
            .when(has_content, |el| {
                el.on_click(cx.listener(|this, _, window, cx| {
                    this.close_send_menu(cx);
                    this.on_save_draft(&SaveDraft, window, cx);
                }))
            }),
        );
        if in_session {
            let enabled = later_reason.is_none();
            card = card.child(popover::menu_separator()).child(
                row(
                    "send-menu-later",
                    icons::CLOCK_CIRCLE,
                    "Send later",
                    enabled,
                )
                .when_some(
                    remembered.filter(|r| r.choice != LaterChoice::Picked),
                    |el, remembered| el.child(hint(remembered.choice.label().into())),
                )
                .child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                )
                .when(enabled, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.set_send_menu_page(SendMenuPage::Later, cx)
                    }))
                }),
            );
            if let Some(reason) = later_reason {
                card = card.child(note(theme, reason));
            }
        }
        card
    }

    /// The choices: the presets with when each sends, then "Pick a time…".
    /// For a queued row also "Remove the time".
    fn render_later_page(
        &self,
        card: gpui::Div,
        target: &SendMenuFor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let now = Local::now();
        let remembered = self.remembered_later(cx).map(|r| r.choice);
        let row_target = matches!(target, SendMenuFor::Row(_));
        let mut card = if row_target {
            card.child(popover::menu_heading(theme, "Send at"))
        } else {
            card.child(
                back_row(theme, "send-menu-later-back", "Send later").on_click(
                    cx.listener(|this, _, _, cx| this.set_send_menu_page(SendMenuPage::Root, cx)),
                ),
            )
            .child(popover::menu_separator())
        };
        for (ix, choice) in PRESETS.into_iter().enumerate() {
            let Some(at) = choice.at(&now) else {
                continue;
            };
            let selector = format!("send-later-{ix}");
            card = card.child(
                popover::menu_row(
                    theme,
                    remembered == Some(choice),
                    format!("send-later-choice-{ix}"),
                )
                .id(("send-later-choice", ix))
                .debug_selector(move || selector.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.choose_later(choice, cx)))
                .child(div().flex_1().child(SharedString::from(choice.label())))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child(SharedString::from(send_later_time::due_label(
                            at.timestamp_millis(),
                            now,
                        ))),
                ),
            );
        }
        card = card.child(popover::menu_separator()).child(
            popover::menu_row(
                theme,
                remembered == Some(LaterChoice::Picked),
                "send-later-pick",
            )
            .id("send-later-pick")
            .debug_selector(|| "send-later-pick".into())
            .on_click(cx.listener(|this, _, _, cx| this.open_later_pick(cx)))
            .child(
                div()
                    .flex_1()
                    .child(SharedString::from(LaterChoice::Picked.label())),
            )
            .child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            ),
        );
        if let SendMenuFor::Row(id) = target {
            let id = id.clone();
            card = card.child(
                popover::menu_row(theme, false, "send-later-clear")
                    .id("send-later-clear")
                    .debug_selector(|| "send-later-clear".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_send_menu(cx);
                        this.set_queued_time(id.clone(), None, cx);
                    }))
                    .child(div().flex_1().child(SharedString::from("Remove the time"))),
            );
        }
        if self.session_on_cloud(cx) {
            card = card.child(note(theme, CLOUD_NOTE));
        }
        card
    }

    fn render_later_pick(
        &self,
        card: gpui::Div,
        target: &SendMenuFor,
        pick: SnoozePick,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let now = Local::now();
        let back = back_row(theme, "send-later-pick-back", "Pick a time").on_click(
            cx.listener(|this, _, _, cx| this.set_send_menu_page(SendMenuPage::Later, cx)),
        );
        let [day, time] = pick_steppers(
            pick,
            theme,
            "send-later-pick",
            cx,
            |this: &mut Self, step: PickStep, cx: &mut Context<Self>| {
                if let Some(menu) = this.send_menu.open_mut()
                    && let SendMenuPage::Pick(pick) = &mut menu.page
                {
                    step.apply(pick);
                    cx.notify();
                }
            },
        );
        let checked = pick.check(now);
        let summary = match checked {
            Ok(at) => div()
                .text_color(theme.text_faint)
                .child(SharedString::from(format!(
                    "Sends {}",
                    send_later_time::due_label(at.timestamp_millis(), now)
                ))),
            Err(refusal) => div()
                .debug_selector(|| "send-later-pick-refused".into())
                .text_color(theme.danger)
                .child(SharedString::from(refusal.message())),
        };
        let confirm = popover::btn_primary(
            theme,
            if matches!(target, SendMenuFor::Row(_)) {
                "Change"
            } else {
                "Schedule"
            },
        )
        .id("send-later-pick-confirm")
        .debug_selector(|| "send-later-pick-confirm".into())
        .when(checked.is_err(), |el| el.opacity(0.4).cursor_default())
        .on_click(cx.listener(|this, _, _, cx| this.choose_later(LaterChoice::Picked, cx)));
        card.child(back)
            .child(popover::menu_separator())
            .child(day)
            .child(time)
            .child(popover::menu_separator())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(div().flex_1().min_w_0().child(summary))
                    .child(confirm),
            )
    }

    /// A scheduled message's time on its queue row: a clock and when it
    /// sends. A click opens the choices to change it. `None` for an
    /// ordinary queued message.
    pub(crate) fn queue_due_chip(
        &self,
        key: &SharedString,
        item: &QueuedMessage,
        enabled: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let send_at = item.send_at?;
        let now = Local::now();
        let due = send_at <= now.timestamp_millis();
        let label = if due {
            "Due".to_string()
        } else {
            send_later_time::due_label(send_at, now)
        };
        let open = self
            .send_menu
            .get()
            .is_some_and(|menu| menu.target == SendMenuFor::Row(item.id.clone()));
        let menu = open.then(|| {
            popover::anchored_menu_above_end(
                SharedString::from(format!("{key}-time-menu")),
                self.render_send_menu(theme, cx),
                self.send_menu.closing_since(),
            )
        });
        let id = item.id.clone();
        let press_id = item.id.clone();
        let tooltip: SharedString = if due {
            "Sends when this turn ends".into()
        } else {
            "Change when it sends".into()
        };
        Some(
            div()
                .id(SharedString::from(format!("{key}-time")))
                .debug_selector({
                    let key = key.clone();
                    move || format!("{key}-time")
                })
                .relative()
                .flex_none()
                .h(px(crate::queue::ROW_CONTROL_SIZE))
                .px(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .rounded(px(crate::queue::ROW_CONTROL_RADIUS))
                .bg(crate::theme::ink(0.05))
                .text_size(px(11.5))
                .text_color(theme.text_muted)
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(crate::theme::ink(0.09)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.send_menu.note_trigger_press_matching(|menu| {
                                    menu.target == SendMenuFor::Row(press_id.clone())
                                });
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.send_menu.take_press_was_open() {
                                this.close_send_menu(cx);
                                return;
                            }
                            this.open_send_menu(
                                SendMenuState {
                                    page: SendMenuPage::Later,
                                    target: SendMenuFor::Row(id.clone()),
                                },
                                cx,
                            );
                        }))
                })
                .tooltip(crate::settings::widgets::text_tooltip(tooltip))
                .child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from(label))
                .children(menu)
                .into_any_element(),
        )
    }

    /// Fixture hook: the prompt in the composer.
    pub fn fixture_send_later_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Fixture hook: open the send menu on `page` (`root`, `later`, `pick`),
    /// or with `row` set the time choices of that queued message.
    pub fn fixture_open_send_menu(
        &mut self,
        page: &str,
        row: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let now = Local::now();
        let page = match page {
            "later" => SendMenuPage::Later,
            "pick" => SendMenuPage::Pick(SnoozePick::starting(now)),
            _ => SendMenuPage::Root,
        };
        let target = row.map_or(SendMenuFor::Composer, SendMenuFor::Row);
        self.open_send_menu(SendMenuState { page, target }, cx);
    }
}

fn back_row(theme: &Theme, id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    popover::menu_row(theme, false, id)
        .id(id)
        .debug_selector(move || id.to_string())
        .text_color(theme.text_muted)
        .child(
            icon(icons::ALT_ARROW_LEFT)
                .size(px(12.0))
                .text_color(theme.text_faint),
        )
        .child(SharedString::from(label))
}

/// A muted line of help at the bottom of a menu page.
fn note(theme: &Theme, text: &'static str) -> gpui::Div {
    div()
        .px(px(8.0))
        .pt(px(2.0))
        .pb(px(4.0))
        .text_size(crate::typography::ui_rems(11.5))
        .text_color(theme.text_faint)
        .child(SharedString::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_later_says_why_it_is_off() {
        // On the new-session canvas it isn't offered at all.
        assert_eq!(later_unavailable(false, false, false, false), None);
        assert_eq!(
            later_unavailable(true, false, false, true),
            Some("Update Halterio on the session’s computer to send later")
        );
        assert_eq!(
            later_unavailable(true, true, true, true),
            Some("Finish editing first")
        );
        assert_eq!(
            later_unavailable(true, true, false, false),
            Some("Write a message first")
        );
        assert_eq!(later_unavailable(true, true, false, true), None);
    }

    mod sends {
        use super::super::super::*;
        use super::super::*;
        use crate::state::AppState;

        struct Rig {
            composer: Entity<Composer>,
            state: Entity<AppState>,
            requests: tokio::sync::mpsc::Receiver<String>,
            _replies: tokio::sync::mpsc::Sender<String>,
            _runtime: tokio::runtime::Runtime,
        }

        /// A composer in session `c1` on this device, with a fake engine.
        fn rig(cx: &mut gpui::TestAppContext) -> Rig {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let guard = runtime.enter();
            let (out, requests) = tokio::sync::mpsc::channel::<String>(64);
            let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    halterio_rpc::RpcClient::new(out, inbound),
                ));
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": "c1", "deviceId": "local", "archived": false,
                        "createdAt": chrono::Utc::now(),
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some("c1".into());
            });
            drop(guard);
            let composer = cx.new(|cx| Composer::new(state.clone(), cx));
            Rig {
                composer,
                state,
                requests,
                _replies: replies,
                _runtime: runtime,
            }
        }

        fn frames(rig: &mut Rig) -> Vec<halterio_rpc::ClientFrame> {
            let mut frames = Vec::new();
            while let Ok(frame) = rig.requests.try_recv() {
                frames.push(serde_json::from_str(&frame).unwrap());
            }
            frames
        }

        #[gpui::test]
        fn a_preset_queues_the_message_with_its_time(cx: &mut gpui::TestAppContext) {
            let mut rig = rig(cx);
            rig.composer.update(cx, |composer, cx| {
                composer.fixture_send_later_text("check the nightly build", cx);
                composer.toggle_send_menu(cx);
                assert!(composer.send_menu.is_open());
                composer.set_send_menu_page(SendMenuPage::Later, cx);
                composer.choose_later(LaterChoice::In5Minutes, cx);
            });
            cx.run_until_parked();
            let expected = chrono::Utc::now().timestamp_millis() + 5 * 60_000;
            let frames = frames(&mut rig);
            let queued = frames
                .iter()
                .find(|frame| frame.method.as_deref() == Some(methods::QUEUE_MESSAGE))
                .expect("the message is queued");
            assert_eq!(queued.params["chatId"], "c1");
            assert_eq!(queued.params["text"], "check the nightly build");
            let send_at = queued.params["sendAt"].as_i64().expect("with a time");
            assert!(
                (send_at - expected).abs() < 10_000,
                "{send_at} vs {expected}"
            );
            assert!(
                frames
                    .iter()
                    .all(|frame| frame.method.as_deref() != Some(methods::QUEUE_COMMAND)),
                "nothing is sent now"
            );
            rig.composer.read_with(cx, |composer, cx| {
                assert!(composer.input.read(cx).text().is_empty());
                assert!(!composer.send_menu.is_open());
            });
        }

        #[gpui::test]
        fn a_past_picked_time_sends_nothing_and_keeps_the_picker(cx: &mut gpui::TestAppContext) {
            let mut rig = rig(cx);
            rig.composer.update(cx, |composer, cx| {
                composer.fixture_send_later_text("later", cx);
                composer.fixture_open_send_menu("pick", None, cx);
                if let Some(menu) = composer.send_menu.open_mut()
                    && let SendMenuPage::Pick(pick) = &mut menu.page
                {
                    pick.date = Local::now().date_naive();
                    pick.hour = 0;
                    pick.minute = 0;
                }
                composer.choose_later(LaterChoice::Picked, cx);
                assert!(composer.send_menu.is_open(), "the picker stays up");
            });
            cx.run_until_parked();
            assert!(frames(&mut rig).is_empty());
        }

        #[gpui::test]
        fn a_queued_message_gets_a_new_time_or_none(cx: &mut gpui::TestAppContext) {
            let mut rig = rig(cx);
            rig.state.update(cx, |state, _| {
                let mut row = QueuedMessage::new("q1", "later", "local");
                row.send_at = Some(1);
                state.queue = vec![row];
            });
            rig.composer.update(cx, |composer, cx| {
                composer.fixture_open_send_menu("later", Some("q1".into()), cx);
                composer.choose_later(LaterChoice::In1Hour, cx);
            });
            cx.run_until_parked();
            let at = rig
                .state
                .read_with(cx, |state, _| state.queue[0].send_at.unwrap());
            assert!(at > chrono::Utc::now().timestamp_millis() + 50 * 60_000);
            rig.composer.update(cx, |composer, cx| {
                composer.set_queued_time("q1".into(), None, cx)
            });
            cx.run_until_parked();
            rig.state
                .read_with(cx, |state, _| assert_eq!(state.queue[0].send_at, None));
            let times: Vec<_> = frames(&mut rig)
                .into_iter()
                .filter(|frame| frame.method.as_deref() == Some(methods::SET_QUEUED_MESSAGE_TIME))
                .map(|frame| (frame.params["id"].clone(), frame.params["sendAt"].clone()))
                .collect();
            assert_eq!(times.len(), 2, "{times:?}");
            assert_eq!(times[0].1, serde_json::json!(at));
            assert_eq!(times[1], (serde_json::json!("q1"), serde_json::Value::Null));
        }
    }
}
