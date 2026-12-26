//! How a program's command runs (DAN-113, docs/design/agent-terminals.md):
//! as the terminal's own process, through the shell a terminal tab gets, so
//! the program ends when its command ends and the exit code is real. Plain
//! string work, so the command lines are tested on every platform.
//!
//! - Unix: the person's shell running one command, `<shell> -c <command>`,
//!   with the PATH and login-shell variables the agent's own shell tool has
//!   (`halterio_harness::agent_environment`: the login-shell snapshot, so
//!   nvm, fnm and pyenv resolve). Not an interactive shell: rc files may stop
//!   at a prompt nobody answers (oh-my-zsh's update question) or start a
//!   multiplexer. Without a snapshot, a login shell (`-l -c`) for the shells
//!   that take it; `sh`, `dash` and shells we don't know always get `-c`.
//! - Windows, Command Prompt: `cmd.exe /d /s /c "<command>"` (cmd reads the
//!   rest of its line itself, so it is joined unquoted).
//! - Windows, PowerShell: with the profile, `-NoLogo -Command <script>`, the
//!   script running the command and then exiting with `$LASTEXITCODE` when
//!   the command set one (1 when it failed without one).
//! - Windows, WSL: `wsl.exe --cd <folder> --exec bash -lic <command>`.

use crate::terminal_shell::{ShellArg, ShellLaunch, TerminalShell, WindowsShells};

/// The longest command a program takes.
pub(crate) const MAX_COMMAND_BYTES: usize = 16 * 1024;
/// The longest command line the echo shows.
const ECHO_CHARS: usize = 200;

/// The shells that take `-l` (a login shell reads the profile that sets PATH).
const LOGIN_SHELLS: [&str; 4] = ["zsh", "bash", "fish", "ksh"];

/// A Unix program's launch: `shell` is a path or name. `resolved`: the
/// program gets the agent's resolved environment, so the shell needn't be a
/// login shell to find the person's tools.
pub(crate) fn unix_launch(shell: &str, command: &str, resolved: bool) -> ShellLaunch {
    let name = base_name(shell);
    let mut args: Vec<ShellArg> = if !resolved && LOGIN_SHELLS.contains(&name.as_str()) {
        ["-l", "-c"]
            .into_iter()
            .map(|arg| ShellArg::Text(arg.into()))
            .collect()
    } else {
        vec![ShellArg::Text("-c".into())]
    };
    args.push(ShellArg::Text(command.into()));
    ShellLaunch {
        program: shell.to_owned(),
        args,
    }
}

/// The Settings choice a `shell` argument names: the ids Settings uses
/// (`commandPrompt`, `powerShell`, `wsl`) and the usual names for them.
pub(crate) fn windows_shell_named(id: &str) -> Option<TerminalShell> {
    let id = id.trim().to_ascii_lowercase();
    match id.as_str() {
        "commandprompt" | "command prompt" | "cmd" | "cmd.exe" => {
            Some(TerminalShell::CommandPrompt)
        }
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" => Some(TerminalShell::PowerShell),
        "wsl" | "wsl.exe" => Some(TerminalShell::Wsl),
        _ => None,
    }
}

/// The id Settings uses for a choice (`TerminalShell`'s wire name).
pub(crate) fn windows_shell_id(shell: TerminalShell) -> &'static str {
    match shell {
        TerminalShell::CommandPrompt => "commandPrompt",
        TerminalShell::PowerShell => "powerShell",
        TerminalShell::Wsl => "wsl",
    }
}

/// A Windows program's launch in `choice` (available on the device; the
/// caller checks). `Err` says why the command can't run there.
pub(crate) fn windows_launch(
    shells: &WindowsShells,
    choice: TerminalShell,
    command: &str,
) -> Result<ShellLaunch, String> {
    let mut launch = shells.launch(choice);
    match base_name(&launch.program).as_str() {
        "cmd.exe" | "cmd" => {
            if command.contains(['\r', '\n']) {
                return Err(
                    "Command Prompt runs one line: join the steps with && on one \
                            line, or pass shell: \"powerShell\""
                        .into(),
                );
            }
            launch.args.extend(
                ["/d", "/s", "/c"]
                    .into_iter()
                    .map(|arg| ShellArg::Text(arg.into())),
            );
            launch.args.push(ShellArg::Raw(format!("\"{command}\"")));
        }
        "wsl.exe" | "wsl" => {
            launch.args.extend(
                ["--exec", "bash", "-lic", command]
                    .into_iter()
                    .map(|arg| ShellArg::Text(arg.into())),
            );
        }
        _ => {
            if !launch
                .args
                .iter()
                .any(|arg| matches!(arg, ShellArg::Text(t) if t == "-NoLogo"))
            {
                launch.args.push(ShellArg::Text("-NoLogo".into()));
            }
            launch.args.push(ShellArg::Text("-Command".into()));
            launch.args.push(ShellArg::Text(powershell_script(command)));
        }
    }
    Ok(launch)
}

/// The command, then an exit with its code: a native program's
/// `$LASTEXITCODE`, else 1 when the last statement failed.
fn powershell_script(command: &str) -> String {
    format!(
        "$global:LASTEXITCODE = $null\n{command}\n$halterioOk = $?\n\
         if ($null -ne $global:LASTEXITCODE) {{ exit $global:LASTEXITCODE }}\n\
         if (-not $halterioOk) {{ exit 1 }}"
    )
}

/// The file name of a path in either convention, lower-cased on Windows
/// paths only by the caller's matching.
fn base_name(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if path.contains('\\') || name.to_ascii_lowercase().ends_with(".exe") {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

/// The program's first line in its tab and its log: `$ <command>`, one
/// line, control characters dropped, long ones cut.
pub(crate) fn echo_line(command: &str) -> String {
    let mut lines = command.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    let more = lines.next().is_some();
    let clean: String = first
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut shown: String = clean.chars().take(ECHO_CHARS).collect();
    if more || clean.chars().count() > ECHO_CHARS {
        shown.push_str(" …");
    }
    format!("$ {shown}")
}

/// The echo as terminal output: dim, then a new line.
pub(crate) fn echo_bytes(command: &str) -> Vec<u8> {
    format!("\x1b[2m{}\x1b[0m\r\n", echo_line(command)).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_args(launch: &ShellLaunch) -> Vec<String> {
        launch
            .args
            .iter()
            .map(|arg| match arg {
                ShellArg::Text(t) | ShellArg::Raw(t) => t.clone(),
                ShellArg::WorkingDirectory => "<cwd>".into(),
            })
            .collect()
    }

    #[test]
    fn unix_shells_run_one_command_and_never_interactively() {
        for shell in [
            "/bin/zsh",
            "/opt/homebrew/bin/bash",
            "/usr/local/bin/fish",
            "zsh",
        ] {
            // With the agent's resolved environment: just the command.
            let launch = unix_launch(shell, "pnpm dev", true);
            assert_eq!(launch.program, shell);
            assert_eq!(text_args(&launch), ["-c", "pnpm dev"], "{shell}");
            // Without it: a login shell for its profile's PATH, and never
            // `-i`, whose rc files may wait at a prompt.
            let launch = unix_launch(shell, "pnpm dev", false);
            assert_eq!(text_args(&launch), ["-l", "-c", "pnpm dev"], "{shell}");
        }
        for shell in ["/bin/sh", "/bin/dash", "/usr/bin/nu"] {
            for resolved in [true, false] {
                assert_eq!(
                    text_args(&unix_launch(shell, "x", resolved)),
                    ["-c", "x"],
                    "{shell}"
                );
            }
        }
    }

    const ROOT: &str = r"C:\Windows";
    const CMD: &str = r"C:\Windows\system32\cmd.exe";
    const WINDOWS_POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    const WSL: &str = r"C:\Windows\System32\wsl.exe";
    const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";

    fn shells(files: &[&str]) -> WindowsShells {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        WindowsShells::from_environment(
            Some(CMD.into()),
            Some(ROOT.into()),
            Some(r"C:\Program Files\PowerShell\7"),
            &move |candidate| files.iter().any(|f| f == candidate),
        )
    }

    #[test]
    fn command_prompt_reads_the_rest_of_its_line_itself() {
        let launch = windows_launch(
            &shells(&[]),
            TerminalShell::CommandPrompt,
            r#"npm run dev -- --host "0.0.0.0" & echo done"#,
        )
        .unwrap();
        assert_eq!(
            launch.command_line(&launch.program, r"C:\work"),
            format!(r#""{CMD}" /d /s /c "npm run dev -- --host "0.0.0.0" & echo done""#)
        );
        let error = windows_launch(&shells(&[]), TerminalShell::CommandPrompt, "a\nb").unwrap_err();
        assert!(error.contains("one line"), "{error}");
    }

    #[test]
    fn powershell_runs_the_command_with_its_profile_and_exits_with_its_code() {
        let launch = windows_launch(
            &shells(&[PWSH, WINDOWS_POWERSHELL]),
            TerminalShell::PowerShell,
            r#"docker compose up --build; Write-Host "it's \done""#,
        )
        .unwrap();
        assert_eq!(launch.program, PWSH);
        let args = text_args(&launch);
        assert_eq!(args[..2], ["-NoLogo", "-Command"]);
        assert!(!args.iter().any(|a| a == "-NoProfile"));
        let script = &args[2];
        assert!(script.contains("\ndocker compose up --build; Write-Host \"it's \\done\"\n"));
        assert!(script.contains("exit $global:LASTEXITCODE"));
        assert!(script.contains("if (-not $halterioOk) { exit 1 }"));
        // The command line splits back into exactly these arguments.
        let line = launch.command_line(&launch.program, r"C:\work");
        assert!(
            line.starts_with(&format!("\"{PWSH}\" -NoLogo -Command \"")),
            "{line}"
        );
        assert!(line.contains(r#"Write-Host \"it's \done\""#), "{line}");
        // Windows PowerShell when there's no PowerShell 7.
        let older = windows_launch(
            &shells(&[WINDOWS_POWERSHELL]),
            TerminalShell::PowerShell,
            "x",
        )
        .unwrap();
        assert_eq!(older.program, WINDOWS_POWERSHELL);
        assert_eq!(text_args(&older)[..2], ["-NoLogo", "-Command"]);
    }

    #[test]
    fn wsl_runs_bash_as_a_login_shell_in_the_folder() {
        let launch =
            windows_launch(&shells(&[WSL]), TerminalShell::Wsl, "pnpm dev --port 4200").unwrap();
        assert_eq!(
            launch.command_line(&launch.program, r"C:\work\my repo"),
            format!(r#""{WSL}" --cd "C:\work\my repo" --exec bash -lic "pnpm dev --port 4200""#)
        );
    }

    #[test]
    fn shells_are_named_as_settings_names_them() {
        assert_eq!(
            windows_shell_named("commandPrompt"),
            Some(TerminalShell::CommandPrompt)
        );
        assert_eq!(
            windows_shell_named(" CMD "),
            Some(TerminalShell::CommandPrompt)
        );
        assert_eq!(
            windows_shell_named("powerShell"),
            Some(TerminalShell::PowerShell)
        );
        assert_eq!(windows_shell_named("pwsh"), Some(TerminalShell::PowerShell));
        assert_eq!(windows_shell_named("wsl"), Some(TerminalShell::Wsl));
        assert_eq!(windows_shell_named("fish"), None);
        for shell in TerminalShell::ALL {
            assert_eq!(windows_shell_named(windows_shell_id(shell)), Some(shell));
            assert_eq!(
                serde_json::to_value(shell).unwrap(),
                windows_shell_id(shell),
                "the id is the Settings wire name"
            );
        }
    }

    #[test]
    fn the_echo_is_one_short_line() {
        assert_eq!(echo_line("pnpm dev"), "$ pnpm dev");
        assert_eq!(echo_line("\n  cd web\n  pnpm dev\n"), "$ cd web …");
        assert_eq!(echo_line("a\x1b[31mb"), "$ a [31mb");
        let long = "x".repeat(300);
        assert_eq!(echo_line(&long), format!("$ {} …", "x".repeat(200)));
        assert_eq!(echo_bytes("ls"), b"\x1b[2m$ ls\x1b[0m\r\n");
    }
}
