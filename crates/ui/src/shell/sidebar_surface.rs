//! The sidebar column's surface (sidebar-redesign §3.1): its tone behind the
//! whole column, painted from the theme's shell roles.

use super::*;

impl Shell {
    /// The sidebar column's tone, spanning the FULL window height (under the
    /// traffic lights, through the titlebar, down to the bottom edge), with a
    /// hairline on its right edge so the column reads as its own surface.
    /// The tone carries the window's left corners when the CSD window floats
    /// — with one caveat: a corner radius is clamped to the element's own
    /// size, and the COLLAPSED sidebar is a ~1px border sliver (the grab
    /// affordance). macOS trims that hairline with the window server's native
    /// corner clip; we reproduce the same trim by insetting the sliver
    /// vertically to where the curve begins, so its tips never float over the
    /// transparent corner cutouts.
    ///
    /// Themes that author a sidebar paint their gradient (thinned to the glass
    /// alpha under frost so the blur still reads); the rest keep the
    /// inherited light wash.
    pub(super) fn sidebar_tone(
        width: f32,
        theme: &Theme,
        window: &Window,
    ) -> gpui::Div {
        let window_corner = Self::window_corner_radius(window);
        let shell = theme.shell;
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(width))
            .when(window_corner > 0.0, |el| {
                if width >= 2.0 * window_corner {
                    el.rounded_tl(px(window_corner))
                        .rounded_bl(px(window_corner))
                } else {
                    el.top(px(window_corner)).bottom(px(window_corner))
                }
            })
            .map(|el| {
                if shell.authored_sidebar {
                    let alpha = if theme.is_glass() { theme.glass().a } else { 1.0 };
                    let top = shell.sidebar_top;
                    let bottom = shell.sidebar_bottom;
                    el.bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(top.opacity(top.a * alpha), 0.0),
                        gpui::linear_color_stop(bottom.opacity(bottom.a * alpha), 1.0),
                    ))
                } else {
                    el.bg(crate::theme::wash(0.05))
                }
            })
            .border_r_1()
            .border_color(theme.border)
    }
}
