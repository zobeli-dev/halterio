//! An answer's Markdown as text worth hearing: prose, headings, list items
//! and inline code stay; code blocks, tables, images, raw HTML, bare link
//! addresses, footnotes and math are skipped. Each block ends as a sentence
//! so the voice pauses between them.

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

/// The spoken form of `markdown`, or an empty string when nothing in it is
/// worth reading.
pub fn spoken(markdown: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH;
    let mut out = String::new();
    // Depth inside something skipped whole (a code block, table, image, …).
    let mut skip = 0usize;
    // Open links, and whether each is a bare address (skipped).
    let mut links: Vec<bool> = Vec::new();
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::CodeBlock(_)
                | Tag::Table(_)
                | Tag::Image { .. }
                | Tag::HtmlBlock
                | Tag::FootnoteDefinition(_)
                | Tag::MetadataBlock(_) => skip += 1,
                // A bare address reads as noise; a named link reads its name.
                Tag::Link { link_type, .. } => {
                    let bare = matches!(link_type, LinkType::Autolink | LinkType::Email);
                    skip += usize::from(bare);
                    links.push(bare);
                }
                Tag::Item if skip == 0 => end_sentence(&mut out),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::CodeBlock
                | TagEnd::Table
                | TagEnd::Image
                | TagEnd::HtmlBlock
                | TagEnd::FootnoteDefinition
                | TagEnd::MetadataBlock(_) => skip = skip.saturating_sub(1),
                TagEnd::Link => {
                    if links.pop().unwrap_or(false) {
                        skip = skip.saturating_sub(1);
                    }
                }
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::BlockQuote(_)
                    if skip == 0 =>
                {
                    end_sentence(&mut out)
                }
                _ => {}
            },
            Event::Text(text) | Event::Code(text) if skip == 0 => push_words(&mut out, &text),
            Event::SoftBreak | Event::HardBreak if skip == 0 => push_words(&mut out, " "),
            _ => {}
        }
    }
    out.trim().to_owned()
}

fn push_words(out: &mut String, text: &str) {
    if text.trim().is_empty() {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        return;
    }
    // A skipped address leaves "or ." behind; keep the stop on the word.
    if text.starts_with(['.', ',', ';', ':', '!', '?']) && out.ends_with(' ') {
        out.pop();
    }
    out.push_str(&text.replace(['\n', '\t'], " "));
}

/// Closes the current block with a full stop unless it already ends in
/// punctuation, so blocks don't run together when spoken.
fn end_sentence(out: &mut String) {
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if out.is_empty() {
        return;
    }
    if !out.ends_with(['.', '!', '?', ':', ';', '…']) {
        out.push('.');
    }
    out.push(' ');
}

#[cfg(test)]
mod tests {
    use super::spoken;

    #[test]
    fn prose_and_headings_read_as_sentences() {
        assert_eq!(
            spoken("# Done\n\nI fixed the **parser** and *tests*\nboth pass."),
            "Done. I fixed the parser and tests both pass."
        );
    }

    #[test]
    fn code_blocks_tables_and_images_are_skipped() {
        let md = "Run this:\n\n```sh\ncargo test\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![chart](x.png)\n\nThat’s all.";
        assert_eq!(spoken(md), "Run this: That’s all.");
    }

    #[test]
    fn links_read_their_name_and_bare_addresses_are_skipped() {
        assert_eq!(
            spoken("See [the guide](https://example.com/guide) or <https://example.com>."),
            "See the guide or."
        );
    }

    #[test]
    fn list_items_and_inline_code_are_kept() {
        assert_eq!(
            spoken("Changes:\n\n- renamed `fetch_all`\n- added tests\n"),
            "Changes: renamed fetch_all. added tests."
        );
    }

    #[test]
    fn only_code_reads_as_nothing() {
        assert_eq!(spoken("```rust\nfn main() {}\n```"), "");
        assert_eq!(spoken("<div>raw</div>\n"), "");
    }
}
