//! Halterio's text editing: the code editor in Files, the plain text inputs,
//! the Markdown task checkbox and the scrollbar they share.
//!
//! Adapted from `gpui-base` (longbridge/gpui-component, Apache-2.0), cut down
//! to what Halterio uses. The widgets are unstyled: colours, sizes and motion
//! come from the app (`crates/ui/src/files/editor_adapter.rs`).

mod accessibility;
mod actions;
mod auto_scroll;
mod checkbox;
mod history;
pub mod input;
mod scrollbar;
mod state_style;
mod styled;
mod text_boundary;
mod theme;

pub use auto_scroll::AutoScroll;
pub use checkbox::{
    Checkbox, CheckboxIndicator, CheckboxIndicatorStyles, CheckboxState, CheckboxStyles,
};
pub use history::{History, HistoryItem};
pub use scrollbar::{
    Scrollbar, ScrollbarAxis, ScrollbarHandle, ScrollbarMode, ScrollbarStyles, ScrollbarThumbStyle,
    ScrollbarTrackStyle,
};
pub use state_style::StateStyle;
pub use styled::RoleOverride;
pub(crate) use styled::StyledExt;
pub use theme::{ScrollbarTheme, Theme};

use gpui::App;

/// Installs the globals and key bindings the widgets need. Safe to call again.
pub fn init(cx: &mut App) {
    let _ = Theme::global_mut(cx);
    input::init(cx);
}
