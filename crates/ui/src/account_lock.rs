//! Account lock in the desktop app (docs/design/one-connection-model.md §6,
//! P5): what the engine's `WatchAccountLock` says, what the app does with it,
//! and the words it uses.
//!
//! - **Off until the person turns it on.** Signing in is enough for a device
//!   to join the account, so nothing here turns the lock on by itself or asks
//!   the person to. "Turn on" in Settings names the devices that stay
//!   approved first (RC-7).
//! - **A device asks to join** (lock on). Every approved computer shows
//!   "Pixel 9 wants to join your account" with its code, as a toast with
//!   Review (once per device per run) and as a row in Settings → Remote
//!   access with Approve and Deny ([`crate::settings::RemoteAccessPage`]).
//!   "Turn off" is right below, for who would rather not be asked.
//! - **This computer is new.** While it waits, Settings shows "Approve this
//!   sign-in on another device" with its code, and a recovery code field.
//! - **A lock this computer doesn't know.** A device it didn't know from
//!   before turned the lock on: Settings asks the person to accept it, and
//!   until then this computer works as without the lock (EC-2). "Reset
//!   account lock on this computer" forgets a lock it pinned.
//! - **New devices.** Devices that joined the account this week are listed
//!   with Remove; the engine rings a banner when one appears (RC-7).
//!
//! The rows and copy are decided here, so tests read them without a window.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

/// The engine's `AccountLockStatus` (`crates/engine/src/account_lock.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LockStatus {
    pub available: bool,
    pub enabled: bool,
    pub generation: u64,
    pub approved: bool,
    pub device_id: String,
    pub join_code: Option<String>,
    pub has_recovery_code: bool,
    pub pending: Vec<PendingDevice>,
    pub refused: Option<String>,
    /// The account lists the lock as off, by a device that isn't on the
    /// account any more: this computer can't check that and keeps it on.
    pub off_refused: bool,
    pub devices: usize,
    /// The other approved devices that can approve this one.
    pub approvers: Vec<ApproverDevice>,
    /// While off: the other devices turning it on approves.
    pub listed: Vec<PendingDevice>,
    /// Devices that joined the account in the last week.
    pub recent: Vec<PendingDevice>,
    /// A lock the account lists that this computer holds back until the
    /// person accepts it.
    pub confirm: Option<LockToConfirm>,
}

/// A lock record turned on by a device this computer didn't know before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LockToConfirm {
    pub by: PendingDevice,
    pub sig: String,
    /// The names of the devices it approves.
    pub approves: Vec<String>,
    /// Another device of the account has the same name (F3-12).
    pub name_clash: bool,
}

/// An approved device that can approve others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApproverDevice {
    pub device_id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    /// Known not to be connected to the account now (filled by the page from
    /// the device list): off, or signed in and still to be restarted. It
    /// can't show a request.
    #[serde(skip)]
    pub offline: bool,
}

/// A device waiting to join the account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingDevice {
    pub device_id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    pub join_code: String,
    pub added_at: Option<i64>,
}

/// What the account lock section shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockView {
    /// Signed out, or a server without the device directory.
    Hidden,
    Off,
    /// The account lists a lock turned on by a device this computer didn't
    /// know before: accept it here, or leave it (EC-2).
    Confirm {
        lock: LockToConfirm,
    },
    /// Listed as off on the account, still on here: reset it here, or leave
    /// it. The other ways to change the lock need it on for the account too.
    OffElsewhere,
    /// On, and this computer waits for an approval.
    Waiting {
        code: String,
    },
    /// On, and this computer is approved: it approves the others.
    On {
        pending: Vec<PendingDevice>,
    },
}

pub fn lock_view(status: Option<&LockStatus>) -> LockView {
    let Some(status) = status.filter(|s| s.available) else {
        return LockView::Hidden;
    };
    if !status.enabled {
        if let Some(lock) = &status.confirm {
            return LockView::Confirm { lock: lock.clone() };
        }
        return LockView::Off;
    }
    if status.off_refused {
        return LockView::OffElsewhere;
    }
    if !status.approved {
        return LockView::Waiting {
            code: status.join_code.clone().unwrap_or_default(),
        };
    }
    LockView::On {
        pending: status.pending.clone(),
    }
}

/// The section asks for something: this computer waits, a device waits, or a
/// lock waits to be accepted. Settings puts it first then.
pub fn needs_attention(view: &LockView) -> bool {
    match view {
        LockView::Waiting { .. } | LockView::Confirm { .. } | LockView::OffElsewhere => true,
        LockView::On { pending } => !pending.is_empty(),
        LockView::Hidden | LockView::Off => false,
    }
}

/// "MacBook Pro", "Pixel 9 or Chrome on macOS", "MacBook Pro, Pixel 9 or
/// iPad": where this device can be approved; at most three, then "or another
/// of your devices".
pub fn approver_names(approvers: &[ApproverDevice]) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    for device in approvers {
        let name = device.name.trim();
        let name = if name.is_empty() {
            match device.kind.as_str() {
                "phone" => "your phone".to_string(),
                "browser" => "a browser you use".to_string(),
                _ => "another computer".to_string(),
            }
        } else {
            name.to_string()
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match names.len() {
        0 => None,
        1 => Some(names.remove(0)),
        2 | 3 => {
            let last = names.pop().unwrap_or_default();
            Some(format!("{} or {last}", names.join(", ")))
        }
        _ => Some(format!(
            "{} or another of your devices",
            names[..3].join(", ")
        )),
    }
}

/// What the waiting card says: where to approve this computer; with only
/// computers that aren't connected, that they have to be first; or, with no
/// approved device left that can, that the recovery code is the way in.
/// Whether a device that is connected shows the request can't be known here,
/// so the copy says what to do when it doesn't. The phones say the same
/// (`waitingCopy` in their `AccountLockState`).
pub fn waiting_copy(approvers: &[ApproverDevice]) -> String {
    let (offline, ready): (Vec<_>, Vec<_>) = approvers.iter().cloned().partition(|d| d.offline);
    if let Some(names) = approver_names(&ready) {
        return format!(
            "Your account has account lock on. Open Halterio on {names} and approve this computer \
             there; it\u{2019}s listed under Account lock. Check that it shows this code. If nothing \
             is waiting there, restart Halterio on it. If you\u{2019}d rather not approve new devices, \
             turn account lock off there instead."
        );
    }
    match approver_names(&offline) {
        Some(names) => format!(
            "Your account has account lock on. {names} can approve this computer, but Halterio \
             isn\u{2019}t connected there now. Open it there, or restart it if it\u{2019}s already open, \
             then approve this computer under Account lock. Check that it shows this code."
        ),
        None => "Your account has account lock on, and none of your devices that could approve \
                 this computer is signed in. Use your recovery code below."
            .to_string(),
    }
}

/// "Pixel 9 wants to join your account".
pub fn join_title(device: &PendingDevice) -> String {
    let name = if device.name.trim().is_empty() {
        "A device"
    } else {
        device.name.trim()
    };
    format!("{name} wants to join your account")
}

/// "Phone · iOS", "Browser · Web", "Cloud computer".
pub fn kind_label(device: &PendingDevice) -> String {
    let kind = match device.kind.as_str() {
        "phone" => "Phone",
        "browser" => "Browser",
        "cloud" => return "Cloud computer".into(),
        _ => "Computer",
    };
    let platform = crate::remote_access::platform_label(&device.platform);
    if platform.is_empty() {
        kind.into()
    } else {
        format!("{kind} \u{b7} {platform}")
    }
}

/// What the lock does, said before it's turned on: which devices stay
/// approved, named (RC-7), so one the person doesn't know is seen before the
/// lock approves it.
pub fn turn_on_copy(devices: &[PendingDevice]) -> String {
    let listed = if devices.is_empty() {
        "This computer stays approved".to_string()
    } else {
        "This computer and the devices below stay approved. Remove any you don\u{2019}t know first"
            .to_string()
    };
    format!(
        "{listed}. After that, a new device can join your account only once one of yours approves it, \
         so a stolen sign-in can\u{2019}t add one."
    )
}

/// What "Reset account lock on this computer" does, said before it does it.
pub const RESET_HERE_COPY: &str = "This computer forgets the account lock it has and goes back to \
     trusting every device of your account, as with the lock off. The lock your account lists comes \
     back here only once you accept it. Your other devices don\u{2019}t change.";

/// The card for a lock the account lists as off and this computer keeps on:
/// its title and copy.
pub const OFF_ELSEWHERE_COPY: (&str, &str) = (
    "Did you turn account lock off?",
    "Your account lists it as off, but this computer can\u{2019}t verify the device that did it: it \
     may have left your account. Only if you turned it off yourself, reset it here too. If you \
     didn\u{2019}t, leave it on: someone else may have tried to.",
);

/// "Pixel 9", "the device": a device's name for copy.
fn display_name(device: &PendingDevice) -> String {
    match device.name.trim() {
        "" => "a device".to_string(),
        name => name.to_string(),
    }
}

/// The card for a lock this computer holds back: its title and copy. The
/// device's name is quoted after fixed text, with when it joined and its
/// code, and a name another device has too is flagged (F3-12). Phones and
/// the web app say the same (mobile-link `account_lock.rs`, web
/// `AccountLockBanner`).
pub fn confirm_copy(lock: &LockToConfirm) -> (String, String) {
    let by = format!("\u{201c}{}\u{201d}", display_name(&lock.by));
    let joined = match lock
        .by
        .added_at
        .and_then(chrono::DateTime::from_timestamp_millis)
    {
        Some(at) => format!(
            " {by} joined your account on {}, code {}.",
            at.with_timezone(&chrono::Local).format("%B %-d, %Y"),
            lock.by.join_code
        ),
        None => format!(" Its code is {}.", lock.by.join_code),
    };
    let clash = if lock.name_clash {
        format!(
            " Another of your devices is also called {by}, so the name alone doesn\u{2019}t say which one this is."
        )
    } else {
        String::new()
    };
    let approves = match lock.approves.len() {
        0 => String::new(),
        1..=4 => format!(" It approves {}.", join_names(&lock.approves)),
        n => format!(
            " It approves {} and {} more.",
            lock.approves[..3].join(", "),
            n - 3
        ),
    };
    (
        format!("Account lock was turned on from {by}"),
        format!(
            "This computer didn\u{2019}t know {by} ({kind}) before, so it keeps working as without the lock \
             until you accept it.{joined}{clash} Accept only if you turned it on there.{approves} If you \
             didn\u{2019}t, leave it, and remove {by} from your account on a device you trust.",
            kind = kind_label(&lock.by).to_lowercase(),
        ),
    )
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// How long a Cloud computer may wait before it gets a toast: the computer
/// that paired it approves it by itself within seconds (the engine's Cloud
/// pairing, and every directory read after), so a toast in that gap only
/// asks the person for something already on its way.
pub const CLOUD_GRACE_MS: i64 = 60_000;

/// What [`take_new_requests`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NewRequests {
    /// Toast these now.
    pub toast: Vec<PendingDevice>,
    /// Look again after this long: a Cloud computer inside its grace.
    pub recheck_in_ms: Option<i64>,
}

/// Devices in `status` that haven't had a toast yet this run (across
/// windows), now marked as having one. A Cloud computer gets one only after
/// it waited [`CLOUD_GRACE_MS`] (from `added_at`, or from when this app first
/// saw it), at `now_ms`; until then `recheck_in_ms` says when to look again.
pub fn take_new_requests(status: &LockStatus, now_ms: i64) -> NewRequests {
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    static FIRST_SEEN: Mutex<Option<std::collections::HashMap<String, i64>>> = Mutex::new(None);
    let mut found = NewRequests::default();
    if !status.enabled || !status.approved {
        return found;
    }
    let mut seen = SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let seen = seen.get_or_insert_with(HashSet::new);
    let mut first_seen = FIRST_SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let first_seen = first_seen.get_or_insert_with(Default::default);
    for d in &status.pending {
        let key = format!("{}:{}", d.device_id, d.join_code);
        if seen.contains(&key) {
            continue;
        }
        if d.kind == "cloud" {
            let since = *first_seen.entry(key.clone()).or_insert(now_ms);
            let since = d.added_at.map_or(since, |at| at.min(since));
            let left = since + CLOUD_GRACE_MS - now_ms;
            if left > 0 {
                found.recheck_in_ms = Some(found.recheck_in_ms.map_or(left, |r| r.min(left)));
                continue;
            }
        }
        seen.insert(key);
        found.toast.push(d.clone());
    }
    found
}

/// Once per run: true the first time.
pub(crate) fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

/// This computer just went from waiting to approved (or the other way):
/// `Some(true)` to say so once.
pub fn approval_changed(before: Option<&LockStatus>, after: &LockStatus) -> Option<bool> {
    let was = before.filter(|s| s.available && s.enabled)?;
    if !after.available || !after.enabled || was.approved == after.approved {
        return None;
    }
    Some(after.approved)
}

/// "Approve this sign-in on another device" was toasted.
pub(crate) static WAIT_TOASTED: AtomicBool = AtomicBool::new(false);
/// "Account lock was turned on from …" was toasted.
pub(crate) static CONFIRM_TOASTED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(id: &str) -> PendingDevice {
        PendingDevice {
            device_id: id.into(),
            name: "Pixel 9".into(),
            kind: "phone".into(),
            platform: "android".into(),
            join_code: "4821-0937-5512-6630".into(),
            added_at: None,
        }
    }

    fn status() -> LockStatus {
        LockStatus {
            available: true,
            device_id: "mac-1".into(),
            ..LockStatus::default()
        }
    }

    #[test]
    fn the_view_follows_the_status() {
        assert_eq!(lock_view(None), LockView::Hidden);
        assert_eq!(lock_view(Some(&LockStatus::default())), LockView::Hidden);
        assert_eq!(lock_view(Some(&status())), LockView::Off);
        // Off asks for nothing, whatever an engine says: one up to
        // 0.13.0 sends an `offer`.
        let offered: LockStatus = serde_json::from_value(serde_json::json!({
            "available": true, "offer": "new", "devices": 1,
        }))
        .unwrap();
        assert_eq!(lock_view(Some(&offered)), LockView::Off);
        assert!(!needs_attention(&LockView::Off));
        let held = LockToConfirm {
            by: pending("intruder"),
            sig: "sig".into(),
            approves: vec!["Pixel 9".into()],
            name_clash: false,
        };
        let asked = LockStatus {
            confirm: Some(held.clone()),
            ..status()
        };
        assert_eq!(lock_view(Some(&asked)), LockView::Confirm { lock: held });
        assert!(needs_attention(&lock_view(Some(&asked))));
        // Off on the account, on here: approved or not, only a reset helps.
        for approved in [true, false] {
            let kept: LockStatus = serde_json::from_value(serde_json::json!({
                "available": true, "enabled": true, "approved": approved,
                "refused": "its signer isn't on the account", "offRefused": true,
            }))
            .unwrap();
            assert_eq!(lock_view(Some(&kept)), LockView::OffElsewhere);
            assert!(needs_attention(&LockView::OffElsewhere));
        }
        let waiting = LockStatus {
            enabled: true,
            join_code: Some("1111-2222-3333-4444".into()),
            ..status()
        };
        assert_eq!(
            lock_view(Some(&waiting)),
            LockView::Waiting {
                code: "1111-2222-3333-4444".into()
            }
        );
        let on = LockStatus {
            enabled: true,
            approved: true,
            pending: vec![pending("pixel")],
            ..status()
        };
        assert_eq!(
            lock_view(Some(&on)),
            LockView::On {
                pending: vec![pending("pixel")]
            }
        );
    }

    #[test]
    fn copy_is_sentence_case_with_curly_apostrophes() {
        assert_eq!(
            join_title(&pending("p")),
            "Pixel 9 wants to join your account"
        );
        let unnamed = PendingDevice {
            name: " ".into(),
            ..pending("p")
        };
        assert_eq!(join_title(&unnamed), "A device wants to join your account");
        assert_eq!(kind_label(&pending("p")), "Phone \u{b7} Android");
        let cloud = PendingDevice {
            kind: "cloud".into(),
            ..pending("c")
        };
        assert_eq!(kind_label(&cloud), "Cloud computer");
        assert!(turn_on_copy(&[pending("p")]).starts_with("This computer and the devices below"));
        assert!(turn_on_copy(&[]).starts_with("This computer stays approved."));
        assert!(turn_on_copy(&[]).contains("can\u{2019}t"));
        assert!(!turn_on_copy(&[pending("p")]).contains('\''));
        let (title, body) = confirm_copy(&LockToConfirm {
            by: pending("intruder"),
            sig: String::new(),
            approves: vec!["Pixel 9".into(), "Mac mini".into()],
            name_clash: false,
        });
        assert_eq!(title, "Account lock was turned on from \u{201c}Pixel 9\u{201d}");
        assert!(body.contains("(phone \u{b7} android)"), "{body}");
        assert!(body.contains("It approves Pixel 9 and Mac mini."), "{body}");
        assert!(body.contains(&format!("Its code is {}.", pending("intruder").join_code)), "{body}");
        assert!(!body.contains("also called"));
        assert!(!body.contains('\''));
        // F3-12: when it joined, and a name another device has too.
        let (_, body) = confirm_copy(&LockToConfirm {
            by: PendingDevice {
                added_at: Some(1_764_892_800_000),
                ..pending("intruder")
            },
            sig: String::new(),
            approves: Vec::new(),
            name_clash: true,
        });
        assert!(body.contains("\u{201c}Pixel 9\u{201d} joined your account on"), "{body}");
        assert!(body.contains("Another of your devices is also called \u{201c}Pixel 9\u{201d}"), "{body}");
    }

    fn approver(name: &str, kind: &str) -> ApproverDevice {
        ApproverDevice {
            device_id: format!("{name}-{kind}"),
            name: name.into(),
            kind: kind.into(),
            platform: String::new(),
            offline: false,
        }
    }

    #[test]
    fn the_waiting_card_doesnt_send_the_person_to_a_computer_that_shows_nothing() {
        let off = ApproverDevice {
            offline: true,
            ..approver("Laptop", "computer")
        };
        // Another device can show it: the disconnected one isn't named.
        let copy = waiting_copy(&[off.clone(), approver("Pixel 9", "phone")]);
        assert!(copy.contains("Open Halterio on Pixel 9 and"), "{copy}");
        assert!(!copy.contains("Laptop"), "{copy}");
        assert!(copy.contains("If nothing is waiting there, restart Halterio on it."));
        // Only that one: what to do there first.
        let copy = waiting_copy(&[off]);
        assert!(!copy.contains("Open Halterio on Laptop"), "{copy}");
        assert!(copy.contains(
            "Laptop can approve this computer, but Halterio isn\u{2019}t connected there now"
        ));
        assert!(copy.contains("restart it"), "{copy}");
    }

    #[test]
    fn the_waiting_card_names_where_to_approve() {
        assert_eq!(approver_names(&[]), None);
        assert_eq!(
            approver_names(&[approver("MacBook Pro", "computer")]).as_deref(),
            Some("MacBook Pro")
        );
        assert_eq!(
            approver_names(&[
                approver("MacBook Pro", "computer"),
                approver("Pixel 9", "phone")
            ])
            .as_deref(),
            Some("MacBook Pro or Pixel 9")
        );
        assert_eq!(
            approver_names(&[
                approver("A", "computer"),
                approver("B", "phone"),
                approver("", "browser"),
                approver("D", "computer"),
            ])
            .as_deref(),
            Some("A, B, a browser you use or another of your devices")
        );
        assert!(waiting_copy(&[approver("Pixel 9", "phone")]).contains("Open Halterio on Pixel 9"));
        assert!(waiting_copy(&[]).contains("recovery code"));
        assert!(!waiting_copy(&[]).contains('\''));
    }

    #[test]
    fn attention_and_approval_changes() {
        let waiting = LockStatus {
            enabled: true,
            ..status()
        };
        assert!(needs_attention(&lock_view(Some(&waiting))));
        let on = LockStatus {
            approved: true,
            ..waiting.clone()
        };
        assert!(!needs_attention(&lock_view(Some(&on))));
        let asked = LockStatus {
            pending: vec![pending("p")],
            ..on.clone()
        };
        assert!(needs_attention(&lock_view(Some(&asked))));
        assert_eq!(approval_changed(Some(&waiting), &on), Some(true));
        assert_eq!(approval_changed(Some(&on), &waiting), Some(false));
        assert_eq!(approval_changed(Some(&on), &asked), None);
        assert_eq!(approval_changed(None, &on), None);
        // Turning the lock on here approves this computer: nothing to announce.
        assert_eq!(approval_changed(Some(&status()), &on), None);
    }

    #[test]
    fn a_request_is_toasted_once_and_only_on_an_approved_computer() {
        let mut on = LockStatus {
            enabled: true,
            approved: true,
            pending: vec![pending("toast-a")],
            ..status()
        };
        assert_eq!(take_new_requests(&on, 0).toast.len(), 1);
        assert!(take_new_requests(&on, 0).toast.is_empty());
        on.pending.push(pending("toast-b"));
        assert_eq!(take_new_requests(&on, 0).toast[0].device_id, "toast-b");
        let waiting = LockStatus {
            approved: false,
            pending: vec![pending("toast-c")],
            ..on
        };
        assert!(take_new_requests(&waiting, 0).toast.is_empty());
    }

    #[test]
    fn a_cloud_computer_is_toasted_only_after_its_grace() {
        let now = 1_000_000;
        let cloud = PendingDevice {
            kind: "cloud".into(),
            name: "Cloud computer".into(),
            added_at: Some(now - 1_000),
            ..pending("toast-cloud")
        };
        let on = LockStatus {
            enabled: true,
            approved: true,
            pending: vec![cloud.clone()],
            ..status()
        };
        // Its pairing approves it within seconds: no toast yet, a look later.
        let early = take_new_requests(&on, now);
        assert!(early.toast.is_empty());
        assert_eq!(early.recheck_in_ms, Some(CLOUD_GRACE_MS - 1_000));
        // Still waiting after the grace: the person is asked once.
        let late = take_new_requests(&on, now + CLOUD_GRACE_MS);
        assert_eq!(late.toast, vec![cloud.clone()]);
        assert_eq!(late.recheck_in_ms, None);
        let again = take_new_requests(&on, now + 2 * CLOUD_GRACE_MS);
        assert!(again.toast.is_empty());
        // No `added_at`: the grace runs from when this app first saw it.
        let unstamped = PendingDevice {
            added_at: None,
            device_id: "toast-cloud-2".into(),
            ..cloud
        };
        let unstamped = LockStatus {
            pending: vec![unstamped],
            ..on
        };
        let first = take_new_requests(&unstamped, now);
        assert_eq!(first.recheck_in_ms, Some(CLOUD_GRACE_MS));
        let before = take_new_requests(&unstamped, now + CLOUD_GRACE_MS - 1);
        assert!(before.toast.is_empty());
        let after = take_new_requests(&unstamped, now + CLOUD_GRACE_MS);
        assert_eq!(after.toast.len(), 1);
    }
}
