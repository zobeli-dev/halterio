//! The palette's Messages section (IM5, docs/design/message-search.md):
//! sessions whose saved message text matches the query, from this
//! computer's engine (`SearchMessages`), under the title matches. Opening one
//! opens the session with Find in session on the query.

use super::*;
use halterio_proto::message_search::{
    MIN_QUERY_CHARS, MessageAuthor, MessageSearchHit, SearchMessagesRequest,
    SearchMessagesResponse,
};
use halterio_rpc::RpcError;

/// Typing pauses before the engine is asked, as for file contents.
const DEBOUNCE: Duration = CONTENT_DEBOUNCE;
/// While the engine indexes what it found at start, ask again this often.
pub(super) const INDEXING_RETRY: Duration = Duration::from_secs(2);
/// Hits asked for: enough for the Sessions tab after title matches go.
pub(super) const LIMIT: u16 = 60;

/// The Messages section's request state. Hits of the last answer stay up
/// while a newer query runs.
#[derive(Default)]
pub(super) struct MessageQuery {
    generation: u64,
    loading: bool,
    indexing: bool,
    error: Option<SharedString>,
    pub(super) hits: Vec<MessageSearchHit>,
    task: Option<Task<()>>,
}

impl MessageQuery {
    fn clear(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    /// Shown beside the section title. "Searching…" only over earlier hits:
    /// an empty section that then finds nothing would only flicker.
    pub(super) fn status(&self) -> Option<SharedString> {
        if self.indexing {
            Some("Indexing…".into())
        } else if self.loading && !self.hits.is_empty() {
            Some("Searching…".into())
        } else {
            self.error.clone()
        }
    }

    /// Settle request `generation`; `false` when a newer one replaced it.
    fn finish(
        &mut self,
        generation: u64,
        result: Result<SearchMessagesResponse, RpcError>,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(found) => {
                self.error = None;
                self.indexing = found.indexing;
                self.hits = found.hits;
            }
            // An engine older than message search: no section, no complaint.
            Err(RpcError::UnknownMethod(_)) => {
                self.error = None;
                self.indexing = false;
                self.hits.clear();
            }
            Err(error) => {
                self.error = Some(crate::user_error::rpc("search messages", &error).into());
                self.indexing = false;
                self.hits.clear();
            }
        }
        true
    }

    /// Fixture and test hook: show `hits` as the answer.
    pub(super) fn set_hits(&mut self, hits: Vec<MessageSearchHit>, indexing: bool) {
        self.clear();
        self.hits = hits;
        self.indexing = indexing;
    }
}

/// Context kept before the first match: the row is narrow, and the match is
/// the part to see.
const LEAD_IN_CHARS: usize = 18;

/// `snippet` from at most [`LEAD_IN_CHARS`] before its first match, at a
/// word start, with "…" where it was cut; `ranges` move with it.
fn lead_in(snippet: &str, ranges: &[(u32, u32)]) -> (String, Vec<std::ops::Range<usize>>) {
    let ranges: Vec<std::ops::Range<usize>> = ranges
        .iter()
        .map(|(start, end)| *start as usize..*end as usize)
        .filter(|range| snippet.get(range.clone()).is_some())
        .collect();
    let Some(first) = ranges.first().map(|range| range.start) else {
        return (snippet.to_owned(), ranges);
    };
    let before = &snippet[..first];
    if before.chars().count() <= LEAD_IN_CHARS {
        return (snippet.to_owned(), ranges);
    }
    // The char LEAD_IN_CHARS before the match, then on to the next word.
    let mut cut = before
        .char_indices()
        .rev()
        .nth(LEAD_IN_CHARS - 1)
        .map_or(0, |(at, _)| at);
    if let Some(space) = before[cut..].find(' ') {
        cut += space + 1;
    }
    let kept = &snippet[cut..];
    let shift = "…".len() as isize - cut as isize;
    let moved = ranges
        .into_iter()
        .map(|range| {
            (range.start as isize + shift) as usize..(range.end as isize + shift) as usize
        })
        .collect();
    (format!("…{kept}"), moved)
}

/// The FTS words of `query` to find in the opened session: the whole query
/// when the snippet has it, else its longest word.
fn find_query(query: &str, hit: &MessageSearchHit) -> String {
    let query = query.trim();
    if hit.snippet.to_lowercase().contains(&query.to_lowercase()) {
        return query.to_owned();
    }
    query
        .split_whitespace()
        .max_by_key(|word| word.chars().count())
        .unwrap_or_default()
        .to_owned()
}

impl Shell {
    /// Ask this computer's engine for messages matching the query, once
    /// typing pauses.
    pub(super) fn search_palette_messages(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        let query = palette.search.read(cx).text().trim().to_owned();
        let Some(engine) = engine.filter(|_| query.chars().count() >= MIN_QUERY_CHARS) else {
            palette.messages.clear();
            return;
        };
        palette.messages.generation += 1;
        palette.messages.loading = true;
        let generation = palette.messages.generation;
        let request = SearchMessagesRequest {
            query,
            limit: Some(LIMIT),
        };
        palette.messages.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let params = serde_json::to_value(&request).unwrap_or_default();
            loop {
                let result = engine
                    .client()
                    .call_as::<SearchMessagesResponse>(methods::SEARCH_MESSAGES, params.clone())
                    .await;
                let retry = this
                    .update(cx, |shell, cx| {
                        let Some(palette) = shell.command_palette.as_mut() else {
                            return false;
                        };
                        if !palette.messages.finish(generation, result) {
                            return false;
                        }
                        cx.notify();
                        palette.messages.indexing
                    })
                    .unwrap_or(false);
                if !retry {
                    break;
                }
                // A new query or a closed palette drops this task.
                cx.background_executor().timer(INDEXING_RETRY).await;
            }
        }));
    }

    /// The hits to list: sessions the sidebar shows, title matches aside.
    pub(super) fn message_rows(&self, shown: &[String], limit: usize, cx: &App) -> Vec<RowKind> {
        let Some(palette) = &self.command_palette else {
            return Vec::new();
        };
        let state = self.state.read(cx);
        palette
            .messages
            .hits
            .iter()
            .filter(|hit| !shown.contains(&hit.chat_id))
            .filter(|hit| {
                state
                    .chats
                    .iter()
                    .any(|chat| chat.id == hit.chat_id && chat.is_top_level())
            })
            .take(limit)
            .cloned()
            .map(RowKind::Message)
            .collect()
    }

    /// Open the hit's session with Find in session on the query.
    pub(super) fn open_message_hit(
        &mut self,
        hit: MessageSearchHit,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needle = find_query(&query, &hit);
        self.open_chat(hit.chat_id, cx);
        // After the transcript follows the selection.
        let transcript = self.transcript.clone();
        window.defer(cx, move |window, cx| {
            transcript.update(cx, |transcript, cx| {
                transcript.open_find(window, cx);
                transcript.set_find_query(&needle, cx);
            });
        });
    }

    pub(super) fn render_message_row(
        &mut self,
        row: &PaletteRow,
        hit: &MessageSearchHit,
        ix: usize,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == hit.chat_id)?;
        let title = transcript::single_line(chat.title.as_deref().unwrap_or("New session"));
        let at = DateTime::from_timestamp_millis(hit.created_at).unwrap_or(chat.created_at);
        let age = format_time_ago(at, Utc::now());
        let who = match hit.author {
            MessageAuthor::User => "You",
            MessageAuthor::Assistant => "Agent",
        };
        let (snippet, ranges) = lead_in(&hit.snippet, &hit.ranges);
        let target = row.clone();
        let more = (hit.matches > 1).then(|| format!("{} matches", hit.matches));
        Some(
            popover::menu_row(theme, active, format!("command-message-{ix}"))
                .id(("command-message", ix))
                .rounded(px(popover::PALETTE_ITEM_RADIUS))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("{title}: {}", hit.snippet)))
                .min_h(px(30.0))
                .py(px(4.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_palette_row(target.clone(), window, cx)
                }))
                .child(
                    icon(icons::CHAT_ROUND_LINE)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(220.0))
                        .truncate()
                        .child(SharedString::from(title)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(theme.text_muted)
                        .child(div().flex_none().child(SharedString::from(format!("{who}:"))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(popover::search_highlight_ranges(
                                    SharedString::from(snippet),
                                    ranges,
                                    theme,
                                )),
                        ),
                )
                .when_some(more, |row, more| {
                    row.child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(SharedString::from(more)),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_muted)
                        .child(SharedString::from(age)),
                )
                .into_any_element(),
        )
    }

    /// Fixture hook: answer the palette's message search with `hits`.
    pub fn fixture_palette_messages(
        &mut self,
        query: &str,
        hits: Vec<MessageSearchHit>,
        indexing: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        palette
            .search
            .update(cx, |input, cx| input.set_text(query, cx));
        // After the edit's own search (no engine here) has cleared the section.
        let shell = cx.entity();
        cx.defer(move |cx| {
            shell.update(cx, |shell, cx| {
                if let Some(palette) = shell.command_palette.as_mut() {
                    palette.messages.set_hits(hits, indexing);
                    cx.notify();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(snippet: &str) -> MessageSearchHit {
        MessageSearchHit {
            chat_id: "c".into(),
            entry_id: "e".into(),
            author: MessageAuthor::User,
            created_at: 0,
            snippet: snippet.into(),
            ranges: vec![],
            matches: 1,
        }
    }

    #[test]
    fn find_uses_the_phrase_when_the_snippet_has_it() {
        assert_eq!(
            find_query(" Staging deploy ", &hit("…the staging deploy failed")),
            "Staging deploy"
        );
        assert_eq!(
            find_query("deploy staging", &hit("…the staging deploy failed")),
            "staging"
        );
    }

    #[test]
    fn a_far_match_keeps_a_short_lead_in() {
        let snippet = "…if the health check fails, the rollback restores it";
        let start = snippet.find("rollback").unwrap() as u32;
        let (kept, ranges) = lead_in(snippet, &[(start, start + 8)]);
        assert_eq!(kept, "…check fails, the rollback restores it");
        assert_eq!(&kept[ranges[0].clone()], "rollback");
        // A near match, or none, leaves the snippet as it is.
        let (kept, ranges) = lead_in("the rollback", &[(4, 12)]);
        assert_eq!((kept.as_str(), ranges), ("the rollback", vec![4..12]));
        assert_eq!(lead_in("plain", &[]).0, "plain");
        // A range off a char boundary is dropped, not a panic.
        assert!(lead_in("café", &[(4, 5)]).1.is_empty());
    }

    #[test]
    fn an_older_engine_shows_no_section_and_no_error() {
        let mut query = MessageQuery::default();
        query.generation = 3;
        query.loading = true;
        assert!(query.finish(3, Err(RpcError::UnknownMethod("SearchMessages".into()))));
        assert_eq!(query.status(), None);
        assert!(!query.finish(2, Ok(SearchMessagesResponse::default())), "stale answer");
        query.loading = true;
        assert!(query.finish(3, Err(RpcError::Closed)));
        assert!(query.status().is_some_and(|s| s.starts_with("Couldn’t search messages")));
    }
}
