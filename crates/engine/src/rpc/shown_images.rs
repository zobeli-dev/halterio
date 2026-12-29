//! `PublishImage`: an agent's `show_image` call puts a picture in its own chat.
//! Local only, like `PublishVisual`: not in `forwardable`, and the remote
//! policy holds it to this device. The MCP server reads the file (it runs as
//! the agent); the engine checks the bytes are a picture a reader can show,
//! stores them in the uploads folder and adds them to the live turn as the
//! same image part a Codex-generated image becomes, so every app that draws
//! those draws this.

use super::*;
use halterio_proto::{SHOWN_IMAGE_MAX_BYTES, SHOWN_IMAGE_MAX_NAME_CHARS, SHOWN_IMAGE_MAX_SIDE};

const NO_TURN: &str =
    "This chat has no running turn on this device; show_image only works from inside a turn.";

pub(super) fn handles(method: &str) -> bool {
    method == methods::PUBLISH_IMAGE
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishImageParams {
    chat_id: String,
    name: String,
    /// The image file, base64.
    data: String,
}

/// The name a reader sees: the file's name, trimmed and bounded.
pub(super) fn display_name(name: &str) -> String {
    let name = name.trim();
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(SHOWN_IMAGE_MAX_NAME_CHARS)
        .collect();
    if name.is_empty() {
        "image".into()
    } else {
        name
    }
}

/// Decode and check an image: a PNG, JPEG, GIF or WebP no larger than a
/// reader can show. Returns its bytes and pixel size. `Err` is for the agent.
pub(super) fn check_image(data: &str) -> Result<(Vec<u8>, (u32, u32)), RpcError> {
    if data.len() > SHOWN_IMAGE_MAX_BYTES.div_ceil(3) * 4 + 4 {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|_| RpcError::BadParams("data is not base64".into()))?;
    if bytes.is_empty() {
        return Err(RpcError::BadParams("The image is empty.".into()));
    }
    if bytes.len() > SHOWN_IMAGE_MAX_BYTES {
        return Err(too_large());
    }
    let size = imagesize::blob_size(&bytes).map_err(|_| {
        RpcError::BadParams(
            "Not a PNG, JPEG, GIF or WebP image. Convert it to PNG first (for example \
             `sips -s format png in.heic --out out.png` on macOS, or ImageMagick's `magick`)."
                .into(),
        )
    })?;
    let (width, height) = (size.width as u64, size.height as u64);
    if width == 0 || height == 0 {
        return Err(RpcError::BadParams("The image has no pixels.".into()));
    }
    let max = u64::from(SHOWN_IMAGE_MAX_SIDE);
    if width > max || height > max {
        return Err(RpcError::BadParams(format!(
            "The image is {width}×{height} pixels; readers show at most {max} on a side. Scale \
             it down first (for example `sips -Z 2048 in.png --out out.png` on macOS, or \
             `magick in.png -resize 2048x2048 out.png`)."
        )));
    }
    Ok((bytes, (width as u32, height as u32)))
}

fn too_large() -> RpcError {
    RpcError::BadParams(format!(
        "The image is over {} MiB. Scale it down or save it as JPEG first.",
        SHOWN_IMAGE_MAX_BYTES / (1024 * 1024)
    ))
}

/// Store an image and hand its event to `inject`. An image that doesn't
/// reach a turn doesn't stay on disk.
async fn show_image(
    uploads: Uploads,
    name: String,
    bytes: Vec<u8>,
    inject: impl FnOnce(AgentEvent) -> bool,
) -> Result<(String, &'static str), RpcError> {
    let id = format!("img:{}", crate::new_id());
    let writer = uploads.clone();
    let stored = id.clone();
    let (path, mime) =
        tokio::task::spawn_blocking(move || writer.store_shown_image(&stored, &bytes))
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .map_err(|e| RpcError::BadParams(e.to_string()))?;
    let event = AgentEvent::GeneratedImage {
        id: id.clone(),
        path: path.clone(),
        name,
        mime_type: mime.into(),
    };
    if !inject(event) {
        uploads.remove_shown_image(&path);
        return Err(RpcError::BadParams(NO_TURN.into()));
    }
    Ok((id, mime))
}

impl EngineRpc {
    pub(super) async fn shown_images(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if method != methods::PUBLISH_IMAGE {
            return Err(RpcError::UnknownMethod(method.to_string()));
        }
        let p: PublishImageParams = parse_params(params)?;
        // Before decoding anything. A session parked between turns still
        // has a run, but its loop drops the event: the agent would hear
        // "shown" and nobody would see the image.
        if !(self.sessions.has_run(&p.chat_id) && self.sessions.turn_in_flight(&p.chat_id)) {
            return Err(RpcError::BadParams(NO_TURN.into()));
        }
        let name = display_name(&p.name);
        let (bytes, (width, height)) = check_image(&p.data)?;
        let size = bytes.len();
        // And again after the write, which is long enough for a Stop to land.
        let (id, mime) = show_image(self.uploads.clone(), name.clone(), bytes, |event| {
            self.sessions.turn_in_flight(&p.chat_id)
                && self.sessions.inject_event(&p.chat_id, event)
        })
        .await?;
        RpcReply::value(&serde_json::json!({
            "id": id,
            "name": name,
            "mimeType": mime,
            "width": width,
            "height": height,
            "bytes": size,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×1 PNG header, which is all a size read needs.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x01\x08\x06\0\0\0\0\0\0\0";

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut png = PNG.to_vec();
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        png
    }

    #[test]
    fn only_pictures_a_reader_can_show_pass() {
        let (bytes, size) = check_image(&b64(PNG)).unwrap();
        assert_eq!(bytes, PNG);
        assert_eq!(size, (2, 1));
        assert!(check_image(&b64(&png_of(4096, 4096))).is_ok());

        let error = check_image(&b64(&png_of(5120, 2880)))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("5120×2880") && error.contains("at most 4096"),
            "{error}"
        );
        let error = check_image(&b64(b"-----BEGIN OPENSSH PRIVATE KEY-----\n"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Not a PNG, JPEG, GIF or WebP"), "{error}");
        assert!(
            check_image("%%%")
                .unwrap_err()
                .to_string()
                .contains("base64")
        );
        assert!(check_image("").is_err());
        let error = check_image(&"A".repeat(SHOWN_IMAGE_MAX_BYTES / 3 * 4 + 8))
            .unwrap_err()
            .to_string();
        assert!(error.contains("over 10 MiB"), "{error}");
    }

    #[test]
    fn the_name_is_the_files_own() {
        assert_eq!(display_name("/tmp/shots/before.png"), "before.png");
        assert_eq!(display_name("C:\\shots\\after.png"), "after.png");
        assert_eq!(display_name("  \n "), "image");
        assert_eq!(display_name("a\u{7}b.png"), "ab.png");
        assert_eq!(
            display_name(&"x".repeat(500)).chars().count(),
            SHOWN_IMAGE_MAX_NAME_CHARS
        );
    }

    /// The turn ended after the first check and before the event got in.
    #[tokio::test]
    async fn an_image_that_misses_the_turn_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let error = show_image(uploads.clone(), "shot.png".into(), PNG.to_vec(), |event| {
            let AgentEvent::GeneratedImage {
                path,
                mime_type,
                name,
                ..
            } = event
            else {
                panic!("not an image");
            };
            assert_eq!(std::fs::read(path).unwrap(), PNG);
            assert_eq!(mime_type, "image/png");
            assert_eq!(name, "shot.png");
            false
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains(NO_TURN), "{error}");
        assert_eq!(std::fs::read_dir(uploads.dir()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_shown_image_is_an_image_part_in_the_uploads_folder() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let mut seen = None;
        let (id, mime) = show_image(uploads.clone(), "shot.png".into(), PNG.to_vec(), |event| {
            seen = Some(event);
            true
        })
        .await
        .unwrap();
        assert!(id.starts_with("img:"), "{id}");
        assert_eq!(mime, "image/png");
        let Some(AgentEvent::GeneratedImage {
            id: event_id, path, ..
        }) = seen
        else {
            panic!("no image event");
        };
        assert_eq!(event_id, id);
        assert!(
            std::path::Path::new(&path).starts_with(uploads.dir()),
            "{path}"
        );
    }
}
