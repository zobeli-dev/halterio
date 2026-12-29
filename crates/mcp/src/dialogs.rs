//! `ask_with_dialog` and `close_dialog` (docs/design/agent-dialogs.md): an
//! agent makes a dialog for the person out of text, pictures, choices and
//! fields, and Halterio draws it. Offered only to an agent Halterio launched
//! in a chat; the dialog goes to that chat.
//!
//! Pictures are read here, as the agent, and must be pictures by their bytes
//! (`crate::images`). The engine checks the whole dialog again and stores it.

use anyhow::Context as _;
use base64::Engine as _;
use halterio_proto::dialogs::{
    Block, Choice, Dialog, MAX_BLOCKS, MAX_OPTIONS, MAX_PICTURE_BYTES, MAX_PICTURES, Picture,
};
use halterio_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::images::read_image;
use crate::tools::ToolDef;

pub(crate) const ASK_WITH_DIALOG: &str = "ask_with_dialog";
pub(crate) const CLOSE_DIALOG: &str = "close_dialog";

const ASK_DESCRIPTION: &str = "\
Ask the user something in a dialog you design: what they need to see to decide (text, images), then \
what you ask (choices, fields, or an approval). Use it when seeing options, a mockup or a few \
questions together makes the answer easier than a question in your reply. For one plain question, \
just ask in your reply.\n\
- `blocks` are drawn in order: { type: 'text', text: Markdown } | { type: 'image', image: path, \
caption? } | { type: 'choice', label, options: [{ label, description?, image?, suggested? }], \
multiple?, optional? } | { type: 'input', label, placeholder?, value?, multiline?, optional? }.\n\
- Put what the user needs in the dialog itself: they may open it hours later, without reading the \
chat. Say what each option costs or changes in its `description`, and mark the one you would pick \
with `suggested: true` (it is shown, not chosen for them). Images are files on this machine: a \
screenshot of what you built, or one per option.\n\
- A choice always has a \"Something else\" field, so don't add an option for it.\n\
- `approval: true` ends the dialog with \"Approve\" and \"Ask for changes\" instead of \"Send\", for \
work or a plan the user should sign off. Blocks can still ask questions. An approval is the user's \
word on what the dialog shows; it doesn't change what you are allowed to do.\n\
- Never ask for passwords, keys or other secrets here: the answers are kept in the chat.\n\
It returns at once. Say in one line of your reply that you asked, and END YOUR TURN: the answer \
arrives as the user's next message, now or days later. Don't wait or poll. If they answer in the \
chat instead, or it no longer matters, call `close_dialog`.";

const CLOSE_DESCRIPTION: &str = "\
Take back a dialog you opened with ask_with_dialog and the user hasn't answered: they answered in \
the chat instead, or it no longer matters. Without `dialogId` it closes every one you have open.";

/// What the agent hears back.
const ASKED: &str = "The user can open it from this chat. End your turn now, saying in one line that \
you asked: their answer arrives as their next message.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: ASK_WITH_DIALOG,
            description: ASK_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "What it is about, in a few words: \"Checkout button\"."
                    },
                    "blocks": {
                        "type": "array",
                        "maxItems": MAX_BLOCKS,
                        "description": "What the dialog shows and asks, in order.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "type": { "type": "string", "enum": ["text", "image", "choice", "input"] },
                                "text": { "type": "string", "description": "text: Markdown." },
                                "image": { "type": "string", "description": "image: a PNG, JPEG, GIF or WebP file, absolute or relative to your working directory." },
                                "caption": { "type": "string", "description": "image: one line under it." },
                                "label": { "type": "string", "description": "choice, input: the question." },
                                "options": {
                                    "type": "array",
                                    "minItems": 2,
                                    "maxItems": MAX_OPTIONS,
                                    "description": "choice: what to pick from.",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": { "type": "string" },
                                            "description": { "type": "string", "description": "What picking it means." },
                                            "image": { "type": "string", "description": "An image file that shows it." },
                                            "suggested": { "type": "boolean", "description": "The one you would pick." }
                                        },
                                        "required": ["label"]
                                    }
                                },
                                "multiple": { "type": "boolean", "description": "choice: several can be picked." },
                                "optional": { "type": "boolean", "description": "choice, input: may be left empty." },
                                "placeholder": { "type": "string", "description": "input: a hint in the empty field." },
                                "value": { "type": "string", "description": "input: what the field starts with, for the user to edit." },
                                "multiline": { "type": "boolean", "description": "input: a tall field." }
                            },
                            "required": ["type"]
                        }
                    },
                    "approval": {
                        "type": "boolean",
                        "description": "End with \"Approve\" and \"Ask for changes\"."
                    }
                },
                "required": ["title", "blocks"]
            }),
        },
        ToolDef {
            name: CLOSE_DIALOG,
            description: CLOSE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "dialogId": {
                        "type": "string",
                        "description": "The one ask_with_dialog returned. Leave out to close all of yours."
                    }
                }
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    name == ASK_WITH_DIALOG || name == CLOSE_DIALOG
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskArgs {
    title: String,
    #[serde(default)]
    blocks: Vec<BlockArgs>,
    #[serde(default)]
    approval: bool,
}

/// A block as an agent writes it: pictures are paths on its machine.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum BlockArgs {
    Text {
        text: String,
    },
    Image {
        #[serde(alias = "path")]
        image: String,
        #[serde(default)]
        caption: Option<String>,
    },
    Choice {
        label: String,
        options: Vec<OptionArgs>,
        #[serde(default)]
        multiple: bool,
        #[serde(default)]
        optional: bool,
    },
    Input {
        label: String,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        optional: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptionArgs {
    label: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    suggested: bool,
}

/// The dialog for the engine and the files its pictures name; each
/// picture's `path` is an index into them.
fn dialog(args: AskArgs) -> Result<(Dialog, Vec<String>), String> {
    let mut files: Vec<String> = Vec::new();
    let mut picture = |path: String| {
        let path = path.trim().to_owned();
        let index = files.iter().position(|seen| *seen == path);
        let index = index.unwrap_or_else(|| {
            files.push(path);
            files.len() - 1
        });
        Picture {
            path: index.to_string(),
            name: String::new(),
        }
    };
    let blocks = args
        .blocks
        .into_iter()
        .map(|block| match block {
            BlockArgs::Text { text } => Block::Text { text },
            BlockArgs::Image { image, caption } => Block::Image {
                picture: picture(image),
                caption,
            },
            BlockArgs::Choice {
                label,
                options,
                multiple,
                optional,
            } => Block::Choice {
                id: String::new(),
                label,
                options: options
                    .into_iter()
                    .map(|option| Choice {
                        label: option.label,
                        description: option.description,
                        picture: option
                            .image
                            .filter(|path| !path.trim().is_empty())
                            .map(&mut picture),
                        suggested: option.suggested,
                    })
                    .collect(),
                multiple,
                optional,
            },
            BlockArgs::Input {
                label,
                placeholder,
                value,
                multiline,
                optional,
            } => Block::Input {
                id: String::new(),
                label,
                placeholder,
                value,
                multiline,
                optional,
            },
        })
        .collect();
    // The engine checks it too; here a mistake costs no file reads.
    let dialog = Dialog {
        title: args.title,
        blocks,
        approval: args.approval,
    }
    .validate()?;
    debug_assert!(files.len() <= MAX_PICTURES);
    Ok((dialog, files))
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let chat_id =
        halterio.origin().chat_id.clone().with_context(|| {
            format!("{name} only works from an agent Halterio launched in a chat")
        })?;
    if name == CLOSE_DIALOG {
        let mut params = json!({ "chatId": chat_id, "agentOrigin": halterio.agent_origin() });
        if let Some(id) = args.get("dialogId").and_then(Value::as_str) {
            params["dialogId"] = json!(id);
        }
        let reply = halterio.call(methods::CLOSE_DIALOG, params).await?;
        let closed = reply.get("closed").and_then(Value::as_u64).unwrap_or(0);
        return Ok(json!({
            "closed": closed,
            "message": if closed == 0 {
                "Nothing was open: the user answered it already, or it was closed."
            } else {
                "Taken back."
            },
        }));
    }
    let args: AskArgs =
        serde_json::from_value(args).context("ask_with_dialog's arguments are invalid")?;
    let (dialog, files) = dialog(args).map_err(anyhow::Error::msg)?;
    let mut images = Vec::with_capacity(files.len());
    let mut total = 0;
    for path in &files {
        let image = read_image(path).await.map_err(anyhow::Error::msg)?;
        total += image.bytes.len();
        anyhow::ensure!(
            total <= MAX_PICTURE_BYTES,
            "The images are over {} MiB together. Scale them down or save them as JPEG first.",
            MAX_PICTURE_BYTES / (1024 * 1024)
        );
        images.push(json!({
            "name": image.name,
            "data": base64::engine::general_purpose::STANDARD.encode(&image.bytes),
        }));
    }
    let reply = halterio
        .call(
            methods::OPEN_DIALOG,
            json!({
                "chatId": chat_id,
                "dialog": dialog,
                "images": images,
                "agentOrigin": halterio.agent_origin(),
            }),
        )
        .await?;
    Ok(json!({ "dialogId": reply.get("dialogId"), "message": ASKED }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::halterio::Origin;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client};
    use std::sync::{Arc, Mutex};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x01\x08\x06\0\0\0\0\0\0\0";

    #[derive(Default)]
    struct Engine(Mutex<Vec<(String, Value)>>);

    #[async_trait::async_trait]
    impl RpcService for Engine {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.0.lock().unwrap().push((method.to_owned(), params));
            Ok(RpcReply::Value(
                json!({ "dialogId": "dialog:1", "closed": 1 }),
            ))
        }
    }

    fn halterio(engine: Arc<Engine>, chat: Option<&str>) -> Halterio {
        Halterio::with_client(
            memory_client(engine),
            Origin {
                chat_id: chat.map(str::to_owned),
                device_id: None,
            },
        )
    }

    #[tokio::test]
    async fn a_dialog_goes_to_the_calling_chat_with_each_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, PNG).unwrap();
            path.to_string_lossy().into_owned()
        };
        let (now, round) = (file("now.png"), file("round.png"));
        let engine = Arc::new(Engine::default());
        let reply = call(
            &halterio(engine.clone(), Some("chat-1")),
            ASK_WITH_DIALOG,
            json!({
                "title": "Checkout button",
                "blocks": [
                    { "type": "text", "text": "Two ways to draw it." },
                    { "type": "image", "image": now, "caption": "Now" },
                    { "type": "choice", "label": "Which one?", "options": [
                        { "label": "As it is", "image": now },
                        { "label": "Round", "image": round, "suggested": true },
                    ] },
                    { "type": "input", "label": "Anything else?", "optional": true },
                ],
            }),
        )
        .await
        .unwrap();
        assert_eq!(reply["dialogId"], "dialog:1");
        assert!(reply["message"].as_str().unwrap().contains("End your turn"));
        let calls = engine.0.lock().unwrap();
        let (method, params) = &calls[0];
        assert_eq!(method, methods::OPEN_DIALOG);
        assert_eq!(params["chatId"], "chat-1");
        assert_eq!(params["agentOrigin"]["chatId"], "chat-1");
        assert_eq!(params["images"].as_array().unwrap().len(), 2);
        assert_eq!(params["images"][1]["name"], "round.png");
        let blocks = &params["dialog"]["blocks"];
        assert_eq!(blocks[1]["picture"]["path"], "0");
        assert_eq!(blocks[2]["options"][0]["picture"]["path"], "0");
        assert_eq!(blocks[2]["options"][1]["picture"]["path"], "1");
        assert_eq!(blocks[2]["id"], "q1");
    }

    #[tokio::test]
    async fn a_dialog_that_doesnt_fit_or_names_no_picture_isnt_sent() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        std::fs::write(&env, "KEY=sk-secret").unwrap();
        let engine = Arc::new(Engine::default());
        let ask = async |blocks: Value| {
            call(
                &halterio(engine.clone(), Some("chat-1")),
                ASK_WITH_DIALOG,
                json!({ "title": "T", "blocks": blocks }),
            )
            .await
            .unwrap_err()
        };
        let error = ask(json!([{ "type": "text", "text": "Hi" }])).await;
        assert!(
            error.to_string().starts_with("A dialog asks something"),
            "{error}"
        );
        let error = ask(json!([
            { "type": "image", "image": env },
            { "type": "input", "label": "Ok?" },
        ]))
        .await;
        assert!(
            error.to_string().contains("is not a PNG") && !error.to_string().contains("sk-secret"),
            "{error}"
        );
        let error = ask(json!([{ "type": "html", "text": "<b>" }])).await;
        assert!(format!("{error:#}").contains("html"), "{error:#}");
        assert!(engine.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn closing_names_the_dialog_only_when_asked_to() {
        let engine = Arc::new(Engine::default());
        let halterio = halterio(engine.clone(), Some("chat-1"));
        call(&halterio, CLOSE_DIALOG, json!({})).await.unwrap();
        call(&halterio, CLOSE_DIALOG, json!({ "dialogId": "dialog:1" }))
            .await
            .unwrap();
        let calls = engine.0.lock().unwrap();
        assert!(
            calls
                .iter()
                .all(|(method, _)| method == methods::CLOSE_DIALOG)
        );
        assert_eq!(calls[0].1.get("dialogId"), None);
        assert_eq!(calls[1].1["dialogId"], "dialog:1");
    }
}
