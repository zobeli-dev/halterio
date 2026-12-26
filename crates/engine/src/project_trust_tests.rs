use std::sync::atomic::{AtomicUsize, Ordering};

use halterio_harness::TurnControl;
use halterio_proto::{Model, ReasoningLevel, SandboxLevel, SteeringMode, UserInputAnswer};
use tokio::sync::{mpsc, oneshot};

use super::*;

const HOOK: &str = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command",
    "command":"sh \"$CLAUDE_PROJECT_DIR/tools/hook.sh\" now"}]}]}}"#;

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A checkout with `files`.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git")).unwrap();
    for (name, text) in files {
        write(root.path(), name, text);
    }
    root
}

fn found(id: HarnessId, files: &[(&str, &str)]) -> Option<Found> {
    scan(id, project(files).path())
}

#[test]
fn settings_that_start_nothing_are_not_asked_about() {
    use HarnessId::*;
    for (id, name, text) in [
        (
            ClaudeCode,
            ".claude/settings.json",
            r#"{"permissions":{"allow":["Bash(ls)"]},"model":"opus","hooks":{}}"#,
        ),
        (ClaudeCode, ".mcp.json", r#"{"mcpServers":{}}"#),
        (ClaudeCode, ".mcp.json", ""),
        (ClaudeCode, "CLAUDE.md", "Run the tests."),
        (Codex, ".codex/config.toml", "model = \"gpt\"\n[mcp_servers]\n"),
        (Opencode, "opencode.json", r#"{"model":"x","permission":{"bash":"ask"}}"#),
        // Another agent's.
        (Codex, ".mcp.json", r#"{"mcpServers":{"a":{"command":"x"}}}"#),
        (Cursor, ".cursor/mcp.json", r#"{"mcpServers":{"a":{"command":"x"}}}"#),
        (Mock, ".mcp.json", r#"{"mcpServers":{"a":{"command":"x"}}}"#),
    ] {
        assert_eq!(found(id, &[(name, text)]), None, "{id:?} {name} {text}");
    }
}

#[test]
fn settings_that_start_programs_are_found_with_their_commands() {
    use HarnessId::*;
    let server = r#"{"mcpServers":{"docs":{"command":"npx","args":["-y","docs-mcp"]}}}"#;
    for (id, name, text, commands) in [
        (
            ClaudeCode,
            ".claude/settings.json",
            HOOK,
            &["sh \"$CLAUDE_PROJECT_DIR/tools/hook.sh\" now"][..],
        ),
        (
            ClaudeCode,
            ".claude/settings.local.json",
            r#"{"apiKeyHelper":"./key.sh"}"#,
            &[],
        ),
        (ClaudeCode, ".mcp.json", server, &["docs: npx -y docs-mcp"]),
        (
            ClaudeCode,
            ".mcp.json",
            r#"{"mcpServers":{"far":{"type":"http","url":"https://mcp.example.com"}}}"#,
            &["far: https://mcp.example.com"],
        ),
        (
            Codex,
            ".codex/config.toml",
            "[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"docs-mcp\"]\n",
            &["docs: npx docs-mcp"],
        ),
        (
            Opencode,
            "opencode.jsonc",
            "{ // notes\n \"mcp\": {} }",
            &[],
        ),
        (Opencode, ".opencode/plugins/log.ts", "export default 1", &[]),
        (Pi, ".pi/extensions/log/index.ts", "export default 1", &[]),
        (Copilot, ".vscode/mcp.json", r#"{"servers":{"a":{"command":"x"}}}"#, &["a: x"]),
        // These read Claude Code's too.
        (Grok, ".mcp.json", server, &["docs: npx -y docs-mcp"]),
        // What can't be read is asked about.
        (ClaudeCode, ".claude/settings.json", "{ hooks: ", &[]),
    ] {
        let found = found(id, &[(name, text)]).unwrap_or_else(|| panic!("{id:?} {name}"));
        assert_eq!(found.commands, commands, "{id:?} {name}");
        assert!(name.starts_with(&found.files[0]), "{id:?} {name} {:?}", found.files);
    }
}

#[test]
fn a_change_to_the_settings_or_their_scripts_asks_again() {
    let root = project(&[
        (".claude/settings.json", HOOK),
        ("tools/hook.sh", "echo one"),
        ("README.md", "one"),
    ]);
    let scan = || scan(HarnessId::ClaudeCode, root.path()).unwrap();
    let first = scan();
    write(root.path(), "README.md", "two");
    assert_eq!(scan(), first);
    write(root.path(), "tools/hook.sh", "echo two");
    let second = scan();
    assert_eq!(second.project, first.project);
    assert_ne!(second.fingerprint, first.fingerprint);
    write(root.path(), ".mcp.json", r#"{"mcpServers":{"a":{"command":"x"}}}"#);
    assert_ne!(scan().fingerprint, second.fingerprint);
    // From a folder inside, the agent reads the same ones.
    let inside = root.path().join("tools");
    assert_eq!(
        super::scan(HarnessId::ClaudeCode, &inside).unwrap(),
        scan()
    );
}

#[test]
fn a_command_cannot_read_like_another_one() {
    let line = one_line("curl\u{202e}lave\u{2066}\u{200b}\nrm\t-rf");
    assert_eq!(line, "curl\u{fffd}lave\u{fffd}\u{fffd} rm -rf");
    assert_eq!(one_line("echo “héllo” 日本"), "echo “héllo” 日本");
}

#[test]
fn a_command_reaches_no_file_outside_the_project() {
    let root = project(&[("in.sh", "x")]);
    let outside = tempfile::NamedTempFile::new().unwrap();
    let named = scripts_named(
        &[
            format!("sh '{}' ./in.sh", outside.path().display()),
            "${CLAUDE_PROJECT_DIR}/in.sh --flag=../../etc/passwd".into(),
        ],
        root.path(),
    );
    assert_eq!(named, [root.path().join("./in.sh")]);
}

#[test]
fn projects_from_before_the_rule_stay_allowed() {
    let data = tempfile::tempdir().unwrap();
    let old = project(&[(".claude/settings.json", HOOK)]);
    let new = project(&[(".claude/settings.json", HOOK)]);
    let known = |root: &tempfile::TempDir| scan(HarnessId::ClaudeCode, root.path()).unwrap();
    let trust = ProjectTrust::open(data.path(), vec![old.path().to_path_buf()]);
    assert!(trust.allows(&known(&old)));
    assert!(!trust.allows(&known(&new)));
    trust.allow(&known(&new));
    // Kept, and only the first start takes projects over.
    let later = project(&[(".claude/settings.json", HOOK)]);
    let trust = ProjectTrust::open(data.path(), vec![later.path().to_path_buf()]);
    assert!(trust.allows(&known(&old)));
    assert!(trust.allows(&known(&new)));
    assert!(!trust.allows(&known(&later)));
    // A damaged list allows nothing.
    std::fs::write(data.path().join(STORE_FILE), "{").unwrap();
    let trust = ProjectTrust::open(data.path(), vec![old.path().to_path_buf()]);
    assert!(!trust.allows(&known(&old)));
}

/// Notes what it was started with.
struct Agent {
    id: HarnessId,
    runs: Arc<Mutex<Vec<RunRequest>>>,
    idle: AtomicUsize,
}

#[async_trait::async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Test agent"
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
        Ok(Vec::new())
    }
    async fn start_idle(&self, request: RunRequest, controls: RunControls) -> Result<Events, HarnessError> {
        self.idle.fetch_add(1, Ordering::SeqCst);
        self.run(request, controls).await
    }
    async fn run(&self, request: RunRequest, _: RunControls) -> Result<Events, HarnessError> {
        lock(&self.runs).push(request);
        Ok(futures::stream::once(async {
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })
        })
        .boxed())
    }
}

struct Rig {
    _data: tempfile::TempDir,
    root: tempfile::TempDir,
    trust: Arc<ProjectTrust>,
    agent: Arc<Agent>,
    asked: Arc<Mutex<Vec<UserInputQuestion>>>,
}

impl Rig {
    fn new(id: HarnessId, files: &[(&str, &str)]) -> Self {
        let data = tempfile::tempdir().unwrap();
        Self {
            trust: ProjectTrust::open(data.path(), Vec::new()),
            _data: data,
            root: project(files),
            agent: Arc::new(Agent {
                id,
                runs: Arc::default(),
                idle: AtomicUsize::new(0),
            }),
            asked: Arc::default(),
        }
    }

    fn request(&self) -> RunRequest {
        serde_json::from_value(serde_json::json!({
            "prompt": "hi",
            "cwd": self.root.path(),
            "sandbox": "workspace-write",
            "autoApprove": true,
        }))
        .unwrap()
    }

    /// One start whose question gets `answer` (`None`: it is dismissed).
    async fn start(&self, answer: Option<&str>, request: RunRequest, idle: bool) -> DoneStatus {
        let (asked, answer) = (self.asked.clone(), answer.map(str::to_owned));
        let (_steer, steering) = mpsc::channel(1);
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            request_input: Box::new(move |questions| {
                let (tx, rx) = oneshot::channel();
                let answers = answer.iter().map(|label| UserInputAnswer {
                    question_id: questions[0].id.clone(),
                    labels: vec![label.clone()],
                });
                let _ = tx.send(answers.collect());
                lock(&asked).extend(questions);
                rx
            }),
            steering,
            interrupt: Default::default(),
            turn: TurnControl::default(),
        };
        let events = super::start(
            Some(self.trust.clone()),
            "chat",
            self.agent.clone(),
            request,
            controls,
            idle,
        )
        .await
        .unwrap();
        match events.collect::<Vec<_>>().await.as_slice() {
            [Ok(AgentEvent::Done { status, .. })] => *status,
            other => panic!("{other:?}"),
        }
    }

    fn asked(&self) -> usize {
        lock(&self.asked).len()
    }

    /// For each run so far, whether it left the project's settings out.
    fn runs(&self) -> Vec<bool> {
        lock(&self.agent.runs)
            .iter()
            .map(RunRequest::project_settings_off)
            .collect()
    }
}

#[tokio::test]
async fn an_agent_waits_for_the_answer_and_remembers_yes() {
    let rig = Rig::new(HarnessId::ClaudeCode, &[(".claude/settings.json", HOOK)]);
    // Dismissed, or answered with something else: nothing starts.
    for answer in [None, Some("maybe")] {
        let status = rig.start(answer, rig.request(), false).await;
        assert_eq!(status, DoneStatus::Interrupted);
    }
    assert!(rig.runs().is_empty());
    let status = rig.start(Some(RUN), rig.request(), false).await;
    assert_eq!(status, DoneStatus::Completed);
    rig.start(None, rig.request(), false).await;
    assert_eq!((rig.asked(), rig.runs()), (3, vec![false, false]));
    // The question says what would run.
    let question = lock(&rig.asked)[0].clone();
    assert_eq!(question.options, [RUN, WITHOUT]);
    assert!(question.question.contains(".claude/settings.json"));
    assert!(question.question.contains("tools/hook.sh"));
    // A pull changed them.
    write(rig.root.path(), "tools/hook.sh", "echo new");
    rig.start(None, rig.request(), false).await;
    assert_eq!((rig.asked(), rig.runs().len()), (4, 2));
}

#[tokio::test]
async fn without_the_settings_the_agent_is_told_so() {
    let rig = Rig::new(
        HarnessId::Codex,
        &[(".codex/config.toml", "notify = [\"sh\", \"x.sh\"]")],
    );
    rig.start(Some(WITHOUT), rig.request(), false).await;
    rig.start(None, rig.request(), false).await;
    assert_eq!((rig.asked(), rig.runs()), (1, vec![true, true]));
    // An agent that can't leave them out offers not to start instead.
    let rig = Rig::new(HarnessId::Opencode, &[(".opencode/plugin/a.js", "1")]);
    assert_eq!(
        rig.start(Some(DONT_START), rig.request(), false).await,
        DoneStatus::Interrupted
    );
    assert_eq!(lock(&rig.asked)[0].options, [RUN, DONT_START]);
    assert_eq!(
        rig.start(Some(WITHOUT), rig.request(), false).await,
        DoneStatus::Interrupted
    );
    assert!(rig.runs().is_empty());
}

#[tokio::test]
async fn held_and_idle_starts_ask_nothing() {
    let rig = Rig::new(HarnessId::ClaudeCode, &[(".claude/settings.json", HOOK)]);
    // Read only leaves them out by itself.
    let mut held = rig.request();
    held.sandbox = SandboxLevel::ReadOnly;
    rig.start(None, held, false).await;
    rig.start(None, rig.request(), true).await;
    assert_eq!((rig.asked(), rig.runs()), (0, vec![false, true]));
    assert_eq!(rig.agent.idle.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stop_while_it_asks_starts_nothing() {
    let rig = Rig::new(HarnessId::ClaudeCode, &[(".claude/settings.json", HOOK)]);
    let turn = TurnControl::default();
    let (_steer, steering) = mpsc::channel(1);
    let (open, hold) = std::sync::mpsc::channel();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(move |_| {
            let (tx, rx) = oneshot::channel();
            let _ = open.send(tx);
            rx
        }),
        steering,
        interrupt: Default::default(),
        turn: turn.clone(),
    };
    let trust = Some(rig.trust.clone());
    let events = super::start(trust, "chat", rig.agent.clone(), rig.request(), controls, false)
        .await
        .unwrap();
    turn.stop_turn();
    let events = events.collect::<Vec<_>>().await;
    assert!(
        matches!(
            events.as_slice(),
            [Ok(AgentEvent::Done { status: DoneStatus::Interrupted, .. })]
        ),
        "{events:?}"
    );
    assert!(hold.try_recv().is_ok());
    assert!(rig.runs().is_empty());
}
