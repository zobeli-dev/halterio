//! `show_image`: an agent puts pictures (a screenshot, a before and after,
//! a rendered plot) in its own chat, at that point of its reply. Offered only
//! to an agent Halterio launched in a chat.
//!
//! The files are read here, as the agent, and must be pictures by their
//! bytes, so a prompt-injected path can't turn `.env` into a chat part. The
//! engine checks them again (`PublishImage`) before storing anything.

use anyhow::Context as _;
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};

use halterio_proto::{
    SHOWN_IMAGE_MAX_BYTES as MAX_BYTES, SHOWN_IMAGE_MAX_PER_CALL as MAX_IMAGES,
    SHOWN_IMAGE_MAX_SIDE as MAX_SIDE,
};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const SHOW_IMAGE: &str = "show_image";

const DESCRIPTION: &str = "\
Show images in this chat, at this point of your reply: a screenshot of what you built or changed, \
a before and after, a photo, a plot or diagram you rendered to a file. Make or find the file with \
your own tools first (a screenshot command, a test's capture, a script's output), then pass its \
path. PNG, JPEG, GIF or WebP; each at most 10 MiB and 4096 pixels on a side (scale larger ones \
down first); up to 8 per call, shown in the order given. The reader sees them, so don't describe \
what they show again: say only what they don't. For a chart or table from data you have, \
show_visual is better.";

/// What the agent hears back.
const SHOWN: &str = "Shown to the reader in this chat. Don't describe the images again; say only \
what they don't show.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: SHOW_IMAGE,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "paths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": MAX_IMAGES,
                    "description": "Image files, absolute or relative to your working directory, in the order to show them."
                }
            },
            "required": ["paths"]
        }),
    }]
}

pub(crate) fn handles(name: &str) -> bool {
    name == SHOW_IMAGE
}

#[derive(Deserialize)]
struct Args {
    #[serde(default)]
    paths: Vec<String>,
    /// A single path, for a model that sends one.
    #[serde(default)]
    path: Option<String>,
}

/// One file, read and checked: what the engine is sent.
#[derive(Debug)]
pub(crate) struct Image {
    pub(crate) name: String,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) async fn call(halterio: &Halterio, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("show_image only works from an agent Halterio launched in a chat")?;
    let args: Args = serde_json::from_value(args).context("show_image's arguments are invalid")?;
    let paths: Vec<String> = args
        .paths
        .into_iter()
        .chain(args.path)
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .collect();
    anyhow::ensure!(
        !paths.is_empty(),
        "paths is empty: pass at least one image file"
    );
    anyhow::ensure!(
        paths.len() <= MAX_IMAGES,
        "show_image takes at most {MAX_IMAGES} images a call; call it again for the rest"
    );
    // Every file first, so a bad one shows nothing rather than half the set.
    let mut images = Vec::with_capacity(paths.len());
    for path in &paths {
        images.push(read_image(path).await.map_err(anyhow::Error::msg)?);
    }
    let mut shown = Vec::with_capacity(images.len());
    for image in images {
        let reply = halterio
            .call(
                halterio_rpc::methods::PUBLISH_IMAGE,
                json!({
                    "chatId": chat_id,
                    "name": image.name,
                    "data": base64::engine::general_purpose::STANDARD.encode(&image.bytes),
                }),
            )
            .await;
        match reply {
            Ok(reply) => shown.push(reply),
            // The engine checks again; if it refuses one after others went
            // in, say which ones the reader already has.
            Err(error) if !shown.is_empty() => anyhow::bail!(
                "{}: {error:#}. Already shown: {}.",
                image.name,
                shown
                    .iter()
                    .filter_map(|reply| reply.get("name").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Err(error) => return Err(error.context(image.name)),
        }
    }
    Ok(json!({ "images": shown, "message": SHOWN }))
}

/// Read one file and check it's a picture a reader can show. `Err` is text
/// for the model.
pub(crate) async fn read_image(path: &str) -> Result<Image, String> {
    use tokio::io::AsyncReadExt as _;
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|error| format!("Can't read {path}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{path} is not a file"));
    }
    let too_large = || {
        format!(
            "{path} is over {} MiB. Scale it down or save it as JPEG first.",
            MAX_BYTES / (1024 * 1024)
        )
    };
    if metadata.len() > MAX_BYTES as u64 {
        return Err(too_large());
    }
    // Bounded however the file changes (or lies about its size).
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await
        .map_err(|error| format!("Can't read {path}: {error}"))?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| format!("Can't read {path}: {error}"))?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    let (width, height) = picture_size(&bytes).ok_or_else(|| {
        format!(
            "{path} is not a PNG, JPEG, GIF or WebP image. Convert it to PNG first (for example \
             `sips -s format png in.heic --out out.png` on macOS, or ImageMagick's `magick`)."
        )
    })?;
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "{path} is {width}×{height} pixels; readers show at most {MAX_SIDE} on a side. Scale \
             it down first (for example `sips -Z 2048 in.png --out out.png` on macOS, or \
             `magick in.png -resize 2048x2048 out.png`)."
        ));
    }
    let name = std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    Ok(Image { name, bytes })
}

/// The pixel size of a PNG, JPEG, GIF or WebP, from its header; `None` for
/// anything else.
fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let picture = bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"));
    if !picture {
        return None;
    }
    let size = imagesize::blob_size(bytes).ok()?;
    let side = |n: usize| u32::try_from(n).ok().filter(|n| *n > 0);
    Some((side(size.width)?, side(size.height)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::halterio::Origin;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};
    use std::sync::{Arc, Mutex};

    /// A 2×1 PNG header, which is all a size read needs.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x01\x08\x06\0\0\0\0\0\0\0";

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut png = PNG.to_vec();
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        png
    }

    #[derive(Default)]
    struct Engine {
        calls: Mutex<Vec<Value>>,
        refuse_after: Option<usize>,
    }

    #[async_trait::async_trait]
    impl RpcService for Engine {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            assert_eq!(method, methods::PUBLISH_IMAGE);
            let mut calls = self.calls.lock().unwrap();
            if self.refuse_after == Some(calls.len()) {
                return Err(RpcError::BadParams("This chat has no running turn".into()));
            }
            calls.push(params.clone());
            Ok(RpcReply::Value(json!({
                "id": format!("img:{}", calls.len()), "name": params["name"],
            })))
        }
    }

    fn halterio(engine: Arc<Engine>, chat: Option<&str>) -> Halterio {
        Halterio::with_client(
            memory_client(engine),
            Origin {
                chat_id: chat.map(str::to_owned),
                device_id: Some("dev-local".into()),
            },
        )
    }

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> String {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn images_go_to_the_calling_chat_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let before = write(&dir, "before.png", PNG);
        let after = write(&dir, "after.png", &png_of(4096, 300));
        let engine = Arc::new(Engine::default());
        let shown = call(
            &halterio(engine.clone(), Some("chat-1")),
            json!({ "paths": [before, after] }),
        )
        .await
        .unwrap();
        assert_eq!(shown["images"][0]["name"], "before.png");
        assert_eq!(shown["images"][1]["name"], "after.png");
        assert_eq!(shown["message"], SHOWN);
        let calls = engine.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["chatId"], "chat-1");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(calls[0]["data"].as_str().unwrap())
                .unwrap(),
            PNG
        );
    }

    #[tokio::test]
    async fn one_bad_file_shows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let good = write(&dir, "good.png", PNG);
        let key = write(&dir, ".env", b"OPENAI_API_KEY=sk-secret\n");
        let huge = write(&dir, "huge.png", &png_of(5120, 2880));
        let engine = Arc::new(Engine::default());
        let halterio = halterio(engine.clone(), Some("chat-1"));
        let error = call(&halterio, json!({ "paths": [good, key] }))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("is not a PNG, JPEG, GIF or WebP"),
            "{error}"
        );
        assert!(!error.to_string().contains("sk-secret"), "{error}");
        let error = call(&halterio, json!({ "paths": [huge] }))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("5120×2880"), "{error}");
        let error = call(&halterio, json!({ "paths": [dir.path()] }))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("is not a file"), "{error}");
        assert!(call(&halterio, json!({ "paths": [] })).await.is_err());
        let nine: Vec<_> = (0..9).map(|_| good.clone()).collect();
        let error = call(&halterio, json!({ "paths": nine })).await.unwrap_err();
        assert!(error.to_string().contains("at most 8"), "{error}");
        assert!(engine.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refusal_part_way_says_what_was_shown() {
        let dir = tempfile::tempdir().unwrap();
        let one = write(&dir, "one.png", PNG);
        let two = write(&dir, "two.png", PNG);
        let engine = Arc::new(Engine {
            refuse_after: Some(1),
            ..Engine::default()
        });
        let error = call(
            &halterio(engine, Some("chat-1")),
            json!({ "paths": [one, two] }),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.starts_with("two.png: "), "{error}");
        assert!(error.ends_with("Already shown: one.png."), "{error}");
    }

    #[tokio::test]
    async fn a_single_path_works_and_outside_a_chat_nothing_does() {
        let dir = tempfile::tempdir().unwrap();
        let one = write(&dir, "one.png", PNG);
        let engine = Arc::new(Engine::default());
        let shown = call(
            &halterio(engine.clone(), Some("chat-1")),
            json!({ "path": one }),
        )
        .await
        .unwrap();
        assert_eq!(shown["images"][0]["name"], "one.png");
        let error = call(&halterio(engine, None), json!({ "paths": [one] }))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("launched in a chat"), "{error}");
    }

    #[test]
    fn only_pictures_have_a_size() {
        assert_eq!(picture_size(PNG), Some((2, 1)));
        assert_eq!(picture_size(&png_of(0, 1)), None);
        assert_eq!(
            picture_size(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            None
        );
        assert_eq!(picture_size(b"BM\0\0"), None);
    }
}
