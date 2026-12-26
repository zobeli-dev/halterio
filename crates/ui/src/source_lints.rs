//! Rules over the crate's own source that the compiler can't check.
//!
//! - Contrast: text drawn in `text_muted` faded below 80% fails the identity
//!   doc's 4.5:1 floor (docs/design/halterio-identity.md §2) in Light; the
//!   quiet text tone is `text_faint`, which every first-party theme holds to
//!   4.5:1 on every plane. A fade that is not text (a border, a fill, a
//!   decorative glyph, a disabled control) says so on its line with a
//!   `contrast-exempt:` comment.

use std::path::{Path, PathBuf};

/// Every `.rs` file under `src/`, with its non-test part (test modules and
/// `*tests.rs` files are fixtures, not UI).
fn sources() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            !name.ends_with("tests.rs") && name != "source_lints.rs"
        })
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let code = match text.find("#[cfg(test)]\nmod tests {") {
                Some(at) => text[..at].to_string(),
                None => text,
            };
            (path.strip_prefix(&root).unwrap().to_path_buf(), code)
        })
        .collect()
}

/// `text_muted.opacity(x)` with x below 0.8 on `line`, if any.
fn faded_muted(line: &str) -> Option<f32> {
    let mut rest = line;
    while let Some(at) = rest.find("text_muted.opacity(") {
        rest = &rest[at + "text_muted.opacity(".len()..];
        let end = rest.find(')')?;
        if let Ok(value) = rest[..end].trim().parse::<f32>()
            && value < 0.8
        {
            return Some(value);
        }
    }
    None
}

#[test]
fn quiet_text_uses_faint_not_faded_muted() {
    let mut found = Vec::new();
    for (path, code) in sources() {
        for (ix, line) in code.lines().enumerate() {
            let Some(value) = faded_muted(line) else {
                continue;
            };
            if line.contains("contrast-exempt:")
                || line.contains("border_color(")
                || line.contains(".bg(")
            {
                continue;
            }
            found.push(format!(
                "{}:{}: text_muted.opacity({value})",
                path.display(),
                ix + 1
            ));
        }
    }
    assert!(
        found.is_empty(),
        "text in text_muted below 80% fails 4.5:1; use theme.text_faint (or mark a \
         non-text use `// contrast-exempt: <why>`):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_contrast_rule_reads_fades() {
    assert_eq!(
        faded_muted(".text_color(theme.text_muted.opacity(0.5))"),
        Some(0.5)
    );
    assert_eq!(
        faded_muted(".text_color(theme.text_muted.opacity(0.8))"),
        None
    );
    assert_eq!(faded_muted(".text_color(theme.text_muted)"), None);
}

// ---------------------------------------------------------------------------
// Apostrophes: user-visible text uses ’ (docs/design/halterio-identity.md,
// the UI vocabulary of PR #186). Logs, assertions and text an agent or a
// customization reads keep the straight one; those are skipped by the macro
// they sit in, or listed in `STRAIGHT_APOSTROPHES_KEPT` with the reason.
// ---------------------------------------------------------------------------

/// (file, a fragment of the literal): strings that keep `'` on purpose.
const STRAIGHT_APOSTROPHES_KEPT: &[(&str, &str)] = &[
    // Needles matching engine text, not text shown.
    ("user_error.rs", "Couldn't"),
    ("user_error.rs", "Can't"),
    // Read by agents: prompts, comment blocks, design-tool answers.
    ("comments.rs", "page's address"),
    ("comments.rs", "it belongs to"),
    ("design_command.rs", "what's off"),
    ("pull_request_handoff.rs", "Review this pull request"),
    ("computer_use_command.rs", "Use Computer Use to do this"),
    ("shell/design_pane/edit.rs", "Implement the design in"),
    // Script run in a page, not text.
    ("design/model.rs", "document.fonts.ready"),
    ("design/mod.rs", "The design isn't open on screen."),
    ("design/mod.rs", "The snapshot isn't a PNG."),
    ("design/linux.rs", "The snapshot isn't a PNG."),
    ("design/model.rs", "The snapshot isn't a PNG."),
    ("html_page/renderer.rs", "The snapshot isn't a PNG."),
    ("design/macos.rs", "The renderer's window has no view"),
    ("customizations/snapshot.rs", "macOS didn't give a picture"),
    ("customizations/snapshot.rs", "The window's picture"),
    // Read by a customization's code (wire text).
    ("customizations/mod.rs", "offline: Halterio's engine"),
    // An internal error that only reaches the log.
    ("visuals.rs", "the shader's frame"),
    // A fixture's commit message, written as a person would.
    ("shell/commit_dialog.rs", "the Changes pane"),
];

/// Every string literal in `code` with the line it starts on. A small lexer:
/// comments, char literals and lifetimes are skipped, raw strings handled.
fn string_literals(code: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = code.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\n' => {
                line += 1;
                i += 1;
            }
            '/' if next == Some('/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    line += usize::from(chars[i] == '\n');
                    i += 1;
                }
                i += 2;
            }
            '\'' => {
                // A char literal ('a', '\'', '\u{2019}') or a lifetime.
                if next == Some('\\') {
                    i += 2;
                    while i < chars.len() && chars[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                } else if chars.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            'r' if (next == Some('"') || next == Some('#'))
                && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')) =>
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while chars.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if chars.get(j) != Some(&'"') {
                    i += 1;
                    continue;
                }
                let start = line;
                let mut text = String::new();
                j += 1;
                while j < chars.len() {
                    if chars[j] == '"' && (1..=hashes).all(|k| chars.get(j + k) == Some(&'#')) {
                        j += 1 + hashes;
                        break;
                    }
                    line += usize::from(chars[j] == '\n');
                    text.push(chars[j]);
                    j += 1;
                }
                out.push((start, text));
                i = j;
            }
            '"' => {
                let start = line;
                let mut text = String::new();
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' {
                        text.push(chars[j]);
                        j += 1;
                    }
                    if let Some(&ch) = chars.get(j) {
                        line += usize::from(ch == '\n');
                        text.push(ch);
                    }
                    j += 1;
                }
                out.push((start, text));
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// A straight apostrophe between letters (`don't`, `Halterio's`).
fn has_straight_apostrophe(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars
        .windows(3)
        .any(|w| w[1] == '\'' && w[0].is_alphabetic() && w[2].is_alphabetic())
}

/// Logs, assertions and panics: text nobody reads in the UI.
fn in_log_or_assert(lines: &[&str], line: usize) -> bool {
    const MARKERS: [&str; 10] = [
        "tracing::",
        "debug!",
        "info!",
        "warn!",
        "error!(",
        "trace!",
        "panic!",
        "assert",
        "expect(",
        "unreachable!",
    ];
    let from = line.saturating_sub(3);
    lines[from..line.min(lines.len())]
        .iter()
        .any(|text| MARKERS.iter().any(|marker| text.contains(marker)))
}

#[test]
fn user_visible_text_uses_curly_apostrophes() {
    let mut found = Vec::new();
    for (path, code) in sources() {
        let file = path.to_string_lossy().replace('\\', "/");
        let lines: Vec<&str> = code.lines().collect();
        for (line, text) in string_literals(&code) {
            if !has_straight_apostrophe(&text)
                || in_log_or_assert(&lines, line)
                || STRAIGHT_APOSTROPHES_KEPT
                    .iter()
                    .any(|(kept, fragment)| *kept == file && text.contains(fragment))
            {
                continue;
            }
            found.push(format!("{file}:{line}: {text}"));
        }
    }
    assert!(
        found.is_empty(),
        "user-visible text takes ’, not ' (or list a string an agent reads in \
         STRAIGHT_APOSTROPHES_KEPT):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_apostrophe_rule_reads_literals_not_code() {
    let code = "let a = 'x'; // don't\nfn f<'a>() {}\nlet s = \"Can't\";\nlet r = r#\"it's\"#;\nlet ok = \"It’s\";";
    let literals = string_literals(code);
    assert_eq!(
        literals,
        [
            (3, "Can't".to_string()),
            (4, "it's".to_string()),
            (5, "It’s".to_string())
        ]
    );
    assert!(has_straight_apostrophe("Can't"));
    assert!(!has_straight_apostrophe("It’s"));
    assert!(!has_straight_apostrophe("'quoted'"));
}
