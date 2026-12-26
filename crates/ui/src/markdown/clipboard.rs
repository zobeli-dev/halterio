//! What a transcript selection puts on the clipboard. The selection copies as
//! Markdown ([`super::selection::selected_text`]); from that Markdown this
//! module makes the other two forms:
//!
//! - Formatted ([`copy_formatted`], Copy and ⌘C): HTML with a plain-text
//!   twin, so a document or mail keeps the headings, lists and code while a
//!   terminal or plain field gets the words. macOS only for now; elsewhere
//!   GPUI's clipboard holds one string, and that is the plain text.
//! - Plain text ([`plain_text`], "Copy as plain text"): the words without
//!   Markdown marks, list items kept as `•` / `1.` lines, table cells split
//!   by tabs.
//!
//! "Copy as Markdown" copies the Markdown itself.

use gpui::{App, ClipboardItem};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
}

/// `markdown` as an HTML fragment.
pub(crate) fn html(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len() * 3 / 2);
    pulldown_cmark::html::push_html(&mut out, Parser::new_ext(markdown, options()));
    out
}

/// `markdown` without its marks, as it reads on screen.
pub(crate) fn plain_text(markdown: &str) -> String {
    // Each open list: the next number, or `None` for bullets.
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut out = String::with_capacity(markdown.len());
    let mut first_cell = true;
    let break_block = |out: &mut String| {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
        }
    };
    for event in Parser::new_ext(markdown, options()) {
        match event {
            Event::Text(text)
            | Event::Code(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => out.push_str(&text),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::TaskListMarker(done) => out.push_str(if done { "☑ " } else { "☐ " }),
            Event::Start(Tag::List(start)) => {
                if lists.is_empty() {
                    break_block(&mut out);
                } else if !out.ends_with('\n') {
                    out.push('\n');
                }
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    break_block(&mut out);
                }
            }
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                let depth = lists.len().saturating_sub(1);
                out.push_str(&"    ".repeat(depth));
                match lists.last_mut() {
                    Some(Some(number)) => {
                        out.push_str(&format!("{number}. "));
                        *number += 1;
                    }
                    _ => out.push_str("• "),
                }
            }
            Event::End(TagEnd::Item) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            // Inside a list a paragraph is one item's line, not a block.
            Event::End(TagEnd::Paragraph) if !lists.is_empty() => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::CodeBlock
                | TagEnd::BlockQuote(_)
                | TagEnd::Table
                | TagEnd::HtmlBlock,
            ) => break_block(&mut out),
            Event::Start(Tag::TableRow | Tag::TableHead) => first_cell = true,
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => out.push('\n'),
            Event::Start(Tag::TableCell) => {
                if !first_cell {
                    out.push('\t');
                }
                first_cell = false;
            }
            Event::Rule => break_block(&mut out),
            Event::Html(html) | Event::InlineHtml(html) => out.push_str(&html),
            _ => {}
        }
    }
    let trimmed = out.trim_end();
    trimmed.trim_start_matches('\n').to_string()
}

/// Put `markdown` on the clipboard as formatted text: HTML plus its plain
/// text, where the platform takes both; the plain text alone elsewhere.
pub(crate) fn copy_formatted(markdown: &str, cx: &mut App) {
    let plain = plain_text(markdown);
    // Tests keep to GPUI's own clipboard, never the person's pasteboard.
    #[cfg(all(target_os = "macos", not(test)))]
    if write_html_macos(&html(markdown), &plain) {
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(plain));
}

/// "Copy as plain text".
pub(crate) fn copy_plain(markdown: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(plain_text(markdown)));
}

/// "Copy as Markdown".
pub(crate) fn copy_markdown(markdown: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(markdown.to_string()));
}

/// The general pasteboard gets both flavors, so each app takes the richest
/// one it reads. The charset tag keeps non-ASCII text intact in apps that
/// read the HTML as Latin-1 otherwise.
#[cfg(all(target_os = "macos", not(test)))]
fn write_html_macos(html: &str, plain: &str) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let document = format!("<meta charset=\"utf-8\">{html}");
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: the type constants are AppKit's own statics.
    let (html_type, string_type) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    let wrote_html = pasteboard.setString_forType(&NSString::from_str(&document), html_type);
    let wrote_text = pasteboard.setString_forType(&NSString::from_str(plain), string_type);
    wrote_html && wrote_text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_drops_the_marks_and_keeps_the_shape() {
        assert_eq!(
            plain_text("**Already built,** only the `doc` row is [stale](https://x.y)."),
            "Already built, only the doc row is stale."
        );
        assert_eq!(
            plain_text("# Title\n\nFirst paragraph.\n\n- one\n- two\n  1. a\n  2. b\n\nAfter."),
            "Title\n\nFirst paragraph.\n\n• one\n• two\n    1. a\n    2. b\n\nAfter."
        );
        assert_eq!(
            plain_text("```rust\nfn x() {}\n```\n\n> quoted"),
            "fn x() {}\n\nquoted"
        );
        assert_eq!(plain_text("| a | b |\n|---|---|\n| 1 | 2 |"), "a\tb\n1\t2");
        assert_eq!(plain_text("- [x] done\n- [ ] open"), "• ☑ done\n• ☐ open");
        assert_eq!(plain_text("3. three\n4. four"), "3. three\n4. four");
    }

    #[test]
    fn plain_text_of_plain_text_is_itself() {
        assert_eq!(plain_text("just words"), "just words");
        assert_eq!(plain_text("line one\nline two"), "line one\nline two");
        assert_eq!(plain_text(""), "");
    }

    #[test]
    fn html_keeps_the_formatting() {
        let html = html("**bold** and `code`\n\n- item");
        assert!(html.contains("<strong>bold</strong>"), "{html}");
        assert!(html.contains("<code>code</code>"), "{html}");
        assert!(html.contains("<li>item</li>"), "{html}");
    }
}
