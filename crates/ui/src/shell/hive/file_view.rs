//! A bug's file opened in its Overview (docs/design/hive.md §6), drawn with
//! the transcript's Markdown renderer: lists, code, links and emphasis read
//! as they do in a session. Links route like the bug's own transcript's (a
//! session link opens that session, a web link the browser).

use super::*;
use crate::markdown::render::{self, RenderCache, RenderOptions};
use crate::markdown::{BlockTree, parse_full};
use std::cell::RefCell;
use std::rc::Rc;

/// The file on screen, parsed once per text, and the renderer's shaping
/// cache for it.
#[derive(Default)]
pub(super) struct FileMarkdown {
    parsed: Option<(String, Rc<BlockTree>)>,
    cache: Rc<RefCell<RenderCache>>,
}

impl FileMarkdown {
    /// The text last parsed: what the view shows.
    #[cfg(test)]
    pub(super) fn source(&self) -> Option<&str> {
        self.parsed.as_ref().map(|(source, _)| source.as_str())
    }

    /// `text` parsed, reusing the last parse while the text is the same.
    pub(super) fn tree(&mut self, text: &str) -> Rc<BlockTree> {
        if let Some((source, tree)) = &self.parsed
            && source == text
        {
            return tree.clone();
        }
        let tree = Rc::new(parse_full(text));
        self.parsed = Some((text.to_owned(), tree.clone()));
        tree
    }
}

/// What the view shows of `name`'s `text`: a playbook (H17) without its
/// front matter, which is for the skill readers; any other file whole.
pub(super) fn shown_text(name: &str, text: String) -> String {
    match overview::file_label(name).1 {
        overview::HomeFileKind::Playbook => halterio_proto::hive::playbook_parts(&text).body,
        _ => text,
    }
}

impl Shell {
    /// One file, whole, with the way back to the Overview.
    pub(super) fn render_hive_file(
        &mut self,
        chat_id: String,
        file: String,
        text: Option<String>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, _) = overview::file_label(&file);
        // RULES.md and CREW.md can be edited here; the editor takes the
        // raw text, the view shows it as it reads.
        let edit_button =
            self.render_hive_file_edit_button(&chat_id, &file, text.as_deref(), theme, cx);
        let editor = self.render_hive_file_editor(&chat_id, &file, theme, cx);
        // H14: a tidied NOTES.md can show what the tidy-up changed instead.
        let (tidy_toggle, tidy_diff) =
            match self.render_hive_tidy_diff(&chat_id, &file, text.as_deref(), theme, cx) {
                Some((toggle, diff)) => (Some(toggle), diff),
                None => (None, None),
            };
        let text = text.map(|text| shown_text(&file, text));
        let back_chat = chat_id.clone();
        let hover = theme.glass_hover();
        let body: AnyElement = match (editor.or(tidy_diff), text) {
            (Some(editor), _) => editor,
            (None, None) => div()
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child("Reading…")
                .into_any_element(),
            (None, Some(text)) if text.trim().is_empty() => div()
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_faint)
                .child("Nothing in it yet")
                .into_any_element(),
            (None, Some(text)) => {
                let tree = self.hive.overview.markdown.tree(&text);
                let scope = format!("hive-file-{chat_id}|");
                let mut options = RenderOptions::settled(format!("{scope}{file}").into());
                options.cache = Some(self.hive.overview.markdown.cache.clone());
                options.link = Some(Self::session_links(Some(chat_id.clone()), cx));
                options.math = crate::settings::math_style(cx);
                div()
                    .debug_selector(|| "hive-overview-file-markdown".into())
                    .relative()
                    .child(render::selection_surface_reset(scope))
                    .child(render::render_tree(&tree, &options, theme, window, &|_| {
                        None
                    }))
                    .into_any_element()
            }
        };
        div()
            .id("hive-overview-file")
            .debug_selector(|| "hive-overview-file".into())
            .size_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(16.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("hive-overview-back")
                            .debug_selector(|| "hive-overview-back".into())
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |el| el.bg(hover))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child("‹ Overview")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_hive_file(back_chat.clone(), None, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .children(edit_button),
            )
            .children(tidy_toggle)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::Block;

    #[test]
    fn a_file_is_parsed_as_markdown_once_per_text() {
        let mut view = FileMarkdown::default();
        let notes = "# Notes\n\n- **Cart** totals: `server`\n- [Coupon](https://example.com)\n\n```rust\nfn main() {}\n```\n";
        let tree = view.tree(notes);
        let kinds: Vec<&str> = tree
            .blocks
            .iter()
            .map(|top| match &top.block {
                Block::Heading { .. } => "heading",
                Block::List { .. } => "list",
                Block::CodeBlock { .. } => "code",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["heading", "list", "code"]);
        assert!(
            Rc::ptr_eq(&tree, &view.tree(notes)),
            "the same text isn’t parsed again"
        );
        assert!(!Rc::ptr_eq(&tree, &view.tree("# Notes\n")));
    }

    #[test]
    fn a_playbook_is_shown_without_its_front_matter() {
        let file = "---\nname: release\ndescription: \"How we cut a release here\"\n---\n\n# Release\n- Tag from main.\n";
        let shown = shown_text("playbooks/release/SKILL.md", file.into());
        assert_eq!(shown, "# Release\n- Tag from main.\n");
        assert_eq!(shown_text("NOTES.md", file.into()), file, "only a playbook");
        let tree = FileMarkdown::default().tree(&shown);
        assert!(matches!(tree.blocks[0].block, Block::Heading { .. }));
    }
}
