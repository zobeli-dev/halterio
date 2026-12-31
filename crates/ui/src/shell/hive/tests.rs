use super::dialog::{
    BugPlan, Home, Pick, home_line, offers_github_connect, plan_new_bug, project_rows, repo_rows,
};
use super::*;
use chrono::Duration as ChronoDuration;
use gpui::{TestAppContext, WindowHandle};

fn rollup(live: usize, needs_you: usize, running: usize) -> SideChatRollup {
    SideChatRollup {
        live,
        needs_you,
        running,
    }
}

fn line(attention: Option<&str>, quiet: Option<&str>) -> BugLine {
    BugLine {
        attention: attention.map(|text| text.to_owned().into()),
        quiet: quiet.map(|text| text.to_owned().into()),
    }
}

#[test]
fn a_bug_alone_says_what_it_is_doing() {
    let alone = SideChatRollup::default();
    assert_eq!(
        bug_line(ChatIndicator::Idle, alone, None),
        line(None, Some("No messages yet"))
    );
    assert_eq!(
        bug_line(
            ChatIndicator::Idle,
            alone,
            Some("Split the spec\ninto four")
        ),
        line(None, Some("Split the spec into four"))
    );
    assert_eq!(
        bug_line(ChatIndicator::Working, alone, Some("x")),
        line(None, Some("Running"))
    );
    assert_eq!(
        bug_line(ChatIndicator::AwaitingInput, alone, Some("x")),
        line(Some("Answer its question"), None)
    );
    assert_eq!(
        bug_line(ChatIndicator::Errored, alone, None),
        line(None, Some("Failed"))
    );
}

#[test]
fn a_bug_with_a_crew_counts_everyone() {
    // The rollup's `running` includes the ones that wait.
    assert_eq!(
        bug_line(ChatIndicator::Working, rollup(5, 1, 3), None),
        line(Some("1 needs you"), Some("3 running"))
    );
    assert_eq!(
        bug_line(ChatIndicator::AwaitingInput, rollup(2, 1, 1), None),
        line(Some("Answer its question"), Some("1 more needs you"))
    );
    assert_eq!(
        bug_line(ChatIndicator::Idle, rollup(3, 0, 2), None),
        line(None, Some("2 running"))
    );
    assert_eq!(
        bug_line(ChatIndicator::Idle, rollup(3, 0, 0), Some("x")),
        line(None, Some("3 in the crew"))
    );
}

#[test]
fn a_face_wears_its_crews_need_first() {
    let alone = SideChatRollup::default();
    assert_eq!(bug_status(ChatIndicator::Idle, alone), ChatIndicator::Idle);
    assert_eq!(
        bug_status(ChatIndicator::Working, rollup(2, 1, 1)),
        ChatIndicator::AwaitingInput
    );
    assert_eq!(
        bug_status(ChatIndicator::Idle, rollup(2, 0, 1)),
        ChatIndicator::Working
    );
    assert_eq!(
        bug_status(ChatIndicator::Errored, rollup(1, 0, 0)),
        ChatIndicator::Errored
    );
}

pub(super) fn boot(data_dir: std::path::PathBuf) -> EngineBootConfig {
    EngineBootConfig {
        data_dir,
        ipc_port: 0,
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::Mock,
    }
}

/// Sessions a, b and c (b the newest bug's, with two side chats), two
/// projects on this computer and one on another.
pub(super) fn seed(shell: &mut Shell, cx: &mut Context<Shell>) {
    shell.settings.sidebar_organization = SidebarOrganization::InOneList;
    shell.state.update(cx, |state, _| {
        state.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
        state.local_device_id = Some("local".into());
        state.devices = vec![
            serde_json::from_value(serde_json::json!({
                "id": "local", "name": "Laptop", "platform": "macos", "lastSeenAt": null,
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "id": "remote", "name": "Build server", "platform": "linux", "lastSeenAt": null,
            }))
            .unwrap(),
        ];
        state.spaces = [
            ("web", "local", "/code/web"),
            ("api", "local", "/code/api"),
            ("infra", "remote", "/srv/infra"),
        ]
        .into_iter()
        .map(|(id, device, path)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": device, "path": path,
                "createdAt": "2026-09-08T00:00:00Z",
            }))
            .unwrap()
        })
        .collect();
        state.chats = [
            ("a", None, 1),
            ("b", None, 2),
            ("c", None, 3),
            ("b-1", Some("b"), 4),
            ("b-2", Some("b"), 5),
        ]
        .into_iter()
        .map(|(id, parent, hours)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "title": id, "deviceId": "local", "spaceId": "web",
                "archived": false, "parentChatId": parent,
                "createdAt": Utc::now() - ChronoDuration::hours(hours),
            }))
            .unwrap()
        })
        .collect();
        state.sidebar_preferences.hive = vec![bug_row("b", Species::Bee, 0)];
    });
}

pub(super) fn bug_row(id: &str, species: Species, minutes_ago: i64) -> halterio_proto::hive::HiveBug {
    halterio_proto::hive::HiveBug {
        session_id: id.into(),
        species,
        space_ids: Vec::new(),
        github_repos: Vec::new(),
        created_at: Utc::now() - ChronoDuration::minutes(minutes_ago),
        pull_request_news: true,
        paused: false,
        held: 0,
        purpose: None,
        tidy_notes: false,
        hue: None,
        template: None,
    }
}

pub(super) fn shell(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> WindowHandle<Shell> {
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
    });
    let data_dir = dir.path().to_path_buf();
    let window = cx.add_window(move |_, cx| {
        let state = cx.new(|_| AppState::new());
        Shell::new(state, boot(data_dir), cx)
    });
    window.update(cx, |shell, _, cx| seed(shell, cx)).unwrap();
    window
}

/// Give `id` a live session in `status`, replacing any it had.
pub(super) fn set_status(shell: &Shell, id: &str, status: &str, cx: &mut Context<Shell>) {
    shell.state.update(cx, |state, _| {
        state.sessions.retain(|session| session.chat_id != id);
        state.sessions.push(
            serde_json::from_value(serde_json::json!({
                "chatId": id, "deviceId": "local", "status": status,
                "startedAt": Utc::now(), "updatedAt": Utc::now(),
            }))
            .unwrap(),
        );
    });
}

#[gpui::test]
fn a_bug_leaves_the_sessions_list_for_the_hive(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(shell.sidebar_list_order(cx), ["a", "c"]);
            let rows = shell.hive_rows(cx);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].chat_id, "b");
            assert_eq!(rows[0].face.species, Species::Bee);
            let crew: Vec<_> = rows[0]
                .crew
                .iter()
                .map(|row| row.chat_id.as_str())
                .collect();
            assert_eq!(crew, ["b-1", "b-2"]);
            assert_eq!(rows[0].line, line(None, Some("2 in the crew")));

            // Taken out, it is a session like the others again.
            shell
                .state
                .update(cx, |state, _| state.sidebar_preferences.hive.clear());
            assert_eq!(shell.sidebar_visible_order(cx), ["a", "b", "c"]);
            assert!(shell.hive_rows(cx).is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn a_bug_shows_under_any_project_it_works_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive[0].space_ids = vec!["infra".into()];
            });
            let shown = |shell: &mut Shell, filter: Option<&str>, cx: &mut Context<Shell>| {
                shell.settings.space_filter = filter.map(str::to_owned);
                let rows: Vec<_> = shell
                    .hive_rows(cx)
                    .into_iter()
                    .map(|row| row.chat_id)
                    .collect();
                assert_eq!(rows, shell.hive_keyboard_order(cx), "{filter:?}");
                rows
            };
            assert_eq!(shown(shell, None, cx), ["b"]);
            assert_eq!(shown(shell, Some("web"), cx), ["b"], "its own project");
            assert_eq!(shown(shell, Some("infra"), cx), ["b"], "one it lists");
            assert!(shown(shell, Some("api"), cx).is_empty());
            // The list under the filter leaves it out as before.
            shell.settings.space_filter = Some("infra".into());
            assert_eq!(shell.sidebar_visible_order(cx), ["b"]);
        })
        .unwrap();
}

#[gpui::test]
fn the_keyboard_reaches_the_hive_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive =
                    vec![bug_row("c", Species::Ant, 9), bug_row("b", Species::Bee, 0)];
            });
            // Jump shortcuts and next/previous session: the bugs as drawn,
            // the oldest first, then the list.
            assert_eq!(shell.sidebar_visible_order(cx), ["c", "b", "a"]);
            // A bug's row opens it; it isn't selected with the list's rows,
            // and has no hover card.
            assert_eq!(shell.selectable_sidebar_rows(cx), ["a"]);
            assert!(!shell.sidebar_hover_card_row_visible("b", cx));
            assert!(shell.sidebar_hover_card_row_visible("a", cx));

            shell.jump_hints = true;
            assert!(shell.hive_jump_label(0, cx).is_some());
            assert_eq!(
                shell.hive_jump_label(1, cx),
                Some(badge_combo(shell.settings.keymap.get(ShortcutId::JumpSession(1))).into())
            );
            assert_eq!(shell.hive_jump_label(JUMP_SLOTS, cx), None);

            // Folded, the Hive is out of the order.
            shell.hive.collapsed = true;
            assert_eq!(shell.sidebar_visible_order(cx), ["a"]);
            assert_eq!(shell.hive_jump_label(0, cx), None);
        })
        .unwrap();
}

#[gpui::test]
fn the_crews_need_shows_on_the_bug(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            set_status(shell, "b", "working", cx);
            set_status(shell, "b-1", "working", cx);
            set_status(shell, "b-2", "awaitingInput", cx);
            let rows = shell.hive_rows(cx);
            assert_eq!(rows[0].status, ChatIndicator::AwaitingInput);
            assert_eq!(rows[0].line, line(Some("1 needs you"), Some("2 running")));
            // The one that waits leads the crew.
            assert_eq!(rows[0].crew[0].chat_id, "b-2");
        })
        .unwrap();
}

#[gpui::test]
fn a_running_bug_stays_off_the_working_shelf(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.settings.sidebar_working_section = true;
            set_status(shell, "b", "working", cx);
            set_status(shell, "c", "working", cx);
            shell.sync_working_shelf(cx);
            let shelf: Vec<_> = shell
                .working_shelf_chats(cx)
                .into_iter()
                .map(|(_, chat)| chat.id)
                .collect();
            assert_eq!(shelf, ["c"]);
            assert_eq!(shell.hive_rows(cx).len(), 1);
        })
        .unwrap();
}

#[gpui::test]
fn only_a_known_top_level_session_is_a_bug(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive = vec![
                    bug_row("gone", Species::Ant, 9),
                    bug_row("b-1", Species::Moth, 5),
                    bug_row("b", Species::Bee, 0),
                ];
            });
            assert_eq!(shell.hive_ids(cx), HashSet::from(["b".to_owned()]));
            assert_eq!(shell.hive_rows(cx).len(), 1);

            // The oldest bug first, whatever its session did last.
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive =
                    vec![bug_row("c", Species::Ant, 9), bug_row("b", Species::Bee, 0)];
            });
            let order: Vec<_> = shell
                .hive_rows(cx)
                .into_iter()
                .map(|row| row.chat_id)
                .collect();
            assert_eq!(order, ["c", "b"]);
        })
        .unwrap();
}

#[gpui::test]
fn the_open_session_can_join_unless_it_is_a_bug_or_a_side_chat(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            let open = |shell: &Shell, id: Option<&str>, cx: &mut Context<Shell>| {
                shell
                    .state
                    .update(cx, |state, _| state.selected_chat = id.map(str::to_owned));
                shell.hive_candidate(cx)
            };
            assert_eq!(open(shell, None, cx), None);
            assert_eq!(open(shell, Some("a"), cx), Some("a".to_owned()));
            assert_eq!(open(shell, Some("b"), cx), None, "already a bug");
            assert_eq!(open(shell, Some("b-1"), cx), None, "a side chat");
        })
        .unwrap();
}

fn project(key: &str) -> Pick {
    Pick::Project(key.to_owned())
}

fn repo(name: &str) -> Pick {
    Pick::Repo(name.to_owned())
}

/// Sign in and turn Cloud on: it reaches `web`'s repository and one no
/// project covers.
pub(super) fn turn_cloud_on(shell: &Shell, cx: &mut Context<Shell>) {
    shell.state.update(cx, |state, _| {
        // Cloud is only there in the synced workspace.
        state.workspace_scope = Some(halterio_proto::WorkspaceScope::Synced);
        state.auth = Some(halterio_proto::AuthState::SignedIn {
            user: halterio_proto::UserProfile {
                id: "u".into(),
                email: "alex@example.test".into(),
                name: None,
            },
            org_id: Some("org".into()),
        });
        state.cloud_status = Some(halterio_proto::CloudStatus {
            state: halterio_proto::CloudState::Ready,
            device_id: Some("cloud-acct".into()),
            available: true,
            ..Default::default()
        });
        let space = |state: &mut AppState, id: &str| {
            state
                .spaces
                .iter_mut()
                .find(|space| space.id == id)
                .unwrap()
                .github_repo = Some(format!("acme/{id}"));
        };
        space(state, "web");
        state.cloud_repos = Some(
            [("acme/web", 1), ("acme/site", 9), ("acme/docs", 5)]
                .into_iter()
                .map(|(name, pushed_at)| halterio_proto::GithubRepo {
                    full_name: name.into(),
                    clone_url: format!("https://github.com/{name}.git"),
                    default_branch: "main".into(),
                    private: true,
                    description: None,
                    pushed_at,
                })
                .collect(),
        );
    });
}

#[gpui::test]
fn the_menu_lists_projects_then_the_repositories_cloud_reaches(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            {
                let state = shell.state.read(cx);
                let rows = project_rows(state);
                let listed: Vec<_> = rows
                    .iter()
                    .map(|row| {
                        (
                            row.name.to_string(),
                            row.note.as_ref().map(|n| n.to_string()),
                        )
                    })
                    .collect();
                assert_eq!(
                    listed,
                    [
                        ("api".to_owned(), None),
                        ("infra".to_owned(), Some("Build server".to_owned())),
                        ("web".to_owned(), None),
                    ],
                    "by name; a project that isn't here says where it is"
                );
                assert!(repo_rows(state, "").is_empty(), "no Cloud, no repositories");
            }
            turn_cloud_on(shell, cx);
            let state = shell.state.read(cx);
            let repos: Vec<_> = repo_rows(state, "")
                .into_iter()
                .map(|row| row.pick)
                .collect();
            assert_eq!(
                repos,
                [repo("acme/site"), repo("acme/docs")],
                "newest push first, and not the one a project covers"
            );
            let found: Vec<_> = repo_rows(state, "docs")
                .into_iter()
                .map(|row| row.pick)
                .collect();
            assert_eq!(found, [repo("acme/docs")]);
        })
        .unwrap();
}

#[gpui::test]
fn the_menu_offers_to_connect_github_while_cloud_is_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // Settings, which the row opens, reads the history columns.
    cx.update(|cx| {
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        )
    });
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            let not_connected = |shell: &Shell, cx: &mut Context<Shell>| {
                shell.state.update(cx, |state, _| {
                    state.cloud_repos = None;
                    state.cloud_repos_error =
                        Some("github_not_connected: Connect GitHub in Settings.".into());
                });
            };
            not_connected(shell, cx);
            assert!(!offers_github_connect(shell.state.read(cx)), "Cloud is off");
            turn_cloud_on(shell, cx);
            not_connected(shell, cx);
            assert!(offers_github_connect(shell.state.read(cx)));
            // Another failure isn't GitHub missing.
            shell.state.update(cx, |state, _| {
                state.cloud_repos_error = Some("edge unreachable".into());
            });
            assert!(!offers_github_connect(shell.state.read(cx)));

            // The row closes the dialog for Settings → Cloud.
            not_connected(shell, cx);
            shell.open_new_bug(cx);
            assert!(shell.hive.dialog.is_some());
            shell.connect_github_from_bug_dialog(cx);
            assert!(shell.hive.dialog.is_none());
            assert!(shell.route == Route::Settings(crate::shell::SettingsSection::Cloud));
        })
        .unwrap();
}

#[gpui::test]
fn without_cloud_a_bug_lives_on_a_computer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            let state = shell.state.read(cx);
            let device = |device: &str, space: &str| Home::Device {
                device_id: device.into(),
                space_id: space.into(),
            };
            assert_eq!(plan_new_bug(state, &[]), None);
            assert_eq!(plan_new_bug(state, &[repo("acme/site")]), None);

            let plan = plan_new_bug(state, &[project("web"), project("api")]).unwrap();
            assert_eq!(plan.home, device("local", "web"));
            assert_eq!(plan.space_ids, ["api"]);
            assert_eq!(home_line(state, &plan), "It lives on this computer.");

            // This computer when it holds one of them, whatever was picked first.
            let plan = plan_new_bug(state, &[project("infra"), project("api")]).unwrap();
            assert_eq!(plan.home, device("local", "api"));
            assert_eq!(plan.home_pick, project("api"));
            assert_eq!(plan.space_ids, ["infra"]);

            // Only on another computer: it lives there.
            let plan = plan_new_bug(state, &[project("infra")]).unwrap();
            assert_eq!(plan.home, device("remote", "infra"));
            assert_eq!(home_line(state, &plan), "It lives on Build server.");
        })
        .unwrap();
}

#[gpui::test]
fn with_cloud_a_bug_lives_on_the_cloud_computer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            turn_cloud_on(shell, cx);
            let state = shell.state.read(cx);
            let cloud = |space: Option<&str>, repo: Option<&str>| Home::Cloud {
                space_id: space.map(Into::into),
                github_repo: repo.map(Into::into),
            };

            // The first pick Cloud reaches; the others ride along.
            let plan = plan_new_bug(
                state,
                &[project("api"), project("web"), repo("acme/site")],
            )
            .unwrap();
            assert_eq!(
                plan,
                BugPlan {
                    home: cloud(Some("web"), None),
                    home_pick: project("web"),
                    space_ids: vec!["api".into()],
                    github_repos: vec!["acme/site".into()],
                }
            );
            assert!(home_line(state, &plan).contains("Cloud computer"));

            // A repository with no project: the computer clones it.
            let plan = plan_new_bug(state, &[repo("acme/site"), project("web")]).unwrap();
            assert_eq!(plan.home, cloud(None, Some("acme/site")));
            assert_eq!(plan.space_ids, ["web"]);
            assert!(plan.github_repos.is_empty());

            // Nothing Cloud can reach: this computer, and the line says why.
            let plan = plan_new_bug(state, &[project("api")]).unwrap();
            assert_eq!(
                plan.home,
                Home::Device {
                    device_id: "local".into(),
                    space_id: "api".into()
                }
            );
            assert_eq!(
                home_line(state, &plan),
                "Cloud can’t reach api, so it lives on this computer. Your other computers reach it while that one is on."
            );
        })
        .unwrap();
}

#[gpui::test]
fn the_dialog_picks_one_project_or_with_select_multiple_several(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.open_new_bug(cx);
            // Bee is taken, so the first free face. Three projects and no
            // canvas pick: none is chosen for the person.
            assert_eq!(
                shell.bug_dialog_picks(),
                Some((Species::Ant, Vec::new(), false))
            );
            assert!(shell.overlay_owns_keyboard(cx));

            // One at a time: a pick replaces the last and closes the menu.
            shell.set_bug_menu_open(true, cx);
            shell.pick_bug_project(project("web"), cx);
            shell.pick_bug_project(project("api"), cx);
            assert_eq!(shell.bug_dialog_picks().unwrap().1, [project("api")]);
            assert!(!shell.bug_menu_open());

            // Select multiple: rows tick and untick, in the order picked.
            shell.set_bug_menu_open(true, cx);
            shell.set_bug_multiple(true, cx);
            shell.pick_bug_project(project("web"), cx);
            shell.pick_bug_project(project("infra"), cx);
            shell.pick_bug_project(project("web"), cx);
            assert_eq!(
                shell.bug_dialog_picks().unwrap().1,
                [project("api"), project("infra")]
            );
            assert!(shell.bug_menu_open(), "it stays open until Done");

            // Off again, the first pick stays.
            shell.set_bug_multiple(false, cx);
            assert_eq!(shell.bug_dialog_picks().unwrap().1, [project("api")]);

            // Escape: the menu, then the dialog.
            assert!(shell.close_hive_overlay(cx));
            assert!(!shell.bug_menu_open());
            assert!(shell.bug_dialog_picks().is_some());
            assert!(shell.close_hive_overlay(cx));
            assert!(shell.bug_dialog_picks().is_none());
            assert!(!shell.close_hive_overlay(cx));
        })
        .unwrap();
}

#[gpui::test]
fn a_new_bug_starts_on_the_canvas_project(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell
                .state
                .update(cx, |state, _| state.selected_space = Some("web".into()));
            shell.open_new_bug(cx);
            assert_eq!(shell.bug_dialog_picks().unwrap().1, [project("web")]);
        })
        .unwrap();
}

#[gpui::test]
fn editing_a_bug_starts_from_what_it_is(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                let bug = &mut state.sidebar_preferences.hive[0];
                bug.space_ids = vec!["api".into(), "a-project-not-seen-here".into()];
                bug.github_repos = vec!["acme/site".into()];
                bug.purpose = Some("Keep the checkout green".into());
            });
            shell.open_edit_bug("b".into(), cx);
            // What it is for (H6), ready to change.
            assert_eq!(
                shell.bug_dialog_purpose(cx).as_deref(),
                Some("Keep the checkout green")
            );
            // The others it works in: always more than one to tick.
            assert_eq!(
                shell.bug_dialog_picks(),
                Some((Species::Bee, vec![project("api"), repo("acme/site")], true))
            );
            assert_eq!(shell.bug_dialog_kept(), ["a-project-not-seen-here"]);
            shell.close_hive_overlay(cx);
            // Not a bug: nothing to edit.
            shell.open_edit_bug("a".into(), cx);
            assert!(shell.bug_dialog_picks().is_none());
            // A new bug and an added session start without one.
            shell.open_new_bug(cx);
            assert_eq!(shell.bug_dialog_purpose(cx).as_deref(), Some(""));
            shell.close_hive_overlay(cx);
            shell.open_adopt_bug("a".into(), cx);
            assert_eq!(shell.bug_dialog_purpose(cx).as_deref(), Some(""));
        })
        .unwrap();
}

/// H6: "Save" in Edit says what the bug is for when it changed, so clearing
/// the field clears it and leaving it alone never wipes one; "Add" says it
/// only when one is given.
#[gpui::test]
fn saving_a_bug_says_what_it_is_for(cx: &mut TestAppContext) {
    // RpcClient::new spawns its reader on tokio; on this thread, so the
    // test scheduler sees no other thread's activity.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    let (out, mut server_in) = tokio::sync::mpsc::channel::<String>(16);
    let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
    // The `setHiveBug` calls that reached the engine.
    let mut sent = move || {
        let mut found = Vec::new();
        while let Ok(frame) = server_in.try_recv() {
            for line in frame.lines().filter(|line| !line.trim().is_empty()) {
                let frame: serde_json::Value = serde_json::from_str(line).unwrap();
                if frame["params"]["op"] == "setHiveBug" {
                    found.push(frame["params"].clone());
                }
            }
        }
        found
    };
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    halterio_rpc::RpcClient::new(out, inbound),
                ));
                state.sidebar_preferences.hive[0].purpose = Some("Keep it green".into());
            });
            shell.open_edit_bug("b".into(), cx);
            shell.set_bug_dialog_purpose("  ", cx);
            // Its name as it is: no rename goes first.
            shell.submit_bug_dialog_named("b", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let edits = sent();
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0]["chatId"], "b");
    assert_eq!(edits[0]["purpose"], "", "cleared");

    // Saved with a purpose left as it was: it is sent again, so a host that
    // was away when it was set hears it on this Save.
    window
        .update(cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive[0].purpose = Some("Keep it green".into());
            });
            shell.open_edit_bug("b".into(), cx);
            shell.submit_bug_dialog_named("b", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let edits = sent();
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0]["purpose"], "Keep it green", "repaired");

    // Saved with an empty field left as it was: the purpose isn't sent at
    // all, so a lead's purpose this view hasn't heard of is kept.
    window
        .update(cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive[0].purpose = None;
            });
            shell.open_edit_bug("b".into(), cx);
            shell.submit_bug_dialog_named("b", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let edits = sent();
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert!(edits[0].get("purpose").is_none(), "{edits:?}");

    // The lead saves one while the dialog is open: an untouched field
    // (empty, or the old purpose) doesn't overwrite it.
    for opened in [None, Some("Old")] {
        window
            .update(cx, |shell, _, cx| {
                shell.close_hive_overlay(cx);
                shell.state.update(cx, |state, _| {
                    state.sidebar_preferences.hive[0].purpose = opened.map(Into::into);
                });
                shell.open_edit_bug("b".into(), cx);
                shell.state.update(cx, |state, _| {
                    state.sidebar_preferences.hive[0].purpose = Some("The lead’s".into());
                });
                shell.submit_bug_dialog_named("b", cx);
            })
            .unwrap();
        cx.run_until_parked();
        let edits = sent();
        assert_eq!(edits.len(), 1, "{edits:?}");
        assert!(edits[0].get("purpose").is_none(), "{opened:?}: {edits:?}");
    }

    // Adding a session with the field left empty: no purpose at all.
    window
        .update(cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
            shell.open_adopt_bug("a".into(), cx);
            shell.submit_bug_dialog_named("a", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let joins = sent();
    assert_eq!(joins.len(), 1, "{joins:?}");
    assert_eq!(joins[0]["chatId"], "a");
    assert!(joins[0].get("purpose").is_none(), "{joins:?}");

    // …and with one typed: it goes with the join.
    window
        .update(cx, |shell, _, cx| {
            shell.close_hive_overlay(cx);
            shell.open_adopt_bug("c".into(), cx);
            shell.set_bug_dialog_purpose("Write the docs", cx);
            shell.submit_bug_dialog_named("c", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let joins = sent();
    assert_eq!(joins.len(), 1, "{joins:?}");
    assert_eq!(joins[0]["chatId"], "c");
    assert_eq!(joins[0]["purpose"], "Write the docs");
}

#[test]
fn a_new_bugs_kickoff_is_never_shown() {
    let kickoff = halterio_proto::hive::kickoff_prompt("Checkout");
    // Not as its last message in the sidebar…
    assert_eq!(
        bug_line(
            ChatIndicator::Idle,
            SideChatRollup::default(),
            Some(&kickoff)
        ),
        line(None, Some("No messages yet"))
    );
    // …and not as a bubble in its transcript.
    let entry = |text: &str| -> halterio_doc::SessionMessageEntry {
        serde_json::from_value(serde_json::json!({
            "id": "u1", "role": "user", "createdAt": 1_800_000_000_000i64, "deviceId": "local",
            "parts": [{ "id": "t", "kind": "text", "text": text }],
        }))
        .unwrap()
    };
    let mut parse = |_: &str, _: &str| std::sync::Arc::new(Default::default());
    assert!(
        crate::transcript::rows_for_entry(&entry(&kickoff), false, false, &mut parse).is_empty()
    );
    assert_eq!(
        crate::transcript::rows_for_entry(&entry("Ship the checkout"), false, false, &mut parse)
            .len(),
        1
    );
}

#[test]
fn a_file_card_shows_what_was_written_not_the_heading() {
    use super::overview::{HomeFileKind, card_lines, file_label};
    assert_eq!(
        card_lines(
            "# Rules for Checkout\n\n- Never push.\n* Drafts only.\nAsk first.\n- A fourth."
        ),
        ["Never push.", "Drafts only.", "Ask first."]
    );
    assert!(card_lines("# Rules for Checkout\n\n").is_empty());
    assert_eq!(file_label("NOTES.md"), ("NOTES.md".into(), HomeFileKind::Own));
    assert_eq!(
        file_label("reports/coupon-codes-0f3a91c2.md"),
        ("coupon-codes-0f3a91c2".into(), HomeFileKind::Report)
    );
}

#[gpui::test]
fn a_bugs_overview_opens_beside_it_and_only_for_a_bug(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            // Not a bug: no Overview.
            shell.active_chat = "a".into();
            shell.open_hive_overview(cx);
            assert!(
                !shell
                    .right_tabs
                    .get("a")
                    .is_some_and(|tabs| tabs.contains(&RightSurface::Hive))
            );

            shell.active_chat = "b".into();
            shell.open_hive_overview(cx);
            assert_eq!(
                shell.right_tabs["b"][0],
                RightSurface::Hive,
                "it leads the pane's tabs"
            );
            shell.open_hive_overview(cx);
            assert_eq!(
                shell.right_tabs["b"]
                    .iter()
                    .filter(|tab| **tab == RightSurface::Hive)
                    .count(),
                1
            );
        })
        .unwrap();
}

pub(super) struct SidebarHost(pub(super) Entity<Shell>);

impl Render for SidebarHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |shell, cx| {
            div()
                .w(px(280.0))
                .h(px(800.0))
                .child(shell.render_chat_sidebar(&Theme::default(), cx))
        })
    }
}

#[gpui::test]
fn the_hive_is_drawn_above_the_list_and_its_rows_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let data_dir = dir.path().to_path_buf();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        SidebarHost(cx.new(|cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(state, boot(data_dir), cx);
            seed(&mut shell, cx);
            shell
        }))
    });
    let shell = host.read_with(cx, |host, _| host.0.clone());
    cx.run_until_parked();

    let toggle = cx.debug_bounds("hive-toggle").unwrap();
    let bug = cx.debug_bounds("hive-bug-b").unwrap();
    let crew = cx.debug_bounds("hive-crew-b-1").unwrap();
    let first_session = cx.debug_bounds("session-slot-a").unwrap();
    assert!(toggle.bottom() <= bug.top());
    assert!(bug.bottom() <= crew.top());
    assert!(
        crew.bottom() <= first_session.top(),
        "the Hive leads the list"
    );
    assert!(cx.debug_bounds("session-slot-b").is_none());

    cx.simulate_click(bug.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b"));
    });

    // Folded, the header stays and the rows go.
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let toggle = cx.debug_bounds("hive-toggle").unwrap();
    cx.simulate_click(
        toggle.origin + gpui::point(px(80.0), toggle.size.height / 2.0),
        gpui::Modifiers::default(),
    );
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| assert!(shell.hive.collapsed));
}

/// A new Cloud bug opens before its session exists: its row and its session
/// say what it waits on, its computer, then its project, then itself, and the
/// session stays open until its row comes.
#[gpui::test]
fn a_new_cloud_bug_says_what_it_waits_on(cx: &mut TestAppContext) {
    use crate::cloud_boot::BootKind;
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            turn_cloud_on(shell, cx);
            shell.state.update(cx, |state, _| {
                state.set_cloud_computers(&halterio_proto::CloudComputers {
                    computers: vec![halterio_proto::CloudComputer {
                        id: "cc-1".into(),
                        name: "Cloud computer".into(),
                        state: "stopped".into(),
                        ..Default::default()
                    }],
                    available: true,
                    ..Default::default()
                });
            });
            let mut pending = PendingBug {
                name: "Scout".into(),
                face: Face { species: Species::Moth, hue: Some(210) },
                computer: Some("cc-1".into()),
                boot: BootKind::Starting,
                made: false,
            };
            let says = |pending: &PendingBug, cx: &mut Context<Shell>| {
                pending_line(pending, shell.state.read(cx))
            };
            assert_eq!(says(&pending, cx), "Starting Cloud computer…");
            // The first one, still being made: what it was at Create.
            let first = PendingBug {
                computer: None,
                boot: BootKind::SettingUp,
                ..pending.clone()
            };
            assert_eq!(says(&first, cx), "Setting up Cloud computer…");
            // Paired and up: its project is next.
            shell.state.update(cx, |state, _| {
                state.devices = serde_json::from_value(serde_json::json!([
                    {"id": "cc", "name": "Cloud computer", "platform": "linux",
                     "lastSeenAt": Utc::now()},
                ]))
                .unwrap();
                state.cloud_computer_devices = [("cc".to_string(), "Cloud computer".to_string())]
                    .into_iter()
                    .collect();
            });
            pending.computer = Some("cc".into());
            assert_eq!(says(&pending, cx), "Setting up project…");
            assert_eq!(
                says(
                    &PendingBug {
                        made: true,
                        ..pending.clone()
                    },
                    cx
                ),
                "Setting up Scout…"
            );

            // Its row is in the Hive already, working.
            shell.hive.pending.insert("new".into(), pending.clone());
            let rows = shell.hive_rows(cx);
            let row = rows.last().unwrap();
            assert_eq!(row.chat_id, "new");
            assert_eq!(row.name.as_ref(), "Scout");
            assert_eq!(row.face, Face { species: Species::Moth, hue: Some(210) });
            assert_eq!(row.status, ChatIndicator::Working);
            assert_eq!(row.line, line(None, Some("Setting up project…")));

            // Opened, it stays open while no chats frame lists it.
            shell.open_bug("new".into(), cx);
            shell.state.update(cx, |state, _| {
                let chats = state.chats.clone();
                state.apply_chats(chats);
            });
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("new"));
            assert!(shell.hive_rows(cx).last().unwrap().selected);
        })
        .unwrap();
}

/// A background engine older than the Hive (DAN-107: a 0.6.0 engine the
/// 0.7.0 app attached to after an update) gets nothing from Create: no
/// session it would leave nameless, and the dialog says to restart it.
#[gpui::test]
fn an_engine_older_than_the_hive_gets_no_half_made_bug(cx: &mut TestAppContext) {
    // RpcClient::new spawns its reader on tokio.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    let (out, mut server_in) = tokio::sync::mpsc::channel::<String>(16);
    let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
                        out, inbound,
                    ))
                    // What 0.6.0 says: no version, nothing of the Hive.
                    .with_test_engine_info(|info| {
                        info.version = None;
                        info.capabilities =
                            vec![halterio_proto::capabilities::PROVIDER_SWITCH_V1.to_string()];
                    }),
                );
            });
            shell.open_new_bug(cx);
            shell.set_bug_menu_open(true, cx);
            shell.set_bug_multiple(true, cx);
            shell.pick_bug_project(project("web"), cx);
            shell.pick_bug_project(project("api"), cx);
            let line = shell
                .bug_dialog_engine_line(cx)
                .expect("the dialog says why");
            assert!(line.contains("background service"), "{line}");
            assert!(line.contains("Restart it"), "{line}");
            shell.submit_bug_dialog_named("Security supervisor", cx);
            let (error, creating) = shell.bug_dialog_outcome().expect("still open");
            assert_eq!(error.as_deref(), Some(line.as_str()));
            assert!(!creating, "nothing is being made");
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        server_in.try_recv().is_err(),
        "no createChat, renameChat or setHiveBug reached the engine"
    );
    window
        .update(cx, |shell, _, cx| {
            // Too old to say its version, so older than this app.
            assert_eq!(shell.state.read(cx).engine_behind(), Some(None));
        })
        .unwrap();
}

/// 0.7.0 kept the Hive before it said so: it isn't sent to restart.
#[gpui::test]
fn a_hive_engine_from_before_the_capability_still_makes_bugs(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    let (out, _server_in) = tokio::sync::mpsc::channel::<String>(16);
    let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
    window
        .update(cx, |shell, _, cx| {
            // No engine yet: the dialog says that instead, as before.
            assert_eq!(shell.bug_dialog_engine_line(cx), None);
            shell.state.update(cx, |state, _| {
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
                        out, inbound,
                    ))
                    .with_test_engine_info(|info| {
                        info.version = None;
                        info.capabilities =
                            vec![halterio_proto::capabilities::SEND_LATER_V1.to_string()];
                    }),
                );
            });
            assert_eq!(shell.bug_dialog_engine_line(cx), None);
        })
        .unwrap();
}

/// Create makes the first Cloud computer only when the dialog said so. Where
/// it couldn't (the list was out of date), the engine makes none and the
/// dialog comes back, as it was, with the question in it.
#[gpui::test]
fn the_first_cloud_computer_is_made_only_after_the_dialog_said_so(cx: &mut TestAppContext) {
    use halterio_proto::cloud_chats::{FIRST_COMPUTER_NEEDED, FIRST_COMPUTER_PARAM};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (out, mut requests) = tokio::sync::mpsc::channel::<String>(64);
    let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    let mut created = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let mut found = None;
        while let Ok(frame) = requests.try_recv() {
            let frame: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if frame["params"]["op"] == "createChat" {
                found = Some(frame);
            }
        }
        found.expect("createChat")
    };
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    halterio_rpc::RpcClient::new(out, inbound),
                ));
            });
            turn_cloud_on(shell, cx);
            shell.state.update(cx, |state, _| {
                state.cloud_status.as_mut().unwrap().provider =
                    Some(halterio_proto::CloudProviderState::Connected);
                // The list says there is one; it was deleted since.
                state.set_cloud_computers(
                    &serde_json::from_value(serde_json::json!({
                        "computers": [{"id": "cc-gone", "name": "Cloud computer",
                            "machine": "default", "state": "stopped", "createdAt": 1}],
                        "available": true,
                    }))
                    .unwrap(),
                );
            });
            let plan = plan_new_bug(shell.state.read(cx), &[project("web")]).unwrap();
            assert!(home_line(shell.state.read(cx), &plan).contains("your Cloud computer"));
            shell
                .state
                .update(cx, |state, _| state.cloud_computers_loaded = false);
            let scout = halterio_doc::hive_proposal::Proposal::validate(
                "Scout",
                None,
                None,
                &["web".into()],
                &[],
            )
            .unwrap();
            shell.open_proposed_bug(&scout, cx);
            shell.submit_bug_dialog_named("Scout", cx);
            assert!(shell.hive.dialog.is_none(), "its session opens at once");
        })
        .unwrap();
    let first = created(cx);
    assert_eq!(
        first["params"][FIRST_COMPUTER_PARAM],
        serde_json::Value::Null
    );
    runtime.block_on(async {
        let refusal = serde_json::json!({"id": first["id"], "err": FIRST_COMPUTER_NEEDED});
        replies.send(refusal.to_string()).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(
                shell.bug_dialog_name_new(cx),
                Some(("Scout".to_owned(), true)),
                "nothing typed is lost"
            );
            assert!(shell.hive.pending.is_empty());
            let plan = plan_new_bug(shell.state.read(cx), &[project("web")]).unwrap();
            assert!(
                home_line(shell.state.read(cx), &plan)
                    .contains("which Create makes in your cloud provider account")
            );
            shell.submit_bug_dialog_named("Scout", cx);
            // Agreed to for this bug only.
            assert_eq!(shell.state.read(cx).cloud_first_agreement, None);
        })
        .unwrap();
    assert!(created(cx)["params"][FIRST_COMPUTER_PARAM].is_object());
    window
        .update(cx, |shell, _, _| shell.hive.sent_dialog = None)
        .unwrap();
    cx.run_until_parked();
}
