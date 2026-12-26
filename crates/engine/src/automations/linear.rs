//! The Linear trigger: new issues, polled from Linear's GraphQL API with
//! the device's Linear connection (OAuth, [`super::linear_oauth`], or a
//! personal API key). Linear can't call into a local app, so
//! this polls like the PR trigger: one poller for the device, alive only
//! while an enabled automation has a Linear trigger. Its cursor (the newest
//! `createdAt` seen) persists, so a restart neither refires nor misses.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_proto::automations::LinearTrigger;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::triggers::TriggerEvent;

const API: &str = "https://api.linear.app/graphql";
pub(crate) const POLL: Duration = Duration::from_secs(2 * 60);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinearIssue {
    pub id: String,
    /// `ENG-123`.
    pub identifier: String,
    pub title: String,
    pub description: String,
    pub url: String,
    pub created_at: DateTime<Utc>,
    pub team_key: String,
    pub team_name: String,
    pub project: Option<String>,
    pub labels: Vec<String>,
    pub creator: Option<String>,
    pub priority: Option<String>,
}

/// Every filter on the trigger matches the issue (names without case).
pub(crate) fn matches(trigger: &LinearTrigger, issue: &LinearIssue) -> bool {
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let team = trigger
        .team
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .is_none_or(|t| same(t, &issue.team_key) || same(t, &issue.team_name));
    let project = trigger
        .project
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .is_none_or(|p| issue.project.as_deref().is_some_and(|ip| same(p, ip)));
    let labels = trigger
        .labels
        .iter()
        .all(|l| issue.labels.iter().any(|il| same(l, il)));
    team && project && labels
}

/// What gives the poller a current `Authorization` header (it renews an
/// OAuth token when it's about to expire).
#[async_trait::async_trait]
pub(crate) trait LinearAuth: Send + Sync {
    async fn authorization(&self) -> Result<String, String>;
}

/// The header for a personal API key: the key as it is, without "Bearer".
pub(crate) fn key_header(key: &str) -> String {
    key.trim().to_string()
}

/// `authorization` is the whole header value ([`key_header`] or `Bearer …`).
async fn query(authorization: &str, query: &str, variables: Value) -> Result<Value, String> {
    let response = reqwest::Client::new()
        .post(API)
        .header("Authorization", authorization)
        .json(&json!({ "query": query, "variables": variables }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Linear didn't answer: {e}"))?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("Linear sent an unreadable reply: {e}"))?;
    if let Some(error) = body["errors"].as_array().and_then(|e| e.first()) {
        return Err(format!(
            "Linear: {}",
            error["message"].as_str().unwrap_or("error")
        ));
    }
    if !status.is_success() {
        return Err(format!("Linear answered {status}"));
    }
    Ok(body["data"].clone())
}

/// Who the key belongs to; checks it works.
pub(crate) async fn viewer(key: &str) -> Result<String, String> {
    let data = query(key, "query { viewer { name email } }", json!({})).await?;
    let viewer = &data["viewer"];
    Ok(viewer["name"]
        .as_str()
        .or_else(|| viewer["email"].as_str())
        .unwrap_or("Linear")
        .to_string())
}

/// Team keys and names, and project names, for the trigger's pickers.
pub(crate) async fn teams_and_projects(key: &str) -> Result<Value, String> {
    let data = query(
        key,
        "query { teams(first: 100) { nodes { key name } } projects(first: 100) { nodes { name } } }",
        json!({}),
    )
    .await?;
    Ok(json!({
        "teams": data["teams"]["nodes"],
        "projects": data["projects"]["nodes"].as_array().map(|p| {
            p.iter().filter_map(|n| n["name"].as_str()).collect::<Vec<_>>()
        }),
    }))
}

const ISSUES: &str = "query NewIssues($since: DateTimeOrDuration!) {
  issues(first: 50, orderBy: createdAt, filter: { createdAt: { gt: $since } }) {
    nodes {
      id identifier title description url createdAt priorityLabel
      team { key name } project { name } creator { name } labels { nodes { name } }
    }
  }
}";

pub(crate) fn parse_issues(data: &Value) -> Vec<LinearIssue> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let mut issues: Vec<LinearIssue> = data["issues"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            Some(LinearIssue {
                id: n["id"].as_str()?.to_string(),
                identifier: s(&n["identifier"]),
                title: s(&n["title"]),
                description: s(&n["description"]),
                url: s(&n["url"]),
                created_at: n["createdAt"].as_str()?.parse().ok()?,
                team_key: s(&n["team"]["key"]),
                team_name: s(&n["team"]["name"]),
                project: n["project"]["name"].as_str().map(str::to_string),
                labels: n["labels"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["name"].as_str().map(str::to_string))
                    .collect(),
                creator: n["creator"]["name"].as_str().map(str::to_string),
                priority: n["priorityLabel"].as_str().map(str::to_string),
            })
        })
        .collect();
    issues.sort_by_key(|i| i.created_at);
    issues
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    since: Option<DateTime<Utc>>,
}

/// Poll until dropped. The first poll only sets the cursor.
pub(crate) async fn poll(
    auth: std::sync::Arc<dyn LinearAuth>,
    state: PathBuf,
    events: mpsc::UnboundedSender<TriggerEvent>,
) {
    let mut cursor: Cursor = std::fs::read(&state)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let save = |cursor: &Cursor| {
        if let Ok(bytes) = serde_json::to_vec(cursor) {
            let _ = super::store::write_atomic(&state, &bytes);
        }
    };
    if cursor.since.is_none() {
        cursor.since = Some(Utc::now());
        save(&cursor);
    }
    let mut tick = tokio::time::interval(POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut backoff = POLL;
    loop {
        tick.tick().await;
        let since = cursor.since.unwrap_or_else(Utc::now);
        let result = match auth.authorization().await {
            Ok(authorization) => {
                query(
                    &authorization,
                    ISSUES,
                    json!({ "since": since.to_rfc3339() }),
                )
                .await
            }
            Err(err) => Err(err),
        };
        match result {
            Ok(data) => {
                backoff = POLL;
                let issues = parse_issues(&data);
                if let Some(newest) = issues.iter().map(|i| i.created_at).max() {
                    cursor.since = Some(newest);
                    save(&cursor);
                }
                if !issues.is_empty() && events.send(TriggerEvent::Linear { issues }).is_err() {
                    return;
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "automations: Linear poll failed");
                backoff = (backoff * 2).min(Duration::from_secs(30 * 60));
                tokio::time::sleep(backoff.saturating_sub(POLL)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded() -> Value {
        json!({ "issues": { "nodes": [
            { "id": "i2", "identifier": "ENG-12", "title": "Login fails on Safari", "description": "Steps…",
              "url": "https://linear.app/acme/issue/ENG-12", "createdAt": "2026-10-27T10:05:00.000Z",
              "priorityLabel": "High", "team": { "key": "ENG", "name": "Engineering" },
              "project": { "name": "Web" }, "creator": { "name": "Ada" },
              "labels": { "nodes": [{ "name": "Bug" }] } },
            { "id": "i1", "identifier": "OPS-3", "title": "Rotate keys", "description": null,
              "url": "", "createdAt": "2026-10-27T10:01:00.000Z", "priorityLabel": null,
              "team": { "key": "OPS", "name": "Operations" }, "project": null, "creator": null,
              "labels": { "nodes": [] } }
        ] } })
    }

    #[test]
    fn parses_and_sorts_a_recorded_reply() {
        let issues = parse_issues(&recorded());
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].identifier, "OPS-3", "oldest first");
        assert_eq!(issues[1].project.as_deref(), Some("Web"));
        assert_eq!(issues[1].labels, vec!["Bug"]);
    }

    #[test]
    fn filters_match_by_key_or_name() {
        let issue = &parse_issues(&recorded())[1];
        let t = |team: Option<&str>, project: Option<&str>, labels: &[&str]| LinearTrigger {
            team: team.map(str::to_string),
            project: project.map(str::to_string),
            labels: labels.iter().map(|l| l.to_string()).collect(),
        };
        assert!(matches(&t(None, None, &[]), issue));
        assert!(matches(&t(Some("eng"), None, &[]), issue));
        assert!(matches(
            &t(Some("Engineering"), Some("web"), &["bug"]),
            issue
        ));
        assert!(!matches(&t(Some("OPS"), None, &[]), issue));
        assert!(!matches(&t(None, Some("Mobile"), &[]), issue));
        assert!(!matches(&t(None, None, &["Feature"]), issue));
    }
}
