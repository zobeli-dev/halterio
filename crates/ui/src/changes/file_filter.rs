//! The Changes pane's file filter (IM16): names and globs typed into one
//! field, plus switches that hide viewed and deleted files.
//!
//! Terms are separated by spaces or commas. A term starting with `!`
//! excludes. A term without `*`, `?` or `[` matches any path containing it
//! ("names"). A glob without a `/` matches the file name in any folder
//! (`*.md`); a glob with one matches the whole path (`docs/**`,
//! `crates/*/src/*.rs`). `*` and `?` stay inside one folder, `**` crosses
//! folders, `[abc]` and `[a-z]` match one character. Matching ignores case.
//! A file shows when it matches any include term (or there are none) and no
//! exclude term; a renamed file matches by either path.

#[derive(Debug, Clone, PartialEq, Eq)]
enum Term {
    Name(String),
    Glob {
        pattern: Vec<char>,
        whole_path: bool,
    },
}

impl Term {
    fn parse(text: &str) -> Self {
        let lower = text.to_lowercase();
        if lower.contains(['*', '?', '[']) {
            let whole_path = lower.contains('/');
            // A leading `/` anchors at the root, which whole-path matching
            // already does; `./` likewise.
            let trimmed = lower
                .strip_prefix("./")
                .or_else(|| lower.strip_prefix('/'))
                .unwrap_or(&lower);
            Term::Glob {
                pattern: trimmed.chars().collect(),
                whole_path,
            }
        } else {
            Term::Name(lower)
        }
    }

    fn matches(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        match self {
            Term::Name(name) => path.contains(name.as_str()),
            Term::Glob {
                pattern,
                whole_path,
            } => {
                let subject = if *whole_path {
                    path.as_str()
                } else {
                    path.rsplit('/').next().unwrap_or(&path)
                };
                let subject: Vec<char> = subject.chars().collect();
                glob_match(pattern, &subject)
            }
        }
    }
}

/// The parsed filter text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileFilter {
    include: Vec<Term>,
    exclude: Vec<Term>,
}

impl FileFilter {
    pub(crate) fn parse(text: &str) -> Self {
        let mut filter = Self::default();
        for raw in text.split(|c: char| c.is_whitespace() || c == ',') {
            if raw.is_empty() {
                continue;
            }
            match raw.strip_prefix('!') {
                Some("") => {}
                Some(rest) => filter.exclude.push(Term::parse(rest)),
                None => filter.include.push(Term::parse(raw)),
            }
        }
        filter
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// Whether a file at `path` (and `old_path`, when renamed) shows.
    pub(crate) fn shows(&self, path: &str, old_path: Option<&str>) -> bool {
        let any = |terms: &[Term]| {
            terms
                .iter()
                .any(|term| term.matches(path) || old_path.is_some_and(|old| term.matches(old)))
        };
        (self.include.is_empty() || any(&self.include)) && !any(&self.exclude)
    }
}

/// `*` and `?` never cross a `/`; `**` does, and `**/` also matches no
/// folder at all (`docs/**/*.md` matches `docs/a.md`).
fn glob_match(pattern: &[char], text: &[char]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some('*') if pattern.get(1) == Some(&'*') => {
            let mut rest = &pattern[2..];
            if rest.first() == Some(&'/') {
                // `**/` may match zero folders.
                if glob_match(&rest[1..], text) {
                    return true;
                }
            } else if rest.is_empty() {
                return true;
            }
            while rest.first() == Some(&'*') {
                rest = &rest[1..];
            }
            (0..=text.len()).any(|skip| glob_match(rest, &text[skip..]))
        }
        Some('*') => {
            let rest = &pattern[1..];
            for skip in 0..=text.len() {
                if glob_match(rest, &text[skip..]) {
                    return true;
                }
                if text.get(skip) == Some(&'/') {
                    break;
                }
            }
            false
        }
        Some('?') => {
            matches!(text.first(), Some(c) if *c != '/') && glob_match(&pattern[1..], &text[1..])
        }
        Some('[') => match class_end(pattern) {
            Some(end) => {
                let Some(c) = text.first() else {
                    return false;
                };
                *c != '/'
                    && class_matches(&pattern[1..end], *c)
                    && glob_match(&pattern[end + 1..], &text[1..])
            }
            // An unclosed `[` is a literal.
            None => text.first() == Some(&'[') && glob_match(&pattern[1..], &text[1..]),
        },
        Some(literal) => text.first() == Some(literal) && glob_match(&pattern[1..], &text[1..]),
    }
}

fn class_end(pattern: &[char]) -> Option<usize> {
    // `[]a]`: a `]` right after the `[` (or `[!`) is literal.
    let mut ix = 1;
    if matches!(pattern.get(ix), Some('!' | '^')) {
        ix += 1;
    }
    if pattern.get(ix) == Some(&']') {
        ix += 1;
    }
    (ix..pattern.len()).find(|&i| pattern[i] == ']')
}

fn class_matches(class: &[char], c: char) -> bool {
    let (negated, class) = match class.first() {
        Some('!' | '^') => (true, &class[1..]),
        _ => (false, class),
    };
    let mut hit = false;
    let mut ix = 0;
    while ix < class.len() {
        if class.get(ix + 1) == Some(&'-') && ix + 2 < class.len() {
            if class[ix] <= c && c <= class[ix + 2] {
                hit = true;
            }
            ix += 3;
        } else {
            if class[ix] == c {
                hit = true;
            }
            ix += 1;
        }
    }
    hit != negated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shows(filter: &str, path: &str) -> bool {
        FileFilter::parse(filter).shows(path, None)
    }

    #[test]
    fn names_match_anywhere_in_the_path_ignoring_case() {
        assert!(shows("readme", "docs/README.md"));
        assert!(shows("src/ui", "crates/src/ui/x.rs"));
        assert!(!shows("readme", "docs/guide.md"));
        assert!(shows("", "anything"));
        assert!(FileFilter::parse("  , ").is_empty());
    }

    #[test]
    fn globs_without_a_slash_match_the_file_name_in_any_folder() {
        assert!(shows("*.md", "README.md"));
        assert!(shows("*.md", "docs/design/inbox.md"));
        assert!(!shows("*.md", "docs/design/inbox.mdx"));
        assert!(shows("*.test.ts", "web/src/a.test.ts"));
        assert!(shows("?.rs", "src/a.rs"));
        assert!(!shows("?.rs", "src/ab.rs"));
        assert!(shows("[ab].rs", "x/b.rs"));
        assert!(!shows("[ab].rs", "x/c.rs"));
        assert!(shows("[a-c].rs", "x/c.rs"));
        assert!(shows("[!a].rs", "x/c.rs"));
    }

    #[test]
    fn globs_with_a_slash_match_the_whole_path() {
        assert!(shows("docs/**", "docs/a.md"));
        assert!(shows("docs/**", "docs/design/inbox.md"));
        assert!(!shows("docs/**", "crates/docs/a.md"));
        assert!(shows("docs/*.md", "docs/a.md"));
        assert!(!shows("docs/*.md", "docs/design/a.md"));
        assert!(shows("docs/**/*.md", "docs/a.md"));
        assert!(shows("docs/**/*.md", "docs/design/deep/a.md"));
        assert!(shows("**/tests/*.rs", "crates/ui/tests/geometry.rs"));
        assert!(shows("crates/*/src/lib.rs", "crates/ui/src/lib.rs"));
        assert!(!shows("crates/*/src/lib.rs", "crates/ui/x/src/lib.rs"));
        assert!(shows("/docs/*.md", "docs/a.md"));
    }

    #[test]
    fn exclusions_win_over_inclusions() {
        assert!(!shows("!*.test.ts", "web/a.test.ts"));
        assert!(shows("!*.test.ts", "web/a.ts"));
        assert!(shows("*.ts !*.test.ts", "web/a.ts"));
        assert!(!shows("*.ts !*.test.ts", "web/a.test.ts"));
        assert!(!shows("*.ts !*.test.ts", "web/a.rs"));
        assert!(!shows("*.ts,!web/**", "web/a.ts"));
        assert!(!shows("!lock", "Cargo.lock"));
        // A lone `!` is ignored rather than excluding everything.
        assert!(shows("!", "a.rs"));
    }

    #[test]
    fn several_includes_are_alternatives() {
        assert!(shows("*.md *.rs", "a.rs"));
        assert!(shows("*.md, *.rs", "a.md"));
        assert!(!shows("*.md *.rs", "a.ts"));
    }

    #[test]
    fn a_renamed_file_matches_by_either_path() {
        let filter = FileFilter::parse("old/**");
        assert!(filter.shows("new/a.rs", Some("old/a.rs")));
        assert!(!filter.shows("new/a.rs", None));
        let exclude = FileFilter::parse("!old/**");
        assert!(!exclude.shows("new/a.rs", Some("old/a.rs")));
    }

    #[test]
    fn an_unclosed_bracket_is_a_literal() {
        assert!(shows("a[.rs", "x/a[.rs"));
        assert!(!shows("a[.rs", "x/a.rs"));
    }
}
