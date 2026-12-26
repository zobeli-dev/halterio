//! A customization's panel (`halterio.panel { title, build }`) as a tab of
//! the right pane (docs/customizations.md, `#panel`). The tab's handle is a
//! hash of the customization's id; the panel itself is drawn by
//! [`crate::customizations::panel_view`].

use super::*;

impl Shell {
    /// Open customization `id`'s panel in this chat's pane.
    pub(super) fn open_customization_panel(&mut self, id: &str, cx: &mut Context<Self>) {
        let surface = RightSurface::Customization(crate::customizations::panel_handle(id));
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&surface) {
            tabs.push(surface);
        }
        self.set_right_active(surface, cx);
        self.set_surfaces_open(true, cx);
    }

    /// Open the new-session canvas with `prompt` in the message box, for
    /// the person to send: the agent that fixes a customization an update
    /// broke ([`crate::customizations::fix_with_an_agent`]).
    #[doc(hidden)]
    pub fn draft_new_session(&mut self, prompt: &str, cx: &mut Context<Self>) {
        self.open_new_session(None, cx);
        self.composer
            .update(cx, |composer, cx| composer.prefill(prompt.to_owned(), cx));
    }

    /// Fixtures: open customization `id`'s page, as its sidebar item does.
    #[doc(hidden)]
    pub fn fixture_open_customization_page(&mut self, id: &str, cx: &mut Context<Self>) {
        self.open_customization_page(crate::customizations::page_handle(id), cx);
    }

    /// `#page` (docs/customizations.md): a customization's page in the main
    /// area, under Halterio's own page title, as Code review and Automations
    /// are. A page whose customization is off or gone says so: the route can
    /// outlive it (the history, a restart).
    pub(super) fn render_customization_page(
        &mut self,
        handle: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::settings::widgets;
        let project = {
            let state = self.state.read(cx);
            self.settings
                .space_filter
                .as_deref()
                .and_then(|id| state.spaces.iter().find(|space| space.id == id))
                .map(|space| {
                    space.name.clone().unwrap_or_else(|| {
                        space.path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()
                    })
                })
        };
        let column = match crate::customizations::page_of(handle, cx) {
            Some(page) => {
                let body = crate::customizations::page_view(&page.id, project, cx);
                widgets::page_column()
                    .child(widgets::page_header(theme, &page.title, None))
                    // Its body lines up with the title above it (the page
                    // header's own inset).
                    .child(
                        div()
                            .mt(px(16.0))
                            .px(px(8.0))
                            .text_color(theme.text)
                            .children(body),
                    )
            }
            None => widgets::page_column().child(
                div()
                    .mt(px(32.0))
                    .flex()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child("This page’s customization is off or was removed."),
            ),
        };
        div()
            .id("customization-page")
            .debug_selector(|| "customization-page".into())
            .size_full()
            .overflow_y_scroll()
            .child(column)
            .into_any_element()
    }

    /// The tab's title, while its customization offers the panel.
    pub(super) fn customization_panel_title(&self, handle: u64, cx: &App) -> Option<SharedString> {
        crate::customizations::panel_of(handle, cx).map(|(_, title)| title.into())
    }

    pub(super) fn render_customization_panel(&mut self, handle: u64, cx: &mut Context<Self>) -> AnyElement {
        match crate::customizations::panel_of(handle, cx) {
            Some((id, _)) => crate::customizations::panel_view(&self.state, &id, cx),
            None => self.render_surface_picker(cx),
        }
    }

    /// The picker's rows for every panel a customization offers.
    pub(super) fn customization_picker_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::of(cx).clone();
        let (text, muted, border, border_strong) =
            (theme.text, theme.text_muted, theme.border, theme.border_strong);
        crate::customizations::panels(cx)
            .into_iter()
            .map(|(id, title)| {
                let open_id = id.clone();
                div()
                    .id(SharedString::from(format!("surface-card-customization-{id}")))
                    .w_full()
                    .h(px(44.0))
                    .px(px(14.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(border)
                    .bg(crate::theme::ink(0.02))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(crate::theme::ink(0.05)).border_color(border_strong))
                    .child(icon(icons::MAGIC_STICK_3).size(px(15.0)).flex_none().text_color(muted))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text)
                            .child(SharedString::from(title)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_customization_panel(&open_id, cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }
}
