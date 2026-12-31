//! An agent's dialogs over RPC (docs/design/agent-dialogs.md):
//! `OpenDialog` and `CloseDialog` from the agent's own MCP server, held to
//! its own chat, and `ResolveDialog` from the person. An agent never
//! resolves one: it would answer its own question in the person's name.

use super::*;
use crate::agent_dialogs::{AgentDialogs, Resolution};
use halterio_proto::dialogs::{Dialog, MAX_PICTURE_BYTES, MAX_PICTURES, Response};

pub(super) const THE_PERSON_S: &str = "Only the person can answer a dialog";
pub(super) const OWN_CHAT: &str = "An agent can only ask with a dialog in its own session";

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::OPEN_DIALOG | methods::CLOSE_DIALOG | methods::RESOLVE_DIALOG
    )
}

/// The agent's side: its chat is the one it runs in.
pub(super) fn is_agent_tool(method: &str) -> bool {
    matches!(method, methods::OPEN_DIALOG | methods::CLOSE_DIALOG)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenParams {
    chat_id: String,
    dialog: Dialog,
    /// The dialog's pictures; each `path` in it is an index here.
    #[serde(default)]
    images: Vec<ImageData>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageData {
    name: String,
    /// The image file, base64.
    data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloseParams {
    chat_id: String,
    /// Every open one when left out.
    #[serde(default)]
    dialog_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveParams {
    chat_id: String,
    dialog_id: String,
    #[serde(default)]
    response: Option<Response>,
    #[serde(default)]
    skip: bool,
}

/// The image each picture of `dialog` names, in order. A path that isn't an
/// index is refused: an agent can't make the app read a file of its choice.
fn picture_indexes(dialog: &Dialog, images: usize) -> Result<Vec<usize>, RpcError> {
    dialog
        .pictures()
        .map(|picture| {
            picture
                .path
                .parse::<usize>()
                .ok()
                .filter(|index| *index < images)
                .ok_or_else(|| {
                    RpcError::BadParams("A picture in the dialog has no image with it.".into())
                })
        })
        .collect()
}

impl EngineRpc {
    fn dialogs(&self) -> Result<&AgentDialogs, RpcError> {
        self.agent_dialogs
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Dialogs aren’t running here.".into()))
    }

    pub(super) async fn agent_dialogs(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let dialogs = self.dialogs()?;
        match method {
            methods::OPEN_DIALOG => self.open_dialog(dialogs, parse_params(params)?).await,
            methods::CLOSE_DIALOG => {
                let p: CloseParams = parse_params(params)?;
                let closed = dialogs
                    .withdraw(&p.chat_id, p.dialog_id.as_deref())
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "closed": closed }))
            }
            _ => {
                // Refused here too, whatever let the call through: this
                // speaks for the person.
                if halterio_rpc::caller() == halterio_rpc::Caller::Agent {
                    return Err(RpcError::Failed(THE_PERSON_S.into()));
                }
                let p: ResolveParams = parse_params(params)?;
                let resolution = match (p.response, p.skip) {
                    (Some(response), false) => Resolution::Answer(response),
                    (None, true) => Resolution::Skip,
                    _ => {
                        return Err(RpcError::BadParams("response or skip is required".into()));
                    }
                };
                dialogs
                    .resolve(&p.chat_id, &p.dialog_id, resolution)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
        }
    }

    async fn open_dialog(
        &self,
        dialogs: &AgentDialogs,
        p: OpenParams,
    ) -> Result<RpcReply, RpcError> {
        dialogs.may_ask(&p.chat_id).map_err(RpcError::Failed)?;
        let mut dialog = p.dialog.validate().map_err(RpcError::BadParams)?;
        if p.images.len() > MAX_PICTURES {
            return Err(RpcError::BadParams(format!(
                "A dialog has at most {MAX_PICTURES} pictures."
            )));
        }
        let indexes = picture_indexes(&dialog, p.images.len())?;
        let mut total = 0;
        let mut checked = Vec::with_capacity(p.images.len());
        for image in &p.images {
            let (bytes, _) = shown_images::check_image(&image.data)?;
            total += bytes.len();
            if total > MAX_PICTURE_BYTES {
                return Err(RpcError::BadParams(format!(
                    "The pictures are over {} MiB together. Scale them down or save them as JPEG first.",
                    MAX_PICTURE_BYTES / (1024 * 1024)
                )));
            }
            checked.push(bytes);
        }
        let uploads = self.uploads.clone();
        let paths = tokio::task::spawn_blocking(move || {
            let mut paths = Vec::with_capacity(checked.len());
            for bytes in checked {
                match uploads.store_shown_image(&format!("img:{}", crate::new_id()), &bytes) {
                    Ok((path, _)) => paths.push(path),
                    Err(error) => {
                        paths
                            .iter()
                            .for_each(|path| uploads.remove_shown_image(path));
                        return Err(error);
                    }
                }
            }
            Ok(paths)
        })
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?
        .map_err(|e| RpcError::Failed(e.to_string()))?;
        for (picture, index) in dialog.pictures_mut().into_iter().zip(indexes) {
            picture.path = paths[index].clone();
            picture.name = shown_images::display_name(&p.images[index].name);
        }
        match dialogs.ask(&p.chat_id, dialog) {
            Ok(id) => RpcReply::value(&serde_json::json!({ "dialogId": id })),
            Err(error) => {
                // A dialog that didn't open leaves no pictures on disk.
                for path in &paths {
                    self.uploads.remove_shown_image(path);
                }
                Err(RpcError::Failed(error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::dialogs::{Block, Picture};

    #[test]
    fn a_picture_names_one_of_the_images_sent_and_never_a_file() {
        let with = |path: &str| Dialog {
            title: "T".into(),
            blocks: vec![Block::Image {
                picture: Picture {
                    path: path.into(),
                    name: String::new(),
                },
                caption: None,
            }],
            approval: true,
        };
        assert_eq!(picture_indexes(&with("1"), 2).unwrap(), [1]);
        for bad in ["2", "", "-1", "/etc/passwd", "C:\\secret.png"] {
            assert!(picture_indexes(&with(bad), 2).is_err(), "{bad}");
        }
    }
}
