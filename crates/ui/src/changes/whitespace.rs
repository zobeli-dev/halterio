//! "Hide whitespace changes" for the Changes pane (IM16), computed in the
//! pane from the patch it already has, so the engine's diff and the normal
//! view cost nothing extra.
//!
//! Like `git diff -w`, lines are compared with every space, tab, carriage
//! return, vertical tab and form feed removed. Within each run of removed and
//! added lines, the lines that match once whitespace is ignored become
//! context (the new side's text, both line numbers); a hunk left with no
//! changes is dropped, and a file left with none is whitespace-only. Git
//! re-aligns the whole file; this aligns within each run of changes, which
//! is where an indentation-only edit lands.

use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp};

use super::{DiffLine, FileDiff, FileStatus, Hunk, LineKind};

/// Ceiling on one run's alignment; past it `similar` settles for a coarser
/// match, which only leaves more lines marked as changed.
const ALIGN_DEADLINE: Duration = Duration::from_millis(50);

fn is_git_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

/// `text` with whitespace removed, as `git diff -w` compares it.
pub(crate) fn normalized(text: &str) -> String {
    text.chars().filter(|c| !is_git_space(*c)).collect()
}

/// A changed line plus the `\ No newline at end of file` marker that may
/// follow it.
struct Changed<'a> {
    line: &'a DiffLine,
    meta: Option<&'a DiffLine>,
}

/// One file with whitespace-only changes turned into context. Binary files
/// and files without hunks come back unchanged.
pub(crate) fn ignore_whitespace(file: &FileDiff) -> FileDiff {
    let mut out = FileDiff {
        hunks: Vec::with_capacity(file.hunks.len()),
        additions: 0,
        deletions: 0,
        ..file.clone()
    };
    if file.binary {
        out.additions = file.additions;
        out.deletions = file.deletions;
        out.hunks = file.hunks.clone();
        return out;
    }
    for hunk in &file.hunks {
        let lines = align_hunk(&hunk.lines);
        let adds = lines.iter().filter(|l| l.kind == LineKind::Add).count() as u32;
        let dels = lines.iter().filter(|l| l.kind == LineKind::Del).count() as u32;
        if adds == 0 && dels == 0 {
            continue;
        }
        out.additions += adds;
        out.deletions += dels;
        out.hunks.push(Hunk {
            header: hunk.header.clone(),
            lines,
        });
    }
    out
}

/// Whether hiding whitespace leaves nothing to show for this file: a
/// modified file whose every change was whitespace. Added, deleted and
/// renamed files, binaries and mode changes still show, as with `git diff -w`.
pub(crate) fn is_whitespace_only(original: &FileDiff, ignored: &FileDiff) -> bool {
    original.status == FileStatus::Modified
        && !original.binary
        && original.notices.is_empty()
        && !original.hunks.is_empty()
        && ignored.hunks.is_empty()
}

fn align_hunk(lines: &[DiffLine]) -> Vec<DiffLine> {
    let mut out = Vec::with_capacity(lines.len());
    let mut ix = 0;
    while ix < lines.len() {
        if lines[ix].kind == LineKind::Context {
            out.push(lines[ix].clone());
            ix += 1;
            continue;
        }
        // A run of changes: everything up to the next context line.
        let mut dels: Vec<Changed> = Vec::new();
        let mut adds: Vec<Changed> = Vec::new();
        let mut orphans: Vec<&DiffLine> = Vec::new();
        while ix < lines.len() && lines[ix].kind != LineKind::Context {
            let line = &lines[ix];
            match line.kind {
                LineKind::Del | LineKind::Add => {
                    let meta = lines.get(ix + 1).filter(|next| next.kind == LineKind::Meta);
                    let changed = Changed { line, meta };
                    if line.kind == LineKind::Del {
                        dels.push(changed);
                    } else {
                        adds.push(changed);
                    }
                    ix += if meta.is_some() { 2 } else { 1 };
                }
                _ => {
                    orphans.push(line);
                    ix += 1;
                }
            }
        }
        align_run(&dels, &adds, &mut out);
        out.extend(orphans.into_iter().cloned());
    }
    out
}

fn align_run(dels: &[Changed], adds: &[Changed], out: &mut Vec<DiffLine>) {
    let push = |out: &mut Vec<DiffLine>, changed: &Changed| {
        out.push(changed.line.clone());
        if let Some(meta) = changed.meta {
            out.push(meta.clone());
        }
    };
    if dels.is_empty() || adds.is_empty() {
        dels.iter()
            .chain(adds)
            .for_each(|changed| push(out, changed));
        return;
    }
    let old: Vec<String> = dels.iter().map(|c| normalized(&c.line.text)).collect();
    let new: Vec<String> = adds.iter().map(|c| normalized(&c.line.text)).collect();
    let ops = similar::capture_diff_slices_deadline(
        Algorithm::Myers,
        &old,
        &new,
        Some(Instant::now() + ALIGN_DEADLINE),
    );
    // Unmatched removals before additions in each gap, as git prints them.
    for op in ops {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for k in 0..len {
                    let del = dels[old_index + k].line;
                    let add = adds[new_index + k].line;
                    out.push(DiffLine {
                        kind: LineKind::Context,
                        old_no: del.old_no,
                        new_no: add.new_no,
                        text: add.text.clone(),
                    });
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => dels[old_index..old_index + old_len]
                .iter()
                .for_each(|changed| push(out, changed)),
            DiffOp::Insert {
                new_index, new_len, ..
            } => adds[new_index..new_index + new_len]
                .iter()
                .for_each(|changed| push(out, changed)),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                dels[old_index..old_index + old_len]
                    .iter()
                    .for_each(|changed| push(out, changed));
                adds[new_index..new_index + new_len]
                    .iter()
                    .for_each(|changed| push(out, changed));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::parse_patch;

    fn kinds(file: &FileDiff) -> String {
        file.hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .map(|line| match line.kind {
                LineKind::Context => ' ',
                LineKind::Add => '+',
                LineKind::Del => '-',
                LineKind::Meta => '\\',
            })
            .collect()
    }

    const REINDENT: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,5 +1,6 @@
 fn main() {
-    let a = 1;
-    let b = 2;
+        let a = 1;
+        let b =  2;
+        let c = 3;
 }
@@ -20,2 +21,2 @@
-trailing
+trailing
";

    #[test]
    fn whitespace_only_lines_become_context_and_real_changes_stay() {
        let file = &parse_patch(REINDENT)[0];
        let ignored = ignore_whitespace(file);
        // The second hunk changed only trailing spaces: gone.
        assert_eq!(ignored.hunks.len(), 1);
        assert_eq!(kinds(&ignored), "   + ");
        assert_eq!((ignored.additions, ignored.deletions), (1, 0));
        let lines = &ignored.hunks[0].lines;
        // Matched lines show the new text and keep both line numbers.
        assert_eq!(lines[1].text, "        let a = 1;");
        assert_eq!((lines[1].old_no, lines[1].new_no), (Some(2), Some(2)));
        assert_eq!((lines[2].old_no, lines[2].new_no), (Some(3), Some(3)));
        assert_eq!(lines[3].text, "        let c = 3;");
        assert_eq!(lines[3].new_no, Some(4));
        assert!(!is_whitespace_only(file, &ignored));
    }

    #[test]
    fn a_file_with_only_whitespace_changes_is_whitespace_only() {
        let patch = "\
diff --git a/a.md b/a.md
--- a/a.md
+++ b/a.md
@@ -1,3 +1,3 @@
-one\ttwo
+one two
 same
-\tthree
+    three
";
        let file = &parse_patch(patch)[0];
        let ignored = ignore_whitespace(file);
        assert!(ignored.hunks.is_empty());
        assert_eq!((ignored.additions, ignored.deletions), (0, 0));
        assert!(is_whitespace_only(file, &ignored));
    }

    #[test]
    fn blank_lines_and_word_joins_follow_git_dash_w() {
        // -w ignores whitespace inside a line too ("a b" == "ab"), but an
        // added blank line is still a change (that is --ignore-blank-lines).
        let patch = "\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,1 +1,2 @@
-a b
+ab
+
";
        let file = &parse_patch(patch)[0];
        let ignored = ignore_whitespace(file);
        assert_eq!(kinds(&ignored), " +");
        assert!(!is_whitespace_only(file, &ignored));
    }

    #[test]
    fn added_deleted_binary_and_mode_changes_are_never_whitespace_only() {
        let patch = "\
diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+
diff --git a/img.png b/img.png
Binary files a/img.png and b/img.png differ
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
--- a/run.sh
+++ b/run.sh
@@ -1 +1 @@
-echo  hi
+echo hi
";
        for file in parse_patch(patch) {
            let ignored = ignore_whitespace(&file);
            assert!(!is_whitespace_only(&file, &ignored), "{}", file.path);
        }
    }

    #[test]
    fn a_no_newline_marker_follows_its_unmatched_line_and_drops_with_a_matched_one() {
        let patch = "\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,2 +1,2 @@
-x
\\ No newline at end of file
+x
+y
\\ No newline at end of file
";
        let file = &parse_patch(patch)[0];
        let ignored = ignore_whitespace(file);
        assert_eq!(kinds(&ignored), " +\\");
    }
}
