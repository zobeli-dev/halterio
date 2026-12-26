//! A bug's rules edited by hand in its Overview (`file_edit`), driven with
//! real clicks and keys against an engine that answers only when asked.

use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::hive::EDIT_CONFLICT;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

const RULES: &str = "# Rules for b\n- Never push to main.\n";

fn listing() -> halterio_proto::hive::HomeFiles {
    let file = |name: &str, preview: &str| halterio_proto::hive::HomeFile {
        name: name.into(),
        bytes: preview.len() as u64,
        modified_ms: Utc::now().timestamp_millis() - 60_000,
        preview: preview.into(),
        tidied: None,
    };
    halterio_proto::hive::HomeFiles {
        home: "/data/hive/b".into(),
        files: vec![file("RULES.md", RULES), file("NOTES.md", "# Notes\n")],
    }
}

/// Bug `b` with `open` open in its Overview, on `device`.
fn open<'a>(
    cx: &'a mut TestAppContext,
    engine: Option<crate::state::EngineHandle>,
    device: &str,
    open: &str,
    text: &str,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.state.update(cx, |state, _| {
            if let Some(engine) = engine {
                state.set_test_engine(engine);
            }
            let bug = state.chats.iter_mut().find(|chat| chat.id == "b").unwrap();
            bug.device_id = device.into();
        });
        shell.fixture_hive_overview("b".into(), listing(), Some((open.into(), text.into())), cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    (dir, shell, cx)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    redraw(cx);
    cx.debug_bounds(selector).is_some()
}

/// The requests for `method` sent so far.
fn sent(requests: &mut Receiver<String>, method: &str) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == method)
        .collect()
}

fn reply(runtime: &tokio::runtime::Runtime, replies: &Sender<String>, cx: &mut VisualTestContext, reply: Value) {
    runtime.block_on(async {
        replies.send(reply.to_string()).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
}

fn editor_text(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    shell.read_with(cx, |shell, cx| {
        shell
            .hive
            .overview
            .edits
            .text("b", "RULES.md", cx)
    })
}

#[gpui::test]
fn edit_is_offered_only_on_the_rule_files(cx: &mut TestAppContext) {
    let (_dir, _shell, cx) = open(cx, None, "local", "NOTES.md", "# Notes\n");
    assert!(shown(cx, "hive-overview-file-markdown"));
    assert!(!shown(cx, "hive-file-edit"), "the notes are the lead’s");
}

#[gpui::test]
fn the_rules_are_saved_on_the_bugs_host_from_what_was_opened(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = open(cx, Some(engine), "remote", "RULES.md", RULES);
    assert!(shown(cx, "hive-file-edit"));
    press(&shell, cx, "hive-file-edit");
    assert!(shown(cx, "hive-file-editor"));
    assert!(!shown(cx, "hive-file-edit"), "one edit at a time");
    assert!(!shown(cx, "hive-overview-file-markdown"));
    assert_eq!(editor_text(&shell, cx).as_deref(), Some(RULES));

    // Typed at the end; Enter starts a new line.
    cx.simulate_input("- Drafts only.");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("- Ask first.");
    settled(&shell, cx);
    let typed = format!("{RULES}- Drafts only.\n- Ask first.");
    assert_eq!(editor_text(&shell, cx).as_deref(), Some(typed.as_str()));

    // A read of the files from before the save, still on its way.
    let stale = sent(&mut requests, methods::HIVE_FILES);
    assert_eq!(stale.len(), 1, "{stale:?}");
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0]["params"],
        json!({"chatId": "b", "file": "RULES.md", "content": typed, "base": RULES,
            "targetDeviceId": "remote"})
    );
    // Saving twice sends nothing more.
    press(&shell, cx, "hive-file-save");
    assert!(sent(&mut requests, methods::WRITE_HIVE_FILE).is_empty());

    reply(
        &runtime,
        &replies,
        cx,
        json!({"id": writes[0]["id"], "ok": {"name": "RULES.md", "bytes": 60, "modifiedMs": 1, "preview": typed}}),
    );
    assert!(!shown(cx, "hive-file-editor"), "the editor closes");
    assert!(shown(cx, "hive-overview-file-markdown"));
    assert_eq!(editor_text(&shell, cx), None);
    // The view shows what was saved, and reads the listing again.
    let shown_text = shell.read_with(cx, |shell, _| {
        shell.hive.overview.markdown.source().map(str::to_owned)
    });
    let saved = format!("{typed}\n");
    assert_eq!(shown_text.as_deref(), Some(saved.as_str()));
    let fresh = sent(&mut requests, methods::HIVE_FILES);
    assert_eq!(fresh.len(), 1, "the listing is read again: {fresh:?}");

    // The read from before the save answers with the old text: dropped.
    reply(&runtime, &replies, cx, json!({"id": stale[0]["id"], "ok": listing()}));
    let stale_file: Vec<Value> = sent(&mut requests, methods::HIVE_FILES);
    for read in &stale_file {
        reply(&runtime, &replies, cx, json!({"id": read["id"], "ok": {"name": "RULES.md", "content": RULES}}));
    }
    redraw(cx);
    let shown_text = shell.read_with(cx, |shell, _| {
        shell.hive.overview.markdown.source().map(str::to_owned)
    });
    assert_eq!(shown_text.as_deref(), Some(saved.as_str()), "not the text from before");
}

#[gpui::test]
fn a_conflict_keeps_the_draft_until_the_new_version_is_loaded(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = open(cx, Some(engine), "local", "RULES.md", RULES);
    press(&shell, cx, "hive-file-edit");
    cx.simulate_input("- Mine.");
    settled(&shell, cx);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    assert!(writes[0]["params"].get("targetDeviceId").is_none(), "a bug on this computer");
    reply(&runtime, &replies, cx, json!({"id": writes[0]["id"], "err": EDIT_CONFLICT}));

    assert!(shown(cx, "hive-file-editor"), "the draft stays");
    assert!(shown(cx, "hive-file-edit-error"));
    assert_eq!(
        editor_text(&shell, cx).as_deref(),
        Some(format!("{RULES}- Mine.").as_str())
    );
    // Leaving and coming back keeps it.
    press(&shell, cx, "hive-overview-back");
    change(&shell, cx, |shell, _, cx| shell.open_hive_file("b".into(), Some("RULES.md".into()), cx));
    settled(&shell, cx);
    assert!(shown(cx, "hive-file-editor"));

    sent(&mut requests, methods::HIVE_FILES);
    press(&shell, cx, "hive-file-load-new");
    let reads: Vec<Value> = sent(&mut requests, methods::HIVE_FILES)
        .into_iter()
        .filter(|read| read["params"]["file"] == "RULES.md")
        .collect();
    let lead = "# Rules for b\n- Never push to main.\n- The lead’s rule.\n";
    for read in &reads {
        reply(&runtime, &replies, cx, json!({"id": read["id"], "ok": {"name": "RULES.md", "content": lead}}));
    }
    assert!(!reads.is_empty());
    assert_eq!(editor_text(&shell, cx).as_deref(), Some(lead));
    assert!(!shown(cx, "hive-file-edit-error"));

    // Its next save starts from the new version.
    change(&shell, cx, |shell, _, cx| {
        shell.hive.overview.edits.set_text("b", "RULES.md", format!("{lead}- Mine again.\n"), cx);
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["params"]["base"], lead);
    reply(&runtime, &replies, cx, json!({"id": writes[0]["id"], "err": EDIT_CONFLICT}));

    // Cancel drops the draft.
    press(&shell, cx, "hive-file-cancel");
    assert!(!shown(cx, "hive-file-editor"));
    assert_eq!(editor_text(&shell, cx), None);
}

#[gpui::test]
fn an_older_host_says_to_update_it(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = open(cx, Some(engine), "remote", "RULES.md", RULES);
    press(&shell, cx, "hive-file-edit");
    change(&shell, cx, |shell, _, cx| {
        shell.hive.overview.edits.set_text("b", "RULES.md", "- One.\n".into(), cx);
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    reply(
        &runtime,
        &replies,
        cx,
        json!({"id": writes[0]["id"], "err": "forbidden: WriteHiveFile is not available to paired devices"}),
    );
    let error = shell.read_with(cx, |shell, _| shell.hive.overview.edits.error("b", "RULES.md"));
    assert_eq!(
        error.as_deref(),
        Some("Update Build server to edit rules here. Or ask b to change them.")
    );
    assert!(!shown(cx, "hive-file-load-new"), "nothing to load");
    assert_eq!(editor_text(&shell, cx).as_deref(), Some("- One.\n"), "the draft stays");
}

#[gpui::test]
fn text_typed_while_saving_stays_a_draft(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = open(cx, Some(engine), "remote", "RULES.md", RULES);
    press(&shell, cx, "hive-file-edit");
    cx.simulate_input("- Drafts only.");
    settled(&shell, cx);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    let sent_text = format!("{RULES}- Drafts only.");
    assert_eq!(writes[0]["params"]["content"], sent_text);

    // The computer is waking; the person adds a rule meanwhile.
    let more = format!("{sent_text}\n- Ask first.");
    change(&shell, cx, |shell, _, cx| {
        shell.hive.overview.edits.set_text("b", "RULES.md", more.clone(), cx);
    });
    settled(&shell, cx);
    assert!(sent(&mut requests, methods::WRITE_HIVE_FILE).is_empty(), "nothing sent while saving");
    reply(
        &runtime,
        &replies,
        cx,
        json!({"id": writes[0]["id"], "ok": {"name": "RULES.md", "bytes": 60, "modifiedMs": 1, "preview": sent_text}}),
    );
    assert!(shown(cx, "hive-file-editor"), "the rest isn’t lost");
    assert_eq!(editor_text(&shell, cx).as_deref(), Some(more.as_str()));
    assert!(!shown(cx, "hive-file-edit-error"));

    // Its next save starts from what the first one saved.
    sent(&mut requests, methods::HIVE_FILES);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["params"]["base"], format!("{sent_text}\n"));
    assert_eq!(writes[0]["params"]["content"], more);
}

#[gpui::test]
fn a_late_reply_leaves_an_edit_opened_again_alone(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = open(cx, Some(engine), "remote", "RULES.md", RULES);
    press(&shell, cx, "hive-file-edit");
    cx.simulate_input("- Drafts only.");
    settled(&shell, cx);
    press(&shell, cx, "hive-file-save");
    let writes = sent(&mut requests, methods::WRITE_HIVE_FILE);
    assert_eq!(writes.len(), 1);

    // Cancel, then Edit again before the reply.
    press(&shell, cx, "hive-file-cancel");
    press(&shell, cx, "hive-file-edit");
    change(&shell, cx, |shell, _, cx| {
        shell.hive.overview.edits.set_text("b", "RULES.md", "- Another.\n".into(), cx);
    });
    settled(&shell, cx);
    reply(&runtime, &replies, cx, json!({"id": writes[0]["id"], "err": EDIT_CONFLICT}));
    assert_eq!(editor_text(&shell, cx).as_deref(), Some("- Another.\n"));
    let error = shell.read_with(cx, |shell, _| shell.hive.overview.edits.error("b", "RULES.md"));
    assert_eq!(error, None, "the old save’s refusal isn’t this edit’s");
}
