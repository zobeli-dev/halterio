//! The composer's side of the prompt library ([`crate::prompt_library`]):
//! opening the panel over this composer, putting a chosen prompt into the
//! draft at the caret, and noting a prompt sent by hand.
//!
//! A send is noted in two steps. `submit` notes the draft as typed when
//! the user sends it ([`Composer::note_typed_prompt`]); `send_routed_at`
//! records the note once it has minted the session, the message and its
//! uploads ([`record_typed_prompt`]). Text the composer sends for Halterio
//! (`/computer-use`, `/design-canvas` and the like turn a task into a longer
//! prompt of their own) goes through `send` without a note, so it stays out.
//!
//! Insert puts the prompt back the way it was sent: its chips (commands,
//! skills, files) as the composer's own tokens, and its uploads read back
//! as attachments under the chips that named them ([`read_back`], which
//! reads each file the way prompt recall does). One that can't be read any
//! more stays out, and its chip shows as a plain label.

use std::collections::HashMap;

use halterio_proto::attachment_mentions::{attachment_mention_indices, image_label};

use super::recall_attachments::{RecalledAttachment, read_back_one, renumber_past};
use crate::prompt_library::store::{Prompt, SavedFile};
use crate::prompt_library::{self, PromptLibraryEvent, PromptLibraryPanel, SentPrompt};

use super::*;

/// The draft as typed, waiting for the session it goes to.
#[derive(Debug, Clone)]
pub(super) struct TypedPrompt {
    /// As typed: paste and selection cards kept as cards.
    text: String,
    /// The cards' texts, by card id: the card store lasts one run.
    pastes: std::collections::BTreeMap<String, String>,
    attachments: u32,
}

impl ComposerInput {
    /// Put `text` in place of the selection (at the caret), as one undo step.
    fn insert_at_selection(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.read_only || self.marked_range.is_some() {
            return false;
        }
        let range = self.selected_range.clone();
        self.invalidate_mention_tooltip();
        self.last_edit = None;
        self.record_edit(&range, text);
        self.last_edit = None;
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.content = self.content[..range.start].to_owned() + text + &self.content[range.end..];
        let caret = range.start + text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_column = None;
        self.refresh_projection();
        self.follow_cursor = true;
        self.reset_blink();
        self.needs_measure = true;
        cx.emit(ComposerInputEvent::Edited);
        cx.notify();
        true
    }
}

impl Composer {
    /// `submit` is sending the draft the user typed: note it for the library.
    pub(super) fn note_typed_prompt(&mut self, text: &str, cx: &App) {
        self.typed_prompt = prompt_library::available(cx).then(|| TypedPrompt {
            text: text.to_owned(),
            pastes: paste_card::payloads(text),
            attachments: self.staged().len() as u32,
        });
    }
}

/// A library prompt as the conversation shows a sent message: each chip
/// (image, file, command, skill, and the paste and selection cards a sent
/// message no longer has) as its label, with its span. `None` when there is
/// no chip. [`sent_mention_display`] with cards.
pub(crate) fn library_chips(raw: &str) -> Option<(String, Vec<SentMentionSpan>)> {
    if !paste_card::has_cards(raw) {
        return sent_mention_display(raw);
    }
    let projection = TextProjection::new(raw);
    if projection.mentions.is_empty() {
        return None;
    }
    let spans = projection
        .mentions
        .iter()
        .map(|(link, display)| SentMentionSpan {
            range: display.clone(),
            path: SharedString::from(link.path.clone()),
            kind: link.kind,
            attachment: link.attachment,
            upload: None,
        })
        .collect();
    Some((projection.display, spans))
}

/// Where a send's uploads are: what [`record_typed_prompt`] keeps of them.
#[derive(Debug, Clone, Default)]
pub(super) struct SentUploads {
    pub files: Vec<SavedFile>,
    pub hosts: Vec<String>,
    pub message_id: Option<String>,
}

/// What `send_routed_at` knows of a send's uploads, as the library keeps it:
/// a `pending://` ref per upload (each one lands as `{id8}-{name}` in the
/// uploads folder of every device that holds it, whichever way it went) and
/// those devices. A queued-flow send keeps a copy here, so this device
/// comes first.
pub(super) fn sent_uploads(
    ordinary: &[StagedAttachment],
    upload_ids: &[String],
    queued_flow: bool,
    local_device: Option<&str>,
    host_device: Option<&str>,
    message_id: &str,
) -> SentUploads {
    if ordinary.is_empty() {
        return SentUploads::default();
    }
    let local = local_device.unwrap_or("local").to_owned();
    let host = host_device.map_or_else(|| local.clone(), str::to_owned);
    let mut hosts = Vec::new();
    if queued_flow {
        hosts.push(local.clone());
    }
    if !hosts.contains(&host) {
        hosts.push(host);
    }
    SentUploads {
        files: ordinary
            .iter()
            .zip(upload_ids)
            .map(|(att, id)| SavedFile {
                upload: format!("pending://{id}/{}", att.name),
                chip: att.mention,
            })
            .collect(),
        hosts,
        message_id: Some(message_id.to_owned()),
    }
}

/// `send_routed_at` knows the session and the uploads now: record the draft
/// `submit` noted, if any.
pub(super) fn record_typed_prompt(
    typed: Option<TypedPrompt>,
    state: &Entity<AppState>,
    chat_id: &str,
    is_new: bool,
    uploads: SentUploads,
    cx: &mut App,
) {
    let Some(typed) = typed else {
        return;
    };
    let sent = {
        let state = state.read(cx);
        let chat = (!is_new)
            .then(|| state.chats.iter().find(|chat| chat.id == chat_id))
            .flatten();
        let space = match chat {
            Some(chat) => state.space_for_chat(chat),
            None => state.selected_space_row(),
        };
        SentPrompt {
            expanded: paste_card::expand(&typed.text).into_owned(),
            text: typed.text,
            pastes: typed.pastes,
            attachments: typed.attachments,
            chat_id: Some(chat_id.to_owned()),
            session_title: chat.and_then(|chat| chat.title.clone()),
            project_id: space.map(|space| space.id.clone()),
            project_name: space.map(|space| space.display_name().to_owned()),
            files: uploads.files,
            hosts: uploads.hosts,
            message_id: uploads.message_id,
        }
    };
    prompt_library::record_sent(sent, cx);
}

/// A library prompt's uploads, read back: each with the chip that named it
/// in the prompt's text, and `None` for one that couldn't be read.
#[derive(Clone, Default)]
pub struct ReadBack {
    pub items: Vec<(Option<u32>, Option<StagedAttachment>)>,
    /// Attachments the prompt had that there was no way to look for (a
    /// prompt saved before uploads were kept, whose session is gone).
    pub unknown: usize,
}

impl ReadBack {
    pub fn read(&self) -> usize {
        self.items.iter().filter(|(_, att)| att.is_some()).count()
    }

    pub fn missing(&self) -> usize {
        self.unknown + self.items.len() - self.read()
    }
}

/// Where a library prompt's uploads can be read, without reading them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    files: Vec<RecalledAttachment>,
    hosts: Vec<Option<String>>,
}

/// The device ids a read targets: this device as `None`.
fn targets(hosts: &[String], local: Option<&str>) -> Vec<Option<String>> {
    hosts
        .iter()
        .map(|host| (host != "local" && Some(host.as_str()) != local).then(|| host.clone()))
        .collect()
}

/// Read a library prompt's uploads back.
///
/// - A prompt recorded with its uploads ([`Prompt::files`]) reads each from
///   the devices that held it, this one first. Deleting the session doesn't
///   remove its uploads, so this works for a starred prompt whose session
///   is gone, while the uploads are still on those devices.
/// - An older prompt finds its message in the session's transcript, as
///   prompt recall does, while the session is there (`session_host`).
pub async fn read_back(
    engine: crate::state::EngineHandle,
    executor: gpui::BackgroundExecutor,
    prompt: Prompt,
    local: Option<String>,
    session_host: Option<String>,
) -> ReadBack {
    if prompt.attachments == 0 {
        return ReadBack::default();
    }
    let plan = if !prompt.files.is_empty() {
        Some(Plan {
            files: prompt
                .files
                .iter()
                .map(|file| RecalledAttachment {
                    path: file.upload.clone(),
                    chip: file.chip,
                })
                .collect(),
            hosts: targets(&prompt.hosts, local.as_deref()),
        })
    } else {
        match (&prompt.chat_id, session_host) {
            (Some(chat), Some(host)) => {
                transcript_plan(&engine, &executor, &prompt, chat, &host, local.as_deref()).await
            }
            _ => None,
        }
    };
    let Some(plan) = plan else {
        return ReadBack {
            items: Vec::new(),
            unknown: prompt.attachments as usize,
        };
    };
    let mut items = Vec::with_capacity(plan.files.len());
    for file in plan.files {
        let mut staged = None;
        for host in &plan.hosts {
            staged = read_back_one(&engine, &executor, host.as_deref(), &file.path).await;
            if staged.is_some() {
                break;
            }
        }
        if staged.is_none() {
            tracing::info!(path = %file.path, "a library prompt's upload is no longer readable");
        }
        items.push((file.chip, staged));
    }
    ReadBack { items, unknown: 0 }
}

/// An older prompt's uploads, from its message in the session's transcript:
/// by the message's id, else the newest message from the user with the
/// same text.
async fn transcript_plan(
    engine: &crate::state::EngineHandle,
    executor: &gpui::BackgroundExecutor,
    prompt: &Prompt,
    chat_id: &str,
    host: &str,
    local: Option<&str>,
) -> Option<Plan> {
    let target = targets(&[host.to_owned()], local).pop().flatten();
    let entries = crate::shell::read_transcript(engine, executor, chat_id, target.as_deref())
        .await
        .ok()?;
    let sent = |entry: &halterio_doc::SessionMessageEntry| {
        let raw = entry
            .parts
            .iter()
            .filter_map(|part| match part {
                halterio_doc::MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        crate::attachments::parse_user_message_images(&raw)
    };
    let users = entries
        .iter()
        .rev()
        .filter(|entry| entry.role == halterio_doc::MessageRole::User);
    let parsed = match &prompt.message_id {
        Some(id) => users.clone().find(|entry| &entry.id == id).map(sent),
        None => None,
    }
    .or_else(|| {
        users
            .map(sent)
            .find(|parsed| parsed.text.trim() == prompt.text.trim())
    })?;
    let paths: Vec<String> = parsed
        .attachments
        .into_iter()
        .map(|att| att.path)
        .collect();
    Some(Plan {
        files: super::recall_attachments::pair_with_chips(&prompt.text, &paths),
        hosts: vec![target],
    })
}

/// How the chips of a prompt being inserted move: past the ones the draft
/// already holds, as prompt recall moves them.
fn chip_numbers(text: &str, taken: u32) -> (String, HashMap<u32, u32>) {
    let chips: Vec<RecalledAttachment> = attachment_mention_indices(text)
        .into_iter()
        .map(|chip| RecalledAttachment {
            path: String::new(),
            chip: Some(chip),
        })
        .collect();
    let old: Vec<u32> = chips.iter().filter_map(|att| att.chip).collect();
    let (text, moved) = renumber_past(text, chips, taken);
    let numbers = old
        .into_iter()
        .zip(moved.iter().filter_map(|att| att.chip))
        .collect();
    (text, numbers)
}

impl Composer {
    /// The project the composer works in, for the panel's switch.
    fn library_project(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        match state.selected_chat_row() {
            Some(chat) => state.space_for_chat(chat).map(|space| space.id.clone()),
            None => state.selected_space_row().map(|space| space.id.clone()),
        }
    }

    pub fn prompt_library_open(&self) -> bool {
        self.prompt_library.is_some()
    }

    /// Open the library over this composer, or close it when it's open.
    pub fn toggle_prompt_library(&mut self, cx: &mut Context<Self>) {
        if self.prompt_library.take().is_some() {
            self.focus_pending = true;
            cx.notify();
            return;
        }
        if !prompt_library::available(cx) {
            return;
        }
        let Some(store) = prompt_library::library(cx) else {
            return;
        };
        self.drafts_open = false;
        let project = self.library_project(cx);
        let state = self.state.clone();
        let panel = cx.new(|cx| PromptLibraryPanel::new(state, store, project, cx));
        self.prompt_library_events = Some(cx.subscribe(&panel, |this, _, event, cx| match event {
            PromptLibraryEvent::Insert { prompt, read } => {
                this.insert_library_prompt(prompt.clone(), read.clone(), cx);
            }
            PromptLibraryEvent::Dismiss => {
                this.prompt_library = None;
                this.focus_pending = true;
                cx.notify();
            }
        }));
        self.prompt_library = Some(panel);
        cx.notify();
    }

    /// Put `prompt` into the draft at the caret: its text with its chips
    /// moved past the draft's own, and its uploads as attachments under
    /// them. `read` is what the panel already read back; without it, the
    /// uploads are read now and land when they arrive.
    pub(crate) fn insert_library_prompt(
        &mut self,
        prompt: Prompt,
        read: Option<ReadBack>,
        cx: &mut Context<Self>,
    ) {
        self.prompt_library = None;
        self.focus_pending = true;
        // Its paste and selection cards come back as cards.
        paste_card::restore_payloads(&prompt.pastes);
        let taken = self
            .staged()
            .iter()
            .filter_map(|att| att.mention)
            .max()
            .unwrap_or(0);
        let (text, numbers) = chip_numbers(&prompt.text, taken);
        let inserted = self
            .input
            .update(cx, |input, cx| input.insert_at_selection(&text, cx));
        if !inserted {
            self.show_error("Finish typing first, then insert the prompt.", cx);
            cx.notify();
            return;
        }
        let key = self.current_key.clone();
        match read {
            Some(read) => self.adopt_library_attachments(&key, &numbers, read, false, cx),
            None if prompt.attachments > 0 => {
                let state = self.state.read(cx);
                let Some(engine) = state.engine().cloned() else {
                    self.show_error(
                        "The prompt’s attachments couldn’t be read, so only its text came back.",
                        cx,
                    );
                    return;
                };
                let local = state.local_device_id.clone();
                let host = prompt.chat_id.as_ref().and_then(|id| {
                    state
                        .chats
                        .iter()
                        .find(|chat| &chat.id == id)
                        .map(|chat| chat.device_id.clone())
                });
                cx.spawn(async move |this, cx| {
                    let executor = cx.background_executor().clone();
                    let read = read_back(engine, executor, prompt, local, host).await;
                    this.update(cx, |composer, cx| {
                        composer.adopt_library_attachments(&key, &numbers, read, true, cx)
                    })
                    .ok();
                })
                .detach();
            }
            None => {}
        }
        cx.notify();
    }

    /// Stage what was read back under the chips the inserted text still
    /// has. `say_missing`: tell the user about uploads that stayed out (the
    /// panel's preview didn't get to).
    fn adopt_library_attachments(
        &mut self,
        key: &str,
        numbers: &HashMap<u32, u32>,
        read: ReadBack,
        say_missing: bool,
        cx: &mut Context<Self>,
    ) {
        if key != self.current_key {
            return;
        }
        let missing = read.missing();
        let mentioned = attachment_mention_indices(self.input.read(cx).text());
        let mut adopted = Vec::new();
        for (chip, att) in read.items {
            let Some(mut att) = att else {
                continue;
            };
            match chip.map(|chip| numbers.get(&chip).copied().unwrap_or(chip)) {
                Some(index) if mentioned.contains(&index) => {
                    att.mention = Some(index);
                    if let Some(format) = att.image().map(|image| image.format) {
                        att.name = attachments::ensure_extension(&image_label(index), format);
                    }
                }
                // Its chip was edited away while it was read.
                Some(_) => continue,
                None => att.mention = None,
            }
            adopted.push(att);
        }
        if say_missing && missing > 0 {
            self.show_error(
                if missing == 1 {
                    "1 attachment couldn’t be read any more, so it stayed out.".to_owned()
                } else {
                    format!("{missing} attachments couldn’t be read any more, so they stayed out.")
                },
                cx,
            );
        }
        if adopted.is_empty() {
            return;
        }
        self.attachments
            .entry(key.to_string())
            .or_default()
            .extend(adopted);
        self.sync_attachment_chips(cx);
        cx.notify();
    }

    pub(super) fn on_open_prompt_library(
        &mut self,
        _: &prompt_library::OpenPromptLibrary,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !prompt_library::available(cx) {
            cx.propagate();
            return;
        }
        self.toggle_prompt_library(cx);
    }

    /// The open library: it draws itself over the whole window, centered
    /// like the command palette, so here it takes no room.
    pub(super) fn render_prompt_library(&self, _: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let panel = self.prompt_library.clone()?;
        Some(div().absolute().size_0().child(panel).into_any_element())
    }

    /// Fixture hook (`prompt-library-fixture`): Insert `prompt` as if its
    /// first upload read back as the PNG `png`.
    #[cfg(feature = "prompt-library-fixture")]
    pub fn fixture_insert_library_prompt(
        &mut self,
        prompt: Prompt,
        png: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        let chip = prompt.files.first().and_then(|file| file.chip);
        let read = ReadBack {
            items: vec![(
                chip,
                Some(attachments::stage_png_bytes("Image 1.png".into(), png)),
            )],
            unknown: 0,
        };
        self.insert_library_prompt(prompt, Some(read), cx);
    }

    /// Fixture hook (`prompt-library-fixture`): open the library.
    #[cfg(feature = "prompt-library-fixture")]
    pub fn fixture_prompt_library(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PromptLibraryPanel>> {
        if self.prompt_library.is_none() {
            self.toggle_prompt_library(cx);
        }
        self.prompt_library.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Composer>) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::settings::init(
                crate::settings::UiSettings::default(),
                dir.path().to_path_buf(),
                cx,
            );
            crate::prompt_library::init(dir.path(), cx);
        });
        let composer = cx.update(|cx| {
            let state = cx.new(|_| AppState::new());
            cx.new(|cx| Composer::new(state, cx))
        });
        (dir, composer)
    }

    #[gpui::test]
    fn a_chosen_prompt_goes_in_at_the_caret_and_nothing_is_sent(cx: &mut TestAppContext) {
        let (_dir, composer) = setup(cx);
        composer.update(cx, |composer, cx| {
            composer.input.update(cx, |input, cx| {
                input.set_text("Please  now.", cx);
                input.selected_range = 7..7;
            });
            composer.toggle_prompt_library(cx);
            assert!(composer.prompt_library_open());
            let panel = composer.prompt_library.clone().unwrap();
            panel.update(cx, |_, cx| {
                cx.emit(PromptLibraryEvent::Insert {
                    prompt: Prompt::sent("review the diff", 0),
                    read: None,
                })
            });
        });
        cx.run_until_parked();
        composer.read_with(cx, |composer, cx| {
            assert!(!composer.prompt_library_open(), "closes after inserting");
            assert_eq!(
                composer.input.read(cx).text(),
                "Please review the diff now."
            );
            assert!(composer.state.read(cx).queue.is_empty());
        });
    }

    #[gpui::test]
    fn a_noted_draft_is_recorded_with_its_session_and_a_bare_send_is_not(cx: &mut TestAppContext) {
        let (dir, composer) = setup(cx);
        composer.update(cx, |composer, cx| {
            // `/computer-use`'s own prompt goes out without a note.
            let state = composer.state.clone();
            let none = SentUploads::default;
            record_typed_prompt(composer.typed_prompt.take(), &state, "s0", true, none(), cx);
            composer.note_typed_prompt("fix the login test", cx);
            record_typed_prompt(composer.typed_prompt.take(), &state, "s1", true, none(), cx);
            // Taken once.
            record_typed_prompt(composer.typed_prompt.take(), &state, "s2", true, none(), cx);
        });
        cx.run_until_parked();
        let library = crate::prompt_library::store::load(
            &crate::prompt_library::store::path(dir.path()),
            crate::prompt_library::store::CAP,
        )
        .unwrap();
        assert_eq!(library.len(), 1);
        let prompt = &library.prompts()[0];
        assert_eq!(prompt.text, "fix the login test");
        assert_eq!(prompt.chat_id.as_deref(), Some("s1"));
    }

    fn png(name: &str, mention: Option<u32>) -> StagedAttachment {
        let mut att = attachments::stage_png_bytes(name.to_string(), vec![1, 2, 3]);
        att.mention = mention;
        att
    }

    #[test]
    fn a_send_keeps_where_its_uploads_land() {
        let staged = [png("Image 1.png", Some(1)), png("notes.png", None)];
        let ids = ["a1b2c3d4-x".to_string(), "e5f6a7b8-y".to_string()];
        // Queued: this device kept a copy, so it comes first.
        let queued = sent_uploads(&staged, &ids, true, Some("me"), Some("box"), "m1");
        assert_eq!(queued.hosts, ["me", "box"]);
        assert_eq!(
            queued.files,
            [
                SavedFile {
                    upload: "pending://a1b2c3d4-x/Image 1.png".into(),
                    chip: Some(1)
                },
                SavedFile {
                    upload: "pending://e5f6a7b8-y/notes.png".into(),
                    chip: None
                },
            ]
        );
        assert_eq!(queued.message_id.as_deref(), Some("m1"));
        // Uploaded straight to the session's computer: only it has them.
        let direct = sent_uploads(&staged, &ids, false, Some("me"), Some("box"), "m1");
        assert_eq!(direct.hosts, ["box"]);
        // A session on this device.
        let here = sent_uploads(&staged, &ids, true, Some("me"), None, "m1");
        assert_eq!(here.hosts, ["me"]);
        // No uploads, nothing kept.
        let none = sent_uploads(&[], &[], true, Some("me"), None, "m1");
        assert!(none.files.is_empty() && none.hosts.is_empty() && none.message_id.is_none());
        // This device is read as itself.
        assert_eq!(
            targets(&["me".into(), "box".into(), "local".into()], Some("me")),
            [None, Some("box".to_string()), None]
        );
    }

    #[gpui::test]
    fn insert_brings_attachments_back_under_renumbered_chips(cx: &mut TestAppContext) {
        use halterio_proto::attachment_mentions::attachment_mention_link;
        let (_dir, composer) = setup(cx);
        composer.update(cx, |composer, cx| {
            // The draft already holds an Image 1.
            let own = png("Image 1.png", Some(1));
            composer
                .attachments
                .insert(composer.current_key.clone(), vec![own]);
            let draft = format!("{} and ", attachment_mention_link(1, None));
            composer.input.update(cx, |input, cx| {
                input.set_text(draft.clone(), cx);
                input.selected_range = draft.len()..draft.len();
            });
            let mut prompt = Prompt::sent(
                &format!("{} What is this?", attachment_mention_link(1, None)),
                0,
            );
            prompt.attachments = 2;
            let read = ReadBack {
                items: vec![
                    (Some(1), Some(png("ab12cd34-Image_1.png", None))),
                    // Gone: stays out.
                    (None, None),
                ],
                unknown: 0,
            };
            composer.insert_library_prompt(prompt, Some(read), cx);
            assert_eq!(
                composer.input.read(cx).text(),
                format!(
                    "{} and {} What is this?",
                    attachment_mention_link(1, None),
                    attachment_mention_link(2, None)
                ),
                "the prompt's chip moved past the draft's own"
            );
            let staged: Vec<_> = composer
                .staged()
                .iter()
                .map(|att| (att.mention, att.name.clone()))
                .collect();
            assert_eq!(
                staged,
                [
                    (Some(1), "Image 1.png".to_string()),
                    (Some(2), "Image 2.png".to_string())
                ]
            );
            let input = composer.input.read(cx);
            let live = input.attachment_chips.as_ref().unwrap();
            assert!(live.contains_key(&1) && live.contains_key(&2));
            assert!(composer.failure.is_none(), "the panel already said");
        });
    }

    #[gpui::test]
    fn an_unreadable_attachment_leaves_the_text_and_says_so(cx: &mut TestAppContext) {
        use halterio_proto::attachment_mentions::attachment_mention_link;
        let (_dir, composer) = setup(cx);
        composer.update(cx, |composer, cx| {
            let text = format!("{} What is this?", attachment_mention_link(1, None));
            let (_, numbers) = chip_numbers(&text, 0);
            composer
                .input
                .update(cx, |input, cx| input.set_text(text.clone(), cx));
            let key = composer.current_key.clone();
            composer.adopt_library_attachments(
                &key,
                &numbers,
                ReadBack {
                    items: vec![(Some(1), None)],
                    unknown: 0,
                },
                true,
                cx,
            );
            assert!(composer.staged().is_empty());
            assert_eq!(composer.input.read(cx).text(), text);
            assert_eq!(
                composer.failure.as_deref(),
                Some("1 attachment couldn’t be read any more, so it stayed out.")
            );
        });
    }

    #[gpui::test]
    fn a_command_comes_back_as_the_composer_s_own_token(cx: &mut TestAppContext) {
        let (_dir, composer) = setup(cx);
        let command = halterio_proto::invocation::Invocation::Command {
            name: "goal".into(),
        }
        .link();
        composer.update(cx, |composer, cx| {
            composer.insert_library_prompt(
                Prompt::sent(&format!("{command} ship the release"), 0),
                None,
                cx,
            );
            let input = composer.input.read(cx);
            assert_eq!(input.text(), format!("{command} ship the release"));
            let kinds: Vec<ChipKind> = input
                .projection
                .mentions
                .iter()
                .map(|(link, _)| link.kind)
                .collect();
            assert_eq!(kinds, [ChipKind::Command], "a chip, not the link's text");
            assert!(!input.projection.display.contains("halterio-invoke"));
        });
    }

    #[gpui::test]
    fn paste_and_selection_cards_are_kept_as_cards(cx: &mut TestAppContext) {
        let (dir, composer) = setup(cx);
        let pasted = "log line\n".repeat(60);
        let quoted = "> the retry loop never resets its backoff\n\n";
        let raw = format!(
            "{} and {} why?",
            paste_card::card_link(&pasted),
            paste_card::selection_card_link("the retry loop never resets its backoff", quoted)
        );
        let too_big =
            paste_card::card_link(&"x".repeat(crate::prompt_library::store::MAX_CHARS + 1));
        composer.update(cx, |composer, cx| {
            let state = composer.state.clone();
            composer.note_typed_prompt(&raw, cx);
            record_typed_prompt(
                composer.typed_prompt.take(),
                &state,
                "s1",
                true,
                SentUploads::default(),
                cx,
            );
            // A card counts as its text for the size limit.
            composer.note_typed_prompt(&too_big, cx);
            record_typed_prompt(
                composer.typed_prompt.take(),
                &state,
                "s1",
                true,
                SentUploads::default(),
                cx,
            );
        });
        cx.run_until_parked();
        let library = crate::prompt_library::store::load(
            &crate::prompt_library::store::path(dir.path()),
            crate::prompt_library::store::CAP,
        )
        .unwrap();
        assert_eq!(library.len(), 1, "the oversized card stayed out");
        let prompt = library.prompts()[0].clone();
        assert_eq!(prompt.text, raw.trim());
        assert_eq!(prompt.pastes.len(), 2);
        assert_eq!(
            prompt.id,
            crate::prompt_library::store::prompt_id(paste_card::expand(raw.trim()).trim())
        );
        // The list shows the cards as chips, not their links.
        let (display, spans) = library_chips(&prompt.text).unwrap();
        assert!(!display.contains("halterio-paste"), "{display}");
        assert_eq!(
            spans.iter().map(|span| span.kind).collect::<Vec<_>>(),
            [ChipKind::Paste, ChipKind::Paste]
        );
    }

    #[gpui::test]
    fn insert_brings_a_card_back_from_an_earlier_run(cx: &mut TestAppContext) {
        let (_dir, composer) = setup(cx);
        let id = "fedcba9876543210";
        let pasted = "row\n".repeat(50);
        let raw = format!(
            "[Pasted text · 50 lines]({}{id}) summarize",
            paste_card::PASTE_SCHEME
        );
        let mut prompt = Prompt::sent(&raw, 0);
        prompt.pastes.insert(id.to_string(), pasted.clone());
        assert!(
            !paste_card::cards_resolve(&raw),
            "not in this run's store yet"
        );
        composer.update(cx, |composer, cx| {
            composer.insert_library_prompt(prompt, None, cx);
            let input = composer.input.read(cx);
            assert_eq!(input.text(), raw);
            assert!(paste_card::cards_resolve(input.text()));
            assert_eq!(
                paste_card::expand(input.text()),
                format!("{pasted} summarize")
            );
            assert_eq!(
                input
                    .projection
                    .mentions
                    .iter()
                    .map(|(link, _)| link.kind)
                    .collect::<Vec<_>>(),
                [ChipKind::Paste]
            );
        });
    }

    #[gpui::test]
    fn the_library_is_drawn_centered_over_the_window(cx: &mut TestAppContext) {
        let (dir, handle) = super::super::tests::composer_focus_window(cx);
        cx.update(|cx| crate::prompt_library::init(dir.path(), cx));
        handle
            .update(cx, |composer, _, cx| composer.toggle_prompt_library(cx))
            .unwrap();
        let cx = &mut gpui::VisualTestContext::from_window(handle.into(), cx);
        cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear());
        }
        let card = cx
            .debug_bounds("prompt-library")
            .expect("the library's card is drawn");
        assert!(
            (f32::from(card.center().x) - 600.0).abs() < 1.0,
            "centered: {card:?}"
        );
        assert!(
            card.size.width > px(700.0),
            "wide enough for the preview: {card:?}"
        );
    }
}
