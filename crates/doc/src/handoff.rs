//! The handoff brief (plan Q10): what a chat carries over when it changes
//! harness, shown to the user as a card and handed to the new harness ahead
//! of the replayed history.
//!
//! One piece on purpose: Q12 (edit/resend, fork from any message) builds the
//! same brief for a harness that can't resume mid-history. The facts (goal,
//! files, diff, open questions) come from the transcript and the checkout;
//! `summary` is the outgoing harness's own account of the work, when it
//! could write one.

use serde::{Deserialize, Serialize};

/// Longest goal kept, in characters.
pub const HANDOFF_GOAL_CHARS: usize = 600;
/// Longest summary kept, in characters.
pub const HANDOFF_SUMMARY_CHARS: usize = 2_400;
/// Files listed at most; the rest are counted in `more_files`.
pub const HANDOFF_FILES: usize = 24;
/// Open questions kept at most.
pub const HANDOFF_QUESTIONS: usize = 5;
/// Longest diff kept, in characters (the head of `git diff`).
pub const HANDOFF_DIFF_CHARS: usize = 6_000;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffBrief {
    /// What the user asked for: the conversation's first request.
    #[serde(default)]
    pub goal: String,
    /// The outgoing harness's own account of where the work stands. `None`
    /// when it couldn't write one (no text-only path, signed out, at its
    /// limit, too slow): the card then says the brief was built from the
    /// transcript alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Harness slug that wrote `summary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_by: Option<String>,
    /// Files the earlier turns wrote or edited, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Files touched beyond [`HANDOFF_FILES`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_files: usize,
    /// `git diff --stat` of the checkout at the handoff, when it has changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<String>,
    /// The head of the checkout's uncommitted diff, clipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_diff: Option<String>,
    /// Questions the last reply left open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_questions: Vec<String>,
    /// What changed around the agent at the handoff ([`crate::ForkSeam`]'s
    /// `note`): a session that moved to another computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl HandoffBrief {
    pub fn is_empty(&self) -> bool {
        self.goal.is_empty()
            && self.summary.is_none()
            && self.files.is_empty()
            && self.diff_stat.is_none()
            && self.open_questions.is_empty()
            && self.note.is_none()
    }

    /// Rough size, for [`crate::MessagePart::byte_len`].
    pub fn byte_len(&self) -> usize {
        self.goal.len()
            + self.summary.as_ref().map_or(0, String::len)
            + self.files.iter().map(String::len).sum::<usize>()
            + self.diff_stat.as_ref().map_or(0, String::len)
            + self.last_diff.as_ref().map_or(0, String::len)
            + self.open_questions.iter().map(String::len).sum::<usize>()
            + self.note.as_ref().map_or(0, String::len)
    }

    /// The brief as the incoming harness reads it, ahead of the replayed
    /// conversation. `from` is the outgoing provider's display name.
    pub fn render_for_agent(&self, from: &str) -> String {
        let mut out = format!("<handoff_brief from=\"{}\">\n", escape(from));
        if let Some(note) = &self.note {
            out.push_str(note);
            out.push('\n');
        }
        if !self.goal.is_empty() {
            out.push_str(&format!("Goal: {}\n", self.goal));
        }
        if let Some(summary) = &self.summary {
            out.push_str(&format!("Where it stands ({from}'s summary):\n{summary}\n"));
        }
        if !self.files.is_empty() {
            out.push_str("Files touched:\n");
            for file in &self.files {
                out.push_str(&format!("- {file}\n"));
            }
            if self.more_files > 0 {
                out.push_str(&format!("- …and {} more\n", self.more_files));
            }
        }
        if let Some(stat) = &self.diff_stat {
            out.push_str(&format!("Uncommitted changes (git diff --stat):\n{stat}\n"));
        }
        if let Some(diff) = &self.last_diff {
            out.push_str(&format!("Last diff (head):\n```diff\n{diff}\n```\n"));
        }
        if !self.open_questions.is_empty() {
            out.push_str("Open questions from the last reply:\n");
            for question in &self.open_questions {
                out.push_str(&format!("- {question}\n"));
            }
        }
        out.push_str("</handoff_brief>");
        out
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// `text` cut to `max` characters on a char boundary, marked when cut.
pub fn clip_brief_text(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
        None => text.to_owned(),
    }
}

/// The questions a reply ends on: sentences ending in `?` from its last
/// paragraphs, newest last, at most [`HANDOFF_QUESTIONS`].
pub fn open_questions(reply: &str) -> Vec<String> {
    let mut questions = Vec::new();
    let mut fenced = false;
    for line in reply.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•', ' ']).trim();
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        // Split on sentence ends, keeping the question mark.
        let mut start = 0;
        for (ix, ch) in line.char_indices() {
            if matches!(ch, '.' | '!' | '?') {
                let sentence = line[start..=ix].trim();
                if ch == '?' && sentence.chars().count() > 3 {
                    questions.push(clip_brief_text(sentence, 240));
                }
                start = ix + ch.len_utf8();
            }
        }
    }
    let skip = questions.len().saturating_sub(HANDOFF_QUESTIONS);
    questions.drain(..skip);
    questions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_the_sentences_ending_in_a_question_mark() {
        let reply = "I wrote notes.txt. Should I also add a test for it?\n\n\
                     - Do you want CI too? Fine either way.\n```\nlet x = a?;\n```";
        assert_eq!(
            open_questions(reply),
            vec!["Should I also add a test for it?", "Do you want CI too?"]
        );
        assert!(open_questions("Done.").is_empty());
    }

    #[test]
    fn the_brief_renders_every_section_it_has() {
        let brief = HandoffBrief {
            goal: "Write notes".into(),
            summary: Some("notes.txt exists".into()),
            summary_by: Some("claude-code".into()),
            files: vec!["notes.txt".into()],
            more_files: 2,
            diff_stat: Some(" notes.txt | 1 +".into()),
            last_diff: None,
            open_questions: vec!["Add a test?".into()],
            note: Some("The session moved here.".into()),
        };
        let text = brief.render_for_agent("Claude Code");
        assert!(text.starts_with("<handoff_brief from=\"Claude Code\">"));
        for needle in [
            "Goal: Write notes",
            "Claude Code's summary",
            "- notes.txt",
            "…and 2 more",
            "git diff --stat",
            "- Add a test?",
        ] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }
        assert!(!text.contains("Last diff"));
        let json = serde_json::to_value(&brief).unwrap();
        assert_eq!(json["summaryBy"], "claude-code");
        assert_eq!(serde_json::from_value::<HandoffBrief>(json).unwrap(), brief);
    }
}
