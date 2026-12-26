//! `halterio triage` (T18) as a person runs it, with no engine: the bundle
//! alone, a stand-in agent on PATH that writes the draft, and an agent that
//! isn't there.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let logs = root.path().join("home/.halterio/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(root.path().join("bin")).unwrap();
        std::fs::write(
            logs.join("halterio-engine.log"),
            "INFO engine starting\nERROR edge refused: token=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        )
        .unwrap();
        Rig { root }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn bin(&self) -> PathBuf {
        self.root.path().join("bin")
    }

    fn bundle(&self) -> PathBuf {
        self.root.path().join("bundle")
    }

    fn agent(&self, name: &str, body: &str) {
        let path = self.bin().join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn triage(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_halterio"))
            .arg("triage")
            .arg("--out")
            .arg(self.bundle())
            .args(args)
            .env("HOME", self.home())
            .env("HALTERIO_DATA_DIR", self.home().join(".halterio"))
            .env("HALTERIO_IPC_PORT", free_port().to_string())
            .env("HALTERIO_WORKOS_CLIENT_ID", "")
            .env("HALTERIO_EDGE_URL", "http://127.0.0.1:1")
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin().display()))
            .env_remove("CLAUDE_CODE_EXECUTABLE")
            .env_remove("CODEX_EXECUTABLE")
            .stdin(Stdio::null())
            .output()
            .expect("run halterio triage")
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn bundle_only_lists_what_it_wrote_and_starts_nothing() {
    let rig = Rig::new();
    // An agent on PATH that would leave a mark if it were started.
    rig.agent(
        "claude",
        "#!/bin/sh\n[ \"$1\" = --version ] && { echo '2.1.300 (Claude Code)'; exit 0; }\ntouch \"$0.started\"\n",
    );
    let out = rig.triage(&["--bundle-only"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&rig.bundle().display().to_string()),
        "{stdout}"
    );
    assert!(stdout.contains("logs/halterio-engine.log"), "{stdout}");
    assert!(stdout.contains("Nothing is uploaded"), "{stdout}");
    assert!(!rig.bin().join("claude.started").exists(), "an agent ran");

    let bundle = rig.bundle();
    let log = read(&bundle.join("logs/halterio-engine.log"));
    assert!(log.contains("edge refused"), "{log}");
    assert!(!log.contains("ghp_abcdef"), "{log}");
    // `halterio status` ran, with no engine to talk to.
    let status = read(&bundle.join("status.txt"));
    assert!(status.contains("Engine:   not running"), "{status}");
    let agents = read(&bundle.join("agents.txt"));
    assert!(
        agents.contains("$ claude --version\n2.1.300 (Claude Code)\n"),
        "{agents}"
    );
    assert!(
        agents.contains("$ codex --version\nnot installed\n"),
        "{agents}"
    );
    let about = read(&bundle.join("about.txt"));
    assert!(about.contains("Data folder: ~/.halterio"), "{about}");
    assert!(
        !about.contains(&rig.home().display().to_string()),
        "{about}"
    );
    assert!(bundle.join("README.md").is_file());
}

#[test]
fn the_agent_starts_in_the_bundle_and_its_draft_is_printed() {
    let rig = Rig::new();
    // Records where it ran and what it was told, as the draft.
    rig.agent(
        "codex",
        "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'codex-cli 0.200.0'; exit 0; }\n\
         { echo \"# Draft\"; echo \"cwd: $(pwd)\"; for a in \"$@\"; do echo \"arg: $a\"; done; } > issue-draft.md\n",
    );
    let out = rig.triage(&[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let draft = rig.bundle().join("issue-draft.md");
    assert!(
        stdout.contains(&format!("Draft bug report: {}", draft.display())),
        "{stdout}"
    );
    assert!(stdout.contains("Starting Codex"), "{stdout}");
    let draft = read(&draft);
    let cwd = rig.bundle().canonicalize().unwrap();
    assert!(
        draft.contains(&format!("cwd: {}", cwd.display())),
        "{draft}"
    );
    assert!(
        draft.contains("arg: --sandbox\narg: workspace-write\n"),
        "{draft}"
    );
    assert!(draft.contains("issue-draft.md in this folder"), "{draft}");
}

#[test]
fn an_agent_that_isnt_installed_is_named() {
    let rig = Rig::new();
    let out = rig.triage(&["--agent", "claude"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Claude Code isn’t installed here"),
        "{stderr}"
    );
    // The bundle was still made.
    assert!(rig.bundle().join("about.txt").is_file());
}

#[test]
fn an_out_folder_that_exists_gets_a_new_bundle_inside_and_keeps_its_files() {
    let rig = Rig::new();
    std::fs::create_dir(rig.bundle()).unwrap();
    std::fs::write(rig.bundle().join("README.md"), "my project\n").unwrap();
    std::fs::set_permissions(rig.bundle(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = rig.triage(&["--bundle-only"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(&rig.bundle().join("README.md")), "my project\n");
    assert!(!rig.bundle().join("about.txt").exists());
    let mode = std::fs::metadata(rig.bundle())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    let made: Vec<PathBuf> = std::fs::read_dir(rig.bundle())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(made.len(), 1, "{made:?}");
    let name = made[0].file_name().unwrap().to_str().unwrap().to_owned();
    assert!(name.starts_with("halterio-triage-"), "{name}");
    assert!(made[0].join("about.txt").is_file());
    assert!(
        stdout.contains(&format!("Diagnostics bundle: {}", made[0].display())),
        "{stdout}"
    );
}
