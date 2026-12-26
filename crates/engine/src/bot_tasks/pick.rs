//! Picking the project for a task (docs/design/halterio-bot.md §11.4).
//!
//! In order: a project whose `origin` is the task's `repository`; a project
//! whose `origin` matches one of `hints.repositories`; a project whose name or
//! repository name matches one of `hints.names` or a name in `request`. The
//! first step that matches anything decides: exactly one match is sure,
//! several are a question. No match at all is a question too, listing the
//! projects used last. The reply to a question is matched the same way, and
//! may also be the number of a listed project.

use halterio_proto::bot_tasks::{MAX_PROJECT_CHOICES, TaskHints};

/// A project on this computer, as the picker sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub id: String,
    /// What the person calls it (the project's name).
    pub name: String,
    /// `owner/name` of its `origin`, when it is on GitHub.
    pub repo: Option<String>,
}

impl Candidate {
    /// The names a person may use for it: its own, its folder's and its
    /// repository's.
    fn names(&self) -> Vec<String> {
        let mut names = vec![self.name.trim().to_lowercase()];
        if let Some(repo) = &self.repo {
            names.push(repo.to_lowercase());
            if let Some((_, short)) = repo.split_once('/') {
                names.push(short.to_lowercase());
            }
        }
        names.retain(|n| !n.is_empty());
        names.dedup();
        names
    }

    /// `Name (owner/repo)`, for a question.
    pub fn label(&self) -> String {
        match &self.repo {
            Some(repo) if !repo.eq_ignore_ascii_case(&self.name) => {
                format!("{} ({repo})", self.name)
            }
            _ => self.name.clone(),
        }
    }
}

/// What the picker decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pick {
    Sure(String),
    /// The ids to ask about, at most [`MAX_PROJECT_CHOICES`], most likely
    /// first. Empty when this computer has no projects.
    Unsure(Vec<String>),
}

/// The first step: the task's own repository and the edge's guesses.
/// `candidates` come most recently used first.
pub(crate) fn pick(
    repository: Option<&str>,
    hints: &TaskHints,
    request: &str,
    candidates: &[Candidate],
) -> Pick {
    if let Some(repository) = repository.map(str::trim).filter(|r| !r.is_empty()) {
        let found = by_repo(candidates, &[repository.to_string()]);
        if let Some(pick) = decide(found) {
            return pick;
        }
    }
    let mut hinted = hints.repositories.clone();
    hinted.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let hinted: Vec<String> = hinted.into_iter().map(|h| h.full_name).collect();
    if let Some(pick) = decide(by_repo(candidates, &hinted)) {
        return pick;
    }
    if let Some(pick) = decide(by_name(candidates, &hints.names, request)) {
        return pick;
    }
    Pick::Unsure(
        candidates
            .iter()
            .take(MAX_PROJECT_CHOICES)
            .map(|c| c.id.clone())
            .collect(),
    )
}

/// The person's answer to a question that listed `choices`: a number, a
/// project's name or repository. The listed projects are tried first.
pub(crate) fn answer(answer: &str, choices: &[String], candidates: &[Candidate]) -> Pick {
    let text = answer.trim().trim_end_matches(['.', '!']);
    if let Ok(n) = text.trim_start_matches('#').parse::<usize>()
        && (1..=choices.len()).contains(&n)
    {
        return Pick::Sure(choices[n - 1].clone());
    }
    let listed: Vec<Candidate> = choices
        .iter()
        .filter_map(|id| candidates.iter().find(|c| &c.id == id).cloned())
        .collect();
    for pool in [&listed[..], candidates] {
        let names = vec![text.to_string()];
        if let Some(pick) = decide(by_repo(pool, &repo_words(text))) {
            return pick;
        }
        if let Some(pick) = decide(by_name(pool, &names, text)) {
            return pick;
        }
    }
    Pick::Unsure(if choices.is_empty() {
        candidates
            .iter()
            .take(MAX_PROJECT_CHOICES)
            .map(|c| c.id.clone())
            .collect()
    } else {
        choices.to_vec()
    })
}

/// `None` when nothing matched (the next step decides).
fn decide(found: Vec<String>) -> Option<Pick> {
    match found.len() {
        0 => None,
        1 => Some(Pick::Sure(found.into_iter().next().unwrap_or_default())),
        _ => Some(Pick::Unsure(
            found.into_iter().take(MAX_PROJECT_CHOICES).collect(),
        )),
    }
}

/// Projects whose origin is one of `repos` (`owner/name`, or a URL), in the
/// order of `repos`.
fn by_repo(candidates: &[Candidate], repos: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for repo in repos {
        let Some(repo) = normalize_repo(repo) else {
            continue;
        };
        for c in candidates {
            if c.repo
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(&repo))
                && !found.contains(&c.id)
            {
                found.push(c.id.clone());
            }
        }
    }
    found
}

/// Projects named by one of `names` exactly, or as a word in `request`.
fn by_name(candidates: &[Candidate], names: &[String], request: &str) -> Vec<String> {
    let names: Vec<String> = names
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    let request = request.to_lowercase();
    let mut found = Vec::new();
    for c in candidates {
        let own = c.names();
        let hit = own.iter().any(|name| {
            names.iter().any(|n| n == name)
                || (name.chars().count() >= 3 && has_word(&request, name))
        });
        if hit && !found.contains(&c.id) {
            found.push(c.id.clone());
        }
    }
    found
}

/// Whether `word` appears in `text` with no letter, digit, `-` or `_` on
/// either side (both lowercase).
fn has_word(text: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut from = 0;
    while let Some(at) = text[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        // A trailing `.` is punctuation, not part of the word.
        if !before.is_some_and(is_word) && !after.is_some_and(is_word) {
            return true;
        }
        from = start + word.len().max(1);
        while from < text.len() && !text.is_char_boundary(from) {
            from += 1;
        }
    }
    false
}

/// `owner/name` from `owner/name`, `owner/name.git` or a GitHub URL.
fn normalize_repo(repo: &str) -> Option<String> {
    let repo = repo.trim();
    let repo = repo
        .strip_prefix("https://github.com/")
        .or_else(|| repo.strip_prefix("http://github.com/"))
        .or_else(|| repo.strip_prefix("git@github.com:"))
        .unwrap_or(repo);
    let repo = repo.trim_matches('/');
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let mut parts = repo.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// The `owner/name`-shaped words of an answer.
fn repo_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, ',' | '.' | '(' | ')' | '`' | '"')))
        .filter(|w| w.contains('/'))
        .filter_map(normalize_repo)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::bot_tasks::RepositoryHint;

    fn c(id: &str, name: &str, repo: Option<&str>) -> Candidate {
        Candidate {
            id: id.into(),
            name: name.into(),
            repo: repo.map(str::to_string),
        }
    }

    fn projects() -> Vec<Candidate> {
        vec![
            c("p1", "Halterio", Some("zobeli-dev/halterio")),
            c("p2", "halterio-site", Some("zobeli-dev/halterio-site")),
            c("p3", "Notes", None),
            c("p4", "Fork", Some("someone/halterio")),
        ]
    }

    #[test]
    fn the_repository_decides_first() {
        let pick = pick(
            Some("zobeli-dev/halterio"),
            &TaskHints::default(),
            "Fix Notes",
            &projects(),
        );
        assert_eq!(pick, Pick::Sure("p1".into()));
        // Two clones of one repository: a question about those two.
        let mut two = projects();
        two.push(c("p5", "Halterio copy", Some("zobeli-dev/halterio")));
        assert_eq!(
            super::pick(Some("zobeli-dev/halterio"), &TaskHints::default(), "", &two),
            Pick::Unsure(vec!["p1".into(), "p5".into()])
        );
    }

    #[test]
    fn hints_then_names() {
        let hints = TaskHints {
            names: vec![],
            repositories: vec![RepositoryHint {
                full_name: "https://github.com/zobeli-dev/halterio-site.git".into(),
                confidence: 0.4,
            }],
        };
        assert_eq!(pick(None, &hints, "", &projects()), Pick::Sure("p2".into()));
        let names = TaskHints {
            names: vec!["notes".into()],
            repositories: vec![],
        };
        assert_eq!(pick(None, &names, "", &projects()), Pick::Sure("p3".into()));
        // A name in the request, as a word: "halterio-site" isn't "halterio".
        assert_eq!(
            pick(
                None,
                &TaskHints::default(),
                "The halterio-site footer is broken.",
                &projects()
            ),
            Pick::Sure("p2".into())
        );
        // "halterio" names the project and the fork's repository: unsure.
        assert_eq!(
            pick(
                None,
                &TaskHints::default(),
                "In Halterio, fix the login",
                &projects()
            ),
            Pick::Unsure(vec!["p1".into(), "p4".into()])
        );
    }

    #[test]
    fn nothing_matching_asks_about_the_latest_five() {
        let many: Vec<Candidate> = (0..8)
            .map(|i| c(&format!("x{i}"), &format!("Project {i}"), None))
            .collect();
        let Pick::Unsure(ids) = pick(None, &TaskHints::default(), "do it", &many) else {
            panic!("unsure");
        };
        assert_eq!(ids.len(), MAX_PROJECT_CHOICES);
        assert_eq!(ids[0], "x0");
        assert_eq!(
            pick(None, &TaskHints::default(), "do it", &[]),
            Pick::Unsure(vec![])
        );
    }

    #[test]
    fn an_answer_is_a_number_a_name_or_a_repository() {
        let all = projects();
        let choices = vec!["p1".to_string(), "p4".to_string()];
        assert_eq!(answer("2", &choices, &all), Pick::Sure("p4".into()));
        assert_eq!(answer(" #1 ", &choices, &all), Pick::Sure("p1".into()));
        assert_eq!(
            answer("someone/halterio", &choices, &all),
            Pick::Sure("p4".into())
        );
        assert_eq!(answer("Fork", &choices, &all), Pick::Sure("p4".into()));
        // Not listed, but named: still taken.
        assert_eq!(
            answer("Use notes please", &choices, &all),
            Pick::Sure("p3".into())
        );
        assert_eq!(answer("9", &choices, &all), Pick::Unsure(choices.clone()));
        assert_eq!(answer("whatever", &choices, &all), Pick::Unsure(choices));
    }

    #[test]
    fn words_have_edges() {
        assert!(has_word("fix halterio now", "halterio"));
        assert!(has_word("halterio.", "halterio"));
        assert!(!has_word("halterio-site", "halterio"));
        assert!(!has_word("myhalterio", "halterio"));
        assert!(has_word("in halterio-site, please", "halterio-site"));
    }
}
