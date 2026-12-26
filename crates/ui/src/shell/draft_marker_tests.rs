//! The sidebar's draft marker (DAN-105), driven through real clicks and
//! typing on a full Shell: rows a–d in one list, `a` open.
use super::panel_interaction_tests::{change, settled, setup};
use super::sidebar_selection_tests::{click, fake_engine, runtime, seed};
use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};

/// Draw the frame the app would draw next. No `window.refresh()`: a cached
/// sidebar pane is only rebuilt when something notified it.
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear());
}

fn marker(cx: &mut VisualTestContext, id: &str) -> bool {
    let selector: &'static str = Box::leak(format!("chat-{id}-unsent-draft").into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

/// Whether `id`'s row wears the marker, on a full redraw: a sidebar pane
/// reused from its cache reports no bounds, which would read as "unmarked".
fn marked(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    marker(cx, id)
}

fn open(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) {
    click(shell, cx, id, Modifiers::default());
}

fn type_text(shell: &Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| window.focus(&shell.read(cx).composer.focus_handle(cx), cx));
    draw(cx);
    cx.simulate_input(text);
}

fn set_text(shell: &Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
    let input = shell.read_with(cx, |shell, cx| shell.composer.read(cx).input.clone());
    cx.update(|_, cx| input.update(cx, |input, cx| input.set_text(text, cx)));
}

fn composer_text(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, cx| {
        shell.composer.read(cx).input.read(cx).text().to_string()
    })
}

fn label(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) -> String {
    let id = id.to_string();
    shell.read_with(cx, |shell, cx| {
        let unsent = shell.has_unsent_draft(&id, cx);
        sidebar_a11y::sidebar_row_label(&id, "", None, None, None, unsent)
    })
}

#[gpui::test]
fn a_session_left_mid_writing_is_marked_until_sent(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, _requests, _replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    open(&shell, cx, "a");
    type_text(&shell, cx, "half a thought");
    // The open session never wears the marker, however much is typed.
    assert!(!marked(cx, "a"));

    open(&shell, cx, "b");
    assert!(marked(cx, "a"), "a was left with unsent text");
    assert!(!marked(cx, "b"));
    assert!(!marked(cx, "c"));
    assert_eq!(label(&shell, cx, "a"), "a, has unsent draft");
    assert_eq!(label(&shell, cx, "b"), "b");

    // Back in a, the draft is there to finish; the marker steps aside.
    open(&shell, cx, "a");
    assert_eq!(composer_text(&shell, cx), "half a thought");
    assert!(!marked(cx, "a"));

    // Sent: nothing is left, so leaving a does not mark it again.
    cx.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell
                .composer
                .update(cx, |composer, cx| composer.submit_for_test(cx))
        })
    });
    assert_eq!(composer_text(&shell, cx), "");
    open(&shell, cx, "b");
    assert!(!marked(cx, "a"), "a's draft was sent");
}

#[gpui::test]
fn clearing_the_composer_and_leaving_removes_the_marker(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open(&shell, cx, "a");
    type_text(&shell, cx, "draft");
    open(&shell, cx, "b");
    assert!(marked(cx, "a"));

    open(&shell, cx, "a");
    set_text(&shell, cx, "");
    open(&shell, cx, "b");
    assert!(!marked(cx, "a"), "a was cleared before it was left");
    assert_eq!(label(&shell, cx, "a"), "a");
}

#[gpui::test]
fn whitespace_is_not_a_draft_but_a_staged_file_is(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open(&shell, cx, "a");
    type_text(&shell, cx, "   ");
    set_text(&shell, cx, "  \n\t ");
    open(&shell, cx, "b");
    assert!(!marked(cx, "a"), "whitespace alone is not unsent work");

    // An image with no text is still unsent work.
    change(&shell, cx, |shell, _, cx| {
        shell.composer.update(cx, |composer, _| {
            composer.attachments.insert(
                "b".into(),
                vec![crate::attachments::stage_png_bytes(
                    "shot.png".into(),
                    Vec::new(),
                )],
            );
        });
    });
    open(&shell, cx, "c");
    assert!(marked(cx, "b"), "b was left with a staged image");
    assert!(!marked(cx, "a"));
    assert!(!marked(cx, "c"));
}

#[gpui::test]
fn the_new_session_canvas_draft_marks_no_row(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open(&shell, cx, "a");
    type_text(&shell, cx, "for a");
    change(&shell, cx, |shell, _, cx| shell.open_new_session(None, cx));
    settled(&shell, cx);
    // On the canvas no session is open, so a's draft shows.
    assert!(marked(cx, "a"));
    type_text(&shell, cx, "for a new session");
    assert_eq!(composer_text(&shell, cx), "for a new session");
    open(&shell, cx, "b");
    assert!(marked(cx, "a"));
    for id in ["b", "c", "d"] {
        assert!(!marked(cx, id), "the canvas draft lit up {id}");
    }
    // The canvas kept its own draft.
    change(&shell, cx, |shell, _, cx| shell.open_new_session(None, cx));
    settled(&shell, cx);
    assert_eq!(composer_text(&shell, cx), "for a new session");
}

#[gpui::test]
fn files_staged_after_leaving_mark_the_row_without_a_state_change(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open(&shell, cx, "a");
    open(&shell, cx, "b");
    assert!(!marked(cx, "a"));
    let before = crate::render_counts::get("sidebar");
    let notified = crate::render_counts::get("shell-notify");
    // A file read that finishes after you've left lands in a's stash, with
    // no AppState notification behind it.
    cx.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.composer.update(cx, |composer, cx| {
                composer.adopt_staged_for_test(
                    "a".into(),
                    vec![crate::attachments::stage_png_bytes(
                        "late.png".into(),
                        Vec::new(),
                    )],
                    cx,
                )
            })
        })
    });
    draw(cx);
    // The composer's event rebuilt the cached sidebar on the next frame.
    assert!(crate::render_counts::get("sidebar") > before);
    // Only the sidebar: the shell (and the transcript under it) was not
    // notified.
    assert_eq!(crate::render_counts::get("shell-notify"), notified);
    assert!(marked(cx, "a"));
}

#[gpui::test]
fn typing_does_not_notify_the_sidebar(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open(&shell, cx, "a");
    let events = std::rc::Rc::new(std::cell::Cell::new(0));
    let composer = shell.read_with(cx, |shell, _| shell.composer.clone());
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
            if matches!(event, ComposerEvent::UnsentDraftsChanged) {
                events.set(events.get() + 1);
            }
        })
    });
    type_text(&shell, cx, "x");
    draw(cx);
    let notified = crate::render_counts::get("shell-notify");
    for word in ["one ", "two ", "three"] {
        cx.simulate_input(word);
        draw(cx);
    }
    assert_eq!(composer_text(&shell, cx), "xone two three");
    // Typing in the open session never changes which rows are marked, so it
    // sends the sidebar nothing.
    assert_eq!(events.get(), 0);
    assert_eq!(crate::render_counts::get("shell-notify"), notified);
    // Leaving with that text is the one change.
    open(&shell, cx, "b");
    assert_eq!(events.get(), 1);
    assert!(marked(cx, "a"));
}

/// One regular row, one settled (compact) row and one command palette row,
/// drawn by the same renderer the sidebar and palette use.
struct Rows(Entity<Shell>);

impl Render for Rows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |shell, cx| {
            let theme = Theme::default();
            let mut row = |id: &str, archived: bool, search: Option<&str>| {
                shell.render_chat_row(
                    id.into(),
                    format!("Title {id}").into(),
                    "now".into(),
                    "Project".into(),
                    None,
                    None,
                    None,
                    halterio_proto::ChatIndicator::Completed,
                    false,
                    archived,
                    false,
                    None,
                    None,
                    true,
                    search,
                    &theme,
                    cx,
                )
            };
            div()
                .w(px(260.0))
                .flex()
                .flex_col()
                .child(row("b", false, None))
                .child(row("c", true, None))
                .child(row("d", false, Some("")))
        })
    }
}

#[gpui::test]
fn settled_and_palette_rows_wear_the_marker_too(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    change(&shell, cx, |shell, _, cx| {
        shell.fixture_unsent_drafts(
            ["b", "c", "d"]
                .map(|id| (id.to_string(), "Half a thought".to_string()))
                .to_vec(),
            cx,
        );
    });
    let (_rows, rows) = cx.add_window_view(|_, _| Rows(shell.clone()));
    rows.update(|window, cx| window.draw(cx).clear());
    assert!(rows.debug_bounds("chat-b-unsent-draft").is_some());
    assert!(
        rows.debug_bounds("chat-c-unsent-draft").is_some(),
        "settled"
    );
    assert!(
        rows.debug_bounds("palette-chat-d-unsent-draft").is_some(),
        "palette"
    );
}
