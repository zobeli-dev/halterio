//! Undo for inbox actions (docs/design/inbox.md, T2). Settling and snoozing,
//! alone or on a selection (T7), push an entry here once the engine took them;
//! the action's toast has an Undo button for that entry, and ⌘Z outside a text
//! field reverts the newest one that still applies. The stack lives in the
//! shell and dies with the window.

use super::*;

/// How far back ⌘Z reaches.
const MAX_ENTRIES: usize = 20;

/// A session given the title `title`; undoing puts `previous` back.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Retitle {
    pub chat_id: String,
    pub title: String,
    pub previous: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum UndoAction {
    /// These sessions were settled; undoing reopens them.
    Settled(Vec<String>),
    /// These sessions, each with the snooze it had, were snoozed until
    /// `until_ms`; undoing restores those rows, which keeps a woken session's
    /// place in the list.
    Snoozed {
        until_ms: i64,
        chats: Vec<(String, Option<i64>)>,
    },
    Retitled(Vec<Retitle>),
    /// These sessions were pinned, each with the custom section it left.
    Pinned(Vec<(String, Option<String>)>),
    /// These sessions were unpinned, each with the pin above it if any, top
    /// first, so that undoing rebuilds the order.
    Unpinned(Vec<(String, Option<String>)>),
    /// These sessions were deleted (moved to Recently deleted); undoing
    /// restores them.
    Deleted(Vec<String>),
    /// A line of `bug`'s "Needs you" was put off until `until_ms`, or let go
    /// (docs/design/hive.md §6, H19); undoing brings it back.
    NeedPutOff {
        bug: String,
        item: String,
        until_ms: Option<i64>,
    },
}

/// The op that brings a line put off or let go back.
pub(super) fn bring_back_op(bug: &str, item: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "snoozeHiveNeed", "chatId": bug, "item": item, "restore": true,
    })
}

impl UndoAction {
    /// What is left to undo now: another device may have reopened, deleted or
    /// woken these sessions since, and a snooze that ran out has nothing left
    /// to wake. `pins` are the sidebar's, which local workspaces keep in
    /// settings, so a pin write that failed leaves nothing to undo either.
    fn remaining(&self, state: &AppState, pins: &[String], now_ms: i64) -> Option<Self> {
        match self {
            Self::Settled(ids) => {
                let ids: Vec<_> = ids
                    .iter()
                    .filter(|id| {
                        state
                            .chats
                            .iter()
                            .any(|chat| chat.id == **id && chat.archived)
                    })
                    .cloned()
                    .collect();
                (!ids.is_empty()).then_some(Self::Settled(ids))
            }
            Self::Snoozed { until_ms, chats } => {
                let chats: Vec<_> = chats
                    .iter()
                    .filter(|(id, _)| {
                        *until_ms > now_ms
                            && state.snooze_until_ms(id) == Some(*until_ms)
                            && state.chats.iter().any(|chat| chat.id == *id)
                    })
                    .cloned()
                    .collect();
                (!chats.is_empty()).then_some(Self::Snoozed {
                    until_ms: *until_ms,
                    chats,
                })
            }
            // A rename since then isn't ours to take back.
            Self::Retitled(titles) => {
                let titles: Vec<_> = titles
                    .iter()
                    .filter(|retitle| {
                        state.chats.iter().any(|chat| {
                            chat.id == retitle.chat_id
                                && chat.title.as_ref() == Some(&retitle.title)
                        })
                    })
                    .cloned()
                    .collect();
                (!titles.is_empty()).then_some(Self::Retitled(titles))
            }
            Self::Pinned(chats) => {
                let chats: Vec<_> = chats
                    .iter()
                    .filter(|(id, _)| pins.contains(id))
                    .cloned()
                    .collect();
                (!chats.is_empty()).then_some(Self::Pinned(chats))
            }
            Self::Unpinned(chats) => {
                let chats: Vec<_> = chats
                    .iter()
                    .filter(|(id, _)| {
                        !pins.contains(id) && state.chats.iter().any(|chat| chat.id == *id)
                    })
                    .cloned()
                    .collect();
                (!chats.is_empty()).then_some(Self::Unpinned(chats))
            }
            // Restored or removed for good since: nothing left to bring back.
            Self::Deleted(ids) => {
                let ids: Vec<_> = ids
                    .iter()
                    .filter(|id| {
                        state.sidebar_preferences.trash.iter().any(|row| row.session_id == **id)
                    })
                    .cloned()
                    .collect();
                (!ids.is_empty()).then_some(Self::Deleted(ids))
            }
            // Back already, or its bug dropped it: nothing to bring back.
            Self::NeedPutOff { bug, item, .. } => state
                .sidebar_preferences
                .hive_needs
                .iter()
                .any(|needs| {
                    needs.session_id == *bug
                        && needs.items.contains(item)
                        && needs.is_hidden(item, now_ms)
                })
                .then(|| self.clone()),
        }
    }

    fn done_message(&self) -> String {
        match self {
            Self::Settled(ids) if ids.len() == 1 => "Session settled".into(),
            Self::Settled(ids) => format!("{} sessions settled", ids.len()),
            Self::Snoozed { until_ms, chats } => {
                let until = sidebar_snooze::local_ms(*until_ms)
                    .map(|at| sidebar_snooze::wake_label(at, chrono::Local::now()))
                    .unwrap_or_default();
                match chats.len() {
                    1 => format!("Snoozed until {until}"),
                    count => format!("{count} sessions snoozed until {until}"),
                }
            }
            Self::Retitled(titles) if titles.len() == 1 => "Title regenerated".into(),
            Self::Retitled(titles) => format!("{} titles regenerated", titles.len()),
            Self::Pinned(chats) if chats.len() == 1 => "Session pinned".into(),
            Self::Pinned(chats) => format!("{} sessions pinned", chats.len()),
            Self::Unpinned(chats) if chats.len() == 1 => "Session unpinned".into(),
            Self::Unpinned(chats) => format!("{} sessions unpinned", chats.len()),
            Self::Deleted(ids) if ids.len() == 1 => "Session deleted".into(),
            Self::Deleted(ids) => format!("{} sessions deleted", ids.len()),
            Self::NeedPutOff { until_ms: None, .. } => "Let go".into(),
            Self::NeedPutOff {
                until_ms: Some(until_ms),
                ..
            } => {
                let until = sidebar_snooze::local_ms(*until_ms)
                    .map(|at| sidebar_snooze::wake_label(at, chrono::Local::now()))
                    .unwrap_or_default();
                format!("Put off until {until}")
            }
        }
    }

    /// After `count` of the action's reverts went through.
    fn undone_message(&self, count: usize) -> String {
        match self {
            Self::Settled(_) if count == 1 => "Session reopened".into(),
            Self::Settled(_) => format!("{count} sessions reopened"),
            Self::Snoozed { .. } if count == 1 => "Snooze undone".into(),
            Self::Snoozed { .. } => format!("{count} snoozes undone"),
            Self::Retitled(_) if count == 1 => "Title put back".into(),
            Self::Retitled(_) => format!("{count} titles put back"),
            Self::Pinned(_) if count == 1 => "Session unpinned".into(),
            Self::Pinned(_) => format!("{count} sessions unpinned"),
            Self::Unpinned(_) if count == 1 => "Session pinned".into(),
            Self::Unpinned(_) => format!("{count} sessions pinned"),
            Self::Deleted(_) if count == 1 => "Session restored".into(),
            Self::Deleted(_) => format!("{count} sessions restored"),
            Self::NeedPutOff { .. } => "Line brought back".into(),
        }
    }

    /// Pins have their own write queue, and live in settings on a local
    /// workspace, so they don't revert through [`Self::revert_ops`].
    fn reverts_pins(&self) -> bool {
        matches!(self, Self::Pinned(_) | Self::Unpinned(_))
    }

    fn revert_ops(&self) -> Vec<((), serde_json::Value)> {
        match self {
            Self::Settled(ids) => ids
                .iter()
                .map(|id| {
                    let op = serde_json::json!({ "op": "setChatArchived", "chatId": id, "archived": false });
                    ((), op)
                })
                .collect(),
            Self::Snoozed { chats, .. } => chats
                .iter()
                .map(|(id, previous_ms)| {
                    let op = serde_json::json!({ "op": "setChatSnooze", "chatId": id, "until": previous_ms });
                    ((), op)
                })
                .collect(),
            Self::Retitled(titles) => titles
                .iter()
                .map(|retitle| {
                    let op = serde_json::json!({
                        "op": "renameChat", "chatId": retitle.chat_id, "title": retitle.previous,
                    });
                    ((), op)
                })
                .collect(),
            Self::Deleted(ids) => ids
                .iter()
                .map(|id| ((), serde_json::json!({ "op": "restoreChat", "chatId": id })))
                .collect(),
            Self::NeedPutOff { bug, item, .. } => vec![((), bring_back_op(bug, item))],
            Self::Pinned(_) | Self::Unpinned(_) => Vec::new(),
        }
    }
}

#[derive(Debug)]
struct UndoEntry {
    id: u64,
    /// The toast offering this entry's Undo button, closed once it's undone.
    toast: Option<u64>,
    action: UndoAction,
}

#[derive(Debug, Default)]
pub(super) struct UndoStack {
    entries: Vec<UndoEntry>,
    next_id: u64,
    /// Sessions this window asked to settle, until the engine answers.
    settling: std::collections::HashSet<String>,
    /// The session on screen and whether it's settled, to see it settle.
    on_screen: Option<(String, bool)>,
}

impl UndoStack {
    fn reserve_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn push(&mut self, entry: UndoEntry) {
        self.entries.push(entry);
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }

    /// Take the entry behind a toast's Undo button.
    fn take(&mut self, id: u64) -> Option<UndoEntry> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

    /// Whether this window settled `id`, so its own toast covers it.
    fn settled_here(&self, id: &str) -> bool {
        self.settling.contains(id)
            || self.entries.iter().any(|entry| {
                matches!(&entry.action, UndoAction::Settled(ids) if ids.iter().any(|known| known == id))
            })
    }

    /// Take the newest entry that still has something to undo, dropping the
    /// stale ones above it.
    fn pop_newest(
        &mut self,
        remaining: impl Fn(&UndoAction) -> Option<UndoAction>,
    ) -> Option<UndoEntry> {
        while let Some(mut entry) = self.entries.pop() {
            if let Some(action) = remaining(&entry.action) {
                entry.action = action;
                return Some(entry);
            }
        }
        None
    }
}

impl Shell {
    /// Send Mutate ops one after another on a task of their own: the
    /// [`Shell::mutate`] slot drops the task it replaces, and with it the reply
    /// an undo entry waits for. `done` gets the keys of the ops that went
    /// through, before any failure shows, in place of a success toast.
    fn mutate_each<K: 'static>(
        &mut self,
        ops: Vec<(K, serde_json::Value)>,
        verb: &'static str,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Vec<K>, &mut Context<Self>) + 'static,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            cx.notify();
            return;
        };
        let total = ops.len();
        let action = match verb {
            "undo" => "undo that".to_string(),
            verb => format!("{verb} the session"),
        };
        cx.spawn(async move |this, cx| {
            let mut applied = Vec::with_capacity(total);
            let mut errors = Vec::new();
            for (key, params) in ops {
                match engine.client().call(methods::MUTATE, params).await {
                    Ok(_) => applied.push(key),
                    Err(err) => errors.push(crate::user_error::rpc(&action, &err)),
                }
            }
            this.update(cx, |this, cx| {
                let current = this.state.read(cx).engine();
                if !current.is_some_and(|current| current.same_connection(&engine)) {
                    return;
                }
                if !applied.is_empty() {
                    done(this, applied, cx);
                }
                let notice = match errors.as_slice() {
                    [] => None,
                    [error] if total == 1 => Some(error.clone()),
                    errors => Some(format!(
                        "Couldn’t {verb} {} sessions. Try again.",
                        errors.len()
                    )),
                };
                if let Some(notice) = notice {
                    this.show_notice(crate::toast::ToastKind::Error, notice, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settle `ids`, then offer to undo the ones the engine took. A bug in
    /// the Hive never settles: it is left out, and the toast says why.
    pub(super) fn settle_chats(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (bugs, ids): (Vec<String>, Vec<String>) =
            ids.into_iter().partition(|id| state.is_hive_bug(id));
        if let Some(bug) = bugs.first() {
            let name = state
                .chats
                .iter()
                .find(|chat| chat.id == *bug)
                .and_then(|chat| chat.title.clone());
            let message = halterio_proto::hive::settle_refusal(name.as_deref());
            self.show_notice(crate::toast::ToastKind::Info, message, cx);
        }
        if ids.is_empty() {
            return;
        }
        self.undo_stack.settling.extend(ids.iter().cloned());
        let ops = ids
            .into_iter()
            .map(|id| {
                let op =
                    serde_json::json!({ "op": "setChatArchived", "chatId": id, "archived": true });
                (id, op)
            })
            .collect();
        self.mutate_each(ops, "settle", cx, |this, settled, cx| {
            this.offer_undo(UndoAction::Settled(settled.clone()), cx);
            for id in &settled {
                this.undo_stack.settling.remove(id);
            }
        });
    }

    /// Delete `ids` (to Recently deleted), then offer to undo the ones the
    /// engine took.
    pub(super) fn trash_chats(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let ops = ids
            .into_iter()
            .map(|id| {
                let op = serde_json::json!({ "op": "trashChat", "chatId": id });
                (id, op)
            })
            .collect();
        self.mutate_each(ops, "delete", cx, |this, deleted, cx| {
            this.offer_undo(UndoAction::Deleted(deleted), cx);
        });
    }

    /// The session on screen settled without this window asking: its pull
    /// request merged (docs/design/inbox.md, T3), or another device did it. It
    /// mustn't vanish unexplained, so it gets the toast a settle here would. A
    /// session out of sight has its row in the Settled shelf.
    pub(super) fn notice_outside_settle(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(chat) = state.selected_chat_row() else {
            self.undo_stack.on_screen = None;
            return;
        };
        let seen = self
            .undo_stack
            .on_screen
            .as_ref()
            .filter(|(id, _)| *id == chat.id)
            .map(|(_, settled)| *settled);
        if seen == Some(chat.archived) {
            return;
        }
        let id = chat.id.clone();
        let settled_now = seen == Some(false) && chat.archived;
        let merged = state
            .session_pull_requests(&id)
            .any(|link| link.is_visible() && link.is_merged());
        let preferences = &state.sidebar_preferences;
        let touched = halterio_proto::settle::last_touched(chat, &preferences.snoozes);
        let idle_days = preferences
            .settle
            .idle_long_enough(touched, chrono::Utc::now())
            .then_some(preferences.settle.idle_days);
        self.undo_stack.on_screen = Some((id.clone(), chat.archived));
        if !settled_now || self.undo_stack.settled_here(&id) {
            return;
        }
        let action = UndoAction::Settled(vec![id]);
        let message = match (merged, idle_days) {
            (true, _) => "Pull request merged, session settled".to_owned(),
            (false, Some(1)) => "Idle for a day, session settled".to_owned(),
            (false, Some(days)) => format!("Idle for {days} days, session settled"),
            (false, None) => action.done_message(),
        };
        self.offer_undo_saying(action, message, cx);
    }

    /// Snooze `ids` until `until_ms`, then offer to undo the ones the engine took.
    pub(super) fn snooze_chats_until(
        &mut self,
        ids: Vec<String>,
        until_ms: i64,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let ops = ids
            .into_iter()
            .map(|id| {
                let previous_ms = state.snooze_until_ms(&id);
                let op =
                    serde_json::json!({ "op": "setChatSnooze", "chatId": id, "until": until_ms });
                ((id, previous_ms), op)
            })
            .collect();
        self.mutate_each(ops, "snooze", cx, move |this, chats, cx| {
            this.offer_undo(UndoAction::Snoozed { until_ms, chats }, cx);
        });
    }

    /// Wake `ids` now. Like Wake now on one session, it has no undo.
    pub(super) fn wake_chats(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let ops = ids
            .into_iter()
            .map(|id| {
                let op = serde_json::json!({ "op": "setChatSnooze", "chatId": id, "until": null });
                ((), op)
            })
            .collect();
        self.mutate_each(ops, "wake", cx, |_, _, _| {});
    }

    /// Pin or unpin `ids`, top row first so that they keep their order, then
    /// offer to undo the ones that changed. The writes are optimistic, so a
    /// failure comes later, with its own toast and nothing left to undo.
    pub(super) fn pin_chats(&mut self, ids: Vec<String>, pinned: bool, cx: &mut Context<Self>) {
        let pins = self.active_sidebar_pins(cx);
        let sections = self.active_sidebar_sections(cx);
        let changing: Vec<(String, Option<String>)> = ids
            .into_iter()
            .filter(|id| pins.contains(id) != pinned)
            .map(|id| {
                let mark = if pinned {
                    sections
                        .iter()
                        .find(|section| section.session_ids.contains(&id))
                        .map(|section| section.id.clone())
                } else {
                    pins.iter()
                        .position(|pin| *pin == id)
                        .and_then(|index| index.checked_sub(1))
                        .map(|above| pins[above].clone())
                };
                (id, mark)
            })
            .collect();
        for (id, _) in &changing {
            self.set_chat_pinned(id.clone(), pinned, cx);
        }
        let pins = self.active_sidebar_pins(cx);
        let changed: Vec<_> = changing
            .into_iter()
            .filter(|(id, _)| pins.contains(id) == pinned)
            .collect();
        if !changed.is_empty() {
            let action = if pinned {
                UndoAction::Pinned(changed)
            } else {
                UndoAction::Unpinned(changed)
            };
            self.offer_undo(action, cx);
        }
    }

    /// Undo a pin action, returning how many sessions went back.
    fn revert_pins(&mut self, action: &UndoAction, cx: &mut Context<Self>) -> usize {
        use halterio_proto::SidebarPinChange;
        self.cancel_pinned_session_drag(cx);
        let Some(profile) = self.active_sidebar_pin_profile_key(cx) else {
            return 0;
        };
        let mut reverted = 0;
        match action {
            UndoAction::Pinned(chats) => {
                for (id, section) in chats {
                    let change = SidebarPinChange::Unpin {
                        session_id: id.clone(),
                    };
                    if self.apply_sidebar_pin_change(profile.clone(), change, cx) {
                        reverted += 1;
                        if let Some(section) = section {
                            self.assign_sidebar_section(id, Some(section), cx);
                        }
                    }
                }
            }
            UndoAction::Unpinned(chats) => {
                for (id, above) in chats {
                    // No pin above: it was the first, and a pin with neither
                    // neighbor would land last.
                    let before = above
                        .is_none()
                        .then(|| self.active_sidebar_pins(cx).first().cloned())
                        .flatten();
                    let change = SidebarPinChange::Pin {
                        session_id: id.clone(),
                        after: above.clone(),
                        before,
                    };
                    if self.apply_sidebar_pin_change(profile.clone(), change, cx) {
                        reverted += 1;
                    }
                }
            }
            _ => {}
        }
        reverted
    }

    /// Record `action` and show its toast with an Undo button.
    pub(super) fn offer_undo(&mut self, action: UndoAction, cx: &mut Context<Self>) {
        let message = action.done_message();
        self.offer_undo_saying(action, message, cx);
    }

    pub(super) fn offer_undo_saying(
        &mut self,
        action: UndoAction,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let id = self.undo_stack.reserve_id();
        let shell = cx.entity().downgrade();
        let toast = crate::toast::show_undo(
            cx,
            crate::toast::ToastKind::Info,
            message,
            move |_, cx| {
                shell.update(cx, |shell, cx| shell.undo_entry(id, cx)).ok();
            },
        );
        self.undo_stack.push(UndoEntry { id, toast, action });
    }

    /// A toast's Undo button.
    fn undo_entry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.undo_stack.take(id) else {
            return;
        };
        let now_ms = Utc::now().timestamp_millis();
        let pins = self.active_sidebar_pins(cx);
        let Some(action) = entry.action.remaining(self.state.read(cx), &pins, now_ms) else {
            return;
        };
        if action.reverts_pins() {
            self.revert_pins(&action, cx);
        } else {
            self.mutate_each(action.revert_ops(), "undo", cx, |_, _, _| {});
        }
    }

    /// ⌘Z, and Edit → Undo, once no text field took it. Quiet under an overlay
    /// that owns the keyboard, like the other session shortcuts.
    pub(super) fn undo_newest(&mut self, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) || self.chat_rename.is_some() {
            return;
        }
        let now_ms = Utc::now().timestamp_millis();
        let pins = self.active_sidebar_pins(cx);
        let state = self.state.read(cx);
        let Some(entry) = self
            .undo_stack
            .pop_newest(|action| action.remaining(state, &pins, now_ms))
        else {
            return;
        };
        if let Some(toast) = entry.toast {
            crate::toast::dismiss(toast, cx);
        }
        let action = entry.action;
        if action.reverts_pins() {
            let reverted = self.revert_pins(&action, cx);
            if reverted > 0 {
                let message = action.undone_message(reverted);
                self.show_notice(crate::toast::ToastKind::Info, message, cx);
            }
        } else {
            self.mutate_each(
                action.revert_ops(),
                "undo",
                cx,
                move |this, reverted, cx| {
                    // The row may be out of sight, or the toast long gone.
                    let message = action.undone_message(reverted.len());
                    this.show_notice(crate::toast::ToastKind::Info, message, cx);
                },
            );
        }
        cx.notify();
    }

    /// Fixture hook: offer to undo settling `chat_id`.
    pub fn fixture_offer_undo(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.offer_undo(UndoAction::Settled(vec![chat_id]), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, ids: &[&str]) -> UndoEntry {
        UndoEntry {
            id,
            toast: None,
            action: UndoAction::Settled(ids.iter().map(|id| id.to_string()).collect()),
        }
    }

    #[test]
    fn the_stack_stays_small_and_takes_entries_by_id() {
        let mut stack = UndoStack::default();
        for id in 0..(MAX_ENTRIES as u64 + 2) {
            stack.push(entry(id, &["a"]));
        }
        assert_eq!(stack.entries.len(), MAX_ENTRIES);
        assert_eq!(stack.entries[0].id, 2, "the oldest entries fall off");
        assert_eq!(stack.take(5).map(|entry| entry.id), Some(5));
        assert!(stack.take(5).is_none());
    }

    #[test]
    fn a_title_can_go_back_until_someone_renames_the_session() {
        let action = UndoAction::Retitled(vec![Retitle {
            chat_id: "a".into(),
            title: "New".into(),
            previous: "Old".into(),
        }]);
        let mut state = state_with(&[("a", false)], None);
        assert!(action.remaining(&state, &[], 0).is_none(), "not this title yet");
        state.chats[0].title = Some("New".into());
        assert_eq!(action.remaining(&state, &[], 0), Some(action.clone()));
        state.chats[0].title = Some("By hand".into());
        assert!(action.remaining(&state, &[], 0).is_none());
        let ops = action.revert_ops();
        assert_eq!(ops[0].1["op"], "renameChat");
        assert_eq!(ops[0].1["title"], "Old");
    }

    #[test]
    fn newest_skips_entries_with_nothing_left() {
        let mut stack = UndoStack::default();
        stack.push(entry(1, &["a"]));
        stack.push(entry(2, &["b"]));
        stack.push(entry(3, &["c"]));
        let popped = stack
            .pop_newest(|action| {
                (*action == UndoAction::Settled(vec!["b".into()])).then(|| action.clone())
            })
            .unwrap();
        assert_eq!(popped.id, 2);
        assert_eq!(stack.entries.len(), 1, "the stale entry above it is gone");
    }

    fn state_with(chats: &[(&str, bool)], snooze: Option<(&str, i64)>) -> AppState {
        let mut state = AppState::new();
        state.chats = chats
            .iter()
            .map(|(id, archived)| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "deviceId": "local", "archived": archived,
                    "createdAt": chrono::Utc::now(),
                }))
                .unwrap()
            })
            .collect();
        state.sidebar_preferences.snoozes = snooze
            .into_iter()
            .map(|(id, until_ms)| halterio_proto::snooze::SidebarSnooze {
                session_id: id.into(),
                until_ms,
            })
            .collect();
        state
    }

    #[test]
    fn a_settle_only_undoes_the_sessions_still_settled() {
        let state = state_with(&[("a", true), ("b", false)], None);
        let action = UndoAction::Settled(vec!["a".into(), "b".into(), "gone".into()]);
        assert_eq!(
            action.remaining(&state, &[], 0),
            Some(UndoAction::Settled(vec!["a".into()]))
        );
        let state = state_with(&[("a", false)], None);
        assert_eq!(action.remaining(&state, &[], 0), None);
    }

    #[test]
    fn a_snooze_undoes_only_while_it_still_runs() {
        let action = UndoAction::Snoozed {
            until_ms: 5_000,
            chats: vec![("a".into(), None)],
        };
        let state = state_with(&[("a", false)], Some(("a", 5_000)));
        assert_eq!(action.remaining(&state, &[], 1_000), Some(action.clone()));
        assert_eq!(action.remaining(&state, &[], 5_000), None, "it ran out");
        let woken = state_with(&[("a", false)], None);
        assert_eq!(action.remaining(&woken, &[], 1_000), None);
        let resnoozed = state_with(&[("a", false)], Some(("a", 9_000)));
        assert_eq!(action.remaining(&resnoozed, &[], 1_000), None);
    }

    #[test]
    fn a_bulk_snooze_undoes_only_the_sessions_still_on_it() {
        let action = UndoAction::Snoozed {
            until_ms: 5_000,
            chats: vec![("a".into(), None), ("b".into(), Some(2_000))],
        };
        let state = state_with(&[("a", false), ("b", false)], Some(("b", 5_000)));
        assert_eq!(
            action.remaining(&state, &[], 1_000),
            Some(UndoAction::Snoozed {
                until_ms: 5_000,
                chats: vec![("b".into(), Some(2_000))],
            })
        );
        let ops = action.revert_ops();
        assert_eq!(ops[0].1["until"], serde_json::Value::Null);
        assert_eq!(ops[1].1["until"], 2_000);
    }

    #[test]
    fn a_pin_undoes_only_while_the_sidebar_still_shows_it() {
        let state = state_with(&[("a", false), ("b", false)], None);
        let pinned = UndoAction::Pinned(vec![("a".into(), None), ("b".into(), None)]);
        assert_eq!(
            pinned.remaining(&state, &["b".to_owned()], 0),
            Some(UndoAction::Pinned(vec![("b".into(), None)]))
        );
        assert_eq!(pinned.remaining(&state, &[], 0), None, "the write failed");
        let unpinned = UndoAction::Unpinned(vec![("a".into(), None), ("gone".into(), None)]);
        assert_eq!(
            unpinned.remaining(&state, &[], 0),
            Some(UndoAction::Unpinned(vec![("a".into(), None)]))
        );
    }

    #[test]
    fn reverting_a_snooze_restores_the_row_it_replaced() {
        let op = |previous_ms| {
            UndoAction::Snoozed {
                until_ms: 5_000,
                chats: vec![("a".into(), previous_ms)],
            }
            .revert_ops()
            .remove(0)
            .1
        };
        assert_eq!(op(None)["until"], serde_json::Value::Null);
        assert_eq!(op(Some(1_000))["until"], 1_000);
    }

    fn undo_shell(
        cx: &mut gpui::TestAppContext,
        dir: &std::path::Path,
    ) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            apply_keymap(
                cx,
                &KeymapConfig::default(),
                ComposerSendBehavior::default(),
            );
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    /// One settled session with its undo entry.
    fn seed_settled(shell: &mut Shell, cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, _| {
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "a", "deviceId": "local", "archived": true,
                    "createdAt": "2026-10-30T00:00:00Z",
                }))
                .unwrap(),
            ];
        });
        shell.fixture_offer_undo("a".into(), cx);
    }

    #[gpui::test]
    fn a_bug_in_the_hive_is_left_out_of_a_settle(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (_replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.set_test_engine(engine);
                    state.chats = ["bug", "plain"]
                        .iter()
                        .map(|id| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "deviceId": "local", "archived": false,
                                "title": if *id == "bug" { "Scout" } else { "Plain" },
                                "createdAt": "2026-10-30T00:00:00Z",
                            }))
                            .unwrap()
                        })
                        .collect();
                    state.sidebar_preferences.hive = vec![
                        serde_json::from_value(serde_json::json!({
                            "sessionId": "bug", "species": "bee",
                            "createdAt": "2026-10-30T00:00:00Z",
                        }))
                        .unwrap(),
                    ];
                    state.selected_chat = Some("bug".into());
                    assert!(state.archivable_selected_chat().is_none(), "no Settle for a bug");
                });
                shell.settle_chats(vec!["bug".into(), "plain".into()], cx);
            })
            .unwrap();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setChatArchived");
        assert_eq!(request["params"]["chatId"], "plain");
        assert!(requests.try_recv().is_err(), "nothing is sent for the bug");
        window
            .update(&mut cx, |_, _, cx| {
                assert!(
                    crate::toast::messages(cx).iter().any(|message| message
                        .contains("Scout is in the Hive, and a bug doesn’t settle")),
                    "{:?}",
                    crate::toast::messages(cx)
                );
            })
            .unwrap();
    }

    fn undo_key() -> &'static str {
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        }
    }

    #[gpui::test]
    fn the_shortcut_reopens_the_newest_settle(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                shell
                    .state
                    .update(cx, |state, _| state.set_test_engine(engine));
                seed_settled(shell, cx);
                window.focus(&shell.shortcut_focus, cx);
            })
            .unwrap();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        cx.simulate_keystrokes(undo_key());
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setChatArchived");
        assert_eq!(request["params"]["chatId"], "a");
        assert_eq!(request["params"]["archived"], false);
        window
            .update(&mut cx, |shell, _, cx| {
                assert!(shell.undo_stack.entries.is_empty());
                assert!(
                    crate::toast::messages(cx).is_empty(),
                    "its toast closes, and nothing claims success yet"
                );
            })
            .unwrap();
        let reply = serde_json::json!({"id":request["id"],"ok":{"ok":true}}).to_string();
        runtime.block_on(async {
            replies.send(reply).await.unwrap();
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
        window
            .update(&mut cx, |_, _, cx| {
                assert_eq!(crate::toast::messages(cx), ["Session reopened"]);
            })
            .unwrap();
    }

    /// `a` on screen, open, and then settled by `settle`.
    fn settle_on_screen(
        shell: &mut Shell,
        settle: impl FnOnce(&mut Shell, &mut Context<Shell>),
        cx: &mut Context<Shell>,
    ) {
        shell.state.update(cx, |state, _| {
            state.chats = state_with(&[("a", false)], None).chats;
            state.selected_chat = Some("a".into());
        });
        shell.notice_outside_settle(cx);
        settle(shell, cx);
        shell.state.update(cx, |state, _| state.chats[0].archived = true);
        shell.notice_outside_settle(cx);
    }

    #[gpui::test]
    fn a_merge_settling_the_session_on_screen_can_be_undone(cx: &mut gpui::TestAppContext) {
        use halterio_proto::session_pull_requests::{PullRequestLinkSource, SessionPullRequest};
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    let url = "https://github.com/acme/app/pull/12";
                    let summary = serde_json::json!({
                        "provider": "github", "number": 12, "title": "t", "url": url,
                        "state": "merged", "baseRef": "main", "headRef": "b",
                    });
                    state.sidebar_preferences.pull_requests = vec![SessionPullRequest {
                        session_id: "a".into(),
                        url: url.into(),
                        source: PullRequestLinkSource::Created,
                        linked_at_ms: 1,
                        summary: Some(serde_json::from_value(summary).unwrap()),
                    }];
                });
                settle_on_screen(shell, |_, _| {}, cx);
                assert_eq!(
                    crate::toast::messages(cx),
                    ["Pull request merged, session settled"]
                );
                assert_eq!(
                    shell.undo_stack.entries[0].action,
                    UndoAction::Settled(vec!["a".into()])
                );
                // Noticed once: later state changes offer nothing more.
                shell.notice_outside_settle(cx);
                assert_eq!(shell.undo_stack.entries.len(), 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn an_idle_settle_says_why(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                settle_on_screen(
                    shell,
                    |shell, cx| {
                        shell.state.update(cx, |state, _| {
                            let long_ago = chrono::Utc::now() - chrono::Duration::days(4);
                            state.chats[0].created_at = long_ago;
                            state.chats[0].last_message_at = Some(long_ago);
                        });
                    },
                    cx,
                );
                assert_eq!(
                    crate::toast::messages(cx),
                    ["Idle for 3 days, session settled"]
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_settle_from_this_window_keeps_its_own_toast(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                settle_on_screen(
                    shell,
                    |shell, _| {
                        shell.undo_stack.settling.insert("a".into());
                    },
                    cx,
                );
                assert!(crate::toast::messages(cx).is_empty());
                assert!(shell.undo_stack.entries.is_empty());
            })
            .unwrap();
    }

    #[gpui::test]
    fn only_the_session_on_screen_gets_a_toast(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.chats = state_with(&[("a", false), ("b", true)], None).chats;
                    state.selected_chat = Some("a".into());
                });
                shell.notice_outside_settle(cx);
                // Opening a session that's already settled isn't a settle.
                shell.state.update(cx, |state, _| state.selected_chat = Some("b".into()));
                shell.notice_outside_settle(cx);
                assert!(crate::toast::messages(cx).is_empty());
            })
            .unwrap();
    }

    #[gpui::test]
    fn an_overlay_keeps_the_shortcut(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                seed_settled(shell, cx);
                shell.section_menu = Some(("a".into(), gpui::point(px(0.0), px(0.0))));
                shell.undo_newest(cx);
                assert_eq!(
                    shell.undo_stack.entries.len(),
                    1,
                    "an overlay owns the keys"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_terminal_keeps_its_control_z(cx: &mut gpui::TestAppContext) {
        let context = gpui::KeyContext::parse("Terminal").unwrap();
        cx.update(|cx| {
            apply_keymap(
                cx,
                &KeymapConfig::default(),
                ComposerSendBehavior::default(),
            );
            let stack = [gpui::KeyContext::parse(SHELL_KEY_CONTEXT).unwrap(), context];
            let key = gpui::Keystroke::parse(undo_key()).unwrap();
            let (bindings, _) = cx
                .key_bindings()
                .borrow()
                .bindings_for_input(&[key], &stack);
            assert!(bindings.is_empty(), "the key must reach the terminal");
        });
    }

    #[gpui::test]
    fn a_failed_settle_offers_no_undo(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let dir = tempfile::tempdir().unwrap();
        let window = undo_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell
                    .state
                    .update(cx, |state, _| state.set_test_engine(engine));
                shell.settle_chats(vec!["a".into(), "b".into()], cx);
            })
            .unwrap();
        for (expected, reply) in [("a", r#""err":"rejected""#), ("b", r#""ok":{"ok":true}"#)] {
            cx.run_until_parked();
            let request: serde_json::Value =
                serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(request["params"]["chatId"], expected);
            let id = &request["id"];
            let reply = format!("{{\"id\":{id},{reply}}}");
            runtime.block_on(async {
                replies.send(reply).await.unwrap();
                while replies.capacity() < replies.max_capacity() {
                    tokio::task::yield_now().await;
                }
            });
        }
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.undo_stack.entries.len(), 1);
                assert_eq!(
                    shell.undo_stack.entries[0].action,
                    UndoAction::Settled(vec!["b".into()]),
                    "only what the engine took can be undone"
                );
                assert_eq!(
                    crate::toast::messages(cx),
                    ["Session settled", "Couldn’t settle 1 sessions. Try again."]
                );
            })
            .unwrap();
    }
}
