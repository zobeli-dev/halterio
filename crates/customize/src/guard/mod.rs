//! The rules a customization is held to wherever it reaches past its
//! sandbox, shared by the engine (services) and the app (windows), so the
//! two can't drift apart:
//!
//! - [`path`]: file paths inside a customization's folder, before any join;
//! - [`commands`]: the programs a customization runs (`halterio.run`), and the
//!   one runner both sides use;
//! - [`net`]: where a customization's requests may go (`halterio.fetch`).

pub mod commands;
pub mod net;
pub mod path;
