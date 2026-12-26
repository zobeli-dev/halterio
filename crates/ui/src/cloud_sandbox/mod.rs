//! Cloud sandboxes in the desktop app (docs/design/cloud-sandboxes.md §10):
//! the short-lived Cloud machine a session's agent runs builds, tests and
//! servers on, while the agent itself stays where it is.
//!
//! - [`model`]: the words and the matching, pure and tested without a window.
//! - [`output`]: a run's output as lines, colour codes stripped, capped.
//! - [`line`]: the one line above the composer of a session with a sandbox.
//! - [`panel`]: the Sandbox surface in a session's side pane.
//! - [`page`]: the Cloud page, everything that runs in the cloud in one place.
//!
//! The transcript's command card for `sandbox_run` is in `transcript.rs`
//! (it matches calls to runs with [`model::match_calls`]); Settings → Cloud's
//! Sandboxes card is in `settings/cloud/sandboxes.rs`.

pub mod line;
pub mod model;
pub mod output;
pub mod page;
pub mod panel;

use halterio_proto::cloud_sandbox::SessionSandbox;

use crate::state::AppState;

impl AppState {
    /// The synced sandbox record of `chat_id`, if its session has one. A
    /// deleted sandbox's record stays a day (`state: deleted`, with the
    /// host's words): the line and the pane say so, and its runs stay
    /// readable while the host keeps them.
    pub fn cloud_sandbox(&self, chat_id: &str) -> Option<&SessionSandbox> {
        self.sidebar_preferences
            .cloud_sandboxes
            .iter()
            .find(|record| record.session_id == chat_id)
    }
}
