//! How a dialog looks: a header with who asks, the blocks in the order the
//! agent gave them, and the buttons. Sizes are fixed here: the agent picks
//! what is shown, never how.

use gpui::{
    AnyElement, Context, Focusable as _, FontWeight, ObjectFit, Render, SharedString, Window, div,
    img, prelude::*, px,
};
use halterio_proto::dialogs::{Block, Choice, Picture};

use super::{DialogWindow, DialogWindowEvent, Field, Sending, Standing};
use crate::icons::{self, icon};
use crate::popover;
use crate::theme::Theme;
use crate::tool_images::{ImageKey, Loader, Thumb};

const WIDTH: f32 = 520.0;
/// With pictures to compare side by side.
const WIDE: f32 = 640.0;
const PICTURE_MAX_HEIGHT: f32 = 240.0;
const OPTION_PICTURE_HEIGHT: f32 = 132.0;
const TEXT: f32 = 14.0;
const RAIL_ROOM: f32 = 16.0;
const SMALL: f32 = 12.5;

/// The keyboard's ring, inside the element so a scrolling body doesn't cut it.
fn ring<E: InteractiveElement>(el: E, theme: &Theme) -> E {
    let color = theme.accent;
    el.focus_visible(move |style| {
        style.shadow(vec![gpui::BoxShadow {
            color,
            offset: gpui::point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(2.0),
            inset: true,
        }])
    })
}

/// A radio button, or a check box where several go.
fn mark(theme: &Theme, several: bool, on: bool) -> gpui::Div {
    let on_accent = theme.on_accent;
    div()
        .flex_none()
        .size(px(16.0))
        .rounded(px(if several { 4.0 } else { 8.0 }))
        .border_1()
        .border_color(if on {
            theme.accent
        } else {
            theme.text_muted.opacity(0.5) // contrast-exempt: control border, not text
        })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |mark| {
            mark.bg(theme.accent_strong).child(if several {
                icon(icons::CHECK)
                    .size(px(11.0))
                    .text_color(on_accent)
                    .into_any_element()
            } else {
                div()
                    .size(px(6.0))
                    .rounded(px(3.0))
                    .bg(on_accent)
                    .into_any_element()
            })
        })
}

fn suggested_tag(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(theme.accent.opacity(0.14))
        .text_size(crate::typography::ui_rems(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text)
        .child("Suggested")
}

impl DialogWindow {
    /// The picture's bounded copy, held while the dialog is up.
    fn thumb(&mut self, picture: &Picture, cx: &mut Context<Self>) -> Thumb {
        let (engine, local) = {
            let state = self.state.read(cx);
            (state.engine().cloned(), state.local_device_id.clone())
        };
        let key = ImageKey {
            device: self.host.clone().or(local.clone()).unwrap_or_default(),
            path: picture.path.clone(),
        };
        let holder = SharedString::from(picture.path.clone());
        let loader = Loader {
            engine,
            local_device: local,
        };
        self.images
            .hold(&holder, vec![key], &loader, Self::images_of, cx)
            .pop()
            .unwrap_or(Thumb::Failed)
    }

    /// A picture on its plate. `height` is fixed for the pictures of a
    /// choice, so the options line up; alone, a picture takes its own shape.
    fn render_picture(
        &mut self,
        id: String,
        picture: &Picture,
        width: f32,
        height: Option<f32>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thumb = self.thumb(picture, cx);
        let (image, aspect) = match thumb {
            Thumb::Ready { image, aspect } => (Some(image), aspect),
            Thumb::Loading => (None, 16.0 / 9.0),
            Thumb::Failed => {
                return div()
                    .w_full()
                    .h(px(height.unwrap_or(56.0)))
                    .rounded(px(8.0))
                    .bg(crate::theme::ink(0.035))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(SMALL))
                    .text_color(theme.text_muted)
                    .child("This picture isn’t available")
                    .into_any_element();
            }
        };
        let tall = height.unwrap_or_else(|| (width / aspect).min(PICTURE_MAX_HEIGHT));
        let name = SharedString::from(picture.name.clone());
        let label = SharedString::from(format!("Enlarge {name}"));
        let path = picture.path.clone();
        let selector = id.clone();
        let group = SharedString::from(format!("{id}-group"));
        let accent = theme.accent;
        let frame = div()
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(tall))
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(crate::theme::ink(0.035))
            .border_1()
            .border_color(crate::theme::hairline(0.07))
            .flex()
            .items_center()
            .justify_center();
        let Some(image) = image else {
            return frame.into_any_element();
        };
        let shown = (tall * aspect).min(width);
        frame
            .child(
                img(image)
                    .w(px(shown - 2.0))
                    .h(px(tall - 2.0))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || selector.clone())
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .tab_index(0)
                    .tooltip(crate::settings::widgets::text_tooltip("Enlarge"))
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .bg(gpui::black().opacity(0.55))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(0.75)
                    .hover(|el| el.opacity(1.0))
                    .focus_visible(move |el| el.opacity(1.0).border_2().border_color(accent))
                    .child(
                        icon(icons::EXPAND_ARROWS)
                            .size(px(13.0))
                            .text_color(gpui::white()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.enlarge(path.clone(), name.clone(), window, cx);
                    })),
            )
            .into_any_element()
    }

    /// What holds question `at`: not a tab stop, but Tab goes on from it.
    fn question(&self, at: usize) -> gpui::Div {
        div()
            .debug_selector(move || format!("dialog-question-{at}"))
            .track_focus(&self.fields[at].focus)
            .tab_index(0)
            .tab_stop(false)
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.0))
    }

    fn question_label(
        label: &str,
        hint: Option<&'static str>,
        missed: bool,
        theme: &Theme,
    ) -> gpui::Div {
        let hint = if missed {
            Some("Needs an answer")
        } else {
            hint
        };
        let color = if missed {
            theme.danger
        } else {
            theme.text_muted
        };
        div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(6.0))
            .text_size(crate::typography::ui_rems(TEXT))
            .line_height(px(20.0))
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(label.to_owned()),
            )
            .children(hint.map(|hint| {
                div()
                    .text_size(crate::typography::ui_rems(SMALL))
                    .text_color(color)
                    .child(hint)
            }))
    }

    /// The frame of one option: picked, or not.
    fn option_frame(
        &self,
        id: String,
        label: SharedString,
        several: bool,
        on: bool,
        missed: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let live = self.open() && self.sending.is_none();
        let selector = id.clone();
        let el = div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .role(if several {
                gpui::Role::CheckBox
            } else {
                gpui::Role::RadioButton
            })
            .aria_label(label)
            .aria_toggled(on.into())
            .min_w_0()
            .rounded(px(10.0))
            .border_1()
            .border_color(if missed {
                theme.danger.opacity(0.6)
            } else if on {
                theme.accent.opacity(0.7)
            } else {
                crate::theme::hairline(0.09)
            })
            .bg(if on {
                theme.accent.opacity(0.09)
            } else {
                crate::theme::ink(0.02)
            })
            .when(!live && !on, |el| el.opacity(0.7))
            .when(live, |el| {
                el.tab_index(0)
                    .cursor_pointer()
                    .when(!on, |el| el.hover(|el| el.bg(crate::theme::ink(0.06))))
            });
        ring(el, theme)
    }

    fn option_words(option: &Choice, theme: &Theme) -> gpui::Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(8.0))
                    .gap_y(px(2.0))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(crate::typography::ui_rems(TEXT))
                            .line_height(px(20.0))
                            .text_color(theme.text)
                            .child(option.label.clone()),
                    )
                    .when(option.suggested, |el| el.child(suggested_tag(theme))),
            )
            .children(option.description.clone().map(|text| {
                div()
                    .text_size(crate::typography::ui_rems(SMALL))
                    .line_height(px(18.0))
                    .text_color(theme.text_muted)
                    .child(text)
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_choice(
        &mut self,
        at: usize,
        label: &str,
        options: &[Choice],
        several: bool,
        optional: bool,
        width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(Field {
            picks, own, input, ..
        }) = self.fields.get(at)
        else {
            return div().into_any_element();
        };
        let (picks, own, input) = (picks.clone(), *own, input.clone());
        let missed = self.missed == Some(at);
        let pictured = options.iter().any(|option| option.picture.is_some());
        let gap = 8.0;
        let column = (width - gap) / 2.0;
        let mut list = div().flex().gap(px(gap)).map(|el| {
            if pictured {
                el.flex_row().flex_wrap()
            } else {
                el.flex_col()
            }
        });
        for (ix, option) in options.iter().enumerate() {
            let on = picks.contains(&ix);
            let picture = option.picture.clone().map(|picture| {
                self.render_picture(
                    format!("dialog-picture-{at}-{ix}"),
                    &picture,
                    column - 18.0,
                    Some(OPTION_PICTURE_HEIGHT),
                    theme,
                    cx,
                )
            });
            let words = div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(div().pt(px(2.0)).child(mark(theme, several, on)))
                .child(Self::option_words(option, theme));
            let row = self
                .option_frame(
                    format!("dialog-option-{at}-{ix}"),
                    option.label.clone().into(),
                    several,
                    on,
                    missed,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.pick(at, ix, cx)));
            list = list.child(if pictured {
                row.w(px(column))
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(picture)
                    .child(words)
            } else {
                row.w_full().px(px(12.0)).py(px(9.0)).child(words)
            });
        }
        // Their own words are always an answer. Once it ended, only when
        // that is what they said.
        if self.open() || own {
            let field = own.then(|| {
                if self.open() {
                    popover::dialog_field(input.clone().into_any_element())
                        .mt(px(8.0))
                        // Typing in it isn't a click on the option.
                        .id(SharedString::from(format!("dialog-own-field-{at}")))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .into_any_element()
                } else {
                    div()
                        .text_size(crate::typography::ui_rems(SMALL))
                        .line_height(px(18.0))
                        .text_color(theme.text_muted)
                        .child(input.read(cx).text().to_owned())
                        .into_any_element()
                }
            });
            list = list.child(
                self.option_frame(
                    format!("dialog-own-{at}"),
                    "Something else".into(),
                    several,
                    own,
                    missed,
                    theme,
                )
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .on_click(cx.listener(move |this, _, window, cx| this.pick_own(at, window, cx)))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(div().pt(px(2.0)).child(mark(theme, several, own)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::typography::ui_rems(TEXT))
                                .line_height(px(20.0))
                                .text_color(if own { theme.text } else { theme.text_muted })
                                .child("Something else")
                                .children(field),
                        ),
                ),
            );
        }
        self.question(at)
            .child(Self::question_label(
                label,
                match (several, optional) {
                    (true, true) => Some("Pick any, or none"),
                    (true, false) => Some("Pick one or more"),
                    (false, true) => Some("Optional"),
                    (false, false) => None,
                },
                missed,
                theme,
            ))
            .child(list)
            .into_any_element()
    }

    fn render_input(
        &self,
        at: usize,
        label: &str,
        optional: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(field) = self.fields.get(at) else {
            return div().into_any_element();
        };
        let body = if self.open() {
            popover::dialog_field(field.input.clone().into_any_element())
                .when(self.missed == Some(at), |el| {
                    el.border_color(theme.danger.opacity(0.6))
                })
                .debug_selector(move || format!("dialog-input-{at}"))
                .into_any_element()
        } else {
            let text = field.input.read(cx).text().trim().to_owned();
            div()
                .text_size(crate::typography::ui_rems(TEXT))
                .line_height(px(20.0))
                .text_color(theme.text_muted)
                .child(if text.is_empty() {
                    "No answer".to_owned()
                } else {
                    text
                })
                .into_any_element()
        };
        self.question(at)
            .child(Self::question_label(
                label,
                optional.then_some("Optional"),
                self.missed == Some(at),
                theme,
            ))
            .child(body)
            .into_any_element()
    }

    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let muted = theme.text_muted;
        let later = if self.open() { "Answer later" } else { "Close" };
        div()
            .flex_none()
            .flex()
            .items_start()
            .gap(px(12.0))
            .children(self.asker.face.map(|face| face.plate(36.0, 3.0, None)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child(format!("{} asks", self.asker.name())),
                    )
                    .child(popover::dialog_title(theme, &self.asked.dialog.title)),
            )
            .child(
                popover::keyboard_button(div(), theme)
                    .id("dialog-later")
                    .debug_selector(|| "dialog-later".into())
                    .aria_label(later)
                    .tooltip(crate::settings::widgets::text_tooltip(later))
                    .flex_none()
                    .size(px(26.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|el| el.bg(crate::theme::ink(0.07)))
                    .child(icon(icons::CLOSE).size(px(14.0)).text_color(muted))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogWindowEvent::Close))),
            )
    }

    fn render_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let row = div()
            .flex_none()
            .mt(px(16.0))
            .flex()
            .items_center()
            .gap(px(8.0));
        if let Some(line) = self.standing.ended_line(self.asker.name()) {
            return row
                .child(
                    div()
                        .debug_selector(|| "dialog-ended".into())
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child(line),
                )
                .child(
                    popover::btn_primary(theme, "Close")
                        .id("dialog-close")
                        .debug_selector(|| "dialog-close".into())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogWindowEvent::Close))),
                );
        }
        let ready = self.sending.is_none() && self.problem(cx).is_none();
        let dimmed = if ready { 1.0 } else { 0.5 };
        let sending = self.sending == Some(Sending::Answer);
        let row = row
            .child(
                popover::btn_ghost(
                    theme,
                    if self.sending == Some(Sending::Skip) {
                        "Skipping…"
                    } else {
                        "Skip"
                    },
                    "dialog-skip",
                )
                .id("dialog-skip")
                .debug_selector(|| "dialog-skip".into())
                .tooltip(crate::settings::widgets::text_tooltip(format!(
                    "{} goes on without an answer",
                    self.asker.name()
                )))
                .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
            )
            .child(div().flex_1());
        let submit = |label: &str| {
            popover::btn_primary(theme, if sending { "Sending…" } else { label })
                .id("dialog-send")
                .debug_selector(|| "dialog-send".into())
                .opacity(dimmed)
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        };
        if !self.asked.dialog.approval {
            return row.child(submit("Send"));
        }
        if self.changing {
            return row
                .child(
                    popover::btn_ghost(theme, "Back", "dialog-back")
                        .id("dialog-back")
                        .debug_selector(|| "dialog-back".into())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.set_changing(false, window, cx)),
                        ),
                )
                .child(submit("Send changes"));
        }
        row.child(
            popover::btn_ghost(theme, "Ask for changes…", "dialog-changes")
                .id("dialog-changes")
                .debug_selector(|| "dialog-changes".into())
                .on_click(cx.listener(|this, _, window, cx| this.set_changing(true, window, cx))),
        )
        .child(submit("Approve"))
    }

    fn render_blocks(
        &mut self,
        width: f32,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let dialog = self.asked.dialog.clone();
        let mut question = 0;
        self.question_blocks.clear();
        let mut blocks = Vec::with_capacity(dialog.blocks.len() + 1);
        for (ix, block) in dialog.blocks.iter().enumerate() {
            blocks.push(match block {
                Block::Text { .. } => {
                    let Some(Some(tree)) = self.texts.get(ix) else {
                        continue;
                    };
                    div()
                        .flex_none()
                        .text_color(theme.text)
                        .child(crate::whats_new::render_markdown(
                            tree,
                            &format!("dialog-{}-{ix}", self.asked.dialog_id),
                            &self.cache,
                            theme,
                            window,
                        ))
                        .into_any_element()
                }
                Block::Image { picture, caption } => div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(self.render_picture(
                        format!("dialog-image-{ix}"),
                        picture,
                        width,
                        None,
                        theme,
                        cx,
                    ))
                    .children(caption.clone().map(|caption| {
                        div()
                            .text_size(crate::typography::ui_rems(SMALL))
                            .text_color(theme.text_muted)
                            .child(caption)
                    }))
                    .into_any_element(),
                Block::Choice {
                    label,
                    options,
                    multiple,
                    optional,
                    ..
                } => {
                    question += 1;
                    self.question_blocks.push(blocks.len());
                    self.render_choice(
                        question - 1,
                        label,
                        options,
                        *multiple,
                        *optional,
                        width,
                        theme,
                        cx,
                    )
                }
                Block::Input {
                    label, optional, ..
                } => {
                    question += 1;
                    self.question_blocks.push(blocks.len());
                    self.render_input(question - 1, label, *optional, theme, cx)
                }
                Block::Unknown => continue,
            });
        }
        let comment = match &self.standing {
            Standing::Open if self.changing => Some(
                popover::dialog_field(self.comment.clone().into_any_element())
                    .debug_selector(|| "dialog-comment".into())
                    .into_any_element(),
            ),
            Standing::Ended(_, Some(response)) if !response.comment.is_empty() => Some(
                div()
                    .text_size(crate::typography::ui_rems(TEXT))
                    .line_height(px(20.0))
                    .text_color(theme.text_muted)
                    .child(response.comment.clone())
                    .into_any_element(),
            ),
            _ => None,
        };
        blocks.extend(comment.map(|comment| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Self::question_label("Changes", None, false, theme))
                .child(comment)
                .into_any_element()
        }));
        blocks
    }
}

impl popover::ScrollRailHost for DialogWindow {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.bar
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        Some(self.scroll.clone())
    }
}

impl DialogWindow {
    /// How far the questions scroll, and how much of them shows.
    fn scroll_room(&self) -> (gpui::Pixels, gpui::Pixels) {
        (self.scroll.max_offset().y, self.scroll.bounds().size.height)
    }
}

impl Render for DialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_popup();
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.root_focus, cx);
        }
        if std::mem::take(&mut self.missed_focus_pending)
            && let Some(field) = self.missed.and_then(|at| self.fields.get(at))
        {
            // Ready to type, or to Tab into the options.
            let to = if field.multiple.is_none() || field.own {
                field.input.focus_handle(cx)
            } else {
                field.focus.clone()
            };
            self.keyboard_in = self.missed;
            window.focus(&to, cx);
        }
        if std::mem::take(&mut self.comment_focus_pending) {
            window.focus(&self.comment.focus_handle(cx), cx);
        }
        // What was said fills the fields once it ended, whoever filled them.
        self.show_answer(cx);
        let viewport = window.viewport_size();
        let pictured = self.asked.dialog.blocks.iter().any(|block| {
            matches!(block, Block::Choice { options, .. }
                if options.iter().any(|option| option.picture.is_some()))
        });
        let card_width = if pictured { WIDE } else { WIDTH }
            .min(f32::from(viewport.width) - 48.0)
            .max(320.0);
        // The card's padding and border.
        let width = card_width - 42.0;
        let blocks = self.render_blocks(width, &theme, window, cx);
        let error = self.error.clone().or_else(|| {
            (self.open() && self.asked.dialog.has_unknown())
                .then(|| self.problem(cx))
                .flatten()
                .map(Into::into)
        });
        let rail = popover::rail(self, "agent-dialog-rail", &theme, cx);
        // The rail and the fade are drawn from the last layout: again when
        // this one turns out different (a picture, a field that opened).
        let drawn = self.scroll_room();
        cx.on_next_frame(window, move |this, _, cx| {
            if this.scroll_room() != drawn {
                cx.notify();
            }
        });
        let title = SharedString::from(self.asked.dialog.title.clone());
        let card = popover::dialog_card(&theme)
            .id("agent-dialog-card")
            .debug_selector(|| "agent-dialog".into())
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .track_focus(&self.root_focus)
            .tab_group()
            .tab_stop(false)
            .w(px(card_width))
            .max_h(viewport.height - px(48.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                match keystroke.key.as_str() {
                    "escape" => this.dismiss(cx),
                    "enter" if keystroke.modifiers.secondary() => this.submit(cx),
                    "tab" => {
                        crate::shell::move_settings_focus(
                            &this.root_focus,
                            &this.end_focus,
                            keystroke.modifiers.shift,
                            window,
                            cx,
                        );
                        this.follow_keyboard(window, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(self.render_header(&theme, cx))
            .child(
                // The rail runs in the card's margin, beside the questions.
                div()
                    .relative()
                    .mt(px(14.0))
                    .mr(px(-RAIL_ROOM))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        crate::edge_fade::edge_faded(
                            18.0,
                            true,
                            true,
                            div()
                                .id("agent-dialog-body")
                                .debug_selector(|| "agent-dialog-body".into())
                                .pr(px(RAIL_ROOM))
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .flex()
                                .flex_col()
                                .gap(px(18.0))
                                .children(blocks),
                        )
                        .fade_overflow_y(&self.scroll),
                    )
                    .children(rail),
            )
            .children(error.map(|error| {
                div()
                    .id("dialog-error")
                    .debug_selector(|| "dialog-error".into())
                    .role(gpui::Role::Alert)
                    .aria_label(error.clone())
                    .flex_none()
                    .mt(px(12.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(self.render_footer(&theme, cx))
            .child(
                div()
                    .id("agent-dialog-end")
                    .track_focus(&self.end_focus)
                    .tab_index(0)
                    .tab_stop(false),
            );
        let preview = self.preview.clone().map(|preview| {
            let weak = cx.weak_entity();
            crate::attachments::lightbox(
                window,
                &preview,
                &self.preview_focus,
                move |window, cx| {
                    let focus = weak.update(cx, |this, cx| {
                        this.preview = None;
                        cx.notify();
                        this.root_focus.clone()
                    });
                    if let Ok(focus) = focus {
                        window.focus(&focus, cx);
                    }
                },
                cx,
            )
        });
        div()
            .child(popover::modal(
                "agent-dialog",
                viewport,
                card.into_any_element(),
            ))
            .children(preview)
    }
}
