//! What an enforced run ([`RunRequest::enforced_sandbox`]) may write besides
//! its working directory: the git paths a commit needs, and no more.
//!
//! A linked worktree keeps its index and HEAD in `<common>/worktrees/<name>`
//! and its objects, refs and reflogs in the main checkout's `.git`, outside
//! the working directory. Hooks and `config` stay closed: a run that could
//! write them could make the person's next `git commit` run its code.
//!
//! Read from the files git itself writes (`.git` as a file holding `gitdir:`,
//! then `commondir`), so a harness can call this while building a launch
//! command without starting a process.
//!
//! Also what such a run may not read ([`deny_read_paths`]) and the
//! environment that keeps it from pushing ([`withhold_credentials`]).
//!
//! [`RunRequest::enforced_sandbox`]: halterio_proto::RunRequest::enforced_sandbox

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The git paths a commit from `cwd` writes outside the files themselves.
/// Empty when `cwd` is not inside a git checkout.
///
/// Only the checked-out branch's folder of `refs/heads` (and of its
/// reflogs) opens, never `refs` as a whole: a run in a linked worktree on
/// `halterio/<name>` may move `halterio/*` branches but not the person's
/// `main` in the shared checkout. A branch at the top of `refs/heads` (no
/// `/` in its name) opens nothing, since its folder holds every other
/// top-level branch: such a run edits files but can't commit. Halterio's
/// own worktrees are always on `halterio/<name>`.
pub fn git_write_paths(cwd: &Path) -> Vec<PathBuf> {
    let Some(git_dir) = git_dir(cwd) else {
        return Vec::new();
    };
    let common = common_dir(&git_dir);
    let mut paths = Vec::new();
    // A linked worktree's own folder: index, HEAD, COMMIT_EDITMSG.
    if git_dir != common {
        paths.push(git_dir.clone());
    }
    paths.push(common.join("objects"));
    if let Some(folder) = branch_folder(&git_dir) {
        for path in [
            common.join("refs").join("heads").join(&folder),
            common.join("logs").join("refs").join("heads").join(&folder),
        ] {
            // After `git pack-refs` the folder can be gone, and the Linux
            // sandbox can't open a path that doesn't exist: made here,
            // before launch, so a commit still lands (review F2-13).
            let _ = std::fs::create_dir_all(&path);
            paths.push(path);
        }
    }
    paths
}

/// The folder under `refs/heads` holding the branch checked out in
/// `git_dir` (`halterio` for `halterio/brave-fox`), when the branch sits in
/// one. `None` for a detached HEAD or a top-level branch.
fn branch_folder(git_dir: &Path) -> Option<PathBuf> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref:")?.trim();
    let branch = branch.strip_prefix("refs/heads/")?;
    let parent = Path::new(branch).parent()?;
    // `..` or an absolute name never names a folder inside `refs/heads`.
    let normal = parent
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    (normal && !parent.as_os_str().is_empty()).then(|| parent.to_path_buf())
}

/// Where the person keeps credentials, relative to the home folder: an
/// enforced run may not read them, and a remote caller may not read them
/// either (the engine's remote fence adds this list to its own, review
/// F2-9). Only stores the agent's own CLI doesn't read through its
/// sandboxed tools; the CLI process itself (outside the sandbox) still reads
/// its own login.
pub const HOME_CREDENTIALS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker/config.json",
    ".netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh",
    ".config/hub",
    ".config/gcloud",
    ".config/op",
    // Not `.npmrc` or `.yarnrc.yml`, though they may hold a registry token:
    // package managers read their settings there, and a denied read fails
    // every install.
    ".pypirc",
    ".gem/credentials",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".terraform.d",
    ".m2/settings.xml",
    ".m2/settings-security.xml",
    ".gradle/gradle.properties",
    ".pgpass",
    // Forge and cloud CLIs' logins (F2-9).
    ".config/glab-cli",
    ".config/rclone",
    ".config/.wrangler",
    ".wrangler",
    ".railway",
    ".fly",
    ".vercel",
    "Library/Application Support/com.vercel.cli",
    // Browser profiles: cookies, saved passwords, sessions (F2-9).
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/Firefox",
    "Library/Application Support/Arc",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Vivaldi",
    "Library/Application Support/com.operasoftware.Opera",
    "Library/Safari",
    "Library/Containers/com.apple.Safari",
    "Library/Cookies",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".vault-token",
    ".password-store",
    ".local/share/keyrings",
    "Library/Keychains",
    // Claude Code keeps its login here on Linux (the Keychain on macOS),
    // and an API key in `.claude.json`.
    ".claude/.credentials.json",
    ".claude.json",
    ".codex/auth.json",
    // A Boat machine that starts with the person's sign-ins
    // (docs/design/cloud-providers.md §3): its key to their Boat account.
    ".config/ascii",
    ".ascii-agent",
    ".ascii/host-token",
];

/// Where such a machine keeps the variables of its login shells: the
/// person's GitHub token, agent sign-ins and secrets.
const BOAT_SECRETS: &str = "/run/ascii-secrets";
/// In every Boat machine's image. There, `~/.bashrc` has the machine's key to
/// the person's account in plain text.
const BOAT_IMAGE: &str = "/opt/ascii";

/// What an enforced run may not read: the host's list
/// ([`halterio_proto::SANDBOX_DENY_READ_ENV`], the engine's data folder) and
/// the person's credential stores ([`HOME_CREDENTIALS`], plus the login of a
/// config home the host picked: `CLAUDE_CONFIG_DIR`, `CODEX_HOME`).
/// Absolute, deduplicated, in a stable order.
pub fn deny_read_paths(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    deny_read_paths_in(env, crate::executable::home_dir().as_deref())
}

fn deny_read_paths_in(env: &BTreeMap<String, String>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(list) = env.get(halterio_proto::SANDBOX_DENY_READ_ENV) {
        paths.extend(
            list.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
        );
    }
    if let Some(home) = home.filter(|h| h.is_absolute()) {
        paths.extend(HOME_CREDENTIALS.iter().map(|rel| home.join(rel)));
    }
    if let Some(dir) = env.get("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        paths.push(Path::new(dir).join(".credentials.json"));
    }
    if let Some(dir) = env.get("CODEX_HOME").filter(|d| !d.is_empty()) {
        paths.push(Path::new(dir).join("auth.json"));
    }
    paths.extend(windows_profiles_in_wsl());
    // Not only when it is there: the provider may write it after this run
    // starts, and the list holds for the run's life.
    if cfg!(target_os = "linux") {
        paths.push(BOAT_SECRETS.into());
        if let Some(home) = home.filter(|h| h.is_absolute() && Path::new(BOAT_IMAGE).exists()) {
            paths.push(home.join(".bashrc"));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    paths
        .into_iter()
        .map(|p| normalize(&p))
        .filter(|p| p.is_absolute() && seen.insert(p.clone()))
        .collect()
}

/// In a WSL distro, the Windows side's user folders (review F2-7): there sit
/// the Windows app's Halterio data (`AppData/Local/Halterio`, with its
/// session and identity key) and the person's Windows credentials
/// (`.ssh`, browser profiles). The distro's engine doesn't know which
/// Windows profile is the person's, so every drive's `Users` folder is
/// closed. Empty outside WSL.
fn windows_profiles_in_wsl() -> Vec<PathBuf> {
    if !cfg!(target_os = "linux") || !in_wsl() {
        return Vec::new();
    }
    let root = std::fs::read_to_string("/etc/wsl.conf")
        .ok()
        .and_then(|conf| automount_root(&conf))
        .unwrap_or_else(|| "/mnt/".into());
    let drives: Vec<String> = std::fs::read_dir(&root)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    windows_user_folders(Path::new(&root), &drives)
}

fn in_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}

/// `[automount] root = …` from `/etc/wsl.conf`, when set.
fn automount_root(conf: &str) -> Option<String> {
    let mut section = String::new();
    for line in conf.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).trim().to_ascii_lowercase();
            continue;
        }
        if section == "automount"
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("root")
        {
            let value = value.trim().trim_matches('"');
            if value.starts_with('/') {
                return Some(format!("{}/", value.trim_end_matches('/')));
            }
        }
    }
    None
}

/// `<root>/<drive>/Users` for each one-letter drive mounted under `root`.
fn windows_user_folders(root: &Path, entries: &[String]) -> Vec<PathBuf> {
    let mut drives: Vec<&String> = entries
        .iter()
        .filter(|name| name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()))
        .collect();
    drives.sort();
    drives
        .into_iter()
        .map(|drive| root.join(drive).join("Users"))
        .collect()
}

/// Environment variables that carry a push credential: an enforced run's
/// process never gets them.
const PUSH_CREDENTIAL_ENV: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GITLAB_TOKEN",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "SSH_AUTH_SOCK",
];

/// `SHLVL` for a held run: its shells are inside another. Debian's and
/// Ubuntu's bash reads `~/.bashrc` even for a plain `bash -c` when it is the
/// first shell and takes its stdin for a network connection, as it does for
/// every command in Codex's offline sandbox (seen on 0.180.0) and for one
/// started on a socket. That file exports the person's tokens (all the
/// secrets they keep at Boat, on such a machine).
const NESTED_SHELL: &str = "1";

/// Keep an enforced run from pushing ("Can edit … never pushes"): its
/// process (and so every command it starts) gets no push credential and a
/// git that can't push.
/// - `GH_TOKEN` and friends, askpass helpers and the SSH agent are removed,
///   whether the host or the engine's own environment set them.
/// - Its shells don't read them back from `~/.bashrc` ([`NESTED_SHELL`]).
/// - git prompts for nothing (`GIT_TERMINAL_PROMPT=0`).
/// - git config from the environment (`GIT_CONFIG_*`, below the command line
///   and above every file) empties `credential.helper` and rewrites every
///   push URL to a scheme no transport serves (`pushInsteadOf` with an
///   empty prefix matches all of them; fetches are untouched), and turns
///   off commit and tag signing (`commit.gpgsign`, `tag.gpgsign`): the
///   signing keys (`~/.gnupg`, `~/.ssh`) and agents are out of reach, so a
///   signed commit would fail, and a Can edit run's commits are for review
///   anyway (review F2-2).
///
/// A command can still override the last two with `git -c`; the missing
/// credentials are the fence, together with [`deny_read_paths`] (`~/.ssh`,
/// `gh`'s login, `~/.git-credentials`). Not covered: a credential helper
/// the agent names itself that reaches a login store outside the files
/// (the macOS Keychain through its daemon), and a token the agent finds in
/// a file inside the project.
pub fn withhold_credentials(
    cmd: &mut crate::process::Command,
    run_env: &std::collections::BTreeMap<String, String>,
) {
    for name in PUSH_CREDENTIAL_ENV {
        cmd.env_remove(name);
    }
    cmd.env("SHLVL", NESTED_SHELL);
    // After the entries the run (Halterio's commit credit) or the engine's
    // own environment already set, so none of them is overwritten.
    let base = run_env
        .get("GIT_CONFIG_COUNT")
        .cloned()
        .or_else(|| std::env::var("GIT_CONFIG_COUNT").ok())
        .and_then(|count| count.trim().parse::<usize>().ok())
        .unwrap_or(0);
    for (key, value) in withheld_git_env_after(base) {
        cmd.env(key, value);
    }
}

/// The variables [`withhold_credentials`] sets on a run that carries no git
/// config of its own.
pub fn withheld_git_env() -> Vec<(String, String)> {
    withheld_git_env_after(0)
}

/// The variables [`withhold_credentials`] sets, with its config entries
/// numbered from `base`.
fn withheld_git_env_after(base: usize) -> Vec<(String, String)> {
    const CONFIG: [(&str, &str); 4] = [
        ("credential.helper", ""),
        ("url.halterio-run-cannot-push://.pushInsteadOf", ""),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
    ];
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("GCM_INTERACTIVE".to_owned(), "never".to_owned()),
        ("GIT_CONFIG_COUNT".to_owned(), (base + CONFIG.len()).to_string()),
    ];
    for (n, (key, value)) in CONFIG.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", base + n), key.to_owned()));
        env.push((format!("GIT_CONFIG_VALUE_{}", base + n), value.to_owned()));
    }
    env
}

/// The git directory of the checkout holding `cwd`, walking up.
fn git_dir(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            return Some(absolute(dir, target));
        }
    }
    None
}

/// `<git_dir>/commondir` names the shared directory of a linked worktree.
fn common_dir(git_dir: &Path) -> PathBuf {
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) if !text.trim().is_empty() => absolute(git_dir, text.trim()),
        _ => git_dir.to_path_buf(),
    }
}

/// `path` resolved against `base`, with `.` and `..` folded away so two
/// spellings of one folder compare equal.
fn absolute(base: &Path, path: &str) -> PathBuf {
    let joined = base.join(path);
    std::fs::canonicalize(&joined).unwrap_or_else(|_| normalize(&joined))
}

/// Lexical normalization: drops `.` and folds `..` into its parent.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let main = std::fs::canonicalize(tmp.path()).unwrap().join("main");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q"]);
        std::fs::write(main.join("a.txt"), "a").unwrap();
        git(&main, &["add", "."]);
        git(
            &main,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "a",
            ],
        );
        (tmp, main)
    }

    #[test]
    fn a_plain_checkout_on_a_top_level_branch_opens_objects_only() {
        let (_tmp, main) = repo();
        let git = main.join(".git");
        assert_eq!(
            git_write_paths(&main.join("sub").join("..")),
            vec![git.join("objects")]
        );
        assert_eq!(git_write_paths(&main), git_write_paths(&main));
    }

    #[test]
    fn a_packed_branch_folder_is_made_before_launch() {
        // F2-13: `git pack-refs` leaves no `refs/heads/halterio` folder.
        let (tmp, main) = repo();
        let wt = std::fs::canonicalize(tmp.path()).unwrap().join("wt");
        git(&main, &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "halterio/x"]);
        git(&main, &["pack-refs", "--all"]);
        let common = main.join(".git");
        let _ = std::fs::remove_dir_all(common.join("refs").join("heads").join("halterio"));
        let _ = std::fs::remove_dir_all(common.join("logs").join("refs").join("heads").join("halterio"));
        let paths = git_write_paths(&wt);
        assert!(paths.contains(&common.join("refs").join("heads").join("halterio")));
        for path in &paths {
            assert!(path.is_dir(), "{} exists", path.display());
        }
    }

    #[test]
    fn a_linked_worktree_adds_its_own_folder_in_the_main_checkout() {
        let (tmp, main) = repo();
        let wt = std::fs::canonicalize(tmp.path()).unwrap().join("wt");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "-b",
                "feat/a-b",
            ],
        );
        let common = main.join(".git");
        let paths = git_write_paths(&wt);
        assert_eq!(
            paths,
            vec![
                common.join("worktrees").join("wt"),
                common.join("objects"),
                common.join("refs").join("heads").join("feat"),
                common.join("logs").join("refs").join("heads").join("feat"),
            ]
        );
        // The shared checkout's own branch stays closed (AG-7).
        assert!(
            paths
                .iter()
                .all(|p| !common.join("refs").join("heads").join("main").starts_with(p)
                    && !common.join("refs").join("heads").join("master").starts_with(p))
        );
    }

    #[test]
    fn a_branch_name_never_opens_a_folder_outside_refs_heads() {
        let tmp = tempfile::tempdir().unwrap();
        let git = tmp.path();
        for (head, want) in [
            ("ref: refs/heads/halterio/brave-fox\n", Some("halterio")),
            ("ref: refs/heads/a/b/c\n", Some("a/b")),
            ("ref: refs/heads/main\n", None),
            ("ref: refs/heads/../../x/y\n", None),
            ("ref: refs/tags/v1/x\n", None),
            ("0123456789abcdef0123456789abcdef01234567\n", None),
        ] {
            std::fs::write(git.join("HEAD"), head).unwrap();
            assert_eq!(branch_folder(git), want.map(PathBuf::from), "{head}");
        }
    }

    #[test]
    fn the_deny_list_has_the_hosts_paths_and_the_credential_stores() {
        let mut env = BTreeMap::new();
        env.insert(
            halterio_proto::SANDBOX_DENY_READ_ENV.to_owned(),
            "/home/me/.halterio/remote\n/home/me/.halterio/session.json\nrelative/ignored\n".to_owned(),
        );
        env.insert("CLAUDE_CONFIG_DIR".to_owned(), "/home/me/.halterio/agent-accounts/a".to_owned());
        env.insert("CODEX_HOME".to_owned(), "/home/me/.codex-work".to_owned());
        let paths = deny_read_paths_in(&env, Some(Path::new("/home/me")));
        for want in [
            "/home/me/.halterio/remote",
            "/home/me/.halterio/session.json",
            "/home/me/.ssh",
            "/home/me/.config/gh",
            "/home/me/.aws",
            "/home/me/.git-credentials",
            "/home/me/.codex/auth.json",
            "/home/me/.halterio/agent-accounts/a/.credentials.json",
            "/home/me/.codex-work/auth.json",
            // F2-9's additions.
            "/home/me/.pgpass",
            "/home/me/.config/glab-cli",
            "/home/me/.m2/settings.xml",
            "/home/me/.terraform.d",
            "/home/me/.mozilla",
            "/home/me/.config/rclone",
        ] {
            assert!(paths.contains(&PathBuf::from(want)), "{want} in {paths:?}");
        }
        assert!(paths.contains(&PathBuf::from("/home/me/.config/ascii")));
        assert_eq!(
            paths.contains(&PathBuf::from(BOAT_SECRETS)),
            cfg!(target_os = "linux")
        );
        assert!(paths.iter().all(|p| p.is_absolute()));
        assert!(!paths.iter().any(|p| p.ends_with("ignored")));
        // The agent's own config, which its CLI needs, stays readable.
        assert!(!paths.contains(&PathBuf::from("/home/me/.claude")));
        assert!(!paths.contains(&PathBuf::from("/home/me/.codex")));
        let unique: std::collections::BTreeSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), paths.len());
    }

    /// A held run's shell on a socket doesn't read `~/.bashrc`, which exports
    /// the person's tokens ([`NESTED_SHELL`]).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_held_runs_shell_does_not_read_the_persons_bashrc() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".bashrc"), "export MY_TOKEN=secret\n").unwrap();
        let (stdin, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut cmd = crate::process::Command::new("/bin/bash");
        cmd.args(["-c", "echo \"[$MY_TOKEN]\""])
            .env("HOME", home.path())
            .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(stdin)));
        withhold_credentials(&mut cmd, &BTreeMap::new());
        let output = cmd.output().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "[]\n");
    }

    /// The environment [`withhold_credentials`] sets makes every push fail
    /// before it reaches a transport, while a fetch still works.
    #[test]
    fn the_withheld_git_environment_blocks_pushes() {
        let (tmp, main) = repo();
        let remote = std::fs::canonicalize(tmp.path()).unwrap().join("remote.git");
        git(tmp.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]);
        let push = |withheld: bool| {
            let mut cmd = std::process::Command::new("git");
            cmd.args(["push", "-q", remote.to_str().unwrap(), "HEAD:refs/heads/x"])
                .current_dir(&main)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1");
            if withheld {
                for (k, v) in withheld_git_env() {
                    cmd.env(k, v);
                }
            }
            cmd.output().unwrap()
        };
        let blocked = push(true);
        assert!(!blocked.status.success());
        assert!(
            String::from_utf8_lossy(&blocked.stderr).contains("halterio-run-cannot-push"),
            "{}",
            String::from_utf8_lossy(&blocked.stderr)
        );
        let fetch = std::process::Command::new("git")
            .args(["ls-remote", remote.to_str().unwrap()])
            .current_dir(&main)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(withheld_git_env())
            .output()
            .unwrap();
        assert!(fetch.status.success());
        assert!(push(false).status.success(), "the control push lands");
    }

    /// F2-2: a checkout that signs every commit still commits in a held
    /// run, whose signing keys are out of reach: signing is off.
    #[test]
    fn the_withheld_git_environment_commits_unsigned() {
        let (_tmp, main) = repo();
        git(&main, &["config", "commit.gpgsign", "true"]);
        git(&main, &["config", "tag.gpgsign", "true"]);
        git(&main, &["config", "gpg.program", "/nonexistent/halterio-gpg"]);
        let run = |args: &[&str], withheld: bool| {
            let mut cmd = std::process::Command::new("git");
            cmd.args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .current_dir(&main)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1");
            if withheld {
                cmd.envs(withheld_git_env());
            }
            cmd.output().unwrap()
        };
        let commit = ["commit", "-q", "--allow-empty", "-m", "b"];
        assert!(!run(&commit, false).status.success(), "the signing program is missing");
        let unsigned = run(&commit, true);
        assert!(unsigned.status.success(), "{}", String::from_utf8_lossy(&unsigned.stderr));
        let tag = run(&["tag", "-a", "v1", "-m", "v1"], true);
        assert!(tag.status.success(), "{}", String::from_utf8_lossy(&tag.stderr));
    }

    #[test]
    fn the_withheld_entries_follow_the_runs_own() {
        let env = withheld_git_env_after(1);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("GIT_CONFIG_COUNT"), Some("5"));
        assert_eq!(get("GIT_CONFIG_KEY_0"), None, "the run's own entry stays");
        assert_eq!(get("GIT_CONFIG_KEY_1"), Some("credential.helper"));
        assert_eq!(get("GIT_CONFIG_KEY_3"), Some("commit.gpgsign"));
        assert_eq!(get("GIT_CONFIG_VALUE_4"), Some("false"));
    }

    #[test]
    fn outside_a_checkout_there_is_nothing_to_open() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(git_write_paths(tmp.path()).is_empty());
    }

    /// F2-7: in WSL the Windows drives' user folders are closed, wherever
    /// `wsl.conf` mounts them.
    #[test]
    fn wsl_closes_the_windows_user_folders() {
        let entries: Vec<String> = ["c", "d", "wsl", "wslg", "data"].map(String::from).to_vec();
        assert_eq!(
            windows_user_folders(Path::new("/mnt/"), &entries),
            vec![PathBuf::from("/mnt/c/Users"), PathBuf::from("/mnt/d/Users")]
        );
        assert_eq!(automount_root("[automount]\nroot = /windir/\n").as_deref(), Some("/windir/"));
        assert_eq!(automount_root("[boot]\nroot=/x\n"), None);
        assert_eq!(automount_root("[automount]\nenabled=true\n"), None);
    }
}