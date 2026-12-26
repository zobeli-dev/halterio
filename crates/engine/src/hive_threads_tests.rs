use super::*;
use crate::workspace_host::{WorkspaceHost, WorkspaceHostConfig};
use halterio_proto::hive::Species;

/// A host "d" with a bug Checkout ("b"), two conversations of it
/// ("Morning check", "Release notes") and a plain session.
fn host(dir: &Path) -> WorkspaceHost {
    let workspace = WorkspaceHost::open(
        std::sync::Arc::new(halterio_sync::DocsStore::open(&dir.join("docs")).unwrap()),
        WorkspaceHostConfig {
            device_id: "d".into(),
            device_name: "Test device".into(),
            platform: "macos".into(),
            org_id: "test-org".into(),
            user_id: "test-user".into(),
            edge: None,
            local_only: false,
        },
    )
    .unwrap();
    for (id, title) in [
        ("b", "Checkout"),
        ("t1", "Morning check"),
        ("t2", "Release notes"),
        ("plain", "Plain"),
    ] {
        workspace
            .create_chat(id, None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace.rename_chat(id, title).unwrap();
    }
    workspace
        .set_hive_bug("b", Species::Ant, &[], &[])
        .unwrap();
    workspace.set_hive_thread("t1", "b").unwrap();
    workspace.set_hive_thread("t2", "b").unwrap();
    workspace
}

#[tokio::test]
async fn a_conversation_leads_from_its_bug_s_home_while_it_and_its_bug_are_live() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    assert_eq!(
        lead_of(&workspace, "b"),
        Some(LeadOf {
            bug_id: "b".into(),
            thread: None,
        })
    );
    assert_eq!(
        lead_of(&workspace, "t1"),
        Some(LeadOf {
            bug_id: "b".into(),
            thread: Some("Morning check".into()),
        })
    );
    assert_eq!(lead_of(&workspace, "plain"), None);
    let data = dir.path().join("data");
    assert_eq!(home_of(&workspace, &data, "t1"), Some(data.join("hive/b")));
    assert_eq!(
        home_of(&workspace, &data, "plain"),
        Some(data.join("hive/plain")),
        "anything else keeps its own"
    );
    assert_eq!(
        leads(&workspace, "b"),
        [
            ("b".to_owned(), None),
            ("t1".to_owned(), Some("Morning check".to_owned())),
            ("t2".to_owned(), Some("Release notes".to_owned())),
        ]
    );

    // Settled: it leads no more, and isn't one of the bug's live ones.
    workspace.set_chat_archived("t2", true).unwrap();
    assert_eq!(lead_of(&workspace, "t2"), None);
    assert_eq!(live_threads(&workspace, "b").len(), 1);

    // Its bug out of the Hive: a plain session. Back in: it leads again.
    workspace.remove_hive_bug("b").unwrap();
    assert_eq!(lead_of(&workspace, "t1"), None);
    assert!(leads(&workspace, "b").len() == 1);
    workspace
        .set_hive_bug("b", Species::Bee, &[], &[])
        .unwrap();
    assert_eq!(lead_of(&workspace, "t1").unwrap().bug_id, "b");
}

#[tokio::test]
async fn needs_are_merged_from_each_conversation_s_digest_the_home_first() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(THREADS_DIR)).unwrap();
    std::fs::write(
        home.join("DIGEST.md"),
        "# Checkout\n## Needs you\n- Pick Stripe or Adyen\n## New\n",
    )
    .unwrap();
    std::fs::write(
        home.join("threads/t1.md"),
        "## Needs you\n- Approve #412\n- pick stripe or adyen\n",
    )
    .unwrap();
    std::fs::write(home.join("threads/t2.md"), "## Needs you\n- Name the release\n").unwrap();
    let (items, from) = merged_needs(&workspace, &home, "b", None);
    assert_eq!(items, ["Pick Stripe or Adyen", "Approve #412", "Name the release"]);
    assert_eq!(from, ["b", "t1", "t2"]);

    // What a conversation's server just wrote stands in for its file.
    let now = ["Ship it".to_owned()];
    let (items, from) = merged_needs(&workspace, &home, "b", Some(("t1", &now)));
    assert_eq!(items, ["Pick Stripe or Adyen", "Ship it", "Name the release"]);
    assert_eq!(from, ["b", "t1", "t2"]);

    // Published once, with who asked; the same again writes nothing.
    assert!(sync_merged_needs(&workspace, &home, "b", None).unwrap());
    assert!(!sync_merged_needs(&workspace, &home, "b", None).unwrap());
    let row = workspace.hive_needs().remove(0);
    assert_eq!(row.from, ["b", "t1", "t2"]);

    // A settled conversation's lines leave the row.
    workspace.set_chat_archived("t1", true).unwrap();
    let (items, _) = merged_needs(&workspace, &home, "b", None);
    assert_eq!(items, ["Pick Stripe or Adyen", "Name the release"]);
}

/// Review of #364: a deleted bug leads nothing through its conversations,
/// and its home isn't made again for them.
#[tokio::test]
async fn a_deleted_bug_s_conversation_is_a_plain_session() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    let data = dir.path().join("data");
    // Its `hive:` row stays a member: a delete doesn't touch it.
    workspace.delete_chat("b").unwrap();
    assert_eq!(lead_of(&workspace, "t1"), None);
    assert_eq!(home_of(&workspace, &data, "t1"), Some(data.join("hive/t1")));
    assert!(live_threads(&workspace, "b").is_empty());
    assert!(crate::hive::prepare(&workspace, &data, "d", "t1").is_none());
    assert!(!data.join("hive/b").exists(), "the deleted bug's home isn't made again");
}

/// A bug whose session is on another computer: its home is there, so its
/// conversations lead nothing here.
#[tokio::test]
async fn a_conversation_leads_only_where_its_bug_is() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    workspace.set_chat_host("b", "elsewhere").unwrap();
    assert_eq!(lead_of(&workspace, "t1"), None);
    assert!(live_threads(&workspace, "b").is_empty());
}

/// H11 with H13: a paused bug's conversations take no turn nobody typed.
#[tokio::test]
async fn a_paused_bug_s_conversations_are_paused_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    assert!(!is_paused_lead(&workspace, "t1"));
    workspace.set_hive_paused("b", true).unwrap();
    assert!(is_paused_lead(&workspace, "b"));
    assert!(is_paused_lead(&workspace, "t1"));
    assert!(is_paused_lead(&workspace, "t2"));
    assert!(!is_paused_lead(&workspace, "plain"));
    assert!(
        !crate::hive_pause::paused(&workspace.hive_bugs(), "t1"),
        "the bug's own switch is only the bug's"
    );
    workspace.set_hive_paused("b", false).unwrap();
    assert!(!is_paused_lead(&workspace, "t1"));
}

/// A settled, deleted or restored conversation's lines leave the bug's row
/// or come back, without a run.
#[tokio::test]
async fn settling_a_conversation_publishes_the_bug_s_needs_again() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    let data = dir.path().join("data");
    let home = data.join("hive/b");
    std::fs::create_dir_all(home.join(THREADS_DIR)).unwrap();
    std::fs::write(home.join("DIGEST.md"), "## Needs you\n- Pick a provider\n").unwrap();
    std::fs::write(home.join("threads/t1.md"), "## Needs you\n- Approve the 0.9 notes\n").unwrap();
    assert!(sync_merged_needs(&workspace, &home, "b", None).unwrap());
    assert_eq!(workspace.hive_needs()[0].items.len(), 2);

    assert!(!resync_needs_after(&workspace, &data, "plain"), "not a conversation");
    assert!(!resync_needs_after(&workspace, &data, "t2"), "nothing of its changed");
    workspace.set_chat_archived("t1", true).unwrap();
    assert!(resync_needs_after(&workspace, &data, "t1"));
    assert_eq!(workspace.hive_needs()[0].items, ["Pick a provider"]);
    workspace.set_chat_archived("t1", false).unwrap();
    assert!(resync_needs_after(&workspace, &data, "t1"));
    assert_eq!(workspace.hive_needs()[0].items.len(), 2);
    workspace.delete_chat("t1").unwrap();
    assert!(resync_needs_after(&workspace, &data, "t1"));
    assert_eq!(workspace.hive_needs()[0].items, ["Pick a provider"]);
}

#[test]
fn a_deleted_conversation_s_digest_goes_and_the_rest_stay() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    std::fs::create_dir_all(home.join(THREADS_DIR)).unwrap();
    for id in ["kept", "gone"] {
        ensure_thread_digest(home, id, "Checkout, x").unwrap();
    }
    std::fs::write(home.join("threads/notes.txt"), "x").unwrap();
    assert_eq!(forget_gone_threads(home, |id| id == "gone"), ["gone"]);
    assert!(home.join("threads/kept.md").is_file());
    assert!(!home.join("threads/gone.md").exists());
    assert!(home.join("threads/notes.txt").is_file());
    assert!(forget_gone_threads(&home.join("nowhere"), |_| true).is_empty());

    // Made once: what the lead wrote stays.
    std::fs::write(home.join("threads/kept.md"), "mine").unwrap();
    ensure_thread_digest(home, "kept", "Checkout, x").unwrap();
    assert_eq!(std::fs::read_to_string(home.join("threads/kept.md")).unwrap(), "mine");
}

#[tokio::test]
async fn a_new_conversation_is_made_in_the_bug_s_place_and_only_on_its_host() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    let id = create_thread(&workspace, "b", Some("Morning check · Nov 24")).unwrap();
    let chat = workspace.chat(&id).unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Morning check · Nov 24"));
    assert_eq!(chat.cwd.as_deref(), Some("/tmp"));
    assert!(chat.is_top_level());
    assert_eq!(lead_of(&workspace, &id).unwrap().bug_id, "b");

    assert!(create_thread(&workspace, "plain", None).is_err(), "not a bug");
    workspace
        .create_chat("away", None, Some("other"), None, Some("/tmp".into()))
        .unwrap();
    workspace
        .set_hive_bug("away", Species::Moth, &[], &[])
        .unwrap();
    let error = create_thread(&workspace, "away", None).unwrap_err();
    assert!(error.to_string().contains("another computer"), "{error}");
}

#[tokio::test]
async fn a_paused_bug_s_conversations_wait_for_its_resume() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = host(dir.path());
    assert!(paused_leads(&workspace).is_empty());
    workspace.set_hive_paused("b", true).unwrap();
    let paused = paused_leads(&workspace);
    assert_eq!(paused.get("b").map(String::as_str), Some("b"));
    assert_eq!(paused.get("t1").map(String::as_str), Some("b"));
    assert_eq!(paused.get("t2").map(String::as_str), Some("b"));
    assert!(!paused.contains_key("plain"));
}

#[test]
fn a_conversation_s_line_says_it_isn_t_the_home() {
    let line = thread_line("Checkout", "Morning check");
    assert!(line.starts_with("[Halterio: this is one of Checkout’s conversations, “Morning check”, not its home."));
    assert!(line.contains("add lines, don’t replace them"));
    assert!(line.ends_with("Nobody typed this line.]"));
}
