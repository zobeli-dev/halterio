//! "Save as template…" driven with real clicks and keys against an engine
//! that answers only when asked.

use super::save_template::SAVE_LABEL;
use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime, toasts};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

struct Bench {
    _dir: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    requests: Receiver<String>,
    replies: Sender<String>,
    shell: Entity<Shell>,
}

impl Bench {
    /// Bug `b` on `device`, its dialog open and its rules asked for.
    fn open<'a>(
        cx: &'a mut TestAppContext,
        device: &'static str,
    ) -> (Self, &'a mut VisualTestContext) {
        let runtime = runtime();
        let (engine, requests, replies) = {
            let _guard = runtime.enter();
            fake_engine()
        };
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        let (dir, shell, cx) = setup(cx);
        change(&shell, cx, |shell, _, cx| {
            seed(shell, cx);
            shell.state.update(cx, |state, _| {
                state.set_test_engine(engine);
                state.sidebar_preferences.hive[0].purpose = Some("Keep it green".into());
                let bug = state.chats.iter_mut().find(|chat| chat.id == "b").unwrap();
                bug.device_id = device.into();
            });
            shell.run_hive_action(HiveAction::SaveTemplate("b".into()), cx);
        });
        settled(&shell, cx);
        let bench = Self {
            _dir: dir,
            runtime,
            requests,
            replies,
            shell,
        };
        (bench, cx)
    }

    /// The next `method` request.
    fn next(&mut self, method: &str, cx: &mut VisualTestContext) -> Option<Value> {
        cx.run_until_parked();
        std::iter::from_fn(|| self.requests.try_recv().ok())
            .map(|request| serde_json::from_str::<Value>(&request).unwrap())
            .find(|request| request["method"] == method)
    }

    fn reply(&self, request: &Value, answer: Value, cx: &mut VisualTestContext) {
        let mut reply = answer;
        reply["id"] = request["id"].clone();
        self.runtime.block_on(async {
            self.replies.send(reply.to_string()).await.unwrap();
            while self.replies.capacity() < self.replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
        settled(&self.shell, cx);
    }

    fn give_rules(&mut self, rules: &str, crew: Value, cx: &mut VisualTestContext) {
        let read = self.next(methods::HIVE_FILES, cx).expect("RULES.md");
        assert_eq!(read["params"]["file"], "RULES.md");
        self.reply(
            &read,
            json!({"ok": {"name": "RULES.md", "content": rules}}),
            cx,
        );
        let read = self.next(methods::HIVE_FILES, cx).expect("CREW.md");
        assert_eq!(read["params"]["file"], "CREW.md");
        self.reply(&read, crew, cx);
    }

    fn is_open(&self, cx: &mut VisualTestContext) -> bool {
        self.shell
            .read_with(cx, |shell, _| shell.hive.save_template.is_some())
    }
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    cx.debug_bounds(selector).is_some()
}

/// Read from the bug's own computer, each rule listed; one unticked stays
/// out of what is saved, and the rest goes as it was.
#[gpui::test]
fn a_bug_is_saved_with_the_rules_left_ticked(cx: &mut TestAppContext) {
    let (mut bench, cx) = Bench::open(cx, "remote");
    let read = bench.next(methods::HIVE_FILES, cx).expect("RULES.md");
    assert_eq!(
        read["params"],
        json!({"chatId": "b", "file": "RULES.md", "targetDeviceId": "remote"})
    );
    // Nothing is saved before its rules are in.
    press(&bench.shell.clone(), cx, "save-template-confirm");
    assert!(bench.next(methods::MUTATE, cx).is_none());
    bench.reply(
        &read,
        json!({"ok": {"name": "RULES.md",
            "content": "# Rules for b\n- Never push.\n- The staging key is in 1Password.\n"}}),
        cx,
    );
    let read = bench.next(methods::HIVE_FILES, cx).expect("CREW.md");
    bench.reply(
        &read,
        json!({"ok": {"name": "CREW.md", "content": "- Run the tests.\n"}}),
        cx,
    );
    assert!(shown(cx, "template-rule-0") && shown(cx, "template-crew-0"));
    assert!(shown(cx, "save-template-note"), "it says where it goes");
    let shell = bench.shell.clone();
    press(&shell, cx, "template-rule-1");
    // Off and on again: nothing is lost by a wrong click.
    press(&shell, cx, "template-crew-0");
    press(&shell, cx, "template-crew-0");
    press(&shell, cx, "save-template-confirm");
    let save = bench.next(methods::MUTATE, cx).expect("saveHiveTemplate");
    let params = &save["params"];
    let id = params["id"].as_str().unwrap();
    assert!(
        halterio_proto::hive::own_templates::valid_own_id(id),
        "{id}"
    );
    assert_eq!(
        *params,
        json!({
            "op": "saveHiveTemplate", "id": id, "name": "b", "description": "",
            "purpose": "Keep it green", "rules": ["Never push."], "crew": ["Run the tests."],
        })
    );
    assert!(bench.is_open(cx), "open until it is saved");
    bench.reply(&save, json!({"ok": {}}), cx);
    assert!(!bench.is_open(cx));
    assert_eq!(toasts(cx), ["Saved the template “b”. New bug offers it."]);
    shell.read_with(cx, |shell, cx| {
        let own = &shell.state.read(cx).sidebar_preferences.hive_templates;
        assert_eq!(own.len(), 1, "New bug offers it at once");
    });
}

/// A bug that never wrote its rules has none: no error, and the template
/// keeps what it is for.
#[gpui::test]
fn a_bug_without_rules_is_saved_too(cx: &mut TestAppContext) {
    let (mut bench, cx) = Bench::open(cx, "local");
    let read = bench.next(methods::HIVE_FILES, cx).unwrap();
    assert!(read["params"].get("targetDeviceId").is_none());
    bench.reply(&read, json!({"ok": {"home": "", "files": []}}), cx);
    let read = bench.next(methods::HIVE_FILES, cx).unwrap();
    bench.reply(&read, json!({"err": "There is no file CREW.md"}), cx);
    assert!(!shown(cx, "save-template-unread"));
    press(&bench.shell.clone(), cx, "save-template-confirm");
    let save = bench.next(methods::MUTATE, cx).unwrap();
    assert_eq!(save["params"]["rules"], json!([]));
    // Refused: the dialog stays, with the reason and the button back.
    bench.reply(&save, json!({"err": "disk full"}), cx);
    assert!(bench.is_open(cx));
    assert!(shown(cx, "save-template-error"));
    press(&bench.shell.clone(), cx, "save-template-confirm");
    let again = bench.next(methods::MUTATE, cx).unwrap();
    assert_eq!(again["params"]["id"], save["params"]["id"], "the same one");
}

/// Its computer can't be reached, or is too old: it says so, offers to try
/// again, and saves nothing meanwhile.
#[gpui::test]
fn rules_that_cant_be_read_say_what_to_do(cx: &mut TestAppContext) {
    let (mut bench, cx) = Bench::open(cx, "remote");
    let shell = bench.shell.clone();
    for (err, says) in [
        ("connection closed", "read the bug’s rules"),
        (
            "forbidden: HiveFiles is not available to paired devices",
            "Build server has an older Halterio",
        ),
    ] {
        let read = bench.next(methods::HIVE_FILES, cx).expect("a read");
        bench.reply(&read, json!({ "err": err }), cx);
        assert!(shown(cx, "save-template-unread"), "{err}");
        let line = shell.read_with(cx, |shell, _| shell.save_template_unread().unwrap());
        assert!(line.contains(says), "{err}: {line}");
        press(&shell, cx, "save-template-confirm");
        press(&shell, cx, "save-template-retry");
    }
    bench.give_rules("- Never push.\n", json!({"ok": {"content": ""}}), cx);
    assert!(shown(cx, "template-rule-0"));
    // A late reply after it closed opens nothing.
    change(&shell, cx, |shell, _, cx| {
        assert!(shell.close_hive_overlay(cx));
        shell.open_save_template("b".into(), cx);
    });
    let read = bench.next(methods::HIVE_FILES, cx).unwrap();
    change(&shell, cx, |shell, _, cx| {
        shell.close_hive_overlay(cx);
    });
    bench.reply(&read, json!({"ok": {"content": "- Late.\n"}}), cx);
    assert!(!bench.is_open(cx));
}

/// Too much for a template: it says what to leave out, and leaving it out
/// is enough.
#[gpui::test]
fn too_long_says_what_to_leave_out(cx: &mut TestAppContext) {
    let (mut bench, cx) = Bench::open(cx, "local");
    let shell = bench.shell.clone();
    let long = format!("- {}\n- Never push.\n", "x".repeat(401));
    bench.give_rules(&long, json!({"ok": {"content": ""}}), cx);
    assert!(shown(cx, "save-template-error"));
    press(&shell, cx, "save-template-confirm");
    assert!(bench.next(methods::MUTATE, cx).is_none());
    press(&shell, cx, "template-rule-0");
    assert!(!shown(cx, "save-template-error"));
    press(&shell, cx, "save-template-confirm");
    let save = bench.next(methods::MUTATE, cx).unwrap();
    assert_eq!(save["params"]["rules"], json!(["Never push."]));
}

/// The menu offers it only where this computer's engine keeps templates.
#[gpui::test]
fn the_menu_offers_it_only_with_the_capability(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        assert!(!save_template::offered(shell.state.read(cx)), "no engine");
        for knows in [false, true] {
            let (engine, _requests, _replies) = fake_engine();
            let engine = engine.with_test_engine_info(|info| {
                info.capabilities
                    .retain(|capability| capability != HIVE_OUTCOMES_V1);
                if knows {
                    info.capabilities.push(HIVE_OUTCOMES_V1.into());
                }
            });
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
            assert_eq!(save_template::offered(shell.state.read(cx)), knows);
        }
    });
    assert_eq!(SAVE_LABEL, "Save as template…");
}
