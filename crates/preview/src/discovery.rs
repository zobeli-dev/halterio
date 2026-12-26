//! Observe only this user's listeners. HTTP probes run only after project
//! ownership has been established from the process's actual working directory
//! and commands performing authentication have been excluded.
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone)]
pub struct Listener {
    pub pid: u32,
    pub parent: u32,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub started_at: u64,
    pub address: SocketAddr,
    pub halterio_owned: bool,
    /// The chat whose agent started it, from the process's
    /// [`halterio_proto::STARTED_BY_CHAT_ENV`]. See [`chat_from_environment`].
    pub chat_id: Option<String>,
}

impl Listener {
    pub fn belongs_to(&self, root: &Path) -> bool {
        self.cwd.starts_with(root)
    }

    /// A login CLI may open an HTTP listener in the project's cwd, but that
    /// listener is a browser callback, not a development server. Some (such as
    /// Infisical) abort the login on an unsolicited HEAD, so exclude explicit
    /// authentication commands before connecting at all. Match whole arguments,
    /// not paths, URLs or source strings that happen to mention authentication.
    pub(crate) fn is_authentication_command(&self) -> bool {
        self.args
            .iter()
            .skip(1)
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| {
                matches!(
                    arg.as_str(),
                    "login"
                        | "auth"
                        | "authenticate"
                        | "signin"
                        | "sign-in"
                        | "sso"
                        | "oauth"
                        | "oauth2"
                )
            })
    }
}

/// Preserve a useful framework label without advertising process arguments,
/// which may contain credentials. Rank frontends above generic HTTP services.
pub fn framework(args: &[String]) -> (&'static str, u8) {
    for (needle, name) in [
        ("vite", "Vite"),
        ("next", "Next.js"),
        ("astro", "Astro"),
        ("miniflare", "Miniflare"),
    ] {
        if args.iter().any(|arg| {
            let arg = arg.to_lowercase();
            Path::new(&arg).file_stem().and_then(|s| s.to_str()) == Some(needle)
                || arg.contains(&format!("/{needle}/"))
                || arg.contains(&format!("\\{needle}\\"))
                || arg.starts_with(&format!("{needle}-server"))
        }) {
            return (name, if needle == "miniflare" { 80 } else { 100 });
        }
    }
    if args.first().is_some_and(|s| {
        let name = Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // (Windows reports the image itself: `C:\Program Files\nodejs\node.exe`.)
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        matches!(name, "node" | "bun" | "deno")
    }) {
        ("Node HTTP server", 50)
    } else {
        ("HTTP server", 40)
    }
}

/// What runs a listener, named without flags or their values (either may hold
/// a secret): the program, the script or module it runs when that looks like
/// a file or module name, and a well-known subcommand. A Rust test binary
/// (`target/debug/deps/<crate>-<hash>`) reads "test <crate>".
pub fn command_summary(args: &[String]) -> Option<String> {
    const SUBCOMMANDS: &[&str] = &[
        "dev", "serve", "server", "start", "preview", "run", "watch", "test",
    ];
    const SCRIPT_EXTENSIONS: &[&str] = &[
        "js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx", "py", "rb", "php",
    ];
    let program = args.first()?;
    let normalized = program.replace('\\', "/");
    let file = normalized.rsplit('/').next().unwrap_or(&normalized);
    let file = file.strip_suffix(".exe").unwrap_or(file);
    if file.is_empty() {
        return None;
    }
    if normalized.contains("/target/")
        && normalized.contains("/deps/")
        && let Some((name, hash)) = file.rsplit_once('-')
        && hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(format!("test {name}"));
    }
    let program_name = file.to_owned();
    let lower = program_name.to_ascii_lowercase();
    let interpreter = matches!(lower.as_str(), "node" | "bun" | "deno" | "ruby" | "php")
        || lower.starts_with("python");
    let mut parts = vec![program_name];
    let mut rest = args.iter().skip(1).peekable();
    if interpreter {
        // The script: the first argument that names a file, or `-m <module>`.
        // Anything else (`-e <code>`, a bare word) ends the search.
        while let Some(arg) = rest.next() {
            if matches!(arg.as_str(), "-e" | "--eval" | "-c" | "-p" | "--print") {
                return Some(parts.join(" "));
            }
            if arg == "-m" {
                let Some(module) = rest.next() else {
                    break;
                };
                if !module.is_empty()
                    && module
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                {
                    parts.push(module.clone());
                }
                break;
            }
            if arg.starts_with('-') || arg.parse::<u32>().is_ok() || arg == "run" {
                continue;
            }
            let path = arg.replace('\\', "/");
            let extension = Path::new(&path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            let package = path
                .split("/node_modules/")
                .nth(1)
                .and_then(|tail| {
                    let mut segments = tail.split('/');
                    let first = segments.next()?;
                    if first == ".bin" {
                        segments.next()
                    } else if first.starts_with('@') {
                        segments.next()
                    } else {
                        Some(first)
                    }
                })
                .filter(|name| !name.is_empty());
            let file_like = path.contains('/')
                || extension
                    .as_deref()
                    .is_some_and(|e| SCRIPT_EXTENSIONS.contains(&e));
            if !file_like {
                // `bun run dev`: the word is the subcommand, not a script.
                if SUBCOMMANDS.contains(&arg.as_str()) {
                    parts.push(arg.clone());
                    return Some(parts.join(" "));
                }
                break;
            }
            let name = package.map(str::to_owned).or_else(|| {
                Path::new(&path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
            });
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                parts.push(name);
            }
            break;
        }
    }
    if let Some(sub) = rest.find(|arg| !arg.starts_with('-'))
        && SUBCOMMANDS.contains(&sub.as_str())
    {
        parts.push(sub.clone());
    }
    let mut summary = parts.join(" ");
    if summary.chars().count() > 48 {
        summary = summary.chars().take(47).collect::<String>() + "…";
    }
    Some(summary)
}

/// The chat in an environment block's [`halterio_proto::STARTED_BY_CHAT_ENV`]
/// entry, when it holds a plausible chat id. Every other entry is ignored
/// and never kept: environments hold secrets.
pub(crate) fn chat_from_environment<'a>(
    entries: impl IntoIterator<Item = &'a [u8]>,
) -> Option<String> {
    let prefix = format!("{}=", halterio_proto::STARTED_BY_CHAT_ENV);
    let value = entries
        .into_iter()
        .find_map(|entry| entry.strip_prefix(prefix.as_bytes()))?;
    let valid = !value.is_empty()
        && value.len() <= 128
        && value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'));
    valid.then(|| String::from_utf8_lossy(value).into_owned())
}

/// Stamp each listener with the chat its process says started it. A listener
/// an agent started is the agent's even when its shell exited and it was
/// reparented away from the engine. (Windows reads it with the rest of the
/// process, in `windows.rs`.)
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn mark_started_by(listeners: &mut [Listener], read: impl Fn(u32) -> Option<String>) {
    let mut chats: HashMap<u32, Option<String>> = HashMap::new();
    for listener in listeners {
        let chat = chats
            .entry(listener.pid)
            .or_insert_with(|| read(listener.pid));
        if let Some(chat) = chat {
            listener.chat_id = Some(chat.clone());
            listener.halterio_owned = true;
        }
    }
}

/// See [`chat_from_environment`]: `/proc/<pid>/environ`, readable for this
/// user's processes.
#[cfg(target_os = "linux")]
fn started_by_chat(pid: u32) -> Option<String> {
    let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    chat_from_environment(environ.split(|b| *b == 0))
}

/// See [`chat_from_environment`]: `KERN_PROCARGS2` returns argc, the
/// executable path, argv and then the environment, for this user's
/// processes.
#[cfg(target_os = "macos")]
fn started_by_chat(pid: u32) -> Option<String> {
    let mut argmax: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: writes one c_int.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut argmax as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || argmax <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; argmax as usize];
    let mut size = buffer.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    // SAFETY: `size` is the buffer's length; the kernel lowers it.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || size < 4 {
        return None;
    }
    buffer.truncate(size);
    procargs_environment_chat(&buffer)
}

/// The environment part of a `KERN_PROCARGS2` buffer, for
/// [`chat_from_environment`].
#[cfg(any(target_os = "macos", test))]
fn procargs_environment_chat(buffer: &[u8]) -> Option<String> {
    let argc = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?);
    let rest = &buffer[4..];
    // The executable path, then NUL padding up to argv.
    let rest = &rest[rest.iter().position(|b| *b == 0)?..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let mut entries = rest.split(|b| *b == 0);
    for _ in 0..argc.max(0) {
        entries.next()?;
    }
    chat_from_environment(entries.take_while(|entry| !entry.is_empty()))
}

/// Port flags are operational settings, never part of a service identity.
pub fn command_identity(args: &[String]) -> String {
    let mut skip = false;
    let python_http = args.iter().any(|arg| arg == "http.server");
    args.iter()
        .filter_map(|arg| {
            if skip {
                skip = false;
                return None;
            }
            if matches!(arg.as_str(), "--port" | "-p" | "--inspect-port") {
                skip = true;
                return None;
            }
            if arg.starts_with("--port=")
                || arg.starts_with("PORT=")
                || arg.starts_with("--inspect-port=")
            {
                return None;
            }
            if python_http && arg.parse::<u16>().is_ok() {
                return None;
            }
            Some(arg.as_str())
        })
        .collect::<Vec<_>>()
        .join("\0")
}

pub async fn is_http(address: SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_millis(800), async move {
        let mut socket = tokio::net::TcpStream::connect(address).await.ok()?;
        socket
            .write_all(
                format!(
                    "HEAD / HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
                    address.port()
                )
                .as_bytes(),
            )
            .await
            .ok()?;
        let mut prefix = [0; 12];
        socket.read_exact(&mut prefix).await.ok()?;
        let version = &prefix[..9];
        let status = std::str::from_utf8(&prefix[9..])
            .ok()?
            .parse::<u16>()
            .ok()?;
        ((version == b"HTTP/1.1 " || version == b"HTTP/1.0 ") && (100..600).contains(&status))
            .then_some(())
    })
    .await
    .ok()
    .flatten()
    .is_some()
}

fn mark_descendants(listeners: &mut [Listener], parents: &HashMap<u32, u32>, owner: u32) {
    for listener in listeners {
        let mut pid = listener.pid;
        for _ in 0..128 {
            if pid == owner {
                listener.halterio_owned = true;
                break;
            }
            let Some(&parent) = parents.get(&pid) else {
                break;
            };
            if parent == pid || parent == 0 {
                break;
            }
            pid = parent;
        }
    }
}

/// Process start in ms since the epoch, derived the same way for the scanner
/// and for [`same_process`] so the two agree exactly.
#[cfg(target_os = "linux")]
fn linux_clock() -> (u64, u64) {
    let boot = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.strip_prefix("btime ")
                    .and_then(|v| v.parse::<u64>().ok())
            })
        })
        .unwrap_or(0);
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    (boot, ticks)
}
#[cfg(target_os = "linux")]
fn linux_started_at(stat_fields: &[&str], boot: u64, ticks: u64) -> u64 {
    boot * 1000
        + stat_fields
            .get(19)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            * 1000
            / ticks
}

/// Whether `pid` is still the process the scanner observed with `started_at`.
/// Cheap enough to run per proxied connection; a full [`listeners`] pass
/// walks every process (and spawns lsof/ps on macOS), which the proxy used
/// to do for every asset a remote page requested.
#[cfg(target_os = "linux")]
pub fn same_process(pid: u32, started_at: u64) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((_, tail)) = stat.rsplit_once(") ") else {
        return false;
    };
    let fields: Vec<_> = tail.split_whitespace().collect();
    let (boot, ticks) = linux_clock();
    linux_started_at(&fields, boot, ticks) == started_at
}

#[cfg(target_os = "linux")]
pub fn listeners() -> Vec<Listener> {
    use std::{fs, os::unix::fs::MetadataExt};
    let mut sockets = HashMap::new();
    for (file, ipv6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        if let Ok(text) = fs::read_to_string(file) {
            for line in text.lines().skip(1) {
                let parts: Vec<_> = line.split_whitespace().collect();
                if parts.len() <= 9 || parts[3] != "0A" {
                    continue;
                }
                if let Some(address) = proc_address(parts[1], ipv6) {
                    sockets.insert(parts[9].to_string(), address);
                }
            }
        }
    }
    let (boot, ticks) = linux_clock();
    let uid = unsafe { libc::geteuid() };
    let mut result = Vec::new();
    let mut parents = HashMap::new();
    let Ok(processes) = fs::read_dir("/proc") else {
        return result;
    };
    for process in processes.flatten() {
        let Ok(pid) = process.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let path = process.path();
        if !fs::metadata(&path).is_ok_and(|m| m.uid() == uid) {
            continue;
        }
        let Ok(stat) = fs::read_to_string(path.join("stat")) else {
            continue;
        };
        let Some((_, tail)) = stat.rsplit_once(") ") else {
            continue;
        };
        let fields: Vec<_> = tail.split_whitespace().collect();
        let Some(parent) = fields.get(1).and_then(|v| v.parse().ok()) else {
            continue;
        };
        parents.insert(pid, parent);
        let Ok(cwd) = fs::read_link(path.join("cwd")) else {
            continue;
        };
        let started_at = linux_started_at(&fields, boot, ticks);
        let args = fs::read(path.join("cmdline"))
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<Vec<_>>();
        let Ok(fds) = fs::read_dir(path.join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = fs::read_link(fd.path()) else {
                continue;
            };
            let link = link.to_string_lossy();
            let Some(inode) = link
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
            else {
                continue;
            };
            if let Some(&address) = sockets.get(inode) {
                result.push(Listener {
                    pid,
                    parent,
                    cwd: cwd.clone(),
                    args: args.clone(),
                    started_at,
                    address,
                    halterio_owned: false,
                    chat_id: None,
                });
            }
        }
    }
    mark_descendants(&mut result, &parents, std::process::id());
    mark_started_by(&mut result, started_by_chat);
    result.sort_by_key(|l| (l.address, l.pid));
    result.dedup_by_key(|l| (l.address, l.pid));
    result
}

#[cfg(target_os = "linux")]
fn proc_address(value: &str, ipv6: bool) -> Option<SocketAddr> {
    let (host, port) = value.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = if ipv6 {
        if host.len() != 32 {
            return None;
        }
        let mut bytes = [0; 16];
        for (i, chunk) in host.as_bytes().chunks_exact(8).enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(
                &u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16)
                    .ok()?
                    .to_le_bytes(),
            );
        }
        IpAddr::V6(Ipv6Addr::from(bytes))
    } else {
        IpAddr::V4(Ipv4Addr::from(
            u32::from_str_radix(host, 16).ok()?.to_le_bytes(),
        ))
    };
    if !ip.is_loopback() && !ip.is_unspecified() {
        return None;
    }
    Some(SocketAddr::new(
        if ip.is_unspecified() {
            if ipv6 {
                Ipv6Addr::LOCALHOST.into()
            } else {
                Ipv4Addr::LOCALHOST.into()
            }
        } else {
            ip
        },
        port,
    ))
}

/// `ps lstart=` tokens ("Thu Sep 11 16:14:42 2026") to ms since the epoch.
#[cfg(target_os = "macos")]
fn parse_lstart(parts: &[&str]) -> u64 {
    use chrono::TimeZone;
    chrono::NaiveDateTime::parse_from_str(&parts.join(" "), "%a %b %e %T %Y")
        .ok()
        .and_then(|d| chrono::Local.from_local_datetime(&d).earliest())
        .map(|d| d.timestamp_millis().max(0) as u64)
        .unwrap_or(0)
}

/// See the Linux variant. One `ps -p` for a single pid instead of two lsof
/// passes and a full `ps -ax` per proxied connection.
#[cfg(target_os = "macos")]
pub fn same_process(pid: u32, started_at: u64) -> bool {
    let Ok(output) = std::process::Command::new("/bin/ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<_> = text.split_whitespace().collect();
    parts.len() >= 5 && parse_lstart(&parts[..5]) == started_at
}

#[cfg(target_os = "macos")]
pub fn listeners() -> Vec<Listener> {
    use std::process::Command;
    let uid = unsafe { libc::geteuid() }.to_string();
    let fields = |arguments: &[&str]| -> Vec<(u32, String)> {
        let Ok(output) = Command::new("/usr/sbin/lsof").args(arguments).output() else {
            return Vec::new();
        };
        let mut pid = 0;
        let mut values = Vec::new();
        for field in output.stdout.split(|b| *b == 0) {
            let field = String::from_utf8_lossy(field);
            let field = field.trim_start_matches('\n');
            if let Some(value) = field.strip_prefix('p') {
                pid = value.parse().unwrap_or(0);
            }
            if let Some(value) = field.strip_prefix('n') {
                values.push((pid, value.to_owned()));
            }
        }
        values
    };
    let cwds: HashMap<_, _> = fields(&["-nP", "-a", "-u", &uid, "-d", "cwd", "-F0pn"])
        .into_iter()
        .collect();
    let mut parents = HashMap::new();
    let mut processes = HashMap::new();
    if let Ok(output) = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,lstart=,command="])
        .env("LC_ALL", "C")
        .output()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.len() < 8 {
                continue;
            }
            let (Ok(pid), Ok(parent)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) else {
                continue;
            };
            parents.insert(pid, parent);
            let started_at = parse_lstart(&parts[2..7]);
            processes.insert(
                pid,
                (
                    parent,
                    started_at,
                    parts[7..].iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                ),
            );
        }
    }
    let mut result = Vec::new();
    for (pid, socket) in fields(&["-nP", "-a", "-u", &uid, "-iTCP", "-sTCP:LISTEN", "-F0pn"]) {
        let Some(cwd) = cwds.get(&pid).and_then(|s| std::fs::canonicalize(s).ok()) else {
            continue;
        };
        let Some((parent, started_at, args)) = processes.get(&pid) else {
            continue;
        };
        let addresses = if let Some(port) = socket
            .strip_prefix("*:")
            .and_then(|p| p.parse::<u16>().ok())
        {
            vec![
                SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
                SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
            ]
        } else {
            socket
                .parse::<SocketAddr>()
                .ok()
                .filter(|a| a.ip().is_loopback())
                .into_iter()
                .collect()
        };
        for address in addresses {
            result.push(Listener {
                pid,
                parent: *parent,
                cwd: cwd.clone(),
                args: args.clone(),
                started_at: *started_at,
                address,
                halterio_owned: false,
                chat_id: None,
            });
        }
    }
    mark_descendants(&mut result, &parents, std::process::id());
    mark_started_by(&mut result, started_by_chat);
    result
}

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub use windows::{listeners, same_process};

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn listeners() -> Vec<Listener> {
    Vec::new()
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn same_process(_pid: u32, _started_at: u64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authentication_commands_are_not_preview_candidates() {
        let listener = |args: &[&str]| Listener {
            pid: 1,
            parent: 0,
            cwd: "/project".into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            started_at: 1,
            address: "127.0.0.1:3000".parse().unwrap(),
            halterio_owned: true,
            chat_id: None,
        };
        for args in [
            vec!["/usr/bin/infisical", "login"],
            vec![
                "infisical",
                "--silent",
                "login",
                "--domain",
                "https://app.infisical.com",
            ],
            vec!["gh", "auth", "login"],
            vec!["aws", "sso", "login"],
            vec!["gcloud", "auth", "application-default", "login"],
            vec!["codex", "login"],
            vec!["node", "/tools/firebase.js", "login"],
            vec!["cli", "authenticate"],
            vec!["cli", "signin"],
            vec!["cli", "sign-in"],
            vec!["cli", "oauth"],
            vec!["cli", "oauth2"],
        ] {
            assert!(listener(&args).is_authentication_command(), "{args:?}");
        }
        for args in [
            vec![],
            vec!["node", "/project/auth/server.js"],
            vec!["node", "/project/login.js"],
            vec!["node", "/project/node_modules/vite/bin/vite.js"],
            vec!["next", "dev"],
            vec!["python3", "-m", "http.server", "3000"],
            vec!["python3", "-c", "import auth; auth.serve()"],
            vec!["server", "--auth", "--login-url=https://example.com/login"],
            vec!["infisical", "run", "--", "node", "server.js", "login"],
        ] {
            assert!(!listener(&args).is_authentication_command(), "{args:?}");
        }
    }
    #[test]
    fn service_identity_ignores_port_configuration() {
        let args = |port: &str| vec!["node".into(), "api.js".into(), "--port".into(), port.into()];
        assert_eq!(
            command_identity(&args("3000")),
            command_identity(&args("3001"))
        );
        assert_ne!(
            command_identity(&args("3000")),
            command_identity(&["node".into(), "docs.js".into()])
        );
    }
    #[test]
    fn command_summaries_name_the_program_and_script_without_values() {
        let summary = |args: &[&str]| {
            command_summary(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(
            summary(&[
                "/usr/local/bin/node",
                "/app/node_modules/vite/bin/vite.js",
                "--port",
                "5173"
            ]),
            Some("node vite".into())
        );
        assert_eq!(
            summary(&[
                "node",
                "/app/node_modules/.bin/wrangler",
                "dev",
                "--var",
                "TOKEN:abc"
            ]),
            Some("node wrangler dev".into())
        );
        assert_eq!(
            summary(&["node", "/app/node_modules/@astrojs/cli/bin.js"]),
            Some("node cli".into())
        );
        assert_eq!(
            summary(&["python3", "-m", "http.server", "8765"]),
            Some("python3 http.server".into())
        );
        assert_eq!(
            summary(&["C:\\Program Files\\nodejs\\node.exe", "C:\\app\\server.mjs"]),
            Some("node server".into())
        );
        assert_eq!(summary(&["bun", "run", "dev"]), Some("bun dev".into()));
        assert_eq!(
            summary(&[
                "/repo/target/debug/deps/halterio_engine-0123456789abcdef",
                "--test-threads=1"
            ]),
            Some("test halterio_engine".into())
        );
        // Values never become part of the label.
        assert_eq!(
            summary(&["node", "-e", "require('./s').listen(1)"]),
            Some("node".into())
        );
        assert_eq!(summary(&["node", "sk-live-secret"]), Some("node".into()));
        assert_eq!(
            summary(&["myserver", "--token", "abc", "serve"]),
            Some("myserver".into())
        );
        assert_eq!(
            summary(&["myserver", "serve", "--token", "abc"]),
            Some("myserver serve".into())
        );
        assert_eq!(summary(&[]), None);
    }
    #[test]
    fn the_started_by_chat_entry_is_read_and_checked() {
        let block = |entries: &[&str]| {
            entries
                .iter()
                .map(|e| e.as_bytes().to_vec())
                .collect::<Vec<_>>()
        };
        let chat = |entries: &[&str]| {
            let block = block(entries);
            chat_from_environment(block.iter().map(Vec::as_slice))
        };
        assert_eq!(
            chat(&[
                "PATH=/bin",
                "HALTERIO_STARTED_BY_CHAT=chat-1a2b",
                "SECRET=x"
            ]),
            Some("chat-1a2b".into())
        );
        assert_eq!(chat(&["PATH=/bin", "HALTERIO_CHAT_ID=chat-1"]), None);
        assert_eq!(chat(&["HALTERIO_STARTED_BY_CHAT="]), None);
        assert_eq!(chat(&["HALTERIO_STARTED_BY_CHAT=a b"]), None);
        assert_eq!(
            chat(&[&format!("HALTERIO_STARTED_BY_CHAT={}", "a".repeat(129))]),
            None
        );
    }
    #[test]
    fn procargs_buffers_skip_the_arguments() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/usr/bin/node\0\0\0");
        // An argument that looks like the variable is not the environment.
        buffer.extend_from_slice(b"node\0HALTERIO_STARTED_BY_CHAT=argv\0");
        buffer.extend_from_slice(b"PATH=/bin\0HALTERIO_STARTED_BY_CHAT=env-chat\0\0junk\0");
        assert_eq!(procargs_environment_chat(&buffer), Some("env-chat".into()));
        let mut bare = 1i32.to_ne_bytes().to_vec();
        bare.extend_from_slice(b"/bin/x\0x\0PATH=/bin\0\0");
        assert_eq!(procargs_environment_chat(&bare), None);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn reads_the_started_by_chat_of_a_live_process() {
        // Not `sleep`: macOS hides the environment of its own platform
        // binaries, even from their user. Dev servers are node, python, ….
        let spawn = |chat: Option<&str>| {
            let mut command = std::process::Command::new("python3");
            command.args(["-c", "import time; time.sleep(30)"]);
            match chat {
                Some(chat) => command.env(halterio_proto::STARTED_BY_CHAT_ENV, chat),
                None => command.env_remove(halterio_proto::STARTED_BY_CHAT_ENV),
            };
            command.spawn().unwrap()
        };
        let mut child = spawn(Some("chat-live-1"));
        let mut plain = spawn(None);
        // The kernel publishes the new image's environment once exec is done.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut found = None;
        while std::time::Instant::now() < deadline {
            found = started_by_chat(child.id());
            if found.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let none = started_by_chat(plain.id());
        let _ = child.kill();
        let _ = child.wait();
        let _ = plain.kill();
        let _ = plain.wait();
        assert_eq!(found.as_deref(), Some("chat-live-1"));
        assert_eq!(none, None);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn accepts_only_loopback_reachable_listeners() {
        assert_eq!(
            proc_address("0100007F:1435", false).unwrap(),
            "127.0.0.1:5173".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(
            proc_address("00000000000000000000000001000000:1435", true).unwrap(),
            "[::1]:5173".parse::<SocketAddr>().unwrap()
        );
        assert!(proc_address("0101A8C0:1435", false).is_none());
        assert!(proc_address("malformed:00", true).is_none());
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn same_process_matches_the_scanner_start_time() {
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let _guard = Kill(child);
        // `listeners()` only reports sockets; derive the scanner's start time
        // through the same platform path it uses.
        #[cfg(target_os = "linux")]
        let started_at = {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let (_, tail) = stat.rsplit_once(") ").unwrap();
            let fields: Vec<_> = tail.split_whitespace().collect();
            let (boot, ticks) = linux_clock();
            linux_started_at(&fields, boot, ticks)
        };
        #[cfg(target_os = "macos")]
        let started_at = {
            let output = std::process::Command::new("/bin/ps")
                .args(["-axo", "pid=,ppid=,lstart=,command="])
                .env("LC_ALL", "C")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            text.lines()
                .map(|line| line.split_whitespace().collect::<Vec<_>>())
                .find(|parts| parts.first().and_then(|p| p.parse::<u32>().ok()) == Some(pid))
                .map(|parts| parse_lstart(&parts[2..7]))
                .unwrap()
        };
        assert!(started_at > 0);
        assert!(same_process(pid, started_at));
        assert!(!same_process(pid, started_at + 1000));
        assert!(!same_process(pid, 0));
        drop(_guard);
        assert!(
            !same_process(pid, started_at),
            "a reaped pid no longer matches"
        );
    }
    #[tokio::test]
    async fn requires_an_http_response() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for response in [
                b"SSH-2.0-test\r\n".as_slice(),
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
            ] {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut input = [0; 512];
                let _ = client.read(&mut input).await;
                client.write_all(response).await.unwrap();
            }
        });
        assert!(!is_http(address).await);
        assert!(is_http(address).await);
        task.await.unwrap();
    }
}
