//! Settings → Remote access while signed in and still on the local workspace:
//! this computer isn't on the account until it restarts, so it can't show the
//! devices waiting for approval that another device sends the person here for.
//! "Restart…" opens the sidebar account menu's "Finish sync setup".

use gpui::{AnyElement, Context, EventEmitter, prelude::*};
use halterio_proto::WorkspaceScope;

use super::{RemoteAccessPage, row_text};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// The person pressed "Restart…" (the shell owns the restart).
pub struct FinishSync;

impl EventEmitter<FinishSync> for RemoteAccessPage {}

const TITLE: &str = "Restart Halterio to finish sync";
const COPY: &str = "You\u{2019}re signed in, but this computer isn\u{2019}t connected to your account yet. \
     Until it restarts, devices waiting for approval don\u{2019}t show here.";

/// Signed in, and the running engine still serves the local workspace.
pub(super) fn waits_for_restart(state: &AppState) -> bool {
    state.workspace_scope == Some(WorkspaceScope::Local) && state.signed_in()
}

impl RemoteAccessPage {
    pub(super) fn render_finish_sync(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !waits_for_restart(self.state.read(cx)) {
            return None;
        }
        Some(
            widgets::section_card(theme)
                .mt(gpui::px(0.0))
                .child(
                    widgets::card_row(theme, true)
                        .child(row_text(theme, TITLE, COPY))
                        .child(
                            gpui::div().flex_none().child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::Solid,
                                    "Restart\u{2026}",
                                )
                                .id("remote-finish-sync")
                                .debug_selector(|| "remote-finish-sync".into())
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .aria_label(TITLE)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(FinishSync))),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}
