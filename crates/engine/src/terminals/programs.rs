//! Programs (DAN-113, docs/design/agent-terminals.md): long-running
//! commands an agent starts with `terminal_run`, each in a managed terminal
//! of its chat. A program is a terminal whose own process is its command
//! (`program_launch`), with a name, a state, and a plain-text log the agent
//! reads (`program_log`).
//!
//! - running → exited (the command ended; its exit code) or stopped (Stop,
//!   or Halterio ended it). The terminal and its output stay until the tab
//!   is closed or the reaper drops ended terminals (`EXITED_TTL`).
//! - Stop and Close end everything the program started: on Unix every
//!   process group of the terminal's session (SIGHUP and SIGTERM, then
//!   SIGKILL after [`STOP_GRACE`]); on Windows the terminal's job.
//! - At most [`MAX_RUNNING_PER_CHAT`] run per chat; when every terminal slot
//!   is taken, the oldest ended program makes room.
//! - A chat archived or deleted ends its programs (`end_programs_of_gone_chats`,
//!   from the chats watch), and a worktree about to be removed ends the ones
//!   running in it first (`end_programs_under`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halterio_proto::TerminalEvent;
use halterio_proto::chat_programs::{self, ChatProgram, ChatProgramOutput, ChatProgramState};
use tokio::sync::watch;

use super::program_launch::echo_bytes;
use super::program_log::TextLog;
use super::{LiveTerminal, MAX_TERMINALS, Terminals, TerminalsInner, lock};
use crate::EngineError;
use crate::terminal_shell::ShellLaunch;

/// Programs one chat may have running at once.
pub(crate) const MAX_RUNNING_PER_CHAT: usize = 8;
/// What a read without an offset returns: the end of the log.
pub(crate) const TAIL_BYTES: usize = 16 * 1024;
/// What a read from an offset returns at most.
pub(crate) const READ_BYTES: usize = 64 * 1024;
/// How long a `waitFor` waits when the caller doesn't say.
pub(crate) const DEFAULT_WAIT: Duration = Duration::from_secs(30);
/// The longest wait a read takes.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(120);
/// Between asking a stopped program to end and killing what is left.
const STOP_GRACE: Duration = Duration::from_secs(2);

pub(crate) struct Program {
    chat_id: String,
    name: String,
    command: String,
    echo: Vec<u8>,
    cwd: String,
    shell: String,
    state: ChatProgramState,
    exit_code: Option<i32>,
    started_at: u64,
    ended_at: Option<u64>,
    /// Start order, for programs started in the same millisecond.
    order: u64,
    /// Where the program's own output starts in its log (after the echo).
    echo_end: u64,
    /// The chats watch has shown its chat (so its absence means it's gone).
    chat_seen: bool,
    log: TextLog,
    /// Ticks on new output and on the end: what readers wait on.
    changed: watch::Sender<u64>,
}

/// A program to start ([`Terminals::run_program`]).
pub(crate) struct NewProgram {
    pub chat_id: String,
    /// The agent's name for it, or none.
    pub name: Option<String>,
    pub command: String,
    pub cwd: String,
    pub launch: ProgramLaunch,
    pub environment: HashMap<String, String>,
    pub cols: u16,
    pub rows: u16,
}

/// How a program's command runs ([`Terminals::program_launch`]).
pub(crate) struct ProgramLaunch {
    pub launch: ShellLaunch,
    /// Under the terminal's own environment, the project's variables and
    /// the call's `env`: the agent's resolved PATH and login-shell
    /// variables (Unix; `halterio_harness::agent_environment`).
    pub base_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

/// What `open_session` spawns for a program.
pub(crate) struct ProgramSpawn {
    pub launch: ShellLaunch,
    pub base_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    pub program: Program,
}

/// A read of a program's output ([`Terminals::read_program_output`]).
#[derive(Debug, Default, Clone)]
pub(crate) struct OutputRead {
    pub offset: Option<u64>,
    pub wait_for: Option<String>,
    pub timeout: Option<Duration>,
}

/// Programs started so far ([`Program::order`]).
static STARTS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

impl Program {
    pub(super) fn chat_id(&self) -> String {
        self.chat_id.clone()
    }

    /// The program as it runs in `shell`, which may stand in for the shell
    /// it was given (`shell_start.rs`).
    #[cfg(windows)]
    pub(super) fn in_shell(mut self, shell: &str) -> Self {
        self.shell = shell_name(shell);
        self
    }

    fn snapshot(&self, terminal_id: &str) -> ChatProgram {
        ChatProgram {
            terminal_id: terminal_id.to_owned(),
            chat_id: self.chat_id.clone(),
            name: self.name.clone(),
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            shell: self.shell.clone(),
            state: self.state,
            exit_code: (self.state == ChatProgramState::Exited)
                .then_some(self.exit_code)
                .flatten(),
            started_at: self.started_at,
            ended_at: self.ended_at,
        }
    }

    fn running(&self) -> bool {
        self.state == ChatProgramState::Running
    }

    fn tick(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Output from the PTY.
    pub(super) fn output(&mut self, bytes: &[u8]) {
        self.log.feed(bytes);
        self.tick();
    }

    /// The terminal's process ended. After a stop it stays stopped.
    pub(super) fn ended(&mut self, exit_code: i32) {
        self.log.finish();
        if self.running() {
            self.state = ChatProgramState::Exited;
            self.exit_code = Some(exit_code);
            self.ended_at = Some(now_ms());
        }
        self.tick();
    }

    /// Marked stopped; the caller ends its processes.
    fn stopped(&mut self) {
        if self.running() {
            self.state = ChatProgramState::Stopped;
            self.ended_at = Some(now_ms());
            self.tick();
        }
    }
}

/// Write the program's `$ <command>` line, before any output: into the
/// terminal's replay and its log.
pub(super) fn echo(session: &mut LiveTerminal) {
    let Some(program) = session.program.as_mut() else {
        return;
    };
    let bytes = std::mem::take(&mut program.echo);
    program.log.feed(&bytes);
    program.echo_end = program.log.end();
    let seq = session.next_seq();
    session.emit(TerminalEvent::Data {
        seq,
        data: BASE64.encode(&bytes),
    });
}

/// Whether the terminal still runs something: for a program, until its
/// process ends.
pub(super) fn runs(session: &LiveTerminal) -> Option<bool> {
    session.program.as_ref().map(|_| !session.exited)
}

/// End the program's processes (Stop, Close, shutdown, worktree removal).
pub(super) fn end_processes(session: &mut LiveTerminal) {
    if session.program.is_none() || session.exited {
        return;
    }
    #[cfg(unix)]
    {
        let foreground = session
            .master
            .as_ref()
            .and_then(|master| master.process_group_leader())
            .map(|leader| leader as i32);
        let sid = session.shell_pid.map(|pid| pid as i32);
        unix::end_session(sid, foreground, STOP_GRACE);
    }
    #[cfg(windows)]
    {
        // The terminal's job holds the program and everything it started.
        if let Err(error) = session.killer.kill() {
            tracing::debug!(%error, "program job already ended");
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::BTreeSet;
    use std::time::Duration;

    /// Every process group of session `sid` (the terminal's shell is its
    /// leader), plus the terminal's foreground group: never this engine's
    /// own group or session.
    fn groups(sid: Option<i32>, foreground: Option<i32>) -> BTreeSet<i32> {
        // SAFETY: plain queries about processes.
        let (own_group, own_session) = unsafe { (libc::getpgrp(), libc::getsid(0)) };
        let mut groups = BTreeSet::new();
        let mut add = |group: i32| {
            if group > 1 && group != own_group && group != own_session {
                groups.insert(group);
            }
        };
        if let Some(foreground) = foreground {
            add(foreground);
        }
        if let Some(sid) = sid.filter(|sid| *sid > 1 && *sid != own_session) {
            add(sid);
            for pid in all_pids() {
                // SAFETY: as above; a gone pid answers -1.
                if unsafe { libc::getsid(pid) } == sid {
                    let group = unsafe { libc::getpgid(pid) };
                    if group > 0 {
                        add(group);
                    }
                }
            }
        }
        groups
    }

    fn signal(groups: &BTreeSet<i32>, signal: i32) {
        for group in groups {
            // SAFETY: signalling a process group; a gone one answers ESRCH.
            unsafe { libc::kill(-group, signal) };
        }
    }

    /// Ask every process of the terminal's session to end (hang-up and
    /// terminate, which a stopped job gets after a continue), then kill
    /// what is left after `grace`.
    pub(super) fn end_session(sid: Option<i32>, foreground: Option<i32>, grace: Duration) {
        let first = groups(sid, foreground);
        signal(&first, libc::SIGHUP);
        signal(&first, libc::SIGTERM);
        signal(&first, libc::SIGCONT);
        let spawned = std::thread::Builder::new()
            .name("program-stop".into())
            .spawn(move || {
                std::thread::sleep(grace);
                let mut last = groups(sid, None);
                last.extend(first);
                signal(&last, libc::SIGKILL);
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "couldn't schedule the end of a stopped program");
        }
    }

    #[cfg(target_os = "macos")]
    fn all_pids() -> Vec<i32> {
        // SAFETY: a null buffer asks for the count; the second call fills at
        // most `capacity` pids and says how many.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        let capacity = count as usize + 64;
        let mut pids = vec![0i32; capacity];
        let filled = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (capacity * std::mem::size_of::<i32>()) as libc::c_int,
            )
        };
        pids.truncate(filled.max(0) as usize);
        pids
    }

    #[cfg(target_os = "linux")]
    fn all_pids() -> Vec<i32> {
        std::fs::read_dir("/proc")
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn all_pids() -> Vec<i32> {
        Vec::new()
    }
}

impl TerminalsInner {
    /// Rebuild the programs projection: only on starts, ends, stops and
    /// closes, never on output. Called without a terminal lock.
    pub(super) fn publish_programs(&self) {
        let mut programs: Vec<(u64, u64, ChatProgram)> = Vec::new();
        for (id, session) in lock(&self.sessions).iter() {
            let session = lock(session);
            if let Some(program) = &session.program {
                programs.push((program.started_at, program.order, program.snapshot(id)));
            }
        }
        programs.sort_by(|a, b| (a.0, a.1, &a.2.terminal_id).cmp(&(b.0, b.1, &b.2.terminal_id)));
        let programs: Vec<ChatProgram> = programs.into_iter().map(|(_, _, p)| p).collect();
        self.programs_tx.send_if_modified(|current| {
            if *current == programs {
                false
            } else {
                *current = programs;
                true
            }
        });
    }
}

impl Terminals {
    /// Every program this engine keeps, oldest first, on each start, end,
    /// stop, close or reap.
    pub(crate) fn watch_programs(&self) -> watch::Receiver<Vec<ChatProgram>> {
        self.inner.programs_tx.subscribe()
    }

    /// A chat's programs, oldest first.
    pub(crate) fn chat_programs(&self, chat_id: &str) -> Vec<ChatProgram> {
        self.inner
            .programs_tx
            .borrow()
            .iter()
            .filter(|program| program.chat_id == chat_id)
            .cloned()
            .collect()
    }

    /// Start a program in a new terminal of its chat.
    pub(crate) fn run_program(&self, new: NewProgram) -> Result<ChatProgram, EngineError> {
        let current = self.chat_programs(&new.chat_id);
        let running: Vec<&ChatProgram> = current.iter().filter(|p| p.is_running()).collect();
        if running.len() >= MAX_RUNNING_PER_CHAT {
            return Err(EngineError::Other(format!(
                "This session already runs {MAX_RUNNING_PER_CHAT} programs ({}). Stop one with \
                 terminal_stop, or reuse one that's running, before starting another.",
                running
                    .iter()
                    .map(|p| format!("\"{}\"", p.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let wanted = new
            .name
            .as_deref()
            .and_then(chat_programs::clean_name)
            .unwrap_or_else(|| chat_programs::default_name(&new.command));
        let name = unique_name(&wanted, &running);
        self.make_room();
        let shell = shell_name(&new.launch.launch.program);
        let (changed, _) = watch::channel(0);
        let program = Program {
            chat_id: new.chat_id.clone(),
            name,
            command: chat_programs::cut_command(&new.command),
            echo: echo_bytes(&new.command),
            cwd: new.cwd.clone(),
            shell,
            state: ChatProgramState::Running,
            exit_code: None,
            started_at: now_ms(),
            ended_at: None,
            order: STARTS.fetch_add(1, Ordering::Relaxed),
            echo_end: 0,
            chat_seen: false,
            log: TextLog::default(),
            changed,
        };
        let session = self.open_terminal(
            &new.cwd,
            new.cols,
            new.rows,
            None,
            &new.environment,
            None,
            Some(ProgramSpawn {
                launch: new.launch.launch,
                base_environment: new.launch.base_environment,
                program,
            }),
        )?;
        self.inner.publish_activity();
        self.inner.publish_programs();
        self.program(&session.id)
    }

    /// When every terminal slot is taken, close the program that ended
    /// first (of any chat), so a new one fits.
    fn make_room(&self) {
        let oldest = {
            let sessions = lock(&self.inner.sessions);
            if sessions.len() < MAX_TERMINALS {
                return;
            }
            sessions
                .iter()
                .filter_map(|(id, session)| {
                    let session = lock(session);
                    let program = session.program.as_ref()?;
                    (session.exited && !program.running())
                        .then(|| (program.ended_at.unwrap_or(0), id.clone()))
                })
                .min()
                .map(|(_, id)| id)
        };
        if let Some(id) = oldest
            && let Err(error) = self.close(&id)
        {
            tracing::debug!(%error, "couldn't drop an ended program for room");
        }
    }

    fn with_program<T>(
        &self,
        terminal_id: &str,
        f: impl FnOnce(&mut LiveTerminal) -> T,
    ) -> Result<T, EngineError> {
        let session = self.session(terminal_id)?;
        let mut session = lock(&session);
        if session.program.is_none() {
            return Err(EngineError::Other(
                "That terminal isn't a program an agent started".into(),
            ));
        }
        Ok(f(&mut session))
    }

    /// The program in `terminal_id`, as the apps see it.
    pub(crate) fn program(&self, terminal_id: &str) -> Result<ChatProgram, EngineError> {
        self.with_program(terminal_id, |session| {
            session
                .program
                .as_ref()
                .map(|program| program.snapshot(terminal_id))
        })?
        .ok_or_else(|| EngineError::Other("Terminal not found".into()))
    }

    /// End a program and everything it started, keeping its terminal and
    /// output. Stopping one that ended already changes nothing.
    pub(crate) fn stop_program(&self, terminal_id: &str) -> Result<ChatProgram, EngineError> {
        let changed = self.with_program(terminal_id, |session| {
            let running = session.program.as_ref().is_some_and(Program::running);
            if running {
                end_processes(session);
                if let Some(program) = session.program.as_mut() {
                    program.stopped();
                }
            }
            running
        })?;
        if changed {
            self.inner.publish_programs();
        }
        self.program(terminal_id)
    }

    /// Read a program's plain-text output ([`OutputRead`]): from `offset`
    /// (64 KiB at most) or its last 16 KiB; with `wait_for`, once that text
    /// shows, the program ends or the time passes; with only a timeout, once
    /// there is new output or the program ends. Never holds a lock while it
    /// waits.
    pub(crate) async fn read_program_output(
        &self,
        terminal_id: &str,
        read: OutputRead,
    ) -> Result<ChatProgramOutput, EngineError> {
        let needle = read.wait_for.filter(|needle| !needle.is_empty());
        let timeout = match (&needle, read.timeout) {
            (_, Some(timeout)) => timeout.min(MAX_WAIT),
            (Some(_), None) => DEFAULT_WAIT,
            (None, None) => Duration::ZERO,
        };
        let deadline = tokio::time::Instant::now() + timeout;
        // Without an offset, "new output" is output past what was there.
        let mut baseline: Option<(u64, String)> = None;
        loop {
            let (mut changed, answer) = self.with_program(terminal_id, |session| {
                let program = session.program.as_ref().expect("checked");
                let changed = program.changed.subscribe();
                let log = &program.log;
                let ended = !program.running();
                // Without an offset, from the program's own output: never
                // the `$ <command>` line.
                let matched = needle.as_deref().map(|needle| {
                    log.contains_from(read.offset.unwrap_or(program.echo_end), needle)
                });
                let current = (log.end(), log.current_line());
                // New output: finished text past the offset, or anything
                // that changed since the first look.
                let fresh = match read.offset {
                    Some(offset) if log.end() > offset => true,
                    _ => baseline.as_ref().is_some_and(|base| *base != current),
                };
                let done = ended
                    || matched == Some(true)
                    || (needle.is_none() && fresh)
                    || timeout.is_zero();
                let slice = match read.offset {
                    Some(offset) => log.read(offset, READ_BYTES),
                    None => log.tail(TAIL_BYTES),
                };
                let output = ChatProgramOutput {
                    output: slice.text,
                    next_offset: slice.next_offset,
                    truncated: slice.truncated,
                    matched,
                    program: program.snapshot(terminal_id),
                };
                (changed, (done, current, output))
            })?;
            let (done, current, output) = answer;
            if done || tokio::time::Instant::now() >= deadline {
                return Ok(output);
            }
            baseline.get_or_insert(current);
            match tokio::time::timeout_at(deadline, changed.changed()).await {
                Ok(Ok(())) => {}
                // Timed out: answer with what there is now. Closed: the
                // terminal is gone, which the next look says.
                Ok(Err(_)) | Err(_) => {
                    let mut output = output;
                    if let Ok(program) = self.program(terminal_id) {
                        output.program = program;
                    }
                    return Ok(output);
                }
            }
        }
    }

    /// End and close the programs whose folder is `folder` or inside it,
    /// waiting (briefly) for them to be gone: a worktree is about to be
    /// removed, and on Windows a running process keeps its folder locked.
    /// Blocking; the person's own terminals are left alone.
    pub(crate) fn end_programs_under(&self, folder: &std::path::Path) {
        let folder = folder.to_string_lossy();
        let ids: Vec<String> = lock(&self.inner.sessions)
            .iter()
            .filter(|(_, session)| {
                lock(session)
                    .program
                    .as_ref()
                    .is_some_and(|p| crate::agent_gate::within(&p.cwd, &folder))
            })
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            let _ = self.stop_program(id);
        }
        let deadline = std::time::Instant::now() + STOP_GRACE + Duration::from_secs(1);
        while std::time::Instant::now() < deadline
            && ids.iter().any(|id| {
                self.session(id)
                    .map(|session| !lock(&session).exited)
                    .unwrap_or(false)
            })
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        for id in ids {
            let _ = self.close(&id);
        }
    }

    /// The chats watch changed: end and close the programs of chats that
    /// are archived, or were seen and are gone (deleted, in the trash).
    pub(super) fn end_programs_of_gone_chats(&self, chats: &[halterio_proto::Chat]) {
        let by_id: HashMap<&str, &halterio_proto::Chat> =
            chats.iter().map(|chat| (chat.id.as_str(), chat)).collect();
        let mut gone = Vec::new();
        for (id, session) in lock(&self.inner.sessions).iter() {
            let mut session = lock(session);
            let Some(program) = session.program.as_mut() else {
                continue;
            };
            match by_id.get(program.chat_id.as_str()) {
                Some(chat) if chat.archived => gone.push(id.clone()),
                Some(_) => program.chat_seen = true,
                None if program.chat_seen => gone.push(id.clone()),
                None => {}
            }
        }
        if gone.is_empty() {
            return;
        }
        let terminals = self.clone();
        let close = move || {
            for id in gone {
                let _ = terminals.stop_program(&id);
                let _ = terminals.close(&id);
            }
        };
        // Closing can wait on Windows' console teardown: not on a runtime
        // worker.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(close);
            }
            Err(_) => close(),
        }
    }
}

impl Terminals {
    /// How a program's `command` runs here: in `shell` when the call names
    /// one, else in the shell a terminal tab gets (on Windows the device's
    /// choice in Settings). `Err` is a message for the agent.
    pub(crate) fn program_launch(
        &self,
        shell: Option<&str>,
        command: &str,
    ) -> Result<ProgramLaunch, String> {
        let shell = shell.map(str::trim).filter(|shell| !shell.is_empty());
        if cfg!(windows) {
            use super::program_launch::{windows_launch, windows_shell_id, windows_shell_named};
            use crate::terminal_shell::{TerminalShell, WindowsShells};
            let shells = WindowsShells::detect();
            let offered = || {
                shells
                    .options()
                    .iter()
                    .map(|option| {
                        format!(
                            "{} ({})",
                            windows_shell_id(option.shell),
                            option.shell.label()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let choice = match shell {
                Some(id) => {
                    let choice = windows_shell_named(id).ok_or_else(|| {
                        format!("`shell` is one of this computer's shells: {}", offered())
                    })?;
                    if !shells.available(choice) {
                        return Err(format!(
                            "{} isn't installed on this computer. Its shells: {}",
                            choice.label(),
                            offered()
                        ));
                    }
                    choice
                }
                None => self
                    .shell_preferences()
                    .map(|preferences| preferences.shell())
                    .filter(|choice| shells.available(*choice))
                    .unwrap_or(TerminalShell::CommandPrompt),
            };
            windows_launch(&shells, choice, command).map(|launch| ProgramLaunch {
                launch,
                base_environment: Vec::new(),
            })
        } else {
            let program = match shell {
                Some(shell) => unix_shell_named(shell)?,
                None => super::unix_shell(),
            };
            // What the agent's own shell tool runs with, so the program
            // finds the same tools without an interactive shell.
            let base = halterio_harness::agent_environment();
            Ok(ProgramLaunch {
                launch: super::program_launch::unix_launch(&program, command, base.is_some()),
                base_environment: base.unwrap_or_default(),
            })
        }
    }
}

/// The file name of a shell's path, in either convention.
fn shell_name(shell: &str) -> String {
    shell
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(shell)
        .to_owned()
}

/// A shell the call names on Unix: an absolute path, or a name on PATH.
fn unix_shell_named(shell: &str) -> Result<String, String> {
    let path = std::path::Path::new(shell);
    if path.is_absolute() {
        return if path.is_file() {
            Ok(shell.to_owned())
        } else {
            Err(format!("There's no shell at {shell}"))
        };
    }
    if !shell.contains('/')
        && let Some(found) = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(shell))
                .find(|candidate| candidate.is_file())
        })
    {
        return Ok(found.to_string_lossy().into_owned());
    }
    Err(format!(
        "There's no shell called {shell:?} on this computer. Leave `shell` out to use the \
         user's own ({}), or name one like \"bash\" or /bin/sh.",
        super::unix_shell()
    ))
}

/// `wanted`, or `wanted 2`, `wanted 3`… when a running program of the chat
/// has that name already.
fn unique_name(wanted: &str, running: &[&ChatProgram]) -> String {
    let taken = |name: &str| running.iter().any(|p| p.name == name);
    if !taken(wanted) {
        return wanted.to_owned();
    }
    (2..)
        .map(|n| {
            let suffix = format!(" {n}");
            let room = chat_programs::NAME_MAX_CHARS.saturating_sub(suffix.chars().count());
            let base: String = wanted.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|name| !taken(name))
        .expect("a free number")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str) -> ChatProgram {
        ChatProgram {
            terminal_id: name.into(),
            chat_id: "c".into(),
            name: name.into(),
            command: "x".into(),
            cwd: "/".into(),
            shell: "sh".into(),
            state: ChatProgramState::Running,
            exit_code: None,
            started_at: 0,
            ended_at: None,
        }
    }

    #[test]
    fn a_name_in_use_gets_a_number() {
        let backend = program("backend");
        let second = program("backend 2");
        assert_eq!(unique_name("web", &[&backend]), "web");
        assert_eq!(unique_name("backend", &[&backend]), "backend 2");
        assert_eq!(unique_name("backend", &[&backend, &second]), "backend 3");
        let long = "x".repeat(chat_programs::NAME_MAX_CHARS);
        let taken = program(&long);
        let renamed = unique_name(&long, &[&taken]);
        assert_eq!(renamed.chars().count(), chat_programs::NAME_MAX_CHARS);
        assert!(renamed.ends_with(" 2"));
    }

    #[test]
    fn state_moves_once() {
        let (changed, mut seen) = watch::channel(0);
        let mut p = Program {
            chat_id: "c".into(),
            name: "n".into(),
            command: "x".into(),
            echo: Vec::new(),
            cwd: "/".into(),
            shell: "sh".into(),
            state: ChatProgramState::Running,
            exit_code: None,
            started_at: 1,
            ended_at: None,
            order: 0,
            echo_end: 0,
            chat_seen: false,
            log: TextLog::default(),
            changed,
        };
        p.output(b"hello\n");
        assert!(seen.has_changed().unwrap());
        seen.borrow_and_update();
        p.stopped();
        let stopped_at = p.ended_at;
        assert_eq!(p.state, ChatProgramState::Stopped);
        // The exit that follows a stop keeps it stopped, without a code.
        p.ended(143);
        assert_eq!(p.state, ChatProgramState::Stopped);
        assert_eq!(p.ended_at, stopped_at);
        assert_eq!(p.snapshot("t").exit_code, None);
        assert!(seen.has_changed().unwrap());

        let (changed, _) = watch::channel(0);
        let mut q = Program {
            changed,
            state: ChatProgramState::Running,
            ..p
        };
        q.ended_at = None;
        q.ended(3);
        assert_eq!(q.state, ChatProgramState::Exited);
        assert_eq!(q.snapshot("t").exit_code, Some(3));
        assert!(q.snapshot("t").failed());
        // A stop after the end changes nothing.
        q.stopped();
        assert_eq!(q.state, ChatProgramState::Exited);
    }
}
