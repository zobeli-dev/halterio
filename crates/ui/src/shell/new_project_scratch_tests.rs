use super::*;
use gpui::TestAppContext;

/// The engine side of a shell under test, as in the folder-search tests:
/// ListFolders answers with an empty `/home/me`; methods not being awaited
/// answer `{}`.
struct FakeEngine {
    runtime: tokio::runtime::Runtime,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
}

impl FakeEngine {
    fn take(&mut self, method: &str, cx: &mut TestAppContext) -> Vec<serde_json::Value> {
        let mut found = Vec::new();
        loop {
            cx.run_until_parked();
            let Ok(request) = self.requests.try_recv() else {
                return found;
            };
            let request: serde_json::Value = serde_json::from_str(&request).unwrap();
            if request["method"] == method {
                found.push(request);
            } else if request["method"] == methods::LIST_FOLDERS {
                let path = request["params"]["path"].as_str().unwrap_or("/home/me");
                self.reply(
                    &request,
                    serde_json::json!({ "path": path, "entries": [
                        { "name": "code", "isDir": true, "isRepo": false }
                    ] }),
                );
            } else {
                self.reply(&request, serde_json::json!({}));
            }
        }
    }

    fn reply(&self, request: &serde_json::Value, ok: serde_json::Value) {
        self.send(serde_json::json!({ "id": request["id"], "ok": ok }));
    }

    fn fail(&self, request: &serde_json::Value, err: &str) {
        self.send(serde_json::json!({ "id": request["id"], "err": err }));
    }

    fn send(&self, reply: serde_json::Value) {
        self.runtime.block_on(async {
            self.replies.send(reply.to_string()).await.unwrap();
            while self.replies.capacity() < self.replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
    }
}

fn device(id: &str) -> Device {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": format!("{id} box"), "platform": "linux", "lastSeenAt": null,
    }))
    .unwrap()
}

/// A shell with New project open on `device_id` in its Home folder, and
/// New project here… opened with `query` typed.
fn form(
    cx: &mut TestAppContext,
    device_id: &str,
    query: &str,
) -> (gpui::WindowHandle<Shell>, tempfile::TempDir, FakeEngine) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (out, requests) = tokio::sync::mpsc::channel(64);
    let (replies, inbound) = tokio::sync::mpsc::channel(64);
    let engine = {
        let _guard = runtime.enter();
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
    };
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
    });
    let data_dir = dir.path().to_path_buf();
    let window = cx.add_window(|_, cx| {
        let state = cx.new(|_| crate::state::AppState::new());
        Shell::new(
            state,
            crate::EngineBootConfig {
                data_dir,
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: halterio_proto::HarnessId::Mock,
            },
            cx,
        )
    });
    let picked = device(device_id);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.local_device_id = Some("local".into());
                state.devices = vec![picked.clone()];
                state.set_test_engine(engine);
            });
            shell.open_add_space(cx);
            shell.add_space_pick_device(picked, cx);
            // Locations: Home is the first row.
            shell.add_space_open_active(cx);
        })
        .unwrap();
    let mut fake = FakeEngine {
        runtime,
        requests,
        replies,
    };
    fake.take("-", cx);
    window
        .update(cx, |shell, _, cx| {
            let search = shell.add_space.as_ref().unwrap().search.clone();
            search.update(cx, |input, cx| input.set_text(query, cx));
        })
        .unwrap();
    fake.take("-", cx);
    window
        .update(cx, |shell, _, cx| shell.add_space_open_scratch(cx))
        .unwrap();
    (window, dir, fake)
}

fn read<T>(
    window: gpui::WindowHandle<Shell>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&ScratchForm, &App) -> T,
) -> T {
    window
        .read_with(cx, |shell, cx| {
            f(
                shell
                    .add_space
                    .as_ref()
                    .and_then(|flow| flow.scratch.as_ref())
                    .expect("the form is open"),
                cx,
            )
        })
        .unwrap()
}

fn answer_status(engine: &mut FakeEngine, cx: &mut TestAppContext, status: serde_json::Value) {
    let asked = engine.take(methods::GITHUB_CLI_STATUS, cx);
    assert_eq!(asked.len(), 1, "the form asks once when it opens");
    engine.reply(&asked[0], status);
    cx.run_until_parked();
}

#[gpui::test]
fn creates_a_private_github_project_on_the_picked_computer(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "remote", "weather app");
    let asked = engine.take(methods::GITHUB_CLI_STATUS, cx);
    assert_eq!(asked[0]["params"]["targetDeviceId"], "remote");
    // Nothing is made before the computer has answered.
    assert!(!read(window, cx, |form, cx| form.can_create(cx)));
    engine.reply(
        &asked[0],
        serde_json::json!({ "state": "ready", "login": "octo" }),
    );
    cx.run_until_parked();
    assert_eq!(
        read(window, cx, |form, cx| (form.folder(cx), form.parent.clone())),
        (Some("weather-app".to_string()), "/home/me".to_string())
    );
    window
        .update(cx, |shell, _, cx| {
            shell.toggle_new_project_github(cx);
            shell.submit_new_project_scratch(cx);
        })
        .unwrap();
    let create = engine.take(methods::CREATE_REPO, cx);
    assert_eq!(create.len(), 1);
    let params = &create[0]["params"];
    assert_eq!(params["name"], "weather app");
    assert_eq!(params["parent"], "/home/me");
    assert_eq!(params["github"], serde_json::json!({ "private": true }));
    assert_eq!(params["targetDeviceId"], "remote");
    assert!(read(window, cx, |form, _| form.busy));
    engine.reply(
        &create[0],
        serde_json::json!({
            "path": "/home/me/weather-app", "name": "weather-app", "defaultBranch": "main",
            "github": { "url": "https://github.com/octo/weather-app" },
        }),
    );
    // The folder becomes the project on that computer.
    let mutate = engine.take(methods::MUTATE, cx);
    assert_eq!(mutate.len(), 1);
    assert_eq!(mutate[0]["params"]["op"], "createSpace");
    assert_eq!(mutate[0]["params"]["path"], "/home/me/weather-app");
    assert_eq!(mutate[0]["params"]["deviceId"], "remote");
    let toasts = cx.update(|cx| crate::toast::messages(cx));
    assert!(
        toasts
            .iter()
            .any(|toast| toast.as_ref() == "Created octo/weather-app on GitHub."),
        "{toasts:?}"
    );
}

#[gpui::test]
fn public_only_when_ticked_and_never_without_github(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "site");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    window
        .update(cx, |shell, _, cx| {
            // Public is offered only once GitHub is ticked.
            shell.toggle_new_project_public(cx);
            assert!(!shell.new_project_scratch_mut().unwrap().public);
            shell.toggle_new_project_github(cx);
            shell.toggle_new_project_public(cx);
            shell.submit_new_project_scratch(cx);
        })
        .unwrap();
    let create = engine.take(methods::CREATE_REPO, cx);
    assert_eq!(
        create[0]["params"]["github"],
        serde_json::json!({ "private": false })
    );
    // This computer: no targetDeviceId.
    assert!(create[0]["params"].get("targetDeviceId").is_none());
}

#[gpui::test]
fn without_gh_the_box_stays_off_and_the_local_project_is_still_made(cx: &mut TestAppContext) {
    for status in [
        serde_json::json!({ "state": "signedOut" }),
        serde_json::json!({ "state": "missing" }),
    ] {
        let (window, _dir, mut engine) = form(cx, "local", "notes");
        answer_status(&mut engine, cx, status);
        window
            .update(cx, |shell, _, cx| {
                shell.toggle_new_project_github(cx);
                assert!(!shell.new_project_scratch_mut().unwrap().github);
                shell.submit_new_project_scratch(cx);
            })
            .unwrap();
        let create = engine.take(methods::CREATE_REPO, cx);
        assert_eq!(create.len(), 1);
        assert!(create[0]["params"].get("github").is_none());
    }
}

#[gpui::test]
fn the_reason_names_the_computer_gh_was_checked_on(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "remote", "notes");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "missing" }));
    assert_eq!(
        read(window, cx, |form, _| form.github_reason()).as_deref(),
        Some("Install the GitHub CLI (gh) on remote box to create a repository.")
    );
    let (window, _dir, mut engine) = form(cx, "local", "notes");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "signedOut" }));
    assert_eq!(
        read(window, cx, |form, _| form.github_reason()).as_deref(),
        Some("Sign in to the GitHub CLI on this computer first (gh auth login).")
    );
}

#[gpui::test]
fn back_and_esc_wait_while_creating(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "app");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    window
        .update(cx, |shell, _, cx| {
            shell.toggle_new_project_github(cx);
            shell.submit_new_project_scratch(cx);
            // Back (and Esc, the same call) during Creating… keeps the form
            // and the task that holds the reply.
            shell.back_from_new_project_scratch(cx);
        })
        .unwrap();
    assert!(read(window, cx, |form, _| form.busy));
    let create = engine.take(methods::CREATE_REPO, cx);
    engine.reply(
        &create[0],
        serde_json::json!({
            "path": "/home/me/app", "name": "app", "defaultBranch": "main",
            "github": { "url": "https://github.com/octo/app" },
        }),
    );
    // The reply still lands: the folder becomes the project, the form closes.
    let mutate = engine.take(methods::MUTATE, cx);
    assert_eq!(mutate[0]["params"]["path"], "/home/me/app");
    let open = window
        .read_with(cx, |shell, _| {
            shell
                .add_space
                .as_ref()
                .is_some_and(|flow| flow.scratch.is_some())
        })
        .unwrap();
    assert!(!open);
    // Before Create, Back closes the form as before.
    let (window, _dir, mut engine) = form(cx, "local", "app");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    window
        .update(cx, |shell, _, cx| shell.back_from_new_project_scratch(cx))
        .unwrap();
    let open = window
        .read_with(cx, |shell, _| {
            shell
                .add_space
                .as_ref()
                .is_some_and(|flow| flow.scratch.is_some())
        })
        .unwrap();
    assert!(!open);
}

#[gpui::test]
fn the_relay_refusal_turns_github_off_but_allows_the_folder(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "remote", "app");
    let asked = engine.take(methods::GITHUB_CLI_STATUS, cx);
    engine.fail(&asked[0], GITHUB_OVER_RELAY_REFUSAL);
    cx.run_until_parked();
    assert_eq!(
        read(window, cx, |form, cx| (
            form.check.clone(),
            form.github_reason(),
            form.can_create(cx)
        )),
        (
            GhCheck::Unavailable(GITHUB_OVER_RELAY_REFUSAL.into()),
            Some(GITHUB_OVER_RELAY_REFUSAL.into()),
            true
        )
    );
}

#[gpui::test]
fn an_older_computer_is_asked_to_update_instead(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "remote", "app");
    let asked = engine.take(methods::GITHUB_CLI_STATUS, cx);
    engine.fail(&asked[0], "unknown method: GithubCliStatus");
    cx.run_until_parked();
    assert_eq!(read(window, cx, |form, _| form.check.clone()), GhCheck::Outdated);
    window
        .update(cx, |shell, _, cx| shell.submit_new_project_scratch(cx))
        .unwrap();
    // An old engine would drop `parent` and make the folder elsewhere.
    assert!(engine.take(methods::CREATE_REPO, cx).is_empty());
}

#[gpui::test]
fn a_github_failure_still_lands_in_the_project(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "app");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    window
        .update(cx, |shell, _, cx| {
            shell.toggle_new_project_github(cx);
            shell.submit_new_project_scratch(cx);
        })
        .unwrap();
    let create = engine.take(methods::CREATE_REPO, cx);
    engine.reply(
        &create[0],
        serde_json::json!({
            "path": "/home/me/app", "name": "app", "defaultBranch": "main",
            "github": { "error": "You already have a GitHub repository named app." },
        }),
    );
    let mutate = engine.take(methods::MUTATE, cx);
    assert_eq!(mutate[0]["params"]["path"], "/home/me/app");
    let toasts = cx.update(|cx| crate::toast::messages(cx));
    assert!(
        toasts.iter().any(|toast| toast.as_ref()
            == "Couldn’t create the GitHub repository. You already have a GitHub repository named app."),
        "{toasts:?}"
    );
}

#[gpui::test]
fn a_local_failure_stays_on_the_form(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "code");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "missing" }));
    window
        .update(cx, |shell, _, cx| shell.submit_new_project_scratch(cx))
        .unwrap();
    let create = engine.take(methods::CREATE_REPO, cx);
    engine.fail(&create[0], "A folder named code is already in /home/me.");
    cx.run_until_parked();
    let (busy, error) = read(window, cx, |form, _| (form.busy, form.error.clone()));
    assert!(!busy);
    assert_eq!(
        error.as_deref(),
        Some("Couldn’t create the project. A folder named code is already in /home/me.")
    );
    assert!(engine.take(methods::MUTATE, cx).is_empty());
}

#[gpui::test]
fn names_that_cant_be_a_folder_are_refused_before_asking(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "..");
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    assert_eq!(read(window, cx, |form, cx| form.folder(cx)), None);
    window
        .update(cx, |shell, _, cx| shell.submit_new_project_scratch(cx))
        .unwrap();
    assert!(engine.take(methods::CREATE_REPO, cx).is_empty());
    assert!(read(window, cx, |form, _| form.error.is_some()));
}

#[gpui::test]
fn a_path_query_is_not_used_as_the_name(cx: &mut TestAppContext) {
    let (window, _dir, mut engine) = form(cx, "local", "/mnt/data");
    // The path query browsed nowhere new (the listing answers for it), and
    // the form starts empty instead of naming a folder "-mnt-data".
    answer_status(&mut engine, cx, serde_json::json!({ "state": "ready" }));
    let name = read(window, cx, |form, cx| form.name.read(cx).text().to_owned());
    assert_eq!(name, "");
}

#[test]
fn github_labels_drop_the_host() {
    assert_eq!(
        github_label("https://github.com/octo/app"),
        "octo/app"
    );
    assert_eq!(
        github_label("https://github.com/octo/app.git\n"),
        "octo/app"
    );
}
