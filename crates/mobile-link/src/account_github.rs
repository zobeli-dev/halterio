//! The GitHub repositories the signed-in account's GitHub connection (the
//! "halterio" GitHub App) can reach, for the new-session project picker on a
//! Cloud computer. Straight from the edge (`GET /vault/{org}/github/repos`,
//! edge/src/vault-routes.ts): the vault calls GitHub itself and the token
//! never leaves it. Desktops answer the same list as `ListGithubRepos`, which
//! paired phones may not call (local only), so the phone asks Halterio.
//!
//! The reply crosses as JSON: `{"status":"ok","repos":[GithubRepo…]}`, newest
//! push first, or `{"status":"notConnected","message":…}` when the account
//! has no GitHub connection (or it needs reconnecting).

use crate::LinkError;
use crate::account::{Account, EdgeFailure, endpoint, http, send};
use crate::on_runtime;

/// What the phone says when the account has no usable GitHub connection.
/// Connecting it happens on a computer (Settings → Cloud there).
pub(crate) const NOT_CONNECTED: &str = "Connect GitHub in Halterio on your computer (Settings → Cloud) to open your repositories here.";

/// One repository in the shape the apps read (`fullName` always set).
fn repo(value: &serde_json::Value) -> Option<serde_json::Value> {
    let full_name = value.get("fullName")?.as_str()?.trim();
    if full_name.is_empty() || !full_name.contains('/') {
        return None;
    }
    let text = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let mut out = serde_json::json!({
        "fullName": full_name,
        "cloneUrl": text("cloneUrl").map(str::to_string)
            .unwrap_or_else(|| format!("https://github.com/{full_name}.git")),
        "defaultBranch": text("defaultBranch").unwrap_or("main"),
        "private": value.get("private").and_then(|v| v.as_bool()).unwrap_or(false),
        "pushedAt": value.get("pushedAt").and_then(|v| v.as_f64()).filter(|n| n.is_finite()).unwrap_or(0.0) as i64,
    });
    if let Some(description) = text("description") {
        out["description"] = description.into();
    }
    Some(out)
}

/// The edge's reply (or refusal) as the listing the apps read. Pure.
pub(crate) fn listing(
    reply: Result<serde_json::Value, EdgeFailure>,
) -> Result<serde_json::Value, LinkError> {
    match reply {
        Ok(value) => {
            let mut repos: Vec<serde_json::Value> = value
                .get("repos")
                .and_then(|r| r.as_array())
                .map(|list| list.iter().filter_map(repo).collect())
                .unwrap_or_default();
            let pushed = |r: &serde_json::Value| r["pushedAt"].as_i64().unwrap_or(0);
            let name = |r: &serde_json::Value| r["fullName"].as_str().unwrap_or("").to_lowercase();
            repos.sort_by(|a, b| {
                pushed(b)
                    .cmp(&pushed(a))
                    .then_with(|| name(a).cmp(&name(b)))
            });
            Ok(serde_json::json!({ "status": "ok", "repos": repos }))
        }
        // No GitHub credential in the vault (`not_found`), or one GitHub
        // stopped accepting (`needs_reconnect`).
        Err(EdgeFailure::Status {
            status: 404, code, ..
        }) if code == "not_found" => {
            Ok(serde_json::json!({ "status": "notConnected", "message": NOT_CONNECTED }))
        }
        Err(EdgeFailure::Status { code, .. }) if code == "needs_reconnect" => {
            Ok(serde_json::json!({ "status": "notConnected", "message": NOT_CONNECTED }))
        }
        Err(other) => Err(other.into()),
    }
}

#[uniffi::export]
impl Account {
    /// The repositories the account's GitHub connection reaches:
    /// `{"status":"ok","repos":[…]}` (newest push first) or
    /// `{"status":"notConnected","message"}`. `query` filters by name.
    pub async fn github_repos(&self, query: Option<String>) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = endpoint(
                &inner.edge_url,
                &format!("vault/{}/github/repos", inner.org_id),
            );
            let mut request = http()
                .get(url)
                .bearer_auth(token)
                // The vault pages through every installation's repositories.
                .timeout(std::time::Duration::from_secs(60));
            if let Some(query) = query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
                request = request.query(&[("q", query)]);
            }
            Ok(listing(send(request).await)?.to_string())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repositories_come_newest_push_first_with_defaults_filled_in() {
        let reply = json!({ "repos": [
            { "fullName": "fennel/old", "pushedAt": 1 },
            { "fullName": "fennel/heron", "pushedAt": 30, "private": true, "defaultBranch": "trunk",
              "description": "Birds" },
            { "fullName": "", "pushedAt": 99 },
            { "name": "no-full-name" },
            { "fullName": "fennel/docs", "pushedAt": 20, "cloneUrl": "https://github.com/fennel/docs.git" },
        ]});
        let out = listing(Ok(reply)).unwrap();
        assert_eq!(out["status"], "ok");
        let names: Vec<&str> = out["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["fullName"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["fennel/heron", "fennel/docs", "fennel/old"]);
        let heron = &out["repos"][0];
        assert_eq!(heron["private"], true);
        assert_eq!(heron["defaultBranch"], "trunk");
        assert_eq!(heron["description"], "Birds");
        let old = &out["repos"][2];
        assert_eq!(old["defaultBranch"], "main");
        assert_eq!(old["cloneUrl"], "https://github.com/fennel/old.git");
        assert_eq!(old["private"], false);
    }

    #[test]
    fn no_github_connection_is_a_listing_not_an_error() {
        for (status, code) in [(404, "not_found"), (409, "needs_reconnect")] {
            let out = listing(Err(EdgeFailure::Status {
                status,
                code: code.into(),
                message: Some("no github credential".into()),
                body: json!({}),
            }))
            .unwrap();
            assert_eq!(out["status"], "notConnected");
            assert!(!out["message"].as_str().unwrap().contains("credential"));
        }
        assert!(
            listing(Err(EdgeFailure::Status {
                status: 502,
                code: "upstream".into(),
                message: None,
                body: json!({}),
            }))
            .is_err()
        );
        assert!(listing(Err(EdgeFailure::Network { timed_out: true })).is_err());
    }
}
