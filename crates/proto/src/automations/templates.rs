//! Ready-made automations (§4.10): what the gallery shows and what "Use"
//! fills in. Each one says, in two words, what starts it and where its
//! result goes ("Scheduled → Send to Slack").

use super::*;

/// The gallery's tabs, in order.
pub const TEMPLATE_CATEGORIES: [(&str, &str); 6] = [
    ("popular", "Popular"),
    ("code-review", "Code review"),
    ("security", "Security"),
    ("triage", "Triage"),
    ("maintenance", "Maintenance"),
    ("reports", "Reports"),
];

/// What a template's card shows. `icon`, `trigger_icon` and `output_icon`
/// are keys the app maps to glyphs and tints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub categories: &'static [&'static str],
    pub icon: &'static str,
    pub trigger: &'static str,
    pub trigger_icon: &'static str,
    pub output: &'static str,
    pub output_icon: &'static str,
    /// [`TOOL_PRESETS`] it adds.
    pub tools: &'static [&'static str],
}

impl AutomationTemplate {
    pub fn in_category(&self, category: &str) -> bool {
        self.categories.contains(&category)
    }
}

#[allow(clippy::too_many_arguments)] // a table row, read top to bottom
const fn t(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    categories: &'static [&'static str],
    icon: &'static str,
    trigger: (&'static str, &'static str),
    output: (&'static str, &'static str),
    tools: &'static [&'static str],
) -> AutomationTemplate {
    AutomationTemplate {
        id,
        name,
        description,
        categories,
        icon,
        trigger: trigger.0,
        trigger_icon: trigger.1,
        output: output.0,
        output_icon: output.1,
        tools,
    }
}

const SCHEDULED: (&str, &str) = ("Scheduled", "schedule");
const PR_OPENED: (&str, &str) = ("PR opened", "github");
const PR_UPDATED: (&str, &str) = ("PR updated", "github");
const CI_FAILED: (&str, &str) = ("CI failed", "github");
const PR_REVIEWED: (&str, &str) = ("PR reviewed", "github");
const TAG_PUSHED: (&str, &str) = ("Tag created", "git");
const INBOX: (&str, &str) = ("Inbox", "inbox");
const SLACK: (&str, &str) = ("Send Slack", "slack");
const PR_COMMENT: (&str, &str) = ("PR comment", "github");
const COMMIT: (&str, &str) = ("Commit", "git");
const LINEAR: (&str, &str) = ("Linear issue", "linear");
const ISSUE_CREATED: (&str, &str) = ("Issue created", "linear");

pub const TEMPLATES: [AutomationTemplate; 15] = [
    t(
        "find-bugs",
        "Find critical bugs",
        "Analyze recent commits for high-severity correctness bugs and report only the ones it can show.",
        &["popular", "code-review"],
        "bug",
        SCHEDULED,
        INBOX,
        &[],
    ),
    t(
        "review-prs",
        "Review my PRs",
        "Review your pull requests when they open or change, and leave comments on the PR.",
        &["popular", "code-review"],
        "review",
        PR_UPDATED,
        PR_COMMENT,
        &[],
    ),
    t(
        "fix-ci",
        "Fix CI failures",
        "When CI fails on your PR, reproduce the failure and commit a fix for review.",
        &["popular", "code-review"],
        "wrench",
        CI_FAILED,
        COMMIT,
        &[],
    ),
    t(
        "scan-vulns",
        "Scan for vulnerabilities",
        "Review the whole repository every week and alert on validated, high-impact issues.",
        &["popular", "security"],
        "search",
        SCHEDULED,
        SLACK,
        &["slack"],
    ),
    t(
        "daily-digest",
        "Summarize changes daily",
        "Post a daily digest of notable changes and risks in the repository to Slack.",
        &["popular", "reports"],
        "mail",
        SCHEDULED,
        SLACK,
        &["slack"],
    ),
    t(
        "pr-security",
        "Find vulnerabilities in PRs",
        "Review new pull requests for exploitable issues and flag only validated ones.",
        &["security"],
        "shield",
        PR_OPENED,
        PR_COMMENT,
        &[],
    ),
    t(
        "nightly-audit",
        "Dependency audit",
        "Every night, list outdated packages and known vulnerabilities. Report only.",
        &["security", "maintenance"],
        "package",
        SCHEDULED,
        INBOX,
        &[],
    ),
    t(
        "add-tests",
        "Add test coverage",
        "Review recent changes and add tests for risky logic that lacks them.",
        &["code-review", "maintenance"],
        "check",
        SCHEDULED,
        COMMIT,
        &[],
    ),
    t(
        "address-reviews",
        "Address review comments",
        "When someone reviews your PR, make the requested changes and commit them for review.",
        &["code-review"],
        "chat",
        PR_REVIEWED,
        COMMIT,
        &[],
    ),
    t(
        "generate-docs",
        "Generate docs",
        "Create and update developer docs for code that changed this week.",
        &["maintenance"],
        "book",
        SCHEDULED,
        COMMIT,
        &[],
    ),
    t(
        "stale-cleanup",
        "Stale branch report",
        "Every Monday, list stale branches and pull requests with a suggestion for each.",
        &["maintenance"],
        "branch",
        SCHEDULED,
        INBOX,
        &[],
    ),
    t(
        "triage-sentry",
        "Triage Sentry errors",
        "Each morning, group new Sentry errors, find likely causes and file the worst in Linear.",
        &["triage"],
        "alert",
        SCHEDULED,
        LINEAR,
        &["sentry", "linear"],
    ),
    t(
        "triage-linear",
        "Triage new issues",
        "When a Linear issue is created, label and prioritize it, and ask for missing details.",
        &["popular", "triage"],
        "list",
        ISSUE_CREATED,
        LINEAR,
        &["linear"],
    ),
    t(
        "weekly-review",
        "Weekly review",
        "A Friday summary of what shipped, what is stuck and what is next.",
        &["reports"],
        "calendar",
        SCHEDULED,
        INBOX,
        &[],
    ),
    t(
        "release-notes",
        "Draft release notes",
        "When a version tag is created, draft release notes from the commits since the last one.",
        &["reports"],
        "tag",
        TAG_PUSHED,
        INBOX,
        &[],
    ),
];

/// The templates whose runs post a review on their pull request
/// ([`Automation::pr_review`]).
pub const REVIEW_TEMPLATES: [&str; 2] = ["review-prs", "pr-security"];

/// The prompts the templates had while they told a run to use `gh`, which a
/// Read only or Can edit run can no longer reach (review F2-2). An
/// automation still carrying one word for word is that template, unedited:
/// the engine gives it the template's current prompt
/// ([`refreshed_template_prompt`]).
const GH_ERA_PROMPTS: [(&str, &str); 5] = [
    (
        "review-prs",
        "Review pull request #{{pr.number}} ({{pr.title}}) against {{pr.base}}. Read the \
         diff with `gh pr diff {{pr.number}}` and leave review comments with `gh pr review`. \
         Don't change code. If the change looks good, report no_action.",
    ),
    (
        "fix-ci",
        "CI failed on pull request #{{pr.number}} ({{pr.title}}). Find the failing checks \
         with `gh pr checks {{pr.number}}`, reproduce the failure, and fix it. Commit the \
         fix on this branch for review, and never push. If the failure is flaky or \
         unrelated to the change, report no_action and say why.",
    ),
    (
        "daily-digest",
        "Summarize what changed in {{project.name}} since the last run ({{lastRun.summary}}): \
         merged pull requests (`gh pr list --state merged`) and commits on the default \
         branch. Group by area, one line each, and call out anything risky. Post the digest \
         to Slack with the slack tools. If nothing changed, report no_action.",
    ),
    (
        "pr-security",
        "Review pull request #{{pr.number}} ({{pr.title}}) for exploitable security issues. \
         Read the diff with `gh pr diff {{pr.number}}`. For each issue you can validate, \
         leave a review comment on the exact line with `gh pr review`. If there are none, \
         report no_action.",
    ),
    (
        "address-reviews",
        "Pull request #{{pr.number}} ({{pr.title}}) has new review feedback. Read it with \
         `gh pr view {{pr.number}} --comments`, make the changes reviewers asked for and \
         commit them for review. Never push. Report what you changed and what you didn't, \
         and why.",
    ),
];

/// For an automation made from a template before its prompt moved off `gh`
/// and never edited since: the template's id, and its prompt now.
pub fn refreshed_template_prompt(prompt: &str) -> Option<(&'static str, String)> {
    let (id, _) = GH_ERA_PROMPTS.iter().find(|(_, old)| *old == prompt)?;
    let now = template(id, "", HarnessId::ClaudeCode, "UTC")?;
    Some((id, now.action.prompt))
}

pub fn template_info(id: &str) -> Option<&'static AutomationTemplate> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// A template filled in for a project and harness, ready for the editor.
pub fn template(id: &str, project_id: &str, harness: HarnessId, tz: &str) -> Option<Automation> {
    let info = template_info(id)?;
    let at = |preset, time: &str, days: Vec<Weekday>| {
        Trigger::Schedule(ScheduleTrigger {
            preset,
            time: Some(time.into()),
            minute: None,
            days,
            day_of_month: None,
            at: None,
            cron: None,
            tz: tz.into(),
        })
    };
    let prs = |events: Vec<PrEvent>, mine: bool| {
        let mut filters = default_pr_filters();
        if mine {
            filters.push(Filter {
                field: FilterField::Author,
                op: FilterOp::Equals,
                value: FilterValue::Text("@me".into()),
            });
        }
        Trigger::Pr(PrTrigger {
            events,
            filters,
            interval_minutes: None,
            coalesce_seconds: None,
            command_prefix: None,
        })
    };
    let tags = || {
        Trigger::Git(GitTrigger {
            events: vec![GitEvent::TagCreated],
            branches: Vec::new(),
            tags: vec!["v*".into()],
            fetch_interval_minutes: None,
        })
    };
    use CheckoutMode::{Local, Worktree};
    use SandboxLevel::{ReadOnly, WorkspaceWrite};
    let (trigger, prompt, checkout, sandbox, memory, preflight): (
        Trigger,
        &str,
        CheckoutMode,
        SandboxLevel,
        bool,
        Option<Preflight>,
    ) = match id {
        "find-bugs" => (
            at(SchedulePreset::Daily, "12:00", Vec::new()),
            "Look through the commits of the last day for high-severity correctness bugs: data \
             loss, crashes, security holes, race conditions that lose writes, broken error \
             handling on critical paths. Skip style and minor issues.\n\n\
             Check your notes first and don't report a bug twice. For each real bug, give the \
             file and line, how it fails, and a minimal fix. Only report what you can show from \
             the code. If nothing qualifies, report no_action.",
            Worktree,
            ReadOnly,
            true,
            Some(Preflight::NoNewCommits { branch: None }),
        ),
        "review-prs" => (
            prs(vec![PrEvent::Opened, PrEvent::Pushed], true),
            "Review pull request #{{pr.number}} ({{pr.title}}) against {{pr.base}}. Read the \
             diff with `pull_request_diff` and leave your review with \
             `post_pull_request_review`: one review, with comments on the lines they're about. \
             Don't change code. If the change looks good, report no_action.",
            Worktree,
            ReadOnly,
            false,
            None,
        ),
        "fix-ci" => (
            prs(vec![PrEvent::CiFailed], true),
            "CI failed on pull request #{{pr.number}} ({{pr.title}}). Find the failing checks \
             and their logs with `pull_request_checks`, reproduce the failure, and fix it. Commit the \
             fix on this branch for review, and never push. If the failure is flaky or \
             unrelated to the change, report no_action and say why.",
            Worktree,
            WorkspaceWrite,
            true,
            None,
        ),
        "scan-vulns" => (
            at(SchedulePreset::Weekly, "09:00", vec![Weekday::Mon]),
            "Review {{project.name}} for exploitable security issues: injection, broken auth, \
             secrets in code, unsafe deserialization, path traversal. Validate each one by \
             tracing how input reaches it; drop anything you can't show.\n\n\
             Post the validated findings to Slack with the slack tools (one message, worst \
             first, with file and line). If there are none, report no_action and post nothing.",
            Worktree,
            ReadOnly,
            true,
            None,
        ),
        "daily-digest" => (
            at(SchedulePreset::Weekdays, "09:00", Vec::new()),
            "Summarize what changed in {{project.name}} since the last run ({{lastRun.summary}}): \
             merged pull requests (`list_repository_pull_requests` with state merged) and \
             commits on the default branch. Group by area, one line each, and call out anything risky. Post the digest \
             to Slack with the slack tools. If nothing changed, report no_action.",
            Local,
            ReadOnly,
            false,
            Some(Preflight::NoNewCommits { branch: None }),
        ),
        "pr-security" => (
            prs(vec![PrEvent::Opened], false),
            "Review pull request #{{pr.number}} ({{pr.title}}) for exploitable security issues. \
             Read the diff with `pull_request_diff`. For each issue you can validate, comment on \
             the exact line, all in one review with `post_pull_request_review`. If there are \
             none, report no_action.",
            Worktree,
            ReadOnly,
            false,
            None,
        ),
        "nightly-audit" => (
            at(SchedulePreset::Daily, "02:30", Vec::new()),
            "Audit this project's dependencies: list outdated packages and known \
             vulnerabilities with the ecosystem's own tools (cargo audit, npm audit, \
             pip-audit, …). Don't change anything. Report done with a short table, or \
             no_action if everything is current.",
            Worktree,
            ReadOnly,
            true,
            None,
        ),
        "add-tests" => (
            at(SchedulePreset::Weekdays, "10:00", Vec::new()),
            "Find code changed in the last day that has risky logic and no tests. Add focused \
             tests for it, run them, and commit them on this branch for review. Never push. If \
             everything is covered, report no_action.",
            Worktree,
            WorkspaceWrite,
            false,
            Some(Preflight::NoNewCommits { branch: None }),
        ),
        "address-reviews" => (
            prs(vec![PrEvent::ReviewComment, PrEvent::ReviewSubmitted], true),
            "Pull request #{{pr.number}} ({{pr.title}}) has new review feedback. Read it with \
             `pull_request_comments`, make the changes reviewers asked for and commit them for \
             review. Never push. Report what you changed and what you didn't, \
             and why.",
            Worktree,
            WorkspaceWrite,
            false,
            None,
        ),
        "generate-docs" => (
            at(SchedulePreset::Weekly, "15:00", vec![Weekday::Fri]),
            "Find code that changed this week and whose docs (README, docs/, doc comments) are \
             now missing or wrong. Update them to match the code, keep the existing style, and \
             commit for review. Never push. If the docs are current, report no_action.",
            Worktree,
            WorkspaceWrite,
            false,
            Some(Preflight::NoNewCommits { branch: None }),
        ),
        "stale-cleanup" => (
            at(SchedulePreset::Weekly, "09:30", vec![Weekday::Mon]),
            "List branches with no commits in 30 days and open pull requests with no activity \
             in 14 days (`list_repository_pull_requests`). Don't delete or close anything: report the list with a suggestion for \
             each, or no_action if there are none.",
            Local,
            ReadOnly,
            false,
            None,
        ),
        "triage-sentry" => (
            at(SchedulePreset::Weekdays, "08:00", Vec::new()),
            "With the sentry tools, list unresolved issues first seen since the last run. Group \
             duplicates, find the likely cause in this repository for the worst ones, and file \
             each as a Linear issue with the linear tools (title, stack excerpt, suspected file, \
             Sentry link). Check your notes so you don't file one twice. If nothing is new, \
             report no_action.",
            Worktree,
            ReadOnly,
            true,
            None,
        ),
        "triage-linear" => (
            Trigger::Linear(LinearTrigger::default()),
            "Linear issue {{issue.identifier}} ({{issue.title}}) was just created in \
             {{issue.team}}. Read it with the linear tools and look in this repository for the \
             code it concerns. Add fitting labels and a priority, and if details are missing, \
             comment with the questions that would unblock it. Don't close or reassign it. If \
             it's already well triaged, report no_action.",
            Local,
            ReadOnly,
            true,
            None,
        ),
        "weekly-review" => (
            at(SchedulePreset::Weekly, "16:00", vec![Weekday::Fri]),
            "Write this week's review of {{project.name}}: what shipped (merged PRs), what is \
             stuck (PRs open longer than a week, failing CI), and what is next (open PRs and \
             recent issues). Read the pull requests with `list_repository_pull_requests`. Keep it under 20 lines.",
            Local,
            ReadOnly,
            false,
            None,
        ),
        "release-notes" => (
            tags(),
            "Tag {{branch}} was created. Draft release notes from the commits since the \
             previous tag: group them into features, fixes and other changes, one line each, \
             written for users. Report them; don't publish anything.",
            Local,
            ReadOnly,
            false,
            None,
        ),
        _ => return None,
    };
    Some(Automation {
        id: String::new(),
        name: info.name.into(),
        enabled: true,
        project_id: project_id.into(),
        triggers: vec![trigger],
        preflight,
        action: Action {
            kind: ActionKind::NewChat,
            chat: None,
            harness,
            model: None,
            reasoning: None,
            prompt: prompt.into(),
            skill: None,
            checkout,
            sandbox: Some(sandbox),
            auto_approve: Some(true),
            allow_full_access: false,
        },
        policy: Policy::default(),
        delivery: Delivery::default(),
        memory,
        allow_self_reschedule: false,
        pr_review: REVIEW_TEMPLATES.contains(&id),
        prompt_file: None,
        tools: info
            .tools
            .iter()
            .filter_map(|t| tool_from_preset(t))
            .collect(),
        stop_when: None,
        watcher: None,
        created_at: epoch(),
        updated_at: epoch(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review F2-2: every built-in template's instructions name only what
    /// its own run can use. A Read only or Can edit run has no GitHub login
    /// (no `gh`, no push, no fetch of a private remote), so a pull request
    /// is read and reviewed through Halterio's tools; those need a pull
    /// request event, and the review tool a template that may post one.
    #[test]
    fn every_template_uses_only_what_its_run_can_reach() {
        use crate::run_pull_requests::{LIST_TOOL, REVIEW_TOOL, TOOLS};
        for info in TEMPLATES {
            let a = template(info.id, "p", HarnessId::ClaudeCode, "UTC").unwrap();
            let prompt = &a.action.prompt;
            let held = a
                .action
                .sandbox
                .is_some_and(|level| level != SandboxLevel::DangerFullAccess);
            assert!(held, "{}: a built-in template runs held", info.id);
            for banned in [" gh ", "`gh", "git push", "git fetch", "git pull", "curl ", "wget "] {
                assert!(!prompt.contains(banned), "{}: {banned:?} in {prompt:?}", info.id);
            }
            let on_pr = a.triggers.iter().any(|t| matches!(t, Trigger::Pr(_)));
            // Every `name` in backticks is one of Halterio's tools.
            for (n, quoted) in prompt.split('`').enumerate() {
                if n % 2 == 0 {
                    continue;
                }
                assert!(
                    TOOLS.contains(&quoted),
                    "{}: `{quoted}` is no tool its run has",
                    info.id
                );
                if quoted != LIST_TOOL {
                    assert!(on_pr, "{}: `{quoted}` needs a pull request event", info.id);
                }
                if quoted == REVIEW_TOOL {
                    assert!(a.pr_review, "{}: posts a review it may not post", info.id);
                }
            }
            assert_eq!(a.pr_review, REVIEW_TEMPLATES.contains(&info.id), "{}", info.id);
            // Tools by name ("the slack tools") come with the template.
            for preset in ["slack", "linear", "sentry"] {
                if prompt.contains(&format!("{preset} tools")) {
                    assert!(info.tools.contains(&preset), "{}: {preset}", info.id);
                }
            }
        }
    }

    #[test]
    fn a_gh_era_template_prompt_is_refreshed_and_an_edited_one_is_not() {
        for (id, old) in GH_ERA_PROMPTS {
            let (found, now) = refreshed_template_prompt(old).unwrap();
            assert_eq!(found, id);
            assert_eq!(now, template(id, "p", HarnessId::Codex, "UTC").unwrap().action.prompt);
            assert!(!now.contains("`gh"), "{id}");
        }
        let edited = format!("{} Also check the docs.", GH_ERA_PROMPTS[0].1);
        assert!(refreshed_template_prompt(&edited).is_none());
    }

    #[test]
    fn every_template_is_in_a_category_and_builds() {
        for info in TEMPLATES {
            assert!(
                info.categories
                    .iter()
                    .all(|c| TEMPLATE_CATEGORIES.iter().any(|(id, _)| id == c)),
                "{}",
                info.id
            );
            let a = template(info.id, "p", HarnessId::Codex, "UTC").unwrap();
            assert_eq!(a.tools.len(), info.tools.len(), "{}", info.id);
        }
        for (category, _) in TEMPLATE_CATEGORIES {
            assert!(
                TEMPLATES.iter().any(|t| t.in_category(category)),
                "{category}"
            );
        }
    }
}
