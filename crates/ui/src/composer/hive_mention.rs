//! `@Scout` in a composer (H16, docs/design/hive.md §4): the `@` list offers
//! the bugs above attachments and files, a pick puts a bug chip in the text
//! (`halterio_proto::hive_handoff`), and a message holding one goes to that
//! bug's queue instead of this session. The shell says so and offers to move
//! this session into the bug's crew ([`ComposerEvent::HandedToBug`]).
//!
//! One bug per message: with a chip in the text, the list offers no more
//! bugs, and a second chip is only text. Text only for now: staged images,
//! files and review comments live on this session's computer. Not from a
//! side chat: its view doesn't carry the Hive.

use halterio_proto::hive::Species;
use halterio_proto::hive_handoff;

use super::*;

/// The `@` list shows at most this many bugs.
pub(crate) const SHOWN: usize = 5;

/// A bug the `@` list (or the selection menu) offers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BugRow {
    pub chat_id: String,
    pub name: String,
    pub species: Species,
}

/// The heading over the bugs in the `@` list.
pub(crate) const HEADING: &str = "Hive";

pub(crate) fn subline(name: &str) -> String {
    format!("Send this message to {name}")
}

pub(crate) fn send_tooltip(name: &str) -> String {
    format!("Send to {name}")
}

pub(crate) fn sent(name: &str) -> String {
    format!("Sent to {name}")
}

pub(crate) fn move_label(name: &str) -> String {
    format!("Move this session to {name}\u{2019}s crew")
}

pub(crate) fn not_text(name: &str) -> String {
    format!("Images, files and comments can\u{2019}t go to {name} yet. Send them in the session.")
}

pub(crate) fn not_later(name: &str) -> String {
    format!(
        "Send later doesn\u{2019}t go to a bug yet. Send it to {name} now, or take out @{name}."
    )
}

pub(crate) fn gone(name: &str) -> String {
    format!("{name} isn\u{2019}t in the Hive any more")
}

/// A bug's name: its session's title (the sidebar's `bug_name`).
fn name_of(chat: &halterio_proto::Chat) -> String {
    crate::transcript::single_line(chat.title.as_deref().unwrap_or("New bug"))
}

/// Every bug this view knows the session of, the oldest first, but `own`
/// (the session this is typed in) and the bug `own` is a conversation of
/// (H13).
pub(crate) fn bugs(state: &AppState, own: Option<&str>) -> Vec<BugRow> {
    let prefs = &state.sidebar_preferences;
    let own_bug =
        own.and_then(|own| halterio_proto::hive::bug_of(&prefs.hive_threads, &prefs.hive, own));
    let mut bugs: Vec<_> = prefs
        .hive
        .iter()
        .filter(|bug| Some(bug.session_id.as_str()) != own)
        .filter(|bug| Some(bug.session_id.as_str()) != own_bug)
        .filter_map(|bug| {
            let chat = state
                .chats
                .iter()
                .find(|chat| chat.id == bug.session_id && chat.is_top_level())?;
            Some((
                bug.created_at,
                BugRow {
                    chat_id: chat.id.clone(),
                    name: name_of(chat),
                    species: bug.species,
                },
            ))
        })
        .collect();
    bugs.sort_by_key(|(created, _)| *created);
    bugs.into_iter().map(|(_, row)| row).collect()
}

/// The bugs the `@` list offers for `query`: [`bugs`] whose name holds it
/// (any case), at most [`SHOWN`]. None while the query looks like a path,
/// so `@src/` and `@main.rs` find files.
pub(crate) fn bug_rows(state: &AppState, own: Option<&str>, query: &str) -> Vec<BugRow> {
    if query.contains(['/', '.']) {
        return Vec::new();
    }
    let wanted = query.to_lowercase();
    bugs(state, own)
        .into_iter()
        .filter(|bug| bug.name.to_lowercase().contains(&wanted))
        .take(SHOWN)
        .collect()
}

/// The chips the input draws for bug links.
pub(super) fn chip_links(raw: &str) -> Vec<FileMentionLink> {
    hive_handoff::mentions(raw)
        .into_iter()
        .map(|mention| FileMentionLink {
            range: mention.range,
            basename: mention.name,
            path: mention.chat_id,
            kind: ChipKind::Hive,
            attachment: None,
        })
        .collect()
}

impl Composer {
    /// The bugs the open `@` list offers, above attachments and files.
    pub(super) fn hive_mention_rows(&self, cx: &App) -> Vec<BugRow> {
        let Some(token) = self.mention.token.as_ref() else {
            return Vec::new();
        };
        // Editing a sent or queued message changes that message: it can't
        // go to a bug.
        if self.side_chat || self.message_edit.is_some() || self.editing_queued.is_some() {
            return Vec::new();
        }
        let text = self.input.read(cx).text();
        if hive_handoff::mentioned_bug(text).is_some() {
            return Vec::new();
        }
        let state = self.state.read(cx);
        bug_rows(state, state.selected_chat.as_deref(), &token.query)
    }

    /// Rows above the file results: bugs, then staged attachments.
    pub(super) fn mention_pinned(&self, cx: &App) -> usize {
        self.hive_mention_rows(cx).len() + self.mention_attachment_matches().len()
    }

    /// Accept row `active` when it is a bug: its chip replaces the token.
    pub(super) fn accept_hive_mention(&mut self, active: usize, cx: &mut Context<Self>) -> bool {
        let Some(token) = self.mention.token.clone() else {
            return false;
        };
        let Some(row) = self.hive_mention_rows(cx).into_iter().nth(active) else {
            return false;
        };
        let Some(link) = hive_handoff::mention_link(&row.name, &row.chat_id) else {
            return false;
        };
        self.input.update(cx, |input, cx| {
            input.replace_mention_link(token.range, &link, cx)
        });
        self.reset_mention(None, cx);
        cx.notify();
        true
    }

    /// The bug rows of the `@` popup, the first under the "Hive" heading.
    pub(super) fn render_hive_mention_rows(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        self.hive_mention_rows(cx)
            .into_iter()
            .enumerate()
            .map(|(ix, row)| {
                let selected = self.mention.active == Some(ix);
                let item = crate::popover::menu_row(theme, selected, format!("hive-mention-{ix}"))
                    .id(("hive-mention-result", ix))
                    .debug_selector(move || format!("hive-mention-{ix}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mention.active = Some(ix);
                        this.accept_mention(cx);
                    }))
                    .child(crate::popover::completion_row_content(
                        theme,
                        crate::shell::hive_face(row.species, 16.0, 1.6, None).into_any_element(),
                        row.name.clone().into(),
                        subline(&row.name).into(),
                    ));
                if ix > 0 {
                    return item.into_any_element();
                }
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(|| "hive-mention-heading".into())
                            .px(px(10.0))
                            .pt(px(4.0))
                            .pb(px(2.0))
                            .text_size(crate::typography::ui_rems(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(HEADING),
                    )
                    .child(item)
                    .into_any_element()
            })
            .collect()
    }

    /// The send button's tooltip while the text holds a bug chip.
    pub(super) fn hive_send_tooltip(&self, cx: &App) -> Option<SharedString> {
        if self.side_chat || self.message_edit.is_some() || self.editing_queued.is_some() {
            return None;
        }
        let bug = hive_handoff::mentioned_bug(self.input.read(cx).text())?;
        Some(send_tooltip(&bug.name).into())
    }

    /// Enter with a bug chip in the text: the message goes to that bug's
    /// queue, not this session. `false` when there is no chip (or it names
    /// this very session), for the ordinary send.
    pub(super) fn submit_hive_handoff(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        // A side chat's view doesn't carry the Hive: it offers no bugs, and
        // a pasted chip stays text.
        if self.side_chat {
            return false;
        }
        let Some(bug) = hive_handoff::mentioned_bug(text) else {
            return false;
        };
        let own = self.state.read(cx).selected_chat.clone();
        if own.as_deref() == Some(bug.chat_id.as_str()) {
            return false;
        }
        if !self.staged().is_empty() || !self.staged_comments(cx).is_empty() {
            crate::toast::show(cx, crate::toast::ToastKind::Error, not_text(&bug.name));
            return true;
        }
        // Only the chip (a second Enter right after picking the row):
        // nothing to send, and the draft stays.
        if hive_handoff::only_chips(&paste_card::expand(text)) {
            return true;
        }
        let known = {
            let state = self.state.read(cx);
            bugs(state, own.as_deref())
                .into_iter()
                .any(|row| row.chat_id == bug.chat_id)
        };
        if !known {
            crate::toast::show(cx, crate::toast::ToastKind::Error, gone(&bug.name));
            return true;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return true;
        };
        let source = own.as_deref().map(|id| {
            let state = self.state.read(cx);
            let title = state
                .chats
                .iter()
                .find(|chat| chat.id == id)
                .and_then(|chat| chat.title.clone())
                .unwrap_or_default();
            (title, id.to_owned())
        });
        let message = hive_handoff::handoff_message(
            &paste_card::expand(text),
            source
                .as_ref()
                .map(|(title, id)| (title.as_str(), id.as_str())),
        );
        // Taken now, so a second Enter can't send it twice; a failure puts
        // it back where it was typed.
        let key = self.current_key.clone();
        let typed = text.to_owned();
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.drafts.remove(&key);
        self.failure = None;
        cx.notify();
        // Held for the turn's end like every other row the desktop queues,
        // so it never cuts into the bug's running turn.
        let params = serde_json::json!({
            "chatId": bug.chat_id,
            "text": message,
            "holdForTurnEnd": true,
        });
        cx.spawn(async move |this, cx| {
            let reply = engine.client().call(methods::QUEUE_MESSAGE, params).await;
            this.update(cx, |composer, cx| {
                match reply {
                    Ok(_) => cx.emit(ComposerEvent::HandedToBug {
                        bug_id: bug.chat_id.clone(),
                        bug_name: bug.name.clone(),
                        from_chat_id: own,
                    }),
                    Err(err) => {
                        let message =
                            crate::user_error::rpc(&format!("send this to {}", bug.name), &err);
                        crate::toast::show(cx, crate::toast::ToastKind::Error, message);
                        composer.restore_handoff(&key, &typed, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    /// Send later with a bug chip: refused, so it never reaches this session
    /// instead of the bug.
    pub(super) fn refuse_later_handoff(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.side_chat {
            return false;
        }
        let Some(bug) = hive_handoff::mentioned_bug(text) else {
            return false;
        };
        if self.state.read(cx).selected_chat.as_deref() == Some(bug.chat_id.as_str()) {
            return false;
        }
        crate::toast::show(cx, crate::toast::ToastKind::Error, not_later(&bug.name));
        true
    }

    /// A hand-off that failed: its text goes back above whatever was typed
    /// since, in the draft it came from.
    fn restore_handoff(&mut self, key: &str, typed: &str, cx: &mut Context<Self>) {
        if key == self.current_key {
            let newer = self.input.read(cx).text().to_string();
            let text = background_send::restored_draft(typed, &newer);
            self.input.update(cx, |input, cx| input.set_text(&text, cx));
        } else {
            let draft = self.drafts.entry(key.to_owned()).or_default();
            *draft = background_send::restored_draft(typed, draft);
        }
    }
}

#[cfg(test)]
#[path = "hive_mention_tests.rs"]
mod tests;
