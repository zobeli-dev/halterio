//! GitHub's inline conventions in pull request text, applied to the parsed
//! tree before it renders (DAN-106):
//!
//! - `:shortcode:` emoji (`:white_check_mark:`) become the emoji GitHub shows.
//! - An image from another host that GitHub's rendering proxies loads from
//!   `camo.githubusercontent.com` instead, as on github.com: GitHub fetches
//!   it, so its host never learns who opened the pull request. Without a
//!   proxy address it still waits for a click.
//! - Small images that sit inside a table or a heading become a short link at
//!   text size: their alt text, else their title. That is every image in a
//!   heading or in a table that is not a screenshot gallery (see
//!   [`super::pull_request_media::render_description`]), and images from
//!   other hosts in a gallery's header. An image with neither is decorative
//!   (HTML's empty `alt`, like Snyk's severity badges beside "Critical"): it
//!   is left out when its cell or heading has text of its own, and shows
//!   [`NO_ALT_LABEL`] when it stands alone. A table keeps its grid instead of
//!   stretching each column around an image tile. The link opens the image
//!   (or the link around it) in the browser.
//!
//! Paragraphs keep their image tiles: a line break inside one reads as a
//! space, so a screenshot above its caption can't be told from a badge
//! inside a sentence.
use std::{collections::BTreeMap, sync::Arc};

use crate::markdown::{
    BlockTree,
    parser::{Block, InlineRun},
};

/// What an image with neither alt text nor a title shows when nothing else
/// in its cell or line says what it is.
pub(super) const NO_ALT_LABEL: &str = "🖼";

/// Expand shortcodes, load proxied images through GitHub (`proxies`: the
/// address written → GitHub's proxy address) and compact inline images
/// throughout `tree`.
pub(super) fn apply(tree: &mut BlockTree, proxies: &BTreeMap<String, String>) {
    for top in &mut tree.blocks {
        let top = Arc::make_mut(top);
        visit(&mut top.block, proxies);
    }
}

fn visit(block: &mut Block, proxies: &BTreeMap<String, String>) {
    proxy(block, proxies);
    match block {
        Block::Paragraph { runs } => expand_runs(runs),
        Block::Heading { runs, .. } => {
            expand_runs(runs);
            compact(runs, |_| true);
        }
        Block::BlockQuote { children } => {
            children.iter_mut().for_each(|child| visit(child, proxies))
        }
        Block::List { items, .. } => items
            .iter_mut()
            .flatten()
            .for_each(|child| visit(child, proxies)),
        Block::Table { header, rows, .. } => {
            let gallery = gallery_table(header, rows);
            for cell in header.iter_mut() {
                expand_runs(cell);
                compact(cell, |run| !gallery || !github_image(run));
                trim_cell(cell);
            }
            for cell in rows.iter_mut().flatten() {
                expand_runs(cell);
                if !gallery {
                    compact(cell, |_| true);
                }
                trim_cell(cell);
            }
        }
        Block::CodeBlock { .. } | Block::Math { .. } | Block::Rule => {}
    }
}

/// This block's own image runs (not nested blocks') load through GitHub's
/// proxy where it has an address for them.
fn proxy(block: &mut Block, proxies: &BTreeMap<String, String>) {
    if proxies.is_empty() {
        return;
    }
    let runs: Box<dyn Iterator<Item = &mut InlineRun>> = match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => Box::new(runs.iter_mut()),
        Block::Table { header, rows, .. } => Box::new(
            header
                .iter_mut()
                .flatten()
                .chain(rows.iter_mut().flatten().flatten()),
        ),
        _ => return,
    };
    for run in runs {
        if let Some(image) = run.style.image.as_mut()
            && let Some(proxied) = proxies.get(image.source.trim())
        {
            image.source = proxied.clone();
        }
    }
}

/// A screenshot table: images in its rows, or a header of nothing but
/// GitHub-served images (a common side-by-side layout). A header image
/// beside a word (Snyk's badge beside "Critical") doesn't make one.
fn gallery_table(header: &[Vec<InlineRun>], rows: &[Vec<Vec<InlineRun>>]) -> bool {
    let image_only = |cell: &Vec<InlineRun>| {
        cell.iter().any(github_image)
            && cell
                .iter()
                .all(|run| run.style.image.is_some() || run.text.trim().is_empty())
    };
    rows.iter()
        .flatten()
        .flatten()
        .any(|run| run.style.image.is_some())
        || header.iter().any(image_only)
}

/// GitHub serves it (a repository-relative path included): it may load inline.
fn github_image(run: &InlineRun) -> bool {
    run.style.image.as_ref().is_some_and(|image| {
        image.source.starts_with('/')
            || url::Url::parse(&image.source)
                .ok()
                .is_some_and(|url| super::pull_request_media::github_hosted(&url))
    })
}

/// A cell shows no leading or trailing space (`[ 0 issues](…)`), as on GitHub.
fn trim_cell(cell: &mut Vec<InlineRun>) {
    if let Some(first) = cell.first_mut()
        && first.style.image.is_none()
        && !first.style.code
    {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = cell.last_mut()
        && last.style.image.is_none()
        && !last.style.code
    {
        last.text = last.text.trim_end().to_owned();
    }
    cell.retain(|run| run.style.image.is_some() || !run.text.is_empty());
}

/// Turn the image runs `which` selects into link text.
fn compact(runs: &mut Vec<InlineRun>, which: impl Fn(&InlineRun) -> bool) {
    let has_text = runs
        .iter()
        .any(|run| run.style.image.is_none() && !run.text.trim().is_empty());
    let mut index = 0;
    while index < runs.len() {
        let run = &mut runs[index];
        index += 1;
        if run.style.image.is_none() || !which(run) {
            continue;
        }
        let Some(image) = run.style.image.take() else {
            continue;
        };
        let label = [image.alt.trim(), image.title.trim()]
            .into_iter()
            .find(|text| !text.is_empty());
        if label.is_none() && has_text {
            // Decorative: the words beside it already say what it is.
            index -= 1;
            runs.remove(index);
            let after_space = index == 0 || runs[index - 1].text.ends_with(char::is_whitespace);
            if after_space && let Some(next) = runs.get_mut(index) {
                next.text = next.text.trim_start().to_owned();
            }
            continue;
        }
        run.text = label.unwrap_or(NO_ALT_LABEL).to_owned();
        // A linked badge opens its link, as on GitHub; a bare one opens the
        // image. Only web addresses stay links.
        run.style.link = image
            .link
            .clone()
            .filter(|link| web_link(link))
            .or_else(|| {
                super::pull_request_media::image_url(&image.source, "https://github.com/")
                    .map(String::from)
            });
    }
}

fn web_link(link: &str) -> bool {
    url::Url::parse(link)
        .ok()
        .is_some_and(|url| matches!(url.scheme(), "https" | "http"))
}

fn expand_runs(runs: &mut [InlineRun]) {
    for run in runs.iter_mut() {
        if run.style.code || run.style.math || run.style.image.is_some() {
            continue;
        }
        if let Some(expanded) = expand_shortcodes(&run.text) {
            run.text = expanded;
        }
    }
}

/// `text` with GitHub's `:shortcode:` emoji replaced, or `None` when it has
/// none. A shortcode needs a non-word character (or nothing) on both sides,
/// so `12:30:45`, `a:b:c` and `std::fs::` stay as written.
pub(super) fn expand_shortcodes(text: &str) -> Option<String> {
    if !text.contains(':') {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut rest = text;
    let mut before: Option<char> = None;
    while let Some(open) = rest.find(':') {
        let (head, tail) = rest.split_at(open);
        out.push_str(head);
        if let Some(last) = head.chars().last() {
            before = Some(last);
        }
        let name_len = tail[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')))
            .unwrap_or(tail.len() - 1);
        let name = &tail[1..1 + name_len];
        let closes = tail[1 + name_len..].starts_with(':');
        // Only a closing `:` (one byte) puts a char boundary at 2 + name_len.
        let after = if closes {
            tail[2 + name_len..].chars().next()
        } else {
            None
        };
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if closes
            && !name.is_empty()
            && !word(before)
            && !word(after)
            && let Some(emoji) = emojis::get_by_shortcode(name)
        {
            out.push_str(emoji.as_str());
            changed = true;
            rest = &tail[2 + name_len..];
            before = emoji.as_str().chars().last();
        } else {
            out.push(':');
            rest = &tail[1..];
            before = Some(':');
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parser::Block;

    fn parse(text: &str) -> BlockTree {
        super::super::pull_request_media::parse_description(text)
    }

    fn parse_proxied(text: &str, proxies: &[(&str, &str)]) -> BlockTree {
        super::super::pull_request_media::parse_description_with(
            text,
            &proxies
                .iter()
                .map(|(from, to)| (from.to_string(), to.to_string()))
                .collect(),
        )
    }

    #[test]
    fn shortcodes_become_emoji_outside_code_and_words() {
        assert_eq!(
            expand_shortcodes(":white_check_mark: Snyk checks have passed").as_deref(),
            Some("✅ Snyk checks have passed")
        );
        assert_eq!(
            expand_shortcodes(":computer: Catch issues :+1::tada:").as_deref(),
            Some("💻 Catch issues 👍🎉")
        );
        for unchanged in [
            "Status:✅ done",
            "café:crème",
            "注意:日本語",
            ":é",
            "at 12:30:45",
            "std::fs::read",
            "a:smile:b",
            ":not_a_real_emoji_name:",
            "key: value",
            "trailing :",
        ] {
            assert_eq!(expand_shortcodes(unchanged), None, "{unchanged}");
        }
        let tree = parse(
            "### :white_check_mark: **Done** :tada:\n\n`:smile:` and\n\n```\n:smile:\n```\n\n- item :rocket:\n\n> quote :fire:",
        );
        let text = |block: &Block| match block {
            Block::Paragraph { runs } | Block::Heading { runs, .. } => {
                runs.iter().map(|run| run.text.as_str()).collect::<String>()
            }
            Block::CodeBlock { code, .. } => code.clone(),
            Block::List { items, .. } => match &items[0][0] {
                Block::Paragraph { runs } => runs.iter().map(|run| run.text.clone()).collect(),
                _ => String::new(),
            },
            Block::BlockQuote { children } => match &children[0] {
                Block::Paragraph { runs } => runs.iter().map(|run| run.text.clone()).collect(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        let texts: Vec<String> = tree.blocks.iter().map(|top| text(&top.block)).collect();
        assert_eq!(texts[0], "✅ Done 🎉");
        assert_eq!(texts[1], ":smile: and", "inline code keeps its text");
        assert!(texts[2].contains(":smile:"), "fenced code keeps its text");
        assert_eq!(texts[3], "item 🚀");
        assert_eq!(texts[4], "quote 🔥");
    }

    /// Snyk's results table: badge images in the header row only.
    const SNYK_TABLE: &str = "| Status | Scan Engine | ![](https://res.cloudinary.com/snyk/image/upload/severity-critical.svg) Critical | ![high](https://res.cloudinary.com/snyk/image/upload/severity-high.svg) High | Total (0) |\n|---|---|---|---|---|\n| :white_check_mark: | Open Source Security| 0 | 0 | [ 0 issues](https://app.snyk.io/x) |";

    #[test]
    fn header_only_images_become_inline_links_and_the_table_stays_a_table() {
        let tree = parse(SNYK_TABLE);
        let Block::Table { header, rows, .. } = &tree.blocks[0].block else {
            panic!("expected a table: {:?}", tree.blocks);
        };
        let label =
            |cell: &[InlineRun]| cell.iter().map(|run| run.text.as_str()).collect::<String>();
        let labels: Vec<String> = header.iter().map(|cell| label(cell)).collect();
        assert_eq!(
            labels,
            [
                "Status",
                "Scan Engine",
                "Critical",
                "high High",
                "Total (0)"
            ]
        );
        assert!(
            header.iter().flatten().all(|run| run.style.image.is_none()),
            "no image tiles are left in the header"
        );
        assert_eq!(
            header[3][0].style.link.as_deref(),
            Some("https://res.cloudinary.com/snyk/image/upload/severity-high.svg"),
            "the label opens the image when asked"
        );
        assert_eq!(label(&rows[0][0]), "✅");
        assert_eq!(label(&rows[0][4]), "0 issues", "no leading space");
        // An image with nothing to say for itself and nothing beside it
        // stays reachable as a glyph.
        let tree = parse("| ![](https://example.com/l.svg) | Name |\n|---|---|\n| Acme | x |");
        let Block::Table { header, .. } = &tree.blocks[0].block else {
            panic!();
        };
        assert_eq!(label(&header[0]), NO_ALT_LABEL);
        assert_eq!(
            header[0][0].style.link.as_deref(),
            Some("https://example.com/l.svg")
        );
        // In a line of text a decorative badge just drops out.
        let tree = parse("# Build ![](https://img.shields.io/x.svg) passes");
        let Block::Heading { runs, .. } = &tree.blocks[0].block else {
            panic!();
        };
        assert_eq!(label(runs), "Build passes");
    }

    #[test]
    fn screenshot_tables_paragraphs_and_github_images_keep_their_tiles() {
        // Images in body rows: still a gallery, its header images as labels.
        let tree = parse(
            "| ![logo](https://example.com/l.png) Before | After |\n| --- | --- |\n| ![a](https://private-user-images.githubusercontent.com/a.png) | ![b](https://example.com/b.png) |",
        );
        let Block::Table { header, rows, .. } = &tree.blocks[0].block else {
            panic!();
        };
        assert!(header.iter().flatten().all(|run| run.style.image.is_none()));
        assert!(rows[0][0][0].style.image.is_some());
        assert!(rows[0][1][0].style.image.is_some());
        // A paragraph of images only stays a gallery.
        let tree = parse("![shot](https://example.com/a.png) ![b](https://example.com/b.png)");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!();
        };
        assert!(runs.iter().filter(|run| run.style.image.is_some()).count() == 2);
        // A heading keeps its line: every image in it is a link.
        let tree = parse(
            "## Build [![CI](https://img.shields.io/badge/ci-passing-green)](https://ci.example.com/run/1) and ![shot](/user-attachments/assets/1) here",
        );
        let Block::Heading { runs, .. } = &tree.blocks[0].block else {
            panic!();
        };
        let badge = runs
            .iter()
            .find(|run| run.text == "CI")
            .expect("badge label");
        assert!(badge.style.image.is_none());
        assert_eq!(
            badge.style.link.as_deref(),
            Some("https://ci.example.com/run/1"),
            "a linked badge opens its link"
        );
        assert!(runs.iter().all(|run| run.style.image.is_none()));
        assert_eq!(
            runs.iter()
                .find(|run| run.text == "shot")
                .and_then(|run| run.style.link.as_deref()),
            Some("https://github.com/user-attachments/assets/1")
        );
        // A paragraph keeps its tiles, even with text after a line break:
        // a screenshot above its caption is not a badge.
        let tree = parse("![](https://i.imgur.com/abc.png)\nThe new dialog after the fix");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!();
        };
        assert!(runs[0].style.image.is_some());
        // GitHub screenshots side by side in a header with no rows: a gallery.
        let tree = parse(
            "| ![before](https://github.com/user-attachments/assets/1) | ![after](https://github.com/user-attachments/assets/2) ![x](https://example.com/x.png) |\n|---|---|",
        );
        let Block::Table { header, .. } = &tree.blocks[0].block else {
            panic!();
        };
        assert!(header[0][0].style.image.is_some());
        assert!(header[1][0].style.image.is_some());
        assert!(
            header[1]
                .iter()
                .any(|run| run.text == "x" && run.style.image.is_none()),
            "another host's image in it still waits for a click"
        );
    }

    #[test]
    fn proxied_images_load_through_github_and_badges_stay_labels() {
        const CAMO: &str = "https://camo.githubusercontent.com/sig/hex";
        // Blacksmith's banner, alone in a paragraph: a GitHub-served tile.
        let tree = parse_proxied(
            "[![Autofix with codesmith](https://pr-comments-assets.blacksmith.sh/a.svg)](https://blacksmith.sh/x)",
            &[("https://pr-comments-assets.blacksmith.sh/a.svg", CAMO)],
        );
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!();
        };
        assert_eq!(
            runs[0]
                .style
                .image
                .as_ref()
                .map(|image| image.source.as_str()),
            Some(CAMO)
        );
        // Snyk's badges are proxied too, yet sit beside a word: the table
        // stays a table and its header reads as before.
        let tree = parse_proxied(
            SNYK_TABLE,
            &[(
                "https://res.cloudinary.com/snyk/image/upload/severity-critical.svg",
                CAMO,
            )],
        );
        let Block::Table { header, .. } = &tree.blocks[0].block else {
            panic!("expected a table: {:?}", tree.blocks);
        };
        assert_eq!(
            header[2]
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>(),
            "Critical"
        );
        assert!(header.iter().flatten().all(|run| run.style.image.is_none()));
        // An image GitHub didn't proxy keeps its own address (click to load).
        let tree = parse_proxied(
            "![a](https://example.com/a.png)",
            &[("https://other", CAMO)],
        );
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!();
        };
        assert_eq!(
            runs[0]
                .style
                .image
                .as_ref()
                .map(|image| image.source.as_str()),
            Some("https://example.com/a.png")
        );
    }
}
