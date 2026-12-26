//! Open a session's checkout in another app (quality-of-life Q5). The
//! session card has an "Open in <app>" row: clicking it opens the checkout
//! in the app used last, its chevron lists every app found on this machine.
//! `OpenCheckoutIn` (Mod+Shift+O) and the command palette reuse the same
//! apps (`crate::external_apps`).
//!
//! Only for checkouts on this device: a session running on another computer
//! has no folder here to open, and gets the editors over SSH instead
//! (`open_in_remote`, T13).

use std::path::PathBuf;

use super::*;
use crate::external_apps::{self, OpenApp, OpenTarget, app_icon, preferred_app};

impl Shell {
    /// The folder `chat_id`'s checkout lives in, when it is on this device.
    fn local_checkout(&self, chat_id: &str, cx: &App) -> Result<PathBuf, &'static str> {
        let state = self.state.read(cx);
        if !state.chat_is_local(chat_id) {
            return Err("This session’s checkout is on another device");
        }
        state
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .and_then(chat_copy_path)
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .ok_or("This session has no folder on this device")
    }

    /// Whether `chat_id`'s checkout can be opened here.
    pub(super) fn can_open_checkout(&self, chat_id: &str, cx: &App) -> bool {
        self.local_checkout(chat_id, cx).is_ok()
    }

    /// `OpenCheckoutIn`: the selected session's checkout in the last used app.
    pub(super) fn open_selected_checkout_in_last_app(&mut self, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        let Some(chat_id) = self.state.read(cx).selected_chat.clone() else {
            self.show_notice(
                crate::toast::ToastKind::Info,
                "Open a session to open its checkout",
                cx,
            );
            return;
        };
        let app = preferred_app(self.settings.open_in_app.as_deref());
        self.open_checkout_in(&chat_id, app, cx);
    }

    /// Open `chat_id`'s checkout in `app` and remember the choice.
    pub(super) fn open_checkout_in(&mut self, chat_id: &str, app: OpenApp, cx: &mut Context<Self>) {
        if !self.state.read(cx).chat_is_local(chat_id) {
            self.open_remote_checkout_in(chat_id, app, cx);
            return;
        }
        let folder = match self.local_checkout(chat_id, cx) {
            Ok(folder) => folder,
            Err(reason) => {
                self.show_notice(crate::toast::ToastKind::Info, reason, cx);
                return;
            }
        };
        if let Err(message) = external_apps::open(app, &folder, cx) {
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        }
        if self.settings.open_in_app.as_deref() != Some(app.key()) {
            self.settings.open_in_app = Some(app.key().to_owned());
            self.schedule_save(cx);
        }
    }

    /// The session card's "Open in <app>" row, under the device row, and the
    /// app list its chevron opens. A checkout on another computer gets the
    /// SSH rows instead (`open_in_remote`).
    pub(super) fn session_info_open_in_rows(
        &mut self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.state.read(cx).chat_is_local(chat_id) {
            return self.session_info_open_in_remote_rows(chat_id, theme, cx);
        }
        if !self.can_open_checkout(chat_id, cx) {
            return Vec::new();
        }
        external_apps::ensure_icons(cx);
        let app = preferred_app(self.settings.open_in_app.as_deref());
        let expanded = self.open_in_expanded;
        let open_id = chat_id.to_owned();
        let row = popover::picker_row(theme, false, false, "session-info-open-in")
            .id("session-info-open-in")
            .debug_selector(|| "session-info-open-in".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_in_expanded = false;
                this.close_session_info_overlay(cx);
                this.open_checkout_in(&open_id, app, cx);
            }))
            .child(popover::picker_icon_slot(app_icon(app, 15.0, theme)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(format!("Open in {}", app.label()))),
            )
            .child(
                div()
                    .id("session-info-open-in-more")
                    .debug_selector(|| "session-info-open-in-more".into())
                    .size(px(22.0))
                    .mr(px(-4.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .hover(|style| style.bg(crate::theme::ink(0.08)))
                    .role(gpui::Role::Button)
                    .aria_label("Choose the app")
                    .tooltip(crate::settings::widgets::text_tooltip("Choose the app"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_in_expanded = !this.open_in_expanded;
                        cx.notify();
                    }))
                    .child(
                        icon(if expanded {
                            icons::ALT_ARROW_UP
                        } else {
                            icons::ALT_ARROW_DOWN
                        })
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                    ),
            );
        let mut rows = vec![row.into_any_element()];
        if expanded {
            let mut list = div()
                .id("session-info-open-in-list")
                .debug_selector(|| "session-info-open-in-list".into())
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(crate::theme::ink(0.03));
            for choice in external_apps::apps_for(OpenTarget::Folder) {
                let chat_id = chat_id.to_owned();
                list = list.child(
                    external_apps::app_row(
                        theme,
                        format!("session-info-open-in-{}", choice.key()),
                        choice,
                        choice.label(),
                        choice == app,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_in_expanded = false;
                        this.close_session_info_overlay(cx);
                        this.open_checkout_in(&chat_id, choice, cx);
                    })),
                );
            }
            rows.push(list.into_any_element());
        }
        rows
    }
}
