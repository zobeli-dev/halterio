//! A bug's notes tidied at night (H14, docs/design/hive.md §6): the menu's
//! switch, the words on the `NOTES.md` card ("Tidied today · 18 KB → 7 KB"),
//! and the file view's "Show what the tidy-up changed", a line diff against
//! `NOTES.prev.md`.

use super::*;
use chrono::{Local, TimeZone};
use gpui::Hsla;
use halterio_proto::hive::{HomeFile, HomeFileContent, HomeTidy, NOTES_PREV_FILE};
use similar::{ChangeTag, TextDiff};
use std::collections::HashMap;

/// Lines of context kept around a change; longer unchanged runs fold.
const CONTEXT: usize = 3;

/// The bug menu's switch: what clicking it does.
pub(super) fn tidy_label(on: bool) -> &'static str {
    if on {
        "Stop tidying its notes"
    } else {
        "Tidy its notes at night"
    }
}

/// A size as a person reads it: "18 KB", "under 1 KB".
pub(super) fn kb(bytes: u64) -> String {
    if bytes < 1024 {
        "under 1 KB".into()
    } else {
        format!("{} KB", (bytes + 512) / 1024)
    }
}

/// "today", "yesterday" or "3d ago", by the dates here.
fn day_words<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> String {
    let days = (now.date_naive() - at.date_naive()).num_days();
    match days {
        ..=0 => "today".into(),
        1 => "yesterday".into(),
        n => format!("{n}d ago"),
    }
}

fn when<Tz: TimeZone>(tidied: &HomeTidy, now: DateTime<Tz>) -> String {
    let tz = now.timezone();
    match tz.timestamp_millis_opt(tidied.at_ms).single() {
        Some(at) => day_words(at, now),
        None => "today".into(),
    }
}

/// The card's first line for a tidied `NOTES.md`.
pub(super) fn tidy_line_in<Tz: TimeZone>(tidied: &HomeTidy, now: DateTime<Tz>) -> String {
    format!(
        "Tidied {} · {} → {}",
        when(tidied, now),
        kb(tidied.before),
        kb(tidied.after)
    )
}

/// What the card's note adds: "tidied today".
pub(super) fn tidy_note_in<Tz: TimeZone>(tidied: &HomeTidy, now: DateTime<Tz>) -> String {
    format!("tidied {}", when(tidied, now))
}

/// [`tidy_note_in`] on this computer's clock.
pub(super) fn tidy_note(tidied: &HomeTidy, now: DateTime<Utc>) -> String {
    tidy_note_in(tidied, now.with_timezone(&Local))
}

/// A card's lines: a tidied `NOTES.md` says so first.
pub(super) fn card_lines_for(file: &HomeFile, now: DateTime<Utc>) -> Vec<String> {
    let lines = overview::card_lines(&file.preview);
    match &file.tidied {
        Some(tidied) => std::iter::once(tidy_line_in(tidied, now.with_timezone(&Local)))
            .chain(lines.into_iter().take(2))
            .collect(),
        None => lines,
    }
}

/// A card's note, with the tidy-up after it ("4h · tidied today").
pub(super) fn card_note_for(note: SharedString, file: &HomeFile, now: DateTime<Utc>) -> SharedString {
    match &file.tidied {
        Some(tidied) if note.is_empty() => tidy_note(tidied, now).into(),
        Some(tidied) => format!("{note} · {}", tidy_note(tidied, now)).into(),
        None => note,
    }
}

/// One row of the diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DiffRow {
    Removed(String),
    Added(String),
    Same(String),
    /// Unchanged lines folded away.
    Folded(usize),
}

/// `prev` to `now`, a line each, unchanged runs beyond [`CONTEXT`] lines of
/// a change folded.
pub(super) fn diff_rows(prev: &str, now: &str) -> Vec<DiffRow> {
    let diff = TextDiff::from_lines(prev, now);
    let all: Vec<DiffRow> = diff
        .iter_all_changes()
        .map(|change| {
            let line = change.value().trim_end_matches('\n').to_owned();
            match change.tag() {
                ChangeTag::Delete => DiffRow::Removed(line),
                ChangeTag::Insert => DiffRow::Added(line),
                ChangeTag::Equal => DiffRow::Same(line),
            }
        })
        .collect();
    let changed: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, row)| !matches!(row, DiffRow::Same(_)))
        .map(|(ix, _)| ix)
        .collect();
    let near = |ix: usize| {
        changed
            .iter()
            .any(|&c| c.abs_diff(ix) <= CONTEXT)
    };
    let mut rows = Vec::new();
    let mut folded = 0;
    for (ix, row) in all.into_iter().enumerate() {
        if matches!(row, DiffRow::Same(_)) && !near(ix) {
            folded += 1;
            continue;
        }
        if folded > 0 {
            rows.push(DiffRow::Folded(folded));
            folded = 0;
        }
        rows.push(row);
    }
    if folded > 0 {
        rows.push(DiffRow::Folded(folded));
    }
    rows
}

/// Whether the diff is shown for a bug's notes, and the old text once read.
#[derive(Default)]
pub(super) struct TidyDiff {
    shown: bool,
    prev: Option<String>,
    loading: bool,
    error: Option<SharedString>,
    /// The rows last drawn, and the notes they were made from: a frame
    /// doesn't diff the whole file again.
    rows: Option<(String, Vec<DiffRow>)>,
}

pub(super) type TidyDiffs = HashMap<String, TidyDiff>;

impl Shell {
    /// Show or hide what the tidy-up changed; the old text is read once.
    fn toggle_tidy_diff(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let diff = self.hive.overview.tidy.entry(chat_id.clone()).or_default();
        diff.shown = !diff.shown;
        if !diff.shown && !diff.loading {
            // Read again next time: a later night may have tidied again.
            diff.prev = None;
            diff.rows = None;
        }
        let read = diff.shown && diff.prev.is_none() && !diff.loading;
        if read && let Some(engine) = self.state.read(cx).engine().cloned() {
            if let Some(diff) = self.hive.overview.tidy.get_mut(&chat_id) {
                diff.loading = true;
                diff.error = None;
            }
            let params = self.hive_files_params(&chat_id, Some(NOTES_PREV_FILE), cx);
            cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call_as::<HomeFileContent>(methods::HIVE_FILES, params)
                    .await;
                this.update(cx, |shell, cx| {
                    let diff = shell.hive.overview.tidy.entry(chat_id).or_default();
                    diff.loading = false;
                    match result {
                        Ok(content) => diff.prev = Some(content.content),
                        Err(error) => {
                            diff.error = Some(
                                crate::user_error::rpc("read the notes before the tidy-up", &error)
                                    .into(),
                            );
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// For a tidied `NOTES.md`: the row that shows or hides the changes,
    /// and, while shown, the diff that takes the text's place.
    pub(super) fn render_hive_tidy_diff(
        &mut self,
        chat_id: &str,
        file: &str,
        text: Option<&str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, Option<AnyElement>)> {
        if file != "NOTES.md" {
            return None;
        }
        self.hive_listing(chat_id)?
            .files
            .iter()
            .find(|f| f.name == file)?
            .tidied?;
        let diff = self.hive.overview.tidy.get(chat_id);
        let shown = diff.is_some_and(|d| d.shown);
        let bug = chat_id.to_owned();
        let toggle = div()
            .id("hive-tidy-diff-toggle")
            .debug_selector(|| "hive-tidy-diff-toggle".into())
            .mb(px(10.0))
            .px(px(8.0))
            .py(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|el| el.bg(crate::theme::ink(0.06)))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_muted)
            .child(SharedString::from(if shown {
                "Hide the changes"
            } else {
                "Show what the tidy-up changed"
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_tidy_diff(bug.clone(), cx)))
            .into_any_element();
        if !shown {
            return Some((toggle, None));
        }
        let quiet = |text: SharedString, color: Hsla| {
            div()
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let ready = diff.is_some_and(|d| d.prev.is_some()) && text.is_some();
        if ready
            && let (Some(diff), Some(now)) = (self.hive.overview.tidy.get_mut(chat_id), text)
            && diff.rows.as_ref().is_none_or(|(made_from, _)| made_from != now)
            && let Some(prev) = diff.prev.as_deref()
        {
            diff.rows = Some((now.to_owned(), diff_rows(prev, now)));
        }
        let diff = self.hive.overview.tidy.get(chat_id);
        let body = match (diff.and_then(|d| d.rows.as_ref()), ready) {
            (Some((_, rows)), true) => render_diff(rows, theme),
            _ => match diff.and_then(|d| d.error.clone()) {
                Some(error) => quiet(error, theme.danger),
                None => quiet("Reading…".into(), theme.text_muted),
            },
        };
        Some((toggle, Some(body)))
    }

    /// Fixture hook: `chat_id`'s notes open with the changes shown, `prev`
    /// as the text before the tidy-up.
    pub fn fixture_tidy_diff(&mut self, chat_id: String, prev: String, cx: &mut Context<Self>) {
        let diff = self.hive.overview.tidy.entry(chat_id).or_default();
        diff.shown = true;
        diff.prev = Some(prev);
        diff.rows = None;
        cx.notify();
    }
}

/// The diff: removed lines muted red with "−", added green with "+".
fn render_diff(rows: &[DiffRow], theme: &Theme) -> AnyElement {
    let line = |gutter: &'static str, text: String, color: Hsla, bg: Option<Hsla>| {
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .px(px(6.0))
            .rounded(px(3.0))
            .when_some(bg, |el, bg| el.bg(bg))
            .font_family(theme.font_mono.clone())
            .text_size(crate::typography::ui_rems(12.0))
            .line_height(px(18.0))
            .child(div().flex_none().w(px(10.0)).text_color(color).child(gutter))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(color)
                    .child(SharedString::from(text)),
            )
    };
    let mut column = div()
        .debug_selector(|| "hive-tidy-diff".into())
        .flex()
        .flex_col()
        .gap(px(1.0));
    for row in rows {
        column = column.child(match row {
            DiffRow::Removed(text) => line(
                "−",
                text.clone(),
                theme.danger,
                Some(theme.danger_muted.opacity(0.35)),
            ),
            DiffRow::Added(text) => line(
                "+",
                text.clone(),
                theme.success,
                Some(theme.success_muted.opacity(0.35)),
            ),
            DiffRow::Same(text) => line(" ", text.clone(), theme.text_muted, None),
            DiffRow::Folded(n) => line(
                " ",
                if *n == 1 {
                    "… 1 unchanged line".into()
                } else {
                    format!("… {n} unchanged lines")
                },
                theme.text_faint,
                None,
            ),
        });
    }
    column.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tidy(at: DateTime<Local>) -> HomeTidy {
        HomeTidy {
            at_ms: at.timestamp_millis(),
            before: 18 * 1024,
            after: 7 * 1024 + 100,
        }
    }

    #[test]
    fn the_card_says_when_and_how_much() {
        let now = Local.with_ymd_and_hms(2026, 11, 24, 12, 0, 0).unwrap();
        let today = tidy(Local.with_ymd_and_hms(2026, 11, 24, 2, 15, 0).unwrap());
        assert_eq!(tidy_line_in(&today, now), "Tidied today · 18 KB → 7 KB");
        assert_eq!(tidy_note_in(&today, now), "tidied today");
        let yesterday = tidy(Local.with_ymd_and_hms(2026, 11, 23, 3, 0, 0).unwrap());
        assert_eq!(tidy_line_in(&yesterday, now), "Tidied yesterday · 18 KB → 7 KB");
        assert_eq!(tidy_note_in(&yesterday, now), "tidied yesterday");
        let older = tidy(Local.with_ymd_and_hms(2026, 11, 21, 3, 0, 0).unwrap());
        assert_eq!(tidy_note_in(&older, now), "tidied 3d ago");
        assert_eq!(kb(900), "under 1 KB");
        assert_eq!(kb(1024), "1 KB");
        assert_eq!(kb(12 * 1024 + 600), "13 KB");
    }

    #[test]
    fn a_tidied_notes_card_leads_with_the_tidy_up() {
        let now = Utc::now();
        let mut file = HomeFile {
            name: "NOTES.md".into(),
            bytes: 7_000,
            modified_ms: now.timestamp_millis(),
            preview: "# Notes\n\n- one\n- two\n- three\n".into(),
            tidied: None,
        };
        assert_eq!(card_lines_for(&file, now), ["one", "two", "three"]);
        assert_eq!(card_note_for("4h".into(), &file, now), "4h");
        file.tidied = Some(HomeTidy {
            at_ms: now.timestamp_millis(),
            before: 18 * 1024,
            after: 7 * 1024,
        });
        assert_eq!(
            card_lines_for(&file, now),
            ["Tidied today · 18 KB → 7 KB", "one", "two"]
        );
        assert_eq!(card_note_for("4h".into(), &file, now), "4h · tidied today");
        assert_eq!(card_note_for("".into(), &file, now), "tidied today");
    }

    #[test]
    fn the_diff_marks_lines_and_folds_what_didn_t_change() {
        let prev: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        let now = prev.replace("line 10\n", "line ten\n").replace("line 2\n", "");
        let rows = diff_rows(&prev, &now);
        assert_eq!(
            rows,
            [
                DiffRow::Same("line 1".into()),
                DiffRow::Removed("line 2".into()),
                DiffRow::Same("line 3".into()),
                DiffRow::Same("line 4".into()),
                DiffRow::Same("line 5".into()),
                DiffRow::Folded(1),
                DiffRow::Same("line 7".into()),
                DiffRow::Same("line 8".into()),
                DiffRow::Same("line 9".into()),
                DiffRow::Removed("line 10".into()),
                DiffRow::Added("line ten".into()),
                DiffRow::Same("line 11".into()),
                DiffRow::Same("line 12".into()),
            ]
        );
        assert_eq!(diff_rows("a\nb\n", "a\nb\n"), [DiffRow::Folded(2)]);
    }

    #[test]
    fn the_menu_switch_says_what_a_click_does() {
        assert_eq!(tidy_label(false), "Tidy its notes at night");
        assert_eq!(tidy_label(true), "Stop tidying its notes");
    }
}
