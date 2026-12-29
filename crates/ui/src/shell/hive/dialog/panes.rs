//! The bug dialog as drawn (docs/design/hive.md §4). A new bug starts from
//! its job: two panes, the bug itself at the left (face, name, colour,
//! species) and at the right what it should take care of, the templates and
//! where it works. The list takes what room is left, so Create is always in
//! the window. Editing a bug, or adding a session, is one column of the same
//! parts without the templates.

use super::*;

const NEW_WIDTH: f32 = 760.0;
const NEW_HEIGHT: f32 = 620.0;
const LOOK_WIDTH: f32 = 220.0;
/// The one column of Edit and Add.
const CARD_WIDTH: f32 = 420.0;
/// Air kept between the card and the window's edges.
const MARGIN: f32 = 16.0;
/// Shorter than this, the card gives its room to the templates.
const ROOMY: f32 = 600.0;
/// The picked face, large.
const FACE_LARGE: f32 = 96.0;
const FACE_LARGE_PITCH: f32 = 8.0;
const FACE_TILE: f32 = 34.0;
const FACE_TILE_PITCH: f32 = 3.0;

/// What the footer says and offers, worked out once a frame.
struct Footer {
    plan_line: Option<String>,
    error: Option<SharedString>,
    behind: bool,
    restarting: bool,
    valid: bool,
    busy: bool,
    confirm: &'static str,
}

impl Shell {
    /// The dialog, and its projects menu over it when that is open.
    pub(in crate::shell) fn render_bug_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        self.focus_bug_dialog(window, cx);
        if let Some(dialog) = self.hive.dialog.as_mut()
            && let Some(ix) = dialog.reveal.take()
        {
            // Once the opened row and the list around it have their size. A
            // row taller than the list shows from its name.
            let scroll = dialog.list_scroll.clone();
            window.on_next_frame(move |window, _| {
                scroll.scroll_to_item(ix);
                window.refresh();
            });
        }
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return Vec::new();
        };
        let (is_new, busy) = (dialog.mode == Mode::New, dialog.creating.is_some());
        let (title, confirm) = match (&dialog.mode, busy) {
            (Mode::New, false) => ("New bug", "Create"),
            (Mode::New, true) => ("New bug", "Creating…"),
            (Mode::Adopt(_), _) => ("Add to the Hive", "Add"),
            (Mode::Edit(_), _) => ("Edit bug", "Save"),
        };
        let state = self.state.read(cx);
        let plan = is_new.then(|| plan_new_bug(state, &dialog.picks)).flatten();
        // This computer's engine predates the Hive: the dialog says so and
        // offers the restart in place of its button.
        let behind = hive_unsupported_message(state);
        let name = dialog.input.read(cx).text().trim().to_string();
        let footer = Footer {
            plan_line: plan.as_ref().map(|plan| home_line(state, plan)),
            error: behind
                .clone()
                .map(SharedString::from)
                .or(dialog.error.clone()),
            behind: behind.is_some(),
            restarting: state.engine_restarting(),
            valid: !name.is_empty()
                && name.chars().count() <= MAX_NAME_CHARS
                && (!is_new || plan.is_some())
                && !busy,
            busy,
            confirm,
        };
        let roomy = f32::from(viewport.height) - 2.0 * MARGIN >= ROOMY;
        let card = if is_new {
            self.render_new_bug_panes(viewport, roomy, footer, &theme, cx)
        } else {
            self.render_bug_column(title, viewport, footer, &theme, cx)
        };
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return Vec::new();
        };
        let card = card
            .id("bug-dialog-card")
            .debug_selector(|| "bug-dialog-card".into())
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .track_focus(&dialog.root_focus)
            .tab_group()
            .tab_stop(false)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let Some(dialog) = this.hive.dialog.as_ref() else {
                    return;
                };
                match event.keystroke.key.as_str() {
                    "escape" => {
                        this.close_hive_overlay(cx);
                    }
                    "tab" => move_settings_focus(
                        &dialog.root_focus,
                        &dialog.end_focus,
                        event.keystroke.modifiers.shift,
                        window,
                        cx,
                    ),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("bug-dialog-end")
                    .track_focus(&dialog.end_focus)
                    .tab_index(0)
                    .tab_stop(false),
            );
        let mut overlays = vec![popover::modal(
            "bug-dialog",
            viewport,
            card.into_any_element(),
        )];
        overlays.extend(self.render_bug_menu(&theme, viewport, cx));
        overlays
    }

    /// Put the keyboard where the last change asked.
    fn focus_bug_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        let handle = match dialog.focus_pending.take() {
            None => return,
            // A new bug starts from its job.
            Some(FocusOn::First) if dialog.mode == Mode::New => dialog.purpose.focus_handle(cx),
            Some(FocusOn::First | FocusOn::Name) => dialog.input.focus_handle(cx),
            Some(FocusOn::MenuClosed) if dialog.root_focus.contains_focused(window, cx) => return,
            Some(FocusOn::Projects | FocusOn::MenuClosed) => dialog.trigger_focus.clone(),
            Some(FocusOn::Search) => dialog.search.focus_handle(cx),
        };
        window.focus(&handle, cx);
    }

    fn render_new_bug_panes(
        &mut self,
        viewport: gpui::Size<Pixels>,
        roomy: bool,
        footer: Footer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let templates = self.render_bug_templates(theme, cx);
        let card = popover::dialog_card(theme)
            .p(px(0.0))
            .flex_row()
            .overflow_hidden()
            .w(px(NEW_WIDTH.min(f32::from(viewport.width) - 3.0 * MARGIN)))
            .h(px(NEW_HEIGHT.min(f32::from(viewport.height) - 2.0 * MARGIN)));
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return card;
        };
        let look = div()
            .id("bug-look")
            .debug_selector(|| "bug-look".into())
            .flex_none()
            .w(px(LOOK_WIDTH))
            .h_full()
            .px(px(14.0))
            .py(px(20.0))
            .overflow_y_scroll()
            .rounded_l(px(15.0))
            .bg(crate::theme::ink(0.03))
            .border_r_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(self.render_bug_face(dialog, theme))
            .child(popover::dialog_field(dialog.input.clone().into_any_element()).flex_none())
            .children(self.render_bug_hues(dialog, theme, cx))
            .child(self.render_bug_faces(dialog, FACE_TILE, FACE_TILE_PITCH, theme, cx));
        let job = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(if roomy { 20.0 } else { 16.0 }))
            .flex()
            .flex_col()
            .child(self.render_bug_header("What should it take care of?", theme, cx))
            .child(
                popover::dialog_field(dialog.purpose.clone().into_any_element())
                    .id("bug-purpose")
                    .flex_none()
                    .mt(px(12.0))
                    .max_h(px(if roomy { 120.0 } else { 88.0 }))
                    .overflow_y_scroll(),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(72.0))
                    .mt(px(8.0))
                    .flex()
                    .flex_col()
                    .child(templates),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(if roomy { 14.0 } else { 8.0 }))
                    .mb(px(6.0))
                    .child(group_label(theme, "Where it works")),
            )
            .child(self.render_bug_projects(dialog, "Where it works", theme, cx))
            .child(self.render_bug_footer(footer, if roomy { 120.0 } else { 74.0 }, theme, cx));
        card.child(look).child(job)
    }

    /// Edit, and "Add this session": one column, its button always in view.
    fn render_bug_column(
        &self,
        title: &'static str,
        viewport: gpui::Size<Pixels>,
        footer: Footer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let card = popover::dialog_card(theme)
            .w(px(CARD_WIDTH))
            .max_h(viewport.height - px(2.0 * MARGIN))
            .child(self.render_bug_header(title, theme, cx));
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return card;
        };
        card.child(
            div()
                .id("bug-dialog-body")
                .flex_1()
                .min_h_0()
                // Room for the rings of what is in it, inside the clip.
                .mx(px(-4.0))
                .px(px(4.0))
                .pt(px(12.0))
                .pb(px(4.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(self.render_bug_face(dialog, theme))
                .children(self.render_bug_hues(dialog, theme, cx))
                .child(self.render_bug_faces(dialog, FACE_TILE, FACE_TILE_PITCH, theme, cx))
                .child(popover::dialog_field(dialog.input.clone().into_any_element()).flex_none())
                .child(popover::dialog_field(dialog.purpose.clone().into_any_element()).flex_none())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(group_label(theme, "Other projects"))
                        .child(self.render_bug_projects(dialog, "Other projects", theme, cx)),
                ),
        )
        .child(self.render_bug_footer(footer, 120.0, theme, cx))
    }

    fn render_bug_header(
        &self,
        title: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(popover::dialog_title(theme, title))
            .child(
                popover::keyboard_button(div(), theme)
                    .id("bug-dialog-close")
                    .debug_selector(|| "bug-dialog-close".into())
                    .aria_label("Close")
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|el| el.bg(crate::theme::ink(0.06)))
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_bug_dialog(cx)))
                    .child(
                        icon(icons::CLOSE)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    ),
            )
    }

    /// Its face as it will look, large, and the species' name.
    fn render_bug_face(&self, dialog: &BugDialog, theme: &Theme) -> gpui::Div {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .child(face::face_plate_in(
                dialog.species,
                dialog.hue,
                FACE_LARGE,
                FACE_LARGE_PITCH,
                None,
            ))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(dialog.species.label()),
            )
    }

    /// What went wrong, where the bug will live, and the buttons. The words
    /// scroll past `room`, so the buttons stay.
    fn render_bug_footer(
        &self,
        footer: Footer,
        room: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let Footer {
            plan_line,
            error,
            behind,
            restarting,
            valid,
            busy,
            confirm,
        } = footer;
        let words = (error.is_some() || plan_line.is_some()).then(|| {
            div()
                .id("bug-dialog-words")
                .mt(px(10.0))
                .max_h(px(room))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(error.map(|error| {
                    div()
                        .id("bug-dialog-error")
                        .role(gpui::Role::Alert)
                        .aria_label(error.clone())
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.danger)
                        .child(error)
                }))
                .children(plan_line.map(|line| popover::dialog_body(theme, line)))
        });
        div().flex_none().flex().flex_col().children(words).child(
            div()
                .mt(px(14.0))
                .flex()
                .justify_end()
                .gap(px(8.0))
                .child(
                    popover::btn_ghost(
                        theme,
                        if busy { "Close" } else { "Cancel" },
                        "bug-dialog-cancel",
                    )
                    .id("bug-dialog-cancel")
                    .debug_selector(|| "bug-dialog-cancel".into())
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_bug_dialog(cx))),
                )
                .child(if behind {
                    popover::btn_primary(
                        theme,
                        if restarting {
                            "Restarting…"
                        } else {
                            "Restart background service"
                        },
                    )
                    .id("bug-dialog-restart-engine")
                    .debug_selector(|| "bug-dialog-restart-engine".into())
                    .opacity(if restarting { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.restart_background_engine(cx));
                    }))
                } else {
                    popover::btn_primary(theme, confirm)
                        .id("bug-dialog-confirm")
                        .debug_selector(|| "bug-dialog-confirm".into())
                        .opacity(if valid { 1.0 } else { 0.5 })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_bug_dialog(cx)))
                }),
        )
    }
}
