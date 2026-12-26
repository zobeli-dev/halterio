//! ConPTY launch with atomic job membership. portable-pty's Windows launcher
//! runs the child before returning, so assigning its returned child is too late
//! to contain processes created by shell startup scripts. What happens when
//! Windows refuses a step is decided in `shell_start.rs`.
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::{Arc, Mutex};

use super::shell_start::{Failure, Step};
use crate::terminal_shell::ShellLaunch;
use halterio_harness::windows_process::{Attributes, Job};
use portable_pty::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtySize};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, WaitForSingleObject,
};

/// One teardown operation shared by natural exit, close, and shutdown. Empty
/// resource slots mean ownership moved, not that ConPTY and its reader closed.
pub(super) struct Cleanup {
    result: Mutex<Option<bool>>,
    ready: std::sync::Condvar,
    changed: tokio::sync::Notify,
}
impl Cleanup {
    pub(super) fn start(session: &mut super::LiveTerminal) -> Arc<Self> {
        if let Some(cleanup) = &session.cleanup {
            return cleanup.clone();
        }
        let cleanup = Arc::new(Self {
            result: Mutex::new(None),
            ready: std::sync::Condvar::new(),
            changed: tokio::sync::Notify::new(),
        });
        session.cleanup = Some(cleanup.clone());
        let master = session.master.take();
        let writer = session.writer.take();
        let reader = session.reader_thread.take();
        let completion = cleanup.clone();
        // Independent of Tokio: synchronous close/final-owner destruction can
        // wait even on a current-thread runtime. Keep reading during ConPTY close.
        if std::thread::Builder::new()
            .name("pty-close".into())
            .spawn(move || {
                drop(writer);
                drop(master);
                completion.finish(reader.is_none_or(|reader| reader.join().is_ok()));
            })
            .is_err()
        {
            cleanup.finish(false);
        }
        cleanup
    }

    fn finish(&self, success: bool) {
        *super::lock(&self.result) = Some(success);
        self.ready.notify_all();
        self.changed.notify_waiters();
    }

    pub(super) fn wait(&self, timeout: std::time::Duration) -> bool {
        let (result, _) = self
            .ready
            .wait_timeout_while(super::lock(&self.result), timeout, |result| {
                result.is_none()
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *result == Some(true)
    }

    pub(super) async fn wait_async(&self) -> bool {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(result) = *super::lock(&self.result) {
                return result;
            }
            changed.await;
        }
    }
}

struct Console(HPCON);
impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of a live pseudoconsole.
        unsafe { ClosePseudoConsole(self.0) };
    }
}

struct Master {
    console: Console,
    reader: File,
    writer: Mutex<Option<File>>,
    size: Mutex<PtySize>,
}
impl MasterPty for Master {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        hresult(unsafe { ResizePseudoConsole(self.console.0, coord(size)) })?;
        *super::lock(&self.size) = size;
        Ok(())
    }
    fn get_size(&self) -> anyhow::Result<PtySize> {
        Ok(*super::lock(&self.size))
    }
    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn io::Read + Send>> {
        Ok(Box::new(self.reader.try_clone()?))
    }
    fn take_writer(&self) -> anyhow::Result<Box<dyn io::Write + Send>> {
        Ok(Box::new(super::lock(&self.writer).take().ok_or_else(
            || io::Error::other("PTY writer already taken"),
        )?))
    }
}

#[derive(Debug)]
struct Process {
    handle: OwnedHandle,
    thread: Option<OwnedHandle>,
    pid: u32,
    job: Arc<Job>,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.job.terminate();
    }
}
#[derive(Debug)]
struct Killer(Arc<Job>);
impl ChildKiller for Killer {
    fn kill(&mut self) -> io::Result<()> {
        self.0.terminate()
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self(self.0.clone()))
    }
}
impl ChildKiller for Process {
    fn kill(&mut self) -> io::Result<()> {
        self.job.terminate()
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Killer(self.job.clone()))
    }
}
impl Process {
    fn wait_for(&self, timeout: u32) -> io::Result<Option<ExitStatus>> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), timeout) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                self.job.terminate()?;
                Ok(Some(ExitStatus::with_exit_code(code)))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
impl Child for Process {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_for(0)
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        // Terminals starts the output reader before scheduling this wait. Even
        // shell startup output is therefore drained, and earlier setup failures
        // can drop a never-started process without blocking ClosePseudoConsole.
        if let Some(thread) = self.thread.take() {
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
        }
        self.wait_for(INFINITE)?
            .ok_or_else(|| io::Error::other("PTY wait returned without exit"))
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
    fn as_raw_handle(&self) -> Option<RawHandle> {
        Some(self.handle.as_raw_handle())
    }
}

fn coord(size: PtySize) -> COORD {
    COORD {
        X: size.cols as i16,
        Y: size.rows as i16,
    }
}
fn hresult(result: i32) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::from_raw_os_error(result))
    } else {
        Ok(())
    }
}
fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut result: Vec<_> = value.encode_wide().collect();
    if result.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
    }
    result.push(0);
    Ok(result)
}
fn pipe() -> io::Result<(File, File)> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: output pointers are valid; null attributes disable inheritance.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe returned two distinct owned handles.
    Ok(unsafe { (File::from_raw_handle(read), File::from_raw_handle(write)) })
}

// Resolve before CreateProcessW: a partial lpApplicationName is completed
// against the current directory. A missing PATH entry must not select a
// workspace-planted shell. See Microsoft CreateProcessW documentation.
fn resolve_shell(shell: &str, path: Option<&OsStr>) -> io::Result<std::path::PathBuf> {
    let named = std::path::Path::new(shell);
    let candidate = if named.is_absolute() || named.components().count() > 1 {
        Some(named.to_path_buf())
    } else {
        path.and_then(|path| {
            std::env::split_paths(path)
                .filter(|dir| !dir.as_os_str().is_empty())
                .find_map(|dir| {
                    let candidate = dir.join(shell);
                    if candidate.is_file() {
                        Some(candidate)
                    } else if candidate.extension().is_none()
                        && candidate.with_extension("exe").is_file()
                    {
                        Some(candidate.with_extension("exe"))
                    } else {
                        None
                    }
                })
        })
    }
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "shell executable not found on PATH",
        )
    })?;
    std::path::absolute(candidate)
}

/// CreateProcessW current directories do not accept `\\?\`-prefixed verbatim
/// paths: cmd.exe treats them as UNC and silently falls back to the Windows
/// directory. Canonicalized drive and UNC paths (checkout resolution in the
/// RPC layer) must be de-verbatimed so terminal sessions actually start in the
/// checkout. Reject every other verbatim namespace instead of reinterpreting
/// a validated device/volume path as a relative path.
fn plain_current_dir(cwd: &str) -> io::Result<String> {
    if cwd.starts_with(r"\\.\") || cwd.starts_with(r"\??\") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "device namespace is not a valid current directory",
        ));
    }
    let Some(rest) = cwd.strip_prefix(r"\\?\") else {
        return Ok(cwd.to_string());
    };

    if rest
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("UNC\\"))
    {
        let share = &rest[4..];
        let mut components = share.split('\\');
        let valid_share = components.next().is_some_and(|server| !server.is_empty())
            && components.next().is_some_and(|name| !name.is_empty());
        if valid_share {
            return Ok(format!(r"\\{share}"));
        }
    } else {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return Ok(rest.to_string());
        }
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "unsupported verbatim current directory",
    ))
}

#[cfg(test)]
mod resolution_tests {
    use super::*;

    #[test]
    fn missing_path_does_not_delegate_shell_search_to_windows() {
        assert_eq!(
            resolve_shell("cmd.exe", None).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            resolve_shell("cmd.exe", Some(OsStr::new("")))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("shell.exe");
        std::fs::write(&exe, b"fixture").unwrap();
        assert_eq!(
            resolve_shell("shell", Some(dir.path().as_os_str())).unwrap(),
            exe
        );
        assert_eq!(resolve_shell(exe.to_str().unwrap(), None).unwrap(), exe);
    }

    #[test]
    fn plain_current_dir_strips_verbatim_prefixes() {
        assert_eq!(
            plain_current_dir(r"\\?\C:\work\repo").unwrap(),
            r"C:\work\repo"
        );
        assert_eq!(
            plain_current_dir(r"\\?\UNC\server\share\repo").unwrap(),
            r"\\server\share\repo"
        );
        assert_eq!(
            plain_current_dir(r"\\?\unc\server\share\repo").unwrap(),
            r"\\server\share\repo"
        );
        assert_eq!(plain_current_dir(r"C:\work\repo").unwrap(), r"C:\work\repo");
        assert_eq!(
            plain_current_dir(r"\\server\share\repo").unwrap(),
            r"\\server\share\repo"
        );
    }

    #[test]
    fn plain_current_dir_rejects_other_verbatim_namespaces() {
        for cwd in [
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\repo",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\repo",
            r"\\?\UNC\server",
            r"\\?\UNC\\share\repo",
            r"\\?\relative\repo",
            r"\\.\C:\repo",
            r"\??\C:\repo",
        ] {
            assert_eq!(
                plain_current_dir(cwd).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "accepted {cwd}"
            );
        }
    }
}

pub(super) type Opened = (
    Box<dyn MasterPty + Send>,
    Box<dyn Child + Send + Sync>,
    Arc<Job>,
);

/// Everything `CreateProcessW` is given besides the console and the job.
struct Prepared {
    /// The resolved executable, for errors.
    program: String,
    executable: Vec<u16>,
    command: Vec<u16>,
    cwd: Vec<u16>,
    environment: Vec<u16>,
    size: PtySize,
}

/// How the shell gets into its job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Membership {
    /// As part of creating it (`PROC_THREAD_ATTRIBUTE_JOB_LIST`), even if the
    /// engine dies before `CreateProcessW` returns.
    AtCreation,
    /// Created suspended, then assigned before it runs. The engine dying
    /// between the two leaves a process that never ran an instruction.
    BeforeRunning,
}

/// Open one shell. Every step that fails says which one it was.
pub(super) fn open(
    launch: &ShellLaunch,
    cwd: &str,
    size: PtySize,
    overrides: &std::collections::HashMap<String, String>,
) -> Result<Opened, Failure> {
    let prepared = prepare(launch, cwd, size, overrides)?;
    let refused = match start(&prepared, Membership::AtCreation) {
        Err(failure) if failure.may_join_job_later() => failure,
        result => return result,
    };
    match start(&prepared, Membership::BeforeRunning) {
        Ok(opened) => {
            tracing::warn!(
                program = %prepared.program,
                error = %refused.error,
                "Windows refused the job list; the shell was put in its job before it ran"
            );
            Ok(opened)
        }
        // Refused either way: it was never about the job list.
        Err(failure) if failure.step == Step::Start => Err(refused),
        Err(failure) => Err(failure),
    }
}

fn prepare(
    launch: &ShellLaunch,
    cwd: &str,
    size: PtySize,
    overrides: &std::collections::HashMap<String, String>,
) -> Result<Prepared, Failure> {
    // Only an executable name is accepted, matching Terminals::open_with_shell.
    // Quotes cannot occur in a Windows file name; reject instead of interpreting.
    let shell = launch.program.as_str();
    let failed = |step| move |error| Failure::new(step, shell, error);
    if shell.contains('"') {
        return Err(failed(Step::FindShell)(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid shell executable name",
        )));
    }
    // Retain portable-pty's registry-refreshed Windows environment, including
    // PATH updates made after Halterio started.
    let builder = CommandBuilder::new(shell);
    let executable =
        resolve_shell(shell, builder.get_env("PATH")).map_err(failed(Step::FindShell))?;
    let program = executable.to_string_lossy().into_owned();
    let failed = |error| Failure::new(Step::Prepare, &program, error);
    let cwd = plain_current_dir(cwd).map_err(failed)?;
    // Arguments (`-NoLogo`, `--cd <cwd>`) are quoted for CommandLineToArgvW.
    let executable_name = executable
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "shell path is not Unicode"))
        .map_err(failed)?;
    let command = wide(OsStr::new(&launch.command_line(executable_name, &cwd))).map_err(failed)?;
    let executable = wide(executable.as_os_str()).map_err(failed)?;
    let cwd = wide(OsStr::new(&cwd)).map_err(failed)?;
    let environment = environment_block(&builder, overrides);
    Ok(Prepared {
        program,
        executable,
        command,
        cwd,
        environment,
        size,
    })
}

fn environment_block(
    builder: &CommandBuilder,
    overrides: &std::collections::HashMap<String, String>,
) -> Vec<u16> {
    let mut environment = std::collections::BTreeMap::new();
    let env_key = |key: &OsStr| -> OsString {
        key.to_str()
            .map(|key| key.to_lowercase().into())
            .unwrap_or_else(|| key.to_owned())
    };
    for (key, value) in std::env::vars_os() {
        let value = builder.get_env(&key).unwrap_or(&value).to_owned();
        environment.insert(env_key(&key), (key, value));
    }
    for (key, value) in builder.iter_full_env_as_str() {
        environment.insert(env_key(OsStr::new(key)), (key.into(), value.into()));
    }
    for (key, value) in [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "Halterio"),
    ] {
        environment.insert(env_key(OsStr::new(key)), (key.into(), value.into()));
    }
    for (key, value) in overrides {
        environment.insert(
            env_key(OsStr::new(key)),
            (key.as_str().into(), value.as_str().into()),
        );
    }
    let mut block = Vec::new();
    for (_, (key, value)) in environment {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Create the shell suspended, in a job and a console of its own; the first
/// wait resumes it. Each attempt gets a new job: Windows can refuse a process
/// for a job that an earlier refused start named.
fn start(prepared: &Prepared, membership: Membership) -> Result<Opened, Failure> {
    let failed = |step| move |error| Failure::new(step, &prepared.program, error);
    let job = Arc::new(Job::new().map_err(failed(Step::Job))?);
    let (input, writer) = pipe().map_err(failed(Step::Pipes))?;
    let (reader, output) = pipe().map_err(failed(Step::Pipes))?;
    let mut console = 0;
    hresult(unsafe {
        CreatePseudoConsole(
            coord(prepared.size),
            input.as_raw_handle(),
            output.as_raw_handle(),
            0,
            &mut console,
        )
    })
    .map_err(failed(Step::Console))?;
    let console = Console(console);
    drop(input);
    drop(output);
    let jobs = [job.as_handle().as_raw_handle()];
    let mut attrs = match membership {
        Membership::AtCreation => Attributes::for_console(&console.0, &jobs),
        Membership::BeforeRunning => Attributes::for_console_alone(&console.0),
    }
    .map_err(failed(Step::Attributes))?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    startup.lpAttributeList = attrs.ptr();
    let mut info = PROCESS_INFORMATION::default();
    // CreateProcessW may write to the command line, so each attempt has its own.
    let mut command = prepared.command.clone();
    // SAFETY: all buffers and the initialized attribute list remain alive through
    // CreateProcessW. Suspension orders the output reader's startup, and with
    // `BeforeRunning` keeps the shell from running outside its job.
    if unsafe {
        CreateProcessW(
            prepared.executable.as_ptr(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            prepared.environment.as_ptr().cast(),
            prepared.cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        // Closing a console can wait for its output to be read; nobody will.
        drop(reader);
        return Err(failed(Step::Start)(error));
    }
    // SAFETY: these two handles are newly owned on successful CreateProcessW.
    let handle = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    if membership == Membership::BeforeRunning
        && let Err(error) = job.adopt(handle.as_handle())
    {
        // It never ran. Not in the job, so ending the job wouldn't end it.
        // SAFETY: the handle is the live, still suspended process.
        unsafe { TerminateProcess(handle.as_raw_handle(), 1) };
        drop(reader);
        return Err(failed(Step::JoinJob)(error));
    }
    let child = Process {
        handle,
        thread: Some(thread),
        pid: info.dwProcessId,
        job: job.clone(),
    };
    drop(attrs); // Process creation has finished borrowing the console and job list.
    Ok((
        Box::new(Master {
            console,
            reader,
            writer: Mutex::new(Some(writer)),
            size: Mutex::new(prepared.size),
        }),
        Box::new(child),
        job,
    ))
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use crate::terminal_shell::{ShellArg, ShellLaunch};
    use crate::terminals::shell_start::open_first;

    const WAIT: Duration = Duration::from_secs(20);

    fn size() -> PtySize {
        PtySize {
            cols: 200,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    fn system(relative: &str) -> String {
        format!(
            r"{}\System32\{relative}",
            std::env::var("SystemRoot").unwrap()
        )
    }

    /// A copy of `cmd.exe` named `name` that nobody may run: `CreateProcessW`
    /// answers "Access is denied", as it does for PowerShell from the Store.
    fn refused_program(dir: &Path, name: &str) -> String {
        let program = dir.join(name);
        std::fs::copy(system("cmd.exe"), &program).unwrap();
        let status = std::process::Command::new(system("icacls.exe"))
            .arg(&program)
            .args(["/deny", "*S-1-1-0:(X)"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "icacls: {status}");
        program.to_str().unwrap().to_owned()
    }

    /// Read a terminal to its end, on a thread as `terminals.rs` does.
    fn output(master: &dyn MasterPty) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let mut reader = master.try_clone_reader().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(read) = reader.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                // Keep reading after the test stopped looking: closing the
                // console waits for its output to be read.
                let _ = tx.send(chunk[..read].to_vec());
            }
        });
        rx
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Both ways into the job hold what the shell starts, and ending the job
    /// ends it.
    #[test]
    fn a_shell_and_what_it_starts_are_in_the_job_either_way() {
        let dir = tempfile::tempdir().unwrap();
        let launch = ShellLaunch {
            program: system("cmd.exe"),
            args: vec![
                ShellArg::Text("/d".into()),
                ShellArg::Text("/c".into()),
                ShellArg::Raw("ping -n 120 127.0.0.1".into()),
            ],
        };
        let cwd = dir.path().to_str().unwrap();
        let prepared = prepare(&launch, cwd, size(), &HashMap::new()).unwrap();
        for membership in [Membership::AtCreation, Membership::BeforeRunning] {
            let (master, mut child, job) = start(&prepared, membership).unwrap();
            let _output = output(&*master);
            // In the job before its first instruction.
            assert_eq!(job.active_processes().unwrap(), 1, "{membership:?}");
            let waiter = std::thread::spawn(move || child.wait());
            wait_until("ping never joined the job", || {
                job.active_processes().unwrap() >= 2
            });
            job.terminate().unwrap();
            wait_until("the job kept a process", || {
                job.active_processes().unwrap() == 0
            });
            waiter.join().unwrap().unwrap();
        }
    }

    #[test]
    fn a_refused_program_names_itself_and_the_step() {
        let dir = tempfile::tempdir().unwrap();
        let program = refused_program(dir.path(), "shell.exe");
        let cwd = dir.path().to_str().unwrap();
        let mut failures = Vec::new();
        let message = open_first(&ShellLaunch::program(&program), Vec::new, false, |launch| {
            open(launch, cwd, size(), &HashMap::new()).inspect_err(|failure| {
                failures.push((failure.step, failure.error.raw_os_error()));
            })
        })
        .err()
        .expect("nobody may run it");
        assert_eq!(failures, [(Step::Start, Some(5))]);
        assert!(
            message.starts_with("Windows refused to start "),
            "{message}"
        );
        assert!(message.contains("shell.exe (access denied)"), "{message}");
    }

    /// PowerShell 7 that Windows refuses opens Windows PowerShell, which says
    /// so on the screen and runs the same command.
    #[test]
    fn a_refused_powershell_7_opens_windows_powershell_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let args = ["-NoLogo", "-NoProfile", "-Command", "'ran it ' + (20 + 22)"]
            .map(|arg| ShellArg::Text(arg.into()));
        let asked = ShellLaunch {
            program: refused_program(dir.path(), "pwsh.exe"),
            args: args.to_vec(),
        };
        let powershell = ShellLaunch {
            program: system(r"WindowsPowerShell\v1.0\powershell.exe"),
            args: args.to_vec(),
        };
        let cwd = dir.path().to_str().unwrap();
        let ((master, mut child, _job), program) = open_first(
            &asked,
            || vec![powershell.clone()],
            true,
            |launch| open(launch, cwd, size(), &HashMap::new()),
        )
        .unwrap();
        assert_eq!(program, powershell.program);
        let rx = output(&*master);
        let waiter = std::thread::spawn(move || child.wait());
        let mut text = String::new();
        let deadline = Instant::now() + WAIT;
        while !text.contains("ran it 42") {
            let left = deadline.saturating_duration_since(Instant::now());
            let chunk = rx.recv_timeout(left).unwrap_or_else(|_| panic!("{text:?}"));
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
        assert!(
            text.contains("PowerShell 7 could not start here"),
            "{text:?}"
        );
        assert!(text.contains("this is Windows PowerShell"), "{text:?}");
        assert!(waiter.join().unwrap().unwrap().success());
    }

    /// The case DAN-117 is most likely about, where the machine has it:
    /// PowerShell 7 from the Microsoft Store, another copy of it running.
    /// `cargo test -p halterio-engine --lib store_powershell -- --ignored`
    #[test]
    #[ignore = "needs PowerShell 7 from the Microsoft Store"]
    fn a_store_powershell_opens_a_terminal_while_another_runs() {
        use crate::terminal_shell::{WindowsShells, is_store_program};
        let alias = format!(
            r"{}\Microsoft\WindowsApps\pwsh.exe",
            std::env::var("LOCALAPPDATA").unwrap()
        );
        assert!(is_store_program(&alias) && std::fs::symlink_metadata(&alias).is_ok());
        let mut other = std::process::Command::new(&alias)
            .args(["-NoProfile", "-Command", "Start-Sleep 60"])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let asked = ShellLaunch {
            program: alias,
            args: vec![ShellArg::Text("-NoLogo".into())],
        };
        let direct = open(&asked, cwd, size(), &HashMap::new());
        let opened = open_first(
            &asked,
            || WindowsShells::detect().fallbacks(&asked, true),
            false,
            |launch| open(launch, cwd, size(), &HashMap::new()),
        );
        let _ = other.kill();
        let _ = other.wait();
        let failure = direct
            .err()
            .expect("Windows took the Store shell into the job");
        eprintln!("{failure:?}");
        assert_eq!(failure.step, Step::Start);
        let (_, program) = opened.unwrap();
        assert!(!is_store_program(&program), "{program}");
    }
}
