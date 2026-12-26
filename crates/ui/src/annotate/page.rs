//! Settings → Annotate: turn it on, pick the shortcut, how it works, and
//! where annotations are kept.
use gpui::{
    AnyElement, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div,
    prelude::*, px,
};

use super::{Controller, KEEP, SHORTCUTS};
use crate::popover;
use crate::settings::{self, widgets};
use crate::theme::Theme;

pub(crate) struct AnnotatePage {
    controller: Entity<Controller>,
    scroll: widgets::PageScroll,
    shortcut_select: widgets::SelectState,
    keep_select: widgets::SelectState,
    _observe: Subscription,
}

impl AnnotatePage {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let controller = super::controller(cx);
        Self {
            _observe: cx.observe(&controller, |_, _, cx| cx.notify()),
            controller,
            scroll: widgets::PageScroll::default(),
            shortcut_select: widgets::SelectState::default(),
            keep_select: widgets::SelectState::default(),
        }
    }

    fn update(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut super::AnnotateSettings),
    ) {
        settings::update(settings::SavePolicy::Immediate, cx, |s| {
            mutate(&mut s.annotate)
        });
        super::apply_settings(cx);
        cx.notify();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for AnnotatePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

fn description(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn text_column(theme: &Theme, title: &str, detail: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(160.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(widgets::row_title(
            theme,
            SharedString::from(title.to_owned()),
        ))
        .child(description(theme, detail))
}

/// `~/…` for paths in the home folder.
fn tilde(path: &std::path::Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if path.starts_with(&home) => {
            format!("~/{}", path.strip_prefix(&home).unwrap_or(path).display())
        }
        _ => path.display().to_string(),
    }
}

fn key(theme: &Theme, label: &str) -> gpui::Div {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.surface_raised)
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text)
        .child(SharedString::from(label.to_owned()))
}

/// A switch row's switch, with keyboard and assistive-tech handling.
fn switch(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &mut Context<AnnotatePage>,
    toggle: impl Fn(&mut AnnotatePage, &mut Context<AnnotatePage>) + Clone + 'static,
) -> AnyElement {
    let weak = cx.entity().downgrade();
    let on_key = toggle.clone();
    let on_a11y = toggle.clone();
    widgets::toggle_switch(theme, on, id)
        .id(id)
        .cursor_pointer()
        .tab_index(0)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
        .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                on_key(this, cx);
            }
        }))
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
            weak.update(cx, |this, cx| on_a11y(this, cx)).ok();
        })
        .into_any_element()
}

impl Render for AnnotatePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let current = settings::current(cx).annotate;
        let supported = super::supported();
        let shortcut_ready = self.controller.read(cx).shortcut_ready;
        let shortcut = super::shortcut_label(&current.shortcut);
        let model_ready = crate::dictation::enabled(cx);
        let availability = halterio_annotate::platform::availability();
        // Wayland: Shift can't draw, the capsule's Draw button does.
        #[cfg(target_os = "linux")]
        let draw_button = super::linux::draw_button();
        #[cfg(not(target_os = "linux"))]
        let draw_button = false;
        #[cfg(target_os = "linux")]
        let notes = super::linux::notes(&shortcut);
        #[cfg(not(target_os = "linux"))]
        let notes: Vec<(&str, String, bool)> = Vec::new();

        // Turning it on.
        let mut intro = widgets::section_card(&theme).child(
            widgets::card_row(&theme, true)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(widgets::row_title(&theme, "Annotate"))
                                .child(widgets::badge(&theme, "Experimental")),
                        )
                        .child(description(
                            &theme,
                            if supported {
                                "Record your screen, draw on it and talk; the session gets numbered keyframes with your marks and what you said"
                            } else {
                                "Annotate works on macOS, Windows and Linux for now"
                            },
                        )),
                )
                .when(supported, |row| {
                    row.child(switch(&theme, "annotate-enable", "Annotate", current.enabled, cx, |this, cx| {
                        this.update(cx, |s| s.enabled = !s.enabled);
                        if settings::current(cx).annotate.enabled {
                            super::warn_if_untranscribed(cx);
                        }
                    }))
                }),
        );
        if supported && current.enabled {
            if !shortcut_ready {
                intro = intro.child(widgets::card_row(&theme, false).child(text_column(
                    &theme,
                    "Shortcut unavailable",
                    format!("Another app uses {shortcut}. Pick another shortcut below."),
                )));
            }
            if let Err(why) = &availability {
                let open = matches!(
                    why,
                    halterio_annotate::platform::Unavailable::ScreenRecording
                );
                intro = intro.child(
                    widgets::card_row(&theme, false)
                        .child(text_column(&theme, why.title(), why.to_string()))
                        .when(open, |row| {
                            row.child(
                                widgets::ghost_action(&theme)
                                    .id("annotate-screen-recording")
                                    .role(gpui::Role::Button)
                                    .aria_label("Open System Settings")
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .child("Open System Settings")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        halterio_annotate::platform::request_screen_recording();
                                        cx.open_url(super::SCREEN_RECORDING_SETTINGS);
                                    })),
                            )
                        }),
                );
            }
            // What this desktop lacks (Linux), problems in the warning colour.
            for (title, text, problem) in notes {
                intro = intro.child(
                    widgets::card_row(&theme, false).child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(widgets::row_title(&theme, title))
                            .child(
                                description(&theme, text)
                                    .when(problem, |d| d.text_color(theme.warning)),
                            ),
                    ),
                );
            }
        }

        let mut column = widgets::page_column()
            .child(widgets::page_header(&theme, "Annotate", None))
            .child(intro);

        if supported {
            // Shortcut and drawing.
            let selected = SHORTCUTS
                .iter()
                .position(|(c, _)| *c == current.shortcut)
                .unwrap_or(0);
            let shortcut_control = widgets::select(
                "annotate-shortcut",
                "Shortcut",
                &theme,
                |page: &mut Self| &mut page.shortcut_select,
            )
            .options(
                SHORTCUTS
                    .iter()
                    .map(|(combo, _)| widgets::SelectOption::new(super::shortcut_label(combo))),
                selected,
            )
            .width(120.0)
            .on_select(|page, ix, _, cx| {
                let combo = SHORTCUTS[ix].0.to_owned();
                page.update(cx, |s| s.shortcut = combo);
            })
            .render(&self.shortcut_select, cx);
            let untranscribed = super::transcription_missing(cx);
            let narration_detail = if !current.narrate {
                "Off: keyframes and marks only".to_owned()
            } else {
                untranscribed.clone().unwrap_or_else(|| {
                    "Transcribed on this device with the Voice dictation model".to_owned()
                })
            };
            let narration_text = div()
                .flex_1()
                .min_w(px(160.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(widgets::row_title(&theme, "Narration"))
                .child(
                    description(&theme, narration_detail)
                        .when(untranscribed.is_some(), |d| d.text_color(theme.warning)),
                );
            let open_voice = untranscribed.is_some().then(|| {
                widgets::text_action(&theme, widgets::ActionTone::Filled, "Open Voice")
                    .id("annotate-open-voice")
                    .role(gpui::Role::Button)
                    .aria_label("Open Voice settings to set up dictation")
                    .tab_index(0)
                    .cursor_pointer()
                    .on_click(|_, _, cx| super::open_voice_settings(cx))
            });
            let controls = widgets::section_card(&theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(&theme, true)
                        .child(text_column(
                            &theme,
                            "Shortcut",
                            "Tap to start and stop; hold while recording to draw",
                        ))
                        .child(shortcut_control),
                )
                .when(!draw_button, |card| {
                    card.child(
                        widgets::card_row(&theme, false)
                            .child(text_column(
                                &theme,
                                "Shift draws",
                                format!(
                                    "Hold {} alone while recording to draw too",
                                    super::shift_label()
                                ),
                            ))
                            .child(switch(
                                &theme,
                                "annotate-shift",
                                "Shift draws",
                                current.shift_draws,
                                cx,
                                |this, cx| this.update(cx, |s| s.shift_draws = !s.shift_draws),
                            )),
                    )
                })
                .child(
                    widgets::card_row(&theme, false)
                        .child(narration_text)
                        .children(open_voice)
                        .child(switch(
                            &theme,
                            "annotate-narrate",
                            "Narration",
                            current.narrate,
                            cx,
                            |this, cx| {
                                this.update(cx, |s| s.narrate = !s.narrate);
                                super::warn_if_untranscribed(cx);
                            },
                        )),
                );
            column = column.child(widgets::section(&theme, "Shortcut", controls));

            // How it works.
            let steps: [(&str, Option<&str>, String); 4] = [
                ("Start", Some(shortcut.as_str()), "Tap the shortcut to record the screen under the pointer; talk as you go".into()),
                ("Draw", Some(shortcut.as_str()), if draw_button {
                    "While recording, hold the shortcut and move the pointer, or click Draw in the capsule".into()
                } else if current.shift_draws {
                    format!("While recording, hold the shortcut (or {}) and move the pointer, no click", super::shift_label())
                } else {
                    "While recording, hold the shortcut and move the pointer, no click".into()
                }),
                ("Stop", Some(shortcut.as_str()), "Tap it again: the annotation is built and copied, ready to paste".into()),
                ("Send", None, "Click Add to session in the capsule to put the keyframes and your words in the current session".into()),
            ];
            let mut how = widgets::section_card(&theme).mt(px(0.0));
            for (i, (title, key_label, detail)) in steps.into_iter().enumerate() {
                how = how.child(
                    widgets::card_row(&theme, i == 0)
                        .child(
                            div()
                                .flex_none()
                                .w(px(16.0))
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from((i + 1).to_string())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(widgets::row_title(&theme, title))
                                        .children(key_label.map(|label| key(&theme, label))),
                                )
                                .child(description(&theme, detail)),
                        ),
                );
            }
            column = column.child(widgets::section(&theme, "How it works", how));

            // Storage.
            let root = self.controller.read(cx).root().to_path_buf();
            let shown = tilde(&root);
            let keep_selected = KEEP
                .iter()
                .position(|(d, _)| *d == current.keep_days)
                .unwrap_or(0);
            let keep_control =
                widgets::select("annotate-keep", "Keep", &theme, |page: &mut Self| {
                    &mut page.keep_select
                })
                .options(
                    KEEP.iter()
                        .map(|(_, label)| widgets::SelectOption::new(*label)),
                    keep_selected,
                )
                .width(140.0)
                .on_select(|page, ix, _, cx| {
                    let days = KEEP[ix].0;
                    page.update(cx, |s| s.keep_days = days);
                })
                .render(&self.keep_select, cx);
            let storage = widgets::section_card(&theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(&theme, true)
                        .child(text_column(&theme, "Annotations folder", shown))
                        .child(
                            widgets::text_action(&theme, widgets::ActionTone::Filled, "Show")
                                .id("annotate-show-folder")
                                .role(gpui::Role::Button)
                                .aria_label("Show the annotations folder")
                                .tab_index(0)
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let _ = std::fs::create_dir_all(&root);
                                    cx.reveal_path(&root);
                                })),
                        ),
                )
                .child(
                    widgets::card_row(&theme, false)
                        .child(text_column(
                            &theme,
                            "Keep",
                            "Screen samples and audio are deleted as soon as an annotation is built",
                        ))
                        .child(keep_control),
                );
            column = column.child(widgets::section(&theme, "Storage", storage));
        }

        let scrollbar = popover::rail(self, "annotate-page-scrollbar", &theme, cx);
        div()
            .id("annotate-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("annotate-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
