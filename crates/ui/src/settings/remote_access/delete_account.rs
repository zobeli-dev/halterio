//! Settings → Remote access → Halterio account: where the account is deleted.
//! That is on the website, the same for every app
//! (docs/design/account-deletion.md): it asks what happens to the person's
//! Cloud machines, and for a fresh sign-in.

use gpui::{AnyElement, Context, div, prelude::*, px};
use halterio_proto::WorkspaceScope;

use super::{RemoteAccessPage, row_text};
use crate::settings::widgets;
use crate::theme::Theme;

const URL: &str = "https://halterio.com/delete-account";

impl RemoteAccessPage {
    /// The section, while this computer is signed in.
    pub(super) fn render_delete_account(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.state.read(cx).workspace_scope != Some(WorkspaceScope::Synced) {
            return None;
        }
        Some(
            widgets::section_card(theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(theme, true)
                        .child(row_text(
                            theme,
                            "Delete account",
                            "Deletes your Halterio account and everything synced with it. \
                             Sessions on this computer stay. It opens halterio.com, which says \
                             what goes before anything happens.",
                        ))
                        .child(
                            div().flex_none().child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::QuietDanger,
                                    "Delete account\u{2026}",
                                )
                                .id("delete-account")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(|_, _, cx| cx.open_url(URL)),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}
