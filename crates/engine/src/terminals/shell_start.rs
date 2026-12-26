//! What happens when Windows won't open a terminal (DAN-117): which step
//! failed and on which program, whether another way or another shell is worth
//! trying, and the sentence a person reads. `windows.rs` makes the calls; the
//! decisions are here so they are tested on every platform.
//!
//! The known case is PowerShell 7 from the Microsoft Store. `CreateProcessW`
//! with a job list (`PROC_THREAD_ATTRIBUTE_JOB_LIST`) fails with "Access is
//! denied" while another copy of a Store program runs: Windows puts the new
//! process in the package's own job as well, and a job that already has
//! processes can't be nested with ours
//! (<https://learn.microsoft.com/windows/win32/procthread/nested-jobs>). What
//! a Store shell starts also leaves our job, so it is never started outside
//! the job list: Windows PowerShell opens instead and says so.

use std::io;

use crate::terminal_shell::{ShellArg, ShellLaunch, is_store_program, windows_file_name};

/// The longest message the apps show as written (`user_error.rs`).
const MAX_SENTENCE: usize = 240;

const ACCESS_DENIED: u32 = 5;
/// AppLocker or a software restriction policy.
const DISABLED_BY_POLICY: u32 = 1260;
/// App Control for Business (WDAC).
const INTEGRITY_POLICY: u32 = 4551;
const VIRUS_INFECTED: u32 = 225;
/// The program is set to always run as administrator.
const ELEVATION_REQUIRED: u32 = 740;

/// The steps of opening a terminal, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    FindShell,
    Prepare,
    Job,
    Pipes,
    Console,
    Attributes,
    Start,
    /// Put a suspended shell in its job.
    JoinJob,
}

impl Step {
    /// The step's name in the log.
    fn name(self) -> &'static str {
        match self {
            Self::FindShell => "find the shell",
            Self::Prepare => "prepare the command line, folder and environment",
            Self::Job => "create the job",
            Self::Pipes => "create the pipes",
            Self::Console => "create the pseudoconsole",
            Self::Attributes => "build the attribute list",
            Self::Start => "create the process",
            Self::JoinJob => "assign the job",
        }
    }
}

/// A step that failed. `program` is the resolved executable once it's known.
#[derive(Debug)]
pub(super) struct Failure {
    pub step: Step,
    pub program: String,
    pub error: io::Error,
}

impl Failure {
    pub fn new(step: Step, program: &str, error: io::Error) -> Self {
        Self {
            step,
            program: program.to_owned(),
            error,
        }
    }

    /// The Win32 error code. Starting a packaged program reports it wrapped:
    /// `0xC0070005` for "Access is denied".
    fn code(&self) -> Option<u32> {
        let raw = self.error.raw_os_error()? as u32;
        let wrapped = raw >> 31 == 1 && (raw >> 16) & 0x1fff == 7;
        Some(if wrapped { raw & 0xffff } else { raw })
    }

    /// Whether to start the shell once more without the job list: suspended,
    /// then put in a new job before it runs, which holds everything it starts
    /// just the same. Not for a Store program, whose children leave the job.
    pub fn may_join_job_later(&self) -> bool {
        self.step == Step::Start
            && self.code() == Some(ACCESS_DENIED)
            && !is_store_program(&self.program)
    }

    /// Whether it's about this shell, so another one may start. A folder, job
    /// or console Windows refuses would be refused to every shell.
    fn may_try_another(&self) -> bool {
        match self.step {
            Step::FindShell | Step::JoinJob => true,
            // Missing, not a program for this computer, an alias that leads
            // nowhere, or refused.
            Step::Start => matches!(
                self.code(),
                Some(
                    2 | 3
                        | ACCESS_DENIED
                        | 193
                        | 216
                        | VIRUS_INFECTED
                        | ELEVATION_REQUIRED
                        | DISABLED_BY_POLICY
                        | 1920
                        | INTEGRITY_POLICY
                )
            ),
            _ => false,
        }
    }

    /// The failure in plain words, naming the step and `program`.
    fn describe(&self, program: &str) -> String {
        let why = match self.code() {
            Some(ACCESS_DENIED) => " (access denied)".to_owned(),
            Some(code) => format!(" (Windows error {code})"),
            None => String::new(),
        };
        match (self.step, self.code()) {
            (Step::FindShell, _) | (Step::Start, Some(2 | 3)) => {
                format!("Halterio couldn’t find {program} on this computer.")
            }
            (Step::Prepare, _) => {
                format!("Halterio can’t start {program} in this session’s folder{why}.")
            }
            (Step::Start, Some(DISABLED_BY_POLICY | INTEGRITY_POLICY)) => {
                format!("A policy on this computer blocks {program}.")
            }
            (Step::Start, Some(VIRUS_INFECTED)) => {
                format!("Virus protection on this computer blocks {program}.")
            }
            (Step::Start, _) => format!("Windows refused to start {program}{why}."),
            (Step::JoinJob, _) => format!(
                "Windows couldn’t keep what {program} runs inside its terminal{why}, so Halterio \
                 didn’t start it."
            ),
            (Step::Job, _) => {
                format!("Windows refused to create the process group for {program}{why}.")
            }
            (Step::Pipes | Step::Console, _) => {
                format!("Windows refused to create the console for {program}{why}.")
            }
            (Step::Attributes, _) => {
                format!("Windows refused the console settings for {program}{why}.")
            }
        }
    }

    /// The error a person sees, after "Couldn’t open the terminal." The full
    /// path of the program unless it makes the message too long to be shown.
    fn sentence(&self, tried: &[String], can_choose: bool) -> String {
        let mut rest = String::new();
        if !tried.is_empty() {
            rest = format!(" {} didn’t start either.", tried.join(" and "));
        }
        if can_choose && self.may_try_another() {
            rest.push_str(" Choose another shell in Settings → General → Terminal.");
        }
        let full = self.describe(&self.program) + &rest;
        if full.chars().count() <= MAX_SENTENCE {
            return full;
        }
        self.describe(&windows_file_name(&self.program)) + &rest
    }

    fn log(&self) {
        #[cfg(windows)]
        let engine_in_job = halterio_harness::windows_process::in_job();
        #[cfg(not(windows))]
        let engine_in_job = None::<bool>;
        tracing::warn!(
            step = self.step.name(),
            program = %self.program,
            store_program = is_store_program(&self.program),
            engine_in_job,
            error = %self.error,
            "couldn't open a terminal"
        );
    }
}

/// What people call a shell.
fn shell_label(program: &str) -> String {
    let name = windows_file_name(program);
    match name.as_str() {
        "cmd.exe" | "cmd" => "Command Prompt".into(),
        "powershell.exe" | "powershell" => "Windows PowerShell".into(),
        "pwsh.exe" if is_store_program(program) => "PowerShell 7 from the Microsoft Store".into(),
        "pwsh.exe" => "PowerShell 7".into(),
        "wsl.exe" => "WSL".into(),
        _ => name,
    }
}

/// `launch` with a first line saying which shell this is and which one it
/// stands in for. The shell prints it: ConPTY repaints the screen from the
/// console's own contents, so a line added to the output would be lost.
fn announced(mut launch: ShellLaunch, refused: &str) -> ShellLaunch {
    let notice = format!(
        "{} could not start here, so this is {}. The reason is in the Halterio log.",
        shell_label(refused),
        shell_label(&launch.program)
    );
    match windows_file_name(&launch.program).as_str() {
        "cmd.exe" | "cmd" if launch.args.is_empty() => {
            // Nothing cmd would expand or run.
            let plain: String = notice
                .chars()
                .filter(|c| c.is_alphanumeric() || " .,-_".contains(*c))
                .collect();
            launch.args.push(ShellArg::Text("/k".into()));
            launch.args.push(ShellArg::Raw(format!("echo {plain}")));
        }
        "powershell.exe" | "powershell" => {
            let line = format!("Write-Host '{}'", notice.replace('\'', "''"));
            let script = launch
                .args
                .iter()
                .position(|arg| matches!(arg, ShellArg::Text(text) if text == "-Command"));
            match script.and_then(|at| launch.args.get_mut(at + 1)) {
                Some(ShellArg::Text(script)) => *script = format!("{line}\n{script}"),
                _ => launch.args.extend(
                    ["-NoExit", "-Command", &line].map(|arg| ShellArg::Text(arg.to_owned())),
                ),
            }
        }
        _ => {}
    }
    launch
}

/// Open `launch`, or the first of `fallbacks` that starts where it can't.
/// Returns what opened and the program it runs. Every failure is logged; the
/// error is about the shell that was asked for. `can_choose`: the shell came
/// from Settings and no other kind was tried.
pub(super) fn open_first<T>(
    launch: &ShellLaunch,
    fallbacks: impl FnOnce() -> Vec<ShellLaunch>,
    can_choose: bool,
    mut open: impl FnMut(&ShellLaunch) -> Result<T, Failure>,
) -> Result<(T, String), String> {
    let refused = match open(launch) {
        Ok(opened) => return Ok((opened, launch.program.clone())),
        Err(failure) => failure,
    };
    refused.log();
    let mut tried = Vec::new();
    if refused.may_try_another() {
        for fallback in fallbacks() {
            let program = fallback.program.clone();
            match open(&announced(fallback, &launch.program)) {
                Ok(opened) => {
                    tracing::warn!(asked = %launch.program, opened = %program, "opened another shell");
                    return Ok((opened, program));
                }
                Err(failure) => {
                    failure.log();
                    tried.push(shell_label(&program));
                }
            }
        }
    }
    Err(refused.sentence(&tried, can_choose))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORE_PWSH: &str = r"C:\Users\dana\AppData\Local\Microsoft\WindowsApps\pwsh.exe";
    const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    const CMD: &str = r"C:\Windows\system32\cmd.exe";

    fn denied(step: Step, program: &str) -> Failure {
        Failure::new(step, program, io::Error::from_raw_os_error(5))
    }

    fn texts(launch: &ShellLaunch) -> Vec<&str> {
        launch
            .args
            .iter()
            .map(|arg| match arg {
                ShellArg::Text(text) | ShellArg::Raw(text) => text.as_str(),
                ShellArg::WorkingDirectory => "<cwd>",
            })
            .collect()
    }

    #[test]
    fn a_refused_job_list_is_retried_only_where_the_job_holds() {
        assert!(denied(Step::Start, CMD).may_join_job_later());
        // What a Store shell starts would be in no job.
        assert!(!denied(Step::Start, STORE_PWSH).may_join_job_later());
        for step in [Step::Job, Step::Console, Step::Attributes, Step::JoinJob] {
            assert!(!denied(step, CMD).may_join_job_later(), "{step:?}");
        }
        let missing = Failure::new(Step::Start, CMD, io::Error::from_raw_os_error(2));
        assert!(!missing.may_join_job_later());
    }

    #[test]
    fn a_packaged_programs_wrapped_code_is_the_same_refusal() {
        let program = r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.7.0.0_x64__8wekyb3d8bbwe\pwsh.exe";
        for raw in [0xC007_0005_u32, 0x8007_0005] {
            let error = io::Error::from_raw_os_error(raw as i32);
            let failure = Failure::new(Step::Start, program, error);
            assert!(failure.may_try_another());
            assert!(failure.sentence(&[], false).contains("(access denied)"));
        }
    }

    #[test]
    fn only_a_shells_own_refusal_tries_another() {
        let failure = |code| Failure::new(Step::Start, CMD, io::Error::from_raw_os_error(code));
        for code in [2, 5, 193, 740, 1260, 4551] {
            assert!(failure(code).may_try_another(), "{code}");
        }
        // The folder, or no memory: the same for every shell.
        for code in [267, 8, 1455] {
            assert!(!failure(code).may_try_another(), "{code}");
        }
    }

    #[test]
    fn another_shell_opens_and_says_so() {
        let asked = ShellLaunch {
            program: STORE_PWSH.into(),
            args: vec![ShellArg::Text("-NoLogo".into())],
        };
        let fallback = ShellLaunch {
            program: POWERSHELL.into(),
            args: asked.args.clone(),
        };
        let mut started = Vec::new();
        let (opened, program) = open_first(
            &asked,
            || vec![fallback],
            false,
            |launch| {
                started.push(launch.program.clone());
                if launch.program == STORE_PWSH {
                    return Err(denied(Step::Start, STORE_PWSH));
                }
                Ok(launch.clone())
            },
        )
        .unwrap();
        assert_eq!(started, [STORE_PWSH, POWERSHELL]);
        assert_eq!(program, POWERSHELL);
        assert_eq!(
            texts(&opened),
            [
                "-NoLogo",
                "-NoExit",
                "-Command",
                "Write-Host 'PowerShell 7 from the Microsoft Store could not start here, so this \
                 is Windows PowerShell. The reason is in the Halterio log.'",
            ]
        );
    }

    #[test]
    fn a_shell_that_starts_is_opened_as_asked() {
        let asked = ShellLaunch::program(CMD);
        let (opened, program) = open_first(
            &asked,
            || panic!("nothing else to try"),
            true,
            |launch| Ok(launch.clone()),
        )
        .unwrap();
        assert_eq!(opened, asked);
        assert_eq!(program, CMD);
    }

    #[test]
    fn a_stand_in_runs_the_same_command_after_its_notice() {
        let launch = ShellLaunch {
            program: POWERSHELL.into(),
            args: ["-NoLogo", "-Command", "git pull"]
                .map(|arg| ShellArg::Text(arg.into()))
                .into(),
        };
        let launch = announced(launch, r"C:\It's here\pwsh-7.exe");
        let args = texts(&launch);
        assert_eq!(args[..2], ["-NoLogo", "-Command"]);
        assert!(args[2].starts_with("Write-Host '"), "{}", args[2]);
        assert!(args[2].ends_with("'\ngit pull"), "{}", args[2]);

        let odd = announced(ShellLaunch::program(CMD), r"C:\bin\a&b%PATH%.exe");
        assert_eq!(texts(&odd)[0], "/k");
        assert_eq!(
            texts(&odd)[1],
            "echo abpath.exe could not start here, so this is Command Prompt. The reason is in \
             the Halterio log."
        );
        let quoted = announced(ShellLaunch::program(POWERSHELL), r"C:\bin\it's.exe");
        assert!(texts(&quoted)[2].contains("it''s.exe"));
    }

    #[test]
    fn the_error_names_the_step_and_the_program() {
        let error = |failure: Failure, fallbacks: Vec<ShellLaunch>, can_choose| {
            let asked = ShellLaunch::program(failure.program.clone());
            let mut first = Some(failure);
            open_first::<()>(
                &asked,
                || fallbacks,
                can_choose,
                |launch| {
                    Err(first
                        .take()
                        .unwrap_or_else(|| denied(Step::Start, &launch.program)))
                },
            )
            .unwrap_err()
        };
        // Also in crates/ui/src/user_error.rs: shown as written.
        assert_eq!(
            error(
                denied(Step::Start, STORE_PWSH),
                vec![ShellLaunch::program(POWERSHELL)],
                true
            ),
            r"Windows refused to start C:\Users\dana\AppData\Local\Microsoft\WindowsApps\pwsh.exe (access denied). Windows PowerShell didn’t start either. Choose another shell in Settings → General → Terminal."
        );
        // Refused to every shell alike: no other one is tried or suggested.
        assert_eq!(
            error(
                denied(Step::Job, CMD),
                vec![ShellLaunch::program(POWERSHELL)],
                true
            ),
            r"Windows refused to create the process group for C:\Windows\system32\cmd.exe (access denied)."
        );
        assert_eq!(
            error(
                Failure::new(Step::Start, CMD, io::Error::from_raw_os_error(1260)),
                Vec::new(),
                false
            ),
            r"A policy on this computer blocks C:\Windows\system32\cmd.exe."
        );
        let long = format!(r"C:\{}\pwsh.exe", "long".repeat(60));
        assert_eq!(
            error(denied(Step::Start, &long), Vec::new(), false),
            "Windows refused to start pwsh.exe (access denied)."
        );
    }

    /// The apps show an engine's message only when it reads as a sentence.
    #[test]
    fn every_step_reads_as_a_sentence() {
        for step in [
            Step::FindShell,
            Step::Prepare,
            Step::Job,
            Step::Pipes,
            Step::Console,
            Step::Attributes,
            Step::Start,
            Step::JoinJob,
        ] {
            for error in [
                io::Error::from_raw_os_error(5),
                io::Error::from_raw_os_error(87),
                io::Error::from_raw_os_error(-2147024809),
                io::Error::other("not a Windows error"),
            ] {
                let text = Failure::new(step, "wsl.exe", error).sentence(&[], true);
                assert!(text.contains("wsl.exe"), "{text}");
                assert!(text.starts_with(|c: char| c.is_uppercase()), "{text}");
                for mark in ["os error", "error:", "access is denied", "0x", "not found"] {
                    assert!(!text.to_lowercase().contains(mark), "{text}");
                }
            }
        }
    }
}
