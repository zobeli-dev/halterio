//! Continue on another computer (DAN-130,
//! docs/design/continue-on-another-computer.md): an idle session whose
//! commit is on origin goes on as a new session on another computer.
//!
//! [`source`] is what the session's own computer runs: whether it may go on
//! elsewhere, on which commit, and the conversation to take along.
//! [`target`] is what the other computer runs: the project with that commit,
//! then the new session. [`attempts`] is what the computer that runs it all
//! keeps (`crate::rpc`'s `chat_continuation`). [`carried`] knows the part of a transcript that
//! came along, for what reads it afterwards.

pub mod attempts;
pub(crate) mod carried;
mod checkout;
pub mod history;
pub mod source;
pub mod target;
#[cfg(test)]
mod test_git;
