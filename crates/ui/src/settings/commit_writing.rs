//! Settings → General → Commit and PR writing: how the Changes pane's commit
//! dialog drafts commit messages and pull requests (Q9), after t3code's
//! "Writing & review" settings. The style (repository conventions,
//! Conventional Commits, or custom instructions), whether to fill in the
//! repo's pull request template, and an optional writer model; without one,
//! the thread naming model writes.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_engine::registry::TitleSettings;
use halterio_proto::commit_checkout::{WriterModel, WritingSettings, WritingStyle};
use halterio_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::pickers::{Pickers, TitleModelPicked};
use crate::popover::Loadable;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// How long typing pauses before custom instructions save.
const SAVE_DELAY: Duration = Duration::from_millis(700);
const INSTRUCTIONS_HEIGHT: f32 = 96.0;

pub struct CommitWritingCard {
    state: Entity<AppState>,
    settings: Loadable<WritingSettings>,
    /// The thread naming model, which a new writer model starts from.
    titles: TitleSettings,
    style_select: widgets::SelectState,
    instructions: Entity<ComposerInput>,
    picker: Entity<Pickers>,
    /// The switch is on but no writer model is picked yet.
    choosing_writer: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    save_later: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CommitWritingCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let picker = {
            let state = state.clone();
            cx.new(|cx| Pickers::new_for_titles(state, TitleSettings::default(), cx))
        };
        let instructions = cx.new(|cx| {
            ComposerInput::new(
                "Keep subjects under 50 characters. Use short bullet points in descriptions.",
                cx,
            )
            .with_viewport_height(INSTRUCTIONS_HEIGHT)
            .with_accessibility_role(gpui::Role::TextInput)
        });
        let subscriptions = vec![
            cx.subscribe(
                &picker,
                |this: &mut Self, _, event: &TitleModelPicked, cx| {
                    let Some(harness) = event.0.harness else {
                        return;
                    };
                    this.choosing_writer = false;
                    this.update(cx, |settings| {
                        settings.writer = Some(WriterModel {
                            harness,
                            model: event.0.model.clone(),
                        });
                    });
                },
            ),
            cx.subscribe(&instructions, |this: &mut Self, _, event, cx| match event {
                ComposerInputEvent::Submitted => this.save_instructions(cx),
                ComposerInputEvent::Edited => {
                    this.save_later = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SAVE_DELAY).await;
                        this.update(cx, |card, cx| card.save_instructions(cx)).ok();
                    }));
                }
                _ => {}
            }),
            // Settings can open before the engine connects: load once it does.
            cx.observe(&state, |this: &mut Self, _, cx| {
                if matches!(this.settings, Loadable::Idle) {
                    this.load(cx);
                }
            }),
        ];
        let mut card = Self {
            state,
            settings: Loadable::Idle,
            titles: TitleSettings::default(),
            style_select: widgets::SelectState::default(),
            instructions,
            picker,
            choosing_writer: false,
            error: None,
            task: None,
            save_later: None,
            _subscriptions: subscriptions,
        };
        card.load(cx);
        #[cfg(feature = "project-palette-fixture")]
        card.fixture(cx);
        card
    }

    /// Fixture hook (`sidebar-fixture`): `HALTERIO_FIXTURE_WRITING=custom`
    /// shows custom instructions and a separate writer model, any other
    /// value the defaults.
    #[cfg(feature = "project-palette-fixture")]
    fn fixture(&mut self, cx: &mut Context<Self>) {
        let Ok(what) = std::env::var("HALTERIO_FIXTURE_WRITING") else {
            return;
        };
        let settings = if what == "custom" {
            WritingSettings {
                style: WritingStyle::Custom,
                custom_instructions: "Keep subjects under 50 characters, in the imperative.\nList user-visible changes first in pull requests.".into(),
                follow_pull_request_templates: false,
                writer: Some(WriterModel {
                    harness: halterio_proto::HarnessId::ClaudeCode,
                    model: Some("claude-haiku-4-5".into()),
                }),
            }
        } else {
            WritingSettings::default()
        };
        self.task = None;
        self.apply(Ok(settings), true, cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if matches!(self.settings, Loadable::Idle) {
            self.settings = Loadable::Loading;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let writing = engine
                .client()
                .call_as::<WritingSettings>(methods::GET_WRITING_SETTINGS, serde_json::json!({}))
                .await
                .map_err(|e| crate::user_error::rpc("load the writing settings", &e));
            let titles = engine
                .client()
                .call_as::<TitleSettings>(methods::GET_TITLE_SETTINGS, serde_json::json!({}))
                .await
                .unwrap_or_default();
            this.update(cx, |card, cx| {
                card.titles = titles;
                card.apply(writing, true, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Take the device's authoritative settings (a load's, or a save's reply).
    fn apply(
        &mut self,
        result: Result<WritingSettings, String>,
        refill_instructions: bool,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(settings) => {
                if refill_instructions {
                    let text = settings.custom_instructions.clone();
                    self.instructions
                        .update(cx, |input, cx| input.set_text(text, cx));
                    // Filling the field isn't an edit to save.
                    self.save_later = None;
                }
                let picked = settings
                    .writer
                    .as_ref()
                    .map(|writer| TitleSettings {
                        harness: Some(writer.harness),
                        model: writer.model.clone(),
                    })
                    .unwrap_or_default();
                self.picker
                    .update(cx, |picker, cx| picker.set_title_settings(picked, cx));
                self.settings = Loadable::Ready(settings);
                self.error = None;
            }
            Err(error) if matches!(self.settings, Loadable::Ready(_)) => self.error = Some(error),
            Err(error) => self.settings = Loadable::Error(error),
        }
        cx.notify();
    }

    /// Change the settings and save them.
    fn update(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut WritingSettings)) {
        let Some(mut settings) = self.settings.ready().cloned() else {
            return;
        };
        change(&mut settings);
        self.save(settings, false, cx);
    }

    fn save(&mut self, settings: WritingSettings, refill: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        // Show the change at once; the reply corrects it if it was refused.
        self.settings = Loadable::Ready(settings.clone());
        let params = serde_json::to_value(settings).unwrap_or_default();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<WritingSettings>(methods::SET_WRITING_SETTINGS, params)
                .await
                .map_err(|e| crate::user_error::rpc("save the writing settings", &e));
            this.update(cx, |card, cx| card.apply(result, refill, cx))
                .ok();
        }));
        cx.notify();
    }

    fn save_instructions(&mut self, cx: &mut Context<Self>) {
        self.save_later = None;
        let text = self.instructions.read(cx).text().trim().to_owned();
        if self
            .settings
            .ready()
            .is_some_and(|settings| settings.custom_instructions != text)
        {
            self.update(cx, |settings| settings.custom_instructions = text);
        }
    }

    /// Turn the separate writer model on (starting from the thread naming
    /// model when it names one) or off.
    fn toggle_writer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.settings.ready() else {
            return;
        };
        if self.choosing_writer {
            self.choosing_writer = false;
            cx.notify();
            return;
        }
        if settings.writer.is_some() {
            self.update(cx, |settings| settings.writer = None);
            return;
        }
        let start = self.titles.harness.map(|harness| WriterModel {
            harness,
            model: self.titles.model.clone(),
        });
        match start {
            Some(writer) => self.update(cx, |settings| settings.writer = Some(writer)),
            // Nothing to copy: the picker opens and the first pick saves it.
            None => {
                self.choosing_writer = true;
                self.picker
                    .update(cx, |picker, cx| picker.open_model_menu(window, cx));
                cx.notify();
            }
        }
    }
}

fn row(
    theme: &Theme,
    first: bool,
    title: &str,
    description: &str,
    control: AnyElement,
) -> gpui::Div {
    widgets::card_row(theme, first)
        .flex_wrap()
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(widgets::row_title(theme, title.to_owned()))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .line_height(crate::typography::ui_rems(16.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(description.to_owned())),
                ),
        )
        .child(control)
}

fn switch(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.accent;
    widgets::toggle_switch(theme, on, id)
        .id(id)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .focus_visible(move |style| style.border_2().border_color(accent))
}

impl Render for CommitWritingCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let Some(settings) = self.settings.ready().cloned() else {
            let copy = match &self.settings {
                Loadable::Error(error) => error.clone(),
                _ => "Loading…".to_owned(),
            };
            return widgets::section(
                &theme,
                "Commit and PR writing",
                widgets::section_card(&theme).mt_0().child(
                    widgets::card_row(&theme, true)
                        .text_color(theme.text_muted)
                        .child(copy),
                ),
            );
        };

        let style = widgets::select(
            "commit-writing-style",
            "Writing style",
            &theme,
            |card: &mut Self| &mut card.style_select,
        )
        .options(
            WritingStyle::ALL
                .into_iter()
                .map(|style| widgets::SelectOption::new(style.label())),
            WritingStyle::ALL
                .into_iter()
                .position(|style| style == settings.style)
                .unwrap_or_default(),
        )
        .width(196.0)
        .on_select(|card, ix, _, cx| {
            let style = WritingStyle::ALL[ix];
            card.save_later = None;
            let text = card.instructions.read(cx).text().trim().to_owned();
            card.update(cx, |settings| {
                settings.style = style;
                settings.custom_instructions = text;
            });
        })
        .render(&self.style_select, cx);

        let mut style_row = row(
            &theme,
            true,
            "Writing style",
            settings.style.description(),
            style.into_any_element(),
        );
        if settings.style == WritingStyle::Custom {
            style_row = style_row.child(
                div()
                    .w_full()
                    .pt(px(10.0))
                    .child(widgets::field_label(&theme, "Instructions"))
                    .child(div().mt(px(6.0)).child(crate::popover::dialog_field(
                        self.instructions.clone().into_any_element(),
                    ))),
            );
        }

        let templates = switch(
            &theme,
            "commit-writing-templates",
            "Follow pull request templates",
            settings.follow_pull_request_templates,
        )
        .on_click(cx.listener(|card, _, _, cx| {
            card.update(cx, |settings| {
                settings.follow_pull_request_templates = !settings.follow_pull_request_templates
            });
        }));

        let separate = settings.writer.is_some() || self.choosing_writer;
        let writer_control = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .when(separate, |control| control.child(self.picker.clone()))
            .child(
                switch(
                    &theme,
                    "commit-writing-model",
                    "Use a separate writer model",
                    separate,
                )
                .on_click(cx.listener(|card, _, window, cx| card.toggle_writer(window, cx))),
            );
        let writer_description = if separate {
            "Writes commit messages and pull requests. A small model keeps it fast and cheap."
        } else {
            "Off: the session naming model writes them."
        };

        widgets::section(
            &theme,
            "Commit and PR writing",
            widgets::section_card(&theme)
                .mt_0()
                .child(style_row)
                .child(row(
                    &theme,
                    false,
                    "Follow pull request templates",
                    "Fill in the repository’s template for pull request descriptions when it has one.",
                    templates.into_any_element(),
                ))
                .child(row(
                    &theme,
                    false,
                    "Writer model",
                    writer_description,
                    writer_control.into_any_element(),
                )),
        )
    }
}
