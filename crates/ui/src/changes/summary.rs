//! The summary strip at the top of the Changes pane, and the file list that
//! hangs off it.
//!
//! The strip says what the diff holds (`12 files changed`, what it is
//! compared with, `+22 −12` and a bar for their share), then how far the
//! review is. Its first words are a button: the list of every file in the
//! diff, with counts and viewed marks, to jump straight to one instead of
//! scrolling for it. `J` and `K` step to the next and previous file from the
//! pane itself.

use super::*;

/// The open file list: the keyboard cursor and the focus that takes its keys.
pub(super) struct JumpMenu {
    active: usize,
    focus: FocusHandle,
}

const JUMP_ROW_HEIGHT: f32 = 28.0;
const JUMP_MENU_WIDTH: f32 = 340.0;
/// Under this pane width the strip keeps its numbers and drops the extras.
const NARROW_STRIP: f32 = 470.0;

/// Where `delta` files from the top one lands. Stepping back from the middle
/// of a file goes to that file's own header first, the way Previous does in
/// a music player.
pub(super) fn step_target(
    top: usize,
    at_header: bool,
    delta: isize,
    count: usize,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let target = if delta < 0 && !at_header {
        top as isize
    } else {
        top as isize + delta
    };
    Some(target.clamp(0, count as isize - 1) as usize)
}

impl Changes {
    pub(super) fn close_jump_menu(&mut self, cx: &mut Context<Self>) {
        if self.jump_menu.begin_close() {
            popover::reap_popup(cx, |changes: &mut Self| &mut changes.jump_menu);
        }
    }

    fn open_jump_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        // The file at the top of the pane starts highlighted.
        let active = self.top_file().unwrap_or(0);
        self.jump_menu.open(JumpMenu {
            active,
            focus: focus.clone(),
        });
        self.jump_menu_scroll.reset();
        window.focus(&focus, cx);
        // Rows have no bounds until the card has been laid out once.
        let scroll = self.jump_menu_scroll.scroll.clone();
        let entity = cx.entity_id();
        window.on_next_frame(move |_, cx| {
            scroll.scroll_to_item(active);
            cx.notify(entity);
        });
        cx.notify();
    }

    /// Bring listed file `ix` to the top of the pane.
    pub(super) fn scroll_to_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(range) = self.row_ranges.get(ix) {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: range.start,
                offset_in_item: px(0.0),
            });
            cx.notify();
        }
    }

    /// `J` / `K`: the next or the previous file.
    pub(super) fn step_file(&mut self, delta: isize, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top();
        let file = self.top_file().unwrap_or(0);
        let at_header = self
            .row_ranges
            .get(file)
            .is_some_and(|range| range.start == top.item_ix && top.offset_in_item <= px(0.5));
        if let Some(target) = step_target(file, at_header, delta, self.row_ranges.len()) {
            self.scroll_to_file(target, cx);
        }
    }

    fn pick_jump(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to_file(ix, cx);
        self.close_jump_menu(cx);
        // Back to the pane, so J / K / V carry on from the file just reached.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn jump_menu_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.jump_menu.is_open() {
            return;
        }
        let count = self.row_ranges.len();
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            popover::MenuKey::Escape => {
                self.close_jump_menu(cx);
                window.focus(&self.focus, cx);
                cx.stop_propagation();
            }
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                if let Some(menu) = self.jump_menu.open_mut() {
                    menu.active = popover::menu_step(Some(menu.active), count, delta).unwrap_or(0);
                    self.jump_menu_scroll.scroll.scroll_to_item(menu.active);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            popover::MenuKey::Enter | popover::MenuKey::ModEnter => {
                if let Some(active) = self.jump_menu.get().map(|menu| menu.active)
                    && active < count
                {
                    self.pick_jump(active, window, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The strip: `12 files changed ⌄  uncommitted  +22 −12 ▬▬ … 3 of 12 viewed`.
    pub(super) fn render_summary_strip(
        &mut self,
        theme: &Theme,
        review_status: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let parsed = self.parsed.as_ref()?;
        let (additions, deletions, truncated) =
            (parsed.additions, parsed.deletions, parsed.truncated);
        let (head, tail) =
            chrome::summary_parts(self.scope, parsed.file_count, self.base_ref.as_deref());
        // Last frame's width; zero before the first layout reads as roomy.
        let width = self.list.viewport_bounds().size.width.as_f32();
        let roomy = width == 0.0 || width >= NARROW_STRIP;

        let trigger = div()
            .id("changes-jump-trigger")
            .debug_selector(|| "changes-jump-trigger".into())
            .flex_none()
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .pl(px(8.0))
            .pr(px(6.0))
            // Pull the wash's inset back out so the words sit on the strip's
            // own left edge.
            .ml(px(-8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .cursor_pointer()
            .bg(motion::hover_blend(
                "changes-jump-trigger",
                crate::theme::wash(0.0),
                crate::theme::wash(0.12),
            ))
            .on_hover(motion::hover_listener("changes-jump-trigger"))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.jump_menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.jump_menu.take_press_was_open() {
                    this.close_jump_menu(cx);
                    cx.notify();
                } else {
                    this.open_jump_menu(window, cx);
                }
            }))
            .tooltip(|_, cx| {
                cx.new(|_| DiffHeaderTooltip("Jump to a file (J and K step through them)"))
                    .into()
            })
            .tooltip_show_delay(Duration::from_millis(350))
            .child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(14.0))
                    .text_color(theme.text)
                    .child(SharedString::from(head)),
            )
            .child(
                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                    .size(px(11.0))
                    .flex_none()
                    .text_color(theme.text_faint),
            );
        let trigger = if self.jump_menu.get().is_some() {
            let closing = self.jump_menu.closing_since();
            let menu = self.render_jump_menu(theme, cx);
            trigger
                .relative()
                .child(popover::anchored_menu_below_gap(
                    "changes-jump-menu",
                    menu,
                    closing,
                    6.0,
                ))
                .into_any_element()
        } else {
            trigger.into_any_element()
        };

        Some(
            div()
                .flex_none()
                .h(px(crate::surface_chrome::HEADER_HEIGHT))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(Theme::SPACE_LG))
                .border_b_1()
                .border_color(crate::theme::hairline(0.06))
                .child(trigger)
                .when(roomy && !tail.is_empty(), |el| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_faint)
                            .child(SharedString::from(tail)),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .pl(px(2.0))
                        .children(chrome::counts(additions, deletions, theme))
                        .when(roomy, |el| {
                            el.children(chrome::stat_bar(additions, deletions, theme))
                        }),
                )
                .child(div().flex_1())
                .children(review_status)
                .when(truncated, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .text_size(px(10.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.warning.opacity(0.08))
                            .text_color(theme.warning.opacity(0.75))
                            .child(SharedString::from("Partial snapshot")),
                    )
                })
                .into_any_element(),
        )
    }

    /// Every listed file: icon, name, folder, counts, and a check once viewed.
    fn render_jump_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let (active, focus) = match self.jump_menu.get() {
            Some(menu) => (menu.active, menu.focus.clone()),
            None => return div().into_any_element(),
        };
        let files = self
            .parsed
            .as_ref()
            .map(|parsed| parsed.files.clone())
            .unwrap_or_default();
        let top = self.top_file();
        let list_scroll = self.jump_menu_scroll.scroll.clone();

        let rows: Vec<AnyElement> = files
            .iter()
            .enumerate()
            .map(|(ix, file)| {
                let viewed = self.file_viewed(ix, cx);
                let (folder, name) = match file.path.rfind('/') {
                    Some(cut) => (&file.path[..cut], &file.path[cut + 1..]),
                    None => ("", file.path.as_str()),
                };
                popover::picker_row(
                    theme,
                    top == Some(ix),
                    ix == active,
                    format!("changes-jump-row-{ix}"),
                )
                .id(("changes-jump-row", ix))
                .min_h(px(JUMP_ROW_HEIGHT))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.pick_jump(ix, window, cx);
                }))
                .child(
                    crate::file_icons::icon(
                        crate::file_icons::FileIconIdentity::file(&file.path),
                        theme.appearance,
                    )
                    .size(px(14.0))
                    .flex_none(),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(190.0))
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(if viewed { theme.text_muted } else { theme.text })
                        .child(SharedString::from(name.to_string())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .child(SharedString::from(folder.to_string())),
                )
                .children(chrome::status_tag(file.status, theme))
                .children(chrome::counts(file.additions, file.deletions, theme))
                .child(
                    // A fixed slot, so counts line up whether or not the
                    // file is viewed.
                    div().flex_none().size(px(12.0)).when(viewed, |el| {
                        el.child(
                            crate::icons::icon(crate::icons::CHECK)
                                .size(px(12.0))
                                .text_color(theme.accent),
                        )
                    }),
                )
                .into_any_element()
            })
            .collect();

        let list: AnyElement = if rows.is_empty() {
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child(SharedString::from("No files listed"))
                .into_any_element()
        } else {
            let rail = crate::settings::widgets::rail(
                &mut self.jump_menu_scroll,
                "changes-jump-scrollbar",
                theme,
                cx,
                |changes| &mut changes.jump_menu_scroll,
            );
            let list = popover::menu_scroll_list("changes-jump-list", &list_scroll)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .max_h(px(320.0))
                .children(rows);
            popover::menu_scroll_host("changes-jump-list-host")
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if this.jump_menu_scroll.set_list_hovered(*hovered) {
                        cx.notify();
                    }
                }))
                .child(popover::faded_menu_list(&list_scroll, list))
                .children(rail)
                .into_any_element()
        };

        popover::popover_card(theme)
            .w(px(JUMP_MENU_WIDTH))
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::jump_menu_key))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_jump_menu(cx)))
            .flex()
            .flex_col()
            .child(list)
            .into_any_element()
    }

    /// Test and fixture hook: open the file list.
    #[cfg(any(test, feature = "diff-review-fixture"))]
    pub fn open_jump_menu_for_fixture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_jump_menu(window, cx);
    }

    /// Test hook: pick row `ix` of the open file list.
    #[cfg(test)]
    pub(super) fn pick_jump_for_fixture(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_jump(ix, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_walks_files_and_previous_returns_to_the_header_first() {
        // At a header: next and previous move a whole file.
        assert_eq!(step_target(2, true, 1, 5), Some(3));
        assert_eq!(step_target(2, true, -1, 5), Some(1));
        // Mid-file: previous goes to this file's header, next to the next file.
        assert_eq!(step_target(2, false, -1, 5), Some(2));
        assert_eq!(step_target(2, false, 1, 5), Some(3));
        // The ends hold.
        assert_eq!(step_target(0, true, -1, 5), Some(0));
        assert_eq!(step_target(4, true, 1, 5), Some(4));
        assert_eq!(step_target(0, true, 1, 0), None);
    }
}
