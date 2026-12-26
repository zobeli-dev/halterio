//! The ZIP: `transcript.md`, `session.json`, `attachments/` and, when some
//! attachments couldn't be fetched, a `README.txt` that names them.

use std::fmt::Write as _;
use std::io::{Seek, Write};

use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use super::AttachmentRef;

/// An attachment's bytes, read from its device.
#[derive(Debug, Clone)]
pub struct FetchedAttachment {
    /// The path the doc names it by.
    pub path: String,
    /// Its name inside `attachments/` ([`AttachmentRef::file_name`]).
    pub file_name: String,
    pub bytes: Vec<u8>,
}

/// Write the archive into `writer`. `missing` are the attachments no device
/// gave back; the archive still gets written, and says which they are.
pub fn build_zip<W: Write + Seek>(
    writer: W,
    transcript: &str,
    session_json: &[u8],
    attachments: &[FetchedAttachment],
    missing: &[AttachmentRef],
) -> zip::result::ZipResult<W> {
    let text = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    // Images and most attachments are compressed already.
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o644)
        .large_file(
            attachments
                .iter()
                .any(|a| a.bytes.len() as u64 >= u32::MAX as u64),
        );
    let mut zip = zip::ZipWriter::new(writer);
    zip.start_file("transcript.md", text)?;
    zip.write_all(transcript.as_bytes())?;
    zip.start_file("session.json", text)?;
    zip.write_all(session_json)?;
    if !missing.is_empty() {
        zip.start_file("README.txt", text)?;
        zip.write_all(readme(missing).as_bytes())?;
    }
    for attachment in attachments {
        let options = if compresses(&attachment.file_name) {
            text
        } else {
            stored
        };
        zip.start_file(format!("attachments/{}", attachment.file_name), options)?;
        zip.write_all(&attachment.bytes)?;
    }
    zip.finish()
}

fn readme(missing: &[AttachmentRef]) -> String {
    let mut out = String::from(
        "Some of this session’s attachments aren’t in this archive: the device \
         that holds them couldn’t be reached, or no longer has them.\n\n",
    );
    for attachment in missing {
        let _ = writeln!(out, "- {} ({})", attachment.name, attachment.path);
    }
    out
}

/// Text formats worth deflating; everything else is stored as it is.
fn compresses(file_name: &str) -> bool {
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "md" | "txt"
            | "json"
            | "csv"
            | "log"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "py"
            | "toml"
            | "yaml"
            | "yml"
            | "html"
            | "css"
            | "svg"
            | "xml"
    )
}
