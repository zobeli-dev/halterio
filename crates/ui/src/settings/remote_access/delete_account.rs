//! Settings → Remote access → Halterio account: where the account is deleted.
//! That is on the website, the same for every app
//! (docs/design/account-deletion.md): it asks what happens to the person's
//! Cloud machines, and for a fresh sign-in.

use gpui::{AnyElement, Context, div, prelude::*, px};

use super::{RemoteAccessPage, description};
use crate::settings::widgets;
use crate::theme::Theme;

const URL: &str = "https://halterio.com/delete-account";

impl RemoteAccessPage {
    /// The section, while somebody is signed in here, in a workspace or not.
    pub(super) fn render_delete_account(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.state.read(cx).auth_user()?;
        Some(
            widgets::section_card(theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(theme, true)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(widgets::row_title(theme, "Delete account"))
                                .child(description(
                                    theme,
                                    "Deletes your Halterio account and everything synced with \
                                     it. Sessions on this computer stay. It opens halterio.com, \
                                     which says what goes before anything happens.",
                                )),
                        )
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
