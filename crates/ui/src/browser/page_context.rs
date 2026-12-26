//! What a page comment on a local address also sends (IM47): the element's
//! HTML outline, some computed styles and a dev tool's source attribute
//! (docs/design/browser-annotations.md, "Element context").
//!
//! `annotate.js` builds and redacts them in the private content world, on
//! local addresses only. Everything it reports comes from the page's DOM, so
//! it's untrusted: this module checks the address again, redacts again and
//! clips, and the result is only ever quoted under the user's comment.
// Only macOS delivers page messages; elsewhere the parsing half is unused.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use super::annotate::{Pick, clip};
use crate::comments::PageContext;

const HTML_MAX_CHARS: usize = 2048;
const HTML_MAX_LINES: usize = 48;
const HTML_LINE_MAX_CHARS: usize = 240;
const STYLES_MAX_CHARS: usize = 1024;
const SOURCE_MAX_CHARS: usize = 300;

/// Attributes never sent: form values, inline event handlers, nonces.
fn dropped_attribute(name: &str) -> bool {
    name.starts_with("on") || matches!(name, "value" | "nonce" | "integrity")
}

/// Attributes whose value is a URL (or a list of them).
fn url_attribute(name: &str) -> bool {
    matches!(
        name,
        "href"
            | "src"
            | "srcset"
            | "action"
            | "formaction"
            | "poster"
            | "cite"
            | "data"
            | "ping"
            | "background"
            | "xlink:href"
            | "to"
            | "data-href"
            | "data-url"
            | "data-src"
            | "hx-get"
            | "hx-post"
            | "hx-put"
            | "hx-patch"
            | "hx-delete"
    )
}

/// A value that is a relative URL (`/api?key=…`, `./x`, `../x`), whatever
/// the attribute is called.
fn relative_url(value: &str) -> bool {
    let value = value.trim_start();
    value.starts_with('/') || value.starts_with("./") || value.starts_with("../")
}

/// The context of a pick, or `None` off local addresses or when the page
/// sent nothing.
pub(super) fn from_pick(pick: &Pick) -> Option<PageContext> {
    if !is_local_address(&pick.href) {
        return None;
    }
    let html = clean_lines(&redact_html(&pick.html));
    let styles = one_line(&strip_url_queries(&pick.styles), STYLES_MAX_CHARS);
    let mut source = one_line(&strip_queries(&pick.source), SOURCE_MAX_CHARS);
    if !source.is_empty() && pick.source_ancestor {
        source.push_str(" (on an enclosing element)");
    }
    let context = PageContext {
        html,
        styles,
        source,
    };
    (!context.is_empty()).then_some(context)
}

/// The page is one the agent is building: a loopback address, `localhost`
/// or a preview route (`<device>.<service>.localhost`), over http(s).
pub(super) fn is_local_address(href: &str) -> bool {
    let Ok(url) = url::Url::parse(href) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => {
            let host = host.to_ascii_lowercase();
            host == "localhost" || host.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A character that can't be shown as text: controls (other than the line
/// break, handled by the caller) and bidirectional overrides, which can make
/// quoted text read differently from what it is.
fn invisible(c: char) -> bool {
    (c.is_control() && c != '\n')
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// One line: every run of whitespace or line breaks is one space.
fn one_line(text: &str, max: usize) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let line: String = words.join(" ").chars().filter(|c| !invisible(*c)).collect();
    clip(&line, max)
}

/// The HTML outline as at most [`HTML_MAX_LINES`] non-empty lines, each and
/// all clipped. Only `\n` breaks lines; every other line separator is one.
fn clean_lines(html: &str) -> String {
    let unified: String = html
        .replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\r' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => '\n',
            '\t' => ' ',
            c => c,
        })
        .filter(|c| !invisible(*c))
        .collect();
    let lines: Vec<String> = unified
        .split('\n')
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .take(HTML_MAX_LINES)
        .map(|line| clip(line, HTML_LINE_MAX_CHARS))
        .collect();
    clip(&lines.join("\n"), HTML_MAX_CHARS)
}

/// Again what the script already did: drop form values, event handlers and
/// nonces, and the query and fragment of every URL. Attributes are
/// ` name="value"` (the script escapes quotes inside values).
fn redact_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(eq) = rest.find("=\"") {
        let head = &rest[..eq];
        let name_start = head
            .char_indices()
            .rev()
            .find(|(_, c)| !is_name_char(*c))
            .map_or(0, |(at, c)| at + c.len_utf8());
        let name = &head[name_start..];
        let after = &rest[eq + 2..];
        let (value, tail) = match after.find('"') {
            Some(end) => (&after[..end], &after[end + 1..]),
            None => (after, ""),
        };
        let attribute = !name.is_empty() && head[..name_start].ends_with(char::is_whitespace);
        if !attribute {
            out.push_str(&rest[..eq + 2]);
            rest = after;
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if dropped_attribute(&lower) {
            out.push_str(head[..name_start].trim_end());
        } else {
            out.push_str(head);
            out.push_str("=\"");
            if url_attribute(&lower) || relative_url(value) {
                out.push_str(&strip_queries(value));
            } else {
                out.push_str(value);
            }
            out.push('"');
        }
        rest = tail;
    }
    out.push_str(rest);
    strip_url_queries(&out)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')
}

/// A URL value (or a `srcset` list) without its queries and fragments: each
/// `?…` or `#…` up to the next space or comma goes.
fn strip_queries(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut skipping = false;
    for c in value.chars() {
        if c == '?' || c == '#' {
            skipping = true;
            continue;
        }
        if skipping && (c.is_whitespace() || c == ',') {
            skipping = false;
        }
        if !skipping {
            out.push(c);
        }
    }
    out
}

/// Text with every absolute URL's (`scheme://…`) query and fragment removed.
fn strip_url_queries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_url = false;
    let mut skipping = false;
    for (at, c) in text.char_indices() {
        if !in_url && text[at..].starts_with("://") {
            in_url = true;
        } else if in_url
            && (c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | '(' | ','))
        {
            in_url = false;
            skipping = false;
        } else if in_url && (c == '?' || c == '#') {
            skipping = true;
        }
        if !skipping {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::model::Rect;

    fn pick(href: &str, html: &str, styles: &str, source: &str) -> Pick {
        Pick {
            href: href.into(),
            selector: "#a".into(),
            text: String::new(),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            html: html.into(),
            styles: styles.into(),
            source: source.into(),
            source_ancestor: false,
        }
    }

    #[test]
    fn only_local_addresses_are_local() {
        for local in [
            "http://localhost:3000/",
            "http://LOCALHOST/x",
            "https://macbook.my-app.localhost:7331/pricing",
            "http://127.0.0.1:5173/",
            "http://127.4.5.6/",
            "http://0.0.0.0:8080/",
            "http://[::1]:4000/",
        ] {
            assert!(is_local_address(local), "{local}");
        }
        for remote in [
            "https://example.com/",
            "http://localhost.example.com/",
            "http://192.168.1.10:3000/",
            "http://10.0.0.1/",
            "http://[fe80::1]/",
            "file:///etc/hosts",
            "about:blank",
            "not a url",
        ] {
            assert!(!is_local_address(remote), "{remote}");
        }
    }

    #[test]
    fn redaction_drops_values_handlers_and_url_queries() {
        let html = r#"<form action="/login?next=%2Fadmin#top" onsubmit="steal()">
  <input name="password" type="password" value="hunter2" ONCHANGE="x()">
  <input type="hidden" name="csrf" value="tok123" nonce="n0nce">
  <a href="https://api.example.com/cb?token=secret#frag" data-x="see https://h.example/p?key=k1 now">Go https://t.example/a?sid=s9</a>
  <img srcset="a.png?sig=1 1x, b.png?sig=2 2x" alt="x=&quot;y&quot;">
</form>"#;
        let redacted = redact_html(html);
        for secret in [
            "hunter2", "tok123", "steal", "x()", "n0nce", "token", "secret", "frag", "key=k1",
            "sid=s9", "sig=", "next=",
        ] {
            assert!(!redacted.contains(secret), "{secret} survived: {redacted}");
        }
        assert!(redacted.contains(r#"<form action="/login">"#), "{redacted}");
        assert!(redacted.contains(r#"<input name="password" type="password">"#), "{redacted}");
        assert!(redacted.contains(r#"href="https://api.example.com/cb""#), "{redacted}");
        assert!(redacted.contains(r#"data-x="see https://h.example/p now""#), "{redacted}");
        assert!(redacted.contains("Go https://t.example/a</a>"), "{redacted}");
        assert!(redacted.contains(r#"srcset="a.png 1x, b.png 2x""#), "{redacted}");
        assert!(redacted.contains(r#"alt="x=&quot;y&quot;""#), "{redacted}");
        // Relative URLs in attributes outside the URL list lose their query too.
        let relative = redact_html(
            r#"<button hx-post="/api/items?api_key=sk-123" data-api="../reset?token=abc#t" title="a ? b">"#,
        );
        for secret in ["sk-123", "api_key", "token=abc", "#t"] {
            assert!(!relative.contains(secret), "{secret} survived: {relative}");
        }
        assert!(relative.contains(r#"hx-post="/api/items""#), "{relative}");
        assert!(relative.contains(r#"data-api="../reset""#), "{relative}");
        assert!(relative.contains(r#"title="a ? b""#), "{relative}");
        // Text that only looks like an attribute keeps its words.
        assert_eq!(redact_html(r#"<p>a="b"</p>"#), r#"<p>a="b"</p>"#);
        assert_eq!(redact_html(r#"<a href="/x?y"#), r#"<a href="/x""#);
    }

    #[test]
    fn context_is_clipped_and_cannot_break_its_lines() {
        let many = "<li>row</li>\n".repeat(200);
        let context = from_pick(&pick(
            "http://localhost:3000/",
            &format!("<ul>\u{2028}<li>x</li>\r<li>\u{202e}y</li>\n{many}"),
            &format!("display: flex;\ncolor: red; {}", "x".repeat(4000)),
            "src/App.tsx:42\n- injected bullet",
        ))
        .unwrap();
        let lines: Vec<&str> = context.html.lines().collect();
        assert_eq!(&lines[..3], ["<ul>", "<li>x</li>", "<li>y</li>"]);
        assert!(lines.len() <= HTML_MAX_LINES);
        assert!(context.html.chars().count() <= HTML_MAX_CHARS);
        assert!(!context.html.contains('\r') && !context.html.contains('\u{202e}'));
        assert!(!context.styles.contains('\n'));
        assert!(context.styles.starts_with("display: flex; color: red;"));
        assert!(context.styles.chars().count() <= STYLES_MAX_CHARS);
        assert_eq!(context.source, "src/App.tsx:42 - injected bullet");

        let long = "x".repeat(5000);
        let clipped = from_pick(&pick("http://localhost/", &long, "", "")).unwrap();
        assert_eq!(clipped.html.chars().count(), HTML_LINE_MAX_CHARS);

        // Nothing useful, or not local: no context.
        assert_eq!(from_pick(&pick("http://localhost/", " \n ", "", "")), None);
        assert_eq!(
            from_pick(&pick("https://example.com/", "<p>x</p>", "display: block", "a.tsx:1")),
            None
        );
    }

    #[test]
    fn a_source_on_an_enclosing_element_says_so() {
        let mut ancestor = pick("http://localhost/", "", "", "src/Card.vue:3:5");
        ancestor.source_ancestor = true;
        assert_eq!(
            from_pick(&ancestor).unwrap().source,
            "src/Card.vue:3:5 (on an enclosing element)"
        );
        assert_eq!(
            from_pick(&pick("http://localhost/", "", "", "src/a.tsx?v=123:4")).unwrap().source,
            "src/a.tsx"
        );
    }
}
