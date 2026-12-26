//! ⌘S saves the prompt as a draft and clears the composer; the tray above the
//! composer ([`super::drafts_tray`]) and the Drafts tab of the command palette
//! (`/drafts`) bring a draft back into whichever composer is on screen, in any
//! project or chat (`docs/design/inbox.md`, T8). Storage is
//! [`super::draft_store`].

use halterio_proto::attachment_mentions::{
    attachment_mention_prompt, demote_unattached_mentions, image_label, renumber_mentions,
};
use halterio_proto::chat_mentions::chat_mention_links;
use halterio_proto::file_mentions::file_mention_links;

use super::draft_store::{DraftContents, DraftSummary, store};
use super::*;

impl DraftSummary {
    /// The prompt's first line with its chips as plain labels.
    pub(crate) fn title(&self) -> String {
        let text = plain_text(&self.text);
        let line = text.lines().find(|line| !line.trim().is_empty());
        match (line, self.attachment_count()) {
            (Some(line), _) => crate::transcript::single_line(line),
            (None, 1) => "1 attachment".into(),
            (None, count) => format!("{count} attachments"),
        }
    }

    /// What the list shows after the title: where it was written and what it holds.
    pub(crate) fn detail(&self) -> String {
        let place = self.project.as_deref().or(self.chat.as_deref());
        // A draft of attachments alone already says so in its title.
        let has_text = !plain_text(&self.text).trim().is_empty();
        let attachments = match self.attachment_count() {
            0 => None,
            _ if !has_text => None,
            1 => Some("1 attachment".to_string()),
            count => Some(format!("{count} attachments")),
        };
        place
            .map(str::to_string)
            .into_iter()
            .chain(attachments)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// What the palette's search looks through.
    pub(crate) fn search_text(&self) -> String {
        [
            plain_text(&self.text).as_str(),
            self.project.as_deref().unwrap_or_default(),
            self.chat.as_deref().unwrap_or_default(),
        ]
        .join("\n")
    }
}

/// `text` as the composer draws it, chips as their labels.
fn plain_text(text: &str) -> String {
    let text = attachment_mention_prompt(&super::paste_card::labels_only(text));
    let mut links: Vec<(Range<usize>, String)> = file_mention_links(&text)
        .into_iter()
        .map(|link| (link.range, link.basename))
        .chain(
            chat_mention_links(&text)
                .into_iter()
                .map(|link| (link.range, link.title)),
        )
        .collect();
    links.sort_by_key(|(range, _)| range.start);
    let mut plain = String::new();
    let mut at = 0;
    for (range, label) in links {
        plain.push_str(&text[at..range.start]);
        plain.push_str(&label);
        at = range.end;
    }
    plain.push_str(&text[at..]);
    plain
}

/// Saved drafts, newest first.
pub(crate) fn saved_drafts(cx: &App) -> Vec<DraftSummary> {
    store(cx).map_or_else(Vec::new, |store| store.read(cx).list().cloned().collect())
}

pub(crate) fn saved_draft(id: &str, cx: &App) -> Option<DraftSummary> {
    store(cx)?.read(cx).get(id).cloned()
}

/// Delete a draft, with a toast to bring it back.
pub(crate) fn delete_draft(id: &str, cx: &mut App) {
    let Some(store) = store(cx) else {
        return;
    };
    let Some(draft) = store.update(cx, |store, cx| store.delete(id, cx)) else {
        return;
    };
    crate::toast::show_undo(
        cx,
        crate::toast::ToastKind::Success,
        "Draft deleted",
        move |_, cx| {
            let draft = draft.clone();
            store.update(cx, |store, cx| store.undelete(draft, cx));
        },
    );
}

impl Composer {
    /// Why the input isn't free for a draft: something else is borrowing it.
    fn draft_blocker(&self, cx: &App) -> Option<&'static str> {
        let input = self.input.read(cx);
        if self.wizard.is_some() {
            Some("Answer the question first, then apply the draft.")
        } else if self.editing_queued.is_some() || self.queue_edit_finishing {
            Some("Finish editing the queued message first, then apply the draft.")
        } else if input.dictation.phase.active() || input.marked_range.is_some() {
            Some("Finish typing first, then apply the draft.")
        } else {
            None
        }
    }

    /// ⌘S belongs to whatever has the focus, like ⌘Z: with nothing to save here,
    /// it stays the shortcut for saving a file.
    pub(super) fn on_save_draft(&mut self, _: &SaveDraft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.save_draft(cx) {
            cx.propagate();
        }
    }

    /// Review comments stay behind: they point at this session's diff, so they
    /// mean nothing in another project.
    fn save_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(store) = store(cx) else {
            return false;
        };
        let text = self.input.read(cx).text().to_string();
        let staged = self.staged().len();
        if self.draft_blocker(cx).is_some() || !composer_has_content(&text, staged, 0) {
            return false;
        }
        let key = self.current_key.clone();
        let attachments = self.attachments.remove(&key).unwrap_or_default();
        self.attachment_drafts.remove(&key);
        // As at send: a chip with nothing behind it must not stay a link, because
        // the draft may land next to an attachment of that number.
        let attached: Vec<u32> = attachments.iter().filter_map(|att| att.mention).collect();
        let contents = DraftContents {
            text: demote_unattached_mentions(&text, &attached),
            attachments,
        };
        let (project, chat) = {
            let state = self.state.read(cx);
            let chat = state.selected_chat_row();
            (
                chat.and_then(|chat| state.space_for_chat(chat))
                    .or_else(|| state.selected_space_row())
                    .map(|space| space.display_name().to_string()),
                chat.and_then(|chat| chat.title.clone()),
            )
        };
        let summary = DraftSummary::new(&contents, project, chat);
        let id = summary.id.clone();
        store.update(cx, |store, cx| store.save(summary, contents, cx));

        self.preview = None;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.drafts.remove(&key);
        if self.failure_key.as_deref() == Some(key.as_str()) {
            self.failure = None;
            self.failure_key = None;
        }
        let composer = cx.entity().downgrade();
        crate::toast::show_undo(
            cx,
            crate::toast::ToastKind::Success,
            "Draft saved",
            move |_, cx| {
                composer
                    .update(cx, |composer, cx| composer.apply_draft(&id, cx))
                    .ok();
            },
        );
        cx.notify();
        true
    }

    /// Bring a saved draft into this composer and off the list. What's already
    /// here stays, above the draft.
    pub(crate) fn apply_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(store) = store(cx) else {
            return;
        };
        if let Some(blocker) = self.draft_blocker(cx) {
            return self.show_error(blocker, cx);
        }
        if store.read(cx).get(id).is_none() {
            return;
        }
        let taken = store.update(cx, |store, cx| store.take(id, cx));
        cx.spawn(async move |this, cx| {
            let taken = taken.await;
            this.update(cx, |composer, cx| match taken {
                Err(message) => composer.show_error(message, cx),
                // The input may have been lent out during the read.
                Ok((draft, _)) if composer.draft_blocker(cx).is_some() => {
                    let blocker = composer.draft_blocker(cx).unwrap_or_default();
                    store.update(cx, |store, cx| store.put_back(draft, cx));
                    composer.show_error(blocker, cx);
                }
                Ok((draft, contents)) => {
                    composer.merge_draft(contents, cx);
                    store.update(cx, |store, cx| store.forget(draft.summary.id, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Chip numbers belong to one draft, so the incoming ones are renumbered past
    /// everything this composer holds.
    fn merge_draft(&mut self, contents: DraftContents, cx: &mut Context<Self>) {
        let key = self.current_key.clone();
        let existing = self.input.read(cx).text().trim_end().to_string();
        let DraftContents {
            text,
            mut attachments,
        } = contents;
        let mut numbers = HashMap::new();
        for att in &mut attachments {
            let Some(old) = att.mention else {
                continue;
            };
            let new = self.next_attachment_index(&key, &existing);
            numbers.insert(old, new);
            att.mention = Some(new);
            if let Some(format) = att.image().map(|image| image.format) {
                att.name = attachments::ensure_extension(&image_label(new), format);
            }
        }
        let text = renumber_mentions(&text, |old| numbers.get(&old).copied());
        let text = if existing.is_empty() {
            text
        } else {
            format!("{existing}\n\n{text}")
        };
        if !attachments.is_empty() {
            self.attachments
                .entry(key.clone())
                .or_default()
                .extend(attachments);
        }
        self.input.update(cx, |input, cx| input.set_text(text, cx));
        self.sync_attachment_chips(cx);
        self.focus_pending = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::draft_store;
    use super::super::tests::composer_focus_window;
    use super::*;
    use halterio_proto::attachment_mentions::attachment_mention_link;

    gpui::actions!(test_drafts, [PassedOn]);

    struct Bench {
        window: gpui::AnyWindowHandle,
        composer: Entity<Composer>,
        _dir: tempfile::TempDir,
    }

    /// Room above the composer: the tray floats there, as it does over a
    /// transcript, and a composer at the window's top would draw it off screen.
    struct Below(Entity<Composer>);

    impl Render for Below {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().pt(px(300.0)).child(self.0.clone())
        }
    }

    fn bench(cx: &mut gpui::TestAppContext) -> Bench {
        let (dir, window) = composer_focus_window(cx);
        cx.update(|cx| {
            init(cx, ComposerSendBehavior::default());
            // Bound after the shell's context-free Save file, which it shares
            // a combo with, so it wins the tie (`shell::apply_keymap`).
            cx.bind_keys([
                gpui::KeyBinding::new("cmd-s", PassedOn, None),
                gpui::KeyBinding::new("cmd-s", SaveDraft, Some(MESSAGE_COMPOSER_CONTEXT)),
            ]);
            draft_store::init(dir.path(), cx);
        });
        let composer = window.root(cx).unwrap();
        // One window only: two would keep re-measuring the same composer.
        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
        let below = composer.clone();
        let window = cx.add_window(move |_, _| Below(below));
        let focus = composer.read_with(cx, |composer, cx| composer.input.read(cx).focus_handle.clone());
        cx.update_window(window.into(), |_, window, cx| window.focus(&focus, cx))
            .unwrap();
        Bench {
            window: window.into(),
            composer,
            _dir: dir,
        }
    }

    fn with<R>(
        bench: &Bench,
        cx: &mut gpui::TestAppContext,
        run: impl FnOnce(&mut Composer, &mut Context<Composer>) -> R,
    ) -> R {
        bench.composer.update(cx, run)
    }

    fn set_text(bench: &Bench, text: &str, cx: &mut gpui::TestAppContext) {
        with(bench, cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
        });
    }

    fn text(bench: &Bench, cx: &mut gpui::TestAppContext) -> String {
        with(bench, cx, |composer, cx| {
            composer.input.read(cx).text().to_string()
        })
    }

    fn press_save(bench: &Bench, cx: &mut gpui::TestAppContext) {
        cx.update_window(bench.window, |_, window, cx| window.draw(cx).clear())
            .unwrap();
        cx.simulate_keystrokes(bench.window, "cmd-s");
        cx.run_until_parked();
    }

    fn only_draft(cx: &mut gpui::TestAppContext) -> DraftSummary {
        let drafts = cx.update(|cx| saved_drafts(cx));
        assert_eq!(drafts.len(), 1);
        drafts.into_iter().next().unwrap()
    }

    fn chip_image(index: u32) -> StagedAttachment {
        let mut image = attachments::stage_png_bytes(format!("Image {index}"), vec![1, 2, 3]);
        image.mention = Some(index);
        image
    }

    #[gpui::test]
    fn the_shortcut_parks_the_prompt_and_empties_the_composer(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        let link = attachment_mention_link(1, None);
        set_text(&bench, &format!("fix {link}"), cx);
        with(&bench, cx, |composer, _| {
            composer
                .attachments
                .insert(String::new(), vec![chip_image(1)]);
        });
        press_save(&bench, cx);

        assert_eq!(text(&bench, cx), "");
        with(&bench, cx, |composer, _| {
            assert!(composer.staged().is_empty());
        });
        let draft = only_draft(cx);
        assert_eq!(draft.text, format!("fix {link}"));
        assert_eq!(draft.attachment_count(), 1);
        assert_eq!(draft.title(), "fix Image 1");
        assert_eq!(draft.detail(), "1 attachment");
    }

    #[gpui::test]
    fn with_nothing_to_save_the_shortcut_stays_save_file(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        let passed_on = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = passed_on.clone();
        cx.update(|cx| {
            cx.on_action(move |_: &PassedOn, _| seen.set(seen.get() + 1));
        });
        press_save(&bench, cx);
        assert_eq!(passed_on.get(), 1, "an empty composer passes ⌘S on");
        set_text(&bench, "  \n", cx);
        press_save(&bench, cx);
        assert_eq!(passed_on.get(), 2, "blank text is nothing to keep");

        set_text(&bench, "keep me", cx);
        press_save(&bench, cx);
        assert_eq!(passed_on.get(), 2);
        assert_eq!(only_draft(cx).text, "keep me");
    }

    /// The pull request comment box shares the composer's key context but isn't
    /// a composer, so nothing there takes the action.
    #[gpui::test]
    fn a_comment_box_leaves_the_shortcut_to_save_file(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        let passed_on = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = passed_on.clone();
        cx.update(|cx| {
            cx.on_action(move |_: &PassedOn, _| seen.set(seen.get() + 1));
        });
        let window = cx.add_window(|window, cx| {
            let mut input = ComposerInput::with_context("Comment", MESSAGE_COMPOSER_CONTEXT, cx);
            input.set_text("a review comment", cx);
            window.focus(&input.focus_handle, cx);
            input
        });
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        cx.simulate_keystrokes(window.into(), "cmd-s");
        cx.run_until_parked();

        assert_eq!(passed_on.get(), 1);
        window
            .read_with(cx, |input, _| assert_eq!(input.text(), "a review comment"))
            .unwrap();
        assert!(cx.update(|cx| saved_drafts(cx)).is_empty());
        drop(bench);
    }

    #[gpui::test]
    fn a_queue_edit_keeps_the_input(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "edited queue row", cx);
        with(&bench, cx, |composer, _| {
            composer.editing_queued = Some("row".into());
        });
        press_save(&bench, cx);
        assert_eq!(text(&bench, cx), "edited queue row");
        assert!(cx.update(|cx| saved_drafts(cx)).is_empty());
    }

    #[gpui::test]
    fn undo_brings_it_back_where_it_was(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "half a thought", cx);
        press_save(&bench, cx);
        let id = only_draft(cx).id;
        with(&bench, cx, |composer, cx| composer.apply_draft(&id, cx));
        cx.run_until_parked();
        assert_eq!(text(&bench, cx), "half a thought");
        assert!(cx.update(|cx| saved_drafts(cx)).is_empty());
    }

    #[gpui::test]
    fn applying_elsewhere_keeps_what_is_there_and_renumbers_chips(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        let parked = format!(
            "compare {} with {}",
            attachment_mention_link(1, None),
            attachment_mention_link(2, Some("notes.md"))
        );
        set_text(&bench, &parked, cx);
        with(&bench, cx, |composer, _| {
            let mut notes = StagedAttachment::restored("notes.md".into(), None, b"hi".to_vec());
            notes.mention = Some(2);
            composer
                .attachments
                .insert(String::new(), vec![chip_image(1), notes]);
        });
        press_save(&bench, cx);
        let id = only_draft(cx).id;

        // Another chat, already using number 1.
        with(&bench, cx, |composer, cx| {
            composer.state.update(cx, |state, cx| {
                state.selected_chat = Some("other".into());
                cx.notify();
            });
        });
        cx.run_until_parked();
        let held = format!("first {}", attachment_mention_link(1, None));
        set_text(&bench, &held, cx);
        with(&bench, cx, |composer, _| {
            composer
                .attachments
                .insert("other".into(), vec![chip_image(1)]);
        });
        with(&bench, cx, |composer, cx| composer.apply_draft(&id, cx));
        cx.run_until_parked();

        let expected = format!(
            "{held}\n\ncompare {} with {}",
            attachment_mention_link(2, None),
            attachment_mention_link(3, Some("notes.md"))
        );
        assert_eq!(text(&bench, cx), expected);
        with(&bench, cx, |composer, _| {
            let staged: Vec<_> = composer
                .staged()
                .iter()
                .map(|att| (att.name.as_str(), att.mention))
                .collect();
            assert_eq!(
                staged,
                [
                    ("Image 1.png", Some(1)),
                    ("Image 2.png", Some(2)),
                    ("notes.md", Some(3))
                ]
            );
        });
        assert!(cx.update(|cx| saved_drafts(cx)).is_empty());
    }

    /// A chip whose attachment is gone can't keep its number: the draft might
    /// land beside a real attachment that has it.
    #[gpui::test]
    fn a_chip_with_nothing_behind_it_becomes_its_label(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(
            &bench,
            &format!("see {}", attachment_mention_link(7, None)),
            cx,
        );
        press_save(&bench, cx);
        assert_eq!(only_draft(cx).text, "see Image 7");
    }

    #[gpui::test]
    fn a_borrowed_input_refuses_a_draft_and_keeps_it(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "for later", cx);
        press_save(&bench, cx);
        let id = only_draft(cx).id;
        with(&bench, cx, |composer, cx| {
            composer.editing_queued = Some("row".into());
            composer.apply_draft(&id, cx);
            assert!(composer.failure().is_some());
        });
        cx.run_until_parked();
        assert_eq!(text(&bench, cx), "");
        assert_eq!(only_draft(cx).id, id);
    }

    fn click(bench: &Bench, selector: &'static str, cx: &mut gpui::TestAppContext) {
        let mut visual = gpui::VisualTestContext::from_window(bench.window, cx);
        visual.update(|window, cx| window.draw(cx).clear());
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} isn't on screen"));
        visual.simulate_click(bounds.center(), gpui::Modifiers::default());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear());
    }

    fn on_screen(bench: &Bench, selector: &'static str, cx: &mut gpui::TestAppContext) -> bool {
        let mut visual = gpui::VisualTestContext::from_window(bench.window, cx);
        visual.update(|window, cx| window.draw(cx).clear());
        visual.debug_bounds(selector).is_some()
    }

    /// Row selectors are named by the draft's id, which is only known at run time.
    fn row(id: &str) -> &'static str {
        Box::leak(format!("composer-draft-{id}").into_boxed_str())
    }

    fn delete_button(id: &str) -> &'static str {
        Box::leak(format!("composer-draft-{id}-delete").into_boxed_str())
    }

    #[gpui::test]
    fn the_tab_appears_with_the_first_draft_and_opens_into_the_tray(
        cx: &mut gpui::TestAppContext,
    ) {
        let bench = bench(cx);
        assert!(!on_screen(&bench, "composer-drafts-tab", cx));
        set_text(&bench, "for later", cx);
        press_save(&bench, cx);
        click(&bench, "composer-drafts-tab", cx);
        assert!(on_screen(&bench, "composer-drafts-tray", cx));
        assert!(!on_screen(&bench, "composer-drafts-tab", cx));
        click(&bench, "composer-drafts-close", cx);
        assert!(on_screen(&bench, "composer-drafts-tab", cx));
    }

    #[gpui::test]
    fn a_row_brings_its_draft_back_and_closes_the_tray(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "for later", cx);
        press_save(&bench, cx);
        let id = only_draft(cx).id;
        click(&bench, "composer-drafts-tab", cx);
        click(&bench, row(&id), cx);
        assert_eq!(text(&bench, cx), "for later");
        assert!(cx.update(|cx| saved_drafts(cx)).is_empty());
        assert!(!on_screen(&bench, "composer-drafts-tray", cx));
    }

    #[gpui::test]
    fn the_close_button_deletes_only_its_draft(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "first", cx);
        press_save(&bench, cx);
        let first = only_draft(cx).id;
        set_text(&bench, "second", cx);
        press_save(&bench, cx);
        click(&bench, "composer-drafts-tab", cx);
        click(&bench, delete_button(&first), cx);
        assert_eq!(only_draft(cx).text, "second");
        assert_eq!(text(&bench, cx), "", "deleting applies nothing");
        assert!(on_screen(&bench, "composer-drafts-tray", cx));
    }

    #[gpui::test]
    fn deleting_the_last_draft_leaves_no_tray_behind(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "only one", cx);
        press_save(&bench, cx);
        let id = only_draft(cx).id;
        click(&bench, "composer-drafts-tab", cx);
        click(&bench, delete_button(&id), cx);
        assert!(!on_screen(&bench, "composer-drafts-tray", cx));
        assert!(!on_screen(&bench, "composer-drafts-tab", cx));
    }

    #[gpui::test]
    fn escape_closes_the_tray(cx: &mut gpui::TestAppContext) {
        let bench = bench(cx);
        set_text(&bench, "for later", cx);
        press_save(&bench, cx);
        click(&bench, "composer-drafts-tab", cx);
        cx.simulate_keystrokes(bench.window, "escape");
        cx.run_until_parked();
        assert!(!on_screen(&bench, "composer-drafts-tray", cx));
        assert_eq!(only_draft(cx).text, "for later");
    }

    #[gpui::test]
    fn a_draft_saved_elsewhere_shows_up_without_touching_this_composer(
        cx: &mut gpui::TestAppContext,
    ) {
        let bench = bench(cx);
        assert!(!on_screen(&bench, "composer-drafts-tab", cx));
        let contents = DraftContents {
            text: "from another composer".into(),
            attachments: vec![],
        };
        cx.update(|cx| {
            let store = store(cx).unwrap();
            let summary = DraftSummary::new(&contents, None, None);
            store.update(cx, |store, cx| store.save(summary, contents, cx));
        });
        cx.run_until_parked();
        assert!(on_screen(&bench, "composer-drafts-tab", cx));
    }

    #[test]
    fn titles_read_like_the_composer() {
        let contents = DraftContents {
            text: format!(
                "\n  ask {} about [foo.rs](halterio-file:src/foo.rs)\nthen more",
                halterio_proto::chat_mentions::chat_mention_link("chat-1", "the plan").unwrap(),
            ),
            attachments: vec![],
        };
        let summary = DraftSummary::new(&contents, None, Some("A chat".into()));
        assert_eq!(summary.title(), "ask the plan about foo.rs");
        assert_eq!(summary.detail(), "A chat");
    }

    #[test]
    fn an_attachment_only_draft_says_so() {
        let contents = DraftContents {
            text: String::new(),
            attachments: vec![chip_image(1), chip_image(2)],
        };
        let summary = DraftSummary::new(&contents, Some("halterio".into()), None);
        assert_eq!(summary.title(), "2 attachments");
        assert_eq!(summary.detail(), "halterio");
    }
}
