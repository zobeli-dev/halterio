//! Remove project, from the sidebar's project menu and from Settings →
//! Projects. A project's sessions go to Recently deleted first, as a Delete
//! sends one (docs/design/inbox.md), then the project leaves the list; the
//! folder and its files are never touched. The toast's Undo brings the
//! project back, then its sessions.
//!
//! The engine's `deleteSpace` trashes a project's sessions itself since this
//! change; the app trashes them first anyway, so a computer on an older
//! engine (0.7 and later know `trashChat`) keeps them restorable too, and so
//! the app knows which sessions Undo brings back.

use gpui::{App, Entity};
use halterio_proto::Space;
use halterio_rpc::methods;
use serde_json::json;

use crate::state::AppState;

/// The Remove project? dialog's text. `sessions` counts the ones the
/// sidebar lists.
pub fn dialog_body(name: &str, device: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => String::new(),
        1 => " Its session moves to Recently deleted, where you can restore it for 30 days."
            .to_string(),
        n => format!(
            " Its {n} sessions move to Recently deleted, where you can restore them for 30 days."
        ),
    };
    format!(
        "\u{201C}{name}\u{201D} leaves your projects on {device}.{moved} The folder and its files \
         stay where they are."
    )
}

/// The toast once it's done.
fn done_message(sessions: usize) -> String {
    match sessions {
        0 => "Project removed".into(),
        1 => "Project removed, its session is in Recently deleted".into(),
        n => format!("Project removed, its {n} sessions are in Recently deleted"),
    }
}

/// Every session filed under `space_id`, settled and side chats included:
/// what removing the project used to delete.
fn sessions_in(state: &AppState, space_id: &str) -> Vec<String> {
    state
        .chats
        .iter()
        .filter(|chat| chat.space_id.as_deref() == Some(space_id))
        .map(|chat| chat.id.clone())
        .collect()
}

/// The ops that bring a removed project back, then its sessions.
fn undo_ops(space: &Space, sessions: &[String]) -> Vec<serde_json::Value> {
    let mut create = json!({
        "op": "createSpace",
        "spaceId": space.id,
        "deviceId": space.device_id,
        "path": space.path,
        "name": space.name,
        "gitDetected": space.git_detected,
    });
    if let Some(repo) = space.github_repo.as_ref().filter(|_| {
        space
            .device_id
            .starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
    }) {
        create["githubRepo"] = json!(repo);
    }
    std::iter::once(create)
        .chain(
            sessions
                .iter()
                .map(|id| json!({ "op": "restoreChat", "chatId": id })),
        )
        .collect()
}

/// Remove `space_id`: its sessions to Recently deleted, then the project.
/// Failures and the result show as toasts.
pub fn remove_project(state: &Entity<AppState>, space_id: &str, cx: &mut App) {
    let (engine, space, sessions) = {
        let state = state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            crate::toast::error(cx, crate::user_error::engine_unavailable(state));
            return;
        };
        (
            engine,
            state.space_row(space_id).cloned(),
            sessions_in(state, space_id),
        )
    };
    let Some(space) = space else {
        return;
    };
    cx.spawn(async move |cx| {
        let mut trashed = Vec::with_capacity(sessions.len());
        for id in sessions {
            let op = json!({ "op": "trashChat", "chatId": id });
            match engine.client().call(methods::MUTATE, op).await {
                Ok(_) => trashed.push(id),
                Err(err) => {
                    let message = crate::user_error::rpc("remove the project", &err);
                    cx.update(|cx| crate::toast::error(cx, message));
                    return;
                }
            }
        }
        let op = json!({ "op": "deleteSpace", "spaceId": space.id });
        if let Err(err) = engine.client().call(methods::MUTATE, op).await {
            let message = crate::user_error::rpc("remove the project", &err);
            cx.update(|cx| crate::toast::error(cx, message));
            return;
        }
        cx.update(|cx| {
            let message = done_message(trashed.len());
            crate::toast::show_undo(
                cx,
                crate::toast::ToastKind::Success,
                message,
                move |_, cx| {
                    undo(engine.clone(), undo_ops(&space, &trashed), cx);
                },
            );
        });
    })
    .detach();
}

fn undo(engine: crate::state::EngineHandle, ops: Vec<serde_json::Value>, cx: &mut App) {
    cx.spawn(async move |cx| {
        for op in ops {
            if let Err(err) = engine.client().call(methods::MUTATE, op).await {
                let message = crate::user_error::rpc("bring the project back", &err);
                cx.update(|cx| crate::toast::error(cx, message));
                return;
            }
        }
        cx.update(|cx| crate::toast::success(cx, "Project restored"));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space() -> Space {
        serde_json::from_value(json!({
            "id": "s", "deviceId": "dev", "path": "/code/app", "name": "App",
            "gitDetected": true, "createdAt": "2026-12-01T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn the_dialog_says_where_sessions_go_and_that_files_stay() {
        let body = dialog_body("App", "Studio", 3);
        assert!(body.contains("Its 3 sessions move to Recently deleted"));
        assert!(body.ends_with("The folder and its files stay where they are."));
        assert!(!body.contains("permanently"));
        assert!(dialog_body("App", "Studio", 1).contains("Its session moves"));
        assert!(!dialog_body("App", "Studio", 0).contains("Recently deleted"));
    }

    #[test]
    fn undo_brings_the_project_back_before_its_sessions() {
        let ops = undo_ops(&space(), &["a".into(), "b".into()]);
        assert_eq!(ops[0]["op"], "createSpace");
        assert_eq!(ops[0]["spaceId"], "s");
        assert_eq!(ops[0]["name"], "App");
        assert!(ops[0].get("githubRepo").is_none());
        assert_eq!(ops[1], json!({ "op": "restoreChat", "chatId": "a" }));
        assert_eq!(ops[2], json!({ "op": "restoreChat", "chatId": "b" }));
    }
}
