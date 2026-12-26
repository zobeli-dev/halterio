//! Memory and CPU of this engine and of the processes it started, for
//! Settings → About → Performance (plan item Q2) and the diagnostics the app
//! copies for a bug report.
//!
//! The counters are Q1's ([performance-budget.md], `scripts/macos-resource-stat.c`):
//! on macOS `proc_pid_rusage`'s physical footprint (what Activity Monitor
//! shows as Memory; it counts compressed memory, which resident size misses)
//! and Mach CPU time; on Linux `/proc` resident size and clock ticks; on
//! Windows the private working set (what Task Manager shows as Memory) and
//! `GetProcessTimes`. Other platforms report nothing yet.
//!
//! A report holds cumulative counters only. The engine keeps no state
//! between calls, so a caller turns two reports into CPU rates, and an idle
//! engine pays nothing for a page nobody has open.
//!
//! [performance-budget.md]: ../../../docs/performance-budget.md

use halterio_proto::HarnessId;
use halterio_rpc::{RpcError, RpcReply};
use serde::{Deserialize, Serialize};

/// One process's cumulative counters at one moment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessSample {
    pub pid: u32,
    /// When the process started, in a platform clock: tells it apart from a
    /// later process that reuses its pid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    /// User + system CPU time since the process started, in nanoseconds.
    pub cpu_ns: u64,
    /// Physical footprint on macOS, resident size on Linux, private working
    /// set on Windows ([`MemoryKind`]).
    pub memory_bytes: u64,
}

/// A process the engine started, with everything it started in turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildTree {
    pub pid: u32,
    /// The executable's name, or the script an interpreter runs
    /// (`node …/codex.js` is `codex.js`).
    pub name: String,
    /// The agent CLI this is, when its name says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    /// The child first, then its descendants.
    pub processes: Vec<ProcessSample>,
}

/// What [`ProcessSample::memory_bytes`] measures on this platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryKind {
    /// macOS physical footprint, the budget's measure.
    Footprint,
    /// Resident set size (Linux).
    Resident,
    /// Private working set (Windows), Task Manager's Memory column. Windows
    /// builds without that counter report the working set.
    PrivateWorkingSet,
    /// No sampler on this platform.
    Unavailable,
}

pub const MEMORY_KIND: MemoryKind = if cfg!(target_os = "macos") {
    MemoryKind::Footprint
} else if cfg!(target_os = "linux") {
    MemoryKind::Resident
} else if cfg!(windows) {
    MemoryKind::PrivateWorkingSet
} else {
    MemoryKind::Unavailable
};

/// The `ProcessUsage` reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    pub memory: MemoryKind,
    /// This engine process; `None` where the platform has no sampler.
    #[serde(default)]
    pub engine: Option<ProcessSample>,
    /// The engine's direct children (agent CLIs, terminal shells, tool
    /// servers), each with its descendants. Empty unless asked for.
    #[serde(default)]
    pub children: Vec<ChildTree>,
}

/// Counters for `pid`, if it exists and this platform can read them.
pub fn sample(pid: u32) -> Option<ProcessSample> {
    platform::sample(pid)
}

/// Counters for the calling process.
pub fn sample_self() -> Option<ProcessSample> {
    sample(std::process::id())
}

/// This engine's counters and, with `children`, every process tree it
/// started. Walking the process table costs a few milliseconds, so the
/// low-rate budget check leaves it out.
pub fn report(children: bool) -> UsageReport {
    let me = std::process::id();
    UsageReport {
        memory: MEMORY_KIND,
        engine: sample(me),
        children: if children {
            child_trees(me, &platform::table())
        } else {
            Vec::new()
        },
    }
}

/// `ProcessUsage` for the engine's RPC services: `{"children": bool}`.
pub async fn handle(params: serde_json::Value) -> Result<RpcReply, RpcError> {
    let children = params
        .get("children")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let report = tokio::task::spawn_blocking(move || report(children))
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    RpcReply::value(&report)
}

/// One process-table row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    pid: u32,
    ppid: u32,
}

fn child_trees(root: u32, table: &[Entry]) -> Vec<ChildTree> {
    table
        .iter()
        .filter(|entry| entry.ppid == root && entry.pid != root)
        .filter_map(|child| {
            let processes: Vec<ProcessSample> = std::iter::once(child.pid)
                .chain(descendants(child.pid, table))
                .filter_map(sample)
                .collect();
            // The child itself exited between the table and its sample.
            if processes.first()?.pid != child.pid {
                return None;
            }
            let name = display_name(&platform::executable(child.pid), || {
                platform::args(child.pid)
            });
            let harness = harness_of(&name);
            Some(ChildTree {
                pid: child.pid,
                name,
                harness,
                processes,
            })
        })
        .collect()
}

fn descendants(root: u32, table: &[Entry]) -> Vec<u32> {
    let mut found = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for entry in table {
            if entry.ppid == parent && entry.pid > 1 && !found.contains(&entry.pid) {
                found.push(entry.pid);
                frontier.push(entry.pid);
            }
        }
    }
    found
}

/// Interpreters whose script names the process better than they do.
fn is_interpreter(name: &str) -> bool {
    matches!(name, "node" | "bun" | "deno" | "ruby")
        || name == "python"
        || name
            .strip_prefix("python")
            .is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// `executable` (a path or a bare name), or for an interpreter the first
/// argument after it that isn't a flag. `args` includes argv\[0\].
fn display_name(executable: &str, args: impl FnOnce() -> Vec<String>) -> String {
    let base = basename(executable);
    // Windows names are case-insensitive: `NODE.EXE` is node.
    if !is_interpreter(&exe_stem(base).to_ascii_lowercase()) {
        return base.to_string();
    }
    args()
        .iter()
        .skip(1)
        .find(|arg| !arg.starts_with('-'))
        .map(|script| basename(script).to_string())
        .unwrap_or_else(|| base.to_string())
}

/// `name` without a Windows `.exe` extension, in any case.
fn exe_stem(name: &str) -> &str {
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe") => {
            &name[..at]
        }
        _ => name,
    }
}

/// Windows records a parent's pid, which a later process can reuse: a
/// process created before the one its pid names isn't that one's child.
/// `created` holds the creation times the platform could read.
#[cfg_attr(not(windows), allow(dead_code))]
fn drop_reused_parents(table: &mut [Entry], created: &std::collections::HashMap<u32, u64>) {
    for entry in table.iter_mut() {
        if let (Some(child), Some(parent)) = (created.get(&entry.pid), created.get(&entry.ppid))
            && parent > child
        {
            entry.ppid = 0;
        }
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The agent CLI a child is, by the executable names the installers use
/// (`halterio_harness::install`), with a script's extension dropped.
fn harness_of(name: &str) -> Option<HarnessId> {
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".js"))
        .or_else(|| name.strip_suffix(".mjs"))
        .or_else(|| name.strip_suffix(".cjs"))
        .unwrap_or(name);
    Some(match stem {
        "claude" => HarnessId::ClaudeCode,
        "codex" => HarnessId::Codex,
        "cursor-agent" => HarnessId::Cursor,
        "devin" => HarnessId::Devin,
        "grok" => HarnessId::Grok,
        "hermes" => HarnessId::Hermes,
        "pi" => HarnessId::Pi,
        "opencode" => HarnessId::Opencode,
        // `agy` is the CLI a user installs; Halterio's managed copy keeps
        // Google's file name.
        "agy" | "antigravity" | "agy_acp_server" => HarnessId::Antigravity,
        "copilot" => HarnessId::Copilot,
        "omp" => HarnessId::OhMyPi,
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Entry, ProcessSample};

    pub(super) fn sample(pid: u32) -> Option<ProcessSample> {
        // SAFETY: rusage_info_v4 is plain data; proc_pid_rusage fills it for
        // the V4 flavor and reports failure without touching it otherwise.
        let usage = unsafe {
            let mut usage: libc::rusage_info_v4 = std::mem::zeroed();
            let rc = libc::proc_pid_rusage(
                pid as libc::c_int,
                libc::RUSAGE_INFO_V4,
                (&mut usage as *mut libc::rusage_info_v4).cast(),
            );
            (rc == 0).then_some(usage)?
        };
        let (numer, denom) = timebase();
        let ticks = usage.ri_user_time.saturating_add(usage.ri_system_time);
        Some(ProcessSample {
            pid,
            start: Some(usage.ri_proc_start_abstime),
            cpu_ns: (ticks as u128 * numer as u128 / denom.max(1) as u128) as u64,
            memory_bytes: usage.ri_phys_footprint,
        })
    }

    /// Mach ticks to nanoseconds: 1/1 on Intel, 125/3 on Apple silicon.
    /// libc marks the Mach bindings deprecated in favor of `mach2`, which
    /// this workspace doesn't use for one call.
    #[allow(deprecated)]
    fn timebase() -> (u32, u32) {
        static TIMEBASE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
        *TIMEBASE.get_or_init(|| {
            let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
            // SAFETY: writes the two fields of `info`.
            let rc = unsafe { libc::mach_timebase_info(&mut info) };
            if rc == 0 && info.denom != 0 {
                (info.numer, info.denom)
            } else {
                (1, 1)
            }
        })
    }

    pub(super) fn table() -> Vec<Entry> {
        // SAFETY: a null buffer asks only for the current pid count.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        // Headroom for processes started between the two calls.
        let mut pids = vec![0 as libc::pid_t; count as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `bytes` is the buffer's true size.
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if filled <= 0 {
            return Vec::new();
        }
        pids.truncate((filled as usize).min(pids.len()));
        pids.into_iter()
            .filter(|&pid| pid > 0)
            .filter_map(|pid| {
                // SAFETY: proc_bsdinfo is plain data; proc_pidinfo writes at
                // most `size` bytes and reports how many.
                let info = unsafe {
                    let mut info: libc::proc_bsdinfo = std::mem::zeroed();
                    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
                    let written = libc::proc_pidinfo(
                        pid,
                        libc::PROC_PIDTBSDINFO,
                        0,
                        (&mut info as *mut libc::proc_bsdinfo).cast(),
                        size,
                    );
                    (written == size).then_some(info)?
                };
                Some(Entry {
                    pid: pid as u32,
                    ppid: info.pbi_ppid,
                })
            })
            .collect()
    }

    pub(super) fn executable(pid: u32) -> String {
        let mut buf = vec![0u8; 4 * libc::MAXPATHLEN as usize];
        // SAFETY: `buf`'s length is passed as its size.
        let len = unsafe {
            libc::proc_pidpath(
                pid as libc::c_int,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
            )
        };
        if len <= 0 {
            return String::new();
        }
        buf.truncate(len as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// argv from `KERN_PROCARGS2`: argc, the executable path, padding, then
    /// argc NUL-terminated arguments.
    pub(super) fn args(pid: u32) -> Vec<String> {
        let mut argmax: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        // SAFETY: reads one c_int into `argmax`.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&mut argmax as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || argmax <= 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; argmax as usize];
        let mut size = buf.len();
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        // SAFETY: `size` is the buffer's length; the kernel writes at most that.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return Vec::new();
        }
        buf.truncate(size);
        super::parse_procargs2(&buf)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Entry, ProcessSample};

    pub(super) fn sample(pid: u32) -> Option<ProcessSample> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields = super::stat_fields(&stat)?;
        let ticks = fields.utime.saturating_add(fields.stime);
        let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        Some(ProcessSample {
            pid,
            start: Some(fields.start),
            cpu_ns: ticks.saturating_mul(1_000_000_000) / clock_ticks(),
            memory_bytes: resident_pages.saturating_mul(page_size()),
        })
    }

    fn clock_ticks() -> u64 {
        // SAFETY: sysconf only reads a configuration value.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if ticks > 0 { ticks as u64 } else { 100 }
    }

    fn page_size() -> u64 {
        // SAFETY: sysconf only reads a configuration value.
        let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if size > 0 { size as u64 } else { 4096 }
    }

    pub(super) fn table() -> Vec<Entry> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                Some(Entry {
                    pid,
                    ppid: super::stat_fields(&stat)?.ppid,
                })
            })
            .collect()
    }

    pub(super) fn executable(pid: u32) -> String {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .map(|path| path.to_string_lossy().into_owned())
            .or_else(|_| {
                std::fs::read_to_string(format!("/proc/{pid}/comm"))
                    .map(|comm| comm.trim_end().to_string())
            })
            .unwrap_or_default()
    }

    pub(super) fn args(pid: u32) -> Vec<String> {
        std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|raw| {
                raw.split(|&b| b == 0)
                    .filter(|arg| !arg.is_empty())
                    .map(|arg| String::from_utf8_lossy(arg).into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(windows)]
mod platform {
    use std::collections::HashMap;

    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    use super::{Entry, ProcessSample};

    /// An open process handle, closed on drop.
    struct Process(HANDLE);

    impl Process {
        fn open(pid: u32) -> Option<Self> {
            // SAFETY: plain call; a null handle means no access or no process.
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            (!handle.is_null()).then_some(Self(handle))
        }

        /// Creation time and user + kernel CPU time, both in 100 ns units.
        fn times(&self) -> Option<(u64, u64)> {
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            // SAFETY: four FILETIMEs to write into.
            let ok = unsafe {
                GetProcessTimes(self.0, &mut created, &mut exited, &mut kernel, &mut user)
            };
            (ok != 0).then(|| (ticks(created), ticks(kernel).saturating_add(ticks(user))))
        }

        fn memory(&self) -> Option<u64> {
            // SAFETY: the counters are plain data; `cb` is each struct's size.
            unsafe {
                let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
                counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
                let ok = GetProcessMemoryInfo(
                    self.0,
                    (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
                    counters.cb,
                );
                if ok != 0 && counters.PrivateWorkingSetSize > 0 {
                    return Some(counters.PrivateWorkingSetSize as u64);
                }
                // Builds before the private working set counter.
                let mut basic: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                basic.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                let ok = GetProcessMemoryInfo(self.0, &mut basic, basic.cb);
                (ok != 0).then_some(basic.WorkingSetSize as u64)
            }
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub(super) fn sample(pid: u32) -> Option<ProcessSample> {
        let process = Process::open(pid)?;
        let (created, cpu) = process.times()?;
        Some(ProcessSample {
            pid,
            start: Some(created),
            cpu_ns: cpu.saturating_mul(100),
            memory_bytes: process.memory()?,
        })
    }

    pub(super) fn table() -> Vec<Entry> {
        // SAFETY: a snapshot handle, closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Vec::new();
        }
        let mut table = Vec::new();
        // SAFETY: PROCESSENTRY32W is plain data with its size in dwSize.
        unsafe {
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                table.push(Entry {
                    pid: entry.th32ProcessID,
                    ppid: entry.th32ParentProcessID,
                });
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        let created: HashMap<u32, u64> = table
            .iter()
            .filter_map(|entry| {
                let (created, _) = Process::open(entry.pid)?.times()?;
                Some((entry.pid, created))
            })
            .collect();
        super::drop_reused_parents(&mut table, &created);
        table
    }

    pub(super) fn executable(pid: u32) -> String {
        let Some(process) = Process::open(pid) else {
            return String::new();
        };
        let mut buf = vec![0u16; 32 * 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `len` is the buffer's size in characters.
        let ok = unsafe {
            QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        if ok == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    /// argv from the process's command line, split the way the C runtime
    /// splits it.
    pub(super) fn args(pid: u32) -> Vec<String> {
        let Some(process) = Process::open(pid) else {
            return Vec::new();
        };
        // A UNICODE_STRING followed by its text; u64s keep it aligned.
        let mut buf = vec![0u64; 1024];
        let mut needed = 0u32;
        for _ in 0..2 {
            // SAFETY: the length passed is the buffer's size in bytes.
            let status = unsafe {
                NtQueryInformationProcess(
                    process.0,
                    ProcessCommandLineInformation,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    &mut needed,
                )
            };
            if status >= 0 {
                // SAFETY: on success the buffer starts with a UNICODE_STRING
                // whose text lies inside the buffer.
                let line: Vec<u16> = unsafe {
                    let text = &*(buf.as_ptr() as *const UNICODE_STRING);
                    if text.Buffer.is_null() || text.Length == 0 {
                        return Vec::new();
                    }
                    std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2).to_vec()
                };
                return split_command_line(&line);
            }
            if (needed as usize) <= buf.len() * 8 {
                break;
            }
            buf = vec![0u64; (needed as usize).div_ceil(8)];
        }
        Vec::new()
    }

    fn split_command_line(line: &[u16]) -> Vec<String> {
        let line: Vec<u16> = line.iter().copied().chain(std::iter::once(0)).collect();
        let mut count = 0i32;
        // SAFETY: `line` is NUL-terminated; the returned block is one
        // allocation, freed with LocalFree.
        unsafe {
            let argv = CommandLineToArgvW(line.as_ptr(), &mut count);
            if argv.is_null() {
                return Vec::new();
            }
            let args = (0..count.max(0) as usize)
                .map(|index| {
                    let arg = *argv.add(index);
                    let len = (0..).take_while(|&at| *arg.add(at) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(arg, len))
                })
                .collect();
            LocalFree(argv.cast());
            args
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::{Entry, ProcessSample};

    pub(super) fn sample(_pid: u32) -> Option<ProcessSample> {
        None
    }

    pub(super) fn table() -> Vec<Entry> {
        Vec::new()
    }

    pub(super) fn executable(_pid: u32) -> String {
        String::new()
    }

    pub(super) fn args(_pid: u32) -> Vec<String> {
        Vec::new()
    }
}

/// The `/proc/<pid>/stat` fields this module reads.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
struct StatFields {
    ppid: u32,
    utime: u64,
    stime: u64,
    start: u64,
}

/// Fields 4, 14, 15 and 22 of a stat line, counted after the parenthesized
/// command name (which may itself hold spaces and parentheses).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn stat_fields(stat: &str) -> Option<StatFields> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some(StatFields {
        ppid: fields.get(1)?.parse().ok()?,
        utime: fields.get(11)?.parse().ok()?,
        stime: fields.get(12)?.parse().ok()?,
        start: fields.get(19)?.parse().ok()?,
    })
}

/// argv from a `KERN_PROCARGS2` buffer (macOS).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs2(buf: &[u8]) -> Vec<String> {
    let Some(argc) = buf
        .get(..4)
        .map(|n| i32::from_ne_bytes([n[0], n[1], n[2], n[3]]))
    else {
        return Vec::new();
    };
    let rest = &buf[4..];
    // The executable path, then NUL padding up to argv[0].
    let Some(path_end) = rest.iter().position(|&b| b == 0) else {
        return Vec::new();
    };
    let rest = &rest[path_end..];
    let Some(args_start) = rest.iter().position(|&b| b != 0) else {
        return Vec::new();
    };
    rest[args_start..]
        .split(|&b| b == 0)
        .take(argc.max(0) as usize)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_reads_past_a_name_with_spaces_and_parentheses() {
        let line = "4242 (my (odd) name) S 17 4242 4242 0 -1 4194560 120 0 0 0 \
                    250 75 0 0 20 0 3 0 987654 123456789 2048 18446744073709551615";
        assert_eq!(
            stat_fields(line),
            Some(StatFields {
                ppid: 17,
                utime: 250,
                stime: 75,
                start: 987654,
            })
        );
        assert_eq!(stat_fields("garbage"), None);
    }

    #[test]
    fn procargs2_skips_the_path_and_its_padding() {
        let mut buf = 3i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/usr/local/bin/node\0\0\0\0");
        buf.extend_from_slice(b"node\0/opt/codex/bin/codex.js\0--yolo\0PATH=/usr/bin\0");
        assert_eq!(
            parse_procargs2(&buf),
            ["node", "/opt/codex/bin/codex.js", "--yolo"]
        );
        assert!(parse_procargs2(&[1, 0]).is_empty());
    }

    #[test]
    fn interpreters_are_named_by_their_script() {
        let none = || -> Vec<String> { panic!("a native executable needs no argv") };
        assert_eq!(display_name("/Users/me/.local/bin/claude", none), "claude");
        let args = || {
            vec![
                "node".into(),
                "--no-warnings".into(),
                "/x/bin/codex.js".into(),
            ]
        };
        assert_eq!(display_name("/opt/homebrew/bin/node", args), "codex.js");
        let args = || vec!["python3".into(), "/repo/scripts/replay-claude.py".into()];
        assert_eq!(
            display_name("/usr/bin/python3.12", args),
            "replay-claude.py"
        );
        assert_eq!(display_name("/usr/bin/node", Vec::new), "node");
        assert_eq!(display_name("", Vec::new), "");
    }

    #[test]
    fn windows_executables_are_named_like_elsewhere() {
        let args = || vec!["node.exe".into(), r"C:\npm\codex\bin\codex.js".into()];
        assert_eq!(display_name(r"C:\Program Files\nodejs\NODE.EXE", args), "codex.js");
        assert_eq!(display_name(r"C:\Users\me\.local\bin\claude.exe", Vec::new), "claude.exe");
        assert_eq!(exe_stem("PING.EXE"), "PING");
        assert_eq!(exe_stem("exe"), "exe");
        assert_eq!(exe_stem("é.exe"), "é");
    }

    #[test]
    fn a_reused_parent_pid_is_not_a_parent() {
        let mut table = [
            Entry { pid: 10, ppid: 1 },
            // Started after 10: its child.
            Entry { pid: 20, ppid: 10 },
            // Started before 10: its parent was an earlier process with pid 10.
            Entry { pid: 30, ppid: 10 },
            // Unknown times keep their parent.
            Entry { pid: 40, ppid: 10 },
        ];
        let created = std::collections::HashMap::from([(10, 500), (20, 600), (30, 400)]);
        drop_reused_parents(&mut table, &created);
        assert_eq!(table.map(|entry| entry.ppid), [1, 10, 0, 10]);
    }

    #[test]
    fn agent_clis_are_recognized_by_name() {
        assert_eq!(harness_of("claude"), Some(HarnessId::ClaudeCode));
        assert_eq!(harness_of("codex.js"), Some(HarnessId::Codex));
        assert_eq!(harness_of("codex.exe"), Some(HarnessId::Codex));
        assert_eq!(harness_of("cursor-agent"), Some(HarnessId::Cursor));
        assert_eq!(harness_of("agy_acp_server"), Some(HarnessId::Antigravity));
        assert_eq!(harness_of("agy"), Some(HarnessId::Antigravity));
        assert_eq!(harness_of("copilot"), Some(HarnessId::Copilot));
        assert_eq!(harness_of("omp"), Some(HarnessId::OhMyPi));
        assert_eq!(harness_of("zsh"), None);
        assert_eq!(harness_of("replay-claude.py"), None);
    }

    #[test]
    fn trees_group_descendants_under_the_engines_direct_children() {
        let table = [
            Entry { pid: 10, ppid: 1 },
            Entry { pid: 20, ppid: 10 },
            Entry { pid: 21, ppid: 20 },
            Entry { pid: 22, ppid: 21 },
            Entry { pid: 30, ppid: 10 },
            Entry { pid: 40, ppid: 1 },
        ];
        assert_eq!(descendants(20, &table), [21, 22]);
        assert!(descendants(30, &table).is_empty());
        assert_eq!(descendants(10, &table).len(), 4);
    }

    #[test]
    fn the_wire_shape_is_camel_case() {
        let report = UsageReport {
            memory: MemoryKind::Footprint,
            engine: Some(ProcessSample {
                pid: 7,
                start: None,
                cpu_ns: 5,
                memory_bytes: 9,
            }),
            children: vec![ChildTree {
                pid: 8,
                name: "codex".into(),
                harness: Some(HarnessId::Codex),
                processes: Vec::new(),
            }],
        };
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["memory"], "footprint");
        assert_eq!(value["engine"]["cpuNs"], 5);
        assert_eq!(value["engine"]["memoryBytes"], 9);
        assert_eq!(value["children"][0]["harness"], "codex");
        assert_eq!(
            serde_json::from_value::<UsageReport>(value).unwrap(),
            report
        );
    }

    /// The real sampler, on this machine: the test process itself and a
    /// child it started.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_sampler_reads_this_process_and_its_children() {
        // Burn a little CPU so the counter has moved past zero.
        let mut x = 0u64;
        let until = std::time::Instant::now() + std::time::Duration::from_millis(30);
        while std::time::Instant::now() < until {
            x = x.wrapping_mul(31).wrapping_add(7);
        }
        std::hint::black_box(x);
        let me = sample_self().expect("own counters");
        assert_eq!(me.pid, std::process::id());
        assert!(me.cpu_ns > 0, "{me:?}");
        assert!(me.memory_bytes > 1024 * 1024, "{me:?}");
        assert!(me.start.is_some());

        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let pid = child.id();
        // Wait for the exec to land so the child reads as `sleep`, not as a
        // fork of this test binary.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let tree = loop {
            let report = report(true);
            let found = report.children.into_iter().find(|tree| tree.pid == pid);
            if let Some(tree) = found.filter(|tree| tree.name == "sleep") {
                break tree;
            }
            assert!(std::time::Instant::now() < deadline, "no `sleep` child");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        child.kill().ok();
        child.wait().ok();
        assert_eq!(tree.harness, None);
        assert_eq!(tree.processes[0].pid, pid);
        assert!(tree.processes[0].memory_bytes > 0);
        assert!(report(false).children.is_empty());
    }

    /// The Windows sampler, on this machine: the test process and a child.
    #[cfg(windows)]
    #[test]
    fn the_windows_sampler_reads_this_process_and_its_children() {
        let mut x = 0u64;
        let until = std::time::Instant::now() + std::time::Duration::from_millis(30);
        while std::time::Instant::now() < until {
            x = x.wrapping_mul(31).wrapping_add(7);
        }
        std::hint::black_box(x);
        let me = sample_self().expect("own counters");
        assert_eq!(me.pid, std::process::id());
        assert!(me.cpu_ns > 0, "{me:?}");
        assert!(me.memory_bytes > 1024 * 1024, "{me:?}");
        assert!(me.start.is_some());

        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let tree = loop {
            let found = report(true).children.into_iter().find(|tree| tree.pid == pid);
            if let Some(tree) = found {
                break tree;
            }
            assert!(std::time::Instant::now() < deadline, "no `ping` child");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        child.kill().ok();
        child.wait().ok();
        assert!(tree.name.eq_ignore_ascii_case("ping.exe"), "{tree:?}");
        assert_eq!(tree.harness, None);
        assert_eq!(tree.processes[0].pid, pid);
        assert!(tree.processes[0].memory_bytes > 0);
        // A process's own command line comes back split.
        let args = platform::args(pid);
        assert!(args.is_empty() || args.iter().any(|arg| arg == "127.0.0.1"), "{args:?}");
        let mine = platform::args(std::process::id());
        assert!(!mine.is_empty(), "own command line");
        assert!(report(false).children.is_empty());
    }
}
