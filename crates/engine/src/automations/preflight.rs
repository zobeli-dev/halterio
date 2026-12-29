//! Preflight (automations.md §4.5): the step between "an event matched" and
//! "an agent starts". It costs no agent tokens.

use std::path::{Path, PathBuf};
use std::time::Duration;

use halterio_proto::automations::{AutomationRun, Filter, MAX_PREFLIGHT_ITEMS, Preflight};

use super::{filters, proc, triggers};

/// The script's persistent state file cap.
const MAX_STATE_BYTES: u64 = 64 * 1024;
const LAST_RUNS: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    pub id: String,
    pub version: String,
    pub vars: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Verdict {
    /// Start the run; `seen` is the ref and sha `no_new_commits` compared.
    Run {
        seen: Option<(String, String)>,
    },
    Skip(String),
    /// A script split the event: one run per new item.
    Items(Vec<Item>),
    Error(String),
}

pub(crate) struct Context<'a> {
    pub project_path: &'a Path,
    /// The automation's own directory (state and scratch files).
    pub dir: PathBuf,
    /// The event's ref (`refs/heads/main`), for `no_new_commits`.
    pub watch_ref: Option<&'a str>,
    /// Ref → sha the last successful run saw.
    pub seen: &'a std::collections::BTreeMap<String, String>,
    pub event: serde_json::Value,
    pub last_runs: Vec<AutomationRun>,
    /// `owner/name`, for `no_open_prs_matching`.
    pub repo: Option<String>,
}

pub(crate) async fn run(preflight: &Preflight, ctx: Context<'_>) -> Verdict {
    match preflight {
        Preflight::NoNewCommits { branch } => {
            let target = branch
                .as_deref()
                .or(ctx.watch_ref)
                .unwrap_or("HEAD")
                .to_string();
            let sha = match proc::run(
                "git",
                &["rev-parse", "--verify", &format!("{target}^{{commit}}")],
                Some(ctx.project_path),
                Duration::from_secs(20),
            )
            .await
            {
                Ok(sha) => sha.trim().to_string(),
                Err(err) => return Verdict::Error(format!("can't read {target}: {err}")),
            };
            if ctx.seen.get(&target) == Some(&sha) {
                Verdict::Skip(format!(
                    "no new commits on {} since the last run",
                    display_ref(&target)
                ))
            } else {
                Verdict::Run {
                    seen: Some((target, sha)),
                }
            }
        }
        Preflight::NoOpenPrsMatching { filters: wanted } => {
            no_open_prs_matching(wanted, ctx.repo.as_deref()).await
        }
        Preflight::Script {
            command,
            timeout_secs,
            max_items,
        } => script(command, *timeout_secs, *max_items, ctx).await,
    }
}

fn display_ref(r: &str) -> &str {
    r.strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/remotes/"))
        .unwrap_or(r)
}

async fn no_open_prs_matching(wanted: &[Filter], repo: Option<&str>) -> Verdict {
    let Some(repo) = repo else {
        return Verdict::Error("the project has no GitHub repository".into());
    };
    let prs = match triggers::fetch_prs(repo).await {
        Ok(prs) => prs,
        Err(err) => return Verdict::Error(err),
    };
    let me = triggers::gh_login().await;
    let matching = prs
        .values()
        .filter(|pr| pr.open && filters::all_match(wanted, pr, me.as_deref()))
        .count();
    if matching == 0 {
        Verdict::Skip("no open pull requests match".into())
    } else {
        Verdict::Run { seen: None }
    }
}

async fn script(command: &str, timeout_secs: u32, max_items: u32, ctx: Context<'_>) -> Verdict {
    let scratch = ctx.dir.join("preflight");
    if let Err(err) = std::fs::create_dir_all(&scratch) {
        return Verdict::Error(err.to_string());
    }
    let event_file = scratch.join("event.json");
    let runs_file = scratch.join("last-runs.json");
    let output_file = scratch.join("output.json");
    let state_file = ctx.dir.join("preflight-state.json");
    let last_runs: Vec<_> = ctx.last_runs.into_iter().take(LAST_RUNS).collect();
    let written = (|| -> std::io::Result<()> {
        std::fs::write(&event_file, serde_json::to_vec_pretty(&ctx.event)?)?;
        std::fs::write(&runs_file, serde_json::to_vec_pretty(&last_runs)?)?;
        if !state_file.exists() {
            std::fs::write(&state_file, b"{}")?;
        }
        match std::fs::remove_file(&output_file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    })();
    if let Err(err) = written {
        return Verdict::Error(err.to_string());
    }
    let timeout = Duration::from_secs(u64::from(timeout_secs.clamp(1, 600)));
    if let Err(err) = proc::shell(
        "preflight",
        command,
        ctx.project_path,
        &[
            ("EVENT_FILE", &event_file),
            ("STATE_FILE", &state_file),
            ("LAST_RUNS_FILE", &runs_file),
            ("OUTPUT_FILE", &output_file),
        ],
        timeout,
    )
    .await
    {
        return Verdict::Error(err);
    }
    if std::fs::metadata(&state_file).is_ok_and(|m| m.len() > MAX_STATE_BYTES) {
        let _ = std::fs::write(&state_file, b"{}");
        return Verdict::Error("STATE_FILE grew past 64 KiB and was reset".into());
    }
    match std::fs::read_to_string(&output_file) {
        Ok(text) => parse_output(&text, max_items),
        Err(_) => Verdict::Error("the script wrote nothing to OUTPUT_FILE".into()),
    }
}

/// `{ "run": bool, "reason"? }` or `{ "items": [{ "id", "version"?, "vars"? }] }`.
pub(crate) fn parse_output(text: &str, max_items: u32) -> Verdict {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => return Verdict::Error(format!("OUTPUT_FILE is not JSON: {err}")),
    };
    if let Some(items) = value.get("items") {
        let Some(items) = items.as_array() else {
            return Verdict::Error("items must be a list".into());
        };
        let cap = max_items.clamp(1, MAX_PREFLIGHT_ITEMS) as usize;
        let mut out = Vec::new();
        for item in items.iter().take(cap) {
            let id = match &item["id"] {
                serde_json::Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => return Verdict::Error("every item needs an id".into()),
            };
            let version = match &item["version"] {
                serde_json::Value::Null => String::new(),
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let vars = item["vars"].as_object().cloned().unwrap_or_default();
            out.push(Item { id, version, vars });
        }
        return if out.is_empty() {
            Verdict::Skip("the script found no items".into())
        } else {
            Verdict::Items(out)
        };
    }
    match value.get("run").and_then(|r| r.as_bool()) {
        Some(true) => Verdict::Run { seen: None },
        Some(false) => Verdict::Skip(
            value["reason"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| "the script said not to run".into()),
        ),
        None => Verdict::Error("OUTPUT_FILE needs run or items".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_shapes() {
        assert_eq!(
            parse_output(r#"{"run": true}"#, 10),
            Verdict::Run { seen: None }
        );
        assert_eq!(
            parse_output(r#"{"run": false, "reason": "quiet day"}"#, 10),
            Verdict::Skip("quiet day".into())
        );
        let items = parse_output(
            r#"{"items": [{"id": "a", "version": 2, "vars": {"x": "1"}}, {"id": 7}]}"#,
            10,
        );
        let Verdict::Items(items) = items else {
            panic!("{items:?}")
        };
        assert_eq!(items[0].version, "2");
        assert_eq!(items[1].id, "7");
        assert!(matches!(parse_output("nope", 10), Verdict::Error(_)));
        assert!(matches!(
            parse_output(r#"{"items": [{}]}"#, 10),
            Verdict::Error(_)
        ));
        assert!(matches!(parse_output(r#"{}"#, 10), Verdict::Error(_)));
    }

    #[test]
    fn items_are_capped() {
        let many: Vec<String> = (0..80).map(|i| format!(r#"{{"id": "i{i}"}}"#)).collect();
        let text = format!(r#"{{"items": [{}]}}"#, many.join(","));
        let Verdict::Items(items) = parse_output(&text, 10) else {
            panic!()
        };
        assert_eq!(items.len(), 10);
        let Verdict::Items(items) = parse_output(&text, 500) else {
            panic!()
        };
        assert_eq!(items.len(), MAX_PREFLIGHT_ITEMS as usize);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_script_gets_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Default::default();
        let ctx = Context {
            project_path: dir.path(),
            dir: dir.path().join("aut"),
            watch_ref: None,
            seen: &seen,
            event: serde_json::json!({ "kind": "manual" }),
            last_runs: Vec::new(),
            repo: None,
        };
        let verdict = script(
            r#"grep -q manual "$EVENT_FILE" && echo '{"seen":1}' > "$STATE_FILE" && echo '{"run": false, "reason": "checked"}' > "$OUTPUT_FILE""#,
            10,
            10,
            ctx,
        )
        .await;
        assert_eq!(verdict, Verdict::Skip("checked".into()));
        let state = std::fs::read_to_string(dir.path().join("aut/preflight-state.json")).unwrap();
        assert!(state.contains("seen"));

        let ctx = Context {
            project_path: dir.path(),
            dir: dir.path().join("aut"),
            watch_ref: None,
            seen: &seen,
            event: serde_json::json!({}),
            last_runs: Vec::new(),
            repo: None,
        };
        assert!(
            matches!(script("sleep 5", 1, 10, ctx).await, Verdict::Error(e) if e.contains("timed out"))
        );
    }
}
