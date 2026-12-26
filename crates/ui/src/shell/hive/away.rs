//! A bug whose computer is asleep or offline says so in its row, with what
//! waits for it (docs/design/hive.md §4): "Asleep on the Cloud computer · 2
//! reports wait", "Studio is offline · your message waits". A bug on this
//! computer never does.
//!
//! What a send does meanwhile depends on the computer, and the row's
//! tooltip says it ([`Reach`]): a Cloud computer is woken by the send (or a
//! timer); one signed in to the same account picks the queued message up
//! when it is back (within the command's 24 h); one paired over Direct Link
//! only can't be reached at all.
//!
//! Everything here is read from what the view already has (devices, Cloud
//! computers, pending sends, the crew's sessions): no new state, no polling.

use super::*;
use halterio_proto::Chat;

/// Why the bug's computer can't be reached now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Away {
    /// A Cloud computer that stopped: a send wakes it.
    Asleep { computer: String },
    /// A Cloud computer starting or being woken.
    Waking { computer: String },
    /// Any other computer: asleep or switched off, the view can't tell.
    Offline { computer: String },
}

/// What happens to what the person sends it meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    /// A Cloud computer: the send (or a timer that is due) wakes it.
    WakesOnSend,
    /// Signed in to the same account: the queued message runs when it's back.
    RunsWhenBack,
    /// Paired over Direct Link only: a send fails until it's back.
    Unreachable,
}

/// What waits for the bug, as far as this view knows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Waiting {
    /// The person's message is queued for it.
    pub message: bool,
    /// Crew sessions on reachable computers that finished after the bug's
    /// last message: their reports reach it when it wakes.
    pub reports: usize,
}

fn here(state: &AppState, device_id: &str) -> bool {
    device_id.is_empty() || Some(device_id) == state.local_device_id.as_deref()
}

/// Which computer `device_id` is: `None` for this one, however it is named.
fn computer<'a>(state: &AppState, device_id: &'a str) -> Option<&'a str> {
    (!here(state, device_id)).then_some(device_id)
}

/// A Cloud computer's name in the line: "the Cloud computer" while it is
/// the account's only one.
fn cloud_name(state: &AppState, device_id: &str) -> Option<String> {
    let name = state.cloud_computer_devices.get(device_id)?;
    Some(if state.cloud_computer_devices.len() == 1 {
        "the Cloud computer".into()
    } else {
        name.clone()
    })
}

/// Whether `device_id`'s computer can be reached now.
fn reachable(state: &AppState, device_id: &str, now: DateTime<Utc>) -> bool {
    if here(state, device_id) {
        return true;
    }
    if state.is_cloud_computer(device_id) {
        return state.cloud_computer_awake(device_id);
    }
    // One missing from the devices isn't reachable (`device_online` would
    // say it is); a listed one, Direct Link hosts included, by when it was
    // last seen.
    state.devices.iter().any(|device| device.id == device_id) && state.device_online(device_id, now)
}

/// Whether `bug`'s computer is away, and what a send does then. `None` for
/// a bug on this computer or one that is up.
pub(super) fn away(state: &AppState, bug: &Chat, now: DateTime<Utc>) -> Option<(Away, Reach)> {
    let device_id = bug.device_id.as_str();
    // No device list yet: no evidence either way.
    if here(state, device_id) || state.devices.is_empty() {
        return None;
    }
    if let Some(computer) = cloud_name(state, device_id) {
        if state.cloud_computer_awake(device_id) {
            return None;
        }
        let starting = state.cloud_boot(&bug.id).is_some()
            || state.cloud_computer_list.iter().any(|listed| {
                listed.device_id.as_deref() == Some(device_id)
                    && matches!(
                        listed.state.as_str(),
                        "provisioning" | "starting" | "updating"
                    )
            });
        let away = if starting {
            Away::Waking { computer }
        } else {
            Away::Asleep { computer }
        };
        return Some((away, Reach::WakesOnSend));
    }
    let listed = state.devices.iter().find(|device| device.id == device_id);
    // A Halterio Cloud session machine: its presence knows asleep from
    // waking.
    if state.is_cloud_session_device(device_id) || listed.is_some_and(crate::cloud::is_cloud) {
        let computer = state
            .device_name(device_id)
            .unwrap_or(crate::cloud::CLOUD_LABEL)
            .to_owned();
        let away = match state.device_presence(device_id, now) {
            crate::cloud::Presence::Asleep => Away::Asleep { computer },
            crate::cloud::Presence::Waking => Away::Waking { computer },
            crate::cloud::Presence::Offline => Away::Offline { computer },
            crate::cloud::Presence::Online | crate::cloud::Presence::Available => return None,
        };
        return Some((away, Reach::WakesOnSend));
    }
    let computer = state
        .device_name(device_id)
        .map_or_else(|| "another computer".into(), str::to_owned);
    match listed {
        Some(_) if state.device_online(device_id, now) => None,
        // Paired over Direct Link: the engine keeps its row (and the bug)
        // after the link drops, and a send fails until it's back.
        Some(_)
            if state.device_supports(
                device_id,
                halterio_proto::capabilities::DIRECT_LINK_HOST,
            ) =>
        {
            Some((Away::Offline { computer }, Reach::Unreachable))
        }
        Some(_) => Some((Away::Offline { computer }, Reach::RunsWhenBack)),
        None => Some((Away::Offline { computer }, Reach::Unreachable)),
    }
}

/// Whether the computer of the bug `chat_id` is away ([`away`]).
pub(super) fn is_away(state: &AppState, chat_id: &str, now: DateTime<Utc>) -> bool {
    state
        .chats
        .iter()
        .find(|chat| chat.id == chat_id)
        .is_some_and(|bug| away(state, bug, now).is_some())
}

/// What waits for `bug` while its computer is away. Its crew is its own and
/// its conversations' (H13): each counts what finished since the last
/// message of the lead that started it, the bug's or that conversation's.
pub(super) fn waiting(state: &AppState, bug: &Chat, now: DateTime<Utc>) -> Waiting {
    let mut reports = finished_since(state, bug, &bug.device_id, now);
    for thread in super::threads::bug_threads(state, &bug.id) {
        reports += finished_since(state, thread, &bug.device_id, now);
    }
    Waiting {
        message: state.send_queued(&bug.id, now),
        reports,
    }
}

/// `lead`'s crew elsewhere that finished after its last message: what
/// reports to it once the bug's computer (`host`) is back.
fn finished_since(state: &AppState, lead: &Chat, host: &str, now: DateTime<Utc>) -> usize {
    let since = lead.last_message_at.unwrap_or(lead.created_at);
    state
        .chats
        .iter()
        .filter(|chat| !chat.archived && chat.parent_chat_id.as_deref() == Some(lead.id.as_str()))
        // Crew on the sleeping computer itself are as stale as the bug.
        .filter(|chat| computer(state, &chat.device_id) != computer(state, host))
        .filter(|chat| reachable(state, &chat.device_id, now))
        .filter(|chat| state.display_status_for(chat, now) != ChatIndicator::Working)
        .filter(|chat| chat.last_message_at.unwrap_or(chat.created_at) > since)
        .count()
}

/// The row's line while its computer is away: what needs the person stays,
/// the rest (stale while the computer is away) becomes where it is and
/// what waits. Pure.
pub(super) fn away_line(line: BugLine, away: &Away, waiting: &Waiting) -> BugLine {
    let mut quiet = match away {
        Away::Asleep { computer } => format!("Asleep on {computer}"),
        Away::Waking { computer } => format!("Waking {computer}…"),
        Away::Offline { computer } => {
            let mut chars = computer.chars();
            let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
            format!("{}{} is offline", first.unwrap_or_default(), chars.as_str())
        }
    };
    let reports = match waiting.reports {
        0 => None,
        1 => Some("1 report".to_owned()),
        n => Some(format!("{n} reports")),
    };
    match (waiting.message, reports) {
        (true, Some(reports)) => quiet.push_str(&format!(" · your message and {reports} wait")),
        (true, None) => quiet.push_str(" · your message waits"),
        (false, Some(reports)) if waiting.reports == 1 => {
            quiet.push_str(&format!(" · {reports} waits"))
        }
        (false, Some(reports)) => quiet.push_str(&format!(" · {reports} wait")),
        (false, None) => {}
    }
    // When the bug asks a question, the crew's needs ("2 more need you")
    // sit in the quiet part: they still need the person.
    // A paused bug's line has them before "Paused" (`paused::with_paused`).
    let quiet = match line.quiet.as_deref().and_then(super::paused::needs_part) {
        Some(needs) => format!("{needs} · {quiet}"),
        None => quiet,
    };
    BugLine {
        attention: line.attention,
        quiet: Some(quiet.into()),
    }
}

/// What the row's tooltip says happens next.
pub(super) fn reach_tooltip(reach: Reach) -> &'static str {
    match reach {
        Reach::WakesOnSend => "It wakes when you send it a message or a timer is due.",
        Reach::RunsWhenBack => "What you send runs when it’s back, within a day.",
        Reach::Unreachable => "Messages can’t reach it until it’s back.",
    }
}

/// The word the Overview's host line adds after where the bug lives.
pub(super) fn host_word(state: &AppState, bug: &Chat, now: DateTime<Utc>) -> Option<&'static str> {
    away(state, bug, now).map(|(away, _)| match away {
        Away::Asleep { .. } => "asleep",
        Away::Waking { .. } => "waking",
        Away::Offline { .. } => "offline",
    })
}

/// Give each listed bug whose computer is away its away line.
pub(super) fn mark_rows(state: &AppState, rows: &mut [BugRow], now: DateTime<Utc>) {
    for row in rows {
        let Some(bug) = state.chats.iter().find(|chat| chat.id == row.chat_id) else {
            continue;
        };
        if let Some((away, _)) = away(state, bug, now) {
            let waiting = waiting(state, bug, now);
            row.line = away_line(row.line.clone(), &away, &waiting);
            // H11: a paused bug still says so.
            if super::paused::bug_paused(state, &row.chat_id) {
                row.line = super::paused::away_and_paused(row.line.clone());
            }
        }
    }
}

/// The row's line, with the tooltip of what a send does while its computer
/// is away.
pub(super) fn with_tooltip(state: &AppState, chat_id: &str, line: impl IntoElement) -> AnyElement {
    let reach = state
        .chats
        .iter()
        .find(|chat| chat.id == chat_id)
        .and_then(|bug| away(state, bug, Utc::now()))
        .map(|(_, reach)| reach);
    match reach {
        Some(reach) => div()
            .id(SharedString::from(format!("hive-bug-away-{chat_id}")))
            .debug_selector({
                let id = chat_id.to_owned();
                move || format!("hive-bug-away-{id}")
            })
            .tooltip(crate::settings::widgets::text_tooltip(reach_tooltip(reach)))
            .child(line)
            .into_any_element(),
        None => line.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    fn device(id: &str, name: &str, seen: Option<DateTime<Utc>>) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "platform": "linux", "lastSeenAt": seen,
        }))
        .unwrap()
    }

    fn chat(id: &str, parent: Option<&str>, device: &str, minutes_ago: i64) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": device, "archived": false,
            "parentChatId": parent, "createdAt": Utc::now() - ChronoDuration::days(1),
            "lastMessageAt": Utc::now() - ChronoDuration::minutes(minutes_ago),
        }))
        .unwrap()
    }

    /// This computer, Studio (offline for an hour), Attic (online), and bug
    /// `b` on `on`, its last message an hour ago.
    fn state(on: &str) -> AppState {
        let mut state = AppState::new();
        let now = Utc::now();
        state.local_device_id = Some("local".into());
        state.devices = vec![
            device("local", "Laptop", None),
            device("studio", "Studio", Some(now - ChronoDuration::hours(1))),
            device("attic", "Attic", Some(now)),
        ];
        state.chats = vec![chat("b", None, on, 60)];
        state
    }

    fn bug(state: &AppState) -> Chat {
        state.chats[0].clone()
    }

    fn computer(name: &str) -> String {
        name.to_owned()
    }

    #[test]
    fn a_bug_here_or_on_a_computer_that_is_up_is_not_away() {
        let now = Utc::now();
        for on in ["local", "", "attic"] {
            let state = state(on);
            assert_eq!(away(&state, &bug(&state), now), None, "{on:?}");
        }
    }

    #[test]
    fn an_account_computer_that_went_quiet_is_offline_and_keeps_the_message() {
        let state = state("studio");
        assert_eq!(
            away(&state, &bug(&state), Utc::now()),
            Some((
                Away::Offline {
                    computer: computer("Studio")
                },
                Reach::RunsWhenBack
            ))
        );
    }

    #[test]
    fn a_direct_link_host_whose_link_dropped_is_offline_and_unreachable() {
        let now = Utc::now();
        let mut state = state("paired");
        // What the engine keeps after the link drops: the row, with the
        // capability and when the link was last up.
        state.devices.push(
            serde_json::from_value(serde_json::json!({
                "id": "paired", "name": "Studio", "platform": "macos",
                "lastSeenAt": now - ChronoDuration::minutes(5),
                "capabilities": [halterio_proto::capabilities::DIRECT_LINK_HOST],
            }))
            .unwrap(),
        );
        assert_eq!(
            away(&state, &bug(&state), now),
            Some((
                Away::Offline {
                    computer: computer("Studio")
                },
                Reach::Unreachable
            ))
        );
        // While the link is up it isn't away.
        state.devices.last_mut().unwrap().last_seen_at = Some(now);
        assert_eq!(away(&state, &bug(&state), now), None);
    }

    #[test]
    fn a_direct_link_host_missing_from_the_devices_is_offline_and_unreachable() {
        let state = state("gone");
        // `device_online` gives an unknown device the benefit of the doubt.
        assert!(state.device_online("gone", Utc::now()));
        let (out, reach) = away(&state, &bug(&state), Utc::now()).unwrap();
        assert_eq!(reach, Reach::Unreachable);
        let line = away_line(
            BugLine {
                attention: None,
                quiet: None,
            },
            &out,
            &Waiting::default(),
        );
        assert_eq!(line.quiet.as_deref(), Some("Another computer is offline"));
    }

    #[test]
    fn a_cloud_computer_is_asleep_waking_or_up() {
        let now = Utc::now();
        let mut state = state("cloud-1");
        state
            .cloud_computer_devices
            .insert("cloud-1".into(), "Box".into());
        assert_eq!(
            away(&state, &bug(&state), now),
            Some((
                Away::Asleep {
                    computer: computer("the Cloud computer")
                },
                Reach::WakesOnSend
            ))
        );
        state.cloud_computer_list = vec![
            serde_json::from_value(serde_json::json!({
                "id": "cc-1", "name": "Box", "state": "starting", "machine": "m",
                "createdAt": 0, "deviceId": "cloud-1",
            }))
            .unwrap(),
        ];
        assert_eq!(
            away(&state, &bug(&state), now).map(|(away, _)| away),
            Some(Away::Waking {
                computer: computer("the Cloud computer")
            })
        );
        // Several: each by its name.
        state
            .cloud_computer_devices
            .insert("cloud-2".into(), "Other".into());
        assert_eq!(
            away(&state, &bug(&state), now).map(|(away, _)| away),
            Some(Away::Waking {
                computer: computer("Box")
            })
        );
        // Its link is up: listed among the devices, and seen.
        state.devices.push(device("cloud-1", "Box", Some(now)));
        assert_eq!(away(&state, &bug(&state), now), None);
    }

    #[test]
    fn reports_wait_from_crew_that_finished_on_a_computer_that_is_up() {
        let now = Utc::now();
        let mut state = state("studio");
        state.chats.extend([
            // Finished here after the bug's last message: counted.
            chat("done-here", Some("b"), "local", 10),
            // Finished on Attic, which is up: counted.
            chat("done-attic", Some("b"), "attic", 20),
            // Still working: not yet.
            chat("working", Some("b"), "local", 5),
            // On the sleeping computer itself: as stale as the bug.
            chat("same", Some("b"), "studio", 5),
            // Older than the bug's last message: reported already.
            chat("old", Some("b"), "local", 90),
        ]);
        let mut settled = chat("settled", Some("b"), "local", 5);
        settled.archived = true;
        state.chats.push(settled);
        state.sessions.push(
            serde_json::from_value(serde_json::json!({
                "chatId": "working", "deviceId": "local", "status": "working",
                "startedAt": now, "updatedAt": now,
            }))
            .unwrap(),
        );
        assert_eq!(
            waiting(&state, &bug(&state), now),
            Waiting {
                message: false,
                reports: 2
            }
        );
    }

    /// H13: a conversation's crew waits too, each against its own
    /// conversation's last message, not the bug's.
    #[test]
    fn reports_wait_from_a_conversations_crew_against_its_own_last_message() {
        let now = Utc::now();
        let mut state = state("studio");
        state.chats.extend([
            // The bug's conversation, on its computer; its last message 30
            // minutes ago, after the bug's own (60).
            chat("t", None, "studio", 30),
            // Finished 40 minutes ago: after the bug's last message, but
            // the conversation spoke since. Not counted.
            chat("t-old", Some("t"), "local", 40),
            // Finished after the conversation's last message: counted.
            chat("t-new", Some("t"), "attic", 10),
            // The bug's own crew still counts against the bug's.
            chat("b-new", Some("b"), "local", 40),
        ]);
        state.sidebar_preferences.hive_threads = vec![halterio_proto::hive::HiveThread {
            session_id: "t".into(),
            bug_id: "b".into(),
            created_at: now,
        }];
        assert_eq!(waiting(&state, &bug(&state), now).reports, 2);
        // Settled, the conversation leads no more: its crew isn't counted.
        state.chats.iter_mut().find(|c| c.id == "t").unwrap().archived = true;
        assert_eq!(waiting(&state, &bug(&state), now).reports, 1);
    }

    #[test]
    fn a_queued_message_waits_for_an_offline_account_computer() {
        let now = Utc::now();
        let mut state = state("studio");
        state.connectivity.state = halterio_proto::ConnectivityState::Connected;
        state.begin_pending_send("b", "m1", now - ChronoDuration::minutes(5));
        assert!(waiting(&state, &bug(&state), now).message);
    }

    #[test]
    fn the_line_keeps_what_needs_you_and_says_what_waits() {
        let line = BugLine {
            attention: Some("2 need you".into()),
            quiet: Some("3 running".into()),
        };
        let quiet = |away: &Away, message: bool, reports: usize| {
            away_line(line.clone(), away, &Waiting { message, reports })
                .quiet
                .unwrap()
                .to_string()
        };
        let asleep = Away::Asleep {
            computer: computer("the Cloud computer"),
        };
        let out = away_line(line.clone(), &asleep, &Waiting::default());
        assert_eq!(out.attention.as_deref(), Some("2 need you"));
        assert_eq!(out.quiet.as_deref(), Some("Asleep on the Cloud computer"));
        assert_eq!(
            quiet(&asleep, false, 1),
            "Asleep on the Cloud computer · 1 report waits"
        );
        assert_eq!(
            quiet(&asleep, false, 3),
            "Asleep on the Cloud computer · 3 reports wait"
        );
        assert_eq!(
            quiet(&asleep, true, 0),
            "Asleep on the Cloud computer · your message waits"
        );
        assert_eq!(
            quiet(&asleep, true, 2),
            "Asleep on the Cloud computer · your message and 2 reports wait"
        );
        let waking = Away::Waking {
            computer: computer("the Cloud computer"),
        };
        assert_eq!(quiet(&waking, false, 0), "Waking the Cloud computer…");
        let offline = Away::Offline {
            computer: computer("Studio"),
        };
        // A question of its own and two more that need you: both stay.
        let asked = away_line(
            BugLine {
                attention: Some("Answer its question".into()),
                quiet: Some("2 more need you".into()),
            },
            &offline,
            &Waiting::default(),
        );
        assert_eq!(asked.attention.as_deref(), Some("Answer its question"));
        assert_eq!(
            asked.quiet.as_deref(),
            Some("2 more need you · Studio is offline")
        );
        assert_eq!(
            quiet(&offline, true, 0),
            "Studio is offline · your message waits"
        );
    }

    #[test]
    fn the_overview_says_the_state_beside_where_the_bug_lives() {
        let now = Utc::now();
        let mut state = state("studio");
        state.chats.push(chat("c", Some("b"), "local", 5));
        let crew = crate::shell::session_lanes::child_chat_rows(&state, "b", now);
        assert_eq!(
            super::super::host_line::host_text(&state, &bug(&state), &crew, now),
            "Lives on Studio · offline · crew on this computer"
        );
        let state = super::tests::state("attic");
        assert_eq!(
            super::super::host_line::host_text(&state, &bug(&state), &[], now),
            "Lives on Attic"
        );
        assert_eq!(
            reach_tooltip(Reach::RunsWhenBack),
            "What you send runs when it’s back, within a day."
        );
    }

    #[gpui::test]
    fn a_bug_on_an_offline_computer_says_so_in_its_row(cx: &mut gpui::TestAppContext) {
        use crate::shell::panel_interaction_tests::{change, settled, setup};
        let (_dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            super::super::tests::seed(shell, cx)
        });
        settled(&shell, cx);
        let drawn = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
            cx.debug_bounds("hive-bug-away-b").is_some()
        };
        assert!(!drawn(cx), "a bug here has no away line");

        // Its computer is Build server, which the seed has never seen.
        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                let bug = state.chats.iter_mut().find(|chat| chat.id == "b").unwrap();
                bug.device_id = "remote".into();
            });
        });
        settled(&shell, cx);
        let line = shell.read_with(cx, |shell, cx| shell.hive_rows(cx)[0].line.clone());
        assert_eq!(line.quiet.as_deref(), Some("Build server is offline"));
        assert!(drawn(cx), "the line carries the tooltip");
    }
}
