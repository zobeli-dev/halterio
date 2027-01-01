//! The Hive on the phones (docs/design/hive.md, step H5): what the iOS and
//! Android apps need to show bugs the way the desktop does.
//!
//! - [`hive_bugs`]: the bugs a host publishes in `WatchSidebarPreferences`
//!   (`SidebarPreferencesState.hive`, from the account's `hive:<chatId>` rows).
//! - [`hive_rows`]: each bug's row in the Hive section: its name, age, face
//!   status, its line ("1 needs you · 3 running", or alone what it is doing or
//!   its last message) and its crew. Ported from `bug_line`, `bug_status` and
//!   `child_chat_rows` in `crates/ui/src/shell/hive.rs` and `session_lanes.rs`,
//!   so both apps and the desktop say the same words.
//! - [`hive_face`]: a face's 9 × 9 dots and its tones on dark and on light,
//!   from `halterio_proto::hive::face_rows`, for each app to draw natively.
//! - [`is_hive_kickoff`]: the message Halterio sends a new bug, which a
//!   transcript and a preview leave out.
//! - [`parse_hive_home`], [`parse_hive_file`]: `HiveFiles {chatId, file?}`
//!   replies, for a bug's Overview.

use std::collections::HashMap;

use halterio_proto::hive::{self, FACE_CELLS, Hsla, Species};

use crate::LinkError;
use crate::side_chats::{ChatNode, ChatStatus, pill};

/// A bug's row lists this many of its crew; the rest are "N more" (the
/// desktop's `CREW_SHOWN`).
pub const CREW_SHOWN: usize = 4;

/// A bug's row lists this many of its other conversations (H13, the
/// desktop's `THREADS_SHOWN`); the rest count in its "N more".
pub const THREADS_SHOWN: usize = 3;

/// One bug of the Hive, as a host publishes it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveMember {
    pub session_id: String,
    /// The face's wire name (`ant`, `bee`, …); an unknown one reads as `ant`.
    pub species: String,
    /// When it joined, ms since the epoch: the Hive lists the oldest first.
    pub created_at_ms: i64,
    /// The other projects it works in, besides its session's own.
    pub space_ids: Vec<String>,
    /// GitHub repositories it works in that no project covers yet.
    pub github_repos: Vec<String>,
    /// What needs the person, as the bug's digest says it (its host
    /// publishes the "Needs you" lines of `DIGEST.md`), a line each.
    pub needs: Vec<String>,
    /// Which conversation listed each of `needs` (H13), beside it: the
    /// bug's own session id or another conversation's. Empty when all are
    /// the bug's own.
    pub needs_from: Vec<String>,
    /// When its host last changed `needs` (the row's `needsAt`), ms since
    /// the epoch; `None` while it lists none. A tapped answer keeps its
    /// buttons quiet until this moves on after the bug's turn
    /// (`hive_prune_answers`).
    pub needs_at_ms: Option<i64>,
    /// What it is for, one line (H6); `None` until the person or the bug
    /// says.
    pub purpose: Option<String>,
    /// Paused by the person (H11): its crew's reports and pull request news
    /// wait on its host until it is resumed.
    pub paused: bool,
    /// How many of those wait, as its host last counted them.
    pub held: u32,
    /// Its other conversations (H13), the oldest first: top-level sessions
    /// that lead from its home. A view keeps the ones it knows and that
    /// aren't settled.
    pub threads: Vec<HiveMemberThread>,
}

/// One of a bug's other conversations, as its host publishes it
/// (`hive-thread:<chatId>` rows, `SidebarPreferencesState.hiveThreads`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveMemberThread {
    pub session_id: String,
    /// When it began, ms since the epoch.
    pub created_at_ms: i64,
}

/// The bugs in a `WatchSidebarPreferences` item (`SidebarPreferencesState`),
/// oldest first. Empty for an item without any, or one that doesn't parse.
#[uniffi::export]
pub fn hive_bugs(preferences_json: String) -> Vec<HiveMember> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Preferences {
        #[serde(default)]
        hive: Vec<hive::HiveBug>,
        #[serde(default)]
        hive_needs: Vec<hive::HiveNeeds>,
        /// H13. An older host publishes none.
        #[serde(default)]
        hive_threads: Vec<hive::HiveThread>,
    }
    let Ok(preferences) = serde_json::from_str::<Preferences>(&preferences_json) else {
        return Vec::new();
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX));
    let mut bugs: Vec<HiveMember> = preferences
        .hive
        .into_iter()
        .map(|bug| {
            let needs = preferences
                .hive_needs
                .iter()
                .find(|needs| needs.session_id == bug.session_id);
            // H19: the lines the person put off or let go are left out here,
            // so nothing lists or counts them. One comes back the next time
            // the host's preferences do.
            let open: Vec<(&String, &str)> = needs.map_or_else(Vec::new, |needs| {
                let items = needs.items.iter().enumerate();
                items
                    .filter(|(_, item)| !needs.is_hidden(item, now_ms))
                    .map(|(ix, item)| (item, hive::need_from(needs, ix)))
                    .collect()
            });
            let mut threads: Vec<&hive::HiveThread> =
                hive::threads_of(&preferences.hive_threads, &bug.session_id)
                    .into_iter()
                    .filter(|thread| {
                        hive::valid_thread_id(&thread.session_id)
                            && thread.session_id != bug.session_id
                    })
                    .collect();
            threads.sort_by(|a, b| {
                (a.created_at, &a.session_id).cmp(&(b.created_at, &b.session_id))
            });
            HiveMember {
                needs: open.iter().map(|(item, _)| (*item).clone()).collect(),
                // `need_from`'s rule: another length means all are the bug's.
                needs_from: if needs.is_some_and(|needs| needs.from.len() == needs.items.len()) {
                    open.iter().map(|(_, from)| (*from).to_owned()).collect()
                } else {
                    Vec::new()
                },
                needs_at_ms: needs.map(|needs| needs.updated_at.timestamp_millis()),
                purpose: bug.purpose.as_deref().and_then(hive::clean_purpose),
                paused: bug.paused,
                held: bug.held,
                threads: threads
                    .into_iter()
                    .map(|thread| HiveMemberThread {
                        session_id: thread.session_id.clone(),
                        created_at_ms: thread.created_at.timestamp_millis(),
                    })
                    .collect(),
                session_id: bug.session_id,
                species: bug.species.as_str().to_owned(),
                created_at_ms: bug.created_at.timestamp_millis(),
                space_ids: bug.space_ids,
                github_repos: bug.github_repos,
            }
        })
        .collect();
    bugs.sort_by(|a, b| (a.created_at_ms, &a.session_id).cmp(&(b.created_at_ms, &b.session_id)));
    bugs
}

/// The Hive of several hosts as one: a phone paired with computers that keep
/// their own registries hears each one's bugs. A session listed twice keeps
/// the row that joined last (a later write wins, as in the registry). Oldest
/// first.
#[uniffi::export]
pub fn merge_hive_bugs(lists: Vec<Vec<HiveMember>>) -> Vec<HiveMember> {
    let mut by_session: HashMap<String, HiveMember> = HashMap::new();
    for bug in lists.into_iter().flatten() {
        match by_session.get(&bug.session_id) {
            Some(seen) if seen.created_at_ms >= bug.created_at_ms => {}
            _ => {
                by_session.insert(bug.session_id.clone(), bug);
            }
        }
    }
    let mut bugs: Vec<HiveMember> = by_session.into_values().collect();
    bugs.sort_by(|a, b| (a.created_at_ms, &a.session_id).cmp(&(b.created_at_ms, &b.session_id)));
    bugs
}

/// One chat as the app knows it, with what a bug's row reads from it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HiveChat {
    pub node: ChatNode,
    /// Its title; empty when it has none yet.
    pub title: String,
    /// Its last message, as the host previews it.
    pub preview: Option<String>,
    /// Its pull request's URL, when it has one: a settled crew session's
    /// row in Done shows it (H9, [`crate::hive_done`]).
    pub pull_request_url: Option<String>,
}

/// One crew session under its bug.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveCrewRow {
    pub id: String,
    pub title: String,
    pub status: ChatStatus,
    /// `Running`, `Needs you`, `Failed` or `Done`; none while idle (the row
    /// shows `age` instead).
    pub word: Option<String>,
    /// `now`, `5m`, `3h`, `2d`, …
    pub age: String,
}

/// A "Needs you" line of a bug's digest, as its Overview lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveNeed {
    /// Its words, without the answers it offers (H10). A line from another
    /// conversation keeps its answers in its words: only the bug's own
    /// lines get buttons.
    pub text: String,
    /// The crew session the line names, which it opens.
    pub crew_id: Option<String>,
    /// Two or three answers the person can tap (H10,
    /// [`crate::hive_answer_message`]); empty for a plain line.
    pub choices: Vec<String>,
    /// The bug's other conversation that listed it (H13), which it opens;
    /// `None` for the bug's own.
    pub thread_id: Option<String>,
}

/// One bug as the Hive section draws it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveBugRow {
    pub id: String,
    /// The face's wire name.
    pub species: String,
    /// Its session's title, on one line; "New bug" before it has one.
    pub name: String,
    /// The status its face wears: its crew's need comes first.
    pub status: ChatStatus,
    /// "Needs you", "2 need you": drawn in the attention colour.
    pub line_attention: Option<String>,
    /// The rest of the line, muted: "3 running", "Done", its last message.
    pub line_quiet: Option<String>,
    /// When it last did something: `now`, `5m`, `3h`, …
    pub age: String,
    /// Its last activity, ms since the epoch.
    pub activity_ms: i64,
    /// Its crew, the ones that need the person first. The sidebar preview
    /// shows at most [`CREW_SHOWN`]. Search includes the whole live crew.
    pub crew: Vec<HiveCrewRow>,
    /// How many more it has.
    pub more: u32,
    /// Its whole live crew, in the same order: what its Overview lists.
    pub crew_ids: Vec<String>,
    /// Its Overview's Needs you, first part: the digest's lines.
    pub needs: Vec<HiveNeed>,
    /// Its Overview's Needs you, second part: crew sessions waiting on an
    /// answer or failed that no digest line names.
    pub needs_you_ids: Vec<String>,
    /// What it is for (H6), for its Overview.
    pub purpose: Option<String>,
    /// Paused (H11): its line says "Paused" or "Paused · 3 waiting", its
    /// Overview offers Resume.
    pub paused: bool,
    pub held: u32,
    /// Its other conversations (H13) under its row, above its crew, the
    /// oldest first. The preview shows [`THREADS_SHOWN`] and counts the rest in `more`.
    pub threads: Vec<HiveCrewRow>,
    /// All of them, in the same order: what its Overview lists and what the
    /// Sessions list leaves out.
    pub thread_ids: Vec<String>,
}

/// What a bug's crew is doing (the desktop's `SideChatRollup`): `live` counts
/// its own live side chats, the rest the whole tree below it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Rollup {
    live: usize,
    needs_you: usize,
    /// Working or waiting on an answer.
    running: usize,
}

/// A bug's line, `(attention, quiet)` (desktop `bug_line_with`): `digest`
/// more things need the person, from its digest. A bug that waits on the
/// person's answer itself says so first, as "Answer its question".
fn bug_line(
    own: ChatStatus,
    crew: Rollup,
    digest: usize,
    preview: Option<&str>,
) -> (Option<String>, Option<String>) {
    let others = crew.needs_you + digest;
    let running =
        crew.running.saturating_sub(crew.needs_you) + usize::from(own == ChatStatus::Working);
    let need = |count: usize, more: &str| {
        if count == 1 {
            format!("1 {more}needs you")
        } else {
            format!("{count} {more}need you")
        }
    };
    if own == ChatStatus::AwaitingInput {
        let quiet = if others > 0 {
            Some(need(others, "more "))
        } else {
            (running > 0).then(|| format!("{running} running"))
        };
        return (Some("Answer its question".into()), quiet);
    }
    if digest > 0 {
        return (
            Some(need(others, "")),
            (running > 0).then(|| format!("{running} running")),
        );
    }
    bug_line_crew(own, crew, preview)
}

/// [`bug_line`] without a digest (desktop `bug_line_crew`). With a crew it
/// counts everyone, the bug included; alone it says what the bug is doing,
/// or shows its last message.
fn bug_line_crew(
    own: ChatStatus,
    crew: Rollup,
    preview: Option<&str>,
) -> (Option<String>, Option<String>) {
    // The kickoff Halterio sends a new bug isn't a message to show.
    let preview = || {
        preview
            .filter(|text| !hive::is_kickoff(text))
            .map(halterio_proto::view::single_line)
            .filter(|line| !line.trim().is_empty())
            .unwrap_or_else(|| "No messages yet".into())
    };
    if crew.live == 0 {
        return match own {
            ChatStatus::AwaitingInput => (Some("Needs you".into()), None),
            ChatStatus::Working => (None, Some("Running".into())),
            ChatStatus::Errored => (None, Some("Failed".into())),
            ChatStatus::Completed => (None, Some("Done".into())),
            ChatStatus::Idle => (None, Some(preview())),
        };
    }
    let needs_you = crew.needs_you + usize::from(own == ChatStatus::AwaitingInput);
    // `running` counts the waiting ones too.
    let running =
        crew.running.saturating_sub(crew.needs_you) + usize::from(own == ChatStatus::Working);
    let attention = (needs_you > 0).then(|| {
        if needs_you == 1 {
            "1 needs you".to_owned()
        } else {
            format!("{needs_you} need you")
        }
    });
    let quiet = if running > 0 {
        Some(format!("{running} running"))
    } else if attention.is_none() {
        Some(format!("{} in the crew", crew.live))
    } else {
        None
    };
    (attention, quiet)
}

/// The status a bug's face wears (desktop `bug_status_with`): its crew's
/// need, and its digest's, come first.
fn bug_status(own: ChatStatus, crew: Rollup, digest: usize) -> ChatStatus {
    if own == ChatStatus::AwaitingInput || crew.needs_you > 0 || digest > 0 {
        ChatStatus::AwaitingInput
    } else if own == ChatStatus::Working || crew.running > 0 {
        ChatStatus::Working
    } else {
        own
    }
}

/// A bug's name: its session's title on one line.
fn bug_name(title: &str) -> String {
    let name = halterio_proto::view::single_line(title);
    if name.is_empty() {
        "New bug".into()
    } else {
        name
    }
}

/// A crew session's title (desktop `child_chat_title`): its own, else its
/// preview, else a placeholder.
pub(crate) fn crew_title(chat: &HiveChat) -> String {
    let title = halterio_proto::view::single_line(&chat.title);
    if !title.is_empty() {
        return title;
    }
    chat.preview
        .as_deref()
        .map(halterio_proto::view::single_line)
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| "New side chat".into())
}

/// A conversation's title (desktop `threads::thread_title`): its own, else
/// "New conversation".
fn thread_title(chat: &HiveChat) -> String {
    let title = halterio_proto::view::single_line(&chat.title);
    if title.trim().is_empty() {
        hive::NEW_CONVERSATION.into()
    } else {
        title
    }
}

/// The crew session `line` names (desktop `needs::named_crew`): the longest
/// title it contains, whatever the case. A title shorter than four letters
/// names nothing.
fn named_crew<'a>(line: &str, crew: &'a [HiveCrewRow]) -> Option<&'a HiveCrewRow> {
    let line = line.to_lowercase();
    crew.iter()
        .filter(|row| {
            let title = row.title.trim().to_lowercase();
            title.chars().count() >= 4 && line.contains(&title)
        })
        .max_by_key(|row| row.title.len())
}

pub(crate) fn age(activity_ms: i64, now_ms: i64) -> String {
    let at = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default();
    halterio_proto::view::format_time_ago(at(activity_ms), at(now_ms))
}

/// The Hive section's rows: each bug of `bugs` whose session `chats` holds
/// as a live top-level session, oldest bug first. A settled bug is where any
/// settled session is, so it isn't here. `now_ms` dates the ages.
#[uniffi::export]
pub fn hive_rows(bugs: Vec<HiveMember>, chats: Vec<HiveChat>, now_ms: i64) -> Vec<HiveBugRow> {
    let mut rows = hive_search_rows(bugs, chats, now_ms);
    for row in &mut rows {
        row.more = (row.crew.len().saturating_sub(CREW_SHOWN)
            + row.threads.len().saturating_sub(THREADS_SHOWN)) as u32;
        row.crew.truncate(CREW_SHOWN);
        row.threads.truncate(THREADS_SHOWN);
    }
    rows
}

/// Build the same groups before the sidebar preview limits are applied.
/// A search can find a conversation or crew member behind “more” while
/// keeping each bug's real status, names and ordering.
#[uniffi::export]
pub fn hive_search_rows(
    bugs: Vec<HiveMember>,
    chats: Vec<HiveChat>,
    now_ms: i64,
) -> Vec<HiveBugRow> {
    let by_id: HashMap<&str, &HiveChat> = chats.iter().map(|c| (c.node.id.as_str(), c)).collect();
    let mut children: HashMap<&str, Vec<&HiveChat>> = HashMap::new();
    for chat in &chats {
        if let Some(parent) = chat.node.parent_chat_id.as_deref()
            && !chat.node.archived
        {
            children.entry(parent).or_default().push(chat);
        }
    }
    let mut seen = std::collections::HashSet::new();
    bugs.iter()
        .filter(|bug| seen.insert(bug.session_id.as_str()))
        .filter_map(|bug| {
            let chat = by_id.get(bug.session_id.as_str())?;
            if chat.node.parent_chat_id.is_some() || chat.node.archived {
                return None;
            }
            // H13 (desktop `threads::bug_threads`): its live conversations
            // this phone knows, top level and not settled. Their crew is its
            // crew.
            let threads: Vec<&HiveChat> = bug
                .threads
                .iter()
                .filter_map(|thread| by_id.get(thread.session_id.as_str()).copied())
                .filter(|thread| {
                    thread.node.parent_chat_id.is_none()
                        && !thread.node.archived
                        && thread.node.id != chat.node.id
                })
                .collect();
            let leads: Vec<&str> = std::iter::once(chat.node.id.as_str())
                .chain(threads.iter().map(|thread| thread.node.id.as_str()))
                .collect();
            let mut crew: Vec<&HiveChat> = leads
                .iter()
                .flat_map(|lead| children.get(lead).cloned().unwrap_or_default())
                .collect();
            crew.sort_by_key(|child| {
                let urgency = match child.node.status {
                    ChatStatus::AwaitingInput => 0,
                    ChatStatus::Errored => 1,
                    _ => 2,
                };
                (
                    urgency,
                    std::cmp::Reverse(child.node.activity_ms),
                    child.node.id.as_str(),
                )
            });
            // Desktop `threads::rollup`: the crew below the bug and below
            // each conversation, and each conversation itself.
            let mut rollup = Rollup {
                live: crew.len() + threads.len(),
                ..Rollup::default()
            };
            let statuses = leads
                .iter()
                .flat_map(|lead| descendants(lead, &children))
                .map(|below| below.node.status)
                .chain(threads.iter().map(|thread| thread.node.status));
            for status in statuses {
                match status {
                    ChatStatus::AwaitingInput => {
                        rollup.needs_you += 1;
                        rollup.running += 1;
                    }
                    ChatStatus::Working => rollup.running += 1,
                    _ => {}
                }
            }
            let rows: Vec<HiveCrewRow> = crew
                .iter()
                .map(|child| HiveCrewRow {
                    id: child.node.id.clone(),
                    title: crew_title(child),
                    status: child.node.status,
                    word: pill(child.node.status).map(str::to_owned),
                    age: age(child.node.activity_ms, now_ms),
                })
                .collect();
            let thread_rows: Vec<HiveCrewRow> = threads
                .iter()
                .map(|thread| HiveCrewRow {
                    id: thread.node.id.clone(),
                    title: thread_title(thread),
                    status: thread.node.status,
                    word: pill(thread.node.status).map(str::to_owned),
                    age: age(thread.node.activity_ms, now_ms),
                })
                .collect();
            // Desktop `needs::digest_only` and `merged_needs`: a digest line
            // that names a crew session stands for it. A line's answers (H10)
            // aren't its words.
            let digest = bug
                .needs
                .iter()
                .filter(|line| {
                    named_crew(&hive::need_line(line).text, &rows)
                        .is_none_or(|row| row.status != ChatStatus::AwaitingInput)
                })
                .count();
            let aligned = bug.needs_from.len() == bug.needs.len();
            let needs: Vec<HiveNeed> = bug
                .needs
                .iter()
                .enumerate()
                .map(|(ix, line)| {
                    let thread_id = bug
                        .needs_from
                        .get(ix)
                        .filter(|from| aligned && **from != bug.session_id)
                        .cloned();
                    let need = hive::need_line(line);
                    let crew_id = named_crew(&need.text, &rows).map(|row| row.id.clone());
                    if thread_id.is_some() {
                        // Another conversation's question: it opens that
                        // conversation, and its answers stay in its words.
                        return HiveNeed {
                            text: line.trim().to_owned(),
                            crew_id,
                            choices: Vec::new(),
                            thread_id,
                        };
                    }
                    HiveNeed {
                        text: need.text,
                        crew_id,
                        choices: need.choices,
                        thread_id: None,
                    }
                })
                .collect();
            let (line_attention, mut line_quiet) =
                bug_line(chat.node.status, rollup, digest, chat.preview.as_deref());
            // H11 (desktop `paused::with_paused`): what needs the person
            // stays, "Paused · 3 waiting" takes the rest's place.
            if bug.paused {
                let paused = hive::paused_line(bug.held);
                // "Answer its question · 2 more need you · Paused".
                line_quiet = Some(
                    match line_quiet.as_deref().and_then(crate::hive_place::needs_part) {
                        Some(needs) => format!("{needs} · {paused}"),
                        None => paused,
                    },
                );
            }
            Some(HiveBugRow {
                id: chat.node.id.clone(),
                species: Species::parse(&bug.species).as_str().to_owned(),
                name: bug_name(&chat.title),
                status: bug_status(chat.node.status, rollup, digest),
                line_attention,
                line_quiet,
                age: age(chat.node.activity_ms, now_ms),
                activity_ms: chat.node.activity_ms,
                more: 0,
                crew_ids: rows.iter().map(|row| row.id.clone()).collect(),
                needs_you_ids: rows
                    .iter()
                    .filter(|row| {
                        matches!(row.status, ChatStatus::AwaitingInput | ChatStatus::Errored)
                            && !needs
                                .iter()
                                .any(|need| need.crew_id.as_ref() == Some(&row.id))
                    })
                    .map(|row| row.id.clone())
                    .collect(),
                needs,
                crew: rows,
                purpose: bug.purpose.clone(),
                paused: bug.paused,
                held: bug.held,
                thread_ids: thread_rows.iter().map(|row| row.id.clone()).collect(),
                threads: thread_rows,
            })
        })
        .collect()
}

/// Every live chat below `id`, at any depth. Stops at a cycle.
fn descendants<'a>(id: &str, children: &HashMap<&str, Vec<&'a HiveChat>>) -> Vec<&'a HiveChat> {
    let mut found: Vec<&HiveChat> = Vec::new();
    let mut frontier = vec![id];
    while let Some(parent) = frontier.pop() {
        for child in children.get(parent).into_iter().flatten() {
            if child.node.id != id && !found.iter().any(|f| f.node.id == child.node.id) {
                found.push(child);
                frontier.push(&child.node.id);
            }
        }
    }
    found
}

/// Whether `text` is the message Halterio sends a new bug so it speaks
/// first. A transcript, a preview and a notification leave it out, and the
/// session says "Setting up <name>…" while it is the only message.
#[uniffi::export]
pub fn is_hive_kickoff(text: String) -> bool {
    hive::is_kickoff(&text)
}

// MARK: Faces

/// What one cell of a face is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HiveDot {
    Off,
    /// The body.
    Body,
    /// Stripes and seams.
    Deep,
    /// Legs, wings and antennae.
    Limb,
    /// The firefly's light.
    Glow,
}

/// A face's colours on one appearance, each `0xAARRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HiveFaceTones {
    pub body: u32,
    pub deep: u32,
    pub limb: u32,
    pub glow: u32,
    /// The tile the face sits on.
    pub plate: u32,
}

/// One species' face: its dots, row by row, and its tones.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveFace {
    /// The wire name.
    pub species: String,
    /// The name people read: "Ladybug".
    pub label: String,
    /// `cells` × `cells` dots, row by row from the top.
    pub dots: Vec<HiveDot>,
    pub cells: u32,
    pub dark: HiveFaceTones,
    pub light: HiveFaceTones,
}

/// `species`' face (an unknown name reads as the ant's).
#[uniffi::export]
pub fn hive_face(species: String) -> HiveFace {
    let species = Species::parse(&species);
    let centre = FACE_CELLS / 2;
    let mut dots = vec![HiveDot::Off; FACE_CELLS * FACE_CELLS];
    for (row, half) in hive::face_rows(species).iter().enumerate() {
        for (col, mark) in half.bytes().take(centre + 1).enumerate() {
            let dot = match mark {
                b'X' => HiveDot::Body,
                b'x' => HiveDot::Deep,
                b'o' => HiveDot::Limb,
                b'G' => HiveDot::Glow,
                _ => HiveDot::Off,
            };
            dots[row * FACE_CELLS + col] = dot;
            dots[row * FACE_CELLS + FACE_CELLS - 1 - col] = dot;
        }
    }
    let tones = |dark: bool| {
        let palette = hive::face_palette(species, dark);
        HiveFaceTones {
            body: argb(palette.body),
            deep: argb(palette.deep),
            limb: argb(palette.limb),
            glow: argb(palette.glow),
            plate: argb(palette.plate),
        }
    };
    HiveFace {
        species: species.as_str().to_owned(),
        label: species.label().to_owned(),
        dots,
        cells: FACE_CELLS as u32,
        dark: tones(true),
        light: tones(false),
    }
}

/// Every species' wire name, in the order the desktop's dialog offers them.
#[uniffi::export]
pub fn hive_species() -> Vec<String> {
    Species::ALL
        .into_iter()
        .map(|species| species.as_str().to_owned())
        .collect()
}

/// HSL to `0xAARRGGBB`.
fn argb(color: Hsla) -> u32 {
    let h = color.h.rem_euclid(360.0) / 360.0;
    let (s, l) = (color.s.clamp(0.0, 1.0), color.l.clamp(0.0, 1.0));
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u32
    };
    let a = (color.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (a << 24) | (channel(h + 1.0 / 3.0) << 16) | (channel(h) << 8) | channel(h - 1.0 / 3.0)
}

// MARK: A bug's home (`HiveFiles`)

/// One file in a bug's home.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveHomeFile {
    /// `RULES.md`, `CREW.md`, `NOTES.md`, or `reports/<name>.md`.
    pub name: String,
    /// What a card calls it: "Rules", "Crew rules", "Notes", or the report's
    /// name.
    pub title: String,
    pub bytes: u64,
    /// When it was last written, ms since the epoch.
    pub modified_ms: i64,
    /// How it starts, for a card.
    pub preview: String,
    /// One of the bug's own files, a crew report or a playbook (H17).
    pub kind: HiveFileKind,
    /// On `NOTES.md`: when Halterio last tidied it, and how large it was
    /// before and after (H14). See [`crate::hive_card_note`].
    pub tidied: Option<HiveTidy>,
}

/// What kind of file in a bug's home a card shows (desktop
/// `overview::HomeFileKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HiveFileKind {
    /// `RULES.md`, `CREW.md`, `NOTES.md`.
    Own,
    /// A crew result, `reports/<name>.md`.
    Report,
    /// A playbook, `playbooks/<name>/SKILL.md`: its card says "playbook".
    Playbook,
}

/// When Halterio last tidied a bug's notes (H14, `HomeTidy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HiveTidy {
    /// Ms since the epoch.
    pub at_ms: i64,
    pub before: u64,
    pub after: u64,
}

/// A bug's home: where it is on its host, and what is in it, the newest
/// first (the desktop Overview's order).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveHome {
    pub home: String,
    pub files: Vec<HiveHomeFile>,
}

/// A card's title for a file of a bug's home.
fn file_title(name: &str) -> String {
    match name {
        "RULES.md" => "Rules".into(),
        "CREW.md" => "Crew rules".into(),
        "NOTES.md" => "Notes".into(),
        "JOURNAL.md" => "Journal".into(),
        other => match playbook_name(other) {
            Some(playbook) => playbook.to_owned(),
            None => other
                .strip_prefix("reports/")
                .unwrap_or(other)
                .trim_end_matches(".md")
                .to_owned(),
        },
    }
}

/// `release` for `playbooks/release/SKILL.md` (desktop `overview::file_label`).
fn playbook_name(name: &str) -> Option<&str> {
    name.strip_prefix(&format!("{}/", hive::PLAYBOOKS_DIR))
        .and_then(|rest| rest.strip_suffix(&format!("/{}", hive::PLAYBOOK_FILE)))
        .filter(|playbook| hive::valid_playbook_name(playbook))
}

fn file_kind(name: &str) -> HiveFileKind {
    if name.starts_with("reports/") {
        HiveFileKind::Report
    } else if playbook_name(name).is_some() {
        HiveFileKind::Playbook
    } else {
        HiveFileKind::Own
    }
}

/// A `HiveFiles {chatId}` reply. A session that isn't a bug has an empty
/// home.
#[uniffi::export]
pub fn parse_hive_home(json: String) -> Result<HiveHome, LinkError> {
    let home: hive::HomeFiles = serde_json::from_str(&json).map_err(|err| LinkError::Failed {
        message: format!("HiveFiles: {err}"),
    })?;
    let mut files: Vec<HiveHomeFile> = home
        .files
        .into_iter()
        .map(|file| HiveHomeFile {
            title: file_title(&file.name),
            kind: file_kind(&file.name),
            tidied: file.tidied.map(|tidied| HiveTidy {
                at_ms: tidied.at_ms,
                before: tidied.before,
                after: tidied.after,
            }),
            name: file.name,
            bytes: file.bytes,
            modified_ms: file.modified_ms,
            preview: file.preview,
        })
        .collect();
    files.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.name.cmp(&b.name)));
    Ok(HiveHome {
        home: home.home,
        files,
    })
}

/// One file of a bug's home, whole.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveFileContent {
    pub name: String,
    pub title: String,
    pub content: String,
}

/// A `HiveFiles {chatId, file}` reply. A playbook's `content` is its body,
/// without its front matter (H17, desktop `file_view::shown_text`).
#[uniffi::export]
pub fn parse_hive_file(json: String) -> Result<HiveFileContent, LinkError> {
    let file: hive::HomeFileContent =
        serde_json::from_str(&json).map_err(|err| LinkError::Failed {
            message: format!("HiveFiles: {err}"),
        })?;
    let content = if playbook_name(&file.name).is_some() {
        hive::playbook_parts(&file.content).body
    } else {
        file.content
    };
    Ok(HiveFileContent {
        title: file_title(&file.name),
        name: file.name,
        content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn chat(id: &str, parent: Option<&str>, status: ChatStatus, minutes_ago: i64) -> HiveChat {
        HiveChat {
            node: ChatNode {
                id: id.into(),
                parent_chat_id: parent.map(str::to_owned),
                archived: false,
                status,
                branch: None,
                activity_ms: NOW - minutes_ago * 60_000,
            },
            title: format!("Title {id}"),
            preview: None,
            pull_request_url: None,
        }
    }

    fn member(id: &str, species: &str, created_at_ms: i64) -> HiveMember {
        HiveMember {
            session_id: id.into(),
            species: species.into(),
            created_at_ms,
            space_ids: Vec::new(),
            github_repos: Vec::new(),
            needs: Vec::new(),
            needs_from: Vec::new(),
            needs_at_ms: None,
            purpose: None,
            paused: false,
            held: 0,
            threads: Vec::new(),
        }
    }

    fn line(row: &HiveBugRow) -> (Option<&str>, Option<&str>) {
        (row.line_attention.as_deref(), row.line_quiet.as_deref())
    }

    #[test]
    fn bugs_come_from_the_preferences_item_oldest_first() {
        let json = serde_json::json!({
            "revision": 3, "synced": true, "initialized": true,
            "hive": [
                {"sessionId": "b", "species": "moth", "createdAt": "2026-11-18T10:00:00Z",
                 "spaceIds": ["s2"], "githubRepos": ["o/r"]},
                {"sessionId": "a", "species": "cicada", "createdAt": "2026-11-17T10:00:00Z"},
            ],
        })
        .to_string();
        let bugs = hive_bugs(json);
        assert_eq!(bugs.len(), 2);
        assert_eq!(
            (bugs[0].session_id.as_str(), bugs[0].species.as_str()),
            ("a", "ant")
        );
        assert_eq!(bugs[1].species, "moth");
        assert_eq!(bugs[1].space_ids, ["s2"]);
        assert_eq!(bugs[1].github_repos, ["o/r"]);
        assert!(hive_bugs("{\"synced\":true,\"initialized\":true}".into()).is_empty());
        assert!(hive_bugs("not json".into()).is_empty());
    }

    /// What the engine sends (`SidebarPreferencesState`, serialized as the
    /// stream does) is what the phones read.
    #[test]
    fn the_engines_own_preferences_item_parses() {
        let state = halterio_proto::SidebarPreferencesState {
            synced: true,
            initialized: true,
            hive: vec![hive::HiveBug {
                session_id: "c1".into(),
                species: Species::Firefly,
                space_ids: vec!["s1".into()],
                github_repos: Vec::new(),
                created_at: chrono::DateTime::from_timestamp_millis(1_763_400_000_000).unwrap(),
                pull_request_news: true,
                paused: true,
                held: 3,
                purpose: Some("Keep  the checkout green".into()),
                tidy_notes: false,
                hue: None,
                template: None,
            }],
            hive_needs: vec![hive::HiveNeeds {
                session_id: "c1".into(),
                items: vec![
                    "Pick a date for the launch".into(),
                    "Merge the fix? [Yes | Not yet]".into(),
                ],
                updated_at: chrono::DateTime::from_timestamp_millis(1_763_400_000_000).unwrap(),
                from: vec!["c1".into(), "t1".into()],
                snoozed: Vec::new(),
            }],
            hive_threads: vec![
                hive::HiveThread {
                    session_id: "t2".into(),
                    bug_id: "c1".into(),
                    created_at: chrono::DateTime::from_timestamp_millis(1_763_400_200_000).unwrap(),
                },
                hive::HiveThread {
                    session_id: "t1".into(),
                    bug_id: "c1".into(),
                    created_at: chrono::DateTime::from_timestamp_millis(1_763_400_100_000).unwrap(),
                },
                // Another bug's, and an id no conversation may have.
                hive::HiveThread {
                    session_id: "t3".into(),
                    bug_id: "other".into(),
                    created_at: chrono::DateTime::from_timestamp_millis(1_763_400_100_000).unwrap(),
                },
                hive::HiveThread {
                    session_id: "../x".into(),
                    bug_id: "c1".into(),
                    created_at: chrono::DateTime::from_timestamp_millis(1_763_400_100_000).unwrap(),
                },
            ],
            ..Default::default()
        };
        let bugs = hive_bugs(serde_json::to_string(&state).unwrap());
        assert_eq!(
            bugs,
            [HiveMember {
                session_id: "c1".into(),
                species: "firefly".into(),
                created_at_ms: 1_763_400_000_000,
                space_ids: vec!["s1".into()],
                github_repos: Vec::new(),
                needs: vec![
                    "Pick a date for the launch".into(),
                    "Merge the fix? [Yes | Not yet]".into(),
                ],
                needs_from: vec!["c1".into(), "t1".into()],
                needs_at_ms: Some(1_763_400_000_000),
                purpose: Some("Keep the checkout green".into()),
                paused: true,
                held: 3,
                threads: vec![
                    HiveMemberThread {
                        session_id: "t1".into(),
                        created_at_ms: 1_763_400_100_000,
                    },
                    HiveMemberThread {
                        session_id: "t2".into(),
                        created_at_ms: 1_763_400_200_000,
                    },
                ],
            }]
        );
    }

    /// A host from before H6–H13 publishes none of the new fields: each
    /// reads as before.
    #[test]
    fn an_older_hosts_row_reads_as_before() {
        let json = serde_json::json!({
            "synced": true, "initialized": true,
            "hive": [{"sessionId": "a", "species": "bee", "createdAt": "2026-11-17T10:00:00Z"}],
            "hiveNeeds": [{"sessionId": "a", "items": ["One", "Two"], "updatedAt": "2026-11-17T10:00:00Z"}],
        })
        .to_string();
        let bug = hive_bugs(json).remove(0);
        assert_eq!(bug.purpose, None);
        assert!(!bug.paused && bug.held == 0);
        assert!(bug.threads.is_empty() && bug.needs_from.is_empty());
        assert_eq!(bug.needs, ["One", "Two"]);
        // A `from` of another length counts as all the bug's own.
        let json = serde_json::json!({
            "synced": true, "initialized": true,
            "hive": [{"sessionId": "a", "species": "bee", "createdAt": "2026-11-17T10:00:00Z", "purpose": "  "}],
            "hiveNeeds": [{"sessionId": "a", "items": ["One", "Two"], "from": ["t"], "updatedAt": "2026-11-17T10:00:00Z"}],
        })
        .to_string();
        let bug = hive_bugs(json).remove(0);
        assert!(bug.needs_from.is_empty());
        assert_eq!(bug.purpose, None);
    }

    /// H19: what the person put off or let go is neither listed nor counted,
    /// and what is left keeps the conversation that listed it.
    #[test]
    fn lines_put_off_are_left_out() {
        let json = serde_json::json!({
            "synced": true, "initialized": true,
            "hive": [{"sessionId": "a", "species": "bee", "createdAt": "2026-11-17T10:00:00Z"}],
            "hiveNeeds": [{"sessionId": "a", "updatedAt": "2026-11-17T10:00:00Z",
                "items": ["Merge #4? [Yes (suggested) | No]", "Name it", "Pay", "Ship"],
                "from": ["a", "t", "t", "a"],
                "snoozed": [
                    {"item": "name it"},
                    {"item": "pay", "untilMs": 1_000},
                    {"item": "ship", "untilMs": 9_000_000_000_000_i64},
                ]}],
        })
        .to_string();
        let bug = hive_bugs(json).remove(0);
        assert_eq!(bug.needs, ["Merge #4? [Yes (suggested) | No]", "Pay"]);
        assert_eq!(bug.needs_from, ["a", "t"]);
    }

    /// H6, H10, H11 on the row: what it is for, the answers a line offers,
    /// and a paused bug's line.
    #[test]
    fn a_row_carries_its_purpose_answers_and_pause() {
        let mut bug = member("lead", "ant", 0);
        bug.purpose = Some("Keep the checkout green".into());
        bug.needs = vec![
            "Ship Fix the flaky checkout test behind a flag? [Behind a flag | To everyone]".into(),
            "Read the notes [draft]".into(),
        ];
        let mut checkout = chat("a", Some("lead"), ChatStatus::AwaitingInput, 2);
        checkout.title = "Fix the flaky checkout test".into();
        let chats = vec![chat("lead", None, ChatStatus::Working, 1), checkout];
        let row = hive_rows(vec![bug.clone()], chats.clone(), NOW).remove(0);
        assert_eq!(row.purpose.as_deref(), Some("Keep the checkout green"));
        assert_eq!(
            row.needs[0],
            HiveNeed {
                text: "Ship Fix the flaky checkout test behind a flag?".into(),
                // The words name the crew session, the answers don't count.
                crew_id: Some("a".into()),
                choices: vec!["Behind a flag".into(), "To everyone".into()],
                thread_id: None,
            }
        );
        // `[draft]` is one word in brackets: plain text.
        assert_eq!(row.needs[1].text, "Read the notes [draft]");
        assert!(row.needs[1].choices.is_empty());
        // The named crew session stands for the first line.
        assert_eq!(line(&row), (Some("2 need you"), Some("1 running")));
        assert!(!row.paused);
        // Paused: what needs the person stays, the rest says it's paused.
        bug.paused = true;
        bug.held = 3;
        let row = hive_rows(vec![bug.clone()], chats, NOW).remove(0);
        assert_eq!(line(&row), (Some("2 need you"), Some("Paused · 3 waiting")));
        assert!(row.paused && row.held == 3);
        bug.held = 0;
        let row = hive_rows(
            vec![bug],
            vec![chat("lead", None, ChatStatus::Idle, 1)],
            NOW,
        )
        .remove(0);
        assert_eq!(line(&row), (Some("2 need you"), Some("Paused")));
    }

    /// A paused bug that asks its own question while a crew session waits
    /// too: the crew's need stays before "Paused" (desktop `with_paused`).
    #[test]
    fn a_paused_bug_that_asks_keeps_its_crews_need() {
        let mut bug = member("lead", "ant", 0);
        bug.paused = true;
        bug.held = 3;
        let chats = vec![
            chat("lead", None, ChatStatus::AwaitingInput, 1),
            chat("a", Some("lead"), ChatStatus::AwaitingInput, 2),
        ];
        let row = hive_rows(vec![bug], chats, NOW).remove(0);
        assert_eq!(
            line(&row),
            (Some("Answer its question"), Some("1 more needs you · Paused · 3 waiting"))
        );
    }

    /// H13: a bug's other conversations sit under its row, count in its
    /// line, and their crew is its crew.
    #[test]
    fn a_bugs_conversations_are_its_own() {
        let mut bug = member("lead", "ant", 0);
        bug.threads = ["t1", "t2", "t3", "t4", "gone", "settled"]
            .iter()
            .enumerate()
            .map(|(ix, id)| HiveMemberThread {
                session_id: (*id).into(),
                created_at_ms: ix as i64,
            })
            .collect();
        bug.needs = vec!["Pick a name [A | B]".into(), "Approve the plan".into()];
        bug.needs_from = vec!["t2".into(), "lead".into()];
        let mut untitled = chat("t1", None, ChatStatus::AwaitingInput, 1);
        untitled.title = " ".into();
        let mut settled = chat("settled", None, ChatStatus::Idle, 1);
        settled.node.archived = true;
        let chats = vec![
            chat("lead", None, ChatStatus::Idle, 5),
            untitled,
            chat("t2", None, ChatStatus::Working, 2),
            chat("t3", None, ChatStatus::Idle, 2),
            chat("t4", None, ChatStatus::Idle, 2),
            settled,
            chat("crew1", Some("lead"), ChatStatus::Idle, 3),
            chat("crew2", Some("t2"), ChatStatus::Working, 4),
            chat("crew3", Some("t3"), ChatStatus::Errored, 4),
        ];
        let full = hive_search_rows(vec![bug.clone()], chats.clone(), NOW).remove(0);
        let row = hive_rows(vec![bug], chats, NOW).remove(0);
        assert_eq!(row.thread_ids, ["t1", "t2", "t3", "t4"]);
        assert_eq!(full.threads[3].id, "t4");
        assert_eq!(full.threads[..3], row.threads);
        assert_eq!(full.more, 0);
        assert_eq!(full.needs, row.needs);
        let threads: Vec<(&str, &str)> = row
            .threads
            .iter()
            .map(|t| (t.id.as_str(), t.title.as_str()))
            .collect();
        assert_eq!(
            threads,
            [("t1", "New conversation"), ("t2", "Title t2"), ("t3", "Title t3")]
        );
        assert_eq!(row.threads[0].word.as_deref(), Some("Needs you"));
        // The crew of every conversation, the failed one first.
        assert_eq!(row.crew_ids, ["crew3", "crew1", "crew2"]);
        assert_eq!(row.needs_you_ids, ["crew3"]);
        // One conversation hidden past three counts in "more".
        assert_eq!(row.more, 1);
        // A conversation's line opens it and keeps its answers in its words.
        assert_eq!(
            row.needs[0],
            HiveNeed {
                text: "Pick a name [A | B]".into(),
                crew_id: None,
                choices: Vec::new(),
                thread_id: Some("t2".into()),
            }
        );
        assert_eq!(row.needs[1].thread_id, None);
        // t1 waits on the person; t2 and crew2 run; 2 digest lines.
        assert_eq!(line(&row), (Some("3 need you"), Some("2 running")));
        assert_eq!(row.status, ChatStatus::AwaitingInput);
    }

    /// A phone paired with its default scopes may read the bugs and their
    /// homes; it can't change the Hive (it never sends `setHiveBug`).
    #[test]
    fn a_paired_phone_may_read_the_hive() {
        use halterio_remote::policy::{Scopes, check};
        use halterio_rpc::methods;
        let phone = Scopes::phone();
        let empty = serde_json::json!({});
        assert!(check(phone, "host", methods::WATCH_SIDEBAR_PREFERENCES, &empty).is_ok());
        let files = serde_json::json!({ "chatId": "c1", "file": "NOTES.md" });
        assert!(check(phone, "host", methods::HIVE_FILES, &files).is_ok());
    }

    #[test]
    fn two_hosts_hives_merge_and_the_later_row_wins() {
        let merged = merge_hive_bugs(vec![
            vec![member("a", "bee", 10), member("b", "ant", 5)],
            vec![member("a", "moth", 20), member("c", "spider", 1)],
        ]);
        let ids: Vec<(&str, &str)> = merged
            .iter()
            .map(|bug| (bug.session_id.as_str(), bug.species.as_str()))
            .collect();
        assert_eq!(ids, [("c", "spider"), ("b", "ant"), ("a", "moth")]);
    }

    #[test]
    fn a_bug_alone_says_what_it_is_doing_or_its_last_message() {
        let row = |status, preview: Option<&str>| {
            let mut lead = chat("lead", None, status, 3);
            lead.preview = preview.map(str::to_owned);
            hive_rows(vec![member("lead", "bee", 0)], vec![lead], NOW).remove(0)
        };
        assert_eq!(
            line(&row(ChatStatus::AwaitingInput, None)),
            (Some("Answer its question"), None)
        );
        assert_eq!(
            line(&row(ChatStatus::Working, None)),
            (None, Some("Running"))
        );
        assert_eq!(
            line(&row(ChatStatus::Errored, None)),
            (None, Some("Failed"))
        );
        assert_eq!(
            line(&row(ChatStatus::Completed, None)),
            (None, Some("Done"))
        );
        assert_eq!(
            line(&row(ChatStatus::Idle, Some("Shipped the\n checkout  fix"))),
            (None, Some("Shipped the checkout fix"))
        );
        assert_eq!(
            line(&row(ChatStatus::Idle, None)),
            (None, Some("No messages yet"))
        );
        // The kickoff is never quoted.
        let kickoff = hive::kickoff_prompt("Scout");
        assert_eq!(
            line(&row(ChatStatus::Idle, Some(&kickoff))),
            (None, Some("No messages yet"))
        );
        let lone = row(ChatStatus::Idle, None);
        assert_eq!(
            (lone.name.as_str(), lone.age.as_str()),
            ("Title lead", "3m")
        );
        assert_eq!(lone.species, "bee");
        assert!(lone.crew.is_empty() && lone.more == 0);
    }

    #[test]
    fn a_crew_is_counted_with_the_bug_and_its_need_comes_first() {
        let chats = vec![
            chat("lead", None, ChatStatus::Working, 1),
            chat("a", Some("lead"), ChatStatus::AwaitingInput, 9),
            chat("b", Some("lead"), ChatStatus::Working, 2),
            chat("c", Some("lead"), ChatStatus::Working, 4),
            chat("d", Some("lead"), ChatStatus::Idle, 60),
            chat("e", Some("lead"), ChatStatus::Errored, 30),
            chat("f", Some("lead"), ChatStatus::Completed, 5),
            // A side chat of a crew session counts for the bug.
            chat("a1", Some("a"), ChatStatus::Working, 1),
        ];
        let bugs = vec![member("lead", "ant", 0)];
        let full = hive_search_rows(bugs.clone(), chats.clone(), NOW).remove(0);
        let row = hive_rows(bugs, chats, NOW).remove(0);
        assert_eq!(full.crew[..4], row.crew);
        assert_eq!(full.crew[5].id, "d");
        assert_eq!(full.more, 0);
        assert_eq!(line(&full), line(&row));
        // 1 crew + 0 own need you; 3 running in the tree + the bug.
        assert_eq!(line(&row), (Some("1 needs you"), Some("4 running")));
        assert_eq!(row.status, ChatStatus::AwaitingInput);
        let order: Vec<&str> = row.crew.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["a", "e", "b", "c"]);
        assert_eq!(row.more, 2);
        assert_eq!(row.crew_ids, ["a", "e", "b", "c", "f", "d"]);
        assert_eq!(row.needs_you_ids, ["a", "e"]);
        let words: Vec<Option<&str>> = row.crew.iter().map(|c| c.word.as_deref()).collect();
        assert_eq!(
            words,
            [
                Some("Needs you"),
                Some("Failed"),
                Some("Running"),
                Some("Running")
            ]
        );
        assert_eq!(row.crew[0].age, "9m");
    }

    #[test]
    fn a_quiet_crew_reads_as_its_size_and_two_waiting_need_you() {
        let quiet = hive_rows(
            vec![member("lead", "ant", 0)],
            vec![
                chat("lead", None, ChatStatus::Idle, 1),
                chat("a", Some("lead"), ChatStatus::Idle, 2),
                chat("b", Some("lead"), ChatStatus::Completed, 2),
            ],
            NOW,
        );
        assert_eq!(line(&quiet[0]), (None, Some("2 in the crew")));
        assert_eq!(quiet[0].status, ChatStatus::Idle);
        let waiting = hive_rows(
            vec![member("lead", "ant", 0)],
            vec![
                chat("lead", None, ChatStatus::AwaitingInput, 1),
                chat("a", Some("lead"), ChatStatus::AwaitingInput, 2),
            ],
            NOW,
        );
        assert_eq!(
            line(&waiting[0]),
            (Some("Answer its question"), Some("1 more needs you"))
        );
    }

    #[test]
    fn only_live_top_level_sessions_the_phone_knows_are_bugs() {
        let mut settled = chat("settled", None, ChatStatus::Idle, 1);
        settled.node.archived = true;
        let mut untitled = chat("untitled", None, ChatStatus::Idle, 1);
        untitled.title = "  ".into();
        let mut gone_crew = chat("gone", Some("untitled"), ChatStatus::AwaitingInput, 1);
        gone_crew.node.archived = true;
        let rows = hive_rows(
            vec![
                member("unknown", "ant", 0),
                member("settled", "ant", 1),
                member("side", "ant", 2),
                member("untitled", "moth", 3),
                member("untitled", "bee", 4),
            ],
            vec![
                settled,
                chat("parent", None, ChatStatus::Idle, 1),
                chat("side", Some("parent"), ChatStatus::Idle, 1),
                untitled,
                gone_crew,
            ],
            NOW,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].id.as_str(), rows[0].name.as_str()),
            ("untitled", "New bug")
        );
        assert_eq!(rows[0].species, "moth");
        assert_eq!(line(&rows[0]), (None, Some("No messages yet")));
    }

    #[test]
    fn a_crew_row_without_a_title_reads_its_preview() {
        let mut fresh = chat("a", Some("lead"), ChatStatus::Idle, 1);
        fresh.title.clear();
        let mut previewed = chat("b", Some("lead"), ChatStatus::Idle, 2);
        previewed.title.clear();
        previewed.preview = Some("Look at\nthe tests".into());
        let row = hive_rows(
            vec![member("lead", "ant", 0)],
            vec![chat("lead", None, ChatStatus::Idle, 0), fresh, previewed],
            NOW,
        )
        .remove(0);
        let titles: Vec<&str> = row.crew.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["New side chat", "Look at the tests"]);
        assert_eq!(row.crew[0].word, None);
        assert_eq!(row.crew[0].age, "1m");
    }

    /// H3b: the digest's "Needs you" lines count with the crew's, and a line
    /// that names a waiting crew session stands for it.
    #[test]
    fn the_digest_counts_and_a_line_naming_a_crew_session_stands_for_it() {
        let mut bug = member("lead", "ant", 0);
        bug.needs = vec![
            "Decide on the clock in Fix the flaky checkout test".into(),
            "Approve the launch date".into(),
        ];
        let mut checkout = chat("a", Some("lead"), ChatStatus::AwaitingInput, 2);
        checkout.title = "Fix the flaky checkout test".into();
        let chats = vec![
            chat("lead", None, ChatStatus::Working, 1),
            checkout,
            chat("b", Some("lead"), ChatStatus::Errored, 3),
        ];
        let row = hive_rows(vec![bug], chats, NOW).remove(0);
        // 1 waiting crew + 1 digest line that names no one waiting; the bug runs.
        assert_eq!(line(&row), (Some("2 need you"), Some("1 running")));
        assert_eq!(row.status, ChatStatus::AwaitingInput);
        assert_eq!(
            row.needs,
            [
                HiveNeed {
                    text: "Decide on the clock in Fix the flaky checkout test".into(),
                    crew_id: Some("a".into()),
                    choices: Vec::new(),
                    thread_id: None,
                },
                HiveNeed {
                    text: "Approve the launch date".into(),
                    crew_id: None,
                    choices: Vec::new(),
                    thread_id: None,
                },
            ]
        );
        // The named session isn't listed again; the failed one is.
        assert_eq!(row.needs_you_ids, ["b"]);
        // A quiet bug whose digest lists something needs the person.
        let mut quiet = member("lead", "ant", 0);
        quiet.needs = vec!["Approve the launch date".into()];
        let row = hive_rows(
            vec![quiet],
            vec![chat("lead", None, ChatStatus::Idle, 1)],
            NOW,
        )
        .remove(0);
        assert_eq!(line(&row), (Some("1 needs you"), None));
        assert_eq!(row.status, ChatStatus::AwaitingInput);
    }

    #[test]
    fn kickoffs_are_told_from_typed_messages() {
        assert!(is_hive_kickoff(hive::kickoff_prompt("Scout")));
        assert!(!is_hive_kickoff("Ship the checkout".into()));
    }

    #[test]
    fn faces_are_mirrored_with_their_own_tones() {
        assert_eq!(hive_species().len(), 9);
        for species in hive_species() {
            let face = hive_face(species.clone());
            assert_eq!(face.species, species);
            assert_eq!(face.dots.len(), 81);
            for row in face.dots.chunks(9) {
                let mut mirrored = row.to_vec();
                mirrored.reverse();
                assert_eq!(row, mirrored.as_slice(), "{species}");
            }
            assert!(face.dots.contains(&HiveDot::Body));
            assert_eq!(face.dots.contains(&HiveDot::Glow), species == "firefly");
            assert_ne!(face.dark, face.light);
            // The tile is faint on both; the body is opaque.
            assert!(face.dark.plate >> 24 < 0x50 && face.light.plate >> 24 < 0x50);
            assert_eq!(face.dark.body >> 24, 0xFF);
        }
        assert_eq!(hive_face("cicada".into()).species, "ant");
        assert_eq!(hive_face("ladybug".into()).label, "Ladybug");
        // The ant's head: the two top rows are its antennae.
        let ant = hive_face("ant".into());
        assert_eq!(ant.dots[1], HiveDot::Limb);
        assert_eq!(ant.dots[7], HiveDot::Limb);
    }

    #[test]
    fn hsl_converts_to_argb() {
        let c = |h, s, l, a| argb(Hsla { h, s, l, a });
        assert_eq!(c(0.0, 1.0, 0.5, 1.0), 0xFFFF0000);
        assert_eq!(c(120.0, 1.0, 0.5, 1.0), 0xFF00FF00);
        assert_eq!(c(240.0, 1.0, 0.5, 0.5), 0x800000FF);
        assert_eq!(c(0.0, 0.0, 1.0, 1.0), 0xFFFFFFFF);
    }

    #[test]
    fn home_files_parse_newest_first_with_titles() {
        let home = parse_hive_home(
            serde_json::json!({
                "home": "/data/hive/c1",
                "files": [
                    {"name": "RULES.md", "bytes": 10, "modifiedMs": 5, "preview": "# Rules"},
                    {"name": "reports/fix-login.md", "bytes": 40, "modifiedMs": 9},
                    {"name": "NOTES.md", "bytes": 3, "modifiedMs": 7, "preview": "x"},
                    {"name": "CREW.md", "bytes": 3, "modifiedMs": 1},
                ],
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(home.home, "/data/hive/c1");
        let titles: Vec<&str> = home.files.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["fix-login", "Notes", "Rules", "Crew rules"]);
        assert_eq!(
            parse_hive_home("{\"home\":\"\"}".into())
                .unwrap()
                .files
                .len(),
            0
        );
        assert!(parse_hive_home("[]".into()).is_err());
        let file =
            parse_hive_file(r#"{"name":"CREW.md","content":"- Keep PRs small"}"#.into()).unwrap();
        assert_eq!(
            (file.title.as_str(), file.content.as_str()),
            ("Crew rules", "- Keep PRs small")
        );
    }

    /// H17: a playbook's card is its name, and it reads without its front
    /// matter. A text that only looks like front matter keeps it.
    #[test]
    fn a_playbook_reads_by_its_name_without_its_front_matter() {
        let home = parse_hive_home(
            serde_json::json!({
                "home": "/h",
                "files": [
                    {"name": "playbooks/release/SKILL.md", "bytes": 10, "modifiedMs": 5},
                    {"name": "playbooks/Bad Name/SKILL.md", "bytes": 10, "modifiedMs": 4},
                    {"name": "reports/fix-login.md", "bytes": 40, "modifiedMs": 3},
                ],
            })
            .to_string(),
        )
        .unwrap();
        let kinds: Vec<(&str, HiveFileKind)> = home
            .files
            .iter()
            .map(|f| (f.title.as_str(), f.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("release", HiveFileKind::Playbook),
                ("playbooks/Bad Name/SKILL", HiveFileKind::Own),
                ("fix-login", HiveFileKind::Report),
            ]
        );
        let file = parse_hive_file(
            serde_json::json!({
                "name": "playbooks/release/SKILL.md",
                "content": "---\nname: release\ndescription: Cut a release\n---\n\n# Release\n\n1. Tag it\n",
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!((file.title.as_str(), file.content.as_str()), ("release", "# Release\n\n1. Tag it\n"));
        let rules = parse_hive_file(
            serde_json::json!({"name": "RULES.md", "content": "---\nname: x\n---\nbody"}).to_string(),
        )
        .unwrap();
        assert_eq!(rules.content, "---\nname: x\n---\nbody");
    }

    /// H7: a bug made from a template still gets the kickoff hidden.
    #[test]
    fn a_template_kickoff_is_a_kickoff() {
        for template in hive::templates::TEMPLATES.iter() {
            let text = hive::templates::kickoff_prompt("Scout", template, Some("Keep it green"));
            assert!(is_hive_kickoff(text), "{}", template.id);
        }
        assert!(is_hive_kickoff(hive::kickoff_prompt_for("Scout", Some("Docs"))));
    }
}
