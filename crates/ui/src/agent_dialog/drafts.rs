//! What the person filled in before they closed a dialog, kept on this
//! device in `dialog-drafts.json` until they answer it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{App, Global, Task};
use serde::{Deserialize, Serialize};

const FILE: &str = "dialog-drafts.json";
/// Typing writes the file once it pauses this long.
const WRITE_AFTER: Duration = Duration::from_millis(300);
/// Drafts of dialogs that ended on another device are never asked for again:
/// the oldest go.
const MAX_DRAFTS: usize = 60;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct DraftField {
    pub picks: Vec<usize>,
    /// "Something else" is picked.
    pub own: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Draft {
    /// By question id.
    pub fields: BTreeMap<String, DraftField>,
    pub comment: String,
    /// "Ask for changes" is open.
    pub changing: bool,
    pub saved_at: DateTime<Utc>,
}

#[derive(Default)]
struct Drafts {
    path: Option<PathBuf>,
    kept: BTreeMap<String, Draft>,
    write: Option<Task<()>>,
}

impl Global for Drafts {}

fn store(cx: &mut App) -> &mut Drafts {
    if !cx.has_global::<Drafts>() {
        let path = crate::settings::data_dir(cx).map(|dir| dir.join(FILE));
        let kept = path
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| {
                serde_json::from_slice(&bytes)
                    .inspect_err(|error| tracing::warn!(%error, "dialog drafts aren’t readable"))
                    .ok()
            })
            .unwrap_or_default();
        cx.set_global(Drafts {
            path,
            kept,
            write: None,
        });
    }
    cx.global_mut::<Drafts>()
}

pub(crate) fn get(dialog_id: &str, cx: &mut App) -> Option<Draft> {
    store(cx).kept.get(dialog_id).cloned()
}

pub(crate) fn keep(dialog_id: &str, mut draft: Draft, cx: &mut App) {
    draft.saved_at = Utc::now();
    let store = store(cx);
    store.kept.insert(dialog_id.to_owned(), draft);
    while store.kept.len() > MAX_DRAFTS {
        let oldest = store
            .kept
            .iter()
            .min_by_key(|(_, draft)| draft.saved_at)
            .map(|(id, _)| id.clone());
        let Some(oldest) = oldest else { break };
        store.kept.remove(&oldest);
    }
    write(cx);
}

pub(crate) fn forget(dialog_id: &str, cx: &mut App) {
    if store(cx).kept.remove(dialog_id).is_some() {
        write(cx);
    }
}

fn write(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(WRITE_AFTER).await;
        let written = cx.update(|cx| {
            let store = store(cx);
            store
                .path
                .clone()
                .zip(serde_json::to_vec_pretty(&store.kept).ok())
        });
        if let Some((path, bytes)) = written {
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) =
                        halterio_rpc::private_fs::write_private_atomic(&path, &bytes)
                    {
                        tracing::warn!(%error, "saving a dialog's draft failed");
                    }
                })
                .detach();
        }
    });
    store(cx).write = Some(task);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_draft_outlives_the_app_until_its_dialog_ends(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx)
        });
        let draft = Draft {
            comment: "Rounder".into(),
            changing: true,
            ..Default::default()
        };
        let settle = |cx: &mut gpui::TestAppContext| {
            cx.executor().advance_clock(WRITE_AFTER * 2);
            cx.run_until_parked();
        };
        // The next start reads the file.
        let restart = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| drop(cx.remove_global::<Drafts>()));
        };
        cx.update(|cx| keep("d1", draft.clone(), cx));
        settle(cx);
        restart(cx);
        let kept = cx.update(|cx| get("d1", cx)).unwrap();
        assert_eq!((kept.comment.as_str(), kept.changing), ("Rounder", true));
        cx.update(|cx| forget("d1", cx));
        settle(cx);
        restart(cx);
        assert_eq!(cx.update(|cx| get("d1", cx)), None);

        for ix in 0..MAX_DRAFTS + 3 {
            cx.update(|cx| keep(&format!("n{ix}"), draft.clone(), cx));
        }
        cx.update(|cx| assert_eq!(store(cx).kept.len(), MAX_DRAFTS));
    }
}
