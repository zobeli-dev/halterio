//! An agent's HTML page, drawn from a sandboxed web view
//! (docs/design/inline-html.md). [`PageRenderer`] turns a page into a
//! picture, and [`crate::design::DesignView::for_page`] is the same view live.
//! The page is hostile: the sandbox is `design::model::ViewPolicy::Page` and
//! the native hosts behind it (§4.6, §5). Nothing here is reached on a
//! platform that hasn't passed `html-page-fixture`'s leak test.

mod renderer;
mod theme;

pub use renderer::{PageRenderer, RenderError, RenderRequest, RenderedPage};
pub use theme::PageTheme;

#[cfg(feature = "html-page-fixture")]
pub use renderer::fixture_last_web_process;
