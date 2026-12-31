//! Answers the person can tap (H10, docs/design/hive.md §5): a "Needs you"
//! line may end with two or three short answers in square brackets,
//! `Ship it behind a flag, or to everyone? [Behind a flag | To everyone]`.
//! Every view draws them as buttons, and a tap sends the bug an ordinary
//! message from the person that quotes the line and gives the answer
//! ([`answer_message`]).
//!
//! The answers stay inside the line, so the row's `needs` is still a list of
//! strings: an older engine or client shows the brackets as text.

/// How many answers a line may offer, and how long each may be. A line
/// offering more, or a longer one, is plain text.
pub const MAX_CHOICES: usize = 3;
pub const CHOICE_CHARS: usize = 40;

/// How much of a line its words keep when its answers take the rest
/// ([`fit_need`]): a line whose answers leave less is plain text.
const TEXT_MIN_CHARS: usize = 20;

/// A "Needs you" line and the answers it offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedLine {
    /// The line without its answers: what a view shows as its words.
    pub text: String,
    /// Two or three answers, or none, without the mark of a suggested one.
    pub choices: Vec<String>,
    /// Which of them the bug suggests (H19): the one that ends with one of
    /// [`SUGGESTED_MARKS`]. `None` when it marks none, or more than one.
    pub suggested: Option<usize>,
}

/// How a line marks the answer the bug suggests, `[Fix first (suggested) |
/// Quarantine]`. An app from before H19 shows the words as they are, and the
/// answer still says what it means.
pub const SUGGESTED_MARKS: [&str; 2] = ["(suggested)", "(recommended)"];

/// `choice` without its mark, and whether it had one.
fn unmark(choice: &str) -> (String, bool) {
    for mark in SUGGESTED_MARKS {
        let Some(cut) = choice.len().checked_sub(mark.len()) else {
            continue;
        };
        if choice.is_char_boundary(cut) && choice[cut..].eq_ignore_ascii_case(mark) {
            return (choice[..cut].trim_end().to_owned(), true);
        }
    }
    (choice.to_owned(), false)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `item` and the answers it offers, if it ends with two or three of them in
/// brackets split by `|`: the last `[` before the closing `]` opens them,
/// none may be empty or longer than [`CHOICE_CHARS`], and words must come
/// before them. Anything else is plain text: `[draft]`, `[WIP]`, a Markdown
/// link (it ends with `)`), four answers.
pub fn need_line(item: &str) -> NeedLine {
    let plain = || NeedLine {
        text: item.trim().to_owned(),
        choices: Vec::new(),
        suggested: None,
    };
    let Some(body) = item.trim().strip_suffix(']') else {
        return plain();
    };
    let Some(open) = body.rfind('[') else {
        return plain();
    };
    let inner = &body[open + 1..];
    if inner.contains(']') {
        return plain();
    }
    let (choices, marked): (Vec<String>, Vec<bool>) = inner
        .split('|')
        .map(|choice| unmark(&one_line(choice)))
        .unzip();
    let text = body[..open].trim();
    if !(2..=MAX_CHOICES).contains(&choices.len())
        || choices
            .iter()
            .any(|choice| choice.is_empty() || choice.chars().count() > CHOICE_CHARS)
        || text.is_empty()
    {
        return plain();
    }
    let mut marks = (0..marked.len()).filter(|index| marked[*index]);
    let suggested = marks.next().filter(|_| marks.next().is_none());
    NeedLine {
        text: text.to_owned(),
        choices,
        suggested,
    }
}

/// What a tap on `choice` sends the bug: the line quoted, then the answer,
/// each on one line. The person's message, nothing else.
pub fn answer_message(text: &str, choice: &str) -> String {
    format!("> {}\n\n{}", one_line(text), one_line(choice))
}

/// `line` cut to `max` characters with "…". A line with answers keeps them
/// whole, in one spelling (`[A | B]`), and its words are cut instead, so a
/// long line doesn't lose its buttons and the same answers always give the
/// same line.
pub(super) fn fit_need(line: &str, max: usize) -> String {
    let need = need_line(line);
    if !need.choices.is_empty() {
        let choices: Vec<String> = need
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                if need.suggested == Some(index) {
                    format!("{choice} {}", SUGGESTED_MARKS[0])
                } else {
                    choice.clone()
                }
            })
            .collect();
        let suffix = format!(" [{}]", choices.join(" | "));
        let room = max.saturating_sub(suffix.chars().count());
        if room >= TEXT_MIN_CHARS {
            return format!("{}{suffix}", cut(&need.text, room));
        }
    }
    cut(line, max)
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::super::{NEED_CHARS, clean_needs, digest_needs};
    use super::*;

    fn choices(line: &str) -> Vec<String> {
        need_line(line).choices
    }

    #[test]
    fn a_line_ending_with_two_or_three_answers_offers_them() {
        assert_eq!(
            need_line("Ship the Safari fix behind a flag, or to everyone? [Behind a flag | To everyone]"),
            NeedLine {
                text: "Ship the Safari fix behind a flag, or to everyone?".into(),
                choices: vec!["Behind a flag".into(), "To everyone".into()],
                suggested: None,
            }
        );
        assert_eq!(choices("Which provider? [Stripe|Adyen|  Both ]"), ["Stripe", "Adyen", "Both"]);
        // Brackets earlier in the line are its words.
        assert_eq!(
            need_line("[a] text [B | C]"),
            NeedLine {
                text: "[a] text".into(),
                choices: vec!["B".into(), "C".into()],
                suggested: None,
            }
        );
    }

    #[test]
    fn one_answer_can_be_the_suggested_one() {
        let need = need_line("Fix them, or set them aside? [Fix first (Suggested) | Set aside]");
        assert_eq!(need.choices, ["Fix first", "Set aside"]);
        assert_eq!(need.suggested, Some(0));
        assert_eq!(need_line("Which? [A | B (recommended)]").suggested, Some(1));
        // Two marks say nothing; a mark alone is no answer.
        assert_eq!(need_line("Which? [A (suggested) | B (suggested)]").suggested, None);
        assert!(choices("Which? [(suggested) | B]").is_empty());
        // A row keeps the mark, in one spelling.
        assert_eq!(
            clean_needs(&["Which? [A|B (Recommended)]".into()]),
            ["Which? [A | B (suggested)]"]
        );
    }

    #[test]
    fn anything_else_is_plain_text() {
        for line in [
            "Review the spec [draft]",
            "[WIP]",
            "Pick one [A | B | C | D]",
            "Pick one [A | ]",
            "Pick one [ | B]",
            "Read [the spec](https://example.com/a|b)",
            "Pick one [A | B] please",
            "[A | B]",
            "  [A | B]",
            "Odd [A ] B]",
            "No brackets at all",
        ] {
            let need = need_line(line);
            assert!(need.choices.is_empty(), "{line:?}");
            assert_eq!(need.text, line.trim(), "{line:?}");
        }
        let long = format!("Pick one [{} | B]", "x".repeat(CHOICE_CHARS + 1));
        assert!(choices(&long).is_empty());
        let longest = format!("Pick one [{} | B]", "x".repeat(CHOICE_CHARS));
        assert_eq!(choices(&longest).len(), 2);
    }

    #[test]
    fn a_long_line_keeps_its_answers_whole() {
        let line = format!("{} [Retry three times | Page me]", "word ".repeat(52).trim());
        assert!(line.chars().count() > 250);
        let kept = clean_needs(&[line]);
        assert!(kept[0].chars().count() <= NEED_CHARS, "{}", kept[0]);
        assert!(kept[0].ends_with("… [Retry three times | Page me]"), "{}", kept[0]);
        assert_eq!(choices(&kept[0]), ["Retry three times", "Page me"]);

        // One spelling for the same answers.
        assert_eq!(clean_needs(&["x  [A|B]".into()]), ["x [A | B]"]);
        assert_eq!(clean_needs(&["- Ship it? [ Yes |No ]".into()]), ["Ship it? [Yes | No]"]);
        // Plain text is cut as before.
        let plain = clean_needs(&["y".repeat(500)]);
        assert_eq!(plain[0].chars().count(), NEED_CHARS);
        assert!(plain[0].ends_with('…'));
    }

    #[test]
    fn a_digest_keeps_a_line_with_answers() {
        let digest = "## Needs you\n- Merge #281 once ui-tests are green again? [Merge it | Leave it to me]\n- Name the bug\n## New\n";
        let needs = digest_needs(digest);
        assert_eq!(
            needs,
            [
                "Merge #281 once ui-tests are green again? [Merge it | Leave it to me]",
                "Name the bug"
            ]
        );
        assert_eq!(choices(&needs[0]), ["Merge it", "Leave it to me"]);
    }

    #[test]
    fn a_tap_sends_the_line_quoted_and_the_answer() {
        assert_eq!(answer_message("Ship it?", "Yes"), "> Ship it?\n\nYes");
        // Each stays on its line.
        assert_eq!(answer_message("Ship\nit?", " Not\nyet "), "> Ship it?\n\nNot yet");
    }
}
