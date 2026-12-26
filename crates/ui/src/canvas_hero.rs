//! The new-session canvas glows (sidebar-redesign §3.9): the theme's two
//! soft glows behind the canvas. Paint only; the composer's layout never
//! sees them. Also the canvas heading (identity §8): the colour mark and
//! "What should your agents build?" above the composer.

use gpui::{
    AnyElement, BoxShadow, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    Styled, div, point, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;

const GLOW_SIZE: f32 = 520.0;
const GLOW_BLUR: f32 = 260.0;

/// One blurred disc. A transparent element still casts its shadow, which
/// is the soft falloff a radial gradient would give.
fn glow(color: gpui::Hsla) -> gpui::Div {
    div()
        .absolute()
        .size(px(GLOW_SIZE))
        .rounded_full()
        .shadow(vec![BoxShadow {
            color,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(GLOW_BLUR),
            spread_radius: px(GLOW_SIZE / 4.0),
            inset: false,
        }])
}

/// The theme's canvas glows (top right, bottom), or `None` for themes that
/// author none. `opacity` follows the canvas's own reveal.
pub fn glow_layer(theme: &Theme, opacity: f32) -> Option<AnyElement> {
    let (a, b) = (theme.shell.canvas_glow_a, theme.shell.canvas_glow_b);
    if (a.is_none() && b.is_none()) || opacity <= 0.0 {
        return None;
    }
    Some(
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .opacity(opacity)
            .children(a.map(|color| {
                glow(color)
                    .top(px(-GLOW_SIZE / 2.0))
                    .right(px(-GLOW_SIZE / 3.0))
            }))
            .children(b.map(|color| {
                glow(color)
                    .bottom(px(-GLOW_SIZE / 2.0))
                    .left(gpui::relative(0.5))
                    .ml(px(-GLOW_SIZE / 2.0))
            }))
            .into_any_element(),
    )
}

/// The new-session headline (identity §8).
pub const HEADLINE: &str = "What should your agents build?";
/// The colour mark's width above the headline.
pub const MARK_SIZE: f32 = 28.0;
/// Mark to headline.
pub const MARK_GAP: f32 = 14.0;
/// The headline's size, line height and weight (semibold).
pub const HEADLINE_SIZE: f32 = 22.0;
pub const HEADLINE_LINE: f32 = 28.0;
/// Headline to the top of the project and computer chips above the pill.
pub const HEADLINE_GAP: f32 = 18.0;
/// The chips' row sits this far above the composer's top edge.
pub const SELECTOR_CLEARANCE: f32 = 28.0;
/// The summary line: its distance below the composer's slot (which already
/// ends 16 px under the footer row), and its line height.
pub const SUMMARY_GAP: f32 = 0.0;
pub const SUMMARY_LINE: f32 = 22.0;

/// What of the heading fits: a short window drops the mark first, then the
/// headline, and never squeezes the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heading {
    pub mark: bool,
    pub headline: bool,
}

impl Heading {
    /// The heading's height above the composer's top edge (chips included).
    pub fn height(self) -> f32 {
        let headline = if self.headline {
            HEADLINE_LINE + HEADLINE_GAP
        } else {
            0.0
        };
        let mark = if self.mark && self.headline {
            // The bare mark is MARK_SIZE wide and a little less tall; the
            // light themes' tile is square. Reserve the square.
            MARK_SIZE + MARK_GAP
        } else {
            0.0
        };
        SELECTOR_CLEARANCE + headline + mark
    }

    /// The most of the heading that fits a canvas `available` px tall around
    /// a composer `composer` px tall, with `below` px of summary under it.
    pub fn fitting(available: f32, composer: f32, below: f32) -> Self {
        let full = Self {
            mark: true,
            headline: true,
        };
        let headline_only = Self {
            mark: false,
            headline: true,
        };
        [full, headline_only]
            .into_iter()
            .find(|heading| composer + heading.height() + below <= available)
            .unwrap_or(Self {
                mark: false,
                headline: false,
            })
    }
}

/// The colour mark and the headline, centred, ending `HEADLINE_GAP` above
/// the chips' row. `None` when nothing of it fits.
pub fn heading(theme: &Theme, heading: Heading) -> Option<AnyElement> {
    if !heading.headline {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .items_center()
            .debug_selector(|| "canvas-heading".into())
            .when(heading.mark, |el| {
                el.child(
                    div()
                        .size(px(MARK_SIZE))
                        .mb(px(MARK_GAP))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::brand_mark::brand_mark(MARK_SIZE, theme)),
                )
            })
            .child(
                div()
                    .h(px(HEADLINE_LINE))
                    .text_size(crate::typography::ui_rems(HEADLINE_SIZE))
                    .line_height(px(HEADLINE_LINE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .whitespace_nowrap()
                    .child(SharedString::from(HEADLINE)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Appearance;

    #[test]
    fn a_short_canvas_drops_the_mark_then_the_headline() {
        let composer = 180.0;
        let full = Heading::fitting(900.0, composer, SUMMARY_GAP + SUMMARY_LINE);
        assert!(full.mark && full.headline);
        let tight = composer + full.height() + SUMMARY_GAP + SUMMARY_LINE - 1.0;
        let heading = Heading::fitting(tight, composer, SUMMARY_GAP + SUMMARY_LINE);
        assert!(!heading.mark && heading.headline);
        let heading = Heading::fitting(composer + 40.0, composer, 0.0);
        assert!(!heading.mark && !heading.headline);
        assert_eq!(heading.height(), SELECTOR_CLEARANCE);
    }
    use halterio_theme::{AccentSelection, SurfacePreference};

    #[test]
    fn only_themes_with_glows_paint_them() {
        let graphite = Theme::for_selection(
            Appearance::Dark,
            "halterio-graphite",
            AccentSelection::ThemeDefault,
            SurfacePreference::ThemeDefault,
        );
        assert!(glow_layer(&graphite, 1.0).is_none());
        assert!(glow_layer(&Theme::for_appearance(Appearance::Dark), 1.0).is_some());
        let night = Theme::for_selection(
            Appearance::Dark,
            "halterio-night",
            AccentSelection::ThemeDefault,
            SurfacePreference::ThemeDefault,
        );
        assert!(glow_layer(&night, 1.0).is_some());
        assert!(glow_layer(&night, 0.0).is_none());
    }
}
