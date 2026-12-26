//! Adding an Annotate recording to the draft (docs/design/annotate.md).
use super::*;

impl Composer {
    /// Appends the narration to the draft, then attaches the keyframes, whose
    /// chips follow it in order.
    pub(crate) fn add_annotation(
        &mut self,
        frames: Vec<PathBuf>,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        if self.input.read(cx).read_only {
            return;
        }
        self.input.update(cx, |input, cx| {
            let draft = input.text().trim_end().to_owned();
            let text = if draft.is_empty() {
                format!("{prompt}\n\n")
            } else {
                format!("{draft}\n\n{prompt}\n\n")
            };
            input.set_text(text, cx);
        });
        self.add_paths(frames, cx);
        self.focus_pending = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::composer_focus_window;
    use super::*;
    use halterio_proto::attachment_mentions::attachment_mention_indices;

    fn frame(dir: &std::path::Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        image::RgbImage::new(4, 3).save(&path).unwrap();
        path
    }

    #[gpui::test]
    fn an_annotation_adds_its_text_after_the_draft_then_its_keyframes(
        cx: &mut gpui::TestAppContext,
    ) {
        let (dir, handle) = composer_focus_window(cx);
        let frames = vec![
            frame(dir.path(), "frame-01.png"),
            frame(dir.path(), "frame-02.png"),
        ];
        handle
            .update(cx, |composer, _, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("Fix this:", cx));
                composer.add_annotation(frames, "[#1 · 0:00] Look here.".into(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let (text, staged) = handle
            .read_with(cx, |composer, cx| {
                (
                    composer.input.read(cx).text().to_string(),
                    composer
                        .staged()
                        .iter()
                        .map(|a| a.name.clone())
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap();
        assert!(
            text.starts_with("Fix this:\n\n[#1 · 0:00] Look here.\n\n"),
            "{text:?}"
        );
        assert_eq!(staged, ["Image 1.png", "Image 2.png"]);
        assert_eq!(attachment_mention_indices(&text), vec![1, 2]);
    }
}
