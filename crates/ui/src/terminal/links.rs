//! Links in terminal output (IM19): which text under the pointer is a web
//! link or a file path, where that path is on the terminal's device, and the
//! target Halterio's file-link opener takes for it.
//!
//! Pure functions over one logical line's text ([`super::grid_text`]); the
//! panel only ever asks about the line under the pointer, and only while the
//! link modifier is held. Detection is deliberately permissive — "a path
//! shape" — because a path only becomes a link once the file exists, which
//! the panel checks (once per path, cached) on the terminal's own device.
//!
//! Path shapes: `src/main.rs`, `src/main.rs:12`, `src/main.rs:12:3`,
//! `./a.rs`, `../a.rs`, `/abs/a.rs`, `~/a.rs`, `Cargo.toml`, `"a b.rs":3`,
//! `'a b.rs'`, `a\ b.rs` (escaped space), `(src/a.rs:4)`, MSVC's
//! `src\a.cpp(12,3)`, and Windows paths (`C:\x\a.rs:4`, `C:/x/a.rs`,
//! `src\a.rs`, `\\server\share\a.rs`). Web links: `http://` and `https://`.

use std::ops::Range;

/// What a piece of terminal text links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    /// A web address (validated again by the opener).
    Url(String),
    /// A file path as printed: relative to the terminal's directory or
    /// absolute on its device, with the line and column it named.
    Path(PathRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRef {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// A link found in a line: the bytes to underline and what they open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLink {
    pub bytes: Range<usize>,
    pub kind: LinkKind,
}

/// The link covering byte `at` of `text`, if any. Web links win over paths
/// (a URL is full of slashes).
pub fn link_at(text: &str, at: usize) -> Option<FoundLink> {
    if at >= text.len() || !text.is_char_boundary(at) {
        return None;
    }
    if let Some(url) = url_at(text, at) {
        return Some(url);
    }
    quoted_path_at(text, at).or_else(|| path_at(text, at))
}

// ---------------------------------------------------------------------------
// Web links
// ---------------------------------------------------------------------------

fn url_at(text: &str, at: usize) -> Option<FoundLink> {
    for (sep, _) in text.match_indices("://") {
        let start = text[..sep]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            .last()
            .map_or(sep, |(ix, _)| ix);
        let scheme = text[start..sep].to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            continue;
        }
        if start > at {
            break;
        }
        let rest = &text[sep + 3..];
        let len = rest
            .find(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`|".contains(c))
            .unwrap_or(rest.len());
        let mut end = sep + 3 + len;
        end = trim_url_end(text, start, end);
        if end <= sep + 3 {
            continue;
        }
        if (start..end).contains(&at) {
            return Some(FoundLink {
                bytes: start..end,
                kind: LinkKind::Url(text[start..end].to_owned()),
            });
        }
    }
    None
}

/// Drop sentence punctuation after a URL and a closing bracket it did not
/// open: `(see https://x.dev/a_(b))` keeps `_(b)` but not the last `)`.
fn trim_url_end(text: &str, start: usize, mut end: usize) -> usize {
    loop {
        let Some(last) = text[start..end].chars().next_back() else {
            return end;
        };
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' | ']' | '}' => {
                let open = match last {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                let body = &text[start..end];
                body.matches(open).count() < body.matches(last).count()
            }
            _ => false,
        };
        if !trim {
            return end;
        }
        end -= last.len_utf8();
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Characters that end an unquoted path, unless escaped with `\`.
fn is_separator(c: char) -> bool {
    c.is_whitespace() || c.is_control() || "\"'`<>|;{}[]()".contains(c)
}

/// A path in quotes around `at`: `"a b.rs"`, `'a b.rs':12`.
fn quoted_path_at(text: &str, at: usize) -> Option<FoundLink> {
    for quote in ['"', '\''] {
        let Some(open) = text[..at].rfind(quote) else {
            continue;
        };
        // An opening quote: an even number of the same quote before it.
        if text[..open].matches(quote).count() % 2 != 0 {
            continue;
        }
        let Some(close) = text[at..].find(quote).map(|ix| at + ix) else {
            continue;
        };
        let inner = &text[open + 1..close];
        if inner.is_empty() || inner.trim() != inner {
            continue;
        }
        let (line, column, suffix) = colon_suffix_after(&text[close + 1..]);
        let candidate = PathRef {
            path: inner.to_owned(),
            line,
            column,
        };
        if !looks_like_path(&candidate) {
            continue;
        }
        // The underline runs over the closing quote only to reach a suffix.
        let end = if suffix == 0 {
            close
        } else {
            close + 1 + suffix
        };
        return Some(FoundLink {
            bytes: open + 1..end,
            kind: LinkKind::Path(candidate),
        });
    }
    None
}

/// `:12` or `:12:3` right after a closing quote; returns the bytes it took.
fn colon_suffix_after(rest: &str) -> (Option<u32>, Option<u32>, usize) {
    let mut taken = 0;
    let mut numbers = Vec::new();
    while numbers.len() < 2 {
        let tail = &rest[taken..];
        let Some(digits) = tail.strip_prefix(':') else {
            break;
        };
        let len = digits.bytes().take_while(u8::is_ascii_digit).count();
        let Some(number) = digits[..len].parse::<u32>().ok().filter(|n| *n > 0) else {
            break;
        };
        numbers.push(number);
        taken += 1 + len;
    }
    (numbers.first().copied(), numbers.get(1).copied(), taken)
}

fn path_at(text: &str, at: usize) -> Option<FoundLink> {
    let here = text[at..].chars().next()?;
    if is_separator(here) && !escaped(text, at) {
        return None;
    }
    // Grow left and right over path characters; a separator after `\` is
    // part of the name (`a\ b.rs`).
    let mut start = at;
    while let Some(prev) = text[..start].chars().next_back() {
        let ix = start - prev.len_utf8();
        if is_separator(prev) && !escaped(text, ix) {
            break;
        }
        start = ix;
    }
    let mut end = at;
    while let Some(next) = text[end..].chars().next() {
        if is_separator(next) && !escaped(text, end) {
            break;
        }
        end += next.len_utf8();
    }
    // `--manifest-path=Cargo.toml`: the value is the path.
    if text[start..end].starts_with('-')
        && let Some(eq) = text[start..end].find('=')
    {
        start += eq + 1;
    }
    // Sentence punctuation after a path is not part of it.
    while let Some(last) = text[start..end].chars().next_back() {
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
            end -= 1;
        } else {
            break;
        }
    }
    if start >= end || !(start..end).contains(&at) {
        return None;
    }
    let token = &text[start..end];
    let (raw, mut line, mut column) = split_line_suffix(token);
    let mut bytes = start..end;
    // MSVC and friends: `src\a.cpp(12,3)` / `a.cs(12)`.
    if line.is_none()
        && let Some((l, c, taken)) = paren_suffix(&text[end..])
    {
        line = Some(l);
        column = c;
        bytes.end += taken;
    }
    let path = if windows_like(raw) {
        raw.to_owned()
    } else {
        unescape(raw)
    };
    let candidate = PathRef { path, line, column };
    looks_like_path(&candidate).then(|| FoundLink {
        bytes,
        kind: LinkKind::Path(candidate),
    })
}

/// Whether the character at `ix` is escaped by a backslash before it.
fn escaped(text: &str, ix: usize) -> bool {
    ix > 0 && text.as_bytes()[ix - 1] == b'\\' && !windows_like(&text[..ix])
}

/// `path:12` or `path:12:3`, from the end; line and column start at 1.
fn split_line_suffix(token: &str) -> (&str, Option<u32>, Option<u32>) {
    fn last_number(s: &str) -> Option<(&str, u32)> {
        let (head, digits) = s.rsplit_once(':')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || head.is_empty() {
            return None;
        }
        let n = digits.parse::<u32>().ok().filter(|n| *n > 0)?;
        Some((head, n))
    }
    match last_number(token) {
        Some((head, last)) => match last_number(head) {
            Some((path, line)) => (path, Some(line), Some(last)),
            None => (head, Some(last), None),
        },
        None => (token, None, None),
    }
}

/// `(12)` or `(12,3)` right after a path; returns the bytes it took.
fn paren_suffix(rest: &str) -> Option<(u32, Option<u32>, usize)> {
    let inner = rest.strip_prefix('(')?;
    let close = inner.find(')')?;
    let body = &inner[..close];
    let (line, column) = match body.split_once(',') {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (body.trim(), None),
    };
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    let line = number(line)?;
    let column = match column {
        Some(column) => Some(number(column)?),
        None => None,
    };
    Some((line, column, close + 2))
}

/// `a\ b\(1\).rs` → `a b(1).rs`. Only escapes a shell would print.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && (next.is_whitespace() || "()[]{}'\"&;|<>`$!*?#\\".contains(next))
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// A Windows path: a drive (`C:\`, `C:/`), a UNC root (`\\server`), or a
/// backslash between name characters (`src\main.rs`).
pub fn windows_like(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        return true;
    }
    if path.starts_with("\\\\") {
        return true;
    }
    b.windows(2)
        .any(|w| w[0] == b'\\' && (w[1].is_ascii_alphanumeric() || matches!(w[1], b'.' | b'_')))
}

/// A path shape worth checking on disk: it has a directory part, a file
/// extension, or a line number. Rules out bare words, flags, and URLs.
fn looks_like_path(candidate: &PathRef) -> bool {
    let path = candidate.path.as_str();
    if path.is_empty() || path.len() > 4096 || path.starts_with('-') {
        return false;
    }
    if path.starts_with('~') && !path.starts_with("~/") {
        return false;
    }
    // A URL scheme (but not a drive letter).
    if let Some((scheme, _)) = path.split_once(':')
        && scheme.len() > 1
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.is_empty() || name.chars().all(|c| c == '.') {
        return false;
    }
    let has_dir = path.contains('/') || path.contains('\\');
    let has_ext = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && !ext.is_empty()
            && ext
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            && ext.chars().any(|c| c.is_alphabetic())
    });
    has_dir || has_ext || candidate.line.is_some()
}

// ---------------------------------------------------------------------------
// Resolution and opening
// ---------------------------------------------------------------------------

/// The absolute path `path` names on the terminal's device: as is when
/// absolute, under `home` for `~/`, else under `cwd`. `.` and `..` resolve
/// lexically (the device's filesystem decides about symlinks when it is
/// asked whether the file exists). `None` when there is nothing to resolve
/// against.
pub fn resolve(path: &str, cwd: Option<&str>, home: Option<&str>) -> Option<String> {
    if path.starts_with('/') {
        return Some(normalize_posix(path));
    }
    if windows_like(path) && (path.starts_with("\\\\") || path.as_bytes().get(1) == Some(&b':')) {
        return Some(normalize_windows(path));
    }
    if let Some(rest) = path.strip_prefix("~/") {
        let home = home.filter(|home| !home.is_empty())?;
        return resolve(rest, Some(home), None);
    }
    let cwd = cwd.filter(|cwd| !cwd.is_empty())?;
    if windows_like(cwd) {
        Some(normalize_windows(&format!("{cwd}\\{path}")))
    } else {
        if windows_like(path) {
            // `src\a.rs` printed on a POSIX device is a file name with a
            // backslash in it, which nobody means.
            return None;
        }
        Some(normalize_posix(&format!("{cwd}/{path}")))
    }
}

fn normalize_posix(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

fn normalize_windows(path: &str) -> String {
    let (prefix, rest) = if let Some(rest) = path.strip_prefix("\\\\") {
        // `\\server\share` keeps both as its root.
        let mut it = rest.splitn(3, ['\\', '/']);
        let server = it.next().unwrap_or_default();
        let share = it.next().unwrap_or_default();
        (
            format!("\\\\{server}\\{share}"),
            it.next().unwrap_or_default(),
        )
    } else {
        (path[..2].to_ascii_uppercase(), &path[2..])
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("{prefix}\\{}", parts.join("\\"))
}

/// The target [`crate::workspace_links`] opens for an absolute device path:
/// a `file://` URL for a POSIX path (inside a session root it opens editable,
/// outside read-only), and for a Windows path the path relative to the first
/// root that holds it, since file links are POSIX-only. `None` when a
/// Windows path is under no root.
pub fn open_target(
    absolute: &str,
    line: Option<u32>,
    column: Option<u32>,
    roots: &[&str],
) -> Option<String> {
    let anchor = match (line, column) {
        (Some(line), Some(column)) => format!(":{line}:{column}"),
        (Some(line), None) => format!(":{line}"),
        _ => String::new(),
    };
    if absolute.starts_with('/') {
        return Some(format!(
            "file://{}{anchor}",
            crate::workspace_links::percent_encode_path(absolute)
        ));
    }
    let flat = |s: &str| {
        s.replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    };
    let target = absolute.replace('\\', "/");
    let lowered = flat(absolute);
    roots.iter().find_map(|root| {
        let root = flat(root);
        let rest = lowered.strip_prefix(&root)?.strip_prefix('/')?;
        let relative = &target[target.len() - rest.len()..];
        (!relative.is_empty()).then(|| format!("{relative}{anchor}"))
    })
}

/// What an OSC 8 hyperlink opens: `file://host/path` is a file on the
/// terminal's device (the host is the device's own name), `http(s)` a web
/// link; anything else is not opened.
pub fn osc8_kind(uri: &str) -> Option<LinkKind> {
    if let Some(rest) = uri.strip_prefix("file://") {
        let path = &rest[rest.find('/')?..];
        let path = crate::workspace_links::percent_decode_path(path)?;
        return Some(LinkKind::Path(PathRef {
            path,
            line: None,
            column: None,
        }));
    }
    let lower = uri.get(..8).unwrap_or(uri).to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        .then(|| LinkKind::Url(uri.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str, line: Option<u32>, column: Option<u32>) -> LinkKind {
        LinkKind::Path(PathRef {
            path: p.into(),
            line,
            column,
        })
    }

    /// The link under the first occurrence of `needle` in `text`.
    fn under(text: &str, needle: &str) -> Option<(String, LinkKind)> {
        let at = text.find(needle).expect("needle in text");
        link_at(text, at).map(|found| (text[found.bytes].to_owned(), found.kind))
    }

    #[test]
    fn paths_with_line_and_column() {
        let text = "  --> src/main.rs:12:3";
        assert_eq!(
            under(text, "main"),
            Some((
                "src/main.rs:12:3".into(),
                path("src/main.rs", Some(12), Some(3))
            ))
        );
        assert_eq!(
            under("error at src/lib.rs:7: oops", "lib"),
            Some(("src/lib.rs:7".into(), path("src/lib.rs", Some(7), None)))
        );
        assert_eq!(
            under("see Cargo.toml.", "Cargo"),
            Some(("Cargo.toml".into(), path("Cargo.toml", None, None)))
        );
        assert_eq!(
            under("Makefile:3: *** missing separator", "Make"),
            Some(("Makefile:3".into(), path("Makefile", Some(3), None)))
        );
        // A line number of 0 is not a line.
        assert_eq!(
            under("a/b.rs:0", "b"),
            Some(("a/b.rs:0".into(), path("a/b.rs:0", None, None)))
        );
    }

    #[test]
    fn paths_in_quotes_and_parentheses() {
        assert_eq!(
            under(r#"open "my file.rs":4 now"#, "file"),
            Some(("my file.rs\":4".into(), path("my file.rs", Some(4), None)))
        );
        assert_eq!(
            under("cp 'dir/a b.txt' x", "a b"),
            Some(("dir/a b.txt".into(), path("dir/a b.txt", None, None)))
        );
        assert_eq!(
            under("(src/app.rs:40)", "app"),
            Some(("src/app.rs:40".into(), path("src/app.rs", Some(40), None)))
        );
        assert_eq!(
            under("[./x.ts]", "x"),
            Some(("./x.ts".into(), path("./x.ts", None, None)))
        );
    }

    #[test]
    fn escaped_spaces_stay_in_the_path() {
        assert_eq!(
            under(r"ls My\ Documents/notes.md now", "Doc"),
            Some((
                r"My\ Documents/notes.md".into(),
                path("My Documents/notes.md", None, None)
            ))
        );
        assert_eq!(
            under(r"a\(1\).rs", "a"),
            Some((r"a\(1\).rs".into(), path("a(1).rs", None, None)))
        );
    }

    #[test]
    fn windows_paths() {
        assert_eq!(
            under(r"error in C:\work\app\src\main.rs:12:3", "main"),
            Some((
                r"C:\work\app\src\main.rs:12:3".into(),
                path(r"C:\work\app\src\main.rs", Some(12), Some(3))
            ))
        );
        assert_eq!(
            under(r"src\widget.cpp(42,7): error C2065", "widget"),
            Some((
                r"src\widget.cpp(42,7)".into(),
                path(r"src\widget.cpp", Some(42), Some(7))
            ))
        );
        assert_eq!(
            under(r"Program.cs(9): warning", "Program"),
            Some(("Program.cs(9)".into(), path("Program.cs", Some(9), None)))
        );
        assert_eq!(
            under("C:/work/a.rs", "a.rs"),
            Some(("C:/work/a.rs".into(), path("C:/work/a.rs", None, None)))
        );
        assert_eq!(
            under(r"\\server\share\b.txt", "b.txt"),
            Some((
                r"\\server\share\b.txt".into(),
                path(r"\\server\share\b.txt", None, None)
            ))
        );
        // A Windows path keeps its backslashes (no shell unescaping).
        assert!(windows_like(r"C:\Program Files\x"));
        assert!(!windows_like(r"My\ Documents"));
    }

    #[test]
    fn words_flags_and_urls_are_not_paths() {
        assert_eq!(under("hello world", "hello"), None);
        assert_eq!(under("ls -la", "-la"), None);
        assert_eq!(under("version 1.2.3", "1.2"), None);
        assert_eq!(under("~user/x", "user"), None);
        assert_eq!(
            under("cargo --manifest-path=crates/ui/Cargo.toml", "ui"),
            Some((
                "crates/ui/Cargo.toml".into(),
                path("crates/ui/Cargo.toml", None, None)
            ))
        );
        assert_eq!(under("a  b", " "), None);
    }

    #[test]
    fn web_links() {
        assert_eq!(
            under("Docs: https://doc.rust-lang.org/cargo/.", "doc."),
            Some((
                "https://doc.rust-lang.org/cargo/".into(),
                LinkKind::Url("https://doc.rust-lang.org/cargo/".into())
            ))
        );
        assert_eq!(
            under("(see https://en.wikipedia.org/wiki/A_(b))", "wiki"),
            Some((
                "https://en.wikipedia.org/wiki/A_(b)".into(),
                LinkKind::Url("https://en.wikipedia.org/wiki/A_(b)".into())
            ))
        );
        // Only http(s): other schemes are neither links nor paths.
        assert_eq!(under("ftp://x.org/a.txt", "x.org"), None);
        assert_eq!(under("javascript://alert(1)", "alert"), None);
    }

    #[test]
    fn resolution_against_the_terminal_directory() {
        assert_eq!(
            resolve("src/main.rs", Some("/repo"), None).as_deref(),
            Some("/repo/src/main.rs")
        );
        assert_eq!(
            resolve("../other/./a.rs", Some("/repo/sub"), None).as_deref(),
            Some("/repo/other/a.rs")
        );
        assert_eq!(
            resolve("/etc/hosts.txt", None, None).as_deref(),
            Some("/etc/hosts.txt")
        );
        assert_eq!(
            resolve("~/a.md", Some("/repo"), Some("/home/me")).as_deref(),
            Some("/home/me/a.md")
        );
        assert_eq!(resolve("~/a.md", Some("/repo"), None), None);
        assert_eq!(resolve("a.rs", None, None), None);
        // Windows: a drive path as is, a relative path under a Windows cwd.
        assert_eq!(
            resolve(r"c:\work\x\..\a.rs", None, None).as_deref(),
            Some(r"C:\work\a.rs")
        );
        assert_eq!(
            resolve(r"src\a.rs", Some(r"C:\work"), None).as_deref(),
            Some(r"C:\work\src\a.rs")
        );
        assert_eq!(
            resolve("src/a.rs", Some(r"D:\proj\"), None).as_deref(),
            Some(r"D:\proj\src\a.rs")
        );
        assert_eq!(resolve(r"src\a.rs", Some("/repo"), None), None);
        assert_eq!(
            resolve(r"\\srv\share\x\b.txt", None, None).as_deref(),
            Some(r"\\srv\share\x\b.txt")
        );
    }

    #[test]
    fn open_targets_follow_the_file_link_grammar() {
        assert_eq!(
            open_target("/repo/src/a b.rs", Some(12), Some(3), &[]).as_deref(),
            Some("file:///repo/src/a%20b.rs:12:3")
        );
        assert_eq!(
            open_target("/repo/x.rs", None, None, &[]).as_deref(),
            Some("file:///repo/x.rs")
        );
        assert_eq!(
            open_target(r"C:\Work\App\src\a.rs", Some(4), None, &[r"c:\work\app"]).as_deref(),
            Some("src/a.rs:4")
        );
        assert_eq!(
            open_target(r"D:\elsewhere\a.rs", None, None, &[r"C:\work"]),
            None
        );
        // The opener parses what we build.
        let target = open_target("/repo/src/main.rs", Some(12), Some(3), &[]).unwrap();
        let resolved = crate::workspace_links::first_root_owning(&target, ["/repo"]).unwrap();
        assert_eq!(
            resolved,
            crate::workspace_links::FileLinkResolution::Owned {
                root: 0,
                link: crate::workspace_links::WorkspaceFileLink {
                    path: "src/main.rs".into(),
                    line: Some(12),
                    column: Some(3),
                    outside: false,
                },
            }
        );
    }

    #[test]
    fn osc8_targets() {
        assert_eq!(
            osc8_kind("file://mac.local/Users/me/a%20b.txt"),
            Some(path("/Users/me/a b.txt", None, None))
        );
        assert_eq!(osc8_kind("file:///tmp/x"), Some(path("/tmp/x", None, None)));
        assert_eq!(
            osc8_kind("https://example.com/x"),
            Some(LinkKind::Url("https://example.com/x".into()))
        );
        assert_eq!(osc8_kind("ssh://host"), None);
    }
}
