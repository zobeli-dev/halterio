//! `hive_file` with file `purpose` (H6): what the bug is for.
//!
//! It isn't a file. The purpose is the bug's row's (`purpose` on
//! `hive:<chatId>`), so every device shows it under the name, and the engine
//! writes it into the guide (`LEAD.md`) before every run. Saving one sends
//! `Mutate setHivePurpose` to the engine this server belongs to (the bug's
//! host), as the digest's needs are published. Reading one reads the guide's
//! line ([`halterio_proto::hive::purpose_from_guide`]): this server has no
//! row reader, and the guide is rewritten from the row before every run.

use std::path::Path;

use serde_json::{Value, json};

use super::FileArgs;

/// Read what the bug is for, or replace it with `args.text`.
/// `bug` is the bug's id when the server speaks for one of its other
/// conversations (H13): the purpose is the bug's.
pub(in crate::tools) async fn call(
    halterio: &crate::Halterio,
    home: &Path,
    bug: Option<&str>,
    args: FileArgs,
) -> Result<Value, String> {
    let Some(text) = args.text.as_deref() else {
        let guide = std::fs::read_to_string(home.join("LEAD.md")).unwrap_or_default();
        return Ok(json!({ "purpose": halterio_proto::hive::purpose_from_guide(&guide) }));
    };
    let Some(purpose) = halterio_proto::hive::clean_purpose(text) else {
        return Err("Say what you are for in one sentence.".into());
    };
    let Some(chat_id) = bug
        .map(str::to_owned)
        .or_else(|| halterio.origin().chat_id.clone())
    else {
        return Err("Only a bug's own session can set what it is for.".into());
    };
    let mut result = json!({ "purpose": purpose });
    if let Err(error) = halterio
        .mutate(json!({ "op": "setHivePurpose", "chatId": chat_id, "purpose": purpose }))
        .await
    {
        // An engine older than H6 doesn't know the op: say it wasn't kept.
        tracing::warn!(error = %format!("{error:#}"), "couldn't save what the bug is for");
        result["published"] = json!(false);
    }
    Ok(result)
}
