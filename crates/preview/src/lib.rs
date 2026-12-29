//! Project-scoped HTTP discovery, stable local routing, and authenticated peers.
//! Computers paired over Direct Link are reached through [`link`] instead.
//! Application bytes use bounded multiplexed streams; edge signaling never
//! transports preview requests or response bodies.
pub mod catalog;
pub mod client;
pub mod discovery;
pub mod link;
pub mod login;
pub mod mux;
pub mod peer;
pub mod proxy;
pub mod signaling;

pub mod service;
pub use service::PreviewService;
