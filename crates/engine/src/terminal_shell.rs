//! Which shell a new integrated terminal runs on a Windows device: Command
//! Prompt (the default), PowerShell, or the default WSL distro. Settings →
//! General → Terminal edits it per device, so the choice is stored with the
//! engine that spawns the shell (a remote controller or a phone opens
//! terminals there too). Open tabs keep their shell; new ones use the choice.
//!
//! Choosing a program and its arguments is plain string work on purpose, so
//! the tests run on every platform; only [`WindowsShells::detect`] reads the
//! device, and `terminals/windows.rs` only joins [`ShellLaunch::command_line`]
//! into `CreateProcessW`.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::EngineError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalShell {
    /// `%COMSPEC%` (cmd.exe): what terminals ran before the setting existed.
    #[default]
    CommandPrompt,
    /// PowerShell 7 (`pwsh.exe`) when it's on PATH, else Windows PowerShell.
    PowerShell,
    /// The default WSL distro, started in the terminal's folder.
    Wsl,
}

impl TerminalShell {
    pub const ALL: [Self; 3] = [Self::CommandPrompt, Self::PowerShell, Self::Wsl];

    pub fn label(self) -> &'static str {
        match self {
            Self::CommandPrompt => "Command Prompt",
            Self::PowerShell => "PowerShell",
            Self::Wsl => "WSL",
        }
    }
}

/// A shell the device can run, with the program it resolves to there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalShellOption {
    pub shell: TerminalShell,
    /// What runs, e.g. `C:\Windows\System32\cmd.exe` or `pwsh.exe (PowerShell 7)`.
    pub program: String,
}

/// `GetTerminalShell` / `SetTerminalShell` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalShellStatus {
    /// The saved choice. New terminals fall back to Command Prompt when it's
    /// no longer available (WSL uninstalled).
    pub shell: TerminalShell,
    /// Only Windows devices choose; elsewhere terminals run `$SHELL`.
    pub supported: bool,
    /// The choices this device offers, in menu order.
    pub options: Vec<TerminalShellOption>,
}

/// `SetTerminalShell` params.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetTerminalShellParams {
    pub shell: TerminalShell,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Stored {
    shell: TerminalShell,
}

/// The device's saved choice (`terminal-shell.json` in the data folder).
pub struct TerminalShellPreferences {
    path: PathBuf,
    shell: Mutex<TerminalShell>,
}

impl TerminalShellPreferences {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("terminal-shell.json");
        // A missing, corrupt or newer file reads as the default.
        let shell = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .unwrap_or_default()
            .shell;
        Self {
            path,
            shell: Mutex::new(shell),
        }
    }

    pub fn shell(&self) -> TerminalShell {
        *self.shell.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn status(&self) -> TerminalShellStatus {
        self.status_with(cfg!(windows).then(WindowsShells::detect).as_ref())
    }

    pub fn set(&self, shell: TerminalShell) -> Result<TerminalShellStatus, EngineError> {
        self.set_with(shell, cfg!(windows).then(WindowsShells::detect).as_ref())
    }

    fn status_with(&self, windows: Option<&WindowsShells>) -> TerminalShellStatus {
        TerminalShellStatus {
            shell: self.shell(),
            supported: windows.is_some(),
            options: windows.map(WindowsShells::options).unwrap_or_default(),
        }
    }

    fn set_with(
        &self,
        shell: TerminalShell,
        windows: Option<&WindowsShells>,
    ) -> Result<TerminalShellStatus, EngineError> {
        let Some(windows) = windows else {
            return Err(EngineError::Other(
                "Only Windows devices choose a terminal shell; others use $SHELL.".into(),
            ));
        };
        if !windows.available(shell) {
            return Err(EngineError::Other(format!(
                "{} isn't installed on this device.",
                shell.label()
            )));
        }
        let mut current = self.shell.lock().unwrap_or_else(PoisonError::into_inner);
        let parent = self
            .path
            .parent()
            .ok_or_else(|| EngineError::Other("settings have no folder".into()))?;
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, &Stored { shell })
            .map_err(|error| EngineError::Other(error.to_string()))?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)
            .map_err(|error| EngineError::Io(error.error))?;
        *current = shell;
        drop(current);
        Ok(self.status_with(Some(windows)))
    }
}

/// One argument of a [`ShellLaunch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellArg {
    Text(String),
    /// The terminal's folder, as given to `CreateProcessW` (after the
    /// verbatim prefix is removed).
    WorkingDirectory,
    /// Joined as written, unquoted: the rest of a `cmd.exe /s /c` line,
    /// which cmd reads itself (`terminals/program_launch.rs`).
    #[cfg_attr(not(windows), allow(dead_code))]
    Raw(String),
}

/// A program and the arguments a new terminal starts it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellLaunch {
    pub program: String,
    pub args: Vec<ShellArg>,
}

impl ShellLaunch {
    /// Just the program: `$SHELL`, or an explicit shell from a caller.
    pub fn program(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// The `CreateProcessW` command line: the resolved executable in quotes
    /// (file names can't contain `"`), then each argument quoted so
    /// `CommandLineToArgvW` (and the C runtime) read it back unchanged.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn command_line(&self, executable: &str, cwd: &str) -> String {
        let mut line = format!("\"{executable}\"");
        for arg in &self.args {
            line.push(' ');
            match arg {
                ShellArg::Text(text) => quote_windows_arg(text, &mut line),
                ShellArg::WorkingDirectory => quote_windows_arg(cwd, &mut line),
                ShellArg::Raw(text) => line.push_str(text),
            }
        }
        line
    }
}

/// Append `arg` as `CommandLineToArgvW` reads it: bare when it has no space,
/// tab, newline or quote; otherwise in quotes, with quotes escaped and the
/// backslashes before a quote (or the closing quote) doubled.
fn quote_windows_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// The shells a Windows device has. Paths are Windows strings built by hand,
/// so the choice can be tested on any platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsShells {
    comspec: Option<String>,
    /// `pwsh.exe` found on PATH (PowerShell 7), the Microsoft Store's last.
    pwsh: Option<String>,
    /// `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`.
    windows_powershell: Option<String>,
    /// `%SystemRoot%\System32\wsl.exe`, when it exists.
    wsl: Option<String>,
}

impl WindowsShells {
    /// Read this device. PATH is portable-pty's registry-refreshed one, the
    /// same `terminals/windows.rs` resolves the program against.
    pub fn detect() -> Self {
        let builder = portable_pty::CommandBuilder::new("cmd.exe");
        Self::from_environment(
            builder
                .get_env("COMSPEC")
                .and_then(OsStr::to_str)
                .map(str::to_owned),
            builder
                .get_env("SystemRoot")
                .and_then(OsStr::to_str)
                .map(str::to_owned),
            builder.get_env("PATH").and_then(OsStr::to_str),
            &|path| {
                let path = Path::new(path);
                // App execution aliases (the Store's pwsh.exe) are reparse
                // points that `is_file` can't follow, yet they launch.
                path.is_file() || std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_dir())
            },
        )
    }

    pub(crate) fn from_environment(
        comspec: Option<String>,
        system_root: Option<String>,
        path: Option<&str>,
        exists: &dyn Fn(&str) -> bool,
    ) -> Self {
        let system32 = system_root
            .as_deref()
            .map(str::trim)
            .filter(|root| !root.is_empty())
            .map(|root| windows_join(root, "System32"));
        let in_system32 = |relative: &str| {
            system32
                .as_deref()
                .map(|dir| windows_join(dir, relative))
                .filter(|path| exists(path))
        };
        Self {
            comspec: comspec.filter(|value| !value.trim().is_empty()),
            pwsh: path.and_then(|path| {
                let found: Vec<_> = find_on_path(path, "pwsh.exe", exists).collect();
                // Windows refuses to start a Store program in a job while
                // another copy of it runs, so any other install comes first.
                let regular = found.iter().find(|program| !is_store_program(program));
                regular.or(found.first()).cloned()
            }),
            windows_powershell: in_system32(r"WindowsPowerShell\v1.0\powershell.exe"),
            wsl: in_system32("wsl.exe"),
        }
    }

    pub fn available(&self, shell: TerminalShell) -> bool {
        shell != TerminalShell::Wsl || self.wsl.is_some()
    }

    pub fn options(&self) -> Vec<TerminalShellOption> {
        TerminalShell::ALL
            .into_iter()
            .filter(|&shell| self.available(shell))
            .map(|shell| TerminalShellOption {
                shell,
                program: match shell {
                    TerminalShell::PowerShell if self.pwsh.is_some() => {
                        format!("{} (PowerShell 7)", self.launch(shell).program)
                    }
                    _ => self.launch(shell).program,
                },
            })
            .collect()
    }

    /// What to start when `launch` can't, best first. Windows PowerShell
    /// stands in for PowerShell 7 with the same arguments: it's the same
    /// choice in Settings. Another kind of shell reads commands differently,
    /// so it's only offered (`any_shell`) to a terminal that runs none.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn fallbacks(&self, launch: &ShellLaunch, any_shell: bool) -> Vec<ShellLaunch> {
        let mut found = Vec::new();
        if windows_file_name(&launch.program) == "pwsh.exe"
            && let Some(program) = &self.windows_powershell
        {
            found.push(ShellLaunch {
                program: program.clone(),
                args: launch.args.clone(),
            });
        }
        if any_shell {
            let command_prompt = self.comspec.as_ref().map(ShellLaunch::program);
            let powershell = self.windows_powershell.as_ref().map(|program| ShellLaunch {
                program: program.clone(),
                args: vec![ShellArg::Text("-NoLogo".into())],
            });
            found.extend(command_prompt.into_iter().chain(powershell));
        }
        let mut seen = vec![launch.program.to_ascii_lowercase()];
        found.retain(|other| {
            let program = other.program.to_ascii_lowercase();
            let new = !seen.contains(&program);
            seen.push(program);
            new
        });
        found
    }

    pub fn launch(&self, shell: TerminalShell) -> ShellLaunch {
        match shell {
            TerminalShell::CommandPrompt => ShellLaunch::program(
                self.comspec
                    .clone()
                    .unwrap_or_else(|| "powershell.exe".into()),
            ),
            TerminalShell::PowerShell => ShellLaunch {
                program: self
                    .pwsh
                    .clone()
                    .or_else(|| self.windows_powershell.clone())
                    .unwrap_or_else(|| "powershell.exe".into()),
                args: vec![ShellArg::Text("-NoLogo".into())],
            },
            TerminalShell::Wsl => match &self.wsl {
                // wsl.exe turns `C:\…` and `\\wsl.localhost\<distro>\…`
                // folders into the distro's own paths.
                Some(wsl) => ShellLaunch {
                    program: wsl.clone(),
                    args: vec![ShellArg::Text("--cd".into()), ShellArg::WorkingDirectory],
                },
                None => {
                    tracing::warn!("WSL is no longer installed; opening Command Prompt");
                    self.launch(TerminalShell::CommandPrompt)
                }
            },
        }
    }
}

/// The lower-case file name of a Windows path.
pub(crate) fn windows_file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

/// A program of a Microsoft Store package: its alias in
/// `%LOCALAPPDATA%\Microsoft\WindowsApps`, or the package's own folder in
/// `C:\Program Files\WindowsApps`.
pub(crate) fn is_store_program(path: &str) -> bool {
    path.split(['\\', '/'])
        .any(|part| part.eq_ignore_ascii_case("WindowsApps"))
}

fn windows_join(dir: &str, name: &str) -> String {
    format!("{}\\{name}", dir.trim_end_matches(['\\', '/']))
}

/// The absolute PATH entries holding `name`, in order. Relative entries are
/// skipped so a terminal's folder can't plant a shell.
fn find_on_path<'a>(
    path: &'a str,
    name: &'a str,
    exists: &'a dyn Fn(&str) -> bool,
) -> impl Iterator<Item = String> + 'a {
    path.split(';')
        .map(|dir| dir.trim().trim_matches('"'))
        .filter(|dir| is_absolute_windows_path(dir))
        .map(move |dir| windows_join(dir, name))
        .filter(move |candidate| exists(candidate))
}

fn is_absolute_windows_path(dir: &str) -> bool {
    let bytes = dir.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || dir.starts_with(r"\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = r"C:\Windows";
    const CMD: &str = r"C:\Windows\system32\cmd.exe";
    const WINDOWS_POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    const WSL: &str = r"C:\Windows\System32\wsl.exe";
    const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";

    fn shells(path: &str, files: &[&str]) -> WindowsShells {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        WindowsShells::from_environment(
            Some(CMD.into()),
            Some(ROOT.into()),
            Some(path),
            &move |candidate| files.iter().any(|f| f == candidate),
        )
    }

    fn line(launch: &ShellLaunch, cwd: &str) -> String {
        launch.command_line(&launch.program, cwd)
    }

    #[test]
    fn command_prompt_is_the_default_and_keeps_comspec() {
        assert_eq!(TerminalShell::default(), TerminalShell::CommandPrompt);
        let all = shells("", &[]);
        assert_eq!(
            all.launch(TerminalShell::CommandPrompt),
            ShellLaunch::program(CMD)
        );
        // No COMSPEC: the fallback terminals always had.
        let bare = WindowsShells::from_environment(None, None, None, &|_| false);
        assert_eq!(
            bare.launch(TerminalShell::CommandPrompt),
            ShellLaunch::program("powershell.exe")
        );
        assert_eq!(
            line(&all.launch(TerminalShell::CommandPrompt), r"C:\work"),
            format!("\"{CMD}\"")
        );
    }

    #[test]
    fn powershell_prefers_pwsh_on_path_then_windows_powershell() {
        let path = r#"relative\bin;C:\Tools;"C:\Program Files\PowerShell\7\";C:\Windows"#;
        let with_pwsh = shells(path, &[PWSH, WINDOWS_POWERSHELL]);
        let launch = with_pwsh.launch(TerminalShell::PowerShell);
        assert_eq!(launch.program, PWSH);
        assert_eq!(
            line(&launch, r"C:\work"),
            format!("\"{PWSH}\" -NoLogo"),
            "-NoLogo is passed bare"
        );
        // A relative PATH entry never supplies the shell.
        let planted = shells(
            r"relative\bin",
            &[r"relative\bin\pwsh.exe", WINDOWS_POWERSHELL],
        );
        assert_eq!(
            planted.launch(TerminalShell::PowerShell).program,
            WINDOWS_POWERSHELL
        );
        let without = shells(path, &[WINDOWS_POWERSHELL]);
        assert_eq!(
            without.launch(TerminalShell::PowerShell).program,
            WINDOWS_POWERSHELL
        );
        let neither = shells(path, &[]);
        assert_eq!(
            neither.launch(TerminalShell::PowerShell).program,
            "powershell.exe"
        );
        assert_eq!(
            with_pwsh.options()[1].program,
            format!("{PWSH} (PowerShell 7)")
        );
        assert_eq!(without.options()[1].program, WINDOWS_POWERSHELL);
    }

    const STORE_PWSH: &str = r"C:\Users\dana\AppData\Local\Microsoft\WindowsApps\pwsh.exe";

    #[test]
    fn a_store_powershell_is_used_only_when_it_is_the_only_one() {
        let path =
            r"C:\Users\dana\AppData\Local\Microsoft\WindowsApps;C:\Program Files\PowerShell\7";
        let both = shells(path, &[STORE_PWSH, PWSH, WINDOWS_POWERSHELL]);
        assert_eq!(both.launch(TerminalShell::PowerShell).program, PWSH);
        let store = shells(path, &[STORE_PWSH, WINDOWS_POWERSHELL]);
        assert_eq!(store.launch(TerminalShell::PowerShell).program, STORE_PWSH);

        assert!(is_store_program(STORE_PWSH));
        assert!(is_store_program(
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.7.0.0_x64__8wekyb3d8bbwe\pwsh.exe"
        ));
        assert!(!is_store_program(PWSH));
        assert!(!is_store_program(r"C:\Tools\WindowsAppsBackup\pwsh.exe"));
    }

    #[test]
    fn a_shell_that_cannot_start_has_others_behind_it() {
        let all = shells(
            r"C:\Users\dana\AppData\Local\Microsoft\WindowsApps",
            &[STORE_PWSH, WINDOWS_POWERSHELL, WSL],
        );
        let programs = |launch: &ShellLaunch, any_shell| -> Vec<String> {
            all.fallbacks(launch, any_shell)
                .into_iter()
                .map(|launch| launch.program)
                .collect()
        };
        let pwsh = all.launch(TerminalShell::PowerShell);
        assert_eq!(programs(&pwsh, true), [WINDOWS_POWERSHELL, CMD]);
        // A command written for PowerShell never runs in Command Prompt, and
        // keeps its arguments.
        let mut command = pwsh.clone();
        command.args.push(ShellArg::Text("-Command".into()));
        command.args.push(ShellArg::Text("git pull".into()));
        let others = all.fallbacks(&command, false);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].program, WINDOWS_POWERSHELL);
        assert_eq!(others[0].args, command.args);

        let cmd = all.launch(TerminalShell::CommandPrompt);
        assert_eq!(programs(&cmd, true), [WINDOWS_POWERSHELL]);
        assert!(programs(&cmd, false).is_empty());
        let wsl = all.launch(TerminalShell::Wsl);
        assert_eq!(programs(&wsl, true), [CMD, WINDOWS_POWERSHELL]);
        assert!(programs(&wsl, false).is_empty());

        // COMSPEC pointing at Windows PowerShell isn't tried twice.
        let odd = WindowsShells::from_environment(
            Some(WINDOWS_POWERSHELL.to_uppercase()),
            Some(ROOT.into()),
            None,
            &|file| file == WINDOWS_POWERSHELL,
        );
        let only = odd.launch(TerminalShell::CommandPrompt);
        assert!(odd.fallbacks(&only, true).is_empty());
    }

    #[test]
    fn wsl_is_offered_only_when_wsl_exe_exists() {
        let without = shells("", &[WINDOWS_POWERSHELL]);
        assert!(!without.available(TerminalShell::Wsl));
        assert_eq!(
            without
                .options()
                .iter()
                .map(|o| o.shell)
                .collect::<Vec<_>>(),
            [TerminalShell::CommandPrompt, TerminalShell::PowerShell]
        );
        // A saved WSL choice falls back to Command Prompt once it's gone.
        assert_eq!(
            without.launch(TerminalShell::Wsl),
            ShellLaunch::program(CMD)
        );

        let with = shells("", &[WSL]);
        assert_eq!(with.options().len(), 3);
        let launch = with.launch(TerminalShell::Wsl);
        assert_eq!(launch.program, WSL);
        assert_eq!(
            line(&launch, r"C:\work\repo"),
            format!(r#""{WSL}" --cd C:\work\repo"#)
        );
        assert_eq!(
            line(&launch, r"C:\Users\Dana Smith\My Repo\"),
            format!(r#""{WSL}" --cd "C:\Users\Dana Smith\My Repo\\""#),
            "a trailing backslash must not escape the closing quote"
        );
        assert_eq!(
            line(&launch, r"\\wsl.localhost\Ubuntu\home\dana\my repo"),
            format!(r#""{WSL}" --cd "\\wsl.localhost\Ubuntu\home\dana\my repo""#)
        );
        // SystemRoot with a trailing separator.
        let trailing = WindowsShells::from_environment(
            None,
            Some(r"C:\Windows\".into()),
            None,
            &|candidate| candidate == WSL,
        );
        assert!(trailing.available(TerminalShell::Wsl));
    }

    #[test]
    fn arguments_round_trip_through_command_line_to_argv_rules() {
        for (arg, quoted) in [
            ("plain", "plain"),
            ("", r#""""#),
            ("two words", r#""two words""#),
            (r#"say "hi""#, r#""say \"hi\"""#),
            (r"a\b", r"a\b"),
            (r"a\\b c", r#""a\\b c""#),
            (r#"a\"b"#, r#""a\\\"b""#),
            (r"tail\ ", r#""tail\ ""#),
            (r"end\\ x\\", r#""end\\ x\\\\""#),
            ("tab\there", "\"tab\there\""),
        ] {
            let mut out = String::new();
            quote_windows_arg(arg, &mut out);
            assert_eq!(out, quoted, "quoting {arg:?}");
            assert_eq!(parse_argument(&out), arg, "round trip of {arg:?}");
        }
    }

    /// `CommandLineToArgvW`'s rules for one argument (2008+ behaviour).
    fn parse_argument(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let (mut out, mut quoted, mut i) = (String::new(), false, 0);
        while i < chars.len() {
            match chars[i] {
                '\\' => {
                    let start = i;
                    while i < chars.len() && chars[i] == '\\' {
                        i += 1;
                    }
                    let count = i - start;
                    if chars.get(i) == Some(&'"') {
                        out.extend(std::iter::repeat_n('\\', count / 2));
                        if count % 2 == 1 {
                            out.push('"');
                            i += 1;
                        }
                    } else {
                        out.extend(std::iter::repeat_n('\\', count));
                    }
                    continue;
                }
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => panic!("argument {text:?} split"),
                c => out.push(c),
            }
            i += 1;
        }
        assert!(!quoted, "unterminated quote in {text:?}");
        out
    }

    #[test]
    fn the_choice_persists_and_only_windows_devices_take_one() {
        let tmp = tempfile::tempdir().unwrap();
        let windows = shells("", &[WSL]);
        let prefs = TerminalShellPreferences::open(tmp.path());
        assert_eq!(prefs.shell(), TerminalShell::CommandPrompt);
        let status = prefs.status_with(Some(&windows));
        assert!(status.supported);
        assert_eq!(status.options.len(), 3);

        let saved = prefs.set_with(TerminalShell::Wsl, Some(&windows)).unwrap();
        assert_eq!(saved.shell, TerminalShell::Wsl);
        let reopened = TerminalShellPreferences::open(tmp.path());
        assert_eq!(reopened.shell(), TerminalShell::Wsl);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("terminal-shell.json"))
                .unwrap()
                .trim(),
            "{\n  \"shell\": \"wsl\"\n}"
        );

        // Elsewhere: nothing to choose, and saving is refused.
        let mac = reopened.status_with(None);
        assert!(!mac.supported && mac.options.is_empty());
        assert!(reopened.set_with(TerminalShell::PowerShell, None).is_err());
        // WSL can't be chosen where it isn't installed.
        let no_wsl = shells("", &[]);
        let fresh = tempfile::tempdir().unwrap();
        let other = TerminalShellPreferences::open(fresh.path());
        assert!(other.set_with(TerminalShell::Wsl, Some(&no_wsl)).is_err());
        assert_eq!(other.shell(), TerminalShell::CommandPrompt);
        assert!(!fresh.path().join("terminal-shell.json").exists());
    }

    #[test]
    fn unreadable_choices_read_as_command_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        for data in ["broken", "{}", r#"{"shell":"fish"}"#] {
            std::fs::write(tmp.path().join("terminal-shell.json"), data).unwrap();
            assert_eq!(
                TerminalShellPreferences::open(tmp.path()).shell(),
                TerminalShell::CommandPrompt,
                "{data}"
            );
        }
        std::fs::write(
            tmp.path().join("terminal-shell.json"),
            r#"{"shell":"powerShell"}"#,
        )
        .unwrap();
        assert_eq!(
            TerminalShellPreferences::open(tmp.path()).shell(),
            TerminalShell::PowerShell
        );
    }

    #[test]
    fn a_failed_save_keeps_the_previous_choice() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("terminal-shell.json")).unwrap();
        let prefs = TerminalShellPreferences::open(tmp.path());
        assert!(
            prefs
                .set_with(TerminalShell::PowerShell, Some(&shells("", &[])))
                .is_err()
        );
        assert_eq!(prefs.shell(), TerminalShell::CommandPrompt);
    }
}
