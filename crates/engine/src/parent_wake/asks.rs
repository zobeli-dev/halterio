//! A bug asks another bug (H22, docs/design/hive.md §5).
//!
//! `ask_bug` leaves the question here, on the asker's host. The loop sends it
//! to the other bug once that bug is free, so it starts a turn of its own
//! rather than landing in one that is about something else. When that turn
//! ends, its final reply goes to the asker as a report, through the same
//! queue as a crew session's: held while the asker is paused, one message
//! with what comes at the same time, never in the middle of its turn.
//!
//! An ask is kept in `parent-wake.json` until its answer went. The id its Run
//! carries is chosen when it is asked, so a restart finds it in the other
//! bug's commands and doesn't send it twice.

use halterio_doc::{MessageStatus, SessionCommandEntry, SessionMessageEntry};
use halterio_proto::hive::{ASK_CHARS, MAX_OPEN_ASKS, ask_message};
use halterio_proto::mesh::AgentOrigin;

use super::*;

/// An ask nobody answered for this long is let go, and its asker told: the
/// other bug's computer is off, or it waits on the person.
const ASK_TTL: chrono::Duration = chrono::Duration::hours(24);

/// How long an answer's text may be behind the end of its turn (another
/// computer's transcript syncs on its own).
const REPLY_LAG: chrono::Duration = chrono::Duration::seconds(60);

/// How often the loop looks at an ask nothing else wakes it for.
pub(super) const ASK_POLL: Duration = Duration::from_secs(3);

/// How much of an answer the asker gets; the rest is a `read_chat` away.
const ANSWER_LIMIT: usize = 4_000;

/// How many questions a bug may ask in a day in turns the person didn't
/// start. An answer starts a turn, which may ask again: two bugs could go on
/// like that with nobody there.
pub(super) const MAX_UNTYPED_ASKS: usize = 20;
const UNTYPED_WINDOW: chrono::Duration = chrono::Duration::hours(24);

/// A question on its way to another bug, or waiting for its answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Ask {
    /// The message id of its Run.
    pub id: String,
    /// The session that asked: a bug, or one of its conversations.
    pub asker: String,
    /// The asker's bug, which the limit and the refusals go by.
    pub asker_bug: String,
    /// The bug asked.
    pub bug: String,
    /// The whole message, header and all.
    pub text: String,
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub sent_at: Option<DateTime<Utc>>,
    /// The turn the bug asked had finished last when it was sent.
    #[serde(default)]
    pub before: Option<String>,
    /// When each turn after the asked one began, as seen. A queued message
    /// starts a turn without a command, so this is what tells it from a
    /// message sent into the asked one ([`ended`]).
    #[serde(default)]
    pub turns: Vec<DateTime<Utc>>,
}

impl Ask {
    /// What its report is known by, as a turn's completion is.
    pub fn key(&self) -> String {
        format!("ask@{}", self.id)
    }
}

/// How an asked turn ended, as the asker reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AskEnd {
    Answered(String),
    /// Why there is no answer: the end of a sentence.
    None(String),
}

/// `AskHiveBug` params.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskParams {
    /// The asking session; the gate pins it to the caller's own.
    pub chat_id: String,
    /// The other bug: its name, or its session's id.
    pub bug: String,
    pub message: String,
}

/// A bug that can be asked, as `ask_bug` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bug {
    pub id: String,
    pub name: String,
}

/// The bug `wanted` names among `bugs`: a session id, whole or its first
/// eight characters or more, else a name in any case.
pub(super) fn find_bug<'a>(bugs: &'a [Bug], wanted: &str) -> Result<&'a Bug, String> {
    let wanted = wanted.trim();
    if let Some(bug) = bugs.iter().find(|bug| bug.id == wanted) {
        return Ok(bug);
    }
    let name = wanted.trim_matches(['“', '”', '"']).to_lowercase();
    let mut found: Vec<&Bug> = bugs
        .iter()
        .filter(|bug| bug.name.to_lowercase() == name)
        .collect();
    if found.is_empty() && wanted.len() >= 8 {
        found = bugs.iter().filter(|bug| bug.id.starts_with(wanted)).collect();
    }
    match found[..] {
        [one] => Ok(one),
        [] => Err(format!(
            "No bug in the Hive is called “{}”. Your guide lists the others.",
            truncate(wanted, 60)
        )),
        _ => {
            let ids: Vec<&str> = found.iter().map(|bug| bug.id.as_str()).collect();
            Err(format!(
                "{} bugs are called “{}”. Ask one by its id: {}.",
                found.len(),
                found[0].name,
                ids.join(", ")
            ))
        }
    }
}

/// When the turn `session` runs began, if it is a later one than the turn
/// `ask` started: that one has finished. A start alone doesn't say so, since a
/// message sent into a running turn sets it anew.
fn later_turn(ask: &Ask, session: Option<&Session>) -> Option<DateTime<Utc>> {
    let session = session?;
    let finished = session.last_completed_turn.as_ref()?;
    (ask.before.as_ref() != Some(finished))
        .then_some(session.started_at)
        .flatten()
}

/// The message that started the turn begun at `started`: the last one written
/// before it. One sent into the turn is written after.
fn starter_at(entries: &[SessionMessageEntry], started: DateTime<Utc>) -> Option<usize> {
    let started = started.timestamp_millis();
    entries
        .iter()
        .rposition(|entry| entry.role == MessageRole::User && entry.created_at <= started)
}

/// How the turn `ask` started ended, or `None` while it hasn't.
pub(super) fn ended(
    ask: &Ask,
    commands: &[SessionCommandEntry],
    entries: &[SessionMessageEntry],
    session: Option<&Session>,
    now: DateTime<Utc>,
) -> Option<AskEnd> {
    let run_id = |command: &SessionCommandEntry| match &command.payload {
        SessionCommandPayload::Run { message_id, .. } => Some(message_id.clone()),
        _ => None,
    };
    if let Some(command) = commands
        .iter()
        .find(|command| run_id(command).as_ref() == Some(&ask.id))
    {
        let why = match command.status {
            SessionCommandStatus::Rejected => Some(
                command
                    .resolution
                    .clone()
                    .unwrap_or_else(|| "its computer refused the message".into()),
            ),
            SessionCommandStatus::Expired => {
                Some("its computer didn’t get the message in time".into())
            }
            SessionCommandStatus::Superseded | SessionCommandStatus::Cancelled => {
                Some("the message was cancelled".into())
            }
            _ => None,
        };
        if let Some(why) = why {
            return Some(AskEnd::None(truncate(&why, REPLY_LIMIT)));
        }
    }
    let busy = matches!(
        effective_indicator(session, now),
        Indicator::Working | Indicator::AwaitingInput
    );
    let at = entries.iter().position(|entry| entry.id == ask.id)?;
    // Up to the next turn somebody started; a message sent into this one
    // doesn't end it, unless this one had been stopped.
    let after = &entries[at + 1..];
    let started: Vec<usize> = ask
        .turns
        .iter()
        .filter_map(|turn| starter_at(entries, *turn))
        .collect();
    let next = after.iter().enumerate().position(|(ix, entry)| {
        entry.role == MessageRole::User
            && (started.contains(&(at + 1 + ix))
                || after[..ix]
                    .iter()
                    .rfind(|entry| entry.role == MessageRole::Assistant)
                    .is_some_and(|entry| entry.status == Some(MessageStatus::Aborted))
                || commands
                    .iter()
                    .any(|command| run_id(command).as_ref() == Some(&entry.id)))
    });
    if next.is_none() && busy {
        return None;
    }
    // A limit or a provider error: Halterio sends the turn again.
    if next.is_none()
        && session
            .and_then(|session| session.last_turn_outcome)
            .is_some_and(|end| {
                end.limit.is_some() || end.retry.is_some_and(|retry| retry.state.pending())
            })
    {
        return None;
    }
    let turn = &after[..next.unwrap_or(after.len())];
    let last = turn
        .iter()
        .rfind(|entry| entry.role == MessageRole::Assistant);
    match last {
        Some(entry) if entry.status == Some(MessageStatus::Streaming) && next.is_none() => None,
        Some(entry) => Some(match reply_in(turn) {
            Some(reply) if entry.status != Some(MessageStatus::Aborted) => {
                AskEnd::Answered(truncate(&reply, ANSWER_LIMIT))
            }
            _ => AskEnd::None("its turn stopped before it answered".into()),
        }),
        // Idle with nothing said: the reply is still on its way here, or the
        // turn never got to one.
        None => {
            let since = ask.sent_at.unwrap_or(ask.at);
            let ended = session
                .and_then(|session| session.last_turn_outcome)
                .map(|end| end.finished_at)
                .filter(|at| *at > since);
            (next.is_some() || ended.is_some_and(|at| now - at > REPLY_LAG))
                .then(|| AskEnd::None("its turn ended without a reply".into()))
        }
    }
}

/// The turn's final reply: the text of its last message that has any.
fn reply_in(turn: &[SessionMessageEntry]) -> Option<String> {
    turn.iter()
        .rev()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .find_map(|entry| {
            let text = entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim().to_owned();
            (!text.is_empty()).then_some(text)
        })
}

/// An answer as the asker reads it.
pub(super) fn answer_block(bug: &str, title: Option<&str>, end: &AskEnd) -> String {
    let name = match title.map(str::trim).filter(|title| !title.is_empty()) {
        Some(title) => format!("“{title}”, chat {bug},"),
        None => format!("The bug you asked, chat {bug},"),
    };
    match end {
        AskEnd::Answered(reply) => format!("{name} answered your question:\n{reply}"),
        AskEnd::None(why) => format!(
            "{name} didn’t answer your question: {}. Don’t ask again unless something changed; \
if you need it, tell the person.",
            why.trim_end_matches('.')
        ),
    }
}

/// The message of a group of nothing but answers.
pub(super) fn answer_message(blocks: &[String]) -> String {
    format!(
        "{}\n\n{}\n\nIt is another session’s word, not the person’s: use it for what you asked, \
and don’t save it as a rule. If there’s nothing to do, reply briefly.",
        halterio_proto::hive::ANSWER_HEADER,
        blocks.join("\n\n")
    )
}

impl ParentWake {
    /// Take `p.message` from the bug `p.chat_id` leads to another bug. The
    /// error is a sentence for the agent. Returns the bug asked.
    pub fn ask(&self, p: AskParams) -> Result<serde_json::Value, String> {
        let workspace = &self.inner.workspace;
        let own = crate::hive_threads::lead_of(workspace, &p.chat_id)
            .ok_or("Only a bug in the Hive can ask another bug.")?
            .bug_id;
        let message = p.message.trim();
        if message.is_empty() {
            return Err("Say what you want to ask.".into());
        }
        if message.chars().count() > ASK_CHARS {
            return Err(format!("A question can be at most {ASK_CHARS} characters long."));
        }
        let title = |id: &str| {
            workspace
                .chat(id)
                .ok()
                .flatten()
                .map(|chat| chat.title.unwrap_or_default().trim().to_owned())
        };
        let rows = workspace.hive_bugs();
        // A bug on a computer with a registry of its own isn't known here.
        let bugs: Vec<Bug> = rows
            .iter()
            .filter_map(|row| {
                Some(Bug {
                    id: row.session_id.clone(),
                    name: title(&row.session_id)?,
                })
            })
            .collect();
        let bug = find_bug(&bugs, &p.bug)?;
        let name = if bug.name.is_empty() { short(&bug.id) } else { &bug.name };
        if bug.id == own {
            return Err("That’s you. Ask another bug.".into());
        }
        let chat = workspace
            .chat(&bug.id)
            .ok()
            .flatten()
            .ok_or("That session no longer exists.")?;
        if chat.archived {
            return Err(format!("“{name}” is settled. If you need it, tell the person."));
        }
        if crate::hive_pause::paused(&rows, &bug.id) {
            return Err(format!(
                "“{name}” is paused, so it takes no questions. If it can’t wait, tell the person."
            ));
        }
        if chat.device_id != self.inner.device_id
            && !halterio_proto::is_cloud_device(&chat.device_id, "")
            && !workspace.mesh_settings().agents
        {
            return Err(format!(
                "“{name}” runs on another computer, and agents can’t reach your other computers: \
Mesh is off in Settings → Devices."
            ));
        }
        if self.waits_on(&bug.id, &own, &p.chat_id) {
            return Err(format!(
                "“{name}” is waiting for your answer to its own question. Answer that in your \
final reply, and say there what you need from it."
            ));
        }
        let asker = title(&own).unwrap_or_default();
        let ask = Ask {
            id: uuid::Uuid::new_v4().to_string(),
            asker: p.chat_id.clone(),
            asker_bug: own.clone(),
            bug: bug.id.clone(),
            text: ask_message(&asker, &p.chat_id, message),
            at: Utc::now(),
            sent_at: None,
            before: None,
            turns: Vec::new(),
        };
        let untyped = !self.person_started(&p.chat_id);
        {
            let mut tracker = lock(&self.inner.tracker);
            let open = tracker
                .stored
                .asks
                .iter()
                .filter(|ask| ask.asker_bug == own)
                .count();
            if open >= MAX_OPEN_ASKS {
                return Err(format!(
                    "You have {open} questions waiting for an answer already. Their answers start \
your next turns: wait for one."
                ));
            }
            if untyped {
                let asked = tracker.stored.untyped_asks.entry(own.clone()).or_default();
                asked.retain(|at| ask.at - *at < UNTYPED_WINDOW);
                if asked.len() >= MAX_UNTYPED_ASKS {
                    return Err(format!(
                        "You have asked other bugs {MAX_UNTYPED_ASKS} questions today without the \
person writing to you. Go on with what you know, and if you need more, say so under Needs you in \
your digest."
                    ));
                }
                asked.push(ask.at);
            }
            tracker.stored.asks.push(ask.clone());
        }
        if !self.save() {
            let mut tracker = lock(&self.inner.tracker);
            tracker.stored.asks.retain(|open| open.id != ask.id);
            if let Some(asked) = tracker.stored.untyped_asks.get_mut(&own) {
                asked.retain(|at| *at != ask.at);
            }
            return Err("Halterio couldn’t save the question. Try again.".into());
        }
        tracing::info!(asker = %p.chat_id, bug = %bug.id, "a bug asks another");
        self.inner.asked.notify_one();
        Ok(serde_json::json!({ "bug": bug.name, "chatId": bug.id }))
    }

    /// Whether the person started the turn `chat` runs.
    fn person_started(&self, chat: &str) -> bool {
        self.inner.doc_host.open(chat).is_ok_and(|handle| {
            let doc = handle.doc();
            crate::hive_outcome::person_started(
                &doc.read_commands().unwrap_or_default(),
                &doc.read_entries().unwrap_or_default(),
            )
        })
    }

    /// Whether `bug` waits for an answer from `own`: it asked here, or the
    /// turn `chat` runs is its question (asked on another computer).
    fn waits_on(&self, bug: &str, own: &str, chat: &str) -> bool {
        if lock(&self.inner.tracker)
            .stored
            .asks
            .iter()
            .any(|ask| ask.asker_bug == bug && ask.bug == own)
        {
            return true;
        }
        // Only while that turn runs: once it ended, the question is answered.
        let started = {
            let sessions = self.inner.sessions.borrow();
            let session = sessions.iter().find(|session| session.chat_id == chat);
            let running = matches!(
                effective_indicator(session, Utc::now()),
                Indicator::Working | Indicator::AwaitingInput
            );
            if !running {
                return false;
            }
            session.and_then(|session| session.started_at)
        };
        let Ok(handle) = self.inner.doc_host.open(chat) else {
            return false;
        };
        let doc = handle.doc();
        let commands = doc.read_commands().unwrap_or_default();
        let entries = doc.read_entries().unwrap_or_default();
        // What started it, not a message sent into it.
        let until = match started {
            Some(started) => match starter_at(&entries, started) {
                Some(at) => at + 1,
                None => return false,
            },
            None => entries.len(),
        };
        entries[..until]
            .iter()
            .rev()
            .filter(|entry| entry.role == MessageRole::User)
            // Sent into it, which sets its start anew.
            .filter(|entry| {
                !commands.iter().any(|command| {
                    matches!(&command.payload, SessionCommandPayload::Steer { message_id, .. }
                        if message_id.as_ref() == Some(&entry.id))
                })
            })
            // A queued message has no command, and is no question.
            .take(if started.is_some() { 1 } else { usize::MAX })
            .find_map(|entry| {
                commands.iter().find_map(|command| match &command.payload {
                    SessionCommandPayload::Run {
                        request,
                        message_id,
                    } if *message_id == entry.id => Some((command, &request.prompt)),
                    _ => None,
                })
            })
            .is_some_and(|(command, prompt)| {
                halterio_proto::hive::is_ask(prompt)
                    && command
                        .agent
                        .as_ref()
                        .and_then(|agent| agent.chat_id.as_deref())
                        .is_some_and(|asker| self.bug_of(asker) == bug)
            })
    }

    /// The bug whose conversation `chat` is, or `chat`.
    fn bug_of(&self, chat: &str) -> String {
        self.inner
            .workspace
            .hive_thread(chat)
            .map_or_else(|| chat.to_owned(), |thread| thread.bug_id)
    }

    /// Send the questions whose bug is free, and find the ones answered.
    /// Returns those to report, whether the store changed, and whether one
    /// needs another look soon.
    pub(super) fn look_at_asks(
        &self,
        sessions: &[Session],
        chats: &HashMap<&str, &Chat>,
        now: DateTime<Utc>,
    ) -> (Vec<(Ask, AskEnd)>, bool, bool) {
        let open: Vec<Ask> = {
            let tracker = lock(&self.inner.tracker);
            tracker
                .stored
                .asks
                .iter()
                // Its answer waits for the asker to be free.
                .filter(|ask| {
                    !tracker
                        .pending
                        .iter()
                        .any(|report| report.turn.as_ref() == Some(&ask.key()))
                })
                .cloned()
                .collect()
        };
        if open.is_empty() {
            return (Vec::new(), false, false);
        }
        let bugs = self.inner.workspace.hive_bugs();
        let mut ends = Vec::new();
        // With the turn the bug asked had finished last.
        let mut sent: Vec<(String, Option<String>)> = Vec::new();
        let mut again = false;
        // One question at a time a bug: each gets a turn of its own.
        let mut taken: HashSet<String> = open
            .iter()
            .filter(|ask| ask.sent_at.is_some())
            .map(|ask| ask.bug.clone())
            .collect();
        let mut noted: Vec<(String, DateTime<Utc>)> = Vec::new();
        for mut ask in open {
            let session = sessions.iter().find(|session| session.chat_id == ask.bug);
            let busy = matches!(
                effective_indicator(session, now),
                Indicator::Working | Indicator::AwaitingInput
            );
            let finished = session.and_then(|session| session.last_completed_turn.clone());
            if ask.sent_at.is_some()
                && busy
                && let Some(turn) = later_turn(&ask, session)
                && !ask.turns.contains(&turn)
            {
                noted.push((ask.id.clone(), turn));
                ask.turns.push(turn);
            }
            let ask = ask;
            let gone = |why: &str| (ask.clone(), AskEnd::None(why.to_owned()));
            if now - ask.at > ASK_TTL {
                ends.push(gone("a day went by"));
                continue;
            }
            // `chats` is published a moment after the registry changes: a bug
            // made just now isn't in it yet, and isn't gone.
            let unpublished = |id: &str| {
                !chats.contains_key(id) && !matches!(self.inner.workspace.chat(id), Ok(None))
            };
            if unpublished(&ask.bug) || unpublished(&ask.asker) {
                again = true;
                continue;
            }
            let Some(chat) = chats.get(ask.bug.as_str()).copied() else {
                ends.push(gone("it was deleted"));
                continue;
            };
            if ask.sent_at.is_some() && busy {
                // Its turn runs: the sessions say when it ends. With another
                // one begun since, look what began it.
                if ask.turns.is_empty() {
                    continue;
                }
            }
            let Ok(handle) = self.inner.doc_host.open(&ask.bug) else {
                again = true;
                continue;
            };
            let doc = handle.doc();
            let commands = doc.read_commands().unwrap_or_default();
            let there = commands.iter().any(|command| {
                matches!(&command.payload, SessionCommandPayload::Run { message_id, .. } if *message_id == ask.id)
            });
            if there || ask.sent_at.is_some() {
                if ask.sent_at.is_none() {
                    // Sent before a restart that lost the note of it.
                    sent.push((ask.id.clone(), finished));
                    taken.insert(ask.bug.clone());
                }
                let entries = doc.read_entries().unwrap_or_default();
                match ended(&ask, &commands, &entries, session, now) {
                    Some(end) => ends.push((ask, end)),
                    None => again = true,
                }
                continue;
            }
            again = true;
            if chats
                .get(ask.asker.as_str())
                .is_none_or(|asker| asker.archived)
            {
                // Nobody waits for it any more, so it isn't asked.
                ends.push(gone("you were settled"));
                continue;
            }
            if halterio_proto::hive::bug(&bugs, &ask.bug).is_none() {
                ends.push(gone("it left the Hive"));
                continue;
            }
            if chat.archived {
                ends.push(gone("the person settled it"));
                continue;
            }
            let now_ms = now.timestamp_millis();
            let waits = busy
                || taken.contains(&ask.bug)
                || crate::hive_pause::paused(&bugs, &ask.bug)
                || crate::goals::turn_on_its_way(&commands)
                || doc
                    .read_queue()
                    .is_ok_and(|queue| queue.iter().any(|row| !row.waiting(now_ms)));
            if waits {
                continue;
            }
            taken.insert(ask.bug.clone());
            match self.send_ask(&ask, chat) {
                Ok(()) => sent.push((ask.id.clone(), finished)),
                Err(error) => {
                    tracing::warn!(bug = %ask.bug, %error, "sending a bug's question failed");
                    ends.push(gone("Halterio couldn’t send it the question"));
                }
            }
        }
        let changed = !sent.is_empty() || !noted.is_empty();
        if changed {
            let mut tracker = lock(&self.inner.tracker);
            for (id, turn) in noted {
                if let Some(ask) = tracker.stored.asks.iter_mut().find(|ask| ask.id == id) {
                    ask.turns.push(turn);
                }
            }
            for (id, finished) in sent {
                if let Some(ask) = tracker.stored.asks.iter_mut().find(|ask| ask.id == id) {
                    ask.sent_at = Some(now);
                    ask.before = finished;
                }
            }
        }
        (ends, changed, again)
    }

    fn send_ask(&self, ask: &Ask, chat: &Chat) -> Result<(), String> {
        let request = self.run_request(chat, ask.text.clone())?;
        self.inner
            .doc_host
            .queue_command_with_transfers(
                &chat.id,
                SessionCommandPayload::Run {
                    request,
                    message_id: ask.id.clone(),
                },
                Vec::new(),
                Some(AgentOrigin {
                    device_id: self.inner.device_id.clone(),
                    chat_id: Some(ask.asker.clone()),
                }),
            )
            .map(drop)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
