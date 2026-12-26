//! `halterio triage` (T18): gather what it takes to diagnose this install
//! into a folder, then start the person's own Claude Code or Codex there to
//! find the problem and draft a bug report into `issue-draft.md`.
//!
//! It works without a running engine. The bundle holds the newest lines of
//! each log, the version, how Halterio was installed, the OS, what
//! `halterio status` says and the agent CLIs' versions; tokens, keys and the
//! home folder are redacted, and the command lists what's in it before an
//! agent starts. Nothing is uploaded and no issue is filed: the draft stays
//! in the folder for the person to read and send, or not.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, ValueEnum};

/// The file the agent is asked to write.
pub const DRAFT: &str = "issue-draft.md";
/// How much of a log's end is read, at most, to find its last lines.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// How long `halterio status` and each `--version` may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Args, Debug, PartialEq)]
pub struct TriageArgs {
    /// The agent to start: the first one installed when omitted, Claude
    /// Code first.
    #[arg(long, value_enum)]
    pub agent: Option<Agent>,
    /// Only make the bundle and print where it is; start no agent.
    #[arg(long)]
    pub bundle_only: bool,
    /// How many of the newest lines of each log to include.
    #[arg(long, default_value_t = 500)]
    pub lines: usize,
    /// Where to make the bundle: this folder if it doesn't exist yet, else a
    /// new folder inside it (a new folder in the temp folder by default).
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    const ALL: [Agent; 2] = [Agent::Claude, Agent::Codex];

    fn program(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }

    /// An explicit path to the CLI, as the harnesses honour it.
    fn override_env(self) -> &'static str {
        match self {
            Agent::Claude => "CLAUDE_CODE_EXECUTABLE",
            Agent::Codex => "CODEX_EXECUTABLE",
        }
    }
}

pub fn run(data_dir: &Path, args: TriageArgs) -> anyhow::Result<()> {
    let home = home_dir();
    let facts = Facts::probe(data_dir);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = make_bundle_dir(args.out.as_deref(), &std::env::temp_dir(), &stamp)?;
    let included = write_bundle(&dir, data_dir, &facts, args.lines, home.as_deref())?;
    println!("Diagnostics bundle: {}", dir.display());
    println!("It holds (tokens, keys and your home folder are redacted):");
    for file in &included {
        println!("  {:<34} {}", file.name, file.what);
    }
    println!("Nothing is uploaded, and no issue is filed.");
    if args.bundle_only {
        return Ok(());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let (agent, program) = pick_agent(args.agent, &path)?;
    println!(
        "\nStarting {} in that folder to look for the problem. It writes a draft bug report to {DRAFT} there.\n",
        agent.name()
    );
    let status = agent_command(agent, &program, &dir)
        .status()
        .map_err(|e| anyhow::anyhow!("couldn’t start {}: {e}", program.display()))?;
    let draft = dir.join(DRAFT);
    if draft.is_file() {
        println!("\nDraft bug report: {}", draft.display());
        println!("Read it before you send it anywhere.");
    } else {
        println!(
            "\n{} ended{} without writing {DRAFT}. The bundle is still in {}.",
            agent.name(),
            if status.success() {
                ""
            } else {
                " with an error"
            },
            dir.display()
        );
    }
    Ok(())
}

/// What is learnt about the install by asking, not by reading logs.
#[derive(Debug, Default, Clone)]
pub struct Facts {
    pub about: String,
    pub status: String,
    pub agents: String,
}

impl Facts {
    fn probe(data_dir: &Path) -> Facts {
        let install = halterio_update::detect_install();
        let installed = halterio_update::installed_version(&install);
        let about = format!(
            "Halterio {}\nOS: {} {}\nInstall: {:?}\nInstalled on disk: {}\nData folder: {}\nExecutable: {}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            install,
            installed.as_deref().unwrap_or("unknown"),
            data_dir.display(),
            std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        );
        let status = match std::env::current_exe() {
            Ok(exe) => probe(Command::new(exe).arg("status")),
            Err(e) => format!("(couldn’t find this program: {e})"),
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        let agents = Agent::ALL
            .iter()
            .map(|agent| {
                let line = match find_agent(*agent, &path) {
                    Some(program) => probe(Command::new(&program).arg("--version")),
                    None => "not installed\n".into(),
                };
                // Not `codex: …`: the redactor hides what follows a
                // `code…:` label.
                format!("$ {} --version\n{line}", agent.program())
            })
            .collect();
        Facts {
            about,
            status,
            agents,
        }
    }
}

/// A command's stdout and stderr and how it exited, or why it didn't run.
fn probe(command: &mut Command) -> String {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return format!("(didn’t run: {e})\n"),
    };
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return format!("(no answer within {} s)\n", PROBE_TIMEOUT.as_secs());
            }
        }
    }
    match child.wait_with_output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            if !out.status.success() {
                text.push_str(&format!("({})\n", out.status));
            }
            text
        }
        Err(e) => format!("(couldn’t read its output: {e})\n"),
    }
}

/// One file of the bundle, as the command lists it.
#[derive(Debug, PartialEq)]
pub struct Included {
    pub name: String,
    pub what: String,
}

/// The bundle's folder, always a new one made by this call and private to
/// this user from the moment it exists (0700 on Unix), so nothing already
/// there is overwritten or has its permissions changed, and a name planted
/// in a shared temp folder (a symlink, someone else's folder) is skipped,
/// not followed. `--out` that doesn't exist yet becomes the bundle; one that
/// exists gets a new `halterio-triage-<stamp>` folder inside. Without
/// `--out` that folder goes in `temp`. A taken name gets a `-2`, `-3`, …
pub fn make_bundle_dir(out: Option<&Path>, temp: &Path, stamp: &str) -> anyhow::Result<PathBuf> {
    let name = format!("halterio-triage-{stamp}");
    let parent = match out {
        Some(out) if std::fs::symlink_metadata(out).is_err() => {
            if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            match create_private_dir(out) {
                Ok(()) => return Ok(out.to_path_buf()),
                // Made by someone else in between: put ours inside, as for
                // any folder that exists.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => out,
                Err(e) => {
                    return Err(anyhow::anyhow!("couldn’t make {}: {e}", out.display()));
                }
            }
        }
        Some(out) => out,
        None => temp,
    };
    for attempt in 1..=100 {
        let dir = if attempt == 1 {
            parent.join(&name)
        } else {
            parent.join(format!("{name}-{attempt}"))
        };
        match create_private_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(anyhow::anyhow!("couldn’t make {}: {e}", dir.display())),
        }
    }
    Err(anyhow::anyhow!(
        "couldn’t make a new folder for the bundle in {}: every name is taken",
        parent.display()
    ))
}

/// A new folder (it fails if anything is at `dir`, a symlink included),
/// created 0700 on Unix.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Write the bundle into `dir`, a new folder from [`make_bundle_dir`]:
/// the facts, the newest `lines` lines of every log in `{data_dir}/logs`
/// and of `daemon.log`, all redacted, and a README the agent reads first.
pub fn write_bundle(
    dir: &Path,
    data_dir: &Path,
    facts: &Facts,
    lines: usize,
    home: Option<&Path>,
) -> anyhow::Result<Vec<Included>> {
    create_private_dir(&dir.join("logs"))?;
    let mut included = Vec::new();
    std::fs::write(dir.join("README.md"), README)?;
    included.push(Included {
        name: "README.md".into(),
        what: "what this folder is".into(),
    });
    let mut put = |name: &str, text: &str, what: String, ours: bool| -> anyhow::Result<()> {
        // Our own reports hold no secrets, and the full redactor would hide
        // their values (`Auth: signed out` reads as a label and a secret):
        // only what is personal goes. Anything another program wrote gets
        // the full redactor.
        let text = if ours {
            redact_personal(text, home)
        } else {
            redact(text, home)
        };
        std::fs::write(dir.join(name), text)?;
        included.push(Included {
            name: name.to_owned(),
            what,
        });
        Ok(())
    };
    put(
        "about.txt",
        &facts.about,
        "version, OS, how Halterio was installed".into(),
        true,
    )?;
    put(
        "status.txt",
        &facts.status,
        "what `halterio status` says".into(),
        true,
    )?;
    put(
        "agents.txt",
        &facts.agents,
        "Claude Code and Codex versions".into(),
        false,
    )?;
    for log in log_files(data_dir) {
        let Some(file_name) = log.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(tail) = tail_lines(&log, lines) else {
            continue;
        };
        let count = tail.lines().count();
        put(
            &format!("logs/{file_name}"),
            &tail,
            format!("its last {count} lines"),
            false,
        )?;
    }
    Ok(included)
}

/// The logs a person would be asked for: every `*.log` and `*.log.old` in
/// `{data_dir}/logs`, and the service's `daemon.log`, newest name order.
fn log_files(data_dir: &Path) -> Vec<PathBuf> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(data_dir.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".log") || n.ends_with(".log.old"))
        })
        .collect();
    logs.sort();
    let daemon = data_dir.join("daemon.log");
    if daemon.is_file() {
        logs.push(daemon);
    }
    logs
}

/// The last `lines` lines of a file, reading at most its last
/// [`TAIL_BYTES`]: a log can be large, and only its end matters here.
fn tail_lines(path: &Path, lines: usize) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // A cut in the middle of a line leaves half a line: drop it.
    let text = if start > 0 {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    let all: Vec<&str> = text.lines().collect();
    let mut tail = all[all.len().saturating_sub(lines)..].join("\n");
    if !tail.is_empty() {
        tail.push('\n');
    }
    Ok(tail)
}

/// Tokens, keys, codes and urls' secrets out (the harness redactor), then
/// what is personal ([`redact_personal`]).
pub fn redact(text: &str, home: Option<&Path>) -> String {
    redact_personal(&halterio_harness::redact::redact_output(text), home)
}

/// The home folder as `~` and email addresses as `[email]`, so a draft
/// carries neither the person's name nor their account.
pub fn redact_personal(text: &str, home: Option<&Path>) -> String {
    let mut text = mask_emails(text);
    if let Some(home) = home.and_then(|h| h.to_str()).filter(|h| h.len() > 1) {
        let home = home.trim_end_matches(['/', '\\']);
        text = text.replace(home, "~");
    }
    text
}

/// `name@host.tld` → `[email]`: a run of address characters on both sides
/// of an `@`, with a dot in the host part.
fn mask_emails(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let host = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let start = out
                .char_indices()
                .rev()
                .take_while(|(_, c)| local(*c))
                .last()
                .map(|(at, _)| at);
            let end = (i + 1..chars.len())
                .find(|&j| !host(chars[j]))
                .unwrap_or(chars.len());
            let domain: String = chars[i + 1..end].iter().collect();
            let domain = domain.trim_end_matches('.');
            if let Some(start) = start
                && domain.contains('.')
            {
                out.truncate(start);
                out.push_str("[email]");
                // A sentence's full stop after the address stays.
                i += 1 + domain.chars().count();
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The agent to start and its program: the one asked for, which must be
/// installed, else the first installed of Claude Code and Codex.
fn pick_agent(asked: Option<Agent>, path: &std::ffi::OsStr) -> anyhow::Result<(Agent, PathBuf)> {
    if let Some(agent) = asked {
        return find_agent(agent, path)
            .map(|program| (agent, program))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{} isn’t installed here (no `{}` on PATH). The bundle is ready; run with --bundle-only to skip the agent.",
                    agent.name(),
                    agent.program()
                )
            });
    }
    Agent::ALL
        .iter()
        .find_map(|agent| find_agent(*agent, path).map(|program| (*agent, program)))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Neither Claude Code nor Codex is installed here. The bundle is ready; send it yourself or install one of them."
            )
        })
}

/// The agent's CLI: its `*_EXECUTABLE` override, else the first match on
/// `path`.
fn find_agent(agent: Agent, path: &std::ffi::OsStr) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os(agent.override_env()).filter(|p| !p.is_empty()) {
        let explicit = PathBuf::from(explicit);
        return explicit.is_file().then_some(explicit);
    }
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd"]
            .iter()
            .map(|ext| format!("{}.{ext}", agent.program()))
            .collect()
    } else {
        vec![agent.program().to_owned()]
    };
    std::env::split_paths(path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The interactive agent, started in the bundle with the triage prompt.
/// Codex runs in its workspace-write sandbox, so it can write only inside
/// the bundle; Claude Code asks before every edit and command, as usual.
pub fn agent_command(agent: Agent, program: &Path, dir: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(dir);
    match agent {
        Agent::Claude => {
            command.arg(PROMPT);
        }
        Agent::Codex => {
            command.args(["--sandbox", "workspace-write", PROMPT]);
        }
    }
    command
}

const PROMPT: &str = "This folder is a diagnostics bundle from my Halterio install (an app that runs coding agents). \
Read README.md, then about.txt, status.txt, agents.txt and the logs in logs/. Find out what is wrong and tell me, citing the log lines that show it. \
Work read-only: don’t change anything outside this folder, don’t install, update or restart anything, and ask me before you run any command. \
Then write a draft bug report to issue-draft.md in this folder: a short title, what happens, the likely cause with the log lines that show it, \
the versions and OS, and steps to reproduce if you can tell. Keep tokens, keys and personal paths out of it. \
Nothing gets sent anywhere; I’ll decide what to do with the draft.";

const README: &str = "# Halterio diagnostics bundle

Made by `halterio triage`. Nothing in this folder has been sent anywhere.

- `about.txt`: the Halterio version, the OS, and how Halterio was installed.
- `status.txt`: what `halterio status` printed.
- `agents.txt`: the Claude Code and Codex versions on this computer.
- `logs/`: the newest lines of each Halterio log.

Tokens, keys, sign-in codes and the home folder were replaced before writing
these files. An agent started by `halterio triage` writes its draft bug report
to `issue-draft.md` here.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn executable(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn the_bundle_holds_redacted_log_tails_and_the_facts() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home").join("ada");
        let data = home.join(".halterio");
        std::fs::create_dir_all(data.join("logs")).unwrap();
        let mut engine_log = String::new();
        for i in 0..50 {
            engine_log.push_str(&format!("line {i}\n"));
        }
        engine_log.push_str(&format!(
            "ERROR sync failed: Authorization: Bearer abcdef0123456789abcdef0123456789\nWARN opened {}/repo\n",
            home.display()
        ));
        engine_log.push_str("token=sk-ant-api03-SECRETSECRETSECRETSECRET\n");
        std::fs::write(data.join("logs/halterio-engine.log"), &engine_log).unwrap();
        std::fs::write(data.join("logs/halterio-headed.log.old"), "old run\n").unwrap();
        std::fs::write(data.join("logs/notes.txt"), "not a log\n").unwrap();
        std::fs::write(data.join("daemon.log"), "daemon up\n").unwrap();

        let out = make_bundle_dir(Some(&root.path().join("bundle")), root.path(), "s").unwrap();
        assert_eq!(out, root.path().join("bundle"));
        let facts = Facts {
            about: format!("Halterio 9.9.9\nData folder: {}\n", data.display()),
            status: "Engine:   not running\n".into(),
            agents: "$ claude --version\n2.1.300\n$ codex --version\nnot installed\n".into(),
        };
        let included = write_bundle(&out, &data, &facts, 5, Some(&home)).unwrap();
        let names: Vec<&str> = included.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "README.md",
                "about.txt",
                "status.txt",
                "agents.txt",
                "logs/halterio-engine.log",
                "logs/halterio-headed.log.old",
                "logs/daemon.log",
            ]
        );
        let engine = std::fs::read_to_string(out.join("logs/halterio-engine.log")).unwrap();
        assert_eq!(engine.lines().count(), 5, "{engine}");
        assert!(engine.starts_with("line 48\n"), "{engine}");
        assert!(!engine.contains("abcdef0123456789"), "{engine}");
        assert!(!engine.contains("SECRETSECRET"), "{engine}");
        assert!(!engine.contains("ada"), "{engine}");
        assert!(engine.contains("~/repo"), "{engine}");
        let about = std::fs::read_to_string(out.join("about.txt")).unwrap();
        assert_eq!(
            about,
            format!(
                "Halterio 9.9.9\nData folder: {}\n",
                Path::new("~").join(".halterio").display()
            )
        );
        assert_eq!(
            std::fs::read_to_string(out.join("logs/daemon.log")).unwrap(),
            "daemon up\n"
        );
        // The redactor reads `code…:` as a label; the agents' lines keep
        // their names out of that shape.
        assert_eq!(
            std::fs::read_to_string(out.join("agents.txt")).unwrap(),
            facts.agents
        );
        // Written as is: the README is ours.
        assert_eq!(
            std::fs::read_to_string(out.join("README.md")).unwrap(),
            README
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            let mode = std::fs::metadata(out.join("logs"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn a_folder_that_exists_is_left_alone_and_gets_a_new_one_inside() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("README.md"), "mine\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let first = make_bundle_dir(Some(&project), root.path(), "20261121-120000").unwrap();
        assert_eq!(first, project.join("halterio-triage-20261121-120000"));
        let second = make_bundle_dir(Some(&project), root.path(), "20261121-120000").unwrap();
        assert_eq!(second, project.join("halterio-triage-20261121-120000-2"));
        write_bundle(&first, root.path(), &Facts::default(), 5, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("README.md")).unwrap(),
            "mine\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&project).unwrap().permissions().mode();
            assert_eq!(
                mode & 0o777,
                0o755,
                "the folder it was given keeps its mode"
            );
        }
        // Without --out: a new folder in the temp folder.
        let temp = root.path().join("temp");
        std::fs::create_dir(&temp).unwrap();
        let made = make_bundle_dir(None, &temp, "s").unwrap();
        assert_eq!(made, temp.join("halterio-triage-s"));
    }

    #[cfg(unix)]
    #[test]
    fn a_name_planted_in_the_temp_folder_is_skipped_not_followed() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let temp = root.path().join("tmp");
        let victim = root.path().join("victim");
        std::fs::create_dir(&temp).unwrap();
        std::fs::create_dir(&victim).unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&victim, temp.join("halterio-triage-s")).unwrap();
        // A dangling one too.
        std::os::unix::fs::symlink(
            root.path().join("nowhere"),
            temp.join("halterio-triage-s-2"),
        )
        .unwrap();
        let made = make_bundle_dir(None, &temp, "s").unwrap();
        assert_eq!(made, temp.join("halterio-triage-s-3"));
        assert!(
            !std::fs::symlink_metadata(&made)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let mode = std::fs::metadata(&victim).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!root.path().join("nowhere").exists());
    }

    #[test]
    fn a_long_log_is_read_from_its_end_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let line = "x".repeat(99);
        let mut text = String::new();
        while (text.len() as u64) < TAIL_BYTES + 10_000 {
            text.push_str(&line);
            text.push('\n');
        }
        text.push_str("the end\n");
        std::fs::write(&path, &text).unwrap();
        let tail = tail_lines(&path, 3).unwrap();
        assert_eq!(tail, format!("{line}\n{line}\nthe end\n"));
        // More lines than the window holds: whole lines only.
        let all = tail_lines(&path, usize::MAX).unwrap();
        assert!(all.lines().all(|l| l == line || l == "the end"));
    }

    // Unix only: on Windows the CLIs are looked up as `claude.exe` /
    // `claude.cmd`, and any file counts as executable.
    #[cfg(unix)]
    #[test]
    fn the_first_installed_agent_is_picked_and_an_asked_one_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        let path = std::ffi::OsString::from(dir.path());
        assert!(pick_agent(None, &path).is_err());
        executable(&dir.path().join("codex"), "#!/bin/sh\n");
        // Not executable: not an agent.
        std::fs::write(dir.path().join("claude"), "").unwrap();
        let (agent, program) = pick_agent(None, &path).unwrap();
        assert_eq!(agent, Agent::Codex);
        assert_eq!(program, dir.path().join("codex"));
        let error = pick_agent(Some(Agent::Claude), &path)
            .unwrap_err()
            .to_string();
        assert!(error.contains("--bundle-only"), "{error}");
        executable(&dir.path().join("claude"), "#!/bin/sh\n");
        assert_eq!(pick_agent(None, &path).unwrap().0, Agent::Claude);
        assert_eq!(
            pick_agent(Some(Agent::Codex), &path).unwrap().0,
            Agent::Codex
        );
    }

    #[test]
    fn each_agent_starts_in_the_bundle_with_the_prompt() {
        let dir = Path::new("/tmp/bundle");
        let claude = agent_command(Agent::Claude, Path::new("/bin/claude"), dir);
        assert_eq!(claude.get_program(), "/bin/claude");
        assert_eq!(claude.get_current_dir(), Some(dir));
        let args: Vec<_> = claude.get_args().collect();
        assert_eq!(args, [PROMPT]);
        let codex = agent_command(Agent::Codex, Path::new("/bin/codex"), dir);
        let args: Vec<_> = codex.get_args().collect();
        assert_eq!(args, ["--sandbox", "workspace-write", PROMPT]);
        assert!(PROMPT.contains(DRAFT));
        assert!(PROMPT.contains("read-only"));
    }

    #[test]
    fn emails_are_masked_and_our_reports_keep_their_values() {
        assert_eq!(
            mask_emails("Auth: signed in as ada.l+x@example.co.uk. Done; me@host stays"),
            "Auth: signed in as [email]. Done; me@host stays"
        );
        assert_eq!(mask_emails("@scope/pkg a@b.c"), "@scope/pkg [email]");
        // `halterio status` as the bundle keeps it, and as the harness
        // redactor would have left it.
        let status = "Auth:     signed out (optional in local-only mode)\n";
        assert_eq!(redact_personal(status, None), status);
        assert_ne!(redact(status, None), status);
    }

    #[test]
    fn home_is_replaced_but_a_root_home_is_left_alone() {
        assert_eq!(
            redact("/home/ada/x and /home/ada", Some(Path::new("/home/ada/"))),
            "~/x and ~"
        );
        assert_eq!(redact("/etc/x", Some(Path::new("/"))), "/etc/x");
    }
}
