//! Worktree environment (IM17, docs/design/worktree-environment.md): what a
//! new worktree gets besides the tracked files. Files named by the project's
//! `.worktreeinclude`, copied from the project's own checkout; variables per
//! project, set for agent turns, terminals and Actions on the device that owns
//! the project; and the Action that runs before a worktree is removed.
//!
//! A variable's value stays on that device: it never goes into a session doc,
//! a journal or the account relay, and a paired device gets names only.

use serde::{Deserialize, Serialize};

/// The file at the repository root that names what a new worktree copies.
/// Claude Code's desktop app reads the same file the same way.
pub const WORKTREE_INCLUDE_FILE: &str = ".worktreeinclude";
/// What "Create" in Settings → Projects writes.
pub const WORKTREE_INCLUDE_TEMPLATE: &str = "# Files Halterio copies from this checkout into each new worktree.\n# One gitignore-style pattern per line. Only files Git ignores or\n# doesn’t track are copied; a tracked file is never overwritten.\n.env*\n";

/// A single file larger than this isn't copied.
pub const MAX_INCLUDE_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// The copy stops adding files once it has copied this much.
pub const MAX_INCLUDE_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
/// The copy stops after this many files.
pub const MAX_INCLUDE_FILES: usize = 1_000;
/// How many copied and skipped paths a report names (the counts are exact).
pub const MAX_REPORTED_PATHS: usize = 20;

/// The most variables one project can have.
pub const MAX_PROJECT_VARIABLES: usize = 200;
pub const MAX_VARIABLE_NAME_BYTES: usize = 128;
pub const MAX_VARIABLE_VALUE_BYTES: usize = 32 * 1024;
/// The longest a removal waits for the teardown Action.
pub const TEARDOWN_TIMEOUT_SECS: u64 = 120;

/// `GetProjectEnvironment`'s reply. Names only: a value is read with
/// `RevealProjectVariable`, which only this device's own app may call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnvironmentSnapshot {
    pub space_id: String,
    /// Sorted.
    pub variables: Vec<String>,
    /// Whether the project's checkout has a `.worktreeinclude`.
    pub worktree_include: bool,
}

/// One name and value pair to set (`SetProjectVariables`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectVariable {
    pub name: String,
    pub value: String,
}

/// Hand-written so a `{:?}` never prints a value.
impl std::fmt::Debug for ProjectVariable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectVariable")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Why a file `.worktreeinclude` matched wasn't copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IncludeSkipReason {
    /// The new worktree already has something at that path (Git tracks it
    /// on that branch, or the checkout made it).
    Exists,
    /// A symlink in the project's checkout: it isn't copied or followed.
    Symlink,
    /// Not a regular file (a socket, a device).
    NotAFile,
    /// Over [`MAX_INCLUDE_FILE_BYTES`].
    TooLarge,
    /// Copying it would pass [`MAX_INCLUDE_TOTAL_BYTES`] or
    /// [`MAX_INCLUDE_FILES`].
    OverLimit,
    /// Its folder in the new worktree leads outside it (a symlink).
    Outside,
    /// Reading or writing it failed.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncludeSkip {
    pub path: String,
    pub reason: IncludeSkipReason,
}

/// What `.worktreeinclude` copied into a new worktree. Paths are relative to
/// the repository root and use `/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeIncludeReport {
    /// The first [`MAX_REPORTED_PATHS`] copied paths.
    pub copied: Vec<String>,
    pub copied_count: usize,
    pub copied_bytes: u64,
    /// The first [`MAX_REPORTED_PATHS`] skips.
    pub skipped: Vec<IncludeSkip>,
    pub skipped_count: usize,
    /// Reading `.worktreeinclude` or listing the files failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl WorktreeIncludeReport {
    pub fn is_empty(&self) -> bool {
        self.copied_count == 0 && self.skipped_count == 0 && self.error.is_none()
    }

    /// The short note a session shows, or `None` when nothing matched.
    pub fn note(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        if self.copied_count > 0 {
            parts.push(format!(
                "Copied {} into the new worktree.",
                name_list(&self.copied, self.copied_count, "file")
            ));
        }
        if self.skipped_count > 0 {
            let first = &self.skipped[0];
            let why = match first.reason {
                IncludeSkipReason::Exists => "the worktree already has it",
                IncludeSkipReason::Symlink => "it’s a symlink",
                IncludeSkipReason::NotAFile => "it isn’t a regular file",
                IncludeSkipReason::TooLarge => "it’s over 10 MB",
                IncludeSkipReason::OverLimit => "the copy reached its 100 MB or 1,000 file limit",
                IncludeSkipReason::Outside => "its folder leads outside the worktree",
                IncludeSkipReason::Failed => "copying it failed",
            };
            if self.skipped_count == 1 {
                parts.push(format!("Skipped {}: {why}.", first.path));
            } else {
                parts.push(format!(
                    "Skipped {} files, {} because {why}.",
                    self.skipped_count, first.path
                ));
            }
        }
        if let Some(error) = &self.error {
            parts.push(format!("Couldn’t read .worktreeinclude: {error}"));
        }
        Some(parts.join(" "))
    }
}

fn name_list(names: &[String], count: usize, noun: &str) -> String {
    match (names, count) {
        ([one], 1) => one.clone(),
        ([a, b], 2) => format!("{a} and {b}"),
        ([a, b, c], 3) => format!("{a}, {b} and {c}"),
        _ => format!("{count} {noun}s"),
    }
}

/// What the Action marked "run before a worktree is removed" did. The
/// removal went ahead either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeTeardownReport {
    pub action_name: String,
    pub ok: bool,
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The end of its output, for a failure.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    /// It couldn't start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Why `name` can't be a project variable, or `Ok`.
pub fn check_variable_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("A variable needs a name".into());
    }
    if name.len() > MAX_VARIABLE_NAME_BYTES {
        return Err(format!(
            "A variable name can be at most {MAX_VARIABLE_NAME_BYTES} characters"
        ));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or('0');
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!(
            "{name} isn’t a variable name: use letters, digits and _, not starting with a digit"
        ));
    }
    if name == "PATH" || name.starts_with("HALTERIO_") {
        return Err(format!(
            "{name} is set by Halterio and can’t be a project variable"
        ));
    }
    Ok(())
}

/// Why `value` can't be a variable's value, or `Ok`.
pub fn check_variable_value(value: &str) -> Result<(), String> {
    if value.len() > MAX_VARIABLE_VALUE_BYTES {
        return Err("A variable’s value can be at most 32 KB".into());
    }
    if value.contains('\0') {
        return Err("A variable’s value can’t contain a NUL character".into());
    }
    Ok(())
}

/// The pairs in a `.env` file, in order: `NAME=value` lines, an optional
/// `export `, `#` comments, single-quoted values taken as they are,
/// double-quoted ones with `\n`, `\"` and `\\` and which may span lines, and
/// unquoted ones trimmed, with a ` #` comment cut off. A line that isn't a
/// pair is an error naming its line number (never its text, which could be a
/// secret).
pub fn parse_dotenv(text: &str) -> Result<Vec<ProjectVariable>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out: Vec<ProjectVariable> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut ix = 0;
    while ix < lines.len() {
        let line_no = ix + 1;
        let line = lines[ix].trim();
        ix += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, rest)) = line.split_once('=') else {
            return Err(format!("Line {line_no} isn’t NAME=value"));
        };
        let name = name.trim();
        check_variable_name(name).map_err(|err| format!("Line {line_no}: {err}"))?;
        let rest = rest.trim_start();
        let value = if let Some(body) = rest.strip_prefix('\'') {
            match body.find('\'') {
                Some(end) => body[..end].to_string(),
                None => return Err(format!("Line {line_no} has no closing quote")),
            }
        } else if let Some(body) = rest.strip_prefix('"') {
            let mut raw = body.to_string();
            loop {
                if let Some(end) = closing_double_quote(&raw) {
                    raw.truncate(end);
                    break;
                }
                if ix >= lines.len() {
                    return Err(format!("Line {line_no} has no closing quote"));
                }
                raw.push('\n');
                raw.push_str(lines[ix]);
                ix += 1;
            }
            unescape_double(&raw)
        } else {
            let value = match rest.find(" #") {
                Some(at) => &rest[..at],
                None => rest,
            };
            value.trim_end().to_string()
        };
        check_variable_value(&value).map_err(|err| format!("Line {line_no}: {err}"))?;
        out.retain(|existing| existing.name != name);
        out.push(ProjectVariable {
            name: name.to_string(),
            value,
        });
    }
    Ok(out)
}

fn closing_double_quote(raw: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in raw.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(at),
            _ => {}
        }
    }
    None
}

fn unescape_double(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(text: &str) -> Vec<(String, String)> {
        parse_dotenv(text)
            .unwrap()
            .into_iter()
            .map(|v| (v.name, v.value))
            .collect()
    }

    #[test]
    fn dotenv_reads_the_usual_forms() {
        let text = "# comment\n\nA=1\nexport B = two words  # note\nC='single # kept'\nD=\"x\\ny \\\"q\\\"\"\nE=\nA=again\n";
        assert_eq!(
            pairs(text),
            vec![
                ("B".into(), "two words".into()),
                ("C".into(), "single # kept".into()),
                ("D".into(), "x\ny \"q\"".into()),
                ("E".into(), String::new()),
                ("A".into(), "again".into()),
            ]
        );
    }

    #[test]
    fn dotenv_double_quotes_span_lines() {
        let text = "KEY=\"-----BEGIN\nabc\n-----END\"\nNEXT=1\n";
        assert_eq!(
            pairs(text),
            vec![
                ("KEY".into(), "-----BEGIN\nabc\n-----END".into()),
                ("NEXT".into(), "1".into()),
            ]
        );
    }

    #[test]
    fn dotenv_errors_name_the_line_not_its_text() {
        let err = parse_dotenv("A=1\nsecret-without-equals\n").unwrap_err();
        assert_eq!(err, "Line 2 isn’t NAME=value");
        assert!(parse_dotenv("1A=x").unwrap_err().starts_with("Line 1:"));
        assert!(
            parse_dotenv("A=\"open")
                .unwrap_err()
                .contains("closing quote")
        );
    }

    #[test]
    fn names_halterio_owns_are_refused() {
        assert!(check_variable_name("DATABASE_URL").is_ok());
        assert!(check_variable_name("_x1").is_ok());
        assert!(check_variable_name("PATH").is_err());
        assert!(check_variable_name("HALTERIO_PROJECT_ROOT").is_err());
        assert!(check_variable_name("A-B").is_err());
        assert!(check_variable_name("").is_err());
        assert!(check_variable_value("a\0b").is_err());
    }

    #[test]
    fn debug_never_prints_a_value() {
        let v = ProjectVariable {
            name: "TOKEN".into(),
            value: "hunter2".into(),
        };
        assert!(!format!("{v:?}").contains("hunter2"));
    }

    #[test]
    fn notes_say_what_was_copied_and_skipped() {
        let mut report = WorktreeIncludeReport::default();
        assert_eq!(report.note(), None);
        report.copied = vec![".env".into(), ".env.local".into()];
        report.copied_count = 2;
        assert_eq!(
            report.note().unwrap(),
            "Copied .env and .env.local into the new worktree."
        );
        report.skipped = vec![IncludeSkip {
            path: "big.bin".into(),
            reason: IncludeSkipReason::TooLarge,
        }];
        report.skipped_count = 1;
        assert_eq!(
            report.note().unwrap(),
            "Copied .env and .env.local into the new worktree. Skipped big.bin: it’s over 10 MB."
        );
    }
}
