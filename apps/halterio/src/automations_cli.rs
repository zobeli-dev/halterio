//! `halterio automations …` (docs/design/automations.md §4.11): list, run,
//! enable, disable and read the history of this device's automations over
//! the running engine's authenticated IPC — no new port or token. A deploy
//! script or a cron job on the same machine fires an automation this way.
//! `deliver` hands an outside call to an automation's webhook (H15), and
//! `webhook-key` sets or removes its signing key.

use clap::Subcommand;
use halterio_proto::automations::{
    AutomationRun, AutomationsSnapshot, MAX_WEBHOOK_BODY, WebhookCall, WebhookVerdict,
    describe_trigger_in, new_key, webhook_of,
};
use halterio_rpc::methods;
use serde_json::json;

#[derive(Subcommand)]
pub enum AutomationsCommand {
    /// List automations with their triggers, next run and last outcome.
    List,
    /// Run an automation now. `--text` is passed to the run as data.
    Run {
        /// Automation id, id prefix, or exact name.
        automation: String,
        #[arg(long)]
        text: Option<String>,
    },
    /// Turn an automation on (this also clears its Error state).
    Enable { automation: String },
    /// Turn an automation off.
    Disable { automation: String },
    /// Show an automation's recent runs, with skip reasons.
    Runs {
        automation: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Call an automation's webhook from this computer. The body reaches the
    /// run as data, never as instructions.
    Deliver {
        /// The webhook's id (`whk_…`), or the automation's id or name.
        automation: String,
        /// The body: a file, or `-` for standard input. Empty without it.
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
        /// A header, `Name: value` (repeatable): `X-GitHub-Event`,
        /// `X-GitHub-Delivery`, a signature …
        #[arg(long = "header", value_name = "NAME: VALUE")]
        headers: Vec<String>,
    },
    /// Set or remove the signing key of an automation's webhook. A new key
    /// is printed once.
    WebhookKey {
        automation: String,
        /// Make a new key (calls signed with the old one are refused).
        #[arg(long, conflicts_with_all = ["key_file", "remove"])]
        rotate: bool,
        /// Use the key in this file (one line), e.g. a GitHub webhook's secret.
        #[arg(long, conflicts_with = "remove")]
        key_file: Option<std::path::PathBuf>,
        /// Remove the key: unsigned calls are taken again.
        #[arg(long)]
        remove: bool,
    },
}

/// `Name: value` → (name, value).
fn parse_header(line: &str) -> anyhow::Result<(String, String)> {
    let (name, value) = line
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("a header is `Name: value`, not {line:?}"))?;
    let name = name.trim();
    if name.is_empty() || name.contains(char::is_whitespace) {
        anyhow::bail!("a header is `Name: value`, not {line:?}");
    }
    Ok((name.to_string(), value.trim().to_string()))
}

fn read_body(path: Option<&std::path::Path>) -> anyhow::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut body = Vec::new();
    let limit = MAX_WEBHOOK_BODY as u64 + 1;
    match path {
        None => {}
        Some(p) if p.as_os_str() == "-" => {
            std::io::stdin().take(limit).read_to_end(&mut body)?;
        }
        Some(p) => {
            std::fs::File::open(p)
                .map_err(|e| anyhow::anyhow!("can't read {}: {e}", p.display()))?
                .take(limit)
                .read_to_end(&mut body)?;
        }
    }
    Ok(body)
}

/// What became of a call, in plain words.
fn call_line(call: &WebhookCall) -> String {
    match (&call.verdict, &call.run_id) {
        (WebhookVerdict::Ran, Some(run)) => format!("Ran: run {run}"),
        (verdict, _) => verdict.describe(),
    }
}

pub async fn run(
    ipc_port: u16,
    data_dir: &std::path::Path,
    command: AutomationsCommand,
) -> anyhow::Result<()> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "no engine listening on 127.0.0.1:{ipc_port} ({e}) — is halterio running?"
            )
        })?;
    let client = &client;
    let call = |method: &'static str, params: serde_json::Value| async move {
        client
            .call(method, params)
            .await
            .map_err(|e| anyhow::anyhow!("{method} failed: {e}"))
    };
    let snapshot: AutomationsSnapshot =
        serde_json::from_value(call(methods::LIST_AUTOMATIONS, json!({})).await?)?;
    let resolve = |key: &str| -> anyhow::Result<String> {
        let key = key.trim();
        if let Some(view) = snapshot.automation(key) {
            return Ok(view.automation.id.clone());
        }
        let found: Vec<&str> = snapshot
            .automations
            .iter()
            .filter(|v| {
                v.automation.id.starts_with(key) || v.automation.name.eq_ignore_ascii_case(key)
            })
            .map(|v| v.automation.id.as_str())
            .collect();
        match found.as_slice() {
            [one] => Ok(one.to_string()),
            [] => anyhow::bail!("no automation matches {key:?} (see `halterio automations list`)"),
            _ => anyhow::bail!("{key:?} matches several automations; use an id"),
        }
    };
    match command {
        AutomationsCommand::List => {
            if snapshot.automations.is_empty() {
                println!("No automations on this device.");
            }
            for view in &snapshot.automations {
                let a = &view.automation;
                let state = if let Some(error) = &view.error {
                    format!("ERROR: {error}")
                } else if a.enabled {
                    "on".into()
                } else {
                    "off".into()
                };
                println!("{}  {}  [{state}]", a.id, a.name);
                let name_of = |id: &str| snapshot.automation(id).map(|v| v.automation.name.clone());
                let triggers: Vec<String> = a
                    .triggers
                    .iter()
                    .map(|t| describe_trigger_in(t, &name_of))
                    .collect();
                println!(
                    "    {} · {}",
                    triggers.join("; "),
                    a.action.harness.as_str()
                );
                if let Some(next) = view.next_run_at {
                    println!(
                        "    next run {}",
                        next.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                    );
                }
                if let Some(last) = &view.last_run {
                    println!("    last run {}: {}", ago(last.created_at), last.headline());
                }
            }
            if !snapshot.pending.is_empty() {
                println!(
                    "\n{} change(s) proposed by agents wait for approval in the app.",
                    snapshot.pending.len()
                );
            }
        }
        AutomationsCommand::Run { automation, text } => {
            let id = resolve(&automation)?;
            let reply = call(
                methods::RUN_AUTOMATION,
                json!({ "id": id, "text": text, "source": "CLI" }),
            )
            .await?;
            let runs: Vec<AutomationRun> = serde_json::from_value(reply["runs"].clone())?;
            if runs.is_empty() {
                println!("Nothing started (the event already had a run).");
            }
            for run in runs {
                println!("{}  {}", run.id, run.headline());
                if let Some(chat) = run.chat_id {
                    println!("    chat {chat}");
                }
            }
        }
        AutomationsCommand::Enable { automation } => {
            let id = resolve(&automation)?;
            call(
                methods::SET_AUTOMATION_ENABLED,
                json!({ "id": id, "enabled": true }),
            )
            .await?;
            println!("{id} is on");
        }
        AutomationsCommand::Disable { automation } => {
            let id = resolve(&automation)?;
            call(
                methods::SET_AUTOMATION_ENABLED,
                json!({ "id": id, "enabled": false }),
            )
            .await?;
            println!("{id} is off");
        }
        AutomationsCommand::Deliver {
            automation,
            body_file,
            headers,
        } => {
            let headers = headers
                .iter()
                .map(|h| parse_header(h))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let body = read_body(body_file.as_deref())?;
            // A hook id is passed as is; an automation by id, prefix or name.
            let key = if halterio_proto::automations::valid_hook_id(automation.trim()) {
                automation.trim().to_string()
            } else {
                resolve(&automation)?
            };
            use base64::Engine as _;
            let reply = call(
                methods::DELIVER_AUTOMATION_WEBHOOK,
                json!({
                    "hookId": key,
                    "body": base64::engine::general_purpose::STANDARD.encode(&body),
                    "headers": headers,
                }),
            )
            .await?;
            let call: WebhookCall = serde_json::from_value(reply)?;
            println!("{}", call_line(&call));
            // A skipped call wasn't run: non-zero, so a sender retries it
            // (the engine takes it again when the skip's reason passes).
            if !matches!(call.verdict, WebhookVerdict::Ran | WebhookVerdict::Duplicate) {
                std::process::exit(1);
            }
        }
        AutomationsCommand::WebhookKey {
            automation,
            rotate,
            key_file,
            remove,
        } => {
            let id = resolve(&automation)?;
            let has_hook = snapshot
                .automation(&id)
                .is_some_and(|v| webhook_of(&v.automation.triggers).is_some());
            if !has_hook {
                anyhow::bail!("{id} has no webhook: add one in the app first");
            }
            let (params, shown) = if remove {
                (json!({ "id": id, "action": "remove" }), None)
            } else if let Some(path) = key_file {
                let key = std::fs::read_to_string(&path)
                    .map_err(|e| anyhow::anyhow!("can't read {}: {e}", path.display()))?;
                let key = key.trim().to_string();
                (json!({ "id": id, "action": "set", "key": key }), None)
            } else if rotate {
                let key = new_key();
                (json!({ "id": id, "action": "set", "key": key }), Some(key))
            } else {
                anyhow::bail!("say --rotate, --key-file <path> or --remove");
            };
            call(methods::SET_AUTOMATION_WEBHOOK_KEY, params).await?;
            match shown {
                Some(key) => {
                    println!("Copy this key now. It won’t be shown again.\n{key}");
                }
                None if remove => println!("{id}: its webhook takes unsigned calls again"),
                None => println!("{id}: its webhook takes calls signed with that key"),
            }
        }
        AutomationsCommand::Runs { automation, limit } => {
            let id = resolve(&automation)?;
            let reply = call(
                methods::LIST_AUTOMATION_RUNS,
                json!({ "id": id, "limit": limit }),
            )
            .await?;
            let runs: Vec<AutomationRun> = serde_json::from_value(reply["runs"].clone())?;
            if runs.is_empty() {
                println!("No runs yet.");
            }
            for run in runs {
                println!(
                    "{}  {:>9}  {}  ({})",
                    run.created_at
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M"),
                    run.status.as_str(),
                    run.headline(),
                    run.trigger.label
                );
                if let Some(summary) = run.summary.as_deref().or(run.error.as_deref()) {
                    println!("    {}", summary.lines().next().unwrap_or_default());
                }
            }
        }
    }
    Ok(())
}

fn ago(at: chrono::DateTime<chrono::Utc>) -> String {
    let secs = (chrono::Utc::now() - at).num_seconds().max(0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct Cli {
        #[command(subcommand)]
        command: AutomationsCommand,
    }

    #[test]
    fn deliver_takes_headers_and_a_body_from_standard_input() {
        let cli = Cli::try_parse_from([
            "automations",
            "deliver",
            "whk_0123456789abcdef0123456789abcdef",
            "--body-file",
            "-",
            "--header",
            "X-GitHub-Event: issue_comment",
            "--header",
            "X-GitHub-Delivery: d1",
        ])
        .unwrap();
        let AutomationsCommand::Deliver {
            automation,
            body_file,
            headers,
        } = cli.command
        else {
            panic!("deliver");
        };
        assert_eq!(automation, "whk_0123456789abcdef0123456789abcdef");
        assert_eq!(body_file.as_deref(), Some(std::path::Path::new("-")));
        let headers: Vec<_> = headers.iter().map(|h| parse_header(h).unwrap()).collect();
        assert_eq!(
            headers,
            vec![
                ("X-GitHub-Event".to_string(), "issue_comment".to_string()),
                ("X-GitHub-Delivery".to_string(), "d1".to_string()),
            ]
        );
        assert!(parse_header("no colon").is_err());
        assert!(parse_header("Two words: x").is_err());
    }

    #[test]
    fn webhook_key_is_rotate_a_file_or_remove() {
        assert!(Cli::try_parse_from(["a", "webhook-key", "aut_1", "--rotate"]).is_ok());
        assert!(Cli::try_parse_from(["a", "webhook-key", "aut_1", "--remove"]).is_ok());
        assert!(
            Cli::try_parse_from(["a", "webhook-key", "aut_1", "--rotate", "--remove"]).is_err()
        );
    }

    #[test]
    fn a_call_reads_in_plain_words() {
        let mut call = WebhookCall {
            at: chrono::Utc::now(),
            bytes: 8,
            event: None,
            verdict: WebhookVerdict::Ran,
            run_id: Some("run_1".into()),
        };
        assert_eq!(call_line(&call), "Ran: run run_1");
        call.verdict = WebhookVerdict::BadSignature;
        assert_eq!(call_line(&call), "Refused: the signature doesn’t match");
        call.verdict = WebhookVerdict::Duplicate;
        assert_eq!(call_line(&call), "Already received");
    }
}
