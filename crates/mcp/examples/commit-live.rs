//! Live check for commit from the Changes pane (docs/design/quality-of-life.md,
//! Q9) against a running engine and the real Claude login: a repo with a
//! Conventional Commits history and a local bare `origin`, a chat on it, then
//! edits in the working tree.
//!
//! 1. With custom writing instructions the draft must follow them; with the
//!    default style it must come back in the repo's style (`type: …`).
//! 2. `CommitCheckout` with a stale checksum must commit nothing.
//! 3. `CommitCheckout` with `then: push` must commit every change with the
//!    drafted message and land the branch on `origin` under its own name.
//!
//! No GitHub: the pull request step needs a real remote, so it is left to a
//! manual run.
//!
//! ```sh
//! HALTERIO_DATA_DIR=<scratch>/data HALTERIO_IPC_PORT=49891 target/debug/halterio headless
//! cargo run -p halterio-mcp --example commit-live -- --port 49891 --data-dir <scratch>/data --work <scratch>/work
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::commit_checkout::{CommitCheckoutOutcome, CommitMessageDraft};
use halterio_rpc::methods;
use serde_json::{Value, json};

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A repo on `main` with a Conventional Commits history, pushed to a bare
/// `origin` next to it.
fn make_repo(work: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    let stamp = chrono::Utc::now().format("%H%M%S");
    let repo = work.join(format!("repo-{stamp}"));
    let origin = work.join(format!("origin-{stamp}.git"));
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    for (key, value) in [
        ("user.name", "Live"),
        ("user.email", "live@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", key, value])?;
    }
    let history = [
        ("README.md", "# Notes\n", "docs: start the readme"),
        (
            "src/notes.py",
            "NOTES = []\n",
            "feat(notes): keep notes in a list",
        ),
        (
            "src/notes.py",
            "NOTES: list[str] = []\n",
            "refactor(notes): type the list",
        ),
        (
            "tests/test_notes.py",
            "def test_empty():\n    pass\n",
            "test(notes): cover the empty list",
        ),
        (
            "src/notes.py",
            "NOTES: list[str] = []\n\n\ndef add(text):\n    NOTES.append(text)\n",
            "feat(notes): add notes",
        ),
    ];
    for (path, text, subject) in history {
        let file = repo.join(path);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, text)?;
        git(&repo, &["add", "."])?;
        git(&repo, &["commit", "-qm", subject])?;
    }
    git(
        work,
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    )?;
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    )?;
    git(&repo, &["fetch", "-q", "origin"])?;
    git(
        &repo,
        &[
            "switch",
            "-q",
            "-c",
            "halterio/delete-notes",
            "--track",
            "origin/main",
        ],
    )?;
    Ok((std::fs::canonicalize(repo)?, origin))
}

fn tool_json(result: Value) -> Value {
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    result["content"][0]["text"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(result)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut port = None;
    let mut data_dir = None;
    let mut work = None;
    let mut model = "claude-haiku-4-5".to_owned();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--port" => port = Some(value.parse::<u16>()?),
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--work" => work = Some(PathBuf::from(value)),
            "--model" => model = value,
            other => bail!("unknown flag {other}"),
        }
    }
    let (port, data_dir, work) = (
        port.context("--port")?,
        data_dir.context("--data-dir")?,
        work.context("--work")?,
    );
    let halterio = std::sync::Arc::new(Halterio::new(port, Some(data_dir), Origin::default()));
    let tools = Tools::new(halterio.clone());
    let device = halterio.local_device_id().await?;

    std::fs::create_dir_all(&work)?;
    let (repo, origin) = make_repo(&work)?;
    let space_id = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(json!({
            "op": "createSpace", "spaceId": space_id, "deviceId": device,
            "path": repo.to_string_lossy(), "gitDetected": true,
        }))
        .await?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !halterio.spaces().await?.iter().any(|s| s.id == space_id) {
        ensure!(Instant::now() < deadline, "the project never appeared");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let created = tool_json(
        tools
            .call(
                "create_chat",
                json!({
                    "kind": "chat", "project": space_id, "harness": "claude-code",
                    "model": model, "title": "Delete notes",
                    "prompt": "Reply with the single word ready. Do not use any tools.",
                    "wait": true, "timeout_secs": 300,
                }),
            )
            .await
            .map_err(anyhow::Error::msg)?,
    );
    let chat_id = created["chat_id"]
        .as_str()
        .or_else(|| created["chatId"].as_str())
        .or_else(|| created["id"].as_str())
        .with_context(|| format!("no chat id in {created}"))?
        .to_owned();
    println!("chat {chat_id} on {}", repo.display());

    // The person's edit: a delete function, its test, and a removed file.
    std::fs::write(
        repo.join("src/notes.py"),
        "NOTES: list[str] = []\n\n\ndef add(text):\n    NOTES.append(text)\n\n\ndef delete(index):\n    \"\"\"Remove the note at index; out of range does nothing.\"\"\"\n    if 0 <= index < len(NOTES):\n        NOTES.pop(index)\n",
    )?;
    std::fs::write(
        repo.join("tests/test_delete.py"),
        "from src.notes import NOTES, add, delete\n\n\ndef test_delete():\n    add(\"a\")\n    delete(0)\n    assert NOTES == []\n",
    )?;
    std::fs::remove_file(repo.join("tests/test_notes.py"))?;

    let diff = halterio
        .call(
            methods::GET_CHECKOUT_DIFF,
            json!({ "cwd": repo.to_string_lossy() }),
        )
        .await?;
    let checkout_id = diff["checkoutId"]
        .as_str()
        .context("checkoutId")?
        .to_owned();
    let checksum = diff["checksum"].as_str().context("checksum")?.to_owned();
    println!(
        "diff: {} files",
        diff["files"].as_array().map_or(0, Vec::len)
    );

    // Custom instructions (Settings → General → Commit and PR writing)
    // must reach the draft.
    let custom = halterio
        .call(
            methods::SET_WRITING_SETTINGS,
            json!({
                "style": "custom",
                "customInstructions": "Begin every commit subject with the word NOTES followed by a colon, in capitals.",
            }),
        )
        .await?;
    ensure!(custom["style"] == "custom", "settings not saved: {custom}");
    let started = Instant::now();
    let instructed: CommitMessageDraft = serde_json::from_value(
        halterio
            .call(
                methods::DRAFT_COMMIT_MESSAGE,
                json!({ "chatId": chat_id, "checkoutId": checkout_id }),
            )
            .await?,
    )?;
    println!(
        "custom draft in {:.1}s:\n---\n{}\n---",
        started.elapsed().as_secs_f32(),
        instructed.message
    );
    ensure!(
        instructed.message.starts_with("NOTES:"),
        "the custom instructions were not followed"
    );
    halterio
        .call(methods::SET_WRITING_SETTINGS, json!({}))
        .await?;

    let started = Instant::now();
    let draft: CommitMessageDraft = serde_json::from_value(
        halterio
            .call(
                methods::DRAFT_COMMIT_MESSAGE,
                json!({ "chatId": chat_id, "checkoutId": checkout_id }),
            )
            .await?,
    )?;
    println!(
        "draft in {:.1}s (conventional: {}):\n---\n{}\n---",
        started.elapsed().as_secs_f32(),
        draft.conventional,
        draft.message
    );
    ensure!(draft.conventional, "the history is conventional");
    let subject = draft.message.lines().next().unwrap_or_default();
    let kind = subject.split([':', '(']).next().unwrap_or_default();
    ensure!(
        ["feat", "fix", "test", "refactor", "chore"].contains(&kind),
        "the subject doesn't follow the history's style: {subject}"
    );
    ensure!(subject.chars().count() <= 72, "subject too long: {subject}");

    let stale = halterio
        .call(
            methods::COMMIT_CHECKOUT,
            json!({
                "chatId": chat_id, "checkoutId": checkout_id,
                "expectedChecksum": "stale", "message": draft.message, "then": "push",
            }),
        )
        .await;
    let stale_error = stale.err().context("a stale checksum must be refused")?;
    println!("stale checksum refused: {stale_error}");
    ensure!(
        git(&repo, &["rev-list", "--count", "HEAD"])? == "5",
        "nothing may be committed"
    );

    let outcome: CommitCheckoutOutcome = serde_json::from_value(
        halterio
            .call(
                methods::COMMIT_CHECKOUT,
                json!({
                    "chatId": chat_id, "checkoutId": checkout_id,
                    "expectedChecksum": checksum, "message": draft.message, "then": "push",
                }),
            )
            .await?,
    )?;
    println!("outcome: {outcome:?}");
    ensure!(
        outcome.error.is_none(),
        "partial failure: {:?}",
        outcome.error
    );
    ensure!(outcome.pushed, "not pushed");
    ensure!(
        git(&repo, &["status", "--porcelain"])?.is_empty(),
        "tree not clean"
    );
    ensure!(
        git(&repo, &["log", "-1", "--format=%B"])?.trim() == draft.message.trim(),
        "the commit doesn't carry the message"
    );
    let head = git(&repo, &["rev-parse", "HEAD"])?;
    ensure!(head == outcome.sha, "reported sha differs");
    ensure!(
        git(&origin, &["rev-parse", "refs/heads/halterio/delete-notes"])? == head,
        "origin doesn't have the branch"
    );
    ensure!(
        git(&origin, &["rev-list", "--count", "refs/heads/main"])? == "5",
        "main on origin moved"
    );
    ensure!(
        git(&repo, &["rev-parse", "--abbrev-ref", "@{u}"])? == "origin/halterio/delete-notes",
        "upstream not moved to the branch's own name"
    );
    println!("PASS");
    Ok(())
}
