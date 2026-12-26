//! IM43: loads a file into an editor surface without an engine, for
//! `examples/files-viewers-fixture.rs`. Never in a shipped build.

use gpui::Context;
use halterio_proto::{WorkspaceFileText, WorkspaceLineEnding, WorkspaceTextEncoding};

use super::{
    FilesSurface,
    document::{DocumentKey, FileDocument},
};

impl FilesSurface {
    /// Opens `text` as the file at `path`, as a read would. `raw` shows the
    /// text instead of the file's viewer.
    pub fn fixture_open_text(
        &mut self,
        path: &str,
        text: String,
        raw: bool,
        cx: &mut Context<Self>,
    ) {
        let mut document = FileDocument::loading(DocumentKey {
            chat_id: self.chat_id.clone(),
            checkout_id: Some("fixture".into()),
            path: path.into(),
        });
        document.set_loaded(WorkspaceFileText {
            checkout_id: "fixture".into(),
            path: path.into(),
            size: text.len() as u64,
            text: Some(text),
            content_hash: Some("fixture".into()),
            modified_at: None,
            encoding: WorkspaceTextEncoding::Utf8,
            line_ending: Some(WorkspaceLineEnding::Lf),
            read_only_reason: None,
            truncated: false,
        });
        if raw {
            document.show_table = false;
            document.show_markdown = false;
        }
        self.preview.documents.insert(path.into(), document);
        // Loaded already, so this only makes it the active file.
        self.open_file(path.into(), cx);
    }

    /// Opens a binary file at `path` (a PDF), as the engine answers for one:
    /// no text. `remote` puts the checkout on another computer.
    pub fn fixture_open_binary(&mut self, path: &str, remote: bool, cx: &mut Context<Self>) {
        self.request_context = Some(super::client::FilesRequestContext {
            target: halterio_proto::WorkspaceTarget {
                chat_id: Some(self.chat_id.clone()),
                space_id: None,
                checkout_path: None,
            },
            target_device_id: remote.then(|| "fixture-computer".into()),
            cwd: "/home/user/project".into(),
            checkout_id: Some("fixture".into()),
        });
        let mut document = FileDocument::loading(DocumentKey {
            chat_id: self.chat_id.clone(),
            checkout_id: Some("fixture".into()),
            path: path.into(),
        });
        document.set_loaded(WorkspaceFileText {
            checkout_id: "fixture".into(),
            path: path.into(),
            size: 48_213,
            text: None,
            content_hash: None,
            modified_at: None,
            encoding: WorkspaceTextEncoding::Binary,
            line_ending: None,
            read_only_reason: Some(halterio_proto::WorkspaceReadOnlyReason::Binary),
            truncated: false,
        });
        self.preview.documents.insert(path.into(), document);
        self.open_file(path.into(), cx);
    }
}
