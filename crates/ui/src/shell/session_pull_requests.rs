//! The pull requests attached to a session, in its session card: each one with
//! its state and number, opening in the session's pane, and "Link pull request"
//! for one Halterio didn't see created (docs/design/inbox.md). A session with no
//! link of its own shows the pull request its branch resolves to.

use super::session_info::{info_row, row_glyph};
use super::*;
use crate::change_requests::ChangeRequestBadgeModel;
use crate::composer::{ComposerInput, ComposerInputEvent};
use halterio_proto::session_pull_requests::pull_request_ref;

/// The card's "Link pull request" field, while open.
pub(super) struct PullRequestLinkInput {
    chat_id: String,
    input: Entity<ComposerInput>,
    invalid: bool,
    _events: Subscription,
}

impl Shell {
    /// "Settle on merge" in the session menu, once the open session has a pull
    /// request to wait for (docs/design/inbox.md, T3). The menu stays up so the
    /// check can answer.
    pub(super) fn render_settle_on_merge_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let open = state.chats.iter().any(|chat| chat.id == chat_id && !chat.archived);
        if !open || !state.session_pull_requests(chat_id).any(|link| link.is_visible()) {
            return None;
        }
        let on = state.sidebar_preferences.settle.settles_on_merge(chat_id);
        let id = chat_id.to_owned();
        Some(
            popover::menu_row(theme, false, format!("chat-menu-settle-on-merge-{chat_id}"))
                .id("chat-menu-settle-on-merge")
                .debug_selector(|| "chat-menu-settle-on-merge".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let op = serde_json::json!({
                        "op": "setChatSettleOnMerge", "chatId": id, "on": !on,
                    });
                    this.mutate(op, cx);
                }))
                .child(
                    icon(icons::PULL_REQUEST)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(div().flex_1().child(SharedString::from("Settle on merge")))
                .child(div().w(px(14.0)).flex_none().when(on, |el| {
                    el.child(
                        icon(icons::CHECK)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                }))
                .into_any_element(),
        )
    }

    pub(super) fn session_info_pull_request_rows(
        &self,
        chat: &halterio_proto::Chat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (linked, branch) = {
            let state = self.state.read(cx);
            let linked: Vec<_> = state.session_pull_requests(&chat.id).cloned().collect();
            let branch = linked
                .is_empty()
                .then(|| state.change_request_for_chat(chat).cloned())
                .flatten();
            (linked, branch)
        };
        let mut rows: Vec<AnyElement> = linked
            .iter()
            .enumerate()
            .flat_map(|(ix, link)| {
                let fallback = pull_request_ref(&link.url)
                    .map(|parsed| format!("{}#{}", parsed.repository, parsed.number))
                    .unwrap_or_else(|| link.url.clone());
                let row = self.pull_request_row(
                    ix,
                    link.url.clone(),
                    link.summary.as_ref().map(ChangeRequestBadgeModel::from_summary),
                    fallback,
                    Some(chat.id.clone()),
                    theme,
                    cx,
                );
                // IM4: its "Fix failing checks" switch, while it's open.
                let auto_fix = self.session_auto_fix_row(ix, link, theme, cx);
                std::iter::once(row).chain(auto_fix)
            })
            .collect();
        rows.extend(branch.map(|summary| {
            self.pull_request_row(
                0,
                summary.url.clone(),
                Some(ChangeRequestBadgeModel::from_summary(&summary)),
                summary.url.clone(),
                None,
                theme,
                cx,
            )
        }));
        rows.push(match &self.pull_request_link_input {
            Some(field) if field.chat_id == chat.id => self.render_link_field(field, theme, cx),
            _ => self.render_link_row(chat.id.clone(), theme, cx),
        });
        rows
    }

    /// One pull request. `unlink_from` is the session to detach it from; a
    /// branch's pull request isn't attached, so it has none.
    fn pull_request_row(
        &self,
        ix: usize,
        url: String,
        model: Option<ChangeRequestBadgeModel>,
        fallback: String,
        unlink_from: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("session-pull-request-{ix}");
        let group = SharedString::from(format!("{id}-row"));
        let tone = model
            .as_ref()
            .map_or(theme.text_muted, |model| model.tone.color(theme));
        let label = model
            .as_ref()
            .map_or_else(|| fallback.into(), |model| model.title.clone());
        let number = model.map(|model| model.number);
        let tooltip = SharedString::from(url.clone());
        let open = url.clone();
        let warm = url.clone();
        info_row(
            theme,
            icon(icons::PULL_REQUEST)
                .size(px(15.0))
                .text_color(tone.opacity(0.9))
                .into_any_element(),
            label,
        )
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .group(group.clone())
        .rounded(px(popover::MENU_ITEM_RADIUS))
        .cursor_pointer()
        .hover(|style| style.bg(crate::theme::ink(0.08)))
        .tooltip(crate::settings::widgets::text_tooltip(tooltip))
        .on_hover(move |hovered, _, cx| {
            crate::pull_request_detail::prefetch_on_hover(&warm, None, *hovered, cx)
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            if crate::pull_request_detail::opens_natively(cx)
                && this.chat_pull_requests_available()
            {
                let target = this.chat_pull_request_device(None, cx);
                this.open_chat_pull_request(open.clone(), target, window, cx);
            } else {
                cx.open_url(&open);
            }
        }))
        .children(number.map(|number| {
            div()
                .flex_none()
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(tone.opacity(0.85))
                .child(SharedString::from(format!("#{number}")))
        }))
        .children(unlink_from.map(|chat_id| {
            div()
                .id(SharedString::from(format!("unlink-pull-request-{ix}")))
                .flex_none()
                .invisible()
                .group_hover(group, |style| style.visible())
                .aria_label("Unlink pull request")
                .tooltip(crate::settings::widgets::text_tooltip("Unlink pull request"))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.mutate(
                        serde_json::json!({
                            "op": "unlinkChatPullRequest", "chatId": chat_id, "url": url,
                        }),
                        cx,
                    );
                }))
                .child(
                    icon(icons::CLOSE)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
        }))
        .into_any_element()
    }

    fn render_link_row(&self, chat_id: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        info_row(
            theme,
            row_glyph(icons::PULL_REQUEST, theme),
            "Link pull request".into(),
        )
        .id("session-info-link-pull-request")
        .debug_selector(|| "session-info-link-pull-request".into())
        .text_color(theme.text_muted)
        .rounded(px(popover::MENU_ITEM_RADIUS))
        .cursor_pointer()
        .hover(|style| style.bg(crate::theme::ink(0.08)))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_pull_request_link_field(chat_id.clone(), window, cx);
        }))
        .into_any_element()
    }

    fn render_link_field(
        &self,
        field: &PullRequestLinkInput,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("session-info-pull-request-field")
            .debug_selector(|| "session-info-pull-request-field".into())
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(9.0))
            .py(px(4.0))
            .text_size(crate::typography::ui_rems(13.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.pull_request_link_input = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(field.input.clone())
            .when(field.invalid, |el| {
                el.child(
                    div()
                        .text_size(crate::typography::ui_rems(11.0))
                        .text_color(theme.danger)
                        .child("Paste a GitHub pull request link"),
                )
            })
            .into_any_element()
    }

    fn open_pull_request_link_field(
        &mut self,
        chat_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Pull request link", cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.submit_pull_request_link(cx),
            ComposerInputEvent::Edited => {
                if let Some(field) = this.pull_request_link_input.as_mut() {
                    field.invalid = false;
                }
                cx.notify();
            }
            _ => {}
        });
        window.focus(&input.focus_handle(cx), cx);
        self.pull_request_link_input = Some(PullRequestLinkInput {
            chat_id,
            input,
            invalid: false,
            _events: events,
        });
        cx.notify();
    }

    fn submit_pull_request_link(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.pull_request_link_input.as_mut() else {
            return;
        };
        let text = field.input.read(cx).text().trim().to_string();
        let Some(parsed) = pull_request_ref(&text) else {
            field.invalid = true;
            cx.notify();
            return;
        };
        let chat_id = field.chat_id.clone();
        self.pull_request_link_input = None;
        self.mutate(
            serde_json::json!({
                "op": "linkChatPullRequest", "chatId": chat_id, "url": parsed.url,
            }),
            cx,
        );
        cx.notify();
    }

    /// Seed links for the isolated sidebar review fixture: a session on `main`
    /// that opened a pull request from a branch, and one with an older merged
    /// pull request beside an open one.
    #[cfg(any(test, feature = "project-palette-fixture"))]
    /// Fixture hook: open `chat_id`'s session menu.
    pub fn fixture_open_session_menu(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.chat_menu.open(ChatMenuState {
            chat_id,
            tab: None,
            position: gpui::point(px(120.0), px(260.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
        cx.notify();
    }

    pub fn fixture_session_pull_requests(&mut self, cx: &mut Context<Self>) {
        use halterio_proto::session_pull_requests::{PullRequestLinkSource, SessionPullRequest};
        use halterio_proto::{ChangeRequestState, ChangeRequestSummary};
        let link = |session: &str, number: u64, title: &str, state, linked_at_ms| {
            let url = format!("https://github.com/acme/fieldnotes/pull/{number}");
            SessionPullRequest {
                session_id: session.into(),
                url: url.clone(),
                source: PullRequestLinkSource::Created,
                linked_at_ms,
                summary: Some(ChangeRequestSummary {
                    provider: "github".into(),
                    number,
                    title: title.into(),
                    url,
                    state,
                    base_ref: "main".into(),
                    head_ref: "feature".into(),
                }),
            }
        };
        self.state.update(cx, |state, _| {
            let selected = state.selected_chat.clone().unwrap_or_default();
            let mut links = vec![
                link("chat-5", 75, "Update the project docs", ChangeRequestState::Merged, 1),
                link(&selected, 74, "Lay out the workspace", ChangeRequestState::Merged, 1),
                link(&selected, 78, "Add the empty state", ChangeRequestState::Open, 2),
            ];
            links.sort_by(|a, b| a.session_id.cmp(&b.session_id));
            state.sidebar_preferences.pull_requests = links;
        });
    }
}
