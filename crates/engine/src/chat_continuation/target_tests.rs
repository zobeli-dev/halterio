//! The other computer's side through real engines: the project it finds or
//! clones, and the session it makes or refuses.

use async_trait::async_trait;
use futures::stream::BoxStream;
use halterio_doc::{MessagePart, MessageStatus};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::chat_continuation::{PrepareChatContinuationRequest, RefusalCode};
use halterio_proto::chat_fork::EditChatMessageResponse;
use halterio_proto::{
    AgentEvent, DoneStatus, Model, ReasoningLevel, RunRequest, SandboxLevel, SteeringMode,
};
use halterio_rpc::methods;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::carried;
use super::super::source::{ContinuationSource, Prepared};
use super::super::test_git::{self, Origin, commit, refs};
use super::*;
use crate::EngineCore;

const WAIT: Duration = Duration::from_secs(60);

fn git(cwd: &Path, args: &[&str]) -> String {
    test_git::git(cwd, args)
}

/// An agent that answers at once and hands every request it got to the test.
struct Recorder(mpsc::UnboundedSender<RunRequest>);

#[async_trait]
impl Harness for Recorder {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Recorder"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let _ = self.0.send(request);
        Ok(futures::stream::iter([
            Ok(AgentEvent::TextDelta {
                text: "Answer".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("native".into()),
            }),
        ])
        .boxed())
    }
}

struct Computer {
    core: EngineCore,
    runs: mpsc::UnboundedReceiver<RunRequest>,
}

async fn computer(root: &Path, name: &str) -> Computer {
    let (sender, runs) = mpsc::unbounded_channel();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Recorder(sender)));
    let data = root.join(format!("{name} data"));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    core.workspace.rename_device(&core.device_id, name).unwrap();
    // Never the person's own `~/.halterio/worktrees`.
    let worktrees = data.join("worktrees");
    core.repos
        .set_worktree_settings(halterio_proto::WorktreeSettings {
            use_custom_directory: true,
            custom_directory: Some(worktrees.to_string_lossy().into_owned()),
        })
        .await
        .unwrap();
    assert!(
        core.repos
            .worktrees_root()
            .ends_with(format!("{name} data/worktrees"))
    );
    Computer { core, runs }
}

impl Computer {
    fn target(&self) -> &ContinuationTarget {
        &self.core.continuation_target
    }

    fn project(&self, id: &str, path: &Path) {
        let path = path.to_string_lossy();
        self.core
            .workspace
            .create_space(id, &self.core.device_id, &path, None, true)
            .unwrap();
    }

    fn spaces(&self) -> Vec<Space> {
        self.core.workspace.read_spaces().unwrap()
    }

    fn chat(&self, id: &str) -> Option<Chat> {
        self.core.workspace.chat(id).unwrap()
    }

    fn entries(&self, id: &str) -> Vec<SessionMessageEntry> {
        let doc = self.core.doc_host.open(id).unwrap();
        doc.doc().read_entries().unwrap()
    }

    fn ids(&self, id: &str) -> Vec<String> {
        self.entries(id).into_iter().map(|e| e.id).collect()
    }

    /// `prompt` in session `id`, as its row says, and what the agent got.
    async fn send(&mut self, id: &str, prompt: &str) -> RunRequest {
        let request = self.core.doc_host.request_from_chat_row(id, prompt);
        self.core
            .sessions
            .dispatch(
                id,
                HarnessId::Mock,
                request.expect("the row says how to run it"),
                Some(crate::new_id()),
            )
            .await
            .unwrap();
        let run = tokio::time::timeout(WAIT, self.runs.recv()).await;
        let mut statuses = self.core.sessions.watch_sessions();
        tokio::time::timeout(WAIT, async {
            while self.core.sessions.turn_in_flight(id) {
                statuses.changed().await.unwrap();
            }
        })
        .await
        .expect("the turn ends");
        run.unwrap().unwrap()
    }
}

/// A repository on origin and a computer with nothing of it.
struct Rig {
    dir: tempfile::TempDir,
    origin: Origin,
    here: Computer,
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let origin = test_git::origin(dir.path());
    let here = computer(dir.path(), "Studio").await;
    Rig { dir, origin, here }
}

fn message(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn wire(entries: &[SessionMessageEntry]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| serde_json::to_value(entry).unwrap())
        .collect()
}

impl Rig {
    fn wanted(&self, commit: &str) -> PrepareContinuationTargetRequest {
        PrepareContinuationTargetRequest {
            origin_url: self.origin.bare.to_string_lossy().into_owned(),
            github_repo: None,
            subfolder: None,
            commit: commit.into(),
        }
    }

    fn head(&self) -> String {
        git(&self.origin.project, &["rev-parse", "HEAD"])
    }

    /// This computer's own clone, a project of it.
    fn with_project(&self) -> PathBuf {
        let clone = self.origin.clone_as("here");
        self.here.project("project", &clone);
        clone
    }

    /// A start that works once [`Self::with_project`] ran.
    fn start(&self) -> StartChatContinuationRequest {
        StartChatContinuationRequest {
            chat_id: crate::new_id(),
            space_id: "project".into(),
            commit: self.head(),
            config: Some(ChatConfig {
                harness: HarnessId::Mock,
                model: Some("large".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                account: Some("work".into()),
            }),
            title: "Fix login".into(),
            from: ContinuationSourceSession {
                chat_id: "main".into(),
                device_id: "mini".into(),
                device_name: "Mac mini".into(),
                title: "Fix login".into(),
                root: "/Users/x/app".into(),
                cwd: "/Users/x/app".into(),
                branch: Some("main".into()),
                omitted: 3,
            },
            entries: wire(&[
                message("u1", MessageRole::User, "fix it"),
                message("a1", MessageRole::Assistant, "fixed in /etc/hosts"),
                message("u2", MessageRole::User, "and now?"),
            ]),
            ..Default::default()
        }
    }

    async fn started(&self, request: StartChatContinuationRequest) -> Chat {
        let answer = self.here.target().start(request).await.unwrap();
        answer.chat.expect("a session")
    }

    /// `request` refuses and leaves nothing: no row, no transcript, no
    /// branch and no worktree.
    async fn refuses(&self, request: StartChatContinuationRequest) -> ContinuationRefusal {
        let clone = self.dir.path().join("here");
        let state = || {
            let rows = self.here.core.workspace.read_chats().unwrap();
            let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
            (rows, refs(&clone), worktrees)
        };
        let (before, id) = (state(), request.chat_id.clone());
        let refusal = self.here.target().start(request).await.unwrap_err();
        assert_eq!(before, state(), "{}", refusal.message);
        if uuid::Uuid::parse_str(&id).is_ok() && self.here.chat(&id).is_none() {
            assert!(self.here.entries(&id).is_empty(), "{}", refusal.message);
        }
        refusal
    }
}

/// "Done when": it goes on with its history on exactly the source's commit,
/// although origin's branch and the checkout here both moved on.
#[tokio::test]
async fn a_session_goes_on_here_on_exactly_its_commit() {
    let mut rig = rig().await;
    let there = computer(rig.dir.path(), "Mac mini").await;
    there.project("theirs", &rig.origin.project);
    let folder = rig.origin.project.to_string_lossy().into_owned();
    let config = rig.start().config;
    let source_rows = &there.core.workspace;
    source_rows
        .create_chat("main", Some("theirs"), None, config, Some(folder.clone()))
        .unwrap();
    source_rows.rename_chat("main", "Fix login").unwrap();
    let doc = there.core.doc_host.open("main").unwrap();
    let mut answer = message("a1", MessageRole::Assistant, "Shall I add a test?");
    answer.parts.push(MessagePart::Tool {
        id: "t".into(),
        call: halterio_proto::ToolCall::WriteFile {
            path: format!("{folder}/app/main.rs"),
            content: None,
        },
        is_error: false,
        resolved: true,
        output: Some("written".into()),
        diff: None,
        output_ref: Some("main/t".into()),
        output_bytes: Some(9),
        diff_ref: None,
        diff_stats: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
    });
    let said = message("u1", MessageRole::User, "fix the login");
    doc.doc().push_message(&said).unwrap();
    doc.doc().push_message(&answer).unwrap();
    let clone = rig.with_project();

    let core = &there.core;
    let source = ContinuationSource {
        workspace: &core.workspace,
        doc_host: &core.doc_host,
        sessions: &core.sessions,
        registry: &core.registry,
        repos: &core.repos,
        automations: &core.automations,
        agent_dialogs: &core.agent_dialogs,
        parent_wake: &core.parent_wake,
        bot_tasks: &core.bot_tasks,
    };
    let ask = PrepareChatContinuationRequest {
        chat_id: "main".into(),
        expected_commit: None,
        history: true,
    };
    let Prepared {
        plan,
        entries,
        omitted,
    } = source.prepare(&ask).await.unwrap().unwrap();

    // Both move on before the session gets here.
    let other = rig.origin.clone_as("other");
    commit(&other, "later", "x");
    git(&other, &["push", "-q", "origin", "main"]);
    commit(&clone, "local", "x");
    let was = (refs(&clone), git(&clone, &["status", "--porcelain"]));

    let target = rig.here.target();
    let ready = target.prepare(plan.for_target(false).unwrap()).await;
    let ready = ready.unwrap();
    assert_eq!(ready.space_id, "project");
    let id = crate::new_id();
    let request = StartChatContinuationRequest {
        chat_id: id.clone(),
        space_id: ready.space_id,
        subfolder: plan.subfolder.clone(),
        commit: plan.commit.clone(),
        config: plan.config.clone(),
        held_at: plan.held_at,
        title: plan.title.clone(),
        from: plan.as_source(omitted),
        entries: wire(&entries.unwrap()),
        existing_only: false,
    };
    // As it crosses.
    let request = serde_json::from_value(serde_json::to_value(request).unwrap()).unwrap();
    let chat = rig.started(request).await;

    let cwd = PathBuf::from(chat.cwd.clone().unwrap());
    let branch = chat.branch.clone().unwrap();
    assert_eq!(git(&cwd, &["rev-parse", "HEAD"]), plan.commit);
    assert_eq!(git(&cwd, &["branch", "--show-current"]), branch);
    assert!(branch.starts_with("halterio/"), "{branch}");
    assert!(!cwd.join("later").exists() && !cwd.join("local").exists());
    // Only the new branch came to the project.
    let now = refs(&clone);
    let now: Vec<&str> = now.lines().filter(|r| !r.contains(&branch)).collect();
    assert_eq!(now, was.0.lines().collect::<Vec<_>>());
    assert_eq!(git(&clone, &["status", "--porcelain"]), was.1);

    let stored = rig.here.chat(&id).unwrap();
    assert_eq!(stored.title.as_deref(), Some("Fix login (continued)"));
    assert_eq!(stored.space_id.as_deref(), Some("project"));
    assert!(stored.checkout_id.is_some() && stored.last_seen_at.is_some());
    assert_eq!(stored.parent_chat_id, None);
    assert_eq!(stored.harness_session_id, None);
    let kept = stored.config.unwrap();
    assert_eq!((kept.model.as_deref(), kept.account), (Some("large"), None));
    let from = stored.continued_from.unwrap();
    assert_eq!((&*from.chat_id, &*from.title), ("main", "Fix login"));
    assert_eq!(from.device_id, there.core.device_id);
    assert_eq!(from.device_name, "Mac mini");

    let transcript = rig.here.entries(&id);
    let seam = format!("fork:{id}");
    assert_eq!(rig.here.ids(&id), ["u1", "a1", &seam]);
    assert_eq!(transcript[0], said);
    let MessagePart::Fork {
        source_chat_id,
        seam: Some(seam),
        ..
    } = &transcript[2].parts[0]
    else {
        panic!("{transcript:?}")
    };
    assert_eq!(source_chat_id, "main");
    assert_eq!(seam.kind, ForkKind::Continued);
    assert_eq!(seam.resume, ForkResume::Summary);
    let origin = seam.origin.as_ref().unwrap();
    assert_eq!((&origin.root, &origin.cwd), (&folder, &folder));
    assert_eq!(origin.commit, plan.commit);
    assert_eq!(origin.branch.as_deref(), Some("main"));

    // Nothing ran by itself. The person's message brings brief, replay and
    // introduction, once.
    assert!(rig.here.runs.try_recv().is_err());
    let run = rig.here.send(&id, "Go on").await;
    assert_eq!(run.cwd, cwd.to_string_lossy());
    assert_eq!(run.resume, None);
    let prompt = &run.prompt;
    assert!(
        prompt.starts_with("This conversation continues from another computer."),
        "{prompt}"
    );
    for part in [
        "\"computer\":\"Mac mini\"",
        &format!("Here you work in {}, on the new branch {branch}", run.cwd),
        "<handoff_brief",
        "Goal: fix the login",
        // Named by where it is here.
        "- app/main.rs\n",
        "- Shall I add a test?",
        "<conversation>",
    ] {
        assert!(prompt.contains(part), "{part} is missing from {prompt}");
    }
    assert!(prompt.ends_with("Go on"));
    let next = rig.here.send(&id, "And then?").await;
    assert_eq!(next.prompt, "And then?");
    assert_eq!(next.resume.as_deref(), Some("native"));
    // The original is as it was.
    assert_eq!(there.ids("main"), ["u1", "a1"]);
    there.core.shutdown().await;
    rig.here.core.shutdown().await;
}

#[tokio::test]
async fn a_project_that_is_not_here_is_cloned_once() {
    let rig = rig().await;
    let wanted = rig.wanted(&rig.head());
    let target = rig.here.target();
    let (one, two) = tokio::join!(
        target.prepare(wanted.clone()),
        target.prepare(wanted.clone())
    );
    let one = one.unwrap();
    assert_eq!(one, two.unwrap());
    assert_eq!(rig.here.spaces().len(), 1);
    assert_eq!(one.space_id, rig.here.spaces()[0].id);
    assert_eq!(rig.here.spaces()[0].path, one.repo_path);
    assert_eq!(
        git(Path::new(&one.repo_path), &["rev-parse", "HEAD"]),
        rig.head()
    );

    // It stays when the commit turns out not to be there.
    let missing = rig.wanted(&"0123456789".repeat(4));
    let refusal = target.prepare(missing).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::CommitNotFound);
    assert_eq!(
        refusal.message,
        "Studio fetched this project, but commit 0123456 isn’t there."
    );
    // And one that can't be cloned leaves no project.
    let mut gone = rig.wanted(&rig.head());
    gone.origin_url = rig.dir.path().join("gone.git").to_string_lossy().into();
    let refusal = target.prepare(gone).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::CloneFailed);
    assert!(refusal.message.contains("does not exist"), "{refusal:?}");
    assert_eq!(rig.here.spaces().len(), 1);
    rig.here.core.shutdown().await;
}

/// The commit is fetched when it is missing, also from a clone that follows
/// one branch only, and origin is left alone when it is there.
#[tokio::test]
async fn the_commit_is_fetched_only_when_it_is_missing() {
    let rig = rig().await;
    let project = &rig.origin.project;
    let clone = rig.dir.path().join("here");
    let bare = rig.origin.bare.to_str().unwrap();
    let args = ["clone", "-q", "--single-branch", "--", bare, "here"];
    git(rig.dir.path(), &args);
    rig.here.project("project", &clone);
    let target = rig.here.target();

    let on_main = commit(project, "two", "2");
    git(project, &["push", "-q", "origin", "main"]);
    git(project, &["checkout", "-q", "-b", "feat/x"]);
    let on_branch = commit(project, "three", "3");
    git(project, &["push", "-q", "origin", "feat/x"]);
    for commit in [&on_main, &on_branch] {
        assert!(!has_commit(&clone, commit).await);
        let ready = target.prepare(rig.wanted(commit)).await.unwrap();
        assert_eq!(ready.space_id, "project");
        assert!(has_commit(&clone, commit).await);
    }

    let away = rig.origin.bare.with_extension("away");
    std::fs::rename(&rig.origin.bare, away).unwrap();
    target.prepare(rig.wanted(&on_branch)).await.unwrap();
    let refusal = target.prepare(rig.wanted(&"ab".repeat(20))).await;
    let refusal = refusal.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::FetchFailed);
    assert!(
        refusal
            .message
            .starts_with("Studio couldn’t fetch this project from origin: "),
        "{refusal:?}"
    );
    rig.here.core.shutdown().await;
}

#[tokio::test]
async fn the_project_that_fits_best_is_the_one() {
    let rig = rig().await;
    let target = rig.here.target();
    let ask = async |subfolder: Option<&str>| {
        let mut wanted = rig.wanted(&rig.head());
        wanted.subfolder = subfolder.map(str::to_owned);
        target.prepare(wanted).await.unwrap()
    };
    let main = rig.origin.clone_as("main");
    let linked = rig.dir.path().join("linked");
    let args = ["worktree", "add", "-q", linked.to_str().unwrap()];
    git(&main, &args);
    // Another repository, another computer's project and a folder that is
    // gone are none of them.
    let elsewhere = rig.dir.path().join("elsewhere");
    git(rig.dir.path(), &["init", "-q", "elsewhere"]);
    rig.here.project("unrelated", &elsewhere);
    rig.here.project("missing", &rig.dir.path().join("missing"));
    let path = main.to_string_lossy();
    let workspace = &rig.here.core.workspace;
    workspace
        .create_space("theirs", "other", &path, None, true)
        .unwrap();

    rig.here.project("linked", &linked);
    let ready = ask(None).await;
    assert_eq!(ready.space_id, "linked");
    // The worktree is made from the checkout that stays.
    assert_eq!(ready.repo_path, main.to_string_lossy());
    rig.here.project("app", &main.join("app"));
    assert_eq!(ask(None).await.space_id, "linked", "the same folder first");
    rig.here.project("main", &main);
    assert_eq!(ask(None).await.space_id, "main");
    rig.here.project("later", &rig.origin.clone_as("later"));
    assert_eq!(ask(None).await.space_id, "main", "the oldest");
    assert_eq!(ask(Some("app")).await.space_id, "app");
    assert_eq!(ask(Some("web")).await.space_id, "main", "the one it is in");
    std::fs::create_dir(main.join("web")).unwrap();
    rig.here.project("web", &main.join("web"));
    assert_eq!(
        ask(Some("web")).await.space_id,
        "web",
        "before an older one"
    );
    rig.here.core.shutdown().await;
}

/// The other computer's SSH alias means nothing here: the repository's name
/// on GitHub finds the project, and is what gets cloned.
#[tokio::test]
async fn a_github_project_is_found_and_cloned_by_its_name() {
    for (origin, github, from) in [
        (
            "git@github-work:acme/app.git",
            Some("acme/app"),
            "git@github.com:acme/app.git",
        ),
        (
            "https://github.com/acme/app",
            Some("acme/app"),
            "https://github.com/acme/app",
        ),
        (
            "git@git.example.com:a/b.git",
            None,
            "git@git.example.com:a/b.git",
        ),
    ] {
        assert_eq!(clone_url(origin, github), from);
    }

    let rig = rig().await;
    let clone = rig.with_project();
    let url = "ssh://git@github.com/Acme/App.git";
    git(&clone, &["remote", "set-url", "origin", url]);
    let mut wanted = rig.wanted(&rig.head());
    wanted.origin_url = "git@github-work:acme/app.git".into();
    wanted.github_repo = Some("acme/app".into());
    let ready = rig.here.target().prepare(wanted).await.unwrap();
    assert_eq!(ready.space_id, "project");
    rig.here.core.shutdown().await;
}

/// A Cloud computer's GitHub access, which writes down when it is asked for.
#[cfg(unix)]
struct Access {
    asked: Arc<Mutex<Vec<String>>>,
    /// Run each time, with how often it was asked before.
    then: Box<dyn Fn(usize) + Send + Sync>,
}

#[cfg(unix)]
#[async_trait]
impl crate::registry::RunEnvironment for Access {
    async fn prepare(&self, _: HarnessId, _: &mut RunRequest) -> Result<(), String> {
        Ok(())
    }
    async fn github_access(&self, repo: &str) -> Result<(), String> {
        let mut asked = lock(&self.asked);
        (self.then)(asked.len());
        asked.push(repo.to_owned());
        Ok(())
    }
}

/// `git` over ssh in `clone` reaches `bare`, once `pass` exists.
#[cfg(unix)]
fn ssh_to(clone: &Path, bare: &Path, pass: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = pass.with_extension("ssh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n[ -e '{}' ] || {{ echo 'fatal: token expired' >&2; exit 1; }}\nexec git-upload-pack '{}'\n",
            pass.display(),
            bare.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        clone,
        &["config", "core.sshCommand", script.to_str().unwrap()],
    );
    git(clone, &["config", "ssh.variant", "simple"]);
}

/// The access is renewed before the clone and before the fetch: an expired
/// token doesn't stop either. The clone itself is one that is already in
/// Halterio's folder, put there the moment access is asked for, so no
/// network is needed.
#[cfg(unix)]
#[tokio::test]
async fn github_access_is_renewed_before_the_clone_and_the_fetch() {
    let rig = rig().await;
    let repos = rig.dir.path().join("Studio data/repos");
    std::fs::create_dir_all(&repos).unwrap();
    let (bare, pass) = (rig.origin.bare.clone(), rig.dir.path().join("pass"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let url = "git@github.com:acme/app.git";
    let then = {
        let (repos, bare, pass) = (repos.clone(), bare.clone(), pass.clone());
        move |before: usize| {
            if before == 0 {
                let args = ["clone", "-q", "--", bare.to_str().unwrap(), "app"];
                git(&repos, &args);
                let clone = repos.join("app");
                git(&clone, &["remote", "set-url", "origin", url]);
                ssh_to(&clone, &bare, &pass);
            } else {
                std::fs::write(&pass, "").unwrap();
            }
        }
    };
    let environment = Access {
        asked: asked.clone(),
        then: Box::new(then),
    };
    rig.here
        .core
        .registry
        .set_run_environment(Arc::new(environment));

    let mut wanted = rig.wanted(&rig.head());
    wanted.origin_url = url.into();
    wanted.github_repo = Some("acme/app".into());
    let ready = rig.here.target().prepare(wanted.clone()).await.unwrap();
    assert!(ready.repo_path.ends_with("repos/app"), "{ready:?}");
    assert_eq!(*lock(&asked), ["acme/app"], "the commit was there");

    wanted.commit = commit(&rig.origin.project, "two", "2");
    git(&rig.origin.project, &["push", "-q", "origin", "main"]);
    rig.here.target().prepare(wanted).await.unwrap();
    assert_eq!(*lock(&asked), ["acme/app", "acme/app"]);
    rig.here.core.shutdown().await;
}

/// A project in a folder of its repository: cloned, it is that folder, and
/// the session works in the same one of its worktree.
#[tokio::test]
async fn a_project_in_a_subfolder_stays_one() {
    let mut rig = rig().await;
    let mut wanted = rig.wanted(&rig.head());
    wanted.subfolder = Some("app".into());
    let ready = rig.here.target().prepare(wanted).await.unwrap();
    let space = &rig.here.spaces()[0];
    assert_eq!(
        Path::new(&space.path),
        Path::new(&ready.repo_path).join("app")
    );

    let mut request = rig.start();
    request.space_id = ready.space_id;
    request.subfolder = Some("app".into());
    request.from.cwd = "/Users/x/app/app".into();
    let mut answer = message("a2", MessageRole::Assistant, "done");
    answer.parts.push(MessagePart::Tool {
        id: "t".into(),
        call: halterio_proto::ToolCall::WriteFile {
            path: "/Users/x/app/app/main.rs".into(),
            content: None,
        },
        is_error: false,
        resolved: true,
        output: None,
        diff: None,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        diff_stats: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
    });
    request.entries.extend(wire(&[answer]));
    let chat = rig.started(request).await;
    let cwd = PathBuf::from(chat.cwd.unwrap());
    assert!(cwd.ends_with("app") && cwd.join("main.rs").is_file());
    assert_eq!(
        git(&cwd, &["rev-parse", "--show-prefix"]).trim_end_matches('/'),
        "app"
    );
    let run = rig.here.send(&chat.id, "Go on").await;
    assert_eq!(run.cwd, cwd.to_string_lossy());
    assert!(run.prompt.contains("- main.rs\n"), "{}", run.prompt);
    rig.here.core.shutdown().await;
}

/// Everything wrong with what comes in refuses, and leaves nothing.
#[tokio::test]
async fn what_does_not_fit_is_refused_and_leaves_nothing() {
    type Break = fn(&mut StartChatContinuationRequest);
    let rig = rig().await;
    let clone = rig.with_project();
    // On this computer, but not in the commit that is asked for.
    git(&clone, &["switch", "-q", "-c", "later"]);
    std::fs::create_dir(clone.join("later")).unwrap();
    commit(&clone, "later/file", "x");
    let path = rig.origin.project.to_string_lossy();
    let workspace = &rig.here.core.workspace;
    workspace
        .create_space("theirs", "other", &path, None, true)
        .unwrap();
    rig.here.project("gone", &rig.dir.path().join("gone"));

    let cases: &[(&str, RefusalCode, Break)] = &[
        ("id isn’t one", RefusalCode::StartFailed, |r| {
            r.chat_id = "../../escape".into();
        }),
        ("isn’t a commit id", RefusalCode::StartFailed, |r| {
            r.commit = "main".into();
        }),
        ("isn’t there", RefusalCode::CommitNotFound, |r| {
            r.commit = "ab".repeat(20);
        }),
        ("no longer there", RefusalCode::StartFailed, |r| {
            r.space_id = "theirs".into();
        }),
        ("no longer there", RefusalCode::StartFailed, |r| {
            r.space_id = "gone".into();
        }),
        ("isn’t inside", RefusalCode::StartFailed, |r| {
            r.subfolder = Some("../outside".into());
        }),
        ("isn’t inside", RefusalCode::StartFailed, |r| {
            r.subfolder = Some("/etc".into());
        }),
        ("isn’t in that commit", RefusalCode::StartFailed, |r| {
            r.subfolder = Some("later".into());
        }),
        ("isn’t in that commit", RefusalCode::StartFailed, |r| {
            r.subfolder = Some("README.md".into());
        }),
        ("doesn’t know", RefusalCode::StartFailed, |r| {
            r.entries[0]["role"] = json!("narrator");
        }),
        ("doesn’t know", RefusalCode::StartFailed, |r| {
            r.entries[1]["parts"][0]["kind"] = json!("hologram");
        }),
        ("same message twice", RefusalCode::StartFailed, |r| {
            r.entries[2]["id"] = json!("u1");
        }),
        ("same message twice", RefusalCode::StartFailed, |r| {
            r.entries[1]["id"] = json!(format!("fork:{}", r.chat_id));
        }),
        ("no message", RefusalCode::StartFailed, |r| {
            r.entries = vec![];
        }),
        ("too long", RefusalCode::StartFailed, |r| {
            r.entries[1]["parts"][0]["text"] = json!("x".repeat(MAX_HISTORY_BYTES));
        }),
    ];
    for (says, code, break_it) in cases {
        let mut request = rig.start();
        break_it(&mut request);
        let refusal = rig.refuses(request).await;
        assert_eq!(refusal.code, *code, "{says}: {}", refusal.message);
        assert!(
            refusal.message.contains(says),
            "{says}: {}",
            refusal.message
        );
    }
    rig.started(rig.start()).await;
    rig.here.core.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_worktree_that_fails_leaves_no_session() {
    use std::os::unix::fs::PermissionsExt;
    let rig = rig().await;
    let clone = rig.with_project();
    let hook = clone.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = |body: &str| {
        std::fs::write(&hook, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script("echo 'setup broke' >&2; exit 1");
    let refusal = rig.refuses(rig.start()).await;
    assert_eq!(refusal.code, RefusalCode::WorktreeFailed);
    let short = &rig.head()[..7];
    assert_eq!(
        refusal.message,
        format!("Couldn’t make a worktree on commit {short} on Studio: setup broke.")
    );
    // Made, but not one the session can work in.
    script("rm -rf app");
    let mut request = rig.start();
    request.subfolder = Some("app".into());
    let refusal = rig.refuses(request).await;
    assert!(
        refusal.message.contains("isn’t in the new worktree"),
        "{refusal:?}"
    );
    rig.here.core.shutdown().await;
}

#[tokio::test]
async fn the_same_id_again_is_the_same_session() {
    let rig = rig().await;
    rig.with_project();
    let request = rig.start();
    // Two at once make one.
    let target = rig.here.target();
    let (one, two) = tokio::join!(target.start(request.clone()), target.start(request.clone()));
    let one = one.unwrap().chat.unwrap();
    assert_eq!(Some(&one), two.unwrap().chat.as_ref());
    // A later one asks for another commit; the question asks for nothing.
    let mut again = request.clone();
    again.commit = "ab".repeat(20);
    assert_eq!(rig.started(again).await.id, one.id);
    let question = StartChatContinuationRequest {
        chat_id: one.id.clone(),
        from: ContinuationSourceSession {
            chat_id: "main".into(),
            ..Default::default()
        },
        existing_only: true,
        ..Default::default()
    };
    assert_eq!(rig.started(question.clone()).await.id, one.id);
    // It is the continuation of that session only.
    let mut other = request.clone();
    other.from.chat_id = "another".into();
    assert!(rig.refuses(other).await.message.contains("another session"));

    // Deleted, it is gone, and doesn't come back.
    rig.here.core.workspace.delete_chat(&one.id).unwrap();
    assert_eq!(target.start(question).await.unwrap().chat, None);
    let refusal = target.start(request).await.unwrap_err();
    assert!(refusal.message.contains("deleted"), "{refusal:?}");
    assert_eq!(rig.here.chat(&one.id), None);
    rig.here.core.shutdown().await;
}

/// The row can sync here from another computer of the account, which then
/// has the session.
#[tokio::test]
async fn a_session_another_computer_has_is_not_the_answer() {
    let rig = rig().await;
    rig.with_project();
    let request = rig.start();
    let mut chat = rig.started(rig.start()).await;
    chat.id = request.chat_id.clone();
    chat.device_id = "other".into();
    rig.here.core.workspace.import_chat_row(&chat).unwrap();
    let refusal = rig.here.target().start(request).await.unwrap_err();
    assert!(refusal.message.contains("another session"), "{refusal:?}");
    rig.here.core.shutdown().await;
}

/// "It isn't there" is final: the attempt was dropped, so its start must not
/// make a session nobody knows of.
#[tokio::test]
async fn a_start_after_the_answer_none_is_refused() {
    let rig = rig().await;
    rig.with_project();
    let request = rig.start();
    let question = StartChatContinuationRequest {
        existing_only: true,
        ..request.clone()
    };
    let answer = rig.here.target().start(question).await.unwrap();
    assert_eq!(answer.chat, None);
    let refusal = rig.refuses(request).await;
    assert!(refusal.message.contains("given up"), "{refusal:?}");
    rig.here.core.shutdown().await;
}

/// The question waits for a start that is still at it.
#[tokio::test]
async fn the_question_waits_for_a_start_that_runs() {
    let rig = rig().await;
    rig.with_project();
    let request = rig.start();
    let mut made = rig.started(rig.start()).await;
    made.id = request.chat_id.clone();
    let target = rig.here.target();
    let running = target.inner.starts.hold(&request.chat_id).await;
    let asking = tokio::spawn({
        let (target, mut question) = (target.clone(), request.clone());
        question.existing_only = true;
        async move { target.start(question).await }
    });
    // Without the lock it would have answered by now.
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    rig.here.core.workspace.import_chat_row(&made).unwrap();
    drop(running);
    let answer = asking.await.unwrap().unwrap();
    assert_eq!(answer.chat.map(|chat| chat.id), Some(request.chat_id));
    rig.here.core.shutdown().await;
}

/// The connection drops in the middle: the session is made all the same, and
/// the question finds it.
#[tokio::test]
async fn a_caller_that_goes_away_leaves_a_whole_session() {
    let rig = rig().await;
    rig.with_project();
    let request = rig.start();
    let target = rig.here.target();
    {
        let mut start = Box::pin(target.start(request.clone()));
        assert!(futures::poll!(start.as_mut()).is_pending());
    }
    let question = StartChatContinuationRequest {
        existing_only: true,
        ..request.clone()
    };
    let chat = rig.started(question).await;
    assert_eq!(chat.id, request.chat_id);
    assert_eq!(rig.here.ids(&chat.id).len(), 4);
    rig.here.core.shutdown().await;
}

/// The engine stopped between transcript and row: the next try with the id
/// has only its own messages.
#[tokio::test]
async fn a_transcript_from_a_start_that_stopped_halfway_is_emptied() {
    let rig = rig().await;
    rig.with_project();
    let mut request = rig.start();
    let doc = rig.here.core.doc_host.open(&request.chat_id).unwrap();
    for id in ["old", "u1"] {
        let old = message(id, MessageRole::User, "from the first try");
        doc.doc().push_message(&old).unwrap();
    }
    rig.here.core.doc_host.persist_fork(&doc).unwrap();
    request.commit = commit(&rig.origin.project, "two", "2");
    git(&rig.origin.project, &["push", "-q", "origin", "main"]);
    rig.here
        .target()
        .prepare(rig.wanted(&request.commit))
        .await
        .unwrap();
    let chat = rig.started(request.clone()).await;
    let seam = format!("fork:{}", chat.id);
    assert_eq!(rig.here.ids(&chat.id), ["u1", "a1", "u2", &seam]);
    let first = &rig.here.entries(&chat.id)[0];
    assert_eq!(*first, message("u1", MessageRole::User, "fix it"));
    let cwd = chat.cwd.unwrap();
    assert_eq!(git(Path::new(&cwd), &["rev-parse", "HEAD"]), request.commit);
    rig.here.core.shutdown().await;
}

/// A held session stays held, whatever its settings say, and what acts on
/// the source or points at its files' contents is left out here as well.
#[tokio::test]
async fn a_held_session_stays_held_and_carries_nothing_that_acts() {
    let rig = rig().await;
    rig.with_project();
    let mut request = rig.start();
    request.held_at = Some(SandboxLevel::ReadOnly);
    request.config.as_mut().unwrap().sandbox = SandboxLevel::DangerFullAccess;
    request.title = "Fix login (continued)".into();
    let mut waiting = message("w", MessageRole::System, "");
    waiting.parts = vec![MessagePart::Waiting {
        id: "w".into(),
        on: "CI".into(),
        needs_you: false,
        link: None,
        ended: false,
    }];
    request.entries.extend(wire(&[waiting]));
    let id = request.chat_id.clone();
    let chat = rig.started(request).await;
    let enforcement = rig.here.core.sessions.enforcement();
    assert_eq!(enforcement.level_of(&id), Some(SandboxLevel::ReadOnly));
    assert!(enforcement.is_marked(&id), "also after a restart");
    assert_eq!(chat.title.as_deref(), Some("Fix login (continued)"));
    assert!(!rig.here.ids(&id).contains(&"w".to_owned()));
    // This engine gave it its folder and level.
    let workspace = &rig.here.core.workspace;
    assert!(workspace.gave_folder(&id, chat.cwd.as_deref().unwrap()));
    assert!(workspace.gave_full_access(&id));
    rig.here.core.shutdown().await;
}

/// The project's setup Action runs in the new worktree.
#[cfg(unix)]
#[tokio::test]
async fn the_setup_action_runs_in_the_new_worktree() {
    let rig = rig().await;
    let clone = rig.with_project();
    let pipe = rig.dir.path().join("where");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    rig.here
        .core
        .project_actions
        .upsert(
            "project",
            &clone,
            None,
            halterio_proto::ProjectActionDraft {
                name: "Setup".into(),
                command: format!("pwd > '{}'", pipe.display()),
                icon: halterio_proto::ProjectActionIcon::Play,
                run_on_worktree_create: true,
                run_on_worktree_remove: false,
            },
        )
        .unwrap();
    let chat = rig.started(rig.start()).await;
    // Its own thread: when nothing writes, the read never ends, and a
    // blocking task would keep the test from failing.
    let (said, ran) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || said.send(std::fs::read_to_string(pipe)));
    let ran = tokio::time::timeout(WAIT, ran).await.unwrap().unwrap();
    assert_eq!(
        std::fs::canonicalize(ran.unwrap().trim()).unwrap(),
        std::fs::canonicalize(chat.cwd.unwrap()).unwrap()
    );
    rig.here.core.shutdown().await;
}

/// Cut above the seam, the new chat is all messages from elsewhere: it still
/// says so, and no file they name can be read through it from another
/// device.
#[tokio::test]
async fn a_chat_cut_from_a_continuation_still_gives_no_permission() {
    let mut rig = rig().await;
    rig.with_project();
    let chat = rig.started(rig.start()).await;
    let client = halterio_rpc::memory_client(rig.here.core.rpc_service());
    let _: Chat = client
        .call_as(
            methods::FORK_CHAT_AT,
            json!({ "chatId": "fork", "sourceChatId": chat.id, "messageId": "u1" }),
        )
        .await
        .unwrap();
    let _: Chat = client
        .call_as(
            methods::FORK_SIDE_CHAT,
            json!({ "chatId": "side", "sourceChatId": chat.id }),
        )
        .await
        .unwrap();
    let seam = format!("fork:{}", chat.id);
    let edited: EditChatMessageResponse = client
        .call_as(
            methods::EDIT_CHAT_MESSAGE,
            json!({ "chatId": chat.id, "messageId": "u2", "keptChatId": "kept" }),
        )
        .await
        .unwrap();
    assert_eq!(rig.here.ids("fork"), ["u1", "a1", &seam, "fork:fork"]);
    assert_eq!(rig.here.ids("side"), ["u1", "a1", &seam, "fork:side"]);
    assert_eq!(rig.here.ids(&chat.id), ["u1", "a1", &seam, "edit:kept"]);
    assert_eq!(rig.here.ids("kept"), ["u1", "a1", "u2", &seam, "fork:kept"]);
    for id in ["fork", "side", "kept", &edited.chat.id] {
        let entries = rig.here.entries(id);
        assert!(
            carried::own_entries(&entries)
                .iter()
                .all(|entry| entry.role == MessageRole::System),
            "{id}"
        );
    }
    // And its agent is told where that ran.
    let run = rig.here.send("fork", "Go on").await;
    assert!(run.prompt.contains("It began on another computer"));
    rig.here.core.shutdown().await;
}
