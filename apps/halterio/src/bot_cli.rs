//! `halterio bot …` (docs/design/halterio-bot.md §11.3): the Halterio bot's
//! way into this computer. The edge runs `halterio bot deliver --task-file
//! <file>` on a Cloud computer; the task goes to the running engine over its
//! authenticated IPC, which no paired device or relay can call. No port.
//!
//! `deliver` prints exactly one verdict line, `Accepted`, `Already received`
//! or `Refused: <why>`, and exits 0: each is final. When the engine can't be
//! reached it prints no verdict, only an error on stderr, and exits non-zero
//! so the edge tries again.

use clap::Subcommand;
use halterio_proto::bot_tasks::{DeliverVerdict, MAX_TASK_FILE_BYTES};
use halterio_rpc::methods;
use serde_json::json;

#[derive(Subcommand)]
pub enum BotCommand {
    /// Hand a task from Linear or GitHub to this computer.
    Deliver {
        /// The task (JSON, task v1), as the edge wrote it.
        #[arg(long)]
        task_file: std::path::PathBuf,
    },
}

/// The task file, as JSON. Too big or not JSON is a refusal, not an error:
/// sending the same file again can't help.
fn read_task(path: &std::path::Path) -> anyhow::Result<Result<serde_json::Value, DeliverVerdict>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("Couldn’t open the task file {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_TASK_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| anyhow::anyhow!("Couldn’t read the task file {}: {e}", path.display()))?;
    if bytes.len() > MAX_TASK_FILE_BYTES {
        return Ok(Err(DeliverVerdict::refused("the task is too big")));
    }
    Ok(serde_json::from_slice(&bytes).map_err(|_| DeliverVerdict::refused("the task isn’t valid")))
}

pub async fn run(
    ipc_port: u16,
    data_dir: &std::path::Path,
    command: BotCommand,
) -> anyhow::Result<()> {
    match command {
        BotCommand::Deliver { task_file } => {
            let task = match read_task(&task_file)? {
                Ok(task) => task,
                Err(verdict) => {
                    println!("{}", verdict.line());
                    return Ok(());
                }
            };
            let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "Couldn’t reach Halterio on 127.0.0.1:{ipc_port} ({e}). Is it running?"
                    )
                })?;
            let reply = client
                .call(methods::DELIVER_BOT_TASK, json!({ "task": task }))
                .await
                .map_err(|e| anyhow::anyhow!("Couldn’t hand the task over: {e}"))?;
            let verdict: DeliverVerdict = serde_json::from_value(reply)
                .map_err(|e| anyhow::anyhow!("Couldn’t read the engine’s answer: {e}"))?;
            println!("{}", verdict.line());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_file_that_cant_be_a_task_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("task.json");
        std::fs::write(&path, b"not json").unwrap();
        let verdict = read_task(&path).unwrap().unwrap_err();
        assert_eq!(verdict.line(), "Refused: the task isn’t valid");

        std::fs::write(&path, vec![b' '; MAX_TASK_FILE_BYTES + 1]).unwrap();
        let verdict = read_task(&path).unwrap().unwrap_err();
        assert_eq!(verdict.line(), "Refused: the task is too big");

        std::fs::write(&path, br#"{"v":1}"#).unwrap();
        assert!(read_task(&path).unwrap().is_ok());

        assert!(read_task(&dir.path().join("missing.json")).is_err());
    }
}
