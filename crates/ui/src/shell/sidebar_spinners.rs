//! The sidebar's working spinners, painted by a small view of their own.
//!
//! A spinner repaints on the 30 Hz pulse clock, and GPUI marks every ancestor
//! of a notified view dirty: drawn inside [`SidebarPane`], each tick rebuilt,
//! laid out and painted the whole sidebar for as long as any agent worked,
//! and a cached view nested inside the pane cannot help (a pane that
//! re-renders re-renders everything under it). Instead a working row lays
//! out an empty slot the spinner's size and records, while it paints, where
//! the spinner belongs: bounds, clip and the sidebar's scroll-edge fade.
//! [`SidebarSpinners`], painted right after the sidebar under the same
//! ancestors, draws the wings there; a tick notifies only it, and the
//! sidebar's cached scene stays as it is.
//!
//! Slots stay valid while the pane is reused: a cached pane has the same
//! bounds, clip and scroll offset it recorded them with. Every rebuild of the
//! pane clears them and its paint records them afresh, before this view
//! paints. Rows drawn elsewhere (the command palette, a row or section being
//! dragged in the deferred movement layer) keep the in-tree spinner.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy)]
struct Slot {
    bounds: gpui::Bounds<Pixels>,
    mask: gpui::ContentMask<Pixels>,
    fade: Option<gpui::EdgeFade>,
    tones: loaders::WingTones,
}

/// Where the sidebar's working spinners paint this frame.
#[derive(Clone, Default)]
pub(super) struct SpinnerSlots(Rc<RefCell<Vec<Slot>>>);

impl SpinnerSlots {
    /// Forget every slot: the sidebar is about to rebuild and record anew.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// An empty box the size of [`loaders::wing_spinner`] that records its
    /// slot when painted.
    pub(super) fn slot(&self, cell_px: f32, tones: loaders::WingTones) -> AnyElement {
        let slots = self.clone();
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                slots.0.borrow_mut().push(Slot {
                    bounds,
                    mask: window.content_mask(),
                    fade: crate::edge_fade::active_fade(window, cx),
                    tones,
                });
            },
        )
        .w(loaders::wing_glyph_size(cell_px).width)
        .h(loaders::wing_glyph_size(cell_px).height)
        .flex_none()
        .into_any_element()
    }
}

/// Paints the recorded spinners; see the module docs.
pub(super) struct SidebarSpinners {
    slots: SpinnerSlots,
}

impl SidebarSpinners {
    pub(super) fn new(slots: SpinnerSlots) -> Self {
        Self { slots }
    }
}

impl Render for SidebarSpinners {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slots = self.slots.clone();
        let view = cx.entity_id();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let slots = slots.0.borrow();
                if slots.is_empty() {
                    return;
                }
                // Keeps this view, not the sidebar, on the pulse clock while
                // a spinner shows.
                let beat = motion::wing_beat(view, cx);
                for slot in slots.iter() {
                    window.with_content_mask(Some(slot.mask), |window| {
                        window.with_edge_fade(slot.fade, |window| {
                            loaders::paint_wings(window, cx, slot.bounds, slot.tones, beat)
                        })
                    });
                }
            },
        )
        .absolute()
        .size_0()
    }
}

impl Shell {
    /// The working wings for a row. Sidebar rows hand the spinner to
    /// [`SidebarSpinners`]; rows drawn outside the sidebar pane keep their own.
    pub(super) fn working_spinner(
        &self,
        key: String,
        theme: &Theme,
        in_sidebar: bool,
        cx: &mut App,
    ) -> AnyElement {
        if in_sidebar {
            return self.spinner_slots.slot(2.0, theme.glyph.rows());
        }
        loaders::wing_spinner(key, 2.0, theme.glyph, self.sidebar_pane.entity_id(), cx)
            .into_any_element()
    }
}
