//! Customizations: what an agent can add to Halterio's window on this
//! computer (docs/customizations.md). A customization is a folder in
//! `~/.halterio/customizations/<id>/`:
//!
//! - `halterio-customization.json` ([`manifest`]): its id, name and the
//!   capabilities it asks for;
//! - `init.luau` ([`window`]): views it places in the window's [`slots`]
//!   (beside Halterio's own, or in their place where a slot offers it),
//!   run in a sandbox in the app;
//! - pictures ([`pictures`]) its views show with `ui.image`;
//! - `service.luau` ([`service`]), optional: its headless half, run by the
//!   engine, the only part that may run programs or reach the network, and
//!   only once the person allowed it.
//!
//! What a customization can depend on is the API in [`api`], held stable
//! across Halterio's updates.
//!
//! Customizations aren't shared: there's no package, signature or store.
//! [`guard`] holds the rules for what reaches past the sandbox.

pub mod api;
pub mod guard;
pub mod luajson;
pub mod manifest;
pub mod pictures;
pub mod service;
pub mod slots;
pub mod window;

pub use manifest::{Capabilities, Capability, Checked, MANIFEST_FILE, Manifest};
pub use slots::{Element, Slot};

/// Where customizations live, under the data dir.
pub const DIR_NAME: &str = "customizations";
