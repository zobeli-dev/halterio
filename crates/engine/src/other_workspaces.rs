//! The workspaces of a data directory beside the open one: Local, and each
//! account's. Some files are the device's and serve all of them (a bug's
//! home, `{data_dir}/hive/<chatId>`), so before one goes with its session,
//! the others are asked whether they have that session too.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use halterio_doc::{REGISTRY_DOC_ID, RegistryDoc};
use halterio_sync::DocsStore;

/// The sessions of the other workspaces, open or in Recently deleted.
pub(crate) struct Others {
    sessions: HashSet<String>,
    /// One couldn't be read: it may have any session.
    unread: bool,
}

impl Others {
    pub(crate) fn has(&self, chat_id: &str) -> bool {
        self.unread || self.sessions.contains(chat_id)
    }
}

/// Read them, all but the one stored at `open`. Blocking, and rare: only a
/// bug deleted for good asks.
pub(crate) fn sessions(data_dir: &Path, open: Option<&Path>, device_id: &str) -> Others {
    let mut others = Others {
        sessions: HashSet::new(),
        unread: false,
    };
    for root in stores(data_dir) {
        if Some(root.as_path()) == open {
            continue;
        }
        match read(&root, device_id) {
            Ok(sessions) => others.sessions.extend(sessions),
            Err(error) => {
                tracing::warn!(%error, store = %root.display(), "couldn't read another workspace");
                others.unread = true;
            }
        }
    }
    others
}

/// Where `crate::profile` keeps workspaces, those that were ever opened.
fn stores(data_dir: &Path) -> Vec<PathBuf> {
    let folders = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect()
    };
    folders(&data_dir.join("orgs"))
        .iter()
        .flat_map(|org| folders(org))
        .chain([data_dir.join("profiles").join("local")])
        .filter(|root| root.join("docs.sqlite3").is_file())
        .collect()
}

fn read(root: &Path, device_id: &str) -> Result<Vec<String>, crate::EngineError> {
    let Some(bytes) = DocsStore::open(root)?.load_snapshot(REGISTRY_DOC_ID)? else {
        return Ok(Vec::new());
    };
    let registry = RegistryDoc::from_bytes(&bytes, device_id)?;
    let open = registry.read_chats()?.into_iter().map(|chat| chat.id);
    let deleted = registry.trashed_sessions();
    Ok(open
        .chain(deleted.into_iter().map(|row| row.session_id))
        .collect())
}
