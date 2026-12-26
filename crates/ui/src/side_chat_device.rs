//! Where a side chat runs, when that isn't where its parent runs (Mesh M4,
//! docs/design/mesh.md §6): "on Studio" under its row in the lanes card, on
//! its parent's rollup in the sidebar, and on the `create_chat` tool chip
//! that started it. A side chat on its parent's own computer stays unmarked.

use halterio_proto::{Chat, ToolCall};

use crate::state::AppState;

/// The Halterio MCP server, as its tools reach the transcript.
const SERVER: &str = "halterio";

/// "on <name>"; a computer the device list doesn't know yet reads as
/// another computer.
fn on(state: &AppState, device_id: &str) -> String {
    match state.device_name(device_id) {
        Some(name) => format!("on {name}"),
        None => "on another computer".into(),
    }
}

/// The lanes card's line for `child`: where it runs, when that differs from
/// where `parent` runs.
pub(crate) fn remote_child_label(state: &AppState, parent: &Chat, child: &Chat) -> Option<String> {
    (child.device_id != parent.device_id).then(|| on(state, &child.device_id))
}

/// The sidebar rollup's addition for `parent_id`'s live side chats on other
/// computers: "on Studio" when they all run there, "1 on Studio" when only
/// some do, "2 on other computers" when they spread over several.
pub(crate) fn rollup_label(state: &AppState, parent_id: &str) -> Option<String> {
    let parent = state.chats.iter().find(|chat| chat.id == parent_id)?;
    let mut live = 0;
    let mut remote = 0;
    let mut devices: Vec<&str> = Vec::new();
    for child in state
        .chats
        .iter()
        .filter(|chat| !chat.archived && chat.parent_chat_id.as_deref() == Some(parent_id))
    {
        live += 1;
        if child.device_id != parent.device_id {
            remote += 1;
            if !devices.contains(&child.device_id.as_str()) {
                devices.push(&child.device_id);
            }
        }
    }
    match devices.as_slice() {
        [] => None,
        [one] if remote == live => Some(on(state, one)),
        [one] => Some(format!("{remote} {}", on(state, one))),
        _ => Some(format!("{remote} on other computers")),
    }
}

/// The device list as the tool chip names it, taken once per tool group
/// that holds a `create_chat`.
pub(crate) struct ChipDevices(Vec<(String, String)>);

impl ChipDevices {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self(
            state
                .devices
                .iter()
                .map(|device| {
                    let name = state.device_name(&device.id).unwrap_or(&device.name);
                    (device.id.clone(), name.to_owned())
                })
                .collect(),
        )
    }

    /// Id, exact name (any case) or unique id prefix of four or more
    /// characters, as the MCP server resolves `device`.
    fn resolve(&self, key: &str) -> Option<&str> {
        if let Some((_, name)) = self.0.iter().find(|(id, _)| id == key) {
            return Some(name);
        }
        let by_name: Vec<_> = self
            .0
            .iter()
            .filter(|(_, name)| name.eq_ignore_ascii_case(key))
            .collect();
        if let [(_, name)] = by_name.as_slice() {
            return Some(name);
        }
        if !by_name.is_empty() || key.len() < 4 {
            return None;
        }
        let by_prefix: Vec<_> = self
            .0
            .iter()
            .filter(|(id, _)| {
                id.len() > key.len()
                    && id
                        .get(..key.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(key))
            })
            .collect();
        match by_prefix.as_slice() {
            [(_, name)] => Some(name),
            _ => None,
        }
    }
}

/// Whether `call` is the Halterio MCP server's `create_chat` or
/// `create_chats`.
pub(crate) fn is_create_chat(call: &ToolCall) -> bool {
    matches!(call, ToolCall::Mcp { server, tool, .. }
        if server == SERVER && matches!(tool.as_str(), "create_chat" | "create_chats"))
}

/// "on Studio" for a `create_chat` that named a device ("on Studio, Mini"
/// for a `create_chats` over several); the raw value when it names no
/// device the list knows.
pub(crate) fn create_chat_note(call: &ToolCall, devices: &ChipDevices) -> Option<String> {
    if !is_create_chat(call) {
        return None;
    }
    let ToolCall::Mcp { tool, input, .. } = call else {
        return None;
    };
    let input = input.as_ref()?;
    let requests: Vec<&serde_json::Value> = if tool == "create_chats" {
        input.get("requests")?.as_array()?.iter().collect()
    } else {
        vec![input]
    };
    let mut names: Vec<&str> = Vec::new();
    for key in requests.into_iter().filter_map(|request| {
        request
            .get("device")?
            .as_str()
            .map(str::trim)
            .filter(|key| !key.is_empty())
    }) {
        let name = devices.resolve(key).unwrap_or(key);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then(|| format!("on {}", names.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn chat(id: &str, device: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": device, "archived": false,
            "createdAt": Utc::now(), "parentChatId": parent,
        }))
        .unwrap()
    }

    fn state(chats: Vec<Chat>) -> AppState {
        let mut state = AppState::new();
        state.devices = [
            ("laptop-1234", "Laptop"),
            ("studio-5678", "Studio"),
            ("mini-9012", "Mini"),
        ]
        .into_iter()
        .map(|(id, name)| {
            serde_json::from_value(json!({
                "id": id, "name": name, "platform": "macos", "lastSeenAt": null
            }))
            .unwrap()
        })
        .collect();
        state.apply_chats(chats);
        state
    }

    #[test]
    fn only_a_child_on_another_computer_gets_a_label() {
        let parent = chat("main", "laptop-1234", None);
        let local = chat("a", "laptop-1234", Some("main"));
        let remote = chat("b", "studio-5678", Some("main"));
        let unknown = chat("c", "gone-0000", Some("main"));
        let state = state(vec![]);
        assert_eq!(remote_child_label(&state, &parent, &local), None);
        assert_eq!(
            remote_child_label(&state, &parent, &remote).as_deref(),
            Some("on Studio")
        );
        assert_eq!(
            remote_child_label(&state, &parent, &unknown).as_deref(),
            Some("on another computer")
        );
    }

    #[test]
    fn the_rollup_says_where_its_remote_side_chats_run() {
        let all_remote = state(vec![
            chat("main", "laptop-1234", None),
            chat("a", "studio-5678", Some("main")),
            chat("b", "studio-5678", Some("main")),
        ]);
        assert_eq!(
            rollup_label(&all_remote, "main").as_deref(),
            Some("on Studio")
        );
        let mixed = state(vec![
            chat("main", "laptop-1234", None),
            chat("a", "studio-5678", Some("main")),
            chat("b", "laptop-1234", Some("main")),
        ]);
        assert_eq!(rollup_label(&mixed, "main").as_deref(), Some("1 on Studio"));
        let spread = state(vec![
            chat("main", "laptop-1234", None),
            chat("a", "studio-5678", Some("main")),
            chat("b", "mini-9012", Some("main")),
            chat("c", "laptop-1234", Some("main")),
        ]);
        assert_eq!(
            rollup_label(&spread, "main").as_deref(),
            Some("2 on other computers")
        );
        let mut archived = chat("a", "studio-5678", Some("main"));
        archived.archived = true;
        let local = state(vec![
            chat("main", "laptop-1234", None),
            archived,
            chat("b", "laptop-1234", Some("main")),
        ]);
        assert_eq!(rollup_label(&local, "main"), None);
    }

    #[test]
    fn the_create_chat_chip_names_the_device_it_asked_for() {
        let state = state(vec![]);
        let devices = ChipDevices::from_state(&state);
        let call = |tool: &str, input: serde_json::Value| ToolCall::Mcp {
            server: "halterio".into(),
            tool: tool.into(),
            input: Some(input),
        };
        for key in ["studio-5678", "studio", "STUDIO", "stud"] {
            assert_eq!(
                create_chat_note(&call("create_chat", json!({"device": key})), &devices).as_deref(),
                Some("on Studio"),
                "{key}"
            );
        }
        // Unknown or too short to be a prefix: the agent's own words.
        assert_eq!(
            create_chat_note(
                &call("create_chat", json!({"device": "Basement"})),
                &devices
            )
            .as_deref(),
            Some("on Basement")
        );
        assert_eq!(
            create_chat_note(&call("create_chat", json!({"device": "st"})), &devices).as_deref(),
            Some("on st")
        );
        assert_eq!(
            create_chat_note(&call("create_chat", json!({"prompt": "hi"})), &devices),
            None
        );
        assert_eq!(
            create_chat_note(
                &call(
                    "create_chats",
                    json!({"requests": [
                        {"device": "studio"}, {"device": "mini-9012"},
                        {"device": "Studio"}, {"prompt": "local"}
                    ]})
                ),
                &devices
            )
            .as_deref(),
            Some("on Studio, Mini")
        );
        // Another server's tool of the same name is not ours.
        let other = ToolCall::Mcp {
            server: "linear".into(),
            tool: "create_chat".into(),
            input: Some(json!({"device": "studio"})),
        };
        assert_eq!(create_chat_note(&other, &devices), None);
    }
}
