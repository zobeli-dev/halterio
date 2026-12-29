//! A bug's Overview (docs/design/hive.md §6): the surface beside its
//! session with who it is, what needs the person, its crew and its files.
//!
//! The crew is read from the sessions this app already knows. The files are
//! on the bug's host, in its home, so they come over `HiveFiles`, read again
//! when the pane is shown and the last read is a few seconds old.

use super::*;
use halterio_proto::hive::{HomeFileContent, HomeFiles};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How old a listing may get while the pane is on screen.
const FILES_FRESH_FOR: Duration = Duration::from_secs(4);
/// The lines of a file its card shows.
const CARD_LINES: usize = 3;

/// One bug's files, as last read from its host.
#[derive(Default)]
struct BugFiles {
    listing: Option<HomeFiles>,
    error: Option<SharedString>,
    /// Its host runs a Halterio older than the Hive (a Cloud computer on
    /// the last release): no use asking again every few seconds.
    outdated: bool,
    read_at: Option<Instant>,
    loading: bool,
    /// The file open in the pane, and its text once read.
    open: Option<(String, Option<String>)>,
    /// Bumped when a file is saved here: a read sent before the save is
    /// older than what the view shows, and is dropped (`file_edit`).
    saved: u64,
}

#[derive(Default)]
pub(in crate::shell) struct HiveOverview {
    files: HashMap<String, BugFiles>,
    /// Bugs whose Overview has been shown once: opening one again doesn't
    /// bring back a pane the person closed.
    shown: HashSet<String>,
    /// The open file's Markdown (`file_view`).
    pub(super) markdown: super::file_view::FileMarkdown,
    /// Bugs whose Done block shows all its rows (H9, `done`).
    pub(super) done_open: HashSet<String>,
    /// RULES.md and CREW.md being edited by hand, by bug and file (`file_edit`).
    pub(super) edits: super::file_edit::FileEdits,
    /// Bugs' timers read from their computers (H8, `schedule`).
    pub(super) timers: HashMap<String, super::schedule::BugTimers>,
    /// What the notes' tidy-up changed, shown in the file view (H14, `tidy`).
    pub(super) tidy: super::tidy::TidyDiffs,
}

/// What a card says under a file's name: its first lines that aren't a
/// heading or blank.
pub(super) fn card_lines(preview: &str) -> Vec<String> {
    preview
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .take(CARD_LINES)
        .map(|line| line.trim_start_matches(['-', '*', ' ']).to_owned())
        .collect()
}

/// What kind of file in a bug's home a card shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HomeFileKind {
    /// One of the bug's own files (`RULES.md`, `NOTES.md`, …).
    Own,
    /// A crew result, `reports/<name>.md`.
    Report,
    /// A playbook (H17), `playbooks/<name>/SKILL.md`.
    Playbook,
}

/// What a card says beside a file's name: "report" on a report, "playbook"
/// on a playbook, and when it was last written ("report · 30m", "4h").
pub(super) fn card_note(kind: HomeFileKind, modified_ms: i64, now: DateTime<Utc>) -> SharedString {
    let age = DateTime::<Utc>::from_timestamp_millis(modified_ms)
        .filter(|_| modified_ms > 0)
        .map(|written| halterio_proto::view::format_time_ago(written, now));
    let word = match kind {
        HomeFileKind::Own => None,
        HomeFileKind::Report => Some("report"),
        HomeFileKind::Playbook => Some("playbook"),
    };
    match (word, age) {
        (Some(word), Some(age)) => format!("{word} · {age}").into(),
        (Some(word), None) => word.into(),
        (None, Some(age)) => age.into(),
        (None, None) => SharedString::default(),
    }
}

/// A file's name as a person reads it: `reports/fix-it-0f3a91c2.md` is
/// "fix-it-0f3a91c2", `playbooks/release/SKILL.md` is "release".
pub(super) fn file_label(name: &str) -> (SharedString, HomeFileKind) {
    if let Some(report) = name.strip_prefix("reports/") {
        return (report.trim_end_matches(".md").to_owned().into(), HomeFileKind::Report);
    }
    if let Some(playbook) = name
        .strip_prefix("playbooks/")
        .and_then(|rest| rest.strip_suffix("/SKILL.md"))
        .filter(|playbook| halterio_proto::hive::valid_playbook_name(playbook))
    {
        return (playbook.to_owned().into(), HomeFileKind::Playbook);
    }
    (name.to_owned().into(), HomeFileKind::Own)
}

impl Shell {
    /// The open session's bug, when it is one.
    fn overview_bug(&self, cx: &App) -> Option<(String, Face, String)> {
        let state = self.state.read(cx);
        let chat = state
            .chats
            .iter()
            .find(|chat| chat.id == self.active_chat)?;
        let bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, &chat.id)?;
        Some((chat.id.clone(), Face::of(bug), bug_name(chat)))
    }

    /// Show the Overview beside the open session, when it is a bug.
    pub(in crate::shell) fn open_hive_overview(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, _, _)) = self.overview_bug(cx) else {
            return;
        };
        self.hive.overview.shown.insert(chat_id.clone());
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&RightSurface::Hive) {
            tabs.insert(0, RightSurface::Hive);
        }
        self.set_right_active(RightSurface::Hive, cx);
        self.set_surfaces_open(true, cx);
        self.refresh_hive_files(&chat_id, true, cx);
    }

    /// The first time a bug is opened in this window, its Overview comes
    /// with it. After that the pane is the person's to keep or close.
    fn show_hive_overview_once(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, _, _)) = self.overview_bug(cx) else {
            return;
        };
        if !self.hive.overview.shown.contains(&chat_id) {
            self.open_hive_overview(cx);
        }
    }

    /// The Overview of the session `open_chat` was just called with. The
    /// shell learns which session is open in an observer, after this call
    /// returns, so the pane opens once that has run. With `once`, only the
    /// first time for that bug.
    pub(in crate::shell) fn open_hive_overview_after_switch(
        &mut self,
        once: bool,
        cx: &mut Context<Self>,
    ) {
        let shell = cx.entity().downgrade();
        cx.defer(move |cx| {
            shell
                .update(cx, |shell, cx| {
                    if once {
                        shell.show_hive_overview_once(cx);
                    } else {
                        shell.open_hive_overview(cx);
                    }
                })
                .ok();
        });
    }

    /// Read `chat_id`'s files from its host again: now with `force`, else
    /// when the last read is stale.
    fn refresh_hive_files(&mut self, chat_id: &str, force: bool, cx: &mut Context<Self>) {
        let files = self
            .hive
            .overview
            .files
            .entry(chat_id.to_owned())
            .or_default();
        let fresh = files
            .read_at
            .is_some_and(|at| at.elapsed() < FILES_FRESH_FOR);
        if files.loading || ((fresh || files.outdated) && !force) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        files.loading = true;
        files.read_at = Some(Instant::now());
        let saved = files.saved;
        let open = files.open.as_ref().map(|(name, _)| name.clone());
        let params = self.hive_files_params(chat_id, None, cx);
        let open_params = open
            .as_ref()
            .map(|name| self.hive_files_params(chat_id, Some(name), cx));
        // H20: a host with a registry of its own doesn't publish its bug's
        // outcome here.
        let outcome_params = self.outcome_get_params(chat_id, cx);
        let chat_id = chat_id.to_owned();
        cx.spawn(async move |this, cx| {
            let outcome = match outcome_params {
                Some(params) => engine
                    .client()
                    .call_as::<outcome::Reply>(methods::HIVE_OUTCOME, params)
                    .await
                    .ok(),
                None => None,
            };
            let listing = engine
                .client()
                .call_as::<HomeFiles>(methods::HIVE_FILES, params)
                .await;
            let content = match open_params {
                Some(params) => engine
                    .client()
                    .call_as::<HomeFileContent>(methods::HIVE_FILES, params)
                    .await
                    .ok(),
                None => None,
            };
            this.update(cx, |shell, cx| {
                // A failed read keeps what was known.
                if let Some(reply) = outcome {
                    shell.keep_outcome(&chat_id, reply.outcome, cx);
                }
                let files = shell.hive.overview.files.entry(chat_id).or_default();
                if files.saved != saved {
                    return;
                }
                files.loading = false;
                match listing {
                    Ok(listing) => {
                        files.listing = Some(listing);
                        files.error = None;
                        files.outdated = false;
                    }
                    // A failed read keeps what was known.
                    Err(error) => {
                        files.outdated = crate::user_error::classify_rpc(&error)
                            == crate::user_error::Cause::Outdated;
                        files.error =
                            Some(crate::user_error::rpc("read the hive’s mind", &error).into());
                    }
                }
                if let (Some((name, text)), Some(content)) = (files.open.as_mut(), content)
                    && *name == content.name
                {
                    *text = Some(content.content);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `chat_id`'s files as last read from its host.
    pub(super) fn hive_listing(&self, chat_id: &str) -> Option<&HomeFiles> {
        self.hive.overview.files.get(chat_id)?.listing.as_ref()
    }

    /// `HiveFiles` for `chat_id`, sent to its host when that isn't this
    /// computer.
    pub(super) fn hive_files_params(&self, chat_id: &str, file: Option<&str>, cx: &App) -> serde_json::Value {
        let state = self.state.read(cx);
        let mut params = serde_json::json!({ "chatId": chat_id });
        if let Some(file) = file {
            params["file"] = file.into();
        }
        if let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id)
            && Some(chat.device_id.as_str()) != state.local_device_id.as_deref()
            && !chat.device_id.is_empty()
        {
            params["targetDeviceId"] = chat.device_id.clone().into();
        }
        params
    }

    pub(super) fn open_hive_file(
        &mut self,
        chat_id: String,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let files = self.hive.overview.files.entry(chat_id.clone()).or_default();
        files.open = name.map(|name| (name, None));
        self.refresh_hive_files(&chat_id, true, cx);
        cx.notify();
    }

    /// `name`'s text as just saved or read by its editor (`file_edit`): shown
    /// at once while it is open, then the listing is read again.
    pub(super) fn show_hive_file_text(
        &mut self,
        chat_id: &str,
        name: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = self.hive.overview.files.get_mut(chat_id) {
            // A read on its way began before this text: it is dropped.
            files.saved += 1;
            files.loading = false;
            if let Some((open, shown)) = files.open.as_mut()
                && open == name
            {
                *shown = Some(text);
            }
        }
        self.refresh_hive_files(chat_id, true, cx);
    }

    pub(in crate::shell) fn render_hive_overview(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((chat_id, face, name)) = self.overview_bug(cx) else {
            return self.render_surface_picker(cx);
        };
        self.refresh_hive_files(&chat_id, false, cx);
        // H10: forget answers sent for lines the lead has since dealt with.
        self.prune_answered(&chat_id, cx);
        let theme = Theme::of(cx).clone();
        let now = Utc::now();
        // H13: the crew of its other conversations is its crew too.
        let crew = threads::crew_union(self.state.read(cx), &chat_id, now);
        // What it is for (H6), under its name.
        let purpose =
            halterio_proto::hive::bug(&self.state.read(cx).sidebar_preferences.hive, &chat_id)
                .and_then(|bug| bug.purpose.clone());
        let files = self.hive.overview.files.get(&chat_id);
        let listing = files.and_then(|files| files.listing.clone());
        let error = files.and_then(|files| files.error.clone());
        let outdated = files.is_some_and(|files| files.outdated);
        let open = files.and_then(|files| files.open.clone());

        if let Some((file, text)) = open {
            return self.render_hive_file(chat_id, file, text, &theme, window, cx);
        }

        let heading = |label: &'static str, count: usize| {
            div()
                .mt(px(20.0))
                .mb(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(crate::typography::ui_rems(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label)
                .when(count > 0, |el| {
                    el.child(
                        div()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(count.to_string())),
                    )
                })
        };
        let quiet = |text: SharedString| {
            div()
                .py(px(6.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_faint)
                .child(text)
        };

        // What the bug's digest says, then the crew that waits or failed.
        let needs = needs_list::bug_needs(self.state.read(cx), &chat_id, &crew, now);
        // H20: and first, what its outcome asks.
        let outcome = self
            .bug_outcome(&chat_id, cx)
            .filter(|outcome| outcome.ask(outcome::today()).is_some());
        let mut column = div()
            .id("hive-overview")
            .debug_selector(|| "hive-overview".into())
            .size_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(20.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .child(face.plate(56.0, 5.0, None))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(16.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(SharedString::from(name.clone())),
                            )
                            .when_some(purpose, |el, purpose| {
                                el.child(
                                    div()
                                        .id("hive-overview-purpose")
                                        .debug_selector(|| "hive-overview-purpose".into())
                                        .text_size(crate::typography::ui_rems(13.0))
                                        .text_color(theme.text)
                                        .child(SharedString::from(purpose)),
                                )
                            })
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(format!(
                                        "{} · leads {} in its crew",
                                        face.species.label(),
                                        crew.len()
                                    ))),
                            )
                            .children(host_line::render(self.state.read(cx), &chat_id, &crew, &theme)),
                    ),
            )
            .children(self.render_overview_paused(&chat_id, &theme, cx));

        column = column.children(self.render_overview_outcome(&chat_id, &theme, cx));
        let count = needs.len() + usize::from(outcome.is_some());
        column = column.child(heading("Needs you", count));
        if count == 0 {
            column = column.child(quiet("Nothing needs you".into()));
        }
        let frame = needs_list::NeedFrame {
            place: needs_list::Place::Overview,
            face,
            name: name.clone().into(),
            age: None,
        };
        if let Some(outcome) = &outcome {
            column =
                column.children(self.render_outcome_ask(&chat_id, outcome, &frame, &theme, cx));
        }
        for (ix, line) in needs.lines.iter().enumerate() {
            column = column.child(self.render_need_line(ix, &chat_id, line, &frame, &theme, cx));
        }
        for row in &needs.crew {
            column = column.child(self.render_overview_crew(row, &theme, cx));
        }
        column = column.children(self.render_put_off(
            needs_list::Fold::Bug(chat_id.clone()),
            &needs.put_off,
            &theme,
            cx,
        ));

        column = column.children(self.render_overview_conversations(&chat_id, &theme, cx));
        column = column.child(heading("Crew", crew.len()));
        if crew.is_empty() {
            column = column.child(quiet(
                "No crew yet: the sessions it starts show here".into(),
            ));
        } else {
            for row in &crew {
                column = column.child(self.render_overview_crew(row, &theme, cx));
            }
        }
        column = column.children(self.render_overview_done(&chat_id, listing.as_ref(), now, &theme, cx));
        column = column.children(self.render_overview_schedule(&chat_id, &name, &theme, cx));

        let file_count = listing.as_ref().map_or(0, |listing| listing.files.len());
        let folder = listing
            .as_ref()
            .filter(|_| self.bug_is_here(&chat_id, cx))
            .map(|listing| std::path::PathBuf::from(&listing.home));
        column = column.child(
            heading("Hive’s mind", file_count)
                .children(folder.map(|folder| Self::render_hive_folder_link(folder, &theme))),
        );
        match (&listing, &error) {
            (Some(listing), _) if !listing.files.is_empty() => {
                for file in &listing.files {
                    let (label, kind) = file_label(&file.name);
                    // H14: a tidied NOTES.md says so first.
                    let lines = super::tidy::card_lines_for(file, now);
                    let (open_chat, open_name, selector) =
                        (chat_id.clone(), file.name.clone(), file.name.clone());
                    let hover = theme.glass_hover();
                    column = column.child(
                        div()
                            .id(SharedString::from(format!("hive-file-{}", file.name)))
                            .debug_selector(move || format!("hive-file-{selector}"))
                            .mb(px(6.0))
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(crate::theme::hairline(0.08))
                            .cursor_pointer()
                            .hover(move |el| el.bg(hover))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::typography::ui_rems(13.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(crate::typography::ui_rems(11.0))
                                            .text_color(theme.text_faint)
                                            .child(super::tidy::card_note_for(
                                                card_note(kind, file.modified_ms, now),
                                                file,
                                                now,
                                            )),
                                    ),
                            )
                            .when(lines.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(crate::typography::ui_rems(12.0))
                                        .text_color(theme.text_faint)
                                        .child("Nothing in it yet"),
                                )
                            })
                            .children(lines.into_iter().map(|line| {
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(line))
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_hive_file(open_chat.clone(), Some(open_name.clone()), cx);
                            })),
                    );
                }
            }
            // An older host isn't broken: it just has no Hive yet. Nor is
            // one that is asleep or away, as the line under the name says.
            (_, Some(error)) if outdated || super::away::is_away(self.state.read(cx), &chat_id, now) => {
                column = column.child(quiet(error.clone()))
            }
            (_, Some(error)) => {
                column = column.child(
                    div()
                        .py(px(6.0))
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.danger)
                        .child(error.clone()),
                );
            }
            (Some(_), None) => {
                column = column.child(quiet(
                    "The hive’s mind fills in with its first message".into(),
                ));
            }
            (None, None) => column = column.child(quiet("Reading the hive’s mind…".into())),
        }
        // H18: its switches, which its menu has too.
        column = column.children(self.render_overview_settings(&chat_id, &theme, cx));
        column.into_any_element()
    }

    /// One crew session in the Overview: it opens beside the bug.
    fn render_overview_crew(
        &self,
        row: &ChildChatRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (open_id, selector) = (row.chat_id.clone(), row.chat_id.clone());
        let (menu_id, more_id) = (row.chat_id.clone(), row.chat_id.clone());
        let group = SharedString::from(format!("hive-overview-crew-row-{}", row.chat_id));
        let hover = theme.glass_hover();
        let color = status_dot_color(row.status, theme);
        let word = match row.status {
            ChatIndicator::Working => Some("Running"),
            ChatIndicator::AwaitingInput => Some("Needs you"),
            ChatIndicator::Errored => Some("Failed"),
            ChatIndicator::Completed => Some("Done"),
            ChatIndicator::Idle => None,
        };
        let trailing = match word {
            Some(word) => div().text_color(color.opacity(1.0)).child(word),
            None => div()
                .text_color(theme.text_faint)
                .child(row.time_ago.clone()),
        };
        div()
            .id(SharedString::from(format!(
                "hive-overview-crew-{}",
                row.chat_id
            )))
            .debug_selector(move || format!("hive-overview-crew-{selector}"))
            .group(group.clone())
            // The scrolling column mustn't squeeze it (H13 made it taller).
            .flex_none()
            .h(px(32.0))
            .px(px(8.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .child(div().flex_none().size(px(7.0)).rounded_full().bg(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text.opacity(0.9))
                    .child(row.title.clone()),
            )
            .children(self.render_crew_conversation(&row.chat_id, theme, cx))
            .child(
                trailing
                    .flex_none()
                    .text_size(crate::typography::ui_rems(12.0)),
            )
            // "…": the row's actions, shown while the pointer is on it.
            .child(
                div()
                    .id(SharedString::from(format!(
                        "hive-overview-crew-more-{}",
                        row.chat_id
                    )))
                    .debug_selector({
                        let id = row.chat_id.clone();
                        move || format!("hive-overview-crew-more-{id}")
                    })
                    .flex_none()
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .hover(|style| style.bg(crate::theme::ink(0.08)))
                    .aria_label(SharedString::from(format!("Actions for {}", row.title)))
                    .tooltip(crate::settings::widgets::text_tooltip("Actions"))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_crew_menu(more_id.clone(), event.position(), cx);
                    }))
                    .child(
                        icon(icons::MORE_HORIZONTAL)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_child_chat_tab(&open_id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_crew_menu(menu_id.clone(), event.position, cx);
                }),
            )
            .into_any_element()
    }

    /// Whether `chat_id` runs on this computer, so its home is a folder here.
    pub(super) fn bug_is_here(&self, chat_id: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.chats.iter().any(|chat| {
            chat.id == chat_id
                && (chat.device_id.is_empty()
                    || Some(chat.device_id.as_str()) == state.local_device_id.as_deref())
        })
    }

    /// "Show in Finder" beside the Hive’s mind heading, for a bug on this computer.
    fn render_hive_folder_link(folder: std::path::PathBuf, theme: &Theme) -> AnyElement {
        let file_manager = crate::external_apps::OpenApp::FileManager.label();
        div()
            .id("hive-overview-folder")
            .debug_selector(|| "hive-overview-folder".into())
            .ml_auto()
            .px(px(6.0))
            .py(px(2.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.08)))
            .font_weight(gpui::FontWeight::NORMAL)
            .child(
                icon(icons::FOLDER)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            )
            .child(SharedString::from(format!("Show in {file_manager}")))
            // The folder itself opens, not its parent with it selected.
            .on_click(move |_, _, cx| cx.open_with_system(&folder))
            .into_any_element()
    }

    /// Fixture hook: the Overview with `files` as its host's listing, and
    /// with `open` one of them shown whole.
    pub fn fixture_hive_overview(
        &mut self,
        chat_id: String,
        files: HomeFiles,
        open: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let entry = self.hive.overview.files.entry(chat_id.clone()).or_default();
        entry.listing = Some(files);
        entry.read_at = Some(Instant::now() + Duration::from_secs(3600));
        entry.open = open.map(|(name, text)| (name, Some(text)));
        self.open_chat(chat_id, cx);
        self.open_hive_overview_after_switch(false, cx);
        cx.notify();
    }
}
