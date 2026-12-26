//! What a whole computer is doing, for the resource line on its row in
//! Settings → Devices (plan item T16): cores, CPU time and load, memory, free
//! disk where the engine keeps its data, and what Halterio itself (this engine
//! and every process tree it started) uses.
//!
//! `MachineUsage` is the device-addressable sibling of `ProcessUsage`
//! ([`crate::process_usage`]), which stays local: it names no process, path or
//! command line, only totals. Like that one it keeps no state: a reply holds
//! cumulative counters, the caller turns two replies into rates, and nothing
//! runs unless someone has the page open.
//!
//! Linux reads `/proc/stat` and `/proc/meminfo`; macOS asks Mach for CPU
//! ticks and VM pages and `sysctl` for the memory size; Windows uses
//! `GetSystemTimes` and `GlobalMemoryStatusEx`. Free disk is `statvfs` on
//! Unix and `GetDiskFreeSpaceExW` on Windows. A counter the platform can't
//! read is left out.

use std::path::{Path, PathBuf};

use halterio_rpc::{RpcError, RpcReply};
use serde::{Deserialize, Serialize};

use crate::process_usage::{self, MEMORY_KIND, MemoryKind};

/// CPU time of every core together since boot, in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuTimes {
    /// Time not idle (user, nice, system, interrupts).
    pub busy_ns: u64,
    /// Busy plus idle.
    pub total_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTotals {
    pub total_bytes: u64,
    /// What new work can get without swapping: Linux `MemAvailable`, macOS
    /// free + inactive pages, Windows available physical memory.
    pub available_bytes: u64,
}

impl MemoryTotals {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }
}

/// The volume holding the engine's data directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskTotals {
    pub total_bytes: u64,
    /// Free to an unprivileged user.
    pub free_bytes: u64,
}

/// This engine and everything it started, summed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HalterioTotals {
    pub processes: u32,
    /// [`MachineReport::memory_kind`] of each process, added up.
    pub memory_bytes: u64,
    pub cpu_ns: u64,
}

/// The `MachineUsage` reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuTimes>,
    /// 1, 5 and 15 minute load averages (Unix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryTotals>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskTotals>,
    /// What [`HalterioTotals::memory_bytes`] measures.
    pub memory_kind: MemoryKind,
    #[serde(default)]
    pub halterio: HalterioTotals,
}

/// Busy share of all cores between two replies, 0–100. `None` without CPU
/// counters on both sides or when no time passed (or the machine rebooted).
pub fn cpu_percent(before: &MachineReport, after: &MachineReport) -> Option<f64> {
    let (a, b) = (before.cpu?, after.cpu?);
    let total = b.total_ns.checked_sub(a.total_ns)?;
    let busy = b.busy_ns.checked_sub(a.busy_ns)?;
    if total == 0 {
        return None;
    }
    Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

/// Everything at once. Walks the process table (a few milliseconds), so it
/// belongs on the blocking pool.
pub fn report(data_dir: &Path) -> MachineReport {
    let usage = process_usage::report(true);
    let mut halterio = HalterioTotals::default();
    for sample in usage
        .engine
        .iter()
        .chain(usage.children.iter().flat_map(|tree| tree.processes.iter()))
    {
        halterio.processes += 1;
        halterio.memory_bytes = halterio.memory_bytes.saturating_add(sample.memory_bytes);
        halterio.cpu_ns = halterio.cpu_ns.saturating_add(sample.cpu_ns);
    }
    MachineReport {
        cores: std::thread::available_parallelism()
            .ok()
            .map(|n| n.get() as u32),
        cpu: platform::cpu(),
        load: platform::load(),
        memory: platform::memory(),
        disk: platform::disk(data_dir),
        memory_kind: MEMORY_KIND,
        halterio,
    }
}

/// `MachineUsage` for the engine's RPC services. Takes no parameters.
pub async fn handle(data_dir: PathBuf) -> Result<RpcReply, RpcError> {
    let report = tokio::task::spawn_blocking(move || report(&data_dir))
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    RpcReply::value(&report)
}

/// The first `cpu` line of `/proc/stat`, in clock ticks: user, nice, system,
/// idle, iowait, irq, softirq, steal. Guest time is already in user and nice.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if fields.len() < 4 {
        return None;
    }
    let total: u64 = fields.iter().sum();
    // Waiting for I/O is idle time.
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    Some((total.saturating_sub(idle), total))
}

/// `MemTotal` and `MemAvailable` of `/proc/meminfo`, in bytes. Kernels before
/// 3.14 have no `MemAvailable`: free + buffers + page cache stands in.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_meminfo(meminfo: &str) -> Option<MemoryTotals> {
    let field = |name: &str| -> Option<u64> {
        let line = meminfo
            .lines()
            .find(|line| line.split(':').next() == Some(name))?;
        let kib: u64 = line
            .split(':')
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        Some(kib.saturating_mul(1024))
    };
    let total_bytes = field("MemTotal")?;
    let available_bytes = field("MemAvailable").or_else(|| {
        Some(field("MemFree")? + field("Buffers").unwrap_or(0) + field("Cached").unwrap_or(0))
    })?;
    Some(MemoryTotals {
        total_bytes,
        available_bytes: available_bytes.min(total_bytes),
    })
}

#[cfg(unix)]
fn unix_load() -> Option<[f64; 3]> {
    let mut load = [0f64; 3];
    // SAFETY: writes at most three doubles into `load`.
    let filled = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    (filled == 3).then_some(load)
}

#[cfg(unix)]
fn unix_disk(path: &Path) -> Option<DiskTotals> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs is plain data; the call fills it or fails.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then_some(stat)?
    };
    let block = stat.f_frsize as u64;
    Some(DiskTotals {
        total_bytes: (stat.f_blocks as u64).saturating_mul(block),
        free_bytes: (stat.f_bavail as u64).saturating_mul(block),
    })
}

#[cfg(unix)]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
fn clock_ticks() -> u64 {
    // SAFETY: sysconf only reads a configuration value.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if ticks > 0 { ticks as u64 } else { 100 }
}

/// Clock ticks to nanoseconds, in u128: the summed ticks of a many-core
/// machine up for weeks overflow u64 once multiplied by 1e9 (a 32-core
/// server at 100 Hz after about 67 days).
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
fn ticks_to_ns(ticks: u64, per_second: u64) -> u64 {
    let ns = u128::from(ticks) * 1_000_000_000 / u128::from(per_second.max(1));
    u64::try_from(ns).unwrap_or(u64::MAX)
}

/// The data dir, or its nearest parent that exists (a fresh engine may not
/// have made it yet).
fn existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.exists())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{CpuTimes, DiskTotals, MemoryTotals};
    use std::path::Path;

    pub(super) fn cpu() -> Option<CpuTimes> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let (busy, total) = super::parse_proc_stat(&stat)?;
        let ns = |ticks: u64| super::ticks_to_ns(ticks, super::clock_ticks());
        Some(CpuTimes {
            busy_ns: ns(busy),
            total_ns: ns(total),
        })
    }

    pub(super) fn load() -> Option<[f64; 3]> {
        super::unix_load()
    }

    pub(super) fn memory() -> Option<MemoryTotals> {
        super::parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub(super) fn disk(path: &Path) -> Option<DiskTotals> {
        super::unix_disk(super::existing(path)?)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{CpuTimes, DiskTotals, MemoryTotals};
    use std::path::Path;

    /// One send right to the host port for the process's lifetime: each
    /// `mach_host_self` call adds a reference. libc marks the Mach bindings
    /// deprecated in favor of `mach2`, which this workspace doesn't use.
    #[allow(deprecated)]
    fn host() -> libc::mach_port_t {
        static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
        // SAFETY: plain call.
        *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    #[allow(deprecated)]
    pub(super) fn cpu() -> Option<CpuTimes> {
        // SAFETY: host_cpu_load_info is plain data; the count is its size in
        // natural_t units, as HOST_CPU_LOAD_INFO expects.
        let info = unsafe {
            let mut info: libc::host_cpu_load_info = std::mem::zeroed();
            let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
            let rc = libc::host_statistics(
                host(),
                libc::HOST_CPU_LOAD_INFO,
                (&mut info as *mut libc::host_cpu_load_info).cast(),
                &mut count,
            );
            (rc == libc::KERN_SUCCESS).then_some(info)?
        };
        let ticks = |state: libc::c_int| u64::from(info.cpu_ticks[state as usize]);
        let busy = ticks(libc::CPU_STATE_USER)
            + ticks(libc::CPU_STATE_SYSTEM)
            + ticks(libc::CPU_STATE_NICE);
        let total = busy + ticks(libc::CPU_STATE_IDLE);
        let ns = |ticks: u64| super::ticks_to_ns(ticks, super::clock_ticks());
        Some(CpuTimes {
            busy_ns: ns(busy),
            total_ns: ns(total),
        })
    }

    pub(super) fn load() -> Option<[f64; 3]> {
        super::unix_load()
    }

    #[allow(deprecated)]
    pub(super) fn memory() -> Option<MemoryTotals> {
        let mut total: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: reads one u64 into `total`.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut total as *mut u64).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || total == 0 {
            return None;
        }
        // SAFETY: vm_statistics64 is plain data; the count is its size in
        // integer units, as HOST_VM_INFO64 expects.
        let vm = unsafe {
            let mut vm: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let rc = libc::host_statistics64(
                host(),
                libc::HOST_VM_INFO64,
                (&mut vm as *mut libc::vm_statistics64).cast(),
                &mut count,
            );
            (rc == libc::KERN_SUCCESS).then_some(vm)?
        };
        // SAFETY: sysconf only reads a configuration value.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let available =
            (u64::from(vm.free_count) + u64::from(vm.inactive_count)).saturating_mul(page);
        Some(MemoryTotals {
            total_bytes: total,
            available_bytes: available.min(total),
        })
    }

    pub(super) fn disk(path: &Path) -> Option<DiskTotals> {
        super::unix_disk(super::existing(path)?)
    }
}

#[cfg(windows)]
mod platform {
    use super::{CpuTimes, DiskTotals, MemoryTotals};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub(super) fn cpu() -> Option<CpuTimes> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (zero, zero, zero);
        // SAFETY: three FILETIMEs to write into.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        // Kernel time includes idle time; all three are in 100 ns units.
        let total = ticks(kernel).saturating_add(ticks(user));
        let busy = total.saturating_sub(ticks(idle));
        Some(CpuTimes {
            busy_ns: busy.saturating_mul(100),
            total_ns: total.saturating_mul(100),
        })
    }

    pub(super) fn load() -> Option<[f64; 3]> {
        None
    }

    pub(super) fn memory() -> Option<MemoryTotals> {
        // SAFETY: MEMORYSTATUSEX is plain data with its size in dwLength.
        let status = unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut status) != 0).then_some(status)?
        };
        Some(MemoryTotals {
            total_bytes: status.ullTotalPhys,
            available_bytes: status.ullAvailPhys.min(status.ullTotalPhys),
        })
    }

    pub(super) fn disk(path: &Path) -> Option<DiskTotals> {
        let wide: Vec<u16> = super::existing(path)?
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated; three u64s to write into.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) };
        (ok != 0).then_some(DiskTotals {
            total_bytes: total,
            free_bytes: free,
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::{CpuTimes, DiskTotals, MemoryTotals};
    use std::path::Path;

    pub(super) fn cpu() -> Option<CpuTimes> {
        None
    }

    pub(super) fn load() -> Option<[f64; 3]> {
        None
    }

    pub(super) fn memory() -> Option<MemoryTotals> {
        None
    }

    pub(super) fn disk(_path: &Path) -> Option<DiskTotals> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_counts_of_long_running_many_core_machines_do_not_saturate() {
        assert_eq!(ticks_to_ns(250, 100), 2_500_000_000);
        // 64 cores at 100 Hz up for 40 days: past u64 once times 1e9.
        let total: u64 = 64 * 40 * 86_400 * 100;
        let busy = total / 2;
        assert!(u128::from(total) * 1_000_000_000 > u128::from(u64::MAX));
        let (busy, total) = (ticks_to_ns(busy, 100), ticks_to_ns(total, 100));
        assert!(total < u64::MAX && busy * 2 == total, "{busy} {total}");
    }

    const STAT: &str = "cpu  100 20 30 800 50 5 5 0 7 0\n\
                        cpu0 50 10 15 400 25 2 3 0 0 0\n\
                        intr 12345\n";

    #[test]
    fn proc_stat_counts_iowait_as_idle_and_guest_once() {
        // user+nice+system+irq+softirq+steal = 160 busy; idle+iowait = 850.
        assert_eq!(parse_proc_stat(STAT), Some((160, 1010)));
        assert_eq!(
            parse_proc_stat("cpu0 1 2 3 4\n"),
            None,
            "needs the total line"
        );
        assert_eq!(parse_proc_stat("cpu  1 2\n"), None);
        assert_eq!(parse_proc_stat("cpu  1 x 3 4\n"), None);
        // Old kernels stop after idle.
        assert_eq!(parse_proc_stat("cpu  10 0 10 80\n"), Some((20, 100)));
    }

    #[test]
    fn meminfo_prefers_mem_available() {
        let info = "MemTotal:       16000000 kB\nMemFree:         1000000 kB\n\
                    MemAvailable:    9000000 kB\nBuffers:          200000 kB\n\
                    Cached:          3000000 kB\n";
        let memory = parse_meminfo(info).unwrap();
        assert_eq!(memory.total_bytes, 16_000_000 * 1024);
        assert_eq!(memory.available_bytes, 9_000_000 * 1024);
        assert_eq!(memory.used_bytes(), 7_000_000 * 1024);
        // Before MemAvailable: free + buffers + cache.
        let old = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 250 kB\n";
        assert_eq!(parse_meminfo(old).unwrap().available_bytes, 400 * 1024);
        assert_eq!(parse_meminfo("MemFree: 1 kB\n"), None);
    }

    fn with_cpu(busy_ns: u64, total_ns: u64) -> MachineReport {
        MachineReport {
            cores: Some(4),
            cpu: Some(CpuTimes { busy_ns, total_ns }),
            load: None,
            memory: None,
            disk: None,
            memory_kind: MEMORY_KIND,
            halterio: HalterioTotals::default(),
        }
    }

    #[test]
    fn cpu_percent_is_the_busy_share_between_two_replies() {
        let before = with_cpu(1_000, 10_000);
        assert_eq!(cpu_percent(&before, &with_cpu(1_250, 11_000)), Some(25.0));
        assert_eq!(cpu_percent(&before, &before), None, "no time passed");
        assert_eq!(cpu_percent(&before, &with_cpu(10, 100)), None, "rebooted");
        let mut no_cpu = with_cpu(0, 0);
        no_cpu.cpu = None;
        assert_eq!(cpu_percent(&before, &no_cpu), None);
    }

    #[test]
    fn the_reply_is_camel_case_and_reads_back_without_optional_parts() {
        let value = serde_json::to_value(with_cpu(1, 2)).unwrap();
        assert_eq!(value["cpu"]["busyNs"], 1);
        assert_eq!(
            value["memoryKind"],
            serde_json::to_value(MEMORY_KIND).unwrap()
        );
        assert!(value.get("disk").is_none());
        let bare: MachineReport =
            serde_json::from_value(serde_json::json!({ "memoryKind": "unavailable" })).unwrap();
        assert_eq!(bare.halterio, HalterioTotals::default());
        assert!(bare.cpu.is_none());
    }

    /// The live sampler on the machine running the tests: the counters the
    /// platform has, and this test process (with its children) counted.
    #[cfg(target_os = "linux")]
    #[test]
    fn this_linux_machine_reports_every_counter() {
        let dir = tempfile::tempdir().unwrap();
        let first = report(&dir.path().join("not-made-yet"));
        assert!(first.cores.unwrap() >= 1);
        let memory = first.memory.unwrap();
        assert!(memory.total_bytes > memory.available_bytes && memory.available_bytes > 0);
        let disk = first.disk.unwrap();
        assert!(disk.total_bytes >= disk.free_bytes && disk.total_bytes > 0);
        assert!(first.load.is_some());
        assert!(first.halterio.processes >= 1);
        assert!(first.halterio.memory_bytes > 0);
        // Burn some CPU so the second reading has moved on.
        let mut x = 0u64;
        for i in 0..20_000_000u64 {
            x = x.wrapping_add(i ^ (x >> 3));
        }
        std::hint::black_box(x);
        let second = report(dir.path());
        let cpu = cpu_percent(&first, &second).expect("CPU moved");
        assert!((0.0..=100.0).contains(&cpu));
        assert!(second.halterio.cpu_ns > first.halterio.cpu_ns);
    }
}
