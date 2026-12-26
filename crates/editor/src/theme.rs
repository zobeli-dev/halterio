// Adapted from gpui-base (Apache-2.0, see LICENSE-APACHE); changed by Halterio.
use gpui::{App, Global};

use crate::{ScrollbarMode, ScrollbarStyles};

/// Defaults the app sets once for every widget here.
#[derive(Clone, Default)]
pub struct Theme {
    pub scrollbar: ScrollbarTheme,
}

impl Global for Theme {}

impl Theme {
    pub fn global(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn global_mut(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }
}

/// Access to the active theme through an application context.
pub(crate) trait ActiveTheme {
    fn theme(&self) -> Theme;
}

impl ActiveTheme for App {
    #[inline(always)]
    fn theme(&self) -> Theme {
        Theme::global(self)
    }
}

/// Defaults used by [`crate::Scrollbar`].
#[derive(Clone, Default)]
pub struct ScrollbarTheme {
    pub mode: ScrollbarMode,
    pub styles: ScrollbarStyles,
}
