//! `ListModels {harness, force?, revalidate?, account?, project?, detail?}` (DAN-119).
//!
//! What an agent offers depends on the account it runs on, so the list is
//! the one of the account a session would run on: `account` is the session's
//! pick, `project` its project's key, resolved on the host like a run's.
//! Without them, or for an agent with one login per device, it is the
//! account in use. The reply is a bare `[Model]`; with `detail` it is a
//! [`ModelList`]. A host that knows none of these fields lists its own login
//! and still answers with the bare array, so a client reads
//! [`ModelListReply`].
//!
//! The host reuses a list it got in the last half hour without asking the
//! agent (DAN-152). `force` asks anyway: somebody pressed refresh.
//! `revalidate` waits for a new list only when the one the host has is
//! older: somebody opened the picker. A host that doesn't know it answers
//! with the older list and renews it for the next time.

use serde::{Deserialize, Serialize};

use crate::Model;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelList {
    pub models: Vec<Model>,
    /// The account the list is for ([`crate::AgentAccount::id`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The agent couldn't be asked, now or before: these are the models it
    /// usually has, not what this account is known to offer.
    #[serde(default)]
    pub fallback: bool,
}

/// Either shape of the reply.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ModelListReply {
    Detailed(ModelList),
    /// An older host: whose list it is isn't known.
    Plain(Vec<Model>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_reads_a_new_host_and_an_old_one() {
        let model = serde_json::json!({"id": "m", "label": "M"});
        let old: ModelListReply = serde_json::from_value(serde_json::json!([model])).unwrap();
        assert!(matches!(old, ModelListReply::Plain(models) if models[0].id == "m"));
        let new: ModelListReply =
            serde_json::from_value(serde_json::json!({"models": [model], "account": "a"})).unwrap();
        let ModelListReply::Detailed(list) = new else {
            panic!("a detailed reply");
        };
        assert_eq!(list.account.as_deref(), Some("a"));
        assert!(!list.fallback);
    }
}
