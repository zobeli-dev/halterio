//! The file preview's "Open in" menu (quality-of-life Q5): the toolbar's ↗
//! button lists the editors found on this machine (Cursor, VS Code, Zed),
//! the file manager (which reveals the file) and the system's default app,
//! each with its own icon (`crate::external_apps`). Only for files on this
//! device.
use super::*;
use crate::external_apps::{self, OpenTarget};
use crate::popover;

pub(super) struct OpenWithMenu {
    path: std::path::PathBuf,
    position: Point<Pixels>,
}

impl FilesSurface {
    pub(super) fn open_open_with_menu(
        &mut self,
        path: std::path::PathBuf,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        external_apps::ensure_icons(cx);
        self.open_with_menu.open(OpenWithMenu { path, position });
        cx.notify();
    }

    fn close_open_with_menu(&mut self, cx: &mut Context<Self>) {
        if self.open_with_menu.begin_close() {
            popover::reap_popup(cx, |surface: &mut Self| &mut surface.open_with_menu);
            cx.notify();
        }
    }

    pub(super) fn render_open_with_menu(
        &mut self,
        theme: &crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = &theme.for_popup();
        let menu = self.open_with_menu.get()?;
        let path = menu.path.clone();
        let position = menu.position;
        let closing = self.open_with_menu.closing_since();
        let mut card = popover::popover_card(theme)
            .w(px(200.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_open_with_menu(cx)))
            .flex()
            .flex_col()
            .gap(px(2.0));
        for app in external_apps::apps_for(OpenTarget::File) {
            let path = path.clone();
            card = card.child(
                external_apps::app_row(
                    theme,
                    format!("files-open-with-{}", app.key()),
                    app,
                    app.label(),
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_open_with_menu(cx);
                    if let Err(message) = external_apps::open(app, &path, cx) {
                        crate::toast::show(cx, crate::toast::ToastKind::Error, message);
                    }
                })),
            );
        }
        Some(popover::menu_at(
            "files-open-with-menu",
            position,
            card.into_any_element(),
            closing,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::external_apps::OpenApp;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_menu_lists_the_file_apps_and_closes_outside(cx: &mut TestAppContext) {
        let (files, cx) = super::super::test_support::setup(cx);
        files.update(cx, |files, cx| {
            files.open_open_with_menu("/workspace/a.txt".into(), gpui::point(px(40.), px(40.)), cx)
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(OpenApp::FileManager.key(), "files");
        assert_eq!(OpenApp::DefaultApp.key(), "default");
        for selector in ["files-open-with-files", "files-open-with-default"] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} is listed");
        }
        assert!(cx.debug_bounds("files-open-with-terminal").is_none());
        cx.simulate_click(gpui::point(px(390.), px(390.)), gpui::Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear());
        files.read_with(cx, |files, _| assert!(!files.open_with_menu.is_open()));
    }
}
