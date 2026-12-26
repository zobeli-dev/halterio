//! One decoding contract for background installation and rendering. Attachment
//! formats are broader (notably SVG), so attachment staging is not validation.

use crate::new_thread_background_motion::Motion;
use std::path::Path;

pub(crate) fn decode(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    // Inspect the exact bytes that will be saved, not the source extension or
    // a second read of a file that could change between validation and copy.
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .decode()
}

/// Whether `path` names a video wallpaper. Videos stream from their file;
/// their bytes are never read whole.
pub(crate) fn is_video(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "mp4" | "m4v" | "mov"
                )
            })
}

/// The bytes the renderer decodes: the whole file for an image, nothing for a
/// video (it streams from `path`).
pub(crate) fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    if is_video(path) {
        return Ok(Vec::new());
    }
    std::fs::read(path)
}

/// The still that stands for the wallpaper: an image's first frame, or a
/// video's first frame. Accent colors, effects previews and reduced motion all
/// use it.
pub(crate) fn decode_still(path: &Path, bytes: &[u8]) -> Result<image::DynamicImage, String> {
    #[cfg(target_os = "macos")]
    if is_video(path) {
        return crate::new_thread_background_video::first_frame(
            path,
            crate::new_thread_background_motion::MAX_EDGE,
        )
        .map(image::DynamicImage::ImageRgba8);
    }
    let _ = path;
    decode(bytes).map_err(|error| error.to_string())
}

/// How the wallpaper moves, if it does: `None` for a still image.
pub(crate) fn motion(path: &Path, bytes: &[u8]) -> Option<Motion> {
    #[cfg(target_os = "macos")]
    if is_video(path) {
        return Some(Motion::Video {
            path: path.to_path_buf(),
        });
    }
    let _ = path;
    Motion::from_image_bytes(bytes)
}
