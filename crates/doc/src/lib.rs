//! halterio-doc — session & workspace Loro doc schemas and the typed mirror layer.
//!
//! Port of halterio's `packages/session-doc`. The schema SHAPE (container names, part maps with
//! LoroText bodies, command entries) is kept identical to the TS implementation so the edge's
//! tail materializer and any TS peer remain compatible.
//!
//! Load-bearing invariant (measured in halterio, `oplog-shape.test.ts`): message parts are a
//! LoroList of part maps whose text bodies live in **LoroText** — streaming appends RLE-merge at
//! ~1.03x oplog overhead, whereas rewriting whole part values costs ~125x.

pub mod commands;
pub mod constants;
// Dialogs an agent asks the person with (docs/design/agent-dialogs.md).
pub mod dialog;
pub mod fork;
pub mod handoff;
// A bug proposes another bug (docs/design/hive.md §7).
pub mod hive_proposal;
pub mod known_parts;
pub mod parts;
pub mod prompt_suggestion;
pub mod queue;
pub mod rebuild;
pub mod registry;
pub mod schema;
pub mod send_later;
pub mod side_result;
pub mod transcript_delta;
pub mod voice;
pub mod waiting;
pub mod workspace;

pub use commands::*;
pub use constants::*;
pub use fork::*;
pub use handoff::*;
pub use parts::*;
pub use prompt_suggestion::*;
pub use queue::*;
pub use rebuild::*;
pub use registry::*;
pub use schema::*;
pub use send_later::*;
pub use side_result::*;
pub use transcript_delta::*;
pub use waiting::*;
pub use workspace::*;
