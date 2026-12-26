//! The person's Cloud computers as the new-chat composer sees them (HC11,
//! docs/design/cloud-computer.md §2): picking "Cloud" for a project starts
//! the chat on one of them, with that machine's agents. The list comes from
//! `CloudComputers` (read when Cloud's status is, at most every
//! [`COMPUTERS_MAX_AGE`]); which one a chat goes to by default follows the
//! engine's own rule ([`halterio_proto::cloud_chats::pick_computer`]).

use std::time::{Duration, Instant};

use gpui::Context;
use halterio_proto::cloud_chats::{self, ComputerCandidate};
use halterio_rpc::methods;

use crate::state::AppState;

/// One Cloud computer in Run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRunOnRow {
    /// Its engine's device id, or its `CloudComputers` id (`cc-…`) while
    /// it has no engine here.
    pub id: String,
    pub name: String,
    /// What it is doing, when it isn't up: the person can still pick it and
    /// write, and the send brings it up.
    pub detail: Option<String>,
    /// Why it can't be picked (it failed).
    pub refusal: Option<String>,
    /// What Run on says about it while it's picked and not up.
    pub note: Option<String>,
}

/// Run on's short hint for a Cloud computer in `state` (`None` while the
/// list hasn't said), paired with this computer or not, its link up or not;
/// and whether it can't be picked (it failed). Pure.
pub fn run_on_detail(state: Option<&str>, paired: bool, awake: bool) -> (Option<String>, bool) {
    let detail = |text: &str| (Some(text.to_string()), false);
    match state {
        // `error` from a failed stop or update while it still runs: usable.
        _ if paired && awake => (None, false),
        Some("error") => (Some("Failed".to_string()), true),
        Some("provisioning") => detail("Setting up\u{2026}"),
        Some("starting") => detail("Starting\u{2026}"),
        Some("updating") => detail("Updating\u{2026}"),
        Some("stopping") => detail("Stopping\u{2026}"),
        Some("stopped") => detail("Asleep"),
        _ if !paired => detail("Not connected yet"),
        _ => detail("Asleep"),
    }
}

/// What Run on says under its rows about the picked Cloud computer when it
/// isn't up: the person can write now, and what the send does. Pure.
pub fn run_on_note(name: &str, state: Option<&str>, paired: bool, awake: bool) -> Option<String> {
    Some(match state {
        _ if paired && awake => return None,
        Some("error") => {
            format!("{name} didn\u{2019}t start. Check it in Settings \u{2192} Cloud.")
        }
        Some("provisioning" | "starting" | "updating") => {
            format!("{name} is starting. Write your message; it runs once {name} is up.")
        }
        // Picked, its agents are listed, which wakes it.
        Some("stopped" | "stopping") | None if paired => {
            format!("{name} is asleep. It wakes now; your message runs once it\u{2019}s up.")
        }
        Some("stopped" | "stopping") => {
            format!("{name} is asleep. Sending starts it and connects it to this computer.")
        }
        _ if !paired => format!("Sending connects {name} to this computer first."),
        _ => format!("{name} is asleep. It wakes now; your message runs once it\u{2019}s up."),
    })
}

/// Why a send can't carry `attachments` yet: its Cloud computer has no
/// engine connected here (`unpaired`), so there is nowhere to upload them
/// before the send pairs it. `None` when nothing stands in the way. Pure.
pub fn attachments_refusal(unpaired: bool, attachments: usize, computer: &str) -> Option<String> {
    (unpaired && attachments > 0).then(|| {
        format!(
            "Couldn\u{2019}t attach files yet: {computer} isn\u{2019}t connected to this computer. Send without them, then add them once it\u{2019}s up."
        )
    })
}

/// A stopped Cloud computer's disk is deleted by some providers a number of
/// days after it stopped (`stoppedDiskDays`, HC5; absent: it is kept).
/// Settings → Cloud says so for the last [`DISK_NOTICE_LAST_DAYS`], as a
/// warning for the last [`DISK_WARNING_LAST_DAYS`]. Nothing starts it to keep
/// it: the provider bills for that, so it's the person's call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoppedDiskNotice {
    /// Whole days since it stopped.
    pub days: i64,
    /// Days its disk is kept.
    pub kept: i64,
    /// Close to the delete: shown in the warning colour.
    pub warning: bool,
}

const DISK_NOTICE_LAST_DAYS: i64 = 7;
const DISK_WARNING_LAST_DAYS: i64 = 3;

impl StoppedDiskNotice {
    /// The row's state, in place of "Stopped".
    pub fn stopped(&self) -> String {
        match self.days {
            1 => "Stopped 1 day ago".into(),
            days => format!("Stopped {days} days ago"),
        }
    }

    /// The line under it.
    pub fn note(&self) -> String {
        format!(
            "Its disk is deleted after {} days. Start it to keep it.",
            self.kept
        )
    }
}

/// The notice for `computer` at `now_ms`, or `None` while it runs, before
/// the last week, or when its disk is kept (or the edge didn't say when it
/// stopped). Pure.
pub fn stopped_disk_notice(computer: &halterio_proto::CloudComputer, now_ms: i64) -> Option<StoppedDiskNotice> {
    let kept = i64::from(computer.stopped_disk_days?);
    let days = computer.stopped_days(now_ms)?;
    (days >= 1 && days >= kept - DISK_NOTICE_LAST_DAYS).then_some(StoppedDiskNotice {
        days,
        kept,
        warning: days >= kept - DISK_WARNING_LAST_DAYS,
    })
}

/// A fresh list is read with Cloud's status when the last is older.
const COMPUTERS_MAX_AGE: Duration = Duration::from_secs(60);

impl AppState {
    /// The account's Cloud computers with an engine: `(device id, name)`, by
    /// name.
    pub fn cloud_computer_rows(&self) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = self
            .cloud_computer_devices
            .iter()
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        rows.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        rows
    }

    /// A Cloud computer is awake: a Direct Link host is listed only while
    /// its link is up, so one missing from the devices is asleep.
    pub fn cloud_computer_awake(&self, device_id: &str) -> bool {
        self.devices.iter().any(|d| d.id == device_id)
            && self.device_online(device_id, chrono::Utc::now())
    }

    /// Whether a new Cloud chat has a computer to go to: one with an engine
    /// here, or one the edge lists that can still come up.
    pub fn has_cloud_computers(&self) -> bool {
        !self.cloud_computer_devices.is_empty()
            || self
                .cloud_computer_list
                .iter()
                .any(|c| c.state != "deleting")
    }

    /// Whether `id` names one of the account's Cloud computers: its engine's
    /// device id, or the `CloudComputers` id of one with no engine here yet.
    pub fn is_cloud_computer_id(&self, id: &str) -> bool {
        self.is_cloud_computer(id) || self.unpaired_cloud_computer(id).is_some()
    }

    /// A listed computer this app knows no engine for, by its
    /// `CloudComputers` id: a new Cloud chat names it by that id
    /// (`cloudComputerId`), and the engine brings it up and pairs.
    pub fn unpaired_cloud_computer(&self, id: &str) -> Option<&halterio_proto::CloudComputer> {
        self.cloud_computer_list.iter().find(|c| {
            c.id == id
                && c.device_id
                    .as_deref()
                    .is_none_or(|device| !self.is_cloud_computer(device))
        })
    }

    /// A Cloud computer's name, by device id or `CloudComputers` id.
    pub fn cloud_computer_name(&self, id: &str) -> Option<String> {
        self.cloud_computer_devices.get(id).cloned().or_else(|| {
            self.cloud_computer_list
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.name.clone())
        })
    }

    /// Run on's Cloud computers: every one the edge lists but those being
    /// deleted, by name, each with what it is doing when it isn't up
    /// ([`run_on_detail`]). A computer with an engine here is named by its
    /// device id, one without by its `CloudComputers` id.
    pub fn cloud_run_on_rows(&self) -> Vec<CloudRunOnRow> {
        let mut rows: Vec<CloudRunOnRow> = self
            .cloud_computer_rows()
            .into_iter()
            .map(|(id, name)| {
                let listed = self
                    .cloud_computer_list
                    .iter()
                    .find(|c| c.device_id.as_deref() == Some(id.as_str()));
                let state = listed.map(|c| c.state.as_str());
                let awake = self.cloud_computer_awake(&id);
                let (detail, refused) = run_on_detail(state, true, awake);
                let note = run_on_note(&name, state, true, awake);
                let (detail, note) = self.with_cloud_gate(&id, detail, note);
                CloudRunOnRow {
                    refusal: refused.then(|| note.clone()).flatten(),
                    id,
                    name,
                    detail,
                    note,
                }
            })
            .collect();
        for computer in &self.cloud_computer_list {
            if computer.state == "deleting" || self.unpaired_cloud_computer(&computer.id).is_none()
            {
                continue;
            }
            let (detail, refused) = run_on_detail(Some(&computer.state), false, false);
            let note = run_on_note(&computer.name, Some(&computer.state), false, false);
            let (detail, note) = self.with_cloud_gate(&computer.id, detail, note);
            rows.push(CloudRunOnRow {
                id: computer.id.clone(),
                name: computer.name.clone(),
                detail,
                refusal: refused.then(|| note.clone()).flatten(),
                note,
            });
        }
        rows.retain(|row| {
            self.cloud_computer_list
                .iter()
                .find(|c| c.id == row.id || c.device_id.as_deref() == Some(row.id.as_str()))
                .is_none_or(|c| c.state != "deleting")
        });
        rows.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        rows
    }

    /// A computer its provider won't start says what to do about that
    /// instead of what it is doing.
    fn with_cloud_gate(
        &self,
        id: &str,
        detail: Option<String>,
        note: Option<String>,
    ) -> (Option<String>, Option<String>) {
        match self.cloud_gate(Some(id)) {
            Some(gate) => (gate.hint(), Some(gate.message().to_string())),
            None => (detail, note),
        }
    }

    /// The computer a new Cloud chat for `repo` goes to when the person
    /// didn't pick one: the least busy, as the engine picks.
    pub fn default_cloud_computer(&self, repo: Option<&str>) -> Option<String> {
        // Never one a send would be refused on (failed and not running).
        let refused: Vec<String> = self
            .cloud_run_on_rows()
            .into_iter()
            .filter(|row| row.refusal.is_some())
            .map(|row| row.id)
            .collect();
        let candidates: Vec<ComputerCandidate> = self
            .cloud_computer_rows()
            .into_iter()
            .filter(|(device_id, _)| !refused.contains(device_id))
            .map(|(device_id, name)| ComputerCandidate {
                online: self.cloud_computer_awake(&device_id),
                running: self
                    .sessions
                    .iter()
                    .filter(|s| {
                        s.device_id == device_id
                            && s.status == halterio_proto::SessionStatus::Working
                    })
                    .count(),
                last_used: self
                    .chats
                    .iter()
                    .filter(|chat| chat.device_id == device_id)
                    .map(|chat| chat.last_message_at.unwrap_or(chat.created_at))
                    .max(),
                has_repo: repo.is_some_and(|repo| {
                    self.spaces.iter().any(|s| {
                        s.device_id == device_id
                            && s.github_repo
                                .as_deref()
                                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
                    })
                }),
                device_id,
                name,
            })
            .collect();
        cloud_chats::pick_computer(&candidates, None)
            .ok()
            .map(|c| c.device_id.clone())
            // None with an engine here yet: the first that can come up (the
            // engine pairs it on the send).
            .or_else(|| {
                self.cloud_run_on_rows()
                    .into_iter()
                    .find(|row| row.refusal.is_none())
                    .map(|row| row.id)
            })
    }

    /// Re-read the Cloud computers when the last read is old (or never was).
    pub fn refresh_cloud_computers_if_stale(&mut self, cx: &mut Context<Self>) {
        if !self.cloud_offered()
            || self
                .cloud_computers_read_at
                .is_some_and(|at| at.elapsed() < COMPUTERS_MAX_AGE)
        {
            return;
        }
        let Some(engine) = self.engine().cloned() else {
            return;
        };
        self.cloud_computers_read_at = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            let Ok(list) = engine
                .client()
                .call_as::<halterio_proto::CloudComputers>(
                    methods::CLOUD_COMPUTERS,
                    serde_json::json!({}),
                )
                .await
            else {
                return;
            };
            this.update(cx, |state, cx| {
                // Cloud may have gone while it was read.
                if state.cloud_offered() {
                    state.set_cloud_computers(&list);
                    state.see_cloud_use(list.r#use.as_ref(), cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_computer_warns_before_its_disk_is_deleted() {
        const DAY: i64 = 86_400_000;
        let stopped = |days: i64, state: &str, kept: Option<u32>| {
            let computer = halterio_proto::CloudComputer {
                id: "cc-1".into(),
                state: state.into(),
                stopped_at: Some(1_000),
                stopped_disk_days: kept,
                ..Default::default()
            };
            stopped_disk_notice(&computer, 1_000 + days * DAY + DAY / 2)
        };
        let notice = |days, kept, warning| {
            Some(StoppedDiskNotice {
                days,
                kept,
                warning,
            })
        };
        assert_eq!(stopped(6, "stopped", Some(14)), None);
        assert_eq!(stopped(7, "stopped", Some(14)), notice(7, 14, false));
        assert_eq!(stopped(10, "stopped", Some(14)), notice(10, 14, false));
        assert_eq!(stopped(11, "stopped", Some(14)), notice(11, 14, true));
        assert_eq!(stopped(20, "stopped", Some(14)), notice(20, 14, true));
        // Another provider's number moves the notice with it; one that keeps
        // the disk has none.
        assert_eq!(stopped(22, "stopped", Some(30)), None);
        assert_eq!(stopped(23, "stopped", Some(30)), notice(23, 30, false));
        assert_eq!(stopped(0, "stopped", Some(5)), None);
        assert_eq!(
            stopped(1, "stopped", Some(5)).unwrap().stopped(),
            "Stopped 1 day ago"
        );
        assert_eq!(stopped(60, "stopped", None), None);
        // Running, starting or failed: nothing to warn about here.
        assert_eq!(stopped(12, "ready", Some(14)), None);
        assert_eq!(stopped(12, "starting", Some(14)), None);
        assert_eq!(stopped(12, "error", Some(14)), None);
        let shown = stopped(12, "stopped", Some(14)).unwrap();
        assert_eq!(shown.stopped(), "Stopped 12 days ago");
        assert_eq!(
            shown.note(),
            "Its disk is deleted after 14 days. Start it to keep it."
        );
        // An edge that doesn't say when it stopped: no guess.
        let unknown = halterio_proto::CloudComputer {
            state: "stopped".into(),
            stopped_disk_days: Some(14),
            ..Default::default()
        };
        assert_eq!(stopped_disk_notice(&unknown, 1_000 + 30 * DAY), None);
    }

    #[test]
    fn a_failed_computer_is_no_cloud_chats_default() {
        let mut state = AppState::new();
        let computer = |id: &str, name: &str, state: &str| halterio_proto::CloudComputer {
            id: id.into(),
            name: name.into(),
            state: state.into(),
            device_id: Some(format!("dev-{id}")),
            ..Default::default()
        };
        state.set_cloud_computers(&halterio_proto::CloudComputers {
            // By name, the failed one would come first.
            computers: vec![
                computer("cc-1", "A computer", "error"),
                computer("cc-2", "B computer", "stopped"),
            ],
            available: true,
            ..Default::default()
        });
        assert_eq!(
            state.default_cloud_computer(None).as_deref(),
            Some("dev-cc-2")
        );
        let rows = state.cloud_run_on_rows();
        assert!(rows[0].refusal.is_some(), "{rows:?}");
        assert!(rows[1].refusal.is_none(), "{rows:?}");
    }

    /// The last computer was deleted on another device and nothing is
    /// connected: Run on stops listing it.
    #[gpui::test]
    fn computers_go_when_cloud_does(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_cloud_computers(&halterio_proto::CloudComputers {
                computers: vec![halterio_proto::CloudComputer {
                    id: "cc-1".into(),
                    device_id: Some("dev-cc-1".into()),
                    state: "stopped".into(),
                    ..Default::default()
                }],
                available: true,
                ..Default::default()
            });
            state
        });
        let status = |available| halterio_proto::CloudStatus {
            available,
            provider: Some(halterio_proto::CloudProviderState::None),
            ..Default::default()
        };
        state.update(cx, |state, cx| {
            state.set_cloud_status(status(true), cx);
            assert!(state.has_cloud_computers());
            state.set_cloud_status(status(false), cx);
            assert!(!state.has_cloud_computers() && !state.is_cloud_computer("dev-cc-1"));
            assert!(state.cloud_run_on_rows().is_empty());
            assert!(!state.cloud_computers_loaded, "read again when it is back");
        });
    }

    #[test]
    fn attachments_wait_for_a_computer_connected_here() {
        assert_eq!(attachments_refusal(false, 2, "Cloud computer"), None);
        assert_eq!(attachments_refusal(true, 0, "Cloud computer"), None);
        assert!(
            attachments_refusal(true, 1, "Cloud computer 2")
                .is_some_and(|m| m.contains("Cloud computer 2 isn\u{2019}t connected"))
        );
    }

    #[test]
    fn run_on_says_what_a_computer_that_isnt_up_is_doing() {
        assert_eq!(run_on_detail(Some("ready"), true, true), (None, false));
        assert_eq!(
            run_on_note("Cloud computer", Some("ready"), true, true),
            None
        );
        assert_eq!(
            run_on_detail(Some("starting"), true, false).0.as_deref(),
            Some("Starting\u{2026}")
        );
        assert_eq!(
            run_on_detail(Some("stopped"), true, false).0.as_deref(),
            Some("Asleep")
        );
        assert_eq!(
            run_on_detail(Some("ready"), false, false).0.as_deref(),
            Some("Not connected yet")
        );
        assert_eq!(
            run_on_note("Cloud computer", Some("stopped"), false, false).as_deref(),
            Some("Cloud computer is asleep. Sending starts it and connects it to this computer.")
        );
        assert!(
            run_on_note("Cloud computer", Some("provisioning"), false, false)
                .is_some_and(|n| n.contains("Write your message"))
        );
        assert_eq!(
            run_on_detail(Some("error"), true, false),
            (Some("Failed".to_string()), true)
        );
        assert!(
            run_on_note("Cloud computer 3", Some("error"), true, false)
                .is_some_and(|n| n.starts_with("Cloud computer 3 didn\u{2019}t start."))
        );
    }
}
