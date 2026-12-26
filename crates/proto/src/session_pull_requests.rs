//! Pull requests attached to a session (docs/design/inbox.md, "Pull requests
//! on a session"). A session's branch only says which PR it was looking at when
//! it started, and a session that started on `main` and opened a PR from a
//! branch says nothing. So the link is the session's own: made when an agent
//! runs `gh pr create`, by the `link_pull_request` tool, or by hand. It is
//! account-wide, in the synced registry's `preferences` rows
//! (`pr:<chatId>:<owner>/<name>/<number>`), and it outlives the branch.

use serde::{Deserialize, Serialize};

use crate::entities::{ChangeRequestState, ChangeRequestSummary};

/// Prefix of the per-link `preferences` rows.
pub const PULL_REQUEST_PREFIX: &str = "pr:";

/// How a link was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestLinkSource {
    Manual,
    /// An agent's `gh pr create`.
    Created,
    /// The `link_pull_request` tool.
    Agent,
    /// Unlinked. The row stays so that seeing the same `gh pr create` again
    /// can't bring the link back.
    Dismissed,
}

/// One pull request attached to one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPullRequest {
    pub session_id: String,
    pub url: String,
    pub source: PullRequestLinkSource,
    pub linked_at_ms: i64,
    /// The last read of the pull request, `None` until the first one lands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ChangeRequestSummary>,
}

impl SessionPullRequest {
    pub fn is_visible(&self) -> bool {
        self.source != PullRequestLinkSource::Dismissed
    }

    pub fn is_open(&self) -> bool {
        self.summary
            .as_ref()
            .is_some_and(|summary| summary.state == ChangeRequestState::Open)
    }

    pub fn is_merged(&self) -> bool {
        self.summary
            .as_ref()
            .is_some_and(|summary| summary.state == ChangeRequestState::Merged)
    }

    pub fn number(&self) -> Option<u64> {
        pull_request_ref(&self.url).map(|parsed| parsed.number)
    }
}

/// A pull request URL, reduced to what identifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestRef {
    /// `owner/name`, as the URL spells it.
    pub repository: String,
    pub number: u64,
    /// The canonical URL, without a trailing `/files` or query.
    pub url: String,
}

impl PullRequestRef {
    /// The rest of the row id: GitHub treats `owner/name` as case-insensitive.
    pub fn row_key(&self) -> String {
        format!("{}/{}", self.repository.to_ascii_lowercase(), self.number)
    }
}

/// Parse a github.com pull request URL. Anything after the number (`/files`, a
/// query) goes, so a link pasted from any tab of the page is the same link.
pub fn pull_request_ref(raw: &str) -> Option<PullRequestRef> {
    let path = raw.trim().strip_prefix("https://github.com/")?;
    let path = path.split(['?', '#']).next()?;
    let mut parts = path.split('/');
    let (owner, name, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if kind != "pull" || !valid(owner) || !valid(name) {
        return None;
    }
    let number: u64 = number.parse().ok().filter(|number| *number > 0)?;
    Some(PullRequestRef {
        repository: format!("{owner}/{name}"),
        number,
        url: format!("https://github.com/{owner}/{name}/pull/{number}"),
    })
}

/// The one link a session's row shows, from its visible links: the open one,
/// the newest open one when there are several, else the newest of the rest.
pub fn current<'a>(
    links: impl IntoIterator<Item = &'a SessionPullRequest>,
) -> Option<&'a SessionPullRequest> {
    links
        .into_iter()
        .filter(|link| link.is_visible())
        .max_by_key(|link| (link.is_open(), link.linked_at_ms))
}

/// What the shell `command` runs, with what it only carries taken out: heredoc
/// bodies, quoted strings and comments. A `gh pr create` in a PR body or in
/// `echo "gh pr create"` is text, not a command.
fn shell_code(command: &str) -> String {
    let script = unwrap_shell(command);
    let mut code = String::with_capacity(script.len());
    let mut lines = script.lines();
    while let Some(line) = lines.next() {
        code.push_str(line);
        code.push('\n');
        if let Some(delimiter) = heredoc_delimiter(line) {
            for body in lines.by_ref() {
                if body.trim() == delimiter {
                    break;
                }
            }
        }
    }
    strip_quotes_and_comments(&code)
}

/// Codex runs each command as `/bin/zsh -lc <script>`.
fn unwrap_shell(command: &str) -> String {
    let trimmed = command.trim_start();
    let mut words = trimmed.splitn(3, char::is_whitespace);
    let (Some(program), Some(flag), Some(rest)) = (words.next(), words.next(), words.next())
    else {
        return command.to_owned();
    };
    let shell = program.rsplit('/').next().unwrap_or(program);
    if !matches!(shell, "sh" | "bash" | "zsh" | "dash" | "ksh") || !matches!(flag, "-c" | "-lc") {
        return command.to_owned();
    }
    // One shell word, in the pieces its quoting left: `"a "'b'" c"`.
    let mut script = String::with_capacity(rest.len());
    let mut quote = None;
    let mut chars = rest.trim_start().chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if c == open => quote = None,
            (Some('"'), '\\') => {
                let next = chars.next().unwrap_or_default();
                if !matches!(next, '"' | '\\' | '$' | '`') {
                    script.push('\\');
                }
                script.push(next);
            }
            (None, '\\') => script.extend(chars.next()),
            _ => script.push(c),
        }
    }
    script
}

fn heredoc_delimiter(line: &str) -> Option<String> {
    let (before, rest) = line.rsplit_once("<<")?;
    // `<<<` is a here-string: it has no body to skip.
    if before.ends_with('<') {
        return None;
    }
    let rest = rest.trim_start_matches('-').trim_start();
    let delimiter: String = rest
        .trim_start_matches(['\'', '"'])
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!delimiter.is_empty()).then_some(delimiter)
}

/// The script of a `$(`, read from just after it up to its `)`.
fn substitution(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut script = String::new();
    let mut quote = None;
    let mut depth = 1;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None | Some('"'), '\\') => {
                script.push(c);
                script.extend(chars.next());
                continue;
            }
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return script;
                }
            }
            _ => {}
        }
        script.push(c);
    }
    script
}

/// `code` without its quoted text and comments. A `$(…)` in double quotes runs,
/// so its script goes after the rest, leaving the command it sits in whole.
fn strip_quotes_and_comments(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut substitutions = Vec::new();
    let mut quote = None;
    let mut chars = code.chars().peekable();
    let mut word_start = true;
    while let Some(c) = chars.next() {
        if let Some(open) = quote {
            if c == '\\' && open == '"' {
                chars.next();
            } else if c == '$' && open == '"' && chars.peek() == Some(&'(') {
                chars.next();
                substitutions.push(substitution(&mut chars));
            } else if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                out.push_str("''");
            }
            '\\' => {
                chars.next();
            }
            '#' if word_start => {
                while chars.peek().is_some_and(|next| *next != '\n') {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
        word_start = c.is_whitespace() || ";&|(".contains(c);
    }
    for script in substitutions {
        out.push('\n');
        out.push_str(&strip_quotes_and_comments(&script));
    }
    out
}

/// The script's commands, each a list of words, without the assignments and
/// wrappers (`FOO=1`, `env`, `timeout 60`, `if`) that come before the command
/// itself.
fn shell_commands(code: &str) -> Vec<Vec<&str>> {
    code.split([';', '&', '|', '(', ')', '{', '}', '`', '\n'])
        .filter_map(|segment| {
            let mut words: Vec<&str> = segment.split_whitespace().collect();
            loop {
                match words.first().copied() {
                    Some(
                        "env" | "time" | "nohup" | "sudo" | "command" | "exec" | "do" | "then"
                        | "else" | "if" | "elif" | "while" | "until" | "!",
                    ) => {
                        words.remove(0);
                    }
                    Some("timeout") => {
                        words.drain(..words.len().min(2));
                    }
                    Some(word)
                        if word.split_once('=').is_some_and(|(name, _)| {
                            !name.is_empty()
                                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                        }) =>
                    {
                        words.remove(0);
                    }
                    _ => break,
                }
            }
            (!words.is_empty()).then_some(words)
        })
        .collect()
}

fn program_is(word: &str, name: &str) -> bool {
    word.rsplit('/').next() == Some(name)
}

/// `--help` and `--dry-run` finish without an error and open nothing.
fn is_create(words: &[&str]) -> bool {
    matches!(words, [gh, "pr", "create", ..] if program_is(gh, "gh"))
        && !words
            .iter()
            .any(|word| matches!(*word, "--help" | "-h" | "--dry-run"))
}

/// Whether a word of a `gh pr create` names another repo or branch, spelled
/// `--repo x`, `--repo=x` or `-Rx`.
fn aims_elsewhere(word: &str) -> bool {
    matches!(word, "--repo" | "--head")
        || ["--repo=", "--head=", "-R", "-H"]
            .iter()
            .any(|flag| word.starts_with(flag))
}

fn lists_pull_requests(words: &[&str]) -> bool {
    matches!(
        words,
        [gh, "pr", "list" | "status", ..] | [gh, "search", "prs", ..] | [gh, "api", ..]
            if program_is(gh, "gh")
    )
}

/// How many `gh pr create` the shell `command` runs.
pub fn create_commands(command: &str) -> usize {
    shell_commands(&shell_code(command))
        .iter()
        .filter(|words| is_create(words))
        .count()
}

/// A `cd` target this code can follow: not a variable, `~`, `-` or quoted text.
fn plain_folder(word: &str) -> bool {
    !word.is_empty() && !word.starts_with(['~', '-']) && !word.contains(['$', '\'', '`', '*'])
}

/// The folder where `gh pr view` finds what `command`, run from `cwd`, created:
/// agents often start with a `cd`, to the same folder or to a worktree. `None`
/// when a create aimed at another repo or branch would find the wrong PR, or
/// when the script's folder can't be told from its text.
pub fn created_in(command: &str, cwd: &str) -> Option<std::path::PathBuf> {
    let code = shell_code(command);
    if code.split_whitespace().any(|word| word.starts_with("GH_REPO=")) {
        return None;
    }
    let mut folder = std::path::PathBuf::from(cwd);
    for words in shell_commands(&code) {
        match words.as_slice() {
            ["cd" | "pushd", target] if plain_folder(target) => folder.push(target),
            ["cd" | "pushd" | "popd", ..] => return None,
            words if is_create(words) => {
                // A subshell's `cd` ends with it, and its parentheses are gone
                // from these words.
                let scoped = folder != std::path::Path::new(cwd) && code.contains('(');
                let elsewhere = words.iter().any(|word| aims_elsewhere(word));
                return (!scoped && !elsewhere).then_some(folder);
            }
            _ => {}
        }
    }
    None
}

/// The pull requests a finished shell `command` opened, read from its output:
/// URLs on lines of their own. One the script also names, as `gh pr view 12`
/// does, existed before it ran. More URLs than creates means something else
/// printed some, so none are taken.
pub fn created_by(command: &str, output: &str) -> Vec<PullRequestRef> {
    let code = shell_code(command);
    let commands = shell_commands(&code);
    let creates = commands.iter().filter(|words| is_create(words)).count();
    if creates == 0 || commands.iter().any(|words| lists_pull_requests(words)) {
        return Vec::new();
    }
    let others: Vec<&str> = commands
        .iter()
        .filter(|words| !is_create(words))
        .flatten()
        .copied()
        .collect();
    let named = |number: u64| {
        let number = number.to_string();
        others
            .iter()
            .flat_map(|word| word.split(|c: char| !c.is_ascii_alphanumeric()))
            .any(|part| part == number)
    };
    let mut created: Vec<PullRequestRef> = Vec::new();
    for line in output.lines() {
        let Some(parsed) = pull_request_ref(line) else {
            continue;
        };
        if line.trim().contains(char::is_whitespace) || named(parsed.number) {
            continue;
        }
        if !created.iter().any(|known| known.url == parsed.url) {
            created.push(parsed);
        }
    }
    if created.len() > creates {
        return Vec::new();
    }
    created
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/app/pull/12";

    fn link(linked_at_ms: i64, state: Option<ChangeRequestState>) -> SessionPullRequest {
        SessionPullRequest {
            session_id: "c".into(),
            url: format!("https://github.com/acme/app/pull/{linked_at_ms}"),
            source: PullRequestLinkSource::Created,
            linked_at_ms,
            summary: state.map(|state| ChangeRequestSummary {
                provider: "github".into(),
                number: 1,
                title: "t".into(),
                url: URL.into(),
                state,
                base_ref: "main".into(),
                head_ref: "b".into(),
            }),
        }
    }

    fn numbers(command: &str, output: &str) -> Vec<u64> {
        created_by(command, output).iter().map(|pr| pr.number).collect()
    }

    #[test]
    fn a_link_from_any_tab_of_the_page_is_the_same_link() {
        for raw in [URL, " https://github.com/acme/app/pull/12/files?w=1 ", "https://github.com/acme/app/pull/12#x"] {
            let parsed = pull_request_ref(raw).unwrap();
            assert_eq!(parsed.url, URL);
            assert_eq!(parsed.repository, "acme/app");
            assert_eq!(parsed.number, 12);
        }
        assert_eq!(
            pull_request_ref("https://github.com/Acme/App/pull/12").unwrap().row_key(),
            "acme/app/12"
        );
        for raw in [
            "https://github.com/acme/app/issues/12",
            "https://github.com/acme/app/pull/0",
            "https://github.com/acme/app/pull/x",
            "https://gitlab.com/acme/app/pull/12",
            "http://github.com/acme/app/pull/12",
            "https://github.com/acme/app",
        ] {
            assert_eq!(pull_request_ref(raw), None, "{raw}");
        }
    }

    #[test]
    fn the_current_link_is_the_newest_open_one_else_the_newest() {
        use ChangeRequestState::{Merged, Open};
        let (merged, older_open, open) = (link(3, Some(Merged)), link(1, Some(Open)), link(2, Some(Open)));
        assert_eq!(current([&merged, &older_open, &open]).unwrap().linked_at_ms, 2);
        assert_eq!(current([&merged, &older_open]).unwrap().linked_at_ms, 1);
        let unread = link(4, None);
        assert_eq!(current([&merged, &unread]).unwrap().linked_at_ms, 4);
        let mut dismissed = link(9, Some(Open));
        dismissed.source = PullRequestLinkSource::Dismissed;
        assert_eq!(current([&dismissed, &merged]).unwrap().linked_at_ms, 3);
        assert_eq!(current([&dismissed]), None);
    }

    #[test]
    fn a_create_counts_only_where_a_shell_runs_it() {
        for command in [
            "gh pr create --fill",
            "/opt/homebrew/bin/gh pr create --fill",
            "cargo test && gh pr create --fill",
            "git push; gh pr create --fill",
            "GH_TOKEN=x gh pr create --fill",
            "timeout 60 gh pr create --fill",
            "/bin/zsh -lc 'gh pr create --fill'",
            "bash -c \"git push && gh pr create --fill\"",
            "if gh pr create --fill; then echo ok; fi",
            "if ! gh pr create --fill; then exit 1; fi",
            "while ! gh pr create --fill; do sleep 1; done",
            "sudo gh pr create --fill",
            "command gh pr create --fill",
            "exec gh pr create --fill",
            "url=$(gh pr create --fill)",
            "url=\"$(gh pr create --fill)\"; echo \"$url\"",
            "echo \"$(echo \"$(gh pr create --fill)\")\"",
            "cat <<< hello\ngh pr create --fill",
        ] {
            assert_eq!(create_commands(command), 1, "{command}");
        }
        for command in [
            "echo \"gh pr create\"",
            "grep 'gh pr create' notes.md",
            "echo '$(gh pr create)'",
            "echo \"\\$(gh pr create)\"",
            "gh pr view 12",
            "# gh pr create",
            "cat <<EOF\ngh pr create\nEOF",
            "gh pr create --help",
            "gh pr create -h",
            "gh pr create --fill --dry-run",
        ] {
            assert_eq!(create_commands(command), 0, "{command}");
        }
        assert_eq!(create_commands("gh pr create --fill && gh pr create --fill"), 2);
    }

    #[test]
    fn a_body_full_of_commands_is_still_one_create() {
        let command = "gh pr create --title \"x\" --body \"$(cat <<'EOF'\n\
            Run gh pr create; it's \"easy\"\n\
            gh pr list\n\
            EOF\n\
            )\"";
        assert_eq!(create_commands(command), 1);
        assert_eq!(numbers(command, &format!("{URL}\n")), [12]);
    }

    #[test]
    fn only_a_url_alone_on_its_line_is_taken() {
        let printed = format!("Creating pull request\n{URL}\n");
        assert_eq!(numbers("gh pr create --fill", &printed), [12]);
        assert_eq!(numbers("gh pr create --fill", &format!("see {URL} for it")), [] as [u64; 0]);
        assert_eq!(numbers("gh pr create --fill", "no url"), [] as [u64; 0]);
        // The same URL twice is one pull request.
        assert_eq!(numbers("gh pr create --fill", &format!("{URL}\n{URL}\n")), [12]);
    }

    #[test]
    fn output_from_other_commands_proves_nothing() {
        let printed = format!("{URL}\n");
        assert_eq!(numbers("gh pr view 12", &printed), [] as [u64; 0]);
        assert_eq!(numbers("gh pr create --fill; gh pr view 12", &printed), [] as [u64; 0]);
        assert_eq!(numbers("gh pr create --fill && gh pr list", &printed), [] as [u64; 0]);
        let two = format!("{URL}\nhttps://github.com/acme/app/pull/13\n");
        assert_eq!(numbers("gh pr create --fill", &two), [] as [u64; 0]);
        assert_eq!(numbers("gh pr create -f && gh pr create -f", &two), [12, 13]);
    }

    #[test]
    fn a_plain_create_is_found_in_the_session_folder() {
        for command in [
            "git push && gh pr create --fill",
            "gh pr create --title \"$(git log -1 --format=%s)\" --fill",
            "cd /repo && gh pr create --fill",
            "cd /repo\ngit push\ngh pr create --title x --body \"$(cat <<'EOF'\nbody\nEOF\n)\"",
        ] {
            assert_eq!(created_in(command, "/repo").as_deref(), Some(std::path::Path::new("/repo")), "{command}");
        }
    }

    #[test]
    fn a_create_after_a_cd_is_found_where_it_ran() {
        for (command, folder) in [
            ("cd /tmp/worktree && gh pr create --fill", "/tmp/worktree"),
            ("cd ../other; gh pr create --fill", "/repo/../other"),
            ("cd /a\ncd b\ngh pr create --fill", "/a/b"),
            ("gh pr create --fill\ncd /elsewhere", "/repo"),
        ] {
            assert_eq!(created_in(command, "/repo").as_deref(), Some(std::path::Path::new(folder)), "{command}");
        }
    }

    #[test]
    fn a_folder_the_text_cannot_tell_finds_nothing() {
        for command in [
            "(cd /other && make); gh pr create --fill",
            "cd \"$WORKTREE\" && gh pr create --fill",
            "cd $WORKTREE && gh pr create --fill",
            "cd ~/other && gh pr create --fill",
            "cd - && gh pr create --fill",
            "cd && gh pr create --fill",
            "pushd /other && popd && gh pr create --fill",
            "git push",
        ] {
            assert_eq!(created_in(command, "/repo"), None, "{command}");
        }
    }

    #[test]
    fn a_create_aimed_elsewhere_finds_nothing() {
        for command in [
            "gh pr create --repo acme/other --fill",
            "gh pr create --repo=acme/other --fill",
            "gh pr create -R acme/other --fill",
            "gh pr create -Racme/other --fill",
            "gh pr create --head other --fill",
            "gh pr create --head=other --fill",
            "gh pr create -H other --fill",
            "gh pr create -Hother --fill",
            "GH_REPO=acme/other gh pr create --fill",
            "export GH_REPO=acme/other; gh pr create --fill",
            // A flag after a substitution is still on the create.
            "gh pr create --body \"$(cat body.md)\" --repo acme/other",
        ] {
            assert_eq!(created_in(command, "/repo"), None, "{command}");
        }
    }

    #[test]
    fn the_command_that_lost_a_link() {
        // An agent's real call: a `cd`, two heredocs, and commands after the
        // create that mention the pull request without creating it.
        let command = "cd /repo\ngit commit -q -F - <<'EOF'\nfix\nEOF\ngit push -q 2>&1 | tail -2\n\
            gh pr create --base main --title \"x\" --body \"$(cat <<'EOF'\nNo crates changed.\nEOF\n)\"\n\
            gh pr checks --watch=false 2>&1 | head; gh pr view --json number --jq '.number'";
        let output = format!(
            "remote: https://github.com/acme/app/pull/new/branch\n{URL}\nno checks reported\n12\n"
        );
        assert_eq!(create_commands(command), 1);
        assert_eq!(numbers(command, &output), [12]);
        assert_eq!(created_in(command, "/repo").as_deref(), Some(std::path::Path::new("/repo")));
    }

    #[test]
    fn a_substitution_keeps_the_create_it_sits_in_whole() {
        let command = "url=\"$(gh pr create --title \"a (b)\" --fill)\"; echo \"$url\"";
        assert_eq!(numbers(command, &format!("{URL}\n")), [12]);
        assert_eq!(create_commands("gh pr create --body \"$(cat body.md)\""), 1);
    }
}
