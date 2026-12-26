//! The Request tab (IM46): send an HTTP request to the endpoint the agent
//! built and read the response, beside the session. Design:
//! docs/design/http-request-tab.md.
//!
//! - [`model`]: the request as typed, parsing, the response summary,
//!   redaction for "Add to chat", the per-session history (memory only).
//! - [`send`]: the client: from this computer, preview routes resolved to
//!   loopback, redirects shown and not followed, bodies cut at 1 MB.
//! - [`panel`]: the view.
//!
//! The shell hosts it as `RightSurface::Request` (`shell/request_pane.rs`).

pub mod model;
mod panel;
pub mod send;

pub use panel::{RequestPanel, RequestPanelEvent, ServerChoice, server_choices};
