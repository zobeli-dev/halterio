//! How agents use Cloud, on a signed-in phone (docs/design/cloud-providers.md
//! §5): Halterio sets no limit on Cloud machines. There is the person's own
//! maximum for what agents run, when to warn, and when idle machines stop and
//! stopped sandboxes go. The edge keeps it, one per person and organization,
//! and says it in `use` of its Cloud answers; an older edge has no `use`, and
//! its `limit` still counts.
//!
//! The words are the desktop's (`crates/ui/src/settings/cloud/agent_use.rs`)
//! and the web's, made here once for both apps.

use halterio_proto::{AGENT_MAXIMUM, CloudUse, CloudUseField};
use serde::Deserialize as _;
use serde_json::Value;

use crate::account::{Account, endpoint, http, send};
use crate::{LinkError, on_runtime};

/// One thing the person can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum CloudUseSetting {
    /// Most machines agents may run at once.
    MaxRunning,
    /// Warn from this many machines running.
    WarnAt,
    /// Minutes until an idle Cloud computer stops.
    ComputerIdle,
    /// Minutes until an idle sandbox or session machine stops.
    SandboxIdle,
    /// Days until a stopped sandbox is deleted.
    DeleteStopped,
}

impl CloudUseSetting {
    fn field(self) -> CloudUseField {
        match self {
            Self::MaxRunning => CloudUseField::MaxRunning,
            Self::WarnAt => CloudUseField::WarnAt,
            Self::ComputerIdle => CloudUseField::ComputerIdleMinutes,
            Self::SandboxIdle => CloudUseField::SandboxIdleMinutes,
            Self::DeleteStopped => CloudUseField::DeleteStoppedDays,
        }
    }
}

/// The setting, and what the edge says beside it. None in a number: no
/// maximum, or never.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudAgentUse {
    pub max_running: Option<u32>,
    pub warn_at: Option<u32>,
    pub computer_idle_minutes: Option<u32>,
    pub sandbox_idle_minutes: Option<u32>,
    pub delete_stopped_days: Option<u32>,
    /// Every machine that may be billed as running, in every account
    /// connected.
    pub running: u32,
    /// The edge's sentence, from `warn_at` machines on.
    pub warning: Option<String>,
    /// What "never" can't promise at a provider the person connected.
    pub note: Option<String>,
}

impl From<CloudUse> for CloudAgentUse {
    fn from(set: CloudUse) -> Self {
        let said =
            |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        Self {
            max_running: set.max_running,
            warn_at: set.warn_at,
            computer_idle_minutes: set.computer_idle_minutes,
            sandbox_idle_minutes: set.sandbox_idle_minutes,
            delete_stopped_days: set.delete_stopped_days,
            running: set.running.unwrap_or(0),
            warning: said(set.warning),
            note: said(set.note),
        }
    }
}

impl CloudAgentUse {
    fn slot(&mut self, setting: CloudUseSetting) -> &mut Option<u32> {
        match setting {
            CloudUseSetting::MaxRunning => &mut self.max_running,
            CloudUseSetting::WarnAt => &mut self.warn_at,
            CloudUseSetting::ComputerIdle => &mut self.computer_idle_minutes,
            CloudUseSetting::SandboxIdle => &mut self.sandbox_idle_minutes,
            CloudUseSetting::DeleteStopped => &mut self.delete_stopped_days,
        }
    }
}

/// `use` of one of the edge's Cloud answers (`GET …/computers`,
/// `…/sandboxes`). None from an older edge: no such setting, no warning, and
/// its own limits.
pub(crate) fn use_of(answer: &Value) -> Option<CloudAgentUse> {
    let set = answer.get("use").filter(|set| set.is_object())?;
    match CloudUse::deserialize(set) {
        Ok(set) => Some(set.into()),
        Err(err) => {
            tracing::warn!(error = %err, "account: how agents use Cloud couldn't be read");
            None
        }
    }
}

/// [`CloudAgentUse`] of an answer's JSON (`Account::cloud_computers`).
#[uniffi::export]
pub fn read_cloud_use(json: String) -> Option<CloudAgentUse> {
    use_of(&serde_json::from_str(&json).ok()?)
}

/// `set` with one thing changed: what the screen shows until the edge
/// answers.
#[uniffi::export]
pub fn cloud_use_with(
    set: CloudAgentUse,
    setting: CloudUseSetting,
    value: Option<u32>,
) -> CloudAgentUse {
    let mut set = set;
    *set.slot(setting) = value;
    set
}

// ── Words ───────────────────────────────────────────────────────────────────

/// What can be picked for a setting.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudUseChoice {
    /// None: never.
    pub value: Option<u32>,
    /// "After 30 minutes", "Never".
    pub label: String,
}

/// A setting that is picked from a list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudUseRow {
    pub setting: CloudUseSetting,
    pub title: String,
    /// What it does as it is set now.
    pub detail: String,
    pub value: Option<u32>,
    /// `value`'s label.
    pub label: String,
    /// "Never" last.
    pub choices: Vec<CloudUseChoice>,
}

/// "How agents use Cloud" as both apps draw it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudUsePage {
    /// On the row that opens it: "As many as they need", "At most 4 at once".
    pub summary: String,
    pub many_title: String,
    pub many_detail: String,
    /// "At most 4 at once"; "At most…" while there is no maximum.
    pub most_title: String,
    pub most_detail: String,
    pub rows: Vec<CloudUseRow>,
}

const MANY: &str = "As many as they need";

fn plural(n: u32, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

/// "45 minutes", "2 hours", "1 hour 30 minutes".
fn minutes_text(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, rest) => plural(rest, "minute"),
        (hours, 0) => plural(hours, "hour"),
        (hours, rest) => format!("{} {}", plural(hours, "hour"), plural(rest, "minute")),
    }
}

fn row(setting: CloudUseSetting, value: Option<u32>) -> Option<CloudUseRow> {
    const IDLE: &[u32] = &[5, 15, 30, 60, 120, 240, 1440];
    // The numbers offered, the title, what it does, and what never does.
    let (offered, title, does, never): (&[u32], _, _, _) = match setting {
        CloudUseSetting::MaxRunning => return None,
        CloudUseSetting::WarnAt => (
            &[2, 3, 5, 8, 12, 16, 50],
            "Warn me when many run",
            "Counts every machine that runs in your cloud provider accounts. A warning stops nothing.",
            "However many machines run, nothing says so.",
        ),
        CloudUseSetting::ComputerIdle => (
            IDLE,
            "Stop idle Cloud computers",
            "One starts again when you need it.",
            "They run, and your provider bills you, until you stop them.",
        ),
        CloudUseSetting::SandboxIdle => (
            IDLE,
            "Stop idle sandboxes",
            "Also the machines of Cloud sessions. One starts again when an agent needs it.",
            "They and the machines of Cloud sessions run, and your provider bills you, until you stop them.",
        ),
        CloudUseSetting::DeleteStopped => (
            &[1, 3, 7, 14, 30, 90, 365],
            "Delete stopped sandboxes",
            "Their build caches go with them. The sessions’ files aren’t affected.",
            "Halterio keeps them until you or their session deletes them. Your provider may delete them sooner.",
        ),
    };
    let label = |value: Option<u32>| match (value, setting) {
        (None, _) => "Never".to_string(),
        (Some(n), CloudUseSetting::DeleteStopped) => format!("After {}", plural(n, "day")),
        (Some(n), CloudUseSetting::ComputerIdle | CloudUseSetting::SandboxIdle) => {
            format!("After {}", minutes_text(n))
        }
        (Some(n), _) => format!("From {}", plural(n, "machine")),
    };
    // A number set in another app is among them.
    let mut numbers = offered.to_vec();
    if let Some(value) = value
        && !numbers.contains(&value)
    {
        numbers.push(value);
        numbers.sort_unstable();
    }
    Some(CloudUseRow {
        setting,
        title: title.into(),
        detail: if value.is_some() { does } else { never }.into(),
        value,
        label: label(value),
        choices: numbers
            .into_iter()
            .map(Some)
            .chain([None])
            .map(|value| CloudUseChoice {
                value,
                label: label(value),
            })
            .collect(),
    })
}

#[uniffi::export]
pub fn cloud_use_page(set: CloudAgentUse) -> CloudUsePage {
    let most = set.max_running.map(|n| format!("At most {n} at once"));
    CloudUsePage {
        summary: most.clone().unwrap_or_else(|| MANY.into()),
        many_title: MANY.into(),
        many_detail: "Agents start the sandboxes their work asks for. Your cloud provider bills you for each one.".into(),
        most_title: most.unwrap_or_else(|| "At most…".into()),
        most_detail: "Counts sandboxes and the machines of Cloud sessions, not the Cloud computers you add. At the maximum an idle one makes room. One at work is never stopped.".into(),
        rows: [
            row(CloudUseSetting::WarnAt, set.warn_at),
            row(CloudUseSetting::ComputerIdle, set.computer_idle_minutes),
            row(CloudUseSetting::SandboxIdle, set.sandbox_idle_minutes),
            row(CloudUseSetting::DeleteStopped, set.delete_stopped_days),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

/// Under a Cloud computer: whether it stops by itself. `set` none: an older
/// edge, where every one does.
#[uniffi::export]
pub fn cloud_computer_idle_text(set: Option<CloudAgentUse>) -> String {
    match set {
        Some(set) if set.computer_idle_minutes.is_none() => "It runs until you stop it.",
        _ => "It stops by itself after a while with nothing running. Start it again from here or from Computers.",
    }
    .into()
}

/// What "At most" starts at when it is picked first.
#[uniffi::export]
pub fn cloud_first_maximum() -> u32 {
    4
}

/// The typed maximum; none for one the edge wouldn't take.
#[uniffi::export]
pub fn parse_cloud_maximum(typed: String) -> Option<u32> {
    typed
        .trim()
        .parse()
        .ok()
        .filter(|most| CloudUseField::MaxRunning.allows(*most))
}

/// Said beside a number that can't be.
#[uniffi::export]
pub fn cloud_maximum_bounds_text() -> String {
    let (least, most) = CloudUseField::MaxRunning.bounds();
    format!("Choose a number from {least} to {most}.")
}

/// The edge's sentences name the Cloud page of the desktop's Settings; on a
/// phone the setting is on Computers.
pub(crate) fn on_the_phone(text: &str) -> String {
    text.replace("on the Cloud page of Settings", "under Computers")
}

/// A sandbox didn't start: agents run as many machines as the person lets
/// them. `None` for any other refusal.
pub(crate) fn agent_maximum_text(body: &Value) -> Option<String> {
    if body["code"] != AGENT_MAXIMUM && body["error"] != AGENT_MAXIMUM {
        return None;
    }
    let said = body["message"].as_str().map_or("", str::trim);
    if !said.is_empty() && !said.contains("Settings →") {
        return Some(on_the_phone(said));
    }
    Some(cloud_agent_maximum_text(
        body["maximum"].as_u64().and_then(|n| u32::try_from(n).ok()),
    ))
}

/// The same sentence made here: for an edge that says none, and the demo.
#[uniffi::export]
pub fn cloud_agent_maximum_text(maximum: Option<u32>) -> String {
    let most = match maximum {
        Some(1) => "Agents may run 1 machine at once, and it is busy.".to_string(),
        Some(most) => format!("Agents may run {most} machines at once, and all of them are busy."),
        None => "Agents already run as many machines as you let them.".into(),
    };
    format!("{most} That is your own setting: How agents use Cloud, under Computers.")
}

// ── The edge ────────────────────────────────────────────────────────────────

/// The edge's answer to a change: the setting alone. What it said of the
/// machines that run stays until they are read again, the warning only while
/// the new number still asks for it.
fn changed(was: CloudAgentUse, answer: &Value) -> Option<CloudAgentUse> {
    // The setting itself, or in `use` as the lists have it.
    let set: CloudAgentUse = match use_of(answer) {
        Some(set) => set,
        None => CloudUse::deserialize(answer.is_object().then_some(answer)?)
            .ok()?
            .into(),
    };
    let warned = set.warn_at.is_some_and(|at| was.running >= at);
    Some(CloudAgentUse {
        running: was.running,
        warning: was.warning.filter(|_| warned),
        note: was.note,
        ..set
    })
}

#[uniffi::export]
impl Account {
    /// Change one thing about how agents use Cloud (`PUT /cloud/{org}/use`),
    /// with the person's own sign-in. `was` is what the app had from the
    /// edge; it comes back changed.
    pub async fn set_cloud_use(
        &self,
        was: CloudAgentUse,
        setting: CloudUseSetting,
        value: Option<u32>,
    ) -> Result<CloudAgentUse, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let field = setting.field();
            let body =
                halterio_proto::cloud_use_change(&serde_json::json!({ field.as_str(): value }))
                    .map_err(|_| {
                        let (least, most) = field.bounds();
                        LinkError::Failed {
                            message: format!("Choose a number from {least} to {most}."),
                        }
                    })?;
            let token = inner.bearer().await?;
            let url = endpoint(&inner.edge_url, &format!("cloud/{}/use", inner.org_id));
            let answer = send(http().put(url).bearer_auth(token).json(&body)).await?;
            changed(was, &answer).ok_or_else(|| LinkError::Failed {
                message: "Halterio answered without the setting. Try again.".into(),
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_cloud::tests::edge;
    use serde_json::json;

    const WARNING: &str =
        "9 machines are running in your Boat account. Boat bills you for each one.";

    fn set(value: Value) -> CloudAgentUse {
        use_of(&json!({ "use": value })).unwrap()
    }

    #[test]
    fn an_answer_without_use_is_an_older_edge() {
        assert_eq!(
            read_cloud_use(json!({ "computers": [], "limit": 4 }).to_string()),
            None
        );
        assert_eq!(read_cloud_use("{}".into()), None);
        assert_eq!(read_cloud_use("no".into()), None);
        let read = read_cloud_use(
            json!({ "limit": 1000, "use": { "maxRunning": 4, "warnAt": null, "running": 9, "warning": WARNING, "note": " " } })
                .to_string(),
        )
        .unwrap();
        assert_eq!((read.max_running, read.warn_at), (Some(4), None));
        assert_eq!(read.sandbox_idle_minutes, Some(15), "left out: its default");
        assert_eq!((read.running, read.warning.as_deref()), (9, Some(WARNING)));
        assert_eq!(read.note, None);
    }

    #[test]
    fn the_page_reads_as_it_is_set() {
        let page = cloud_use_page(set(json!({})));
        assert_eq!(page.summary, "As many as they need");
        assert_eq!(page.most_title, "At most…");
        let labels: Vec<_> = page
            .rows
            .iter()
            .map(|r| (r.title.as_str(), r.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                ("Warn me when many run", "From 8 machines"),
                ("Stop idle Cloud computers", "After 30 minutes"),
                ("Stop idle sandboxes", "After 15 minutes"),
                ("Delete stopped sandboxes", "After 7 days"),
            ]
        );
        let page = cloud_use_page(set(json!({
            "maxRunning": 3, "warnAt": 1, "computerIdleMinutes": null, "sandboxIdleMinutes": 90, "deleteStoppedDays": 1
        })));
        assert_eq!(page.summary, "At most 3 at once");
        assert_eq!(page.most_title, page.summary);
        assert_eq!(page.rows[0].label, "From 1 machine");
        assert_eq!(page.rows[1].label, "Never");
        assert!(page.rows[1].detail.ends_with("until you stop them."));
        let computer = |minutes: Value| {
            cloud_computer_idle_text(Some(set(json!({ "computerIdleMinutes": minutes }))))
        };
        assert_eq!(computer(Value::Null), "It runs until you stop it.");
        assert_eq!(computer(json!(60)), cloud_computer_idle_text(None));
        // Boat, for one, deletes a stopped machine after 14 days.
        let kept = cloud_use_page(set(json!({ "deleteStoppedDays": null })));
        assert!(
            kept.rows[3]
                .detail
                .ends_with("Your provider may delete them sooner.")
        );
        // A number set elsewhere is among the choices, in its place; never is
        // the last.
        let idle = &page.rows[2].choices;
        assert_eq!(idle[4].label, "After 1 hour 30 minutes");
        assert_eq!(idle[4].value, page.rows[2].value);
        assert_eq!(idle.last().unwrap().value, None);
        assert_eq!(page.rows[3].label, "After 1 day");
        for row in &page.rows {
            for choice in row.choices.iter().filter_map(|c| c.value) {
                assert!(row.setting.field().allows(choice));
            }
        }
    }

    #[test]
    fn a_maximum_is_a_number_the_edge_takes() {
        assert_eq!(parse_cloud_maximum(" 12 ".into()), Some(12));
        for typed in ["", "0", "1001", "four", "-1", "1.5"] {
            assert_eq!(parse_cloud_maximum(typed.into()), None, "{typed}");
        }
        assert_eq!(
            cloud_maximum_bounds_text(),
            "Choose a number from 1 to 1000."
        );
        assert!(parse_cloud_maximum(cloud_first_maximum().to_string()).is_some());
    }

    #[test]
    fn the_persons_own_maximum_is_said_where_the_phone_has_it() {
        let said = "Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.";
        let mut body = json!({ "error": "sandbox_limit", "code": "agent_maximum", "maximum": 4, "message": said });
        let phone = "Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, under Computers.";
        assert_eq!(agent_maximum_text(&body).as_deref(), Some(phone));
        body["message"] = Value::Null;
        assert_eq!(agent_maximum_text(&body).as_deref(), Some(phone));
        // An older edge's own cap isn't the person's.
        body["code"] = Value::Null;
        assert_eq!(agent_maximum_text(&body), None);
        assert!(cloud_agent_maximum_text(Some(1)).starts_with("Agents may run 1 machine at once"));
    }

    #[test]
    fn a_change_keeps_what_runs_until_it_is_read_again() {
        let was =
            set(json!({ "warnAt": 8, "running": 9, "warning": WARNING, "note": "Boat stops." }));
        let after = |answer: Value| changed(was.clone(), &answer).unwrap();
        let more = after(json!({ "maxRunning": 6, "warnAt": 8 }));
        assert_eq!((more.max_running, more.running), (Some(6), 9));
        assert_eq!(more.warning.as_deref(), Some(WARNING));
        assert_eq!(more.note.as_deref(), Some("Boat stops."));
        // The new number doesn't ask for a warning.
        assert_eq!(after(json!({ "warnAt": 12 })).warning, None);
        assert_eq!(after(json!({ "warnAt": null })).warning, None);
        assert_eq!(changed(was.clone(), &Value::Null), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_person_changes_it_at_the_edge() {
        let (url, seen) = edge(|line| match line {
            "PUT /cloud/org_1/use" => (200, r#"{"maxRunning":6,"warnAt":8,"computerIdleMinutes":null,"sandboxIdleMinutes":15,"deleteStoppedDays":7}"#.into()),
            _ => (404, "{}".into()),
        })
        .await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let was = set(json!({ "running": 2 }));
        let now = account
            .set_cloud_use(was.clone(), CloudUseSetting::MaxRunning, Some(6))
            .await
            .unwrap();
        assert_eq!((now.max_running, now.running), (Some(6), 2));
        assert_eq!(now.computer_idle_minutes, None);
        // One the edge wouldn't take isn't sent.
        match account
            .set_cloud_use(was, CloudUseSetting::SandboxIdle, Some(1))
            .await
        {
            Err(LinkError::Failed { message }) => {
                assert_eq!(message, "Choose a number from 5 to 1440.");
            }
            other => panic!("expected it kept back, got {other:?}"),
        }
        assert_eq!(*seen.lock().unwrap(), ["PUT /cloud/org_1/use"]);
    }
}
