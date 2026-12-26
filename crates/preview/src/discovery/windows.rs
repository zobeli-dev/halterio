//! Windows listener discovery: the TCP listen tables (IPv4 and IPv6) name each
//! socket's owning process; that process's command line, start time and
//! working directory come from the process itself. Only this user's processes
//! are read, as on macOS and Linux.
use super::{Listener, mark_descendants};
use std::{
    collections::HashMap,
    ffi::c_void,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
    TCP_TABLE_OWNER_PID_CONNECTIONS, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_BASIC_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const NO_ERROR: u32 = 0;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
/// 1601-01-01 (FILETIME's epoch) to 1970-01-01, in milliseconds.
const FILETIME_EPOCH_MS: u64 = 11_644_473_600_000;

/// An open handle, closed on drop.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an owned handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

impl Handle {
    fn process(pid: u32, access: u32) -> Option<Self> {
        // SAFETY: plain call; null means no access or no such process.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }
}

/// Start in ms since the Unix epoch, the unit the other platforms report.
fn started_at(process: &Handle) -> Option<u64> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: four FILETIMEs to write into.
    let ok =
        unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    (ok != 0).then(|| (ticks / 10_000).saturating_sub(FILETIME_EPOCH_MS))
}

/// The process token's user SID, as bytes (a SID is self-contained).
fn user_sid(process: HANDLE) -> Option<Vec<u8>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: plain call writing a handle, owned below.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = Handle(token);
    // TOKEN_USER plus its SID; u64s keep it aligned.
    let mut buffer = vec![0u64; 16];
    let mut needed = 0u32;
    for _ in 0..2 {
        // SAFETY: the length is the buffer's size in bytes.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut needed,
            )
        };
        if ok != 0 {
            // SAFETY: on success the buffer starts with a TOKEN_USER whose SID
            // lies inside it; a SID's length is 8 + 4 per sub-authority.
            return unsafe {
                let user = &*(buffer.as_ptr() as *const TOKEN_USER);
                let sid = user.User.Sid as *const u8;
                if sid.is_null() {
                    return None;
                }
                let len = 8 + 4 * usize::from(*sid.add(1));
                Some(std::slice::from_raw_parts(sid, len).to_vec())
            };
        }
        buffer = vec![0u64; (needed as usize).div_ceil(8).max(buffer.len() + 1)];
    }
    None
}

/// argv as the C runtime splits the process's command line.
fn arguments(process: &Handle) -> Vec<String> {
    let mut buffer = vec![0u64; 1024];
    let mut needed = 0u32;
    for _ in 0..2 {
        // SAFETY: the length is the buffer's size in bytes.
        let status = unsafe {
            NtQueryInformationProcess(
                process.0,
                ProcessCommandLineInformation,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut needed,
            )
        };
        if status >= 0 {
            // SAFETY: on success the buffer starts with a UNICODE_STRING whose
            // text lies inside the buffer.
            let line: Vec<u16> = unsafe {
                let text = &*(buffer.as_ptr() as *const UNICODE_STRING);
                if text.Buffer.is_null() || text.Length == 0 {
                    return Vec::new();
                }
                std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2).to_vec()
            };
            return split_command_line(&line);
        }
        if (needed as usize) <= buffer.len() * 8 {
            break;
        }
        buffer = vec![0u64; (needed as usize).div_ceil(8)];
    }
    Vec::new()
}

fn split_command_line(line: &[u16]) -> Vec<String> {
    let line: Vec<u16> = line.iter().copied().chain(std::iter::once(0)).collect();
    let mut count = 0i32;
    // SAFETY: `line` is NUL-terminated; the result is one allocation, freed
    // with LocalFree.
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

fn read<T: Copy>(process: &Handle, address: usize) -> Option<T> {
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut read = 0usize;
    // SAFETY: writes at most size_of::<T>() bytes into `value`; checked below.
    let ok = unsafe {
        ReadProcessMemory(
            process.0,
            address as *const c_void,
            value.as_mut_ptr().cast(),
            std::mem::size_of::<T>(),
            &mut read,
        )
    };
    // SAFETY: fully written, and T is plain data.
    (ok != 0 && read == std::mem::size_of::<T>()).then(|| unsafe { value.assume_init() })
}

/// The address of the process's `RTL_USER_PROCESS_PARAMETERS`, read through
/// the native (64-bit) PEB; a 32-bit process's own copy may differ.
#[cfg(target_pointer_width = "64")]
fn process_parameters(process: &Handle) -> Option<usize> {
    /// PEB.ProcessParameters, stable since Windows XP x64.
    const PARAMETERS_OFFSET: usize = 0x20;
    // SAFETY: zeroed plain data.
    let mut basic: PROCESS_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let mut needed = 0u32;
    // SAFETY: the length is the struct's size.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            ProcessBasicInformation,
            (&mut basic as *mut PROCESS_BASIC_INFORMATION).cast(),
            std::mem::size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            &mut needed,
        )
    };
    if status < 0 || basic.PebBaseAddress.is_null() {
        return None;
    }
    read(process, basic.PebBaseAddress as usize + PARAMETERS_OFFSET)
}

/// `len` bytes of the process's memory at `address`.
fn read_bytes(process: &Handle, address: usize, len: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    let mut read = 0usize;
    // SAFETY: `bytes` holds `len` bytes.
    let ok = unsafe {
        ReadProcessMemory(
            process.0,
            address as *const c_void,
            bytes.as_mut_ptr().cast(),
            len,
            &mut read,
        )
    };
    (ok != 0 && read == len).then_some(bytes)
}

/// The process's working directory, from its process parameters
/// (`RTL_USER_PROCESS_PARAMETERS.CurrentDirectory.DosPath`).
#[cfg(target_pointer_width = "64")]
fn working_directory(process: &Handle) -> Option<PathBuf> {
    /// RTL_USER_PROCESS_PARAMETERS.CurrentDirectory, stable since XP x64.
    const CURRENT_DIRECTORY_OFFSET: usize = 0x38;
    #[derive(Clone, Copy)]
    #[repr(C)]
    struct RemoteString {
        length: u16,
        maximum: u16,
        buffer: usize,
    }
    let parameters = process_parameters(process)?;
    let path: RemoteString = read(process, parameters.checked_add(CURRENT_DIRECTORY_OFFSET)?)?;
    if path.buffer == 0 || path.length < 2 {
        return None;
    }
    let bytes = read_bytes(process, path.buffer, usize::from(path.length))?;
    let text: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    // Canonical, like the project roots it is compared with (`\\?\D:\…`).
    std::fs::canonicalize(String::from_utf16_lossy(&text)).ok()
}

/// The chat in the process's environment block (see
/// `super::chat_from_environment`): `RTL_USER_PROCESS_PARAMETERS.Environment`
/// and its `EnvironmentSize` (Vista and later), UTF-16 `NAME=value` entries.
#[cfg(target_pointer_width = "64")]
fn started_by_chat(process: &Handle) -> Option<String> {
    const ENVIRONMENT_OFFSET: usize = 0x80;
    const ENVIRONMENT_SIZE_OFFSET: usize = 0x3F0;
    /// Far above any real block (32,767 characters per variable); a larger
    /// size means the offsets don't match this Windows.
    const MAX_ENVIRONMENT: usize = 4 << 20;
    let parameters = process_parameters(process)?;
    let environment: usize = read(process, parameters.checked_add(ENVIRONMENT_OFFSET)?)?;
    let size: usize = read(process, parameters.checked_add(ENVIRONMENT_SIZE_OFFSET)?)?;
    if environment == 0 || size < 2 || size > MAX_ENVIRONMENT {
        return None;
    }
    let bytes = read_bytes(process, environment, size & !1)?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    // Only the one entry is decoded; the rest stays raw and is dropped.
    let prefix: Vec<u16> = format!("{}=", halterio_proto::STARTED_BY_CHAT_ENV)
        .encode_utf16()
        .collect();
    let entry = units
        .split(|unit| *unit == 0)
        .take_while(|entry| !entry.is_empty())
        .find(|entry| entry.starts_with(&prefix))?;
    let entry = String::from_utf16(entry).ok()?;
    super::chat_from_environment([entry.as_bytes()])
}

#[cfg(not(target_pointer_width = "64"))]
fn started_by_chat(_process: &Handle) -> Option<String> {
    None
}

#[cfg(not(target_pointer_width = "64"))]
fn working_directory(_process: &Handle) -> Option<PathBuf> {
    None
}

/// One listen table (`AF_INET` or `AF_INET6`) as (address, owning pid).
fn listen_table(family: u32) -> Vec<(SocketAddr, u32)> {
    tcp_table(family, TCP_TABLE_OWNER_PID_LISTENER)
        .into_iter()
        .filter_map(|(address, _, pid)| Some((local(address.ip(), address.port())?, pid)))
        .collect()
}

/// Whether the process at `peer`, connected to `local` on this computer,
/// runs as this user: in the same sign-in, or in another one of theirs.
pub(crate) fn client_is_this_user(local: SocketAddr, peer: SocketAddr) -> bool {
    let family = if peer.is_ipv4() { AF_INET } else { AF_INET6 };
    let Some((_, _, pid)) = tcp_table(family, TCP_TABLE_OWNER_PID_CONNECTIONS)
        .into_iter()
        .find(|(from, to, _)| (*from, *to) == (peer, local))
    else {
        return false;
    };
    // Works for an elevated program too, whose token isn't readable.
    let session = |pid: u32| {
        let mut session = 0u32;
        // SAFETY: plain call writing a u32.
        (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
    };
    // Session 0 is shared by services, whoever they run as.
    if let Some(own) = session(std::process::id()).filter(|own| *own != 0)
        && session(pid) == Some(own)
    {
        return true;
    }
    // SAFETY: a pseudo handle that needs no closing.
    let own = user_sid(unsafe { GetCurrentProcess() });
    own.is_some()
        && Handle::process(pid, PROCESS_QUERY_LIMITED_INFORMATION)
            .and_then(|process| user_sid(process.0))
            == own
}

/// One TCP table as (own address, other end, owning pid).
fn tcp_table(family: u32, class: i32) -> Vec<(SocketAddr, SocketAddr, u32)> {
    let mut buffer = vec![0u64; 2048];
    let mut size = (buffer.len() * 8) as u32;
    let mut status = ERROR_INSUFFICIENT_BUFFER;
    for _ in 0..4 {
        // SAFETY: `size` is the buffer's size in bytes; updated on overflow.
        status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                class,
                0,
            )
        };
        if status != ERROR_INSUFFICIENT_BUFFER {
            break;
        }
        buffer = vec![0u64; (size as usize).div_ceil(8) + 64];
        size = (buffer.len() * 8) as u32;
    }
    if status != NO_ERROR {
        return Vec::new();
    }
    // The table is a u32 row count followed by its rows.
    let count = buffer[0] as u32 as usize;
    let port = |raw: u32| u16::from_be(raw as u16);
    let mut out = Vec::with_capacity(count);
    // SAFETY: the rows follow the count, aligned for their type, and fit the
    // buffer the call filled.
    unsafe {
        let base = (buffer.as_ptr() as *const u8).add(std::mem::size_of::<u32>());
        if family == AF_INET {
            let rows = std::slice::from_raw_parts(base.cast::<MIB_TCPROW_OWNER_PID>(), count);
            for row in rows {
                let at = |ip: u32, raw| (Ipv4Addr::from(ip.to_ne_bytes()), port(raw)).into();
                out.push((
                    at(row.dwLocalAddr, row.dwLocalPort),
                    at(row.dwRemoteAddr, row.dwRemotePort),
                    row.dwOwningPid,
                ));
            }
        } else {
            let rows = std::slice::from_raw_parts(base.cast::<MIB_TCP6ROW_OWNER_PID>(), count);
            for row in rows {
                let at = |ip: [u8; 16], raw| (Ipv6Addr::from(ip), port(raw)).into();
                out.push((
                    at(row.ucLocalAddr, row.dwLocalPort),
                    at(row.ucRemoteAddr, row.dwRemotePort),
                    row.dwOwningPid,
                ));
            }
        }
    }
    out
}

/// A listener this device can reach on loopback: a loopback address, or the
/// unspecified one (reachable as localhost). Mirrors Linux's `proc_address`.
fn local(ip: IpAddr, port: u16) -> Option<SocketAddr> {
    if port == 0 || !(ip.is_loopback() || ip.is_unspecified()) {
        return None;
    }
    let ip = match ip {
        IpAddr::V4(v4) if v4.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(v6) if v6.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    Some(SocketAddr::new(ip, port))
}

/// Every process's parent, for [`mark_descendants`].
fn parents() -> HashMap<u32, u32> {
    let mut parents = HashMap::new();
    // SAFETY: a snapshot handle, closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return parents;
    }
    let snapshot = Handle(snapshot);
    // SAFETY: PROCESSENTRY32W is plain data with its size in dwSize.
    unsafe {
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot.0, &mut entry) != 0;
        while more {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(snapshot.0, &mut entry) != 0;
        }
    }
    parents
}

pub fn listeners() -> Vec<Listener> {
    let mut sockets = listen_table(AF_INET);
    sockets.extend(listen_table(AF_INET6));
    if sockets.is_empty() {
        return Vec::new();
    }
    // SAFETY: the pseudo-handle needs no closing.
    let Some(me) = user_sid(unsafe { GetCurrentProcess() }) else {
        return Vec::new();
    };
    let parents = parents();
    // What each owning process is, read once however many sockets it has.
    let mut processes: HashMap<u32, Option<(PathBuf, Vec<String>, u64, Option<String>)>> =
        HashMap::new();
    let mut result = Vec::new();
    for (address, pid) in sockets {
        let process = processes.entry(pid).or_insert_with(|| {
            let process =
                Handle::process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)?;
            let sid = user_sid(process.0)?;
            // SAFETY: both are complete SIDs.
            if unsafe { EqualSid(sid.as_ptr() as *mut c_void, me.as_ptr() as *mut c_void) } == 0 {
                return None;
            }
            Some((
                working_directory(&process)?,
                arguments(&process),
                started_at(&process)?,
                started_by_chat(&process),
            ))
        });
        let Some((cwd, args, started_at, chat_id)) = process else {
            continue;
        };
        result.push(Listener {
            pid,
            parent: parents.get(&pid).copied().unwrap_or(0),
            cwd: cwd.clone(),
            args: args.clone(),
            started_at: *started_at,
            address,
            halterio_owned: chat_id.is_some(),
            chat_id: chat_id.clone(),
        });
    }
    mark_descendants(&mut result, &parents, std::process::id());
    result.sort_by_key(|l| (l.address, l.pid));
    result.dedup_by_key(|l| (l.address, l.pid));
    result
}

pub fn same_process(pid: u32, started: u64) -> bool {
    Handle::process(pid, PROCESS_QUERY_LIMITED_INFORMATION)
        .and_then(|process| started_at(&process))
        .is_some_and(|at| at == started)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_own_listener_with_cwd_and_start() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let me = std::process::id();
        let found = listeners()
            .into_iter()
            .find(|l| l.pid == me && l.address.port() == port)
            .expect("own listener");
        assert!(found.address.ip().is_loopback());
        assert_eq!(
            found.cwd,
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );
        assert!(!found.args.is_empty());
        assert!(same_process(me, found.started_at));
        assert!(!same_process(me, found.started_at + 1));
    }

    #[test]
    fn reads_the_started_by_chat_of_a_live_process() {
        let spawn = |chat: Option<&str>| {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "ping -n 30 127.0.0.1 > NUL"]);
            match chat {
                Some(chat) => command.env(halterio_proto::STARTED_BY_CHAT_ENV, chat),
                None => command.env_remove(halterio_proto::STARTED_BY_CHAT_ENV),
            };
            command.spawn().unwrap()
        };
        let mut stamped = spawn(Some("chat-live-1"));
        let mut plain = spawn(None);
        let read = |pid: u32| {
            Handle::process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)
                .and_then(|process| started_by_chat(&process))
        };
        let found = read(stamped.id());
        let none = read(plain.id());
        let _ = stamped.kill();
        let _ = stamped.wait();
        let _ = plain.kill();
        let _ = plain.wait();
        assert_eq!(found.as_deref(), Some("chat-live-1"));
        assert_eq!(none, None);
    }

    #[test]
    fn unspecified_binds_are_reachable_as_localhost() {
        assert_eq!(
            local(Ipv6Addr::UNSPECIFIED.into(), 5173),
            Some(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 5173))
        );
        assert_eq!(local(Ipv4Addr::new(192, 168, 1, 2).into(), 5173), None);
        assert_eq!(local(Ipv4Addr::LOCALHOST.into(), 0), None);
    }
}
