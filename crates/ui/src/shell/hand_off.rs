//! "Hand off to another computer…" in a session's menu
//! (docs/design/session-handoff.md): pick a computer, and the session goes
//! on there with its conversation, its branch and its uncommitted changes.
//! The engine does the work (`HandOffChat`,
//! `crates/engine/src/rpc/chat_handoff.rs`); this is the dialog before it
//! and the toast after.
//!
//! Not for side chats, Hive bugs or Cloud computers.

use halterio_proto::Device;
use halterio_proto::capabilities;
use halterio_proto::chat_handoff::HandOffChatResult;

use super::copy_project::{check_box, is_copyable_computer};
use super::*;

/// A computer in the list, and why it can't be picked, when it can't.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    id: String,
    name: String,
    platform: String,
    refused: Option<&'static str>,
}

/// The person's other computers, those that can take the session first.
fn targets(state: &AppState, source: &str, now: chrono::DateTime<chrono::Utc>) -> Vec<Target> {
    let mut targets: Vec<Target> = state
        .devices
        .iter()
        .filter(|device| {
            device.id != source
                && is_copyable_computer(device, state)
                && super::wsl_machines::distro_of(&device.id).is_none()
        })
        .map(|device: &Device| Target {
            id: device.id.clone(),
            name: device.name.clone(),
            platform: device.platform.clone(),
            refused: if !state.device_online(&device.id, now) {
                Some("Offline")
            } else if !device.supports(capabilities::CHAT_HANDOFF_V1) {
                Some("Needs a newer Halterio")
            } else {
                None
            },
        })
        .collect();
    targets.sort_by_key(|target| (target.refused.is_some(), target.name.to_lowercase()));
    targets
}

/// Whether the session's menu offers a handoff.
fn is_offered(state: &AppState, chat_id: &str) -> bool {
    let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
        return false;
    };
    let source = state
        .devices
        .iter()
        .find(|device| device.id == chat.device_id);
    chat.is_top_level()
        && !chat.archived
        && !state.is_hive_bug(chat_id)
        && !halterio_proto::is_cloud_device(&chat.device_id, "")
        && source.is_none_or(|device| is_copyable_computer(device, state))
        && !targets(state, &chat.device_id, chrono::Utc::now()).is_empty()
}

/// The success toast. `others` is how many other sessions still work on this
/// computer, when it is the one the session left.
fn done_copy(
    title: &str,
    computer: &str,
    result: &HandOffChatResult,
    others: Option<usize>,
) -> String {
    let mut copy = if result.working {
        format!("“{title}” is now working on {computer}.")
    } else {
        format!("“{title}” is now on {computer}.")
    };
    if result.cloned {
        copy.push_str(" The project was cloned there.");
    }
    match others {
        Some(0) => copy.push_str(" It no longer needs this computer."),
        Some(1) => copy.push_str(" 1 other session is still working on this computer."),
        Some(n) => copy.push_str(&format!(
            " {n} other sessions are still working on this computer."
        )),
        None => {}
    }
    copy
}

/// What a session's row says in its corner when it is on another computer:
/// "Running on Studio", "Studio · Done", "Studio · 5m".
pub(super) fn corner_label(label: &str, computer: Option<&str>) -> String {
    const NAME: usize = 16;
    let Some(computer) = computer else {
        return label.to_owned();
    };
    let name = if computer.chars().count() > NAME {
        let head: String = computer.chars().take(NAME - 1).collect();
        format!("{}…", head.trim_end())
    } else {
        computer.to_owned()
    };
    match label {
        "Running" => format!("Running on {name}"),
        "" => name,
        _ => format!("{name} · {label}"),
    }
}

/// How many sessions other than `chat_id` work on this computer.
fn others_working(state: &AppState, chat_id: &str) -> usize {
    state
        .chats
        .iter()
        .filter(|chat| {
            chat.id != chat_id
                && state.local_device_id.as_deref() == Some(chat.device_id.as_str())
                && state.chat_turn_running(&chat.id)
        })
        .count()
}

/// The session's own side chats that are at work: they stay behind.
fn side_chats_working(state: &AppState, chat_id: &str) -> usize {
    state
        .chats
        .iter()
        .filter(|chat| {
            chat.parent_chat_id.as_deref() == Some(chat_id) && state.chat_turn_running(&chat.id)
        })
        .count()
}

pub(super) struct HandOffDialog {
    chat_id: String,
    /// A second try after an error is a new handoff.
    handoff_id: String,
    source: String,
    title: String,
    picked: Option<String>,
    keep_working: bool,
    running: bool,
    error: Option<SharedString>,
}

impl Shell {
    pub(super) fn render_hand_off_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !is_offered(self.state.read(cx), chat_id) {
            return None;
        }
        let id = chat_id.to_owned();
        Some(
            popover::menu_row(theme, false, format!("chat-menu-hand-off-{chat_id}"))
                .id("chat-menu-hand-off")
                .debug_selector(|| "chat-menu-hand-off".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_chat_menu(cx);
                    this.open_hand_off(&id, cx);
                }))
                .child(
                    icon(icons::LAPTOP)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from("Hand off to another computer…"))
                .into_any_element(),
        )
    }

    pub(super) fn open_hand_off(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
            return;
        };
        let ready: Vec<Target> = targets(state, &chat.device_id, chrono::Utc::now())
            .into_iter()
            .filter(|target| target.refused.is_none())
            .collect();
        self.hand_off = Some(HandOffDialog {
            chat_id: chat.id.clone(),
            handoff_id: uuid::Uuid::new_v4().to_string(),
            source: chat.device_id.clone(),
            title: transcript::single_line(chat.title.as_deref().unwrap_or("New session")),
            // With one computer there is nothing to choose.
            picked: match ready.as_slice() {
                [only] => Some(only.id.clone()),
                _ => None,
            },
            keep_working: state.chat_turn_running(chat_id),
            running: false,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn close_hand_off(&mut self, cx: &mut Context<Self>) {
        self.hand_off = None;
        cx.notify();
    }

    fn submit_hand_off(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(dialog) = self.hand_off.as_mut() else {
            return;
        };
        let Some(target) = dialog.picked.clone() else {
            return;
        };
        if dialog.running {
            return;
        }
        dialog.running = true;
        dialog.error = None;
        let params = serde_json::json!({
            "chatId": dialog.chat_id,
            "handoffId": dialog.handoff_id,
            "toDeviceId": target,
            "keepWorking": dialog.keep_working,
            "targetDeviceId": dialog.source,
        });
        let chat_id = dialog.chat_id.clone();
        let title = dialog.title.clone();
        cx.notify();
        // Detached: closing the dialog doesn't stop a handoff halfway; its
        // result still arrives as a toast.
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<HandOffChatResult>(methods::HAND_OFF_CHAT, params)
                .await;
            this.update(cx, |shell, cx| {
                shell.finish_hand_off(chat_id, title, target, reply, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_hand_off(
        &mut self,
        chat_id: String,
        title: String,
        target: String,
        reply: Result<HandOffChatResult, halterio_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::{self, ToastKind};
        let open = self
            .hand_off
            .as_ref()
            .is_some_and(|dialog| dialog.running && dialog.chat_id == chat_id);
        let result = match reply {
            Ok(result) => result,
            Err(err) => {
                let error: SharedString =
                    crate::user_error::rpc("hand off the session", &err).into();
                if open && let Some(dialog) = self.hand_off.as_mut() {
                    dialog.running = false;
                    dialog.handoff_id = uuid::Uuid::new_v4().to_string();
                    dialog.error = Some(error);
                } else {
                    toast::show(cx, ToastKind::Error, error);
                }
                cx.notify();
                return;
            }
        };
        if open {
            self.hand_off = None;
        }
        let state = self.state.read(cx);
        let computer = state
            .devices
            .iter()
            .find(|device| device.id == target)
            .map_or_else(|| "the other computer".into(), |device| device.name.clone());
        let left_here = state.chat_is_local(&chat_id);
        let others = left_here.then(|| others_working(state, &chat_id));
        toast::show(
            cx,
            ToastKind::Success,
            done_copy(&title, &computer, &result, others),
        );
        cx.notify();
    }

    pub(super) fn render_hand_off(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.hand_off.as_ref()?;
        let state = self.state.read(cx);
        let list = targets(state, &dialog.source, chrono::Utc::now());
        let side_chats = side_chats_working(state, &dialog.chat_id);
        let running = dialog.running;
        let keep_working = dialog.keep_working;
        let picked = dialog
            .picked
            .clone()
            .filter(|id| list.iter().any(|t| t.id == *id && t.refused.is_none()));
        let small = |copy: SharedString, color: gpui::Hsla| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(color)
                .child(copy)
        };

        let rows = list.into_iter().map(|target| {
            let selected = picked.as_deref() == Some(target.id.as_str());
            let enabled = target.refused.is_none() && !running;
            let id = target.id.clone();
            let glyph = if target.platform == "linux" {
                icons::MONITOR
            } else {
                icons::LAPTOP
            };
            let row = popover::menu_row(&theme, selected, format!("hand-off-to-{}", target.id))
                .id(SharedString::from(format!("hand-off-to-{}", target.id)))
                .debug_selector({
                    let id = target.id.clone();
                    move || format!("hand-off-to-{id}")
                })
                .role(gpui::Role::RadioButton)
                .aria_label(SharedString::from(target.name.clone()))
                .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(target.name)),
                )
                .children(
                    target
                        .refused
                        .map(|why| small(why.into(), theme.text_muted)),
                )
                .when(selected, |row| {
                    row.child(icon(icons::CHECK).size(px(14.0)).text_color(theme.text))
                });
            if enabled {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = this.hand_off.as_mut() {
                        dialog.picked = Some(id.clone());
                        dialog.error = None;
                    }
                    cx.notify();
                }))
                .into_any_element()
            } else {
                row.when(!selected, |row| row.opacity(0.5))
                    .cursor_default()
                    .into_any_element()
            }
        });

        let keep = div()
            .id("hand-off-keep-working")
            .debug_selector(|| "hand-off-keep-working".into())
            .mt(px(12.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .role(gpui::Role::CheckBox)
            .aria_label("Keep working there")
            .child(div().mt(px(2.0)).child(check_box(&theme, keep_working)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text)
                            .child("Keep working there"),
                    )
                    .child(small(
                        if keep_working {
                            "The agent goes on as soon as it arrives."
                        } else {
                            "The session waits there for your next message."
                        }
                        .into(),
                        theme.text_muted,
                    )),
            );
        let keep = if running {
            keep.opacity(0.6).cursor_default()
        } else {
            keep.cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(dialog) = this.hand_off.as_mut() {
                        dialog.keep_working = !dialog.keep_working;
                    }
                    cx.notify();
                }))
        };

        let left_behind = match side_chats {
            0 => None,
            1 => {
                Some("1 side chat is still working. It stays on the computer it’s on.".to_string())
            }
            n => Some(format!(
                "{n} side chats are still working. They stay on the computer they’re on."
            )),
        };
        let note: Option<(SharedString, gpui::Hsla)> = if running {
            Some((
                "Handing off… Keep both computers on until it’s done.".into(),
                theme.text_muted,
            ))
        } else {
            dialog.error.clone().map(|error| (error, theme.danger))
        };

        let submit = popover::btn_primary(&theme, "Hand off")
            .id("hand-off-submit")
            .debug_selector(|| "hand-off-submit".into());
        let submit = if picked.is_some() && !running {
            submit
                .on_click(cx.listener(|this, _, _, cx| this.submit_hand_off(cx)))
                .into_any_element()
        } else {
            submit.opacity(0.4).cursor_default().into_any_element()
        };

        let card = popover::dialog_card(&theme)
            .w(px(440.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_hand_off(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(
                &theme,
                "Hand off to another computer",
            ))
            .child(div().mt(px(6.0)).child(popover::dialog_body(
                &theme,
                format!(
                    "“{}” goes on there with its conversation, its branch and its uncommitted \
                     changes. It stays in your list, so you can follow it from here. The files on \
                     this computer stay as they are.",
                    dialog.title
                ),
            )))
            .child(
                div()
                    .id("hand-off-computers")
                    .mt(px(12.0))
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows),
            )
            .child(keep)
            .child(div().mt(px(12.0)).child(small(
                "Files git ignores, such as .env and node_modules, don’t go along.".into(),
                theme.text_muted,
            )))
            .children(left_behind.map(|copy| {
                div()
                    .mt(px(8.0))
                    .child(small(copy.into(), theme.text_muted))
            }))
            .children(note.map(|(copy, color)| div().mt(px(8.0)).child(small(copy, color))))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(
                            &theme,
                            if running { "Close" } else { "Cancel" },
                            "hand-off-cancel",
                        )
                        .id("hand-off-cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.close_hand_off(cx))),
                    )
                    .child(submit),
            )
            .into_any_element();
        Some(popover::modal("hand-off-dialog", viewport, card))
    }
}

/// Fixture hook (`new-project-fixture`, `HALTERIO_HAND_OFF`): the dialog for
/// a session at work with three computers (`working`), an idle one (`idle`),
/// under way (`running`) or after a failure (`error`).
#[cfg(feature = "project-palette-fixture")]
impl Shell {
    pub fn fixture_hand_off(&mut self, which: &str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            for device in &mut state.devices {
                device.last_seen_at = Some(chrono::Utc::now());
                if device.id != "laptop" {
                    device.capabilities = vec![capabilities::CHAT_HANDOFF_V1.into()];
                }
            }
        });
        let Some(chat_id) = self.state.read(cx).selected_chat.clone() else {
            return;
        };
        if which == "moved" {
            self.state.update(cx, |state, cx| {
                for (chat, status) in [("chat-0", "working"), ("chat-1", "idle")] {
                    if let Some(chat) = state.chats.iter_mut().find(|row| row.id == chat) {
                        chat.device_id = "remote".into();
                    }
                    state.sessions.push(
                        serde_json::from_value(serde_json::json!({
                            "chatId": chat, "deviceId": "remote", "status": status,
                            "updatedAt": chrono::Utc::now(), "startedAt": chrono::Utc::now(),
                        }))
                        .unwrap(),
                    );
                }
                cx.notify();
            });
            return;
        }
        self.open_hand_off(&chat_id, cx);
        if let Some(dialog) = self.hand_off.as_mut() {
            dialog.keep_working = which != "idle";
            dialog.running = which == "running";
            dialog.error = (which == "error").then(|| {
                "Couldn’t hand off the session. Claude Code isn’t installed on that computer."
                    .into()
            });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let now = chrono::Utc::now();
        let mut state = AppState::default();
        state.local_device_id = Some("here".into());
        let device = |id: &str, platform: &str, hours: i64, capable: bool| {
            serde_json::from_value::<Device>(serde_json::json!({
                "id": id, "name": id, "platform": platform,
                "lastSeenAt": now - chrono::TimeDelta::hours(hours),
                "capabilities": if capable { vec![capabilities::CHAT_HANDOFF_V1] } else { vec![] },
            }))
            .unwrap()
        };
        state.devices = vec![
            device("here", "windows", 0, true),
            device("asleep", "macos", 30, true),
            device("old", "linux", 0, false),
            device("studio", "macos", 0, true),
            device("phone", "ios", 0, true),
        ];
        let chat = |id: &str, parent: Option<&str>| {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": "here", "title": id, "archived": false,
                "parentChatId": parent, "createdAt": now,
            }))
            .unwrap()
        };
        state.chats = vec![chat("main", None), chat("side", Some("main"))];
        state
    }

    #[test]
    fn the_list_says_why_a_computer_cant_take_the_session() {
        let listed: Vec<_> = targets(&state(), "here", chrono::Utc::now())
            .into_iter()
            .map(|target| (target.id, target.refused))
            .collect();
        assert_eq!(
            listed,
            [
                ("studio".to_string(), None),
                ("asleep".into(), Some("Offline")),
                ("old".into(), Some("Needs a newer Halterio")),
            ]
        );
    }

    #[test]
    fn a_row_names_the_computer_its_session_runs_on() {
        assert_eq!(corner_label("Running", None), "Running");
        assert_eq!(corner_label("Running", Some("Studio")), "Running on Studio");
        assert_eq!(corner_label("Done", Some("Studio")), "Studio · Done");
        assert_eq!(corner_label("", Some("Studio")), "Studio");
        assert_eq!(
            corner_label("5m", Some("Barbara’s old MacBook Pro")),
            "Barbara’s old M… · 5m"
        );
    }

    #[test]
    fn only_a_session_of_its_own_is_offered() {
        let mut state = state();
        assert!(is_offered(&state, "main"));
        assert!(!is_offered(&state, "side"));
        state.devices.retain(|device| device.id == "here");
        assert!(!is_offered(&state, "main"), "no other computer");
    }

    #[test]
    fn the_toast_says_whether_this_computer_is_still_needed() {
        let mut result = HandOffChatResult {
            chat: state().chats[0].clone(),
            working: true,
            cloned: false,
        };
        assert_eq!(
            done_copy("Fix login", "Studio", &result, Some(0)),
            "“Fix login” is now working on Studio. It no longer needs this computer."
        );
        result.working = false;
        result.cloned = true;
        assert_eq!(
            done_copy("Fix login", "Studio", &result, Some(1)),
            "“Fix login” is now on Studio. The project was cloned there. 1 other session is still working on this computer."
        );
        assert!(done_copy("x", "Studio", &result, None).ends_with("cloned there."));
    }
}
