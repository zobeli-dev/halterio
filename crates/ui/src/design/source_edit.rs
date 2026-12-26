//! Edit-text write-back (docs/design/design-canvas.md §6): find the text the
//! user edited in place in the design's HTML source and replace it, or say
//! why it can't be done safely so the edit goes to the agent instead.
//!
//! **Matching rule.** The source is split into text runs: the characters
//! between two tags, outside comments, `<script>`, `<style>` and
//! `<textarea>`. A run matches when, after decoding character references
//! (`&amp;`, `&#8212;`, `&#x2014;`, the common named ones) and collapsing
//! every run of whitespace (no-break spaces included) to one space and
//! trimming, it equals the edited element's old text normalised the same
//! way. Exactly one matching run is rewritten; none (text built by a script,
//! an element with nested markup such as `<em>`, an unknown entity) or
//! several (the same label twice) leave the file alone. The run's own
//! leading and trailing whitespace is kept, and the new text is written with
//! `&`, `<`, `>` (and no-break spaces) escaped.

use std::ops::Range;

/// Why an edit can't be written into the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoMatch {
    /// The old text is empty or only whitespace.
    Empty,
    /// No text run in the source is the old text.
    NotFound,
    /// This many runs are; which one was edited is unknown.
    Ambiguous(usize),
}

/// The edited source, or why there's none. `Ok(None)`: the new text is the
/// old one (nothing to write).
pub fn apply_text_edit(source: &str, before: &str, after: &str) -> Result<Option<String>, NoMatch> {
    let wanted = normalize(before);
    if wanted.is_empty() {
        return Err(NoMatch::Empty);
    }
    if normalize(after) == wanted {
        return Ok(None);
    }
    let matches: Vec<Range<usize>> = text_runs(source)
        .into_iter()
        .filter(|run| normalize(&decode_entities(&source[run.clone()])) == wanted)
        .collect();
    match matches.as_slice() {
        [] => Err(NoMatch::NotFound),
        [run] => {
            let text = &source[run.clone()];
            let start = run.start + (text.len() - text.trim_start().len());
            let end = run.start + text.trim_end().len();
            let mut out = String::with_capacity(source.len() + after.len());
            out.push_str(&source[..start]);
            out.push_str(&escape_text(after.trim()));
            out.push_str(&source[end..]);
            Ok(Some(out))
        }
        many => Err(NoMatch::Ambiguous(many.len())),
    }
}

/// The design comment staged when an edit can't be written.
pub fn edit_comment(before: &str, after: &str) -> String {
    format!(
        "Change the text of this element from \"{}\" to \"{}\".",
        clip(&normalize(before), 400),
        clip(&normalize(after), 400)
    )
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// Collapse whitespace (ASCII and U+00A0) to single spaces and trim.
pub fn normalize(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '\u{a0}')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text for an HTML text run: `&`, `<`, `>` and no-break spaces escaped.
pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            other => out.push(other),
        }
    }
    out
}

/// Decode character references; unknown named ones stay as written.
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let decoded = rest
            .find(';')
            .filter(|end| *end <= 12)
            .and_then(|end| decode_reference(&rest[1..end]).map(|c| (c, end)));
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "middot" => '·',
        "bull" => '•',
        "times" => '×',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "rarr" => '→',
        "larr" => '←',
        "euro" => '€',
        "pound" => '£',
        "deg" => '°',
        _ => return None,
    })
}

/// The byte ranges of the source's text runs (see the module docs).
pub fn text_runs(source: &str) -> Vec<Range<usize>> {
    let bytes = source.as_bytes();
    let mut runs = Vec::new();
    let mut text_start = 0;
    let mut i = 0;
    let push = |runs: &mut Vec<Range<usize>>, range: Range<usize>| {
        if !source[range.clone()].trim().is_empty() {
            runs.push(range);
        }
    };
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &source[i..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|end| i + end + 3)
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest.find('>').map(|end| i + end + 1)
        } else if bytes
            .get(i + 1)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/')
        {
            tag_end(source, i).map(|(end, name, closing, self_closing)| {
                let raw = matches!(name.as_str(), "script" | "style" | "textarea");
                if raw && !closing && !self_closing {
                    // Skip to the matching close tag; its contents aren't runs.
                    let lower = source[end..].to_ascii_lowercase();
                    match lower.find(&format!("</{name}")) {
                        Some(close) => tag_end(source, end + close)
                            .map(|(close_end, ..)| close_end)
                            .unwrap_or(source.len()),
                        None => source.len(),
                    }
                } else {
                    end
                }
            })
        } else {
            // A lone `<` is text.
            i += 1;
            continue;
        };
        push(&mut runs, text_start..i);
        let end = end.unwrap_or(source.len());
        i = end;
        text_start = end;
    }
    push(&mut runs, text_start..source.len());
    runs
}

/// The end (one past `>`) of the tag starting at `start`, its lowercase
/// name, and whether it closes or self-closes. Quoted attribute values may
/// hold `>`.
fn tag_end(source: &str, start: usize) -> Option<(usize, String, bool, bool)> {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
    }
    let name = source[name_start..i].to_ascii_lowercase();
    let mut quote = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => {
                let self_closing = i > start && bytes[i - 1] == b'/';
                return Some((i + 1, name, closing, self_closing));
            }
            None => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html>
<html><head><title>Fieldnotes</title>
<style>h1::after { content: "<Kickoff>"; }</style>
<script>const label = "Kickoff, Tuesday";</script>
</head><body>
  <!-- <p>Kickoff, Tuesday</p> -->
  <h1 class="hero" data-x="a > b">Notes that <em>remember</em></h1>
  <p class="lede">
    Fieldnotes keeps your team’s decisions
    next to the work.
  </p>
  <a class="button">Get started</a>
  <a class="button ghost">Get started</a>
  <span>Fast &amp; calm&nbsp;notes</span>
  <b>Kickoff, Tuesday</b>
</body></html>"#;

    #[test]
    fn a_unique_run_is_replaced_in_place() {
        let edited = apply_text_edit(PAGE, "Kickoff, Tuesday", "Kickoff, Wednesday")
            .unwrap()
            .unwrap();
        assert!(edited.contains("<b>Kickoff, Wednesday</b>"));
        // The comment and the script keep theirs.
        assert!(edited.contains("<!-- <p>Kickoff, Tuesday</p> -->"));
        assert!(edited.contains("const label = \"Kickoff, Tuesday\";"));
        assert_eq!(edited.len(), PAGE.len() + 2);
    }

    #[test]
    fn whitespace_is_compared_collapsed_and_kept_around_the_run() {
        let before = "\n    Fieldnotes keeps your team’s decisions\n    next to the work.\n  ";
        let edited = apply_text_edit(PAGE, before, "Fieldnotes keeps decisions next to the work.")
            .unwrap()
            .unwrap();
        assert!(edited.contains(
            "<p class=\"lede\">\n    Fieldnotes keeps decisions next to the work.\n  </p>"
        ));
    }

    #[test]
    fn entities_are_decoded_to_match_and_escaped_on_write() {
        let edited = apply_text_edit(PAGE, "Fast & calm\u{a0}notes", "Fast <and> calm & quiet")
            .unwrap()
            .unwrap();
        assert!(edited.contains("<span>Fast &lt;and&gt; calm &amp; quiet</span>"));
        assert_eq!(
            decode_entities("&#8212;&#x2014;&mdash;&bogus;&amp"),
            "———&bogus;&amp"
        );
    }

    #[test]
    fn repeated_text_is_ambiguous() {
        assert_eq!(
            apply_text_edit(PAGE, "Get started", "Start free"),
            Err(NoMatch::Ambiguous(2))
        );
    }

    #[test]
    fn nested_markup_and_missing_text_fall_back() {
        // textContent of the h1 spans the <em>: no single run holds it.
        assert_eq!(
            apply_text_edit(PAGE, "Notes that remember", "Notes that last"),
            Err(NoMatch::NotFound)
        );
        assert_eq!(
            apply_text_edit(PAGE, "Built by a script", "x"),
            Err(NoMatch::NotFound)
        );
        // Attribute values and style contents aren't text.
        assert_eq!(apply_text_edit(PAGE, "a > b", "x"), Err(NoMatch::NotFound));
        assert_eq!(apply_text_edit(PAGE, "  \n ", "x"), Err(NoMatch::Empty));
    }

    #[test]
    fn an_unchanged_edit_writes_nothing() {
        assert_eq!(
            apply_text_edit(PAGE, "Kickoff, Tuesday", " Kickoff,  Tuesday "),
            Ok(None)
        );
    }

    #[test]
    fn the_fallback_comment_quotes_both_texts() {
        assert_eq!(
            edit_comment(" Get\n started ", "Start free"),
            "Change the text of this element from \"Get started\" to \"Start free\"."
        );
    }

    #[test]
    fn runs_skip_tags_comments_and_raw_text() {
        let source = "<p>a</p> <!-- b --><script>c</script><textarea>d</textarea>e < f";
        let runs: Vec<&str> = text_runs(source).into_iter().map(|r| &source[r]).collect();
        assert_eq!(runs, vec!["a", "e < f"]);
    }
}
