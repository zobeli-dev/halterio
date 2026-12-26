//! File links written as bare prose.
//!
//! Agents also name files in running text, with no code span or Markdown
//! link: "I updated crates/ui/src/lib.rs:42 and README.md." A whitespace
//! token that looks like a path — it has a `/`, or its file name has a `.` —
//! and resolves to an existing file on this device becomes a link to it, the
//! same `file://` target an inline-code span would get, shown as the same
//! chip label (`lib.rs · L42`) while copy still reads the path.
//!
//! Resolution, probing and the local-only gate are the inline-code ones
//! ([`super::inline_code_links`] drives both walks), so a prose token with
//! nothing behind it stays plain text.

use std::path::PathBuf;

use super::parser::InlineRun;
use crate::workspace_links::{FileLinkRoot, InlineCodePath, PathProbes, resolve_inline_code_path};

/// Characters that wrap a path in a sentence without being part of it.
const LEADING: &[char] = &['(', '[', '{', '<', '"', '\'', '“', '‘'];
const TRAILING: &[char] = &[
    '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'', '”', '’', '…',
];

/// Only unstyled text (bold and italic aside) can hold a prose path: links,
/// code, images, task markers and formulas already mean something else.
pub(super) fn is_prose_run(run: &InlineRun) -> bool {
    !run.style.code
        && !run.style.math
        && run.style.link.is_none()
        && run.style.image.is_none()
        && run.style.task.is_none()
}

/// `run` split around every token that names an existing file, or `None`
/// when no token resolved. A token naming a directory links nothing but, as
/// with code spans, becomes context for later bare names in the same part.
pub(super) fn link_prose_run(
    run: &InlineRun,
    roots: &[FileLinkRoot],
    probes: &mut PathProbes,
    dirs: &mut Vec<PathBuf>,
) -> Option<Vec<InlineRun>> {
    let text = run.text.as_str();
    let mut out = Vec::new();
    // Start of the text not yet pushed.
    let mut pending = 0;
    for (start, token) in tokens(text) {
        let (offset, candidate) = trim_token(token);
        if !looks_like_path(candidate) {
            continue;
        }
        match resolve_inline_code_path(candidate, roots, dirs, probes) {
            Some(InlineCodePath::File(target)) => {
                let at = start + offset;
                if at > pending {
                    out.push(InlineRun {
                        text: text[pending..at].to_owned(),
                        style: run.style.clone(),
                    });
                }
                let mut style = run.style.clone();
                style.link = Some(target);
                style.file_label = Some(super::inline_code_links::chip_label(
                    super::inline_code_links::file_name(candidate),
                ));
                out.push(InlineRun {
                    text: candidate.to_owned(),
                    style,
                });
                pending = at + candidate.len();
            }
            Some(InlineCodePath::Directory(dir)) => dirs.push(dir),
            None => {}
        }
    }
    if out.is_empty() {
        return None;
    }
    if pending < text.len() {
        out.push(InlineRun {
            text: text[pending..].to_owned(),
            style: run.style.clone(),
        });
    }
    Some(out)
}

/// Whitespace-separated tokens of `text` with their byte offsets.
fn tokens(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_whitespace()
        .map(move |token| (token.as_ptr() as usize - text.as_ptr() as usize, token))
}

/// `token` without the sentence punctuation around it, plus how many bytes
/// were dropped from its front. A trailing `:` goes, but a `:12` line suffix
/// stays.
fn trim_token(token: &str) -> (usize, &str) {
    let trimmed = token.trim_start_matches(LEADING);
    let offset = token.len() - trimmed.len();
    (offset, trimmed.trim_end_matches(TRAILING))
}

/// Worth a filesystem probe: a `/` somewhere, or a `.` inside the file name
/// that is neither its first nor last character. Ordinary words and
/// sentence-final full stops never reach the disk.
fn looks_like_path(candidate: &str) -> bool {
    if candidate.is_empty() || candidate.contains("://") {
        return false;
    }
    if candidate.contains('/') {
        return true;
    }
    let name = crate::workspace_links::without_location(candidate);
    name.char_indices()
        .any(|(ix, c)| c == '.' && ix > 0 && ix + 1 < name.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_around_a_path_is_trimmed_but_line_suffixes_stay() {
        assert_eq!(trim_token("(src/lib.rs)."), (1, "src/lib.rs"));
        assert_eq!(trim_token("src/lib.rs:12:"), (0, "src/lib.rs:12"));
        assert_eq!(trim_token("\"README.md\","), (1, "README.md"));
        assert_eq!(trim_token("“notes.md”"), ("“".len(), "notes.md"));
    }

    #[test]
    fn only_path_shaped_tokens_are_probed() {
        for yes in [
            "src/lib.rs",
            "README.md",
            "lib.rs:12",
            "crates/ui/",
            "~/a.md",
        ] {
            assert!(looks_like_path(yes), "{yes}");
        }
        for no in ["word", "", ".hidden", "trailing.", "https://x.dev/a.md"] {
            assert!(!looks_like_path(no), "{no}");
        }
    }

    #[test]
    fn token_offsets_index_the_original_text() {
        let text = "see  a.md\tand b/c.rs";
        for (start, token) in tokens(text) {
            assert_eq!(&text[start..start + token.len()], token);
        }
    }
}
