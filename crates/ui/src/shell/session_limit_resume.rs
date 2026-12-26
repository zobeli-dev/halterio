//! "Resume after limits" in the session menu: the session's own answer to the
//! account's switch (docs/design/quality-of-life.md, Q8). The menu stays up so
//! the check can answer.
//!
//! Not for a session on a paired host: that host's account has the switch, and
//! this device can't read it (`WatchSidebarPreferences` has no peer overlay),
//! so the check could never answer.

use super::*;
use halterio_proto::capabilities;

impl Shell {
    pub(super) fn render_limit_resume_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let open = state
            .chats
            .iter()
            .any(|chat| chat.id == chat_id && !chat.archived);
        let paired = state.chat_host_supports(chat_id, capabilities::DIRECT_LINK_HOST);
        if !open || paired {
            return None;
        }
        let on = state.sidebar_preferences.limit_resume.resumes(chat_id);
        let id = chat_id.to_owned();
        Some(
            popover::menu_row(theme, false, format!("chat-menu-limit-resume-{chat_id}"))
                .id("chat-menu-limit-resume")
                .debug_selector(|| "chat-menu-limit-resume".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let op = serde_json::json!({
                        "op": "setChatLimitResume", "chatId": id, "on": !on,
                    });
                    this.mutate(op, cx);
                }))
                .child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .child(SharedString::from("Resume after limits")),
                )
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
}
