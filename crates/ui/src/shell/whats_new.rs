//! The what's-new dialog (IM6, `crate::whats_new`): "What’s new in
//! <version>" once after an update, each highlight's bold lead and first
//! sentence. "Read the full notes" opens Settings → About at that release;
//! any way out records the version as seen.

use super::*;

/// The open dialog.
pub(super) struct WhatsNewDialog {
    pending: crate::whats_new::Pending,
    tree: crate::markdown::BlockTree,
    cache: std::rc::Rc<std::cell::RefCell<crate::markdown::render::RenderCache>>,
    scroll: gpui::ScrollHandle,
}

impl WhatsNewDialog {
    pub(super) fn new(pending: crate::whats_new::Pending) -> Option<Self> {
        let tree = crate::whats_new::dialog_markdown(&pending.version)?;
        Some(Self {
            pending,
            tree,
            cache: Default::default(),
            scroll: gpui::ScrollHandle::new(),
        })
    }
}

impl Shell {
    /// The first window takes the dialog the startup check left.
    pub(super) fn take_whats_new(cx: &mut App) -> Option<WhatsNewDialog> {
        crate::whats_new::take_pending(cx).and_then(WhatsNewDialog::new)
    }

    /// Close the dialog, recording its version. True when it was open.
    pub(super) fn close_whats_new(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(dialog) = self.whats_new.take() else {
            return false;
        };
        crate::whats_new::dismissed(&dialog.pending, cx);
        cx.notify();
        true
    }

    fn read_full_release_notes(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.whats_new.as_ref().map(|d| d.pending.version.clone()) else {
            return;
        };
        self.close_whats_new(cx);
        crate::whats_new::focus_release_notes(version, cx);
        self.open_settings(SettingsSection::About, cx);
    }

    pub(super) fn render_whats_new(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.whats_new.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let title = format!("What\u{2019}s new in {}", dialog.pending.version);
        let body = crate::whats_new::render_markdown(
            &dialog.tree,
            "whats-new",
            &dialog.cache,
            &theme,
            window,
        );
        let scroll = dialog.scroll.clone();
        let card = popover::dialog_card(&theme)
            .id("whats-new")
            .debug_selector(|| "whats-new".into())
            .w(px(520.0))
            .max_w(viewport.width - px(48.0))
            .max_h(viewport.height * 0.8)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_whats_new(cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(crate::brand_mark::brand_mark(22.0, &theme))
                    .child(div().flex_1().child(popover::dialog_title(&theme, &title))),
            )
            .child(
                crate::edge_fade::edge_faded(
                    24.0,
                    true,
                    true,
                    div()
                        .id("whats-new-list")
                        .mt(px(12.0))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(body),
                )
                .fade_overflow_y(&scroll),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Read the full notes", "whats-new-full")
                            .id("whats-new-full")
                            .debug_selector(|| "whats-new-full".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.read_full_release_notes(cx);
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, "Got it")
                            .id("whats-new-close")
                            .debug_selector(|| "whats-new-close".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_whats_new(cx);
                            })),
                    ),
            )
            .into_any_element();
        Some(popover::modal("whats-new-dialog", viewport, card))
    }
}

impl Shell {
    /// Whether the what's-new dialog is open (fixtures and tests).
    pub fn whats_new_open(&self) -> bool {
        self.whats_new.is_some()
    }
}
