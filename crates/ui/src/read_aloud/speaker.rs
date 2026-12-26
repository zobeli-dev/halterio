//! The operating system's own voice, started the way `sound.rs` starts its
//! player: `say` on macOS, PowerShell's System.Speech on Windows, and
//! `espeak-ng` or `espeak` on Linux. Nothing is downloaded and nothing
//! leaves the computer. The text goes in on stdin, never as an argument.
//! No program found: read aloud stays hidden.
//!
//! Not `spd-say`: its only stdin mode (`--pipe-mode`) runs a line that starts
//! with `!-!` as a Speech Dispatcher command, and an agent's answer must
//! only ever be spoken.

use super::{Speaker, Speech};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// A speech program and how to run it.
#[derive(Debug, Clone)]
pub struct Program {
    path: PathBuf,
    args: &'static [&'static str],
    /// Run after killing the client, for a daemon that keeps talking.
    cancel: Option<&'static [&'static str]>,
}

/// The first speech program this computer has, looked up once.
pub fn system() -> Option<&'static Program> {
    static SYSTEM: std::sync::OnceLock<Option<Program>> = std::sync::OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
            candidates().iter().find_map(|(name, args, cancel)| {
                find(name, &dirs).map(|path| Program {
                    path,
                    args,
                    cancel: *cancel,
                })
            })
        })
        .as_ref()
}

type Candidate = (
    &'static str,
    &'static [&'static str],
    Option<&'static [&'static str]>,
);

#[cfg(target_os = "macos")]
fn candidates() -> &'static [Candidate] {
    // `-f -` reads the text from stdin.
    &[("say", &["-f", "-"], None)]
}

#[cfg(windows)]
fn candidates() -> &'static [Candidate] {
    &[(
        "powershell.exe",
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::InputEncoding = [Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Speech; \
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.Speak([Console]::In.ReadToEnd())",
        ],
        None,
    )]
}

#[cfg(not(any(windows, target_os = "macos")))]
fn candidates() -> &'static [Candidate] {
    &[
        ("espeak-ng", &["--stdin"], None),
        ("espeak", &["--stdin"], None),
    ]
}

fn find(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(name))
        .find(|path| is_executable(path))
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

impl Program {
    #[cfg(test)]
    pub fn new(path: PathBuf, args: &'static [&'static str]) -> Self {
        Self {
            path,
            args,
            cancel: None,
        }
    }
}

impl Speaker for Program {
    fn speak(&self, text: &str) -> Result<Box<dyn Speech>, String> {
        let mut command = Command::new(&self.path);
        command
            .args(self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        // A long answer can fill the pipe before the voice reads it: write
        // from a thread, and close stdin so the program knows it has it all.
        if let Some(mut stdin) = child.stdin.take() {
            let text = text.to_owned();
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        }
        Ok(Box::new(ChildSpeech {
            child,
            cancel: self.cancel.map(|args| (self.path.clone(), args)),
            ended: false,
            stopped: false,
            failure: None,
        }))
    }
}

struct ChildSpeech {
    child: Child,
    cancel: Option<(PathBuf, &'static [&'static str])>,
    ended: bool,
    /// Ended by [`Speech::stop`], not by itself.
    stopped: bool,
    /// The program exited with an error (no voice, no audio device).
    failure: Option<String>,
}

impl Speech for ChildSpeech {
    fn done(&mut self) -> bool {
        if !self.ended {
            match self.child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    self.ended = true;
                    if !status.success() {
                        self.failure = Some(format!("the voice program {status}"));
                    }
                }
                Err(error) => {
                    self.ended = true;
                    self.failure = Some(error.to_string());
                }
            }
        }
        self.ended
    }

    fn stop(&mut self) {
        if self.done() {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.ended = true;
        self.stopped = true;
        if let Some((path, args)) = &self.cancel {
            let _ = Command::new(path)
                .args(*args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn failure(&mut self) -> Option<String> {
        if self.stopped {
            None
        } else {
            self.failure.clone()
        }
    }
}

impl Drop for ChildSpeech {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// `cat` stands in for a voice: it reads stdin to the end and exits.
    #[test]
    fn the_text_goes_in_on_stdin_and_the_program_ends() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("heard.txt");
        let script = dir.path().join("voice.sh");
        std::fs::write(&script, format!("#!/bin/sh\ncat > '{}'\n", out.display())).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let program = Program::new(script, &[]);
        let mut speech = program.speak("Hello; $(rm -rf /) \"quoted\"").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !speech.done() {
            assert!(std::time::Instant::now() < deadline, "voice never ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(out).unwrap(),
            "Hello; $(rm -rf /) \"quoted\""
        );
    }

    #[test]
    fn a_voice_that_exits_with_an_error_is_a_failure() {
        let program = Program::new(PathBuf::from("/bin/sh"), &["-c", "cat >/dev/null; exit 3"]);
        let mut speech = program.speak("Answer").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !speech.done() {
            assert!(std::time::Instant::now() < deadline, "voice never ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let failure = speech.failure().expect("an error exit is a failure");
        assert!(failure.contains('3'), "{failure}");
        // A voice that reads to the end is not.
        let program = Program::new(PathBuf::from("/bin/sh"), &["-c", "cat >/dev/null"]);
        let mut speech = program.speak("Answer").unwrap();
        while !speech.done() {
            assert!(std::time::Instant::now() < deadline, "voice never ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(speech.failure(), None);
    }

    #[test]
    fn stopping_ends_a_voice_that_is_still_talking() {
        let program = Program::new(PathBuf::from("/bin/sleep"), &["30"]);
        let mut speech = program.speak("long").unwrap();
        assert!(!speech.done());
        let started = std::time::Instant::now();
        speech.stop();
        assert!(speech.done());
        // Killed by the stop: not a failure.
        assert_eq!(speech.failure(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn lookup_needs_an_executable_file() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("espeak-ng");
        std::fs::write(&plain, "").unwrap();
        assert_eq!(find("espeak-ng", &[dir.path().to_owned()]), None);
        std::fs::set_permissions(&plain, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        assert_eq!(find("espeak-ng", &[dir.path().to_owned()]), Some(plain));
    }
}
