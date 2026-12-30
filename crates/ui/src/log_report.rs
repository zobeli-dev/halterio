//! Halterio's own logs, ready to be shown to someone else: their newest
//! lines, with tokens, keys, email addresses and the home folder taken out.
//! `halterio triage` puts them in its bundle, and "Report a problem" in one
//! file for the person to attach ([`write`]).

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

/// How much of a log's end is read, at most, to find its last lines.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// How many of the newest lines of each log a report holds.
const REPORT_LINES: usize = 500;
pub const REPORT_FILE: &str = "halterio-logs.txt";

/// Write the newest lines of every log, redacted, to one text file in the
/// data folder, over the one from the last report. `about` is its first line.
pub fn write(data_dir: &Path, about: &str, home: Option<&Path>) -> std::io::Result<PathBuf> {
    let mut text = format!("{about}\n");
    for log in log_files(data_dir) {
        let name = log.file_name().unwrap_or_default().to_string_lossy();
        text.push_str(&format!("\n===== {name} =====\n"));
        text.push_str(&redact(&tail_lines(&log, REPORT_LINES)?, home));
    }
    let dir = data_dir.join("reports");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(REPORT_FILE);
    std::fs::write(&path, text)?;
    Ok(path)
}

/// The logs a person would be asked for: every `*.log` and `*.log.old` in
/// `{data_dir}/logs`, and the service's `daemon.log`, newest name order.
pub fn log_files(data_dir: &Path) -> Vec<PathBuf> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(data_dir.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".log") || n.ends_with(".log.old"))
        })
        .collect();
    logs.sort();
    let daemon = data_dir.join("daemon.log");
    if daemon.is_file() {
        logs.push(daemon);
    }
    logs
}

/// The last `lines` lines of a file, reading at most its last
/// [`TAIL_BYTES`]: a log can be large, and only its end matters here.
pub fn tail_lines(path: &Path, lines: usize) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // A cut in the middle of a line leaves half a line: drop it.
    let text = if start > 0 {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    let all: Vec<&str> = text.lines().collect();
    let mut tail = all[all.len().saturating_sub(lines)..].join("\n");
    if !tail.is_empty() {
        tail.push('\n');
    }
    Ok(tail)
}

/// Tokens, keys, codes and urls' secrets out (the harness redactor), then
/// what is personal ([`redact_personal`]).
pub fn redact(text: &str, home: Option<&Path>) -> String {
    redact_personal(&halterio_harness::redact::redact_output(text), home)
}

/// The home folder as `~` and email addresses as `[email]`, so a draft
/// carries neither the person's name nor their account.
pub fn redact_personal(text: &str, home: Option<&Path>) -> String {
    let mut text = mask_emails(text);
    if let Some(home) = home.and_then(|h| h.to_str()).filter(|h| h.len() > 1) {
        let home = home.trim_end_matches(['/', '\\']);
        // As it is, escaped (Rust's debug output, JSON), and with the slashes
        // some tools write on Windows.
        for form in [
            home.replace('\\', "\\\\"),
            home.replace('\\', "/"),
            home.to_owned(),
        ] {
            text = text.replace(&form, "~");
        }
    }
    text
}

/// `name@host.tld` → `[email]`: a run of address characters on both sides
/// of an `@`, with a dot in the host part.
fn mask_emails(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let host = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let start = out
                .char_indices()
                .rev()
                .take_while(|(_, c)| local(*c))
                .last()
                .map(|(at, _)| at);
            let end = (i + 1..chars.len())
                .find(|&j| !host(chars[j]))
                .unwrap_or(chars.len());
            let domain: String = chars[i + 1..end].iter().collect();
            let domain = domain.trim_end_matches('.');
            if let Some(start) = start
                && domain.contains('.')
            {
                out.truncate(start);
                out.push_str("[email]");
                // A sentence's full stop after the address stays.
                i += 1 + domain.chars().count();
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_holds_every_log_without_what_is_personal() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        std::fs::create_dir(data.join("logs")).unwrap();
        std::fs::write(
            data.join("logs/halterio-engine.log"),
            "token=sk-ant-api03-SECRETSECRETSECRETSECRET\nopened /home/ada/repo for ada@example.com\n",
        )
        .unwrap();
        std::fs::write(data.join("daemon.log"), "daemon up\n").unwrap();
        let home = Some(Path::new("/home/ada"));
        let path = write(data, "Halterio 9.9.9", home).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("Halterio 9.9.9\n"), "{text}");
        assert!(text.contains("===== halterio-engine.log ====="), "{text}");
        assert!(text.contains("===== daemon.log =====\ndaemon up\n"), "{text}");
        assert!(text.contains("opened ~/repo for [email]"), "{text}");
        assert!(!text.contains("SECRETSECRET") && !text.contains("ada"), "{text}");
        // The next report replaces it.
        std::fs::remove_file(data.join("daemon.log")).unwrap();
        assert_eq!(write(data, "Halterio 9.9.9", home).unwrap(), path);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("daemon"));
    }

    #[test]
    fn a_windows_home_is_replaced_however_it_is_written() {
        let home = Some(Path::new(r"C:\Users\ada"));
        assert_eq!(
            redact_personal(r#"C:\Users\ada\x "C:\\Users\\ada\\x" C:/Users/ada/x"#, home),
            r#"~\x "~\\x" ~/x"#
        );
    }

    #[test]
    fn a_long_log_is_read_from_its_end_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let line = "x".repeat(99);
        let mut text = String::new();
        while (text.len() as u64) < TAIL_BYTES + 10_000 {
            text.push_str(&line);
            text.push('\n');
        }
        text.push_str("the end\n");
        std::fs::write(&path, &text).unwrap();
        let tail = tail_lines(&path, 3).unwrap();
        assert_eq!(tail, format!("{line}\n{line}\nthe end\n"));
        // More lines than the window holds: whole lines only.
        let all = tail_lines(&path, usize::MAX).unwrap();
        assert!(all.lines().all(|l| l == line || l == "the end"));
    }

    #[test]
    fn emails_are_masked_and_our_reports_keep_their_values() {
        assert_eq!(
            mask_emails("Auth: signed in as ada.l+x@example.co.uk. Done; me@host stays"),
            "Auth: signed in as [email]. Done; me@host stays"
        );
        assert_eq!(mask_emails("@scope/pkg a@b.c"), "@scope/pkg [email]");
        // `halterio status` as the bundle keeps it, and as the harness
        // redactor would have left it.
        let status = "Auth:     signed out (optional in local-only mode)\n";
        assert_eq!(redact_personal(status, None), status);
        assert_ne!(redact(status, None), status);
    }

    #[test]
    fn home_is_replaced_but_a_root_home_is_left_alone() {
        assert_eq!(
            redact("/home/ada/x and /home/ada", Some(Path::new("/home/ada/"))),
            "~/x and ~"
        );
        assert_eq!(redact("/etc/x", Some(Path::new("/"))), "/etc/x");
    }
}
