//! "By attention" organization (sidebar-redesign §3.6): Needs you → Running
//! → Recent. The grouping itself is `halterio_proto::view::attention_group`;
//! this module holds the open row in place (see there) and orders groups.

use super::*;
use halterio_proto::ChatIndicator;
use halterio_proto::view::{AttentionGroup, attention_group};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct AttentionHold {
    /// The open row and the group it is held in.
    held: Option<(String, AttentionGroup)>,
    /// Each row's group as last drawn: what a row is held at once opened,
    /// even when "seen" lands before the next frame.
    last_drawn: HashMap<String, AttentionGroup>,
}

impl Shell {
    /// Re-anchor the hold to the open row. Runs once per sidebar render,
    /// before rows are grouped.
    pub(super) fn sync_attention_hold(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_organization() != SidebarOrganization::ByAttention {
            self.attention_hold = AttentionHold::default();
            return;
        }
        let state = self.state.read(cx);
        let Some(selected) = state.selected_chat.clone() else {
            self.attention_hold.held = None;
            return;
        };
        // A row on the Working shelf is in no group to hold it in.
        if self.on_working_shelf(&selected, ChatIndicator::Working) {
            self.attention_hold.held = None;
            return;
        }
        let current = state
            .chats
            .iter()
            .find(|chat| chat.id == selected)
            .map(|chat| {
                AttentionGroup::of(side_chat_attention::attention_status(
                    state,
                    chat,
                    Utc::now(),
                ))
            });
        let Some(current) = current else {
            self.attention_hold.held = None;
            return;
        };
        let hold = &mut self.attention_hold;
        let held = match hold.held.take() {
            Some((id, group)) if id == selected => group.min(current),
            _ => hold
                .last_drawn
                .get(&selected)
                .copied()
                .map_or(current, |drawn| drawn.min(current)),
        };
        hold.held = Some((selected, held));
    }

    pub(super) fn attention_group_for(&self, chat_id: &str, status: ChatIndicator) -> AttentionGroup {
        let held = self
            .attention_hold
            .held
            .as_ref()
            .filter(|(id, _)| id == chat_id)
            .map(|(_, group)| *group);
        attention_group(status, held)
    }

    pub(super) fn record_attention_groups<'a>(
        &mut self,
        rows: impl IntoIterator<Item = (&'a str, AttentionGroup)>,
    ) {
        self.attention_hold.last_drawn = rows
            .into_iter()
            .map(|(id, group)| (id.to_string(), group))
            .collect();
    }
}

/// The `(key, label)` a row's group header carries.
pub(super) fn attention_group_entry(group: AttentionGroup) -> (String, String) {
    (group.key().to_string(), group.label().to_string())
}

/// Order attention groups most urgent first; anything else keeps its place
/// after them. Stable, so rows keep recency inside a group.
pub(super) fn sort_attention_groups<T>(groups: &mut [(Option<(String, String)>, T)]) {
    groups.sort_by_key(|(group, _)| {
        group
            .as_ref()
            .and_then(|(key, _)| AttentionGroup::from_key(key))
            .map_or(usize::MAX, |group| group as usize)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_sort_by_urgency_and_keep_their_rows() {
        let entry = |group| Some(attention_group_entry(group));
        let mut groups = vec![
            (entry(AttentionGroup::Recent), vec!["a", "b"]),
            (entry(AttentionGroup::NeedsYou), vec!["c"]),
            (entry(AttentionGroup::Running), vec!["d"]),
        ];
        sort_attention_groups(&mut groups);
        let order: Vec<_> = groups.iter().flat_map(|(_, rows)| rows.clone()).collect();
        assert_eq!(order, ["c", "d", "a", "b"]);
    }
}
