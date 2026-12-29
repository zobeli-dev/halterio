//! A dialog an agent makes to ask the person something
//! (docs/design/agent-dialogs.md): a title and a list of blocks from a fixed
//! set, which Halterio draws. Never HTML or code, so a dialog always looks
//! like Halterio and can't pass itself off as one of its approvals.
//!
//! Everything in a [`Dialog`] came from an agent. [`Dialog::validate`]
//! refuses what doesn't fit when the agent sends it; [`Dialog::clipped`] cuts
//! what a doc holds to the same limits when it is read, whoever wrote it.
//! The checks on an answer and its words are here too, so the app and the
//! chat's host can't disagree.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const TITLE_CHARS: usize = 120;
/// A text block, Markdown.
pub const TEXT_CHARS: usize = 4_000;
/// A question's words, an option's description, a caption.
pub const LINE_CHARS: usize = 300;
pub const OPTION_CHARS: usize = 80;
pub const MAX_BLOCKS: usize = 16;
pub const MAX_QUESTIONS: usize = 8;
pub const MAX_OPTIONS: usize = 8;
/// Pictures in one dialog, on its options included.
pub const MAX_PICTURES: usize = 8;
/// All pictures of one dialog together, so one request stays under the
/// local connection's frame limit.
pub const MAX_PICTURE_BYTES: usize = crate::SHOWN_IMAGE_MAX_BYTES;
/// What the person writes in one field.
pub const ANSWER_CHARS: usize = 8_000;
/// Dialogs one chat may have open at once.
pub const MAX_OPEN: usize = 3;

/// A picture on the chat's host, in its uploads folder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    /// In a request from an agent, its index in the request's images.
    pub path: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
    /// The agent's pick. Shown, never chosen for the person.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suggested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Block {
    /// Markdown to read.
    Text { text: String },
    Image {
        picture: Picture,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// Pick one, or several. The person can always write their own answer.
    Choice {
        #[serde(default)]
        id: String,
        label: String,
        options: Vec<Choice>,
        #[serde(default)]
        multiple: bool,
        #[serde(default)]
        optional: bool,
    },
    Input {
        #[serde(default)]
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        /// What the field starts with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        optional: bool,
    },
    /// A kind a newer Halterio knows.
    #[serde(other)]
    Unknown,
}

impl Block {
    /// The question's id, label and whether it may stay empty.
    pub fn question(&self) -> Option<(&str, &str, bool)> {
        match self {
            Block::Choice {
                id,
                label,
                optional,
                ..
            }
            | Block::Input {
                id,
                label,
                optional,
                ..
            } => Some((id, label, *optional)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dialog {
    pub title: String,
    pub blocks: Vec<Block>,
    /// Ends in "Approve" and "Ask for changes" instead of "Send". It only
    /// tells the agent what the person said: it grants nothing.
    #[serde(default)]
    pub approval: bool,
}

/// An open dialog as the session's row lists it, for the sidebar and the
/// notifications of devices that don't have the transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDialog {
    pub id: String,
    pub title: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Approve,
    RequestChanges,
}

/// The person's answer to one question.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub id: String,
    /// Indexes of the options picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<usize>,
    /// What they wrote: the field's text, or their own answer to a choice.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl Answer {
    pub fn is_empty(&self) -> bool {
        self.picks.is_empty() && self.text.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    /// Only for a dialog with `approval`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

impl Response {
    pub fn answer(&self, id: &str) -> Option<&Answer> {
        self.answers.iter().find(|answer| answer.id == id)
    }
}

/// How a dialog ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DialogOutcome {
    Answered,
    /// The person closed it without answering.
    Skipped,
    /// The agent took it back.
    Withdrawn,
}

impl DialogOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            DialogOutcome::Answered => "answered",
            DialogOutcome::Skipped => "skipped",
            DialogOutcome::Withdrawn => "withdrawn",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        [Self::Answered, Self::Skipped, Self::Withdrawn]
            .into_iter()
            .find(|outcome| outcome.as_str() == raw)
    }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// `text` on one line, or a sentence for the agent when it doesn't fit.
fn line(what: &str, text: &str, max: usize) -> Result<String, String> {
    let text = single_line(text);
    if text.is_empty() {
        return Err(format!("{what} is empty."));
    }
    if text.chars().count() > max {
        return Err(format!("{what} is at most {max} characters."));
    }
    Ok(text)
}

fn optional_line(what: &str, text: Option<&str>, max: usize) -> Result<Option<String>, String> {
    match text.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => line(what, text, max).map(Some),
        None => Ok(None),
    }
}

impl Dialog {
    /// Trim it, number its questions, and refuse what doesn't fit with a
    /// sentence the agent can act on.
    pub fn validate(self) -> Result<Self, String> {
        let title = line("The title", &self.title, TITLE_CHARS)?;
        if self.blocks.is_empty() && !self.approval {
            return Err("A dialog needs at least one block.".into());
        }
        if self.blocks.len() > MAX_BLOCKS {
            return Err(format!("A dialog has at most {MAX_BLOCKS} blocks."));
        }
        let mut questions = 0;
        let mut next_id = || {
            questions += 1;
            format!("q{questions}")
        };
        let mut blocks = Vec::with_capacity(self.blocks.len());
        for block in self.blocks {
            blocks.push(match block {
                Block::Text { text } => {
                    let text = text.trim().to_owned();
                    if text.is_empty() {
                        return Err("A text block is empty.".into());
                    }
                    if text.chars().count() > TEXT_CHARS {
                        return Err(format!("A text block is at most {TEXT_CHARS} characters."));
                    }
                    Block::Text { text }
                }
                Block::Image { picture, caption } => Block::Image {
                    picture,
                    caption: optional_line("A caption", caption.as_deref(), LINE_CHARS)?,
                },
                Block::Choice {
                    label,
                    options,
                    multiple,
                    optional,
                    ..
                } => {
                    if !(2..=MAX_OPTIONS).contains(&options.len()) {
                        return Err(format!("A choice has 2 to {MAX_OPTIONS} options."));
                    }
                    let mut clean: Vec<Choice> = Vec::with_capacity(options.len());
                    for option in options {
                        let label = line("An option", &option.label, OPTION_CHARS)?;
                        if clean.iter().any(|seen| seen.label == label) {
                            return Err(format!("Two options are both “{label}”."));
                        }
                        clean.push(Choice {
                            label,
                            description: optional_line(
                                "An option’s description",
                                option.description.as_deref(),
                                LINE_CHARS,
                            )?,
                            picture: option.picture,
                            suggested: option.suggested,
                        });
                    }
                    if !multiple && clean.iter().filter(|option| option.suggested).count() > 1 {
                        return Err("Suggest one option of a choice where one is picked.".into());
                    }
                    Block::Choice {
                        id: next_id(),
                        label: line("A question", &label, LINE_CHARS)?,
                        options: clean,
                        multiple,
                        optional,
                    }
                }
                Block::Input {
                    label,
                    placeholder,
                    value,
                    multiline,
                    optional,
                    ..
                } => {
                    let value = value.filter(|value| !value.trim().is_empty());
                    if value
                        .as_ref()
                        .is_some_and(|v| v.chars().count() > TEXT_CHARS)
                    {
                        return Err(format!(
                            "A field starts with at most {TEXT_CHARS} characters."
                        ));
                    }
                    // A field of one line can't hold more.
                    let multiline = multiline || value.as_ref().is_some_and(|v| v.contains('\n'));
                    Block::Input {
                        id: next_id(),
                        label: line("A question", &label, LINE_CHARS)?,
                        placeholder: optional_line(
                            "A placeholder",
                            placeholder.as_deref(),
                            OPTION_CHARS,
                        )?,
                        value,
                        multiline,
                        optional,
                    }
                }
                Block::Unknown => {
                    return Err("A block’s type is text, image, choice or input.".into());
                }
            });
        }
        if questions > MAX_QUESTIONS {
            return Err(format!("A dialog asks at most {MAX_QUESTIONS} questions."));
        }
        if questions == 0 && !self.approval {
            return Err(
                "A dialog asks something: add a choice or an input, or set approval.".into(),
            );
        }
        let dialog = Self {
            title,
            blocks,
            approval: self.approval,
        };
        if dialog.pictures().count() > MAX_PICTURES {
            return Err(format!("A dialog has at most {MAX_PICTURES} pictures."));
        }
        Ok(dialog)
    }

    /// The dialog as a doc holds it, cut to the limits [`Self::validate`]
    /// keeps. `None` when it has no title, so nothing is drawn.
    pub fn clipped(mut self) -> Option<Self> {
        self.title = clip(&single_line(&self.title), TITLE_CHARS);
        if self.title.is_empty() {
            return None;
        }
        self.blocks.truncate(MAX_BLOCKS);
        let short = |text: &mut Option<String>, max: usize| {
            if let Some(text) = text {
                *text = clip(&single_line(text), max);
            }
        };
        let mut pictures = 0;
        for block in &mut self.blocks {
            match block {
                Block::Text { text } => *text = clip(text, TEXT_CHARS),
                Block::Image { caption, .. } => {
                    pictures += 1;
                    if pictures > MAX_PICTURES {
                        *block = Block::Unknown;
                    } else {
                        short(caption, LINE_CHARS);
                    }
                }
                Block::Choice { label, options, .. } => {
                    *label = clip(&single_line(label), LINE_CHARS);
                    options.truncate(MAX_OPTIONS);
                    for option in options {
                        option.label = clip(&single_line(&option.label), OPTION_CHARS);
                        short(&mut option.description, LINE_CHARS);
                        if option.picture.is_some() {
                            pictures += 1;
                            if pictures > MAX_PICTURES {
                                option.picture = None;
                            }
                        }
                    }
                }
                Block::Input {
                    label,
                    placeholder,
                    value,
                    ..
                } => {
                    *label = clip(&single_line(label), LINE_CHARS);
                    short(placeholder, OPTION_CHARS);
                    if let Some(value) = value {
                        *value = clip(value, TEXT_CHARS);
                    }
                }
                Block::Unknown => {}
            }
        }
        Some(self)
    }

    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        self.blocks.iter().flat_map(|block| {
            let (one, options) = match block {
                Block::Image { picture, .. } => (Some(picture), &[][..]),
                Block::Choice { options, .. } => (None, options.as_slice()),
                _ => (None, &[][..]),
            };
            one.into_iter()
                .chain(options.iter().filter_map(|option| option.picture.as_ref()))
        })
    }

    pub fn pictures_mut(&mut self) -> Vec<&mut Picture> {
        let mut out = Vec::new();
        for block in &mut self.blocks {
            match block {
                Block::Image { picture, .. } => out.push(picture),
                Block::Choice { options, .. } => {
                    out.extend(options.iter_mut().filter_map(|o| o.picture.as_mut()))
                }
                _ => {}
            }
        }
        out
    }

    /// Whether this build can't draw all of it: a newer host asked something
    /// it doesn't know, so it can't be answered here.
    pub fn has_unknown(&self) -> bool {
        self.blocks.contains(&Block::Unknown)
    }

    /// What stops `response` from being sent, in words for the person.
    pub fn problem(&self, response: &Response) -> Option<String> {
        if self.approval != response.decision.is_some() {
            return Some("Approve it, or ask for changes.".into());
        }
        let too_long = |text: &str| text.chars().count() > ANSWER_CHARS;
        if too_long(&response.comment) || response.answers.iter().any(|a| too_long(&a.text)) {
            return Some(format!("An answer has at most {ANSWER_CHARS} characters."));
        }
        for block in &self.blocks {
            let Block::Choice {
                id,
                options,
                multiple,
                ..
            } = block
            else {
                continue;
            };
            let Some(answer) = response.answer(id) else {
                continue;
            };
            let count = answer.picks.len() + usize::from(!answer.text.trim().is_empty());
            if answer.picks.iter().any(|ix| *ix >= options.len()) || (!multiple && count > 1) {
                return Some("Pick one of the options.".into());
            }
        }
        // Changes can be asked for whatever is still open.
        if response.decision == Some(Decision::RequestChanges) {
            return response
                .comment
                .trim()
                .is_empty()
                .then(|| "Say what to change.".into());
        }
        self.blocks
            .iter()
            .filter_map(Block::question)
            .find(|(id, _, optional)| !optional && response.answer(id).is_none_or(Answer::is_empty))
            .map(|(_, label, _)| format!("Answer “{label}” first."))
    }

    /// The answer as the message the agent gets, from the person: what each
    /// question asked and what they said.
    pub fn answer_message(&self, response: &Response) -> String {
        let mut out = match response.decision {
            Some(Decision::Approve) => format!("I approve “{}”.", self.title),
            Some(Decision::RequestChanges) => {
                format!("I’d like changes to “{}”.", self.title)
            }
            None => format!("My answers to “{}”:", self.title),
        };
        let comment = response.comment.trim();
        if !comment.is_empty() {
            out.push_str("\n\n");
            out.push_str(comment);
        }
        for block in &self.blocks {
            let Some((id, label, _)) = block.question() else {
                continue;
            };
            let answer = response.answer(id).filter(|answer| !answer.is_empty());
            // Left open on purpose: worth saying only when it all was asked for.
            let Some(answer) = answer else {
                if response.decision != Some(Decision::RequestChanges) {
                    out.push_str(&format!("\n\n**{label}**\nNo answer"));
                }
                continue;
            };
            let picked = match block {
                Block::Choice { options, .. } => answer
                    .picks
                    .iter()
                    .filter_map(|ix| options.get(*ix))
                    .map(|option| option.label.as_str())
                    .collect(),
                _ => Vec::new(),
            };
            let own = Some(answer.text.trim()).filter(|text| !text.is_empty());
            let said: Vec<&str> = picked.into_iter().chain(own).collect();
            out.push_str(&format!("\n\n**{label}**\n"));
            match said.as_slice() {
                [one] => out.push_str(one),
                many => out.push_str(
                    &many
                        .iter()
                        .map(|said| format!("- {said}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
            }
        }
        out
    }

    /// What the agent gets when the person closes the dialog unanswered.
    pub fn skip_message(&self) -> String {
        format!(
            "I’m skipping “{}” without an answer. Go on without it if you can, and don’t ask the same again.",
            self.title
        )
    }

    /// What an app that can't draw dialogs shows in its place.
    pub fn fallback_text(&self) -> String {
        format!(
            "Asked in a dialog: “{}”. Open this session in Halterio on a computer to answer.",
            self.title
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(options: &[&str], multiple: bool, optional: bool) -> Block {
        Block::Choice {
            id: String::new(),
            label: "Which button?".into(),
            options: options
                .iter()
                .map(|label| Choice {
                    label: (*label).into(),
                    ..Default::default()
                })
                .collect(),
            multiple,
            optional,
        }
    }

    fn input(optional: bool) -> Block {
        Block::Input {
            id: String::new(),
            label: "Anything else?".into(),
            placeholder: None,
            value: None,
            multiline: true,
            optional,
        }
    }

    fn dialog(blocks: Vec<Block>, approval: bool) -> Dialog {
        Dialog {
            title: " Checkout\n button ".into(),
            blocks,
            approval,
        }
        .validate()
        .unwrap()
    }

    fn picks(id: &str, picks: &[usize]) -> Answer {
        Answer {
            id: id.into(),
            picks: picks.to_vec(),
            text: String::new(),
        }
    }

    fn wrote(id: &str, text: &str) -> Answer {
        Answer {
            id: id.into(),
            picks: Vec::new(),
            text: text.into(),
        }
    }

    #[test]
    fn a_dialog_is_trimmed_and_its_questions_numbered() {
        let made = dialog(
            vec![
                Block::Text {
                    text: " Hi ".into(),
                },
                choice(&["Round", " Square "], false, false),
                input(true),
            ],
            false,
        );
        assert_eq!(made.title, "Checkout button");
        assert_eq!(made.blocks[0], Block::Text { text: "Hi".into() });
        let ids: Vec<_> = made
            .blocks
            .iter()
            .filter_map(Block::question)
            .map(|(id, ..)| id)
            .collect();
        assert_eq!(ids, ["q1", "q2"]);
    }

    #[test]
    fn what_doesnt_fit_is_refused_with_a_reason() {
        let refused = |blocks: Vec<Block>| {
            Dialog {
                title: "T".into(),
                blocks,
                approval: false,
            }
            .validate()
            .unwrap_err()
        };
        assert_eq!(refused(vec![]), "A dialog needs at least one block.");
        assert!(refused(vec![Block::Text { text: "x".into() }]).starts_with("A dialog asks"));
        assert_eq!(
            refused(vec![choice(&["One"], false, false)]),
            "A choice has 2 to 8 options."
        );
        assert_eq!(
            refused(vec![choice(&["One", "One"], false, false)]),
            "Two options are both “One”."
        );
        assert_eq!(
            refused(vec![Block::Unknown]),
            "A block’s type is text, image, choice or input."
        );
        assert!(refused(vec![input(false); 9]).contains("at most 8 questions"));
        let title = Dialog {
            title: "x".repeat(121),
            blocks: vec![input(false)],
            approval: false,
        };
        assert_eq!(
            title.validate().unwrap_err(),
            "The title is at most 120 characters."
        );
    }

    #[test]
    fn a_foreign_writers_dialog_is_cut_and_one_without_a_title_isnt_drawn() {
        let mut long = dialog(vec![choice(&["A", "B"], false, false)], false);
        long.title = "t".repeat(500);
        long.blocks = vec![
            Block::Image {
                picture: Picture::default(),
                caption: Some("c".repeat(900)),
            };
            40
        ];
        let cut = long.clone().clipped().unwrap();
        assert_eq!(cut.title.chars().count(), TITLE_CHARS + 1);
        assert_eq!(cut.blocks.len(), MAX_BLOCKS);
        assert_eq!(cut.pictures().count(), MAX_PICTURES);
        long.title = " ".into();
        assert_eq!(long.clipped(), None);
    }

    /// A block of a newer Halterio must not lose the dialog: the rest shows,
    /// and it says it can't be answered here.
    #[test]
    fn a_newer_block_reads_as_unknown() {
        let read: Dialog = serde_json::from_value(serde_json::json!({
            "title": "T",
            "blocks": [{ "type": "slider", "min": 1 }, { "type": "text", "text": "Hi" }],
        }))
        .unwrap();
        assert_eq!(
            read.blocks,
            [Block::Unknown, Block::Text { text: "Hi".into() }]
        );
        assert!(read.has_unknown());
    }

    #[test]
    fn required_questions_are_asked_for_by_name() {
        let made = dialog(
            vec![choice(&["Round", "Square"], false, false), input(true)],
            false,
        );
        let answered = |answers| Response {
            answers,
            ..Default::default()
        };
        assert_eq!(
            made.problem(&answered(vec![])).unwrap(),
            "Answer “Which button?” first."
        );
        assert_eq!(made.problem(&answered(vec![picks("q1", &[1])])), None);
        // Their own words are an answer; both at once aren't one pick.
        assert_eq!(made.problem(&answered(vec![wrote("q1", "Oval")])), None);
        let both = Answer {
            text: "Oval".into(),
            ..picks("q1", &[0])
        };
        assert!(made.problem(&answered(vec![both])).is_some());
        assert!(
            made.problem(&answered(vec![picks("q1", &[0, 1])]))
                .is_some()
        );
        assert!(made.problem(&answered(vec![picks("q1", &[2])])).is_some());
        assert!(
            made.problem(&answered(vec![
                picks("q1", &[0]),
                wrote("q2", &"x".repeat(ANSWER_CHARS + 1))
            ]))
            .is_some()
        );
    }

    #[test]
    fn changes_need_a_comment_and_nothing_else() {
        let made = dialog(vec![choice(&["Round", "Square"], false, false)], true);
        let with = |decision, comment: &str| Response {
            decision,
            comment: comment.into(),
            ..Default::default()
        };
        assert!(made.problem(&with(None, "")).is_some());
        assert_eq!(
            made.problem(&with(Some(Decision::RequestChanges), " "))
                .unwrap(),
            "Say what to change."
        );
        assert_eq!(
            made.problem(&with(Some(Decision::RequestChanges), "Rounder")),
            None
        );
        assert_eq!(
            made.problem(&with(Some(Decision::Approve), "")).unwrap(),
            "Answer “Which button?” first."
        );
    }

    #[test]
    fn the_message_says_what_was_asked_and_answered() {
        let made = dialog(
            vec![
                choice(&["Round", "Square", "Flat"], true, false),
                input(true),
            ],
            false,
        );
        let several = Answer {
            text: "Oval".into(),
            ..picks("q1", &[0, 2])
        };
        assert_eq!(
            made.answer_message(&Response {
                answers: vec![several],
                ..Default::default()
            }),
            "My answers to “Checkout button”:\n\n**Which button?**\n- Round\n- Flat\n- Oval\n\n**Anything else?**\nNo answer"
        );
        let approve = dialog(vec![input(true)], true);
        assert_eq!(
            approve.answer_message(&Response {
                decision: Some(Decision::RequestChanges),
                comment: " Make it rounder ".into(),
                ..Default::default()
            }),
            "I’d like changes to “Checkout button”.\n\nMake it rounder"
        );
        assert_eq!(
            approve.answer_message(&Response {
                decision: Some(Decision::Approve),
                answers: vec![wrote("q1", "Ship it")],
                ..Default::default()
            }),
            "I approve “Checkout button”.\n\n**Anything else?**\nShip it"
        );
    }
}
