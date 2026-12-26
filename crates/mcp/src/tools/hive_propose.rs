//! A bug proposes another bug to the person (docs/design/hive.md §7).
//! Offered only to a bug's agent, like `hive_file`. The bug's own engine
//! stores the proposal as a card in this conversation
//! (`ProposeHiveBug`, `halterio_doc::hive_proposal`); the card opens the New
//! bug dialog filled in, and nothing is made until the person presses Create.

use futures::future::BoxFuture;
use halterio_doc::hive_proposal::Proposal;
use halterio_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolDef, Tools};

pub(super) const PROPOSE_TOOL: &str = "propose_bug";

const DESCRIPTION: &str = "Propose a new bug for the Hive to the person, when they would want a second long-lived lead for a separate area of work (not to split your own work: that is what your crew is for). Give its `name`, a one-line `purpose`, and the `projects` (ids from `list_projects`) or `githubRepos` it would work in. Halterio shows the person a card; nothing is made until they press Create. Tell them in your reply why you propose it.";

pub(super) const NOTE: &str =
    "Shown to the person as a card. Nothing is made until they press Create.";

pub(super) fn def() -> ToolDef {
    ToolDef {
        name: PROPOSE_TOOL,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "The new bug's name, 1 to 60 characters: what the person will call it." },
                "purpose": { "type": "string", "description": "What it is for, one line of at most 200 characters." },
                "species": {
                    "type": "string",
                    "enum": halterio_proto::hive::Species::ALL.map(|species| species.as_str()),
                    "description": "Its face. Leave it out and Halterio picks one no bug wears yet."
                },
                "projects": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": halterio_doc::hive_proposal::PROPOSAL_MAX_PICKS,
                    "description": "Project ids from `list_projects` it would work in."
                },
                "githubRepos": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": halterio_doc::hive_proposal::PROPOSAL_MAX_PICKS,
                    "description": "GitHub repositories (`owner/name`) it would work in that no project covers yet."
                }
            },
            "required": ["name"]
        }),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProposeArgs {
    name: String,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    species: Option<String>,
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    github_repos: Vec<String>,
}

/// The `ProposeHiveBug` params for `chat_id`'s proposal, checked here as the
/// engine checks them, so the agent hears a refusal without a round trip.
pub(super) fn params(chat_id: &str, args: ProposeArgs) -> Result<Value, String> {
    let proposal = Proposal::validate(
        &args.name,
        args.purpose.as_deref(),
        args.species.as_deref(),
        &args.projects,
        &args.github_repos,
    )?;
    let mut params = json!({
        "chatId": chat_id,
        "name": proposal.name,
        "spaceIds": proposal.space_ids,
        "githubRepos": proposal.github_repos,
    });
    if let Some(purpose) = proposal.purpose {
        params["purpose"] = purpose.into();
    }
    if let Some(species) = proposal.species {
        params["species"] = species.into();
    }
    Ok(params)
}

impl Tools {
    /// [`PROPOSE_TOOL`]. Boxed in a plain function so `Tools::call`'s frame
    /// holds one pointer, not this future (its tests run close to their
    /// stack).
    pub(super) fn propose_bug(&self, args: Value) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            let args: ProposeArgs = super::parse(args)?;
            let chat_id = self
                .halterio
                .origin()
                .chat_id
                .clone()
                .ok_or_else(|| "Only a bug in the Hive can propose another bug.".to_owned())?;
            let params = params(&chat_id, args)?;
            self.halterio
                .call(methods::PROPOSE_HIVE_BUG, params)
                .await
                .map_err(|error| {
                    // The engine's refusal is the message; the method name is noise.
                    let text = format!("{error:#}");
                    let prefix = format!("{}: ", methods::PROPOSE_HIVE_BUG);
                    text.strip_prefix(&prefix).unwrap_or(&text).to_owned()
                })?;
            Ok(json!({ "proposed": true, "note": NOTE }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> ProposeArgs {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn params_carry_the_checked_proposal() {
        let sent = params(
            "bug-1",
            args(json!({
                "name": " Release notes ",
                "purpose": "Writes the release notes\nevery Friday",
                "species": "moth",
                "projects": ["space-1", "space-1"],
                "githubRepos": ["acme/site"],
            })),
        )
        .unwrap();
        assert_eq!(
            sent,
            json!({
                "chatId": "bug-1",
                "name": "Release notes",
                "purpose": "Writes the release notes every Friday",
                "species": "moth",
                "spaceIds": ["space-1"],
                "githubRepos": ["acme/site"],
            })
        );
        let bare = params(
            "bug-1",
            args(json!({ "name": "Docs", "species": "unicorn" })),
        )
        .unwrap();
        assert_eq!(
            bare,
            json!({ "chatId": "bug-1", "name": "Docs", "spaceIds": [], "githubRepos": [] })
        );
        assert_eq!(
            params("bug-1", args(json!({ "name": "" }))).unwrap_err(),
            "A bug’s name is 1 to 60 characters."
        );
        assert!(
            params(
                "bug-1",
                args(json!({ "name": "Docs", "githubRepos": ["nope"] }))
            )
            .is_err()
        );
    }

    #[test]
    fn the_schema_lists_every_face() {
        let def = def();
        let faces = &def.input_schema["properties"]["species"]["enum"];
        assert_eq!(
            faces.as_array().unwrap().len(),
            halterio_proto::hive::Species::ALL.len()
        );
        assert_eq!(def.input_schema["required"], json!(["name"]));
    }
}
