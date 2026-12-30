//! Comments on a browser tab's page, the way Comment mode works on a design
//! (docs/design/browser-annotations.md). The toolbar's Comment toggle turns
//! the mode on; hovering outlines elements and a click on one opens a
//! comment box next to it. Enter stages a [`ReviewComment::page`] on the
//! tab's chat composer (through [`BrowserEvent::Comment`]), folded into the
//! next message like design comments; Escape cancels the box, and Escape
//! again (or the toggle) leaves the mode.
//!
//! The page side is `annotate.js` in a private WebKit content world (macOS);
//! its messages arrive as [`super::native::NativeEvent::Annotate`] and are
//! parsed here. Other platforms don't offer the mode yet.
// Only macOS delivers page messages; elsewhere the parsing half is unused.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use super::{BrowserEvent, BrowserSurface};
use crate::comments::ReviewComment;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::design::model::{Rect, comment_box_origin};
use crate::{icons, surface_chrome, theme::Theme};
use gpui::{
    AnyElement, Bounds, Context, Entity, Focusable, Pixels, Subscription, Window, div, prelude::*,
    px,
};
use serde::Deserialize;

/// The private content world the page script runs in.
#[cfg(target_os = "macos")]
pub(super) const WORLD_NAME: &str = "halterio-browser";
/// Its message handler, registered in that world only.
#[cfg(target_os = "macos")]
pub(super) const HANDLER_NAME: &str = "halterioBrowser";
#[cfg(target_os = "macos")]
pub(super) const SCRIPT: &str = include_str!("annotate.js");
/// The script posts at most this (UTF-8); anything bigger isn't from it.
pub(super) const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_SELECTOR_CHARS: usize = 600;
/// The element's text, as quoted in the comment.
const MAX_TEXT_CHARS: usize = 60;

const BOX_WIDTH: f32 = 340.0;
const BOX_MARGIN: f32 = 8.0;
const BOX_GAP: f32 = 6.0;

/// Whether this platform's browser tabs offer Comment mode.
pub(super) fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// What the page script posts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum Message {
    /// A new document started (navigation, reload).
    Ready,
    /// The user clicked an element in Comment mode.
    Pick(Pick),
    /// The user pressed Escape in the page in Comment mode.
    Escape,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pick {
    pub href: String,
    pub selector: String,
    #[serde(default)]
    pub text: String,
    /// In CSS px from the page's viewport origin.
    pub rect: Rect,
    /// On local addresses only (IM47): the element's redacted HTML outline,
    /// its computed styles and a dev tool's source attribute. Untrusted page
    /// text, clipped again by [`super::page_context::from_pick`].
    #[serde(default)]
    pub html: String,
    #[serde(default)]
    pub styles: String,
    #[serde(default)]
    pub source: String,
    /// The source attribute was on an enclosing element.
    #[serde(default)]
    pub source_ancestor: bool,
}

impl Message {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_MESSAGE_BYTES {
            return None;
        }
        let message: Self = serde_json::from_str(raw).ok()?;
        if let Self::Pick(pick) = &message {
            let finite = [pick.rect.x, pick.rect.y, pick.rect.width, pick.rect.height]
                .iter()
                .all(|value| value.is_finite() && value.abs() < 1e7);
            if pick.selector.trim().is_empty() || !finite {
                return None;
            }
        }
        Some(message)
    }
}

/// The address a page comment cites: http(s) only, without credentials or a
/// query (they can hold tokens). The fragment stays only when it's a route
/// (`#/settings`, `#!/settings`), which single-page apps navigate by.
pub fn cite_url(href: &str) -> Option<String> {
    let mut url = url::Url::parse(href).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    if !url
        .fragment()
        .is_some_and(|fragment| fragment.starts_with('/') || fragment.starts_with("!/"))
    {
        url.set_fragment(None);
    }
    Some(url.into())
}

/// The element's text as quoted in the location: one line, no `": "` (the
/// prompt's location/body separator), no curly quotes, at most
/// [`MAX_TEXT_CHARS`].
pub(super) fn quote_text(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let line = words
        .join(" ")
        .replace(['“', '”'], "\"")
        .replace(": ", ":")
        .replace(" › ", " > ");
    clip(&line, MAX_TEXT_CHARS)
}

pub(super) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The comment that a pick stages, empty body.
pub(super) fn comment_for(pick: &Pick) -> Option<ReviewComment> {
    let url = cite_url(&pick.href)?;
    let selector = clip(pick.selector.trim(), MAX_SELECTOR_CHARS).replace(['\n', '\r'], " ");
    Some(
        ReviewComment::page(url, selector, quote_text(&pick.text), "")
            .with_page_context(super::page_context::from_pick(pick)),
    )
}

/// The comment box open on one element.
pub(super) struct PageComment {
    pick: Pick,
    /// The staged comment's location (its body is the input's text).
    draft: ReviewComment,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Annotations {
    pub(super) commenting: bool,
    pub(super) comment: Option<PageComment>,
    /// The page's window bounds, last frame.
    pub(super) page_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// The box just closed: give the tab the keyboard back (Escape again
    /// leaves the mode) unless something else took it.
    refocus: bool,
}

impl BrowserSurface {
    pub fn commenting(&self) -> bool {
        self.annotations.commenting
    }

    /// Turn Comment mode on or off (off also drops an open box).
    pub fn set_commenting(&mut self, on: bool, cx: &mut Context<Self>) {
        let on = on && supported() && self.page.url.is_some() && self.lookup.is_none();
        if self.annotations.commenting == on {
            return;
        }
        self.annotations.commenting = on;
        if !on {
            self.annotations.comment = None;
        }
        self.apply_commenting();
        cx.notify();
    }

    fn apply_commenting(&self) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.set_commenting(self.annotations.commenting);
        }
    }

    pub(super) fn on_annotate(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = Message::parse(raw) else {
            return;
        };
        match message {
            // A new document: the box's element is gone, and the script
            // starts with the mode off.
            Message::Ready => {
                if self.annotations.comment.take().is_some() {
                    cx.notify();
                }
                self.apply_commenting();
            }
            Message::Escape => {
                if self.annotations.comment.is_some() {
                    self.cancel_comment(cx);
                } else {
                    self.set_commenting(false, cx);
                }
            }
            Message::Pick(pick) => self.open_comment(pick, window, cx),
        }
    }

    fn open_comment(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        if !self.annotations.commenting {
            return;
        }
        // Written text stays: a click elsewhere doesn't throw it away.
        if self
            .annotations
            .comment
            .as_ref()
            .is_some_and(|open| !open.input.read(cx).text().trim().is_empty())
        {
            if let Some(open) = &self.annotations.comment {
                self.highlight(Some(&open.pick.selector));
            }
            return;
        }
        let Some(draft) = comment_for(&pick) else {
            return;
        };
        let input = cx.new(|cx| ComposerInput::new("Comment on this element…", cx));
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.commit_comment(cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        self.highlight(Some(&pick.selector));
        // The click that picked gave the page the keyboard.
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.focus_chrome();
        }
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.annotations.comment = Some(PageComment {
            pick,
            draft,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn highlight(&self, selector: Option<&str>) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.highlight(selector);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = selector;
    }

    /// Stage the box's comment (an empty one just closes).
    fn commit_comment(&mut self, cx: &mut Context<Self>) {
        let Some(comment) = self.close_comment(cx) else {
            return;
        };
        let body = comment.input.read(cx).text().trim().to_string();
        if body.is_empty() {
            return;
        }
        cx.emit(BrowserEvent::Comment(ReviewComment {
            body,
            ..comment.draft
        }));
    }

    fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.close_comment(cx);
    }

    fn close_comment(&mut self, cx: &mut Context<Self>) -> Option<PageComment> {
        let comment = self.annotations.comment.take()?;
        self.highlight(None);
        self.annotations.refocus = true;
        cx.notify();
        Some(comment)
    }

    /// Escape on the tab (not the page, the box or the address) leaves the
    /// mode.
    pub(super) fn annotate_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.key != "escape"
            || !self.annotations.commenting
            || self.annotations.comment.is_some()
        {
            return false;
        }
        self.set_commenting(false, cx);
        true
    }

    /// The toolbar's Comment toggle, where the mode is offered.
    pub(super) fn render_comment_toggle(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !supported() {
            return None;
        }
        let enabled = self.page.url.is_some() && self.page.error.is_none() && self.lookup.is_none();
        let on = self.annotations.commenting;
        let label = if on {
            "Stop commenting"
        } else {
            "Comment on the page"
        };
        Some(
            crate::files::toolbar_button("browser-comment", label)
                .when(on, |el| el.bg(crate::theme::wash(0.14)))
                .when(!enabled, |el| el.cursor_default().opacity(0.35))
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| this.set_commenting(!on, cx)))
                })
                .child(
                    icons::icon(icons::CHAT_ROUND_LINE)
                        .size(px(surface_chrome::ICON_SIZE))
                        .text_color(if on { theme.text } else { theme.text_muted }),
                )
                .into_any_element(),
        )
    }

    /// Records where the page is in the window, for placing the box.
    pub(super) fn page_bounds_probe(&self) -> AnyElement {
        let bounds = self.annotations.page_bounds.clone();
        gpui::canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {})
            .absolute()
            .inset_0()
            .into_any_element()
    }

    /// The open comment box, floated next to its element in GPUI's overlay
    /// plane (deferred draws paint above the native page and take the
    /// pointer while they're up), like the design view's.
    pub(super) fn render_comment_box(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if std::mem::take(&mut self.annotations.refocus) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let area = self.annotations.page_bounds.get()?;
        let comment = self.annotations.comment.as_ref()?;
        let theme = Theme::of(cx).clone();
        let width = BOX_WIDTH
            .min(f32::from(area.size.width) - 2.0 * BOX_MARGIN)
            .max(200.0);
        // The draft card plus the card's border.
        let height = crate::comments::DRAFT_CARD_HEIGHT + 2.0;
        let rect = &comment.pick.rect;
        let (x, y) = comment_box_origin(
            (
                f32::from(area.origin.x) + rect.x as f32,
                f32::from(area.origin.y) + rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ),
            (width, height),
            (
                f32::from(area.origin.x),
                f32::from(area.origin.y),
                f32::from(area.size.width),
                f32::from(area.size.height),
            ),
            BOX_MARGIN,
            BOX_GAP,
        );
        let input = comment.input.clone();
        let empty = input.read(cx).text().trim().is_empty();
        let draft = crate::comment_ui::render_comment_draft_at(
            comment.draft.location().into(),
            input,
            false,
            &theme,
            cx,
            Self::cancel_comment,
            Self::commit_comment,
            None,
        );
        // Opaque: a translucent card over a light page washes the text out.
        let card = div()
            .id("browser-comment-box")
            .w(px(width))
            .rounded(px(crate::popover::CARD_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(gpui::Hsla {
                a: 1.0,
                ..theme.surface_raised
            })
            .text_color(theme.text)
            .occlude()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                // A click elsewhere drops an empty box; written text stays.
                if empty {
                    this.cancel_comment(cx);
                }
            }))
            .child(draft);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(x), px(y)))
                    .child(card),
            )
            .priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(feature = "browser-fixture")]
impl BrowserSurface {
    /// Pick `selector`'s element as a click in Comment mode would.
    pub fn fixture_annotate_pick(&self, selector: &str) {
        #[cfg(target_os = "macos")]
        if let (Some(native), Ok(selector)) = (&self.native, serde_json::to_string(selector)) {
            native.fixture_annotate(&format!("__halterioBrowser.pickFor({selector})"));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = selector;
    }
    /// The open box's location and its element's rect in the window.
    pub fn fixture_comment_box(&self) -> Option<(String, Bounds<Pixels>)> {
        let comment = self.annotations.comment.as_ref()?;
        let area = self.annotations.page_bounds.get()?;
        let rect = &comment.pick.rect;
        Some((
            comment.draft.location(),
            Bounds::new(
                gpui::point(
                    area.origin.x + px(rect.x as f32),
                    area.origin.y + px(rect.y as f32),
                ),
                gpui::size(px(rect.width as f32), px(rect.height as f32)),
            ),
        ))
    }
    /// Type into the open box; `submit` then stages it.
    pub fn fixture_comment(&mut self, text: &str, submit: bool, cx: &mut Context<Self>) {
        let Some(input) = self
            .annotations
            .comment
            .as_ref()
            .map(|comment| comment.input.clone())
        else {
            return;
        };
        input.update(cx, |input, cx| input.set_text(text, cx));
        if submit {
            self.commit_comment(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(href: &str, selector: &str, text: &str) -> Pick {
        Pick {
            href: href.into(),
            selector: selector.into(),
            text: text.into(),
            rect: Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 30.0,
            },
            html: String::new(),
            styles: String::new(),
            source: String::new(),
            source_ancestor: false,
        }
    }

    #[test]
    fn messages_parse_and_bad_ones_are_dropped() {
        assert_eq!(Message::parse(r#"{"type":"ready"}"#), Some(Message::Ready));
        assert_eq!(
            Message::parse(r#"{"type":"escape"}"#),
            Some(Message::Escape)
        );
        let raw = r##"{"type":"pick","href":"http://localhost:3000/","selector":"#cta","tag":"a","text":"Buy","rect":{"x":1,"y":2,"width":3,"height":4}}"##;
        let Some(Message::Pick(parsed)) = Message::parse(raw) else {
            panic!("pick did not parse");
        };
        assert_eq!(parsed.selector, "#cta");
        assert_eq!(parsed.text, "Buy");
        for bad in [
            r#"{"type":"textEdit"}"#,
            r#"{"type":"pick","href":"http://a/","selector":"  ","rect":{"x":1,"y":2,"width":3,"height":4}}"#,
            r#"{"type":"pick","href":"http://a/","selector":"a","rect":{"x":1e9,"y":2,"width":3,"height":4}}"#,
            "not json",
        ] {
            assert_eq!(Message::parse(bad), None, "{bad}");
        }
        let huge = format!(
            r#"{{"type":"pick","href":"http://a/","selector":"{}","rect":{{"x":1,"y":2,"width":3,"height":4}}}}"#,
            "a".repeat(MAX_MESSAGE_BYTES)
        );
        assert_eq!(Message::parse(&huge), None);
    }

    #[test]
    fn cited_addresses_drop_credentials_queries_and_anchors() {
        assert_eq!(
            cite_url("http://user:secret@localhost:3000/pricing?token=abc#plans").as_deref(),
            Some("http://localhost:3000/pricing")
        );
        assert_eq!(
            cite_url("https://app.example.com/#/settings/billing?x=1").as_deref(),
            Some("https://app.example.com/#/settings/billing?x=1")
        );
        assert_eq!(
            cite_url("https://example.com/#!/inbox").as_deref(),
            Some("https://example.com/#!/inbox")
        );
        assert_eq!(cite_url("file:///etc/passwd"), None);
        assert_eq!(cite_url("about:blank"), None);
        assert_eq!(cite_url("not a url"), None);
    }

    #[test]
    fn quoted_text_is_one_short_line_that_cannot_split_the_bullet() {
        assert_eq!(quote_text("  Start\n\tfree   trial "), "Start free trial");
        assert_eq!(
            quote_text("Note: read “this” › now"),
            "Note:read \"this\" > now"
        );
        let long = quote_text(&"word ".repeat(40));
        assert_eq!(long.chars().count(), MAX_TEXT_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(quote_text("\u{7}\u{0}"), "");
    }

    #[test]
    fn a_pick_becomes_a_page_comment_that_round_trips() {
        let comment = comment_for(&pick(
            "http://localhost:5173/pricing?ref=nav",
            "main > section:nth-of-type(2) > a",
            "Start free trial: today",
        ))
        .unwrap();
        assert_eq!(comment.path, "http://localhost:5173/pricing");
        assert_eq!(
            comment.location(),
            "http://localhost:5173/pricing › main > section:nth-of-type(2) > a “Start free trial:today”"
        );
        let staged = ReviewComment {
            body: "Make it the primary button".into(),
            ..comment
        };
        let prompt = crate::comments::with_comments("", &[staged.clone()]);
        let (_, badge) = crate::comments::extract_badge(&prompt).unwrap();
        assert_eq!(badge.details[0].location.as_ref(), staged.location());
        assert_eq!(badge.details[0].body.as_ref(), "Make it the primary button");

        assert!(comment_for(&pick("about:blank", "#a", "")).is_none());
        let long = comment_for(&pick("http://a/", &"div > ".repeat(200), "")).unwrap();
        assert!(long.location().chars().count() < MAX_SELECTOR_CHARS + 20);
        assert_eq!(
            comment_for(&pick("http://localhost:3000/", "#a", "A"))
                .unwrap()
                .page_context(),
            None,
            "a pick without context has none"
        );
    }

    #[test]
    fn a_local_pick_carries_its_context_into_the_prompt() {
        let raw = r##"{"type":"pick","href":"http://localhost:5173/pricing?token=abc","selector":"#cta","tag":"a","text":"Buy","rect":{"x":1,"y":2,"width":3,"height":4},"html":"<a id=\"cta\" href=\"/buy\">Buy</a>","styles":"display: inline-block; color: rgb(255, 255, 255)","source":"src/Pricing.tsx:42","sourceAncestor":true}"##;
        let Some(Message::Pick(parsed)) = Message::parse(raw) else {
            panic!("pick with context did not parse");
        };
        assert!(parsed.source_ancestor);
        let comment = comment_for(&parsed).unwrap();
        let context = comment.page_context().expect("local pick has context");
        assert_eq!(context.html, r#"<a id="cta" href="/buy">Buy</a>"#);
        assert_eq!(
            context.source,
            "src/Pricing.tsx:42 (on an enclosing element)"
        );
        let prompt = crate::comments::with_comments(
            "",
            &[ReviewComment {
                body: "Make it the primary button".into(),
                ..comment
            }],
        );
        assert!(prompt.contains("    Source: src/Pricing.tsx:42 (on an enclosing element)"));
        assert!(prompt.contains(r#"      <a id="cta" href="/buy">Buy</a>"#));
        assert!(!prompt.contains("token"));
        let (_, badge) = crate::comments::extract_badge(&prompt).unwrap();
        assert_eq!(badge.details[0].body.as_ref(), "Make it the primary button");

        // The same pick on a site elsewhere cites only the element.
        let mut remote = parsed.clone();
        remote.href = "https://example.com/pricing".into();
        assert_eq!(comment_for(&remote).unwrap().page_context(), None);
    }
}
