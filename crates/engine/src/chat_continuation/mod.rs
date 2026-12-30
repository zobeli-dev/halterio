//! Continue on another computer (DAN-130,
//! docs/design/continue-on-another-computer.md): an idle session whose
//! commit is on origin goes on as a new session on another computer.
//!
//! [`source`] is what the session's own computer runs: whether it may go on
//! elsewhere, on which commit, and the conversation to take along.

mod checkout;
pub mod history;
pub mod source;
#[cfg(test)]
mod test_git;
