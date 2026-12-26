//! Forking a Claude Code session at a message (plan Q12).
//!
//! Claude Code keeps each session as `<config>/projects/<cwd-slug>/<id>.jsonl`:
//! one record per line, the conversation records (`user`, `assistant`,
//! `attachment`, `system`) chained by `uuid` → `parentUuid`; `--resume`
//! loads the chain that ends at the newest record. A fork is a new file
//! holding that chain cut before a user prompt, every record's `sessionId`
//! rewritten to the new id (what the CLI's own `--fork-session` does,
//! without running a turn). Bookkeeping records with no `uuid` (queue
//! operations, cost state, the last prompt) stay behind. The source file
//! is only read.
//!
//! Verified against Claude Code 2.1.319 (the recording in
//! `crates/engine/tests/fixtures/session_import/`), and live:
//! `crates/engine/tests/chat_fork_live.rs` resumes a fork with the real CLI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{ForkedSession, HarnessError, SessionFork, fork_prompt_matches};

/// Longest slug Claude Code writes as-is; longer cwd slugs get a hash
/// suffix this module doesn't reproduce.
const MAX_SLUG: usize = 200;

/// `cwd` as Claude Code names its project folder: every character outside
/// `[A-Za-z0-9]` becomes `-`.
pub(crate) fn project_slug(cwd: &str) -> Option<String> {
    let slug: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    (!cwd.is_empty() && slug.len() <= MAX_SLUG).then_some(slug)
}

/// The session's file under `config_root`, wherever its project folder is.
fn session_file(config_root: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty()
        || !session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return None;
    }
    std::fs::read_dir(config_root.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(format!("{session_id}.jsonl")))
        .find(|file| file.is_file())
}

fn flag(record: &Value, key: &str) -> bool {
    record.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A prompt the person (or Halterio) sent: a `user` record carrying text
/// or an image, not a tool result and not CLI-injected context.
fn prompt_text(record: &Value) -> Option<String> {
    if record.get("type").and_then(Value::as_str) != Some("user")
        || flag(record, "isMeta")
        || flag(record, "isSidechain")
        || flag(record, "isCompactSummary")
    {
        return None;
    }
    match record.pointer("/message/content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let mut prompt = false;
            let mut text = Vec::new();
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        prompt = true;
                        text.extend(block.get("text").and_then(Value::as_str));
                    }
                    Some("image") => prompt = true,
                    _ => {}
                }
            }
            prompt.then(|| text.join("\n"))
        }
        _ => None,
    }
}

/// The records of the conversation `--resume` would load, oldest first:
/// the chain ending at the newest main-conversation record.
fn active_chain(records: &[Value]) -> Vec<&Value> {
    let uuid = |r: &Value| r.get("uuid").and_then(Value::as_str).map(str::to_owned);
    let by_uuid: HashMap<String, &Value> =
        records.iter().filter_map(|r| Some((uuid(r)?, r))).collect();
    let Some(mut at) = records
        .iter()
        .rev()
        .find(|r| uuid(r).is_some() && !flag(r, "isSidechain"))
    else {
        return Vec::new();
    };
    let mut chain = vec![at];
    let mut seen = std::collections::HashSet::new();
    while let Some(parent) = at.get("parentUuid").and_then(Value::as_str) {
        if !seen.insert(parent.to_owned()) {
            break;
        }
        match by_uuid.get(parent) {
            Some(record) => {
                chain.push(record);
                at = record;
            }
            None => break,
        }
    }
    chain.reverse();
    chain
}

/// The forked session's lines: `records`' active chain cut before the
/// `fork.drop_turns`-th prompt from the end, re-stamped `session_id`.
/// `None` when the chain doesn't hold that many prompts, the prompt at the
/// cut isn't `fork.expect`, or nothing would be left.
pub(crate) fn cut(records: &[Value], fork: &SessionFork, session_id: &str) -> Option<Vec<String>> {
    let chain = active_chain(records);
    let prompts: Vec<usize> = chain
        .iter()
        .enumerate()
        .filter(|(_, r)| prompt_text(r).is_some())
        .map(|(ix, _)| ix)
        .collect();
    let end = match fork.drop_turns {
        0 => chain.len(),
        drop => {
            let at = *prompts.get(prompts.len().checked_sub(drop)?)?;
            let native = prompt_text(chain[at]).unwrap_or_default();
            if let Some(expect) = &fork.expect
                && !fork_prompt_matches(&native, expect)
            {
                return None;
            }
            at
        }
    };
    if !prompts.iter().any(|&ix| ix < end) {
        return None;
    }
    Some(
        chain[..end]
            .iter()
            .map(|record| {
                let mut record = (*record).clone();
                if let Some(obj) = record.as_object_mut()
                    && obj.contains_key("sessionId")
                {
                    obj.insert("sessionId".into(), Value::String(session_id.to_owned()));
                }
                record.to_string()
            })
            .collect(),
    )
}

/// Fork `source` (in `config_root`) per `fork`. Blocking file work.
pub(crate) fn fork(
    config_root: &Path,
    source: &str,
    source_cwd: &str,
    fork: &SessionFork,
) -> Result<Option<ForkedSession>, HarnessError> {
    let Some(file) = session_file(config_root, source) else {
        return Ok(None);
    };
    // The fork lives in the project folder of the cwd it runs from.
    let dir = if fork.cwd == source_cwd || fork.cwd.is_empty() {
        file.parent().map(Path::to_path_buf)
    } else {
        project_slug(&fork.cwd).map(|slug| config_root.join("projects").join(slug))
    };
    let Some(dir) = dir else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&file)?;
    let records: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let session_id = uuid::Uuid::new_v4().to_string();
    let Some(lines) = cut(&records, fork, &session_id) else {
        return Ok(None);
    };
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(format!("{session_id}.jsonl"));
    let partial = dir.join(format!(".{session_id}.jsonl.partial"));
    std::fs::write(&partial, lines.join("\n") + "\n")?;
    std::fs::rename(&partial, &target)?;
    Ok(Some(ForkedSession { session_id }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn records() -> Vec<Value> {
        vec![
            json!({"type":"queue-operation","sessionId":"s"}),
            json!({"type":"user","uuid":"u1","parentUuid":null,"sessionId":"s","message":{"role":"user","content":"First question"}}),
            json!({"type":"attachment","uuid":"x1","parentUuid":"u1","sessionId":"s"}),
            json!({"type":"assistant","uuid":"a1","parentUuid":"x1","sessionId":"s","message":{"content":[{"type":"tool_use","id":"t"}]}}),
            json!({"type":"user","uuid":"r1","parentUuid":"a1","sessionId":"s","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}),
            json!({"type":"assistant","uuid":"a2","parentUuid":"r1","sessionId":"s","message":{"content":[{"type":"text","text":"done"}]}}),
            json!({"type":"last-prompt","sessionId":"s"}),
            json!({"type":"user","uuid":"u2","parentUuid":"a2","sessionId":"s","message":{"role":"user","content":[{"type":"text","text":"Second   question\nwith lines"}]}}),
            json!({"type":"assistant","uuid":"a3","parentUuid":"u2","sessionId":"s","message":{"content":[{"type":"text","text":"ok"}]}}),
            json!({"type":"user","uuid":"m1","parentUuid":"a3","isMeta":true,"sessionId":"s","message":{"content":"<local-command>"}}),
            json!({"type":"user","uuid":"u3","parentUuid":"m1","sessionId":"s","message":{"content":"Third"}}),
            json!({"type":"assistant","uuid":"a4","parentUuid":"u3","sessionId":"s","message":{"content":[{"type":"text","text":"three"}]}}),
        ]
    }

    fn uuids(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .map(|r| {
                assert_eq!(r["sessionId"], "new");
                r["uuid"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    fn at(drop_turns: usize, expect: Option<&str>) -> SessionFork {
        SessionFork {
            drop_turns,
            expect: expect.map(str::to_owned),
            cwd: "/w".into(),
        }
    }

    #[test]
    fn cuts_before_the_prompt_and_restamps_the_session() {
        let lines = cut(
            &records(),
            &at(2, Some("Second question with lines")),
            "new",
        )
        .unwrap();
        assert_eq!(uuids(&lines), ["u1", "x1", "a1", "r1", "a2"]);
        let lines = cut(&records(), &at(1, Some("Third")), "new").unwrap();
        assert_eq!(
            uuids(&lines),
            ["u1", "x1", "a1", "r1", "a2", "u2", "a3", "m1"]
        );
        let lines = cut(&records(), &at(0, None), "new").unwrap();
        assert_eq!(uuids(&lines).len(), 10);
    }

    #[test]
    fn refuses_a_cut_that_does_not_match_the_transcript() {
        // The transcript's message isn't the native prompt at the cut.
        assert!(cut(&records(), &at(1, Some("Something else")), "new").is_none());
        // More turns than the session has, or nothing left.
        assert!(cut(&records(), &at(4, None), "new").is_none());
        assert!(cut(&records(), &at(3, Some("First question")), "new").is_none());
    }

    #[test]
    fn follows_the_newest_branch_only() {
        let mut records = records();
        // An abandoned branch off a2 (an old rewind), written before u2.
        records.insert(
            6,
            json!({"type":"user","uuid":"b1","parentUuid":"a2","sessionId":"s","message":{"content":"Abandoned"}}),
        );
        let lines = cut(&records, &at(1, Some("Third")), "new").unwrap();
        assert!(!uuids(&lines).contains(&"b1".to_owned()));
    }

    #[test]
    fn slugs_match_claude_codes_project_folders() {
        assert_eq!(
            project_slug("/home/user/rec/proj").as_deref(),
            Some("-home-user-rec-proj")
        );
        assert_eq!(
            project_slug("/Users/me/.halterio/worktrees/app/brave_fox").as_deref(),
            Some("-Users-me--halterio-worktrees-app-brave-fox")
        );
        assert!(project_slug(&"a".repeat(201)).is_none());
    }

    #[test]
    fn writes_the_fork_next_to_the_source_or_under_the_new_cwd() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("projects/-src");
        std::fs::create_dir_all(&project).unwrap();
        let body: Vec<String> = records().iter().map(Value::to_string).collect();
        std::fs::write(project.join("s.jsonl"), body.join("\n")).unwrap();
        let mut spec = at(1, Some("Third"));
        spec.cwd = "/src".into();
        let same = fork(root.path(), "s", "/src", &spec).unwrap().unwrap();
        assert!(project.join(format!("{}.jsonl", same.session_id)).is_file());
        spec.cwd = "/wt/b".into();
        let moved = fork(root.path(), "s", "/src", &spec).unwrap().unwrap();
        assert!(
            root.path()
                .join(format!("projects/-wt-b/{}.jsonl", moved.session_id))
                .is_file()
        );
        // The source is untouched.
        assert_eq!(
            std::fs::read_to_string(project.join("s.jsonl")).unwrap(),
            body.join("\n")
        );
        assert!(
            fork(root.path(), "missing", "/src", &spec)
                .unwrap()
                .is_none()
        );
    }
}
