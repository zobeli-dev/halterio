//! What IM19 paints over the grid: scrollback search washes and the
//! underline of a link under the pointer.
//!
//! The panel decides what to show ([`Overlay`], in viewport rows and
//! columns); the paint element turns it into quads with the frame's cell
//! metrics ([`OverlayQuads`]). Both are plain data, so an idle terminal —
//! no find bar, no modifier held — pays for two empty vectors.

use gpui::{Bounds, Hsla, PaintQuad, Pixels, Point, fill, outline, point, px, size};

use super::search::RowSpan;
use crate::theme::Theme;

/// Spans to paint this frame, in viewport coordinates.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// Search matches on screen; the active one is outlined.
    pub matches: Vec<RowSpan>,
    /// The link under the pointer, one span per row it covers.
    pub link: Vec<RowSpan>,
}

impl Overlay {
    pub fn is_empty(&self) -> bool {
        self.matches.is_empty() && self.link.is_empty()
    }
}

/// [`Overlay`] as quads. Washes go under the glyphs (beside the selection
/// wash); outlines and underlines over them.
#[derive(Default)]
pub struct OverlayQuads {
    pub under: Vec<PaintQuad>,
    pub over: Vec<PaintQuad>,
}

/// The colors: Find in chat's washes for matches, so a match looks the same
/// in a session and in its terminal; the accent for a link underline.
fn colors(theme: &Theme) -> (Hsla, Hsla, Hsla, Hsla) {
    let (wash, active_wash, active_border) = crate::transcript::find::washes(theme);
    (wash, active_wash, active_border, theme.accent)
}

pub fn quads(
    overlay: &Overlay,
    origin: Point<Pixels>,
    cell_w: Pixels,
    line_h: Pixels,
    theme: &Theme,
) -> OverlayQuads {
    let mut out = OverlayQuads::default();
    if overlay.is_empty() {
        return out;
    }
    let (wash, active_wash, active_border, link) = colors(theme);
    let rect = |span: &RowSpan| {
        Bounds::new(
            point(
                origin.x + cell_w * span.cols.start as f32,
                origin.y + line_h * span.row as f32,
            ),
            size(cell_w * span.cols.len() as f32, line_h),
        )
    };
    for span in &overlay.matches {
        if span.cols.is_empty() {
            continue;
        }
        let bounds = rect(span);
        if span.active {
            out.under.push(fill(bounds, active_wash));
            out.over
                .push(outline(bounds, active_border, gpui::BorderStyle::Solid));
        } else {
            out.under.push(fill(bounds, wash));
        }
    }
    for span in &overlay.link {
        if span.cols.is_empty() {
            continue;
        }
        let bounds = rect(span);
        // Just under the baseline area: the bottom of the row, 1px thick.
        let y = bounds.bottom() - px(2.0);
        out.over.push(fill(
            Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0))),
            link,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_overlay_paints_nothing_and_spans_land_on_their_cells() {
        let theme = Theme::default();
        let origin = point(px(10.0), px(20.0));
        let none = quads(&Overlay::default(), origin, px(8.0), px(18.0), &theme);
        assert!(none.under.is_empty() && none.over.is_empty());

        let overlay = Overlay {
            matches: vec![
                RowSpan {
                    row: 1,
                    cols: 2..5,
                    active: false,
                },
                RowSpan {
                    row: 2,
                    cols: 0..1,
                    active: true,
                },
            ],
            link: vec![RowSpan {
                row: 0,
                cols: 3..6,
                active: false,
            }],
        };
        let painted = quads(&overlay, origin, px(8.0), px(18.0), &theme);
        assert_eq!(painted.under.len(), 2);
        // Active outline + link underline.
        assert_eq!(painted.over.len(), 2);
        assert_eq!(painted.under[0].bounds.origin, point(px(26.0), px(38.0)));
        assert_eq!(painted.under[0].bounds.size.width, px(24.0));
        let underline = &painted.over[1];
        assert_eq!(underline.bounds.origin, point(px(34.0), px(36.0)));
        assert_eq!(underline.bounds.size.height, px(1.0));
    }
}
