//! Prompt recall brings back a sent message's attachments with its text
//! ([`super::prompt_history`]). The uploads are read back from the session's
//! computer (`ReadAttachmentChunk`, as editing a queued message does) and
//! staged again under the chips the text names. One that can't be read stays
//! out: its chip shows as a plain label and goes out as text, and the rest
//! come back.

use halterio_proto::attachment_mentions::{
    attachment_mention_indices, attachment_mentions, image_label, renumber_mentions,
};

use super::*;

/// One upload of a sent prompt, and the chip that named it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecalledAttachment {
    pub path: String,
    pub chip: Option<u32>,
}

/// Pair a sent prompt's uploads (in the order they went out) with the chips
/// in its `text`. A chip names one upload at most.
pub(super) fn pair_with_chips(text: &str, paths: &[String]) -> Vec<RecalledAttachment> {
    let mentions = attachment_mentions(text);
    let mut used = HashSet::new();
    paths
        .iter()
        .map(|path| {
            let chip = mentions
                .iter()
                .find(|mention| !used.contains(&mention.index) && mention.names_attachment(path))
                .map(|mention| mention.index);
            if let Some(chip) = chip {
                used.insert(chip);
            }
            RecalledAttachment {
                path: path.clone(),
                chip,
            }
        })
        .collect()
}

/// Chip numbers belong to one draft: when this one already holds attachments
/// numbered up to `taken`, the recalled chips move past it, in order.
pub(super) fn renumber_past(
    text: &str,
    attachments: Vec<RecalledAttachment>,
    taken: u32,
) -> (String, Vec<RecalledAttachment>) {
    if taken == 0 {
        return (text.to_string(), attachments);
    }
    let mut numbers: HashMap<u32, u32> = HashMap::new();
    for old in attachment_mention_indices(text) {
        let next = taken + numbers.len() as u32 + 1;
        numbers.entry(old).or_insert(next);
    }
    let text = renumber_mentions(text, |old| numbers.get(&old).copied());
    let attachments = attachments
        .into_iter()
        .map(|att| RecalledAttachment {
            chip: att.chip.and_then(|old| numbers.get(&old).copied()),
            ..att
        })
        .collect();
    (text, attachments)
}

/// Read one sent upload back from `host` (`None`: this device) and stage
/// it: as an image when it is one, else as a file. Shared by prompt recall
/// and the prompt library ([`super::prompt_library`]).
pub(crate) async fn read_back_one(
    engine: &crate::state::EngineHandle,
    executor: &gpui::BackgroundExecutor,
    host: Option<&str>,
    path: &str,
) -> Option<StagedAttachment> {
    if crate::attachments::is_image_path(path) {
        crate::attachments::read_attachment_image(engine, executor, host, path, None)
            .await
            .map(|image| StagedAttachment {
                id: uuid::Uuid::new_v4().to_string(),
                mention: None,
                name: image.name,
                content: attachments::AttachmentContent::Image(image.image),
            })
    } else {
        crate::attachments::read_attachment_file(engine, executor, host, path).await
    }
}

impl Composer {
    /// Take back the attachments the last recall staged, before the next one.
    pub(super) fn forget_recalled_attachments(&mut self, cx: &mut Context<Self>) {
        self.prompt_recall.generation = self.prompt_recall.generation.wrapping_add(1);
        let ids = std::mem::take(&mut self.prompt_recall.attachment_ids);
        if ids.is_empty() {
            return;
        }
        let key = self.current_key.clone();
        if let Some(staged) = self.attachments.get_mut(&key) {
            staged.retain(|att| !ids.contains(&att.id));
        }
        if let Some(draft) = self.attachment_drafts.get_mut(&key) {
            draft.unstaged.retain(|att| !ids.contains(&att.id));
        }
        self.sync_attachment_chips(cx);
    }

    /// The recalled text, renumbered past this draft's own attachments, and
    /// what to read back for it.
    pub(super) fn plan_recalled_attachments(
        &self,
        text: &str,
        paths: &[String],
    ) -> (String, Vec<RecalledAttachment>) {
        let taken = self
            .staged()
            .iter()
            .filter_map(|att| att.mention)
            .max()
            .unwrap_or(0);
        renumber_past(text, pair_with_chips(text, paths), taken)
    }

    /// Read `plan` back from the session's computer and stage what arrives.
    pub(super) fn load_recalled_attachments(
        &mut self,
        plan: Vec<RecalledAttachment>,
        cx: &mut Context<Self>,
    ) {
        if plan.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let host = state.selected_chat_row().map(|chat| chat.device_id.clone());
        let generation = self.prompt_recall.generation;
        let key = self.current_key.clone();
        cx.spawn(async move |this, cx| {
            let mut loaded = Vec::with_capacity(plan.len());
            for att in plan {
                let executor = cx.background_executor().clone();
                let staged =
                    read_back_one(&engine, &executor, host.as_deref(), &att.path).await;
                if staged.is_none() {
                    tracing::info!(path = %att.path, "recalled attachment is no longer readable");
                }
                loaded.push((att.chip, staged));
            }
            this.update(cx, |composer, cx| {
                composer.adopt_recalled_attachments(generation, &key, loaded, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Stage what was read back, if the composer still shows that recall.
    /// An attachment whose chip has been edited away stays out; one the
    /// prompt never named comes back only while the text is untouched.
    pub(super) fn adopt_recalled_attachments(
        &mut self,
        generation: u64,
        key: &str,
        loaded: Vec<(Option<u32>, Option<StagedAttachment>)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.prompt_recall.generation || key != self.current_key {
            return;
        }
        let (mentioned, unedited) = {
            let input = self.input.read(cx);
            (
                attachment_mention_indices(input.text()),
                input.recall_revision == Some(input.edit_revision),
            )
        };
        let mut adopted = Vec::new();
        for (chip, att) in loaded {
            let Some(mut att) = att else {
                continue;
            };
            match chip {
                Some(index) if mentioned.contains(&index) => {
                    att.mention = Some(index);
                    if let Some(format) = att.image().map(|image| image.format) {
                        att.name = attachments::ensure_extension(&image_label(index), format);
                    }
                }
                None if unedited => att.mention = None,
                _ => continue,
            }
            adopted.push(att);
        }
        if adopted.is_empty() {
            return;
        }
        self.prompt_recall
            .attachment_ids
            .extend(adopted.iter().map(|att| att.id.clone()));
        self.attachments
            .entry(key.to_string())
            .or_default()
            .extend(adopted);
        self.sync_attachment_chips(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::attachment_mentions::attachment_mention_link;

    fn image(index: u32) -> String {
        attachment_mention_link(index, None)
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| path.to_string()).collect()
    }

    #[test]
    fn uploads_pair_with_their_chips() {
        let text = format!(
            "{} beside {} and {}",
            image(1),
            image(2),
            attachment_mention_link(3, Some("notes.md"))
        );
        let plan = pair_with_chips(
            &text,
            &paths(&[
                "/u/ab12cd34-Image_2.png",
                "/u/ffffffff-notes.md",
                "/u/0123abcd-Image_1.jpg",
                "/u/99999999-extra.txt",
            ]),
        );
        let chips: Vec<_> = plan.iter().map(|att| att.chip).collect();
        assert_eq!(chips, [Some(2), Some(3), Some(1), None]);
    }

    #[test]
    fn chips_move_past_the_draft_s_own() {
        let text = format!("{} and {}", image(1), image(2));
        let plan = pair_with_chips(
            &text,
            &paths(&["/u/ab12cd34-Image_1.png", "/u/ab12cd35-Image_2.png"]),
        );
        let (same, unchanged) = renumber_past(&text, plan.clone(), 0);
        assert_eq!((same.as_str(), &unchanged), (text.as_str(), &plan));

        let (text, plan) = renumber_past(&text, plan, 3);
        assert_eq!(text, format!("{} and {}", image(4), image(5)));
        assert_eq!(
            plan.iter().map(|att| att.chip).collect::<Vec<_>>(),
            [Some(4), Some(5)]
        );
    }

    fn png(name: &str) -> StagedAttachment {
        attachments::stage_png_bytes(name.to_string(), vec![1, 2, 3])
    }

    #[gpui::test]
    fn readable_attachments_come_back_and_unreadable_ones_stay_out(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        handle
            .update(cx, |composer, _, cx| {
                let text = format!("{} and {}", image(1), image(2));
                composer
                    .input
                    .update(cx, |input, cx| input.load_recalled(text, cx));
                let generation = composer.prompt_recall.generation;
                composer.adopt_recalled_attachments(
                    generation,
                    "",
                    vec![
                        (Some(1), Some(png("ab12cd34-Image_1.png"))),
                        // Gone from the computer: Image 2 stays a plain label.
                        (Some(2), None),
                        (None, Some(png("unnamed.png"))),
                    ],
                    cx,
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
                        (None, "unnamed.png".to_string())
                    ]
                );
                let input = composer.input.read(cx);
                let live = input.attachment_chips.as_ref().unwrap();
                assert!(live.contains_key(&1) && !live.contains_key(&2));

                // The next step takes them back.
                composer.forget_recalled_attachments(cx);
                assert!(composer.staged().is_empty());
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_late_read_lands_only_on_its_own_recall(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        handle
            .update(cx, |composer, _, cx| {
                let text = image(1);
                composer
                    .input
                    .update(cx, |input, cx| input.load_recalled(text, cx));
                let stale = composer.prompt_recall.generation;
                composer.forget_recalled_attachments(cx);
                composer.adopt_recalled_attachments(
                    stale,
                    "",
                    vec![(Some(1), Some(png("Image 1.png")))],
                    cx,
                );
                assert!(composer.staged().is_empty(), "stepped on: dropped");

                // Edited since: only attachments whose chip is still there.
                let current = composer.prompt_recall.generation;
                composer.input.update(cx, |input, cx| {
                    input.set_text(format!("{} edited", image(1)), cx)
                });
                composer.adopt_recalled_attachments(
                    current,
                    "",
                    vec![
                        (Some(1), Some(png("Image 1.png"))),
                        (None, Some(png("loose.png"))),
                    ],
                    cx,
                );
                let staged: Vec<_> = composer.staged().iter().map(|att| att.mention).collect();
                assert_eq!(staged, [Some(1)]);
            })
            .unwrap();
    }
}
