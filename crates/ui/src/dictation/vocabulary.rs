//! IM42: Settings → Voice, the "Words" card: filler removal and the
//! dictation vocabulary, everywhere or for one project. The rules themselves
//! are in [`super::cleanup`].

use super::cleanup::{DictationCleanup, FILLERS, VocabularyTerm};
use crate::{
    composer::{ComposerInput, ComposerInputEvent},
    popover,
    settings::{self, widgets},
    theme::Theme,
};
use gpui::{Context, Entity, Subscription, Window, div, prelude::*, px};

/// A project the vocabulary can be scoped to: its key
/// ([`halterio_proto::view::project_key`]) and its name.
pub(crate) type Project = (String, String);

/// One entry per project (clones and worktrees of a repository are one),
/// named like the sidebar names it, in the sidebar's order.
pub(crate) fn projects(state: &crate::state::AppState) -> Vec<Project> {
    let mut out: Vec<Project> = Vec::new();
    for space in state.spaces_sorted() {
        let key = halterio_proto::view::project_key(space);
        if !out.iter().any(|(k, _)| *k == key) {
            let name = state.representative_space(space).display_name().to_owned();
            out.push((key, name));
        }
    }
    out.sort_by_key(|(key, name)| (name.to_lowercase(), key.clone()));
    out
}

/// Moves a project's list from its space id to its repository key once the
/// engine has stamped one ([`DictationCleanup::adopt_moved`]). Runs when
/// dictation starts and while Settings → Voice is open; saves only when a
/// list moved.
pub(crate) fn adopt_moved_lists(state: &Entity<crate::state::AppState>, cx: &mut gpui::App) {
    let stored = settings::current(cx).dictation_cleanup.project_vocabulary;
    if stored.is_empty() {
        return;
    }
    let moved: Vec<(String, String)> = state
        .read(cx)
        .spaces
        .iter()
        .filter(|space| stored.contains_key(&space.id))
        .map(|space| (space.id.clone(), halterio_proto::view::project_key(space)))
        .filter(|(old, new)| old != new)
        .collect();
    if !moved.is_empty() {
        settings::update(settings::SavePolicy::Immediate, cx, |s| {
            s.dictation_cleanup.adopt_moved(&moved);
        });
    }
}

pub(crate) struct VocabularyEditor {
    term: Entity<ComposerInput>,
    heard_as: Entity<ComposerInput>,
    /// `None` edits the list for every project.
    scope: Option<String>,
    scope_select: widgets::SelectState,
    projects: Vec<Project>,
    _subscriptions: Vec<Subscription>,
}

impl VocabularyEditor {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let term = cx.new(|cx| ComposerInput::new("Term, like Halterio", cx).with_single_line());
        let heard_as =
            cx.new(|cx| ComposerInput::new("Heard as, like halter io", cx).with_single_line());
        let on_input = |editor: &mut Self,
                        _,
                        event: &ComposerInputEvent,
                        cx: &mut Context<Self>| {
            match event {
                ComposerInputEvent::Submitted => editor.add(cx),
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            }
        };
        let _subscriptions = vec![
            cx.subscribe(&term, on_input),
            cx.subscribe(&heard_as, on_input),
        ];
        Self {
            term,
            heard_as,
            scope: None,
            scope_select: widgets::SelectState::default(),
            projects: Vec::new(),
            _subscriptions,
        }
    }

    /// The projects to offer, from the shell while the page is visible.
    pub(crate) fn set_projects(&mut self, projects: Vec<Project>, cx: &mut Context<Self>) {
        if self.projects != projects {
            self.projects = projects;
            cx.notify();
        }
    }

    #[cfg(feature = "voice-settings-fixture")]
    pub(crate) fn fixture_scope(&mut self, key: &str) {
        self.scope = Some(key.to_owned());
    }

    fn terms(cleanup: &DictationCleanup, scope: Option<&str>) -> Vec<VocabularyTerm> {
        match scope {
            None => cleanup.vocabulary.clone(),
            Some(key) => cleanup
                .project_vocabulary
                .get(key)
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn edit(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Vec<VocabularyTerm>)) {
        let scope = self.scope.clone();
        settings::update(settings::SavePolicy::Immediate, cx, |s| {
            let cleanup = &mut s.dictation_cleanup;
            match scope {
                None => change(&mut cleanup.vocabulary),
                Some(key) => {
                    let list = cleanup.project_vocabulary.entry(key.clone()).or_default();
                    change(list);
                    if list.is_empty() {
                        cleanup.project_vocabulary.remove(&key);
                    }
                }
            }
        });
        cx.notify();
    }

    /// Adds the typed term, or replaces the entry with the same term.
    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(entry) =
            VocabularyTerm::parse(self.term.read(cx).text(), self.heard_as.read(cx).text())
        else {
            return;
        };
        self.edit(cx, |list| {
            match list
                .iter_mut()
                .find(|t| t.term.eq_ignore_ascii_case(&entry.term))
            {
                Some(existing) => *existing = entry,
                None => list.push(entry),
            }
        });
        self.term.update(cx, |input, cx| input.set_text("", cx));
        self.heard_as.update(cx, |input, cx| input.set_text("", cx));
    }

    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.edit(cx, |list| {
            if ix < list.len() {
                list.remove(ix);
            }
        });
    }

    fn set_remove_fillers(on: bool, cx: &mut gpui::App) {
        settings::update(settings::SavePolicy::Immediate, cx, |s| {
            s.dictation_cleanup.remove_fillers = on
        });
    }
}

impl Render for VocabularyEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let cleanup = settings::current(cx).dictation_cleanup;
        // Lists of projects that are gone (removed, or on a computer that
        // isn't connected) stay offered, so they can be seen and removed.
        let orphans: Vec<String> = cleanup
            .project_vocabulary
            .keys()
            .filter(|key| !self.projects.iter().any(|(k, _)| k == *key))
            .cloned()
            .collect();
        // A list that was emptied or moved: editing falls back to the list
        // for every project.
        if self.scope.as_ref().is_some_and(|key| {
            !self.projects.iter().any(|(k, _)| k == key) && !orphans.contains(key)
        }) {
            self.scope = None;
        }
        let fillers_on = cleanup.remove_fillers;
        let fillers = widgets::toggle_switch(&theme, fillers_on, "voice-fillers")
            .id("voice-fillers")
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label("Remove filler words")
            .aria_toggled(if fillers_on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
            .on_click(move |_, _, cx| Self::set_remove_fillers(!fillers_on, cx))
            .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    Self::set_remove_fillers(!fillers_on, cx);
                }
            })
            .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
                Self::set_remove_fillers(!fillers_on, cx)
            });
        let fillers_row = widgets::card_row(&theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(&theme, "Remove filler words"))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            format!("Drops {} from English dictation", filler_list())
                                .into_any_element(),
                        ],
                    )),
            )
            .child(fillers);

        let keys: Vec<Option<String>> = std::iter::once(None)
            .chain(self.projects.iter().map(|(key, _)| Some(key.clone())))
            .chain(orphans.iter().cloned().map(Some))
            .collect();
        let selected = keys.iter().position(|k| *k == self.scope).unwrap_or(0);
        let options = std::iter::once(widgets::SelectOption::new("Every project"))
            .chain(self.projects.iter().map(|(key, name)| {
                let count = cleanup.project_vocabulary.get(key).map_or(0, Vec::len);
                let option = widgets::SelectOption::new(name.clone());
                if count > 0 {
                    option.detail(terms_count(count))
                } else {
                    option
                }
            }))
            .chain(orphans.iter().map(|key| {
                let count = cleanup.project_vocabulary.get(key).map_or(0, Vec::len);
                widgets::SelectOption::new("Removed project").detail(terms_count(count))
            }))
            .collect::<Vec<_>>();
        let scope_control = widgets::select(
            "voice-vocabulary-scope",
            "Vocabulary for",
            &theme,
            |editor: &mut Self| &mut editor.scope_select,
        )
        .options(options, selected)
        .width(200.0)
        .on_select(move |editor, ix, _, cx| {
            editor.scope = keys.get(ix).cloned().flatten();
            cx.notify();
        })
        .render(&self.scope_select, cx);
        let vocabulary_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(&theme, "Vocabulary"))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            "Names dictation should spell your way".into_any_element(),
                            "Stays on this computer".into_any_element(),
                        ],
                    )),
            )
            .child(scope_control);

        let terms = Self::terms(&cleanup, self.scope.as_deref());
        let term_rows = terms.iter().enumerate().map(|(ix, entry)| {
            let heard = if entry.heard_as.is_empty() {
                "Fixes its spelling and capitals".to_owned()
            } else {
                format!("Heard as {}", entry.heard_as.join(", "))
            };
            widgets::card_row(&theme, false)
                .min_h(px(48.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(entry.term.clone()),
                        )
                        .child(widgets::meta_line(&theme, vec![heard.into_any_element()])),
                )
                .child(
                    widgets::text_action(&theme, widgets::ActionTone::QuietDanger, "Remove")
                        .id(("voice-vocabulary-remove", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Remove {}", entry.term))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(move |editor, _, _, cx| editor.remove(ix, cx)))
                        .on_key_down(cx.listener(
                            move |editor, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    cx.stop_propagation();
                                    editor.remove(ix, cx);
                                }
                            },
                        )),
                )
        });
        let can_add = VocabularyTerm::parse(self.term.read(cx).text(), "").is_some();
        let add_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.0))
                    .child(popover::dialog_field(self.term.clone().into_any_element())),
            )
            .child(div().flex_1().min_w(px(180.0)).child(popover::dialog_field(
                self.heard_as.clone().into_any_element(),
            )))
            .child(
                widgets::text_action(
                    &theme,
                    if can_add {
                        widgets::ActionTone::Solid
                    } else {
                        widgets::ActionTone::Filled
                    },
                    "Add",
                )
                .id("voice-vocabulary-add")
                .tab_index(0)
                .role(gpui::Role::Button)
                .when(!can_add, |el| el.opacity(0.5))
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|editor, _, _, cx| editor.add(cx)))
                .on_key_down(cx.listener(
                    |editor, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            editor.add(cx);
                        }
                    },
                )),
            );
        widgets::section_card(&theme)
            .child(fillers_row)
            .child(vocabulary_row)
            .children(term_rows)
            .child(add_row)
    }
}

/// "um, uh, er, erm and hmm".
fn filler_list() -> String {
    match FILLERS.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => FILLERS.join(""),
    }
}

fn terms_count(count: usize) -> String {
    if count == 1 {
        "1 term".to_owned()
    } else {
        format!("{count} terms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(cx: &mut gpui::TestAppContext) -> (tempfile::TempDir, Entity<VocabularyEditor>) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            settings::init(settings::UiSettings::default(), dir.path(), cx);
        });
        let editor = cx.new(VocabularyEditor::new);
        (dir, editor)
    }

    #[gpui::test]
    fn adding_and_removing_terms_saves_the_chosen_list(cx: &mut gpui::TestAppContext) {
        let (dir, editor) = editor(cx);
        editor.update(cx, |editor, cx| {
            editor.set_projects(vec![("repo:commit:abc".into(), "halterio".into())], cx);
            editor.term.update(cx, |i, cx| i.set_text("Halterio", cx));
            editor
                .heard_as
                .update(cx, |i, cx| i.set_text("halter io, alterio", cx));
            editor.add(cx);
            assert_eq!(editor.term.read(cx).text(), "");
            editor.scope = Some("repo:commit:abc".into());
            editor.term.update(cx, |i, cx| i.set_text("Zui", cx));
            editor.add(cx);
            // The same term again replaces it.
            editor.term.update(cx, |i, cx| i.set_text("zui", cx));
            editor.heard_as.update(cx, |i, cx| i.set_text("zoo e", cx));
            editor.add(cx);
        });
        let cleanup = cx.update(|cx| settings::current(cx).dictation_cleanup);
        assert_eq!(
            cleanup.vocabulary,
            vec![VocabularyTerm {
                term: "Halterio".into(),
                heard_as: vec!["halter io".into(), "alterio".into()],
            }]
        );
        assert_eq!(
            cleanup.project_vocabulary["repo:commit:abc"],
            vec![VocabularyTerm {
                term: "zui".into(),
                heard_as: vec!["zoo e".into()],
            }]
        );
        // Saved to the settings file.
        let saved = settings::UiSettings::load(dir.path());
        assert_eq!(saved.dictation_cleanup, cleanup);

        editor.update(cx, |editor, cx| {
            editor.remove(0, cx);
            editor.scope = None;
            editor.remove(0, cx);
        });
        let cleanup = cx.update(|cx| settings::current(cx).dictation_cleanup);
        assert_eq!(cleanup, DictationCleanup::default());
    }

    #[gpui::test]
    fn a_blank_term_adds_nothing(cx: &mut gpui::TestAppContext) {
        let (_dir, editor) = editor(cx);
        editor.update(cx, |editor, cx| {
            editor
                .heard_as
                .update(cx, |i, cx| i.set_text("halter io", cx));
            editor.add(cx);
            assert_eq!(editor.heard_as.read(cx).text(), "halter io");
        });
        let cleanup = cx.update(|cx| settings::current(cx).dictation_cleanup);
        assert!(cleanup.vocabulary.is_empty());
    }

    #[test]
    fn filler_copy_lists_every_filler() {
        assert_eq!(filler_list(), "um, uh, er, erm and hmm");
    }
}
