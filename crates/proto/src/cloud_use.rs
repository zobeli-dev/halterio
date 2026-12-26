//! How the person wants their agents to use Cloud
//! (docs/design/cloud-providers.md §5). Halterio sets no limit on machines:
//! it is the person's account and their bill. There is a warning, and this
//! setting, one per person and organization, which the edge keeps.

use serde::{Deserialize, Serialize};

/// The setting, and what the edge says beside it. An answer without it is an
/// older edge, whose `limit` still counts.
///
/// A field the edge leaves out has its default; `null` is "no maximum" or
/// "never".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloudUse {
    /// Most machines agents may run at once: sandboxes and session machines,
    /// never the Cloud computers a person adds. `None`: no maximum.
    pub max_running: Option<u32>,
    /// Warn from this many machines running. `None`: never.
    pub warn_at: Option<u32>,
    /// Stop a Cloud computer after this long idle. `None`: never.
    pub computer_idle_minutes: Option<u32>,
    /// The same for sandboxes and session machines.
    pub sandbox_idle_minutes: Option<u32>,
    /// Delete a stopped sandbox after this long. `None`: never.
    pub delete_stopped_days: Option<u32>,
    /// New Cloud computers start with what the person's account at the
    /// provider holds: the agents they signed in to there, their GitHub,
    /// their secrets. `None`: no connected provider has any to give, or an
    /// edge that doesn't know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_sign_ins: Option<bool>,
    /// Machines that may be billed as running now, in every connected
    /// account. Not part of the setting; a change's answer may leave it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<u32>,
    /// The edge's sentence, while `running` is at `warn_at` or more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// What the setting can't promise at a provider the person connected
    /// ("never" where every machine stops after a while), in the edge's
    /// words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Default for CloudUse {
    fn default() -> Self {
        Self {
            max_running: None,
            warn_at: Some(8),
            computer_idle_minutes: Some(30),
            sandbox_idle_minutes: Some(15),
            delete_stopped_days: Some(7),
            provider_sign_ins: None,
            running: None,
            warning: None,
            note: None,
        }
    }
}

impl CloudUse {
    pub fn get(&self, field: CloudUseField) -> Option<u32> {
        match field {
            CloudUseField::MaxRunning => self.max_running,
            CloudUseField::WarnAt => self.warn_at,
            CloudUseField::ComputerIdleMinutes => self.computer_idle_minutes,
            CloudUseField::SandboxIdleMinutes => self.sandbox_idle_minutes,
            CloudUseField::DeleteStoppedDays => self.delete_stopped_days,
        }
    }

    pub fn set(&mut self, field: CloudUseField, value: Option<u32>) {
        *match field {
            CloudUseField::MaxRunning => &mut self.max_running,
            CloudUseField::WarnAt => &mut self.warn_at,
            CloudUseField::ComputerIdleMinutes => &mut self.computer_idle_minutes,
            CloudUseField::SandboxIdleMinutes => &mut self.sandbox_idle_minutes,
            CloudUseField::DeleteStoppedDays => &mut self.delete_stopped_days,
        } = value;
    }

    /// The edge's warning, when there is one to show.
    pub fn warning(&self) -> Option<&str> {
        self.warning
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }
}

/// One thing the person can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloudUseField {
    MaxRunning,
    WarnAt,
    ComputerIdleMinutes,
    SandboxIdleMinutes,
    DeleteStoppedDays,
}

impl CloudUseField {
    pub const ALL: [Self; 5] = [
        Self::MaxRunning,
        Self::WarnAt,
        Self::ComputerIdleMinutes,
        Self::SandboxIdleMinutes,
        Self::DeleteStoppedDays,
    ];

    /// Its name in `PUT /use` and `SetCloudUse`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaxRunning => "maxRunning",
            Self::WarnAt => "warnAt",
            Self::ComputerIdleMinutes => "computerIdleMinutes",
            Self::SandboxIdleMinutes => "sandboxIdleMinutes",
            Self::DeleteStoppedDays => "deleteStoppedDays",
        }
    }

    /// The smallest and largest number it takes, as the edge checks it.
    pub fn bounds(self) -> (u32, u32) {
        match self {
            Self::MaxRunning | Self::WarnAt => (1, 1000),
            Self::ComputerIdleMinutes | Self::SandboxIdleMinutes => (5, 1440),
            Self::DeleteStoppedDays => (1, 365),
        }
    }

    pub fn allows(self, value: u32) -> bool {
        let (least, most) = self.bounds();
        (least..=most).contains(&value)
    }
}

/// [`CloudUse::provider_sign_ins`] in `PUT /use` and `SetCloudUse`: the one
/// field that is no number.
pub const PROVIDER_SIGN_INS: &str = "providerSignIns";

/// The body of `PUT /use` for a change: only the fields of the setting, each
/// a number in its bounds or `null` ([`PROVIDER_SIGN_INS`] a yes or no). An
/// error names the field.
pub fn cloud_use_change(change: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut body = serde_json::Map::new();
    for field in CloudUseField::ALL {
        let Some(value) = change.get(field.as_str()) else {
            continue;
        };
        let fits = value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .is_some_and(|n| field.allows(n));
        if !value.is_null() && !fits {
            let (least, most) = field.bounds();
            return Err(format!(
                "{} is a number from {least} to {most}, or null",
                field.as_str()
            ));
        }
        body.insert(field.as_str().into(), value.clone());
    }
    if let Some(value) = change.get(PROVIDER_SIGN_INS) {
        if !value.is_boolean() {
            return Err(format!("{PROVIDER_SIGN_INS} is true or false"));
        }
        body.insert(PROVIDER_SIGN_INS.into(), value.clone());
    }
    if body.is_empty() {
        return Err("nothing to change".into());
    }
    Ok(body.into())
}

/// What an edge without limits says in the lists' `limit` and `sessionLimit`,
/// which older apps can't do without.
pub const NO_LIMIT: u32 = 1000;

/// An older edge's own limit. `None` for [`NO_LIMIT`]: a background service
/// from before the setting drops the setting from the edge's answer, and
/// this number is all that reaches a newer app.
pub fn older_limit(limit: u32) -> Option<u32> {
    (limit < NO_LIMIT).then_some(limit)
}

/// The edge's `code` beside its 409 when agents run as many machines as the
/// person lets them (its `error` is `sandbox_limit`, which released engines
/// know).
pub const AGENT_MAXIMUM: &str = "agent_maximum";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn null_is_never_and_a_missing_field_its_default() {
        let set: CloudUse = serde_json::from_value(json!({
            "maxRunning": 4, "warnAt": null, "computerIdleMinutes": 60,
            "sandboxIdleMinutes": null, "running": 9,
            "warning": "9 machines are running in your Boat account. Boat bills you for each one."
        }))
        .unwrap();
        assert_eq!((set.max_running, set.warn_at), (Some(4), None));
        assert_eq!(set.sandbox_idle_minutes, None);
        assert_eq!(set.delete_stopped_days, Some(7), "left out: its default");
        assert_eq!(set.running, Some(9));
        assert!(set.warning().is_some());

        // "Never" is said, not left out.
        let wire = serde_json::to_value(CloudUse::default()).unwrap();
        assert_eq!(
            wire,
            json!({"maxRunning": null, "warnAt": 8, "computerIdleMinutes": 30,
                "sandboxIdleMinutes": 15, "deleteStoppedDays": 7})
        );
    }

    #[test]
    fn a_change_is_checked_against_the_bounds_and_names_the_field() {
        assert_eq!(
            cloud_use_change(&json!({"maxRunning": null, "warnAt": 1000, "running": 3, "x": 1})),
            Ok(json!({"maxRunning": null, "warnAt": 1000}))
        );
        assert_eq!(
            cloud_use_change(&json!({"providerSignIns": false})),
            Ok(json!({"providerSignIns": false}))
        );
        for (field, bad) in [
            ("providerSignIns", json!(null)),
            ("maxRunning", json!(0)),
            ("warnAt", json!(1001)),
            ("computerIdleMinutes", json!(4)),
            ("sandboxIdleMinutes", json!(1441)),
            ("deleteStoppedDays", json!(366)),
            ("maxRunning", json!("4")),
            ("maxRunning", json!(1.5)),
            ("maxRunning", json!(-1)),
        ] {
            let error = cloud_use_change(&json!({ field: bad })).unwrap_err();
            assert!(error.starts_with(field), "{error}");
        }
        assert!(cloud_use_change(&json!({})).is_err());
        assert!(cloud_use_change(&json!(null)).is_err());
        let mut set = CloudUse::default();
        for field in CloudUseField::ALL {
            set.set(field, None);
            assert_eq!(set.get(field), None);
        }
    }
}
