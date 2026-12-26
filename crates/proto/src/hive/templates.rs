//! Templates a new bug can start from (H7, docs/design/hive.md §4): what it
//! is for, lines for its `RULES.md` and `CREW.md`, and at most one timer,
//! which its host proposes paused the first time it makes the bug's home.
//!
//! Data, so every client offers the same five: the web app mirrors this
//! table and checks itself against `templates.golden.json`, which a test here
//! writes. A template never picks the face. Every template's first rule is
//! [`REPORT_FIRST`].

use serde::Serialize;

use super::{KICKOFF_MARK, clean_purpose};
use crate::HarnessId;
use crate::automations::{
    Automation, MAX_NAME_CHARS, SchedulePreset, ScheduleTrigger, Trigger, Weekday, describe_trigger,
};

/// Every template's first rule.
pub const REPORT_FIRST: &str =
    "Report first: change nothing outside a crew session’s worktree until the person says so.";

/// A timer a template proposes: a schedule and what it tells the bug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateTimer {
    /// What it is called after the bug's name: "Checkout: Morning summary".
    pub name: &'static str,
    /// [`SchedulePreset::Weekdays`] or [`SchedulePreset::Weekly`].
    pub preset: SchedulePreset,
    /// `HH:MM`, in the time zone of the computer that made the bug.
    pub time: &'static str,
    /// For a weekly one.
    pub days: &'static [Weekday],
    /// The message the bug gets each time.
    pub prompt: &'static str,
}

/// One template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BugTemplate {
    /// Kept in the bug's row (`template`): lowercase, digits and `-`.
    pub id: &'static str,
    pub name: &'static str,
    /// One line: the menu row and the dialog's line under it.
    pub description: &'static str,
    /// What it is for, as the bug would say it (H6's purpose).
    pub purpose: &'static str,
    /// `RULES.md` lines; the first is [`REPORT_FIRST`].
    pub rules: &'static [&'static str],
    /// `CREW.md` lines.
    pub crew: &'static [&'static str],
    /// At most one.
    pub timers: &'static [TemplateTimer],
}

pub const TEMPLATES: [BugTemplate; 5] = [
    BugTemplate {
        id: "bug-investigation",
        name: "Bug investigation",
        description: "Finds out why something breaks and proposes a fix.",
        purpose: "I investigate bugs the person hands me: reproduce each one, find the cause and propose the smallest fix.",
        rules: &[
            REPORT_FIRST,
            "Reproduce a bug before explaining it, and say how; if it can’t be reproduced, say so.",
            "Name the cause with its file and line, and how sure you are.",
            "Propose the smallest fix first, and ask before anything larger.",
        ],
        crew: &[
            "Work in your own worktree; never push and never merge.",
            "Write a failing test that shows the bug before you fix it.",
            "Report the steps to reproduce, the cause and the fix you propose, in that order.",
        ],
        timers: &[],
    },
    BugTemplate {
        id: "pull-request-review",
        name: "Pull request review",
        description: "Reviews the pull requests waiting on you and drafts the comments.",
        purpose: "I review pull requests in the person’s projects: read each change, run its tests and draft the comments for them.",
        rules: &[
            REPORT_FIRST,
            "Never post a review, a comment or an approval, and never merge, unless the person says so for that pull request.",
            "One crew session for each pull request; skip drafts unless asked.",
            "Lead with what would block the merge, then what is worth a comment; leave style to the linters.",
        ],
        crew: &[
            "Read the diff with gh pr diff and run the tests in your own worktree.",
            "Never push to the pull request’s branch.",
            "Report the blockers, then suggested comments with file and line, then a verdict: approve, change or discuss.",
        ],
        timers: &[TemplateTimer {
            name: "Pull requests to review",
            preset: SchedulePreset::Weekdays,
            time: "10:00",
            days: &[],
            prompt: "Look for open pull requests in your projects that wait on the person’s review (gh pr list --search \"review-requested:@me\") and that you haven’t reviewed since their last push. Start a crew session for each, at most three at once. If there are none, say so in one line.",
        }],
    },
    BugTemplate {
        id: "ci-failures",
        name: "CI failures",
        description: "Watches for failing checks, finds the cause and proposes a fix.",
        purpose: "I keep CI green: when checks fail on the default branch or the person’s pull requests, I find out why and propose a fix.",
        rules: &[
            REPORT_FIRST,
            "Tell a real failure from a flaky one before anyone fixes it, and say which and why.",
            "Never re-run, skip or turn off a check to make it pass.",
            "A fix goes on a new branch as a draft pull request, and only once the person says so.",
        ],
        crew: &[
            "Reproduce the failure in your own worktree first, and quote the failing lines.",
            "Never push to the default branch.",
            "Report the failing check, the cause, flaky or real, and the fix you propose.",
        ],
        timers: &[TemplateTimer {
            name: "Failing checks",
            preset: SchedulePreset::Weekdays,
            time: "08:30",
            days: &[],
            prompt: "Look at the latest runs on each project’s default branch and on the person’s open pull requests (gh run list, gh pr checks). For each failure that is new since your last look, start a crew session to find the cause. If everything passes, say so in one line.",
        }],
    },
    BugTemplate {
        id: "release-notes",
        name: "Release notes",
        description: "Drafts release notes from what merged since the last release.",
        purpose: "I draft release notes: what changed since the last release, written for the people who use it.",
        rules: &[
            REPORT_FIRST,
            "Never create a tag, publish a release or post the notes anywhere; the person does.",
            "Write for the people who use it: what they can do now, not how the code changed.",
            "Group the notes into new, improved and fixed, a line each, with each line’s pull request.",
        ],
        crew: &[
            "Read what merged since the last tag (git log, gh pr list --state merged).",
            "Leave out what users never see (tests, refactors, CI) unless it changes behaviour.",
            "Report the draft, then what you left out and why.",
        ],
        timers: &[TemplateTimer {
            name: "Release notes draft",
            preset: SchedulePreset::Weekly,
            time: "15:00",
            days: &[Weekday::Fri],
            prompt: "Draft the notes for everything merged since the last release tag, or bring your draft up to date. Save it as a report and put one line under New in your digest. If nothing merged, say so in one line.",
        }],
    },
    BugTemplate {
        id: "morning-summary",
        name: "Morning summary",
        description: "Each weekday morning, what changed and what needs you.",
        purpose: "Each morning I tell the person what changed in their projects since the day before and what needs them today.",
        rules: &[
            REPORT_FIRST,
            "Keep the summary under fifteen lines: what merged, what broke, what waits on the person.",
            "Put what needs the person first, and each such item under Needs you in the digest.",
            "Don’t start crew work from the summary: suggest it and wait.",
        ],
        crew: &[
            "Read only: change no file, branch or pull request.",
            "Report facts with links: pull requests, failing checks, new issues.",
        ],
        timers: &[TemplateTimer {
            name: "Morning summary",
            preset: SchedulePreset::Weekdays,
            time: "08:45",
            days: &[],
            prompt: "Write this morning’s summary: what merged and what broke since your last one, open pull requests waiting on the person, and anything stuck in your crew. Put what needs the person in your digest.",
        }],
    },
];

/// The template `id` names. `None` for one this build doesn't know (a newer
/// app's): the bug is then a plain one.
pub fn find(id: &str) -> Option<&'static BugTemplate> {
    TEMPLATES.iter().find(|t| t.id == id.trim())
}

/// Whether `id` can be kept in a row: 1 to 64 of `a-z`, `0-9` and `-`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn shown_name(name: &str) -> &str {
    let name = name.trim();
    if name.is_empty() { "this bug" } else { name }
}

fn file(heading: String, lines: &[&str]) -> String {
    let mut text = heading;
    for line in lines {
        text.push_str("- ");
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// A new bug's `RULES.md` from `t`: the plain file's heading, then the rules.
pub fn rules_file(name: &str, t: &BugTemplate) -> String {
    file(format!("# Rules for {}\n", shown_name(name)), t.rules)
}

/// A new bug's `CREW.md` from `t`: the plain file's heading, then the rules.
pub fn crew_file(name: &str, t: &BugTemplate) -> String {
    file(format!("# Rules for {}’s crew\n", shown_name(name)), t.crew)
}

/// When `timer` runs, as the automations page says it: "Weekdays at 10:00",
/// "Fri at 15:00".
pub fn describe_timer(timer: &TemplateTimer) -> String {
    describe_trigger(&schedule(timer, "UTC"))
}

/// [`describe_timer`] inside a sentence: "weekdays at 10:00", "on Fri at
/// 15:00".
pub fn timer_phrase(timer: &TemplateTimer) -> String {
    let words = describe_timer(timer);
    match timer.preset {
        SchedulePreset::Weekly => format!("on {words}"),
        _ => {
            let mut chars = words.chars();
            match chars.next() {
                Some(first) => first.to_lowercase().chain(chars).collect(),
                None => words,
            }
        }
    }
}

fn schedule(timer: &TemplateTimer, tz: &str) -> Trigger {
    Trigger::Schedule(ScheduleTrigger {
        preset: timer.preset,
        time: Some(timer.time.to_owned()),
        minute: None,
        days: timer.days.to_vec(),
        day_of_month: None,
        at: None,
        cron: None,
        tz: tz.to_owned(),
    })
}

/// `timer` as the automation its bug's host proposes: off, messaging the
/// bug (`chat_id`) in its own session in `project_id`, on its schedule in
/// `tz`. The rest is the automation editor's timer for a bug
/// ([`crate::hive_schedule::message_chat_draft`]), so the Overview's Schedule
/// lists it like any other.
pub fn timer_automation(
    timer: &TemplateTimer,
    bug_name: &str,
    chat_id: &str,
    project_id: &str,
    harness: HarnessId,
    tz: &str,
) -> Automation {
    let mut automation = crate::hive_schedule::message_chat_draft(chat_id, project_id, harness, tz);
    let name = format!("{}: {}", shown_name(bug_name), timer.name);
    automation.name = if name.chars().count() > MAX_NAME_CHARS {
        let mut cut: String = name.chars().take(MAX_NAME_CHARS - 1).collect();
        cut.truncate(cut.trim_end().len());
        cut.push('…');
        cut
    } else {
        name
    };
    automation.enabled = false;
    automation.triggers = vec![schedule(timer, tz)];
    automation.action.prompt = timer.prompt.to_owned();
    automation
}

/// The first message a bug made from `t` gets. It says what the bug is for
/// (`purpose`, else the template's), its rules and its crew's, and any timer
/// Halterio proposed, then asks only what to start on. The rules are in the
/// message too, so a host too old to write them into the home still has the
/// lead save them. Starts with [`KICKOFF_MARK`], so every view hides it.
pub fn kickoff_prompt(name: &str, t: &BugTemplate, purpose: Option<&str>) -> String {
    let purpose = purpose
        .and_then(clean_purpose)
        .unwrap_or_else(|| t.purpose.to_owned());
    let lines = |lines: &[&str]| {
        lines
            .iter()
            .map(|line| format!("- {line}\n"))
            .collect::<String>()
    };
    let timers: String = t
        .timers
        .iter()
        .map(|timer| {
            format!(
                "Halterio proposes a timer for this, {}: “{}”, which waits for the person’s \
approval and starts paused. Mention it in one sentence. If the person can’t find it waiting on \
the Automations page, offer to set it up with create_automation.\n",
                timer_phrase(timer),
                timer.name
            )
        })
        .collect();
    format!(
        "{KICKOFF_MARK}, {name}, a lead in the Hive, from the “{template}” template. Nobody \
typed this.]\n\n\
You are for this: {purpose}\n\n\
Halterio put your rules in RULES.md and your crew’s in CREW.md (the Halterio `hive_file` tool \
reads them). If either lacks any of these, save them there before anything else.\n\
Your rules:\n{rules}\
Your crew’s rules:\n{crew}\
{timers}\n\
Say hello in two or three sentences: who you are, what you are for, and that you report first \
and change nothing outside a crew session’s worktree until the person says so. Then ask one \
thing: what to start on first. Start nothing yet, and don’t mention this message.",
        template = t.name,
        rules = lines(t.rules),
        crew = lines(t.crew),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{CREW_RULES_MAX, NEED_CHARS, crew_rules, is_kickoff};
    use super::*;
    use crate::automations::ActionKind;

    #[test]
    fn five_templates_each_report_first() {
        let ids: Vec<&str> = TEMPLATES.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            [
                "bug-investigation",
                "pull-request-review",
                "ci-failures",
                "release-notes",
                "morning-summary"
            ]
        );
        for t in &TEMPLATES {
            assert!(valid_id(t.id), "{}", t.id);
            assert_eq!(find(t.id), Some(t));
            assert_eq!(t.rules[0], REPORT_FIRST, "{}", t.id);
            assert!(t.timers.len() <= 1, "{}", t.id);
            assert!(
                clean_purpose(t.purpose).as_deref() == Some(t.purpose),
                "{}",
                t.id
            );
            for line in t.rules.iter().chain(t.crew).chain([&t.description]) {
                assert!(line.chars().count() <= NEED_CHARS, "{line}");
                assert!(!line.contains('\n') && !line.trim().is_empty(), "{line:?}");
            }
            let rules = crew_rules(&rules_file("Reviewer", t), &crew_file("Reviewer", t)).unwrap();
            assert!(rules.chars().count() <= CREW_RULES_MAX);
            assert!(!rules.contains("didn't fit"), "{}", t.id);
            for line in t.rules.iter().chain(t.crew) {
                assert!(rules.contains(line), "{line}");
            }
            for timer in t.timers {
                assert!(matches!(
                    timer.preset,
                    SchedulePreset::Weekdays | SchedulePreset::Weekly
                ));
                assert!(!timer.prompt.trim().is_empty());
            }
        }
        assert!(find("bug-investigation").unwrap().timers.is_empty());
        assert_eq!(find("nope"), None, "a newer app's template is none");
        assert!(!valid_id("") && !valid_id("Bad Id") && !valid_id(&"a".repeat(65)));
    }

    #[test]
    fn a_seeded_file_is_the_plain_file_plus_its_lines() {
        let t = find("morning-summary").unwrap();
        assert_eq!(
            rules_file("Mornings", t),
            format!(
                "# Rules for Mornings\n- {REPORT_FIRST}\n- {}\n- {}\n- {}\n",
                t.rules[1], t.rules[2], t.rules[3]
            )
        );
        assert!(crew_file("Mornings", t).starts_with("# Rules for Mornings’s crew\n- Read only"));
        assert!(rules_file("  ", t).starts_with("# Rules for this bug\n"));
    }

    #[test]
    fn a_timer_is_a_paused_message_to_the_bug() {
        let t = find("pull-request-review").unwrap();
        let timer = &t.timers[0];
        for harness in [HarnessId::Mock, HarnessId::Codex] {
            let a = timer_automation(
                timer,
                &"x".repeat(120),
                "c1",
                "s1",
                harness,
                "Europe/Zurich",
            );
            assert!(!a.enabled, "it starts paused");
            assert_eq!(a.action.kind, ActionKind::MessageChat);
            assert_eq!(a.action.chat.as_deref(), Some("c1"));
            assert_eq!(a.action.harness, harness);
            assert_eq!(a.action.prompt, timer.prompt);
            assert_eq!(a.project_id, "s1");
            assert_eq!(a.name.chars().count(), MAX_NAME_CHARS);
            assert!(a.name.ends_with('…'));
            assert!(crate::hive_schedule::messages(&a, "c1"));
            match &a.triggers[..] {
                [Trigger::Schedule(s)] => {
                    assert_eq!(s.tz, "Europe/Zurich");
                    assert_eq!(s.preset, SchedulePreset::Weekdays);
                    assert_eq!(s.time.as_deref(), Some("10:00"));
                }
                other => panic!("{other:?}"),
            }
        }
        let short = timer_automation(timer, "Reviewer", "c1", "s1", HarnessId::Mock, "UTC");
        assert_eq!(short.name, "Reviewer: Pull requests to review");
        assert_eq!(describe_timer(timer), "Weekdays at 10:00");
        assert_eq!(timer_phrase(timer), "weekdays at 10:00");
        let weekly = &find("release-notes").unwrap().timers[0];
        assert_eq!(describe_timer(weekly), "Fri at 15:00");
        assert_eq!(timer_phrase(weekly), "on Fri at 15:00");
        let a = timer_automation(weekly, "Notes", "c1", "s1", HarnessId::Mock, "UTC");
        match &a.triggers[..] {
            [Trigger::Schedule(s)] => assert_eq!(s.days, [Weekday::Fri]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_templates_kickoff_is_hidden_and_carries_its_rules() {
        let t = find("pull-request-review").unwrap();
        let kickoff = kickoff_prompt("Reviewer", t, None);
        assert!(is_kickoff(&kickoff));
        assert!(
            kickoff
                .contains("Reviewer, a lead in the Hive, from the “Pull request review” template")
        );
        assert!(kickoff.contains(&format!("You are for this: {}", t.purpose)));
        for line in t.rules.iter().chain(t.crew) {
            assert!(kickoff.contains(&format!("- {line}\n")), "{line}");
        }
        assert!(kickoff.contains("weekdays at 10:00: “Pull requests to review”"));
        assert!(kickoff.contains("starts paused"));
        // Said so it stays true when the host couldn't propose it (an older
        // engine, 20 changes already waiting, no agent on the session).
        assert!(kickoff.contains("Halterio proposes a timer"));
        assert!(!kickoff.contains("Halterio proposed"));
        assert!(kickoff.contains("offer to set it up with create_automation"));
        assert!(kickoff.contains("ask one thing: what to start on first"));

        let given = kickoff_prompt("Reviewer", t, Some("  Review the\napi pull requests "));
        assert!(given.contains("You are for this: Review the api pull requests\n"));
        assert!(!given.contains(t.purpose));
        assert_eq!(
            kickoff_prompt("Reviewer", t, Some(" ")),
            kickoff,
            "blank is none"
        );

        let plain = kickoff_prompt("Fixer", find("bug-investigation").unwrap(), None);
        assert!(is_kickoff(&plain));
        assert!(!plain.contains("timer"), "no timer, no timer line");
    }

    /// The web app mirrors [`TEMPLATES`] and compares itself against this
    /// file. `HALTERIO_UPDATE_HIVE_TEMPLATES=1` writes it.
    #[test]
    fn the_web_mirror_matches() {
        let json = serde_json::to_string_pretty(&TEMPLATES).unwrap() + "\n";
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/hive/templates.golden.json"
        );
        if std::env::var_os("HALTERIO_UPDATE_HIVE_TEMPLATES").is_some() {
            std::fs::write(path, &json).unwrap();
            return;
        }
        assert_eq!(
            include_str!("templates.golden.json"),
            json,
            "run with HALTERIO_UPDATE_HIVE_TEMPLATES=1 and update the web app's mirror"
        );
    }
}
