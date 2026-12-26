//! Where a bug lives and where its crew run, under its name in the
//! Overview's first card (docs/design/hive.md §6): "Lives on this computer ·
//! crew on this computer and Studio". Places only; whether the computer is
//! up is `away`'s.

use super::*;
use halterio_proto::Chat;

/// The crew's places named before " and N more".
const PLACES_NAMED: usize = 2;

/// What a computer is called in the line: "this computer", "the Cloud
/// computer" (the account's only one) or its name.
pub(super) fn place(state: &AppState, device_id: &str) -> String {
    if device_id.is_empty() || Some(device_id) == state.local_device_id.as_deref() {
        return "this computer".into();
    }
    if let Some(name) = state.cloud_computer_devices.get(device_id) {
        return if state.cloud_computer_devices.len() == 1 {
            "the Cloud computer".into()
        } else {
            name.clone()
        };
    }
    state
        .device_name(device_id)
        .map_or_else(|| "another computer".into(), str::to_owned)
}

/// "a", "a and b", "a, b and c", "a, b and 2 more".
fn join(places: &[String]) -> String {
    match places {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] if places.len() <= PLACES_NAMED + 1 => {
            format!("{} and {last}", head.join(", "))
        }
        _ => format!(
            "{} and {} more",
            places[..PLACES_NAMED].join(", "),
            places.len() - PLACES_NAMED
        ),
    }
}

/// The line for `bug` with its live `crew`. Pure.
pub(super) fn host_line(state: &AppState, bug: &Chat, crew: &[ChildChatRow]) -> String {
    let home = place(state, &bug.device_id);
    let mut line = format!("Lives on {home}");
    if crew.is_empty() {
        return line;
    }
    let mut others: Vec<String> = Vec::new();
    let mut home_too = false;
    for row in crew {
        let at = place(state, &row.device_id);
        if at == home {
            home_too = true;
        } else if !others.contains(&at) {
            others.push(at);
        }
    }
    if others.is_empty() {
        line.push_str(" · crew there too");
        return line;
    }
    others.sort();
    let places: Vec<String> = home_too
        .then(|| home.clone())
        .into_iter()
        .chain(others)
        .collect();
    line.push_str(" · crew on ");
    line.push_str(&join(&places));
    line
}

/// [`host_line`] with the computer's state beside where the bug lives when
/// it is away: "Lives on Studio · offline · crew on this computer".
pub(super) fn host_text(
    state: &AppState,
    bug: &Chat,
    crew: &[ChildChatRow],
    now: DateTime<Utc>,
) -> String {
    let mut text = host_line(state, bug, crew);
    if let Some(word) = super::away::host_word(state, bug, now) {
        let at = format!("Lives on {}", place(state, &bug.device_id)).len();
        text.insert_str(at, &format!(" · {word}"));
    }
    text
}

/// The line as the first card draws it, under the species line.
pub(super) fn render(
    state: &AppState,
    chat_id: &str,
    crew: &[ChildChatRow],
    theme: &Theme,
) -> Option<AnyElement> {
    let bug = state.chats.iter().find(|chat| chat.id == chat_id)?;
    let text = host_text(state, bug, crew, Utc::now());
    Some(
        div()
            .debug_selector(|| "hive-overview-host".into())
            .truncate()
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_muted.opacity(0.8))
            .child(SharedString::from(text))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.devices = ["local", "studio", "attic", "den", "loft"]
            .into_iter()
            .map(|id| {
                let name = match id {
                    "local" => "Laptop".to_owned(),
                    other => format!("{}{}", other[..1].to_uppercase(), &other[1..]),
                };
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": name, "platform": "linux", "lastSeenAt": Utc::now(),
                }))
                .unwrap()
            })
            .collect();
        state
    }

    fn bug(device: &str) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": "b", "deviceId": device, "archived": false,
            "createdAt": "2026-11-01T00:00:00Z",
        }))
        .unwrap()
    }

    fn crew(devices: &[&str]) -> Vec<ChildChatRow> {
        devices
            .iter()
            .enumerate()
            .map(|(ix, device)| {
                let mut row = ChildChatRow::fixture(&format!("c{ix}"));
                row.device_id = (*device).into();
                row
            })
            .collect()
    }

    #[test]
    fn a_bug_on_this_computer_says_so_and_where_its_crew_run() {
        let state = state();
        assert_eq!(
            host_line(&state, &bug("local"), &[]),
            "Lives on this computer"
        );
        assert_eq!(host_line(&state, &bug(""), &[]), "Lives on this computer");
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["local", ""])),
            "Lives on this computer · crew there too"
        );
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["studio", "local"])),
            "Lives on this computer · crew on this computer and Studio"
        );
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["studio"])),
            "Lives on this computer · crew on Studio"
        );
    }

    #[test]
    fn several_computers_are_joined_and_counted() {
        let state = state();
        assert_eq!(
            host_line(&state, &bug("studio"), &crew(&["local", "studio"])),
            "Lives on Studio · crew on Studio and this computer"
        );
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["studio", "attic"])),
            "Lives on this computer · crew on Attic and Studio"
        );
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["local", "studio", "attic"])),
            "Lives on this computer · crew on this computer, Attic and Studio"
        );
        assert_eq!(
            host_line(
                &state,
                &bug("local"),
                &crew(&["local", "studio", "attic", "den", "loft"])
            ),
            "Lives on this computer · crew on this computer, Attic and 3 more"
        );
    }

    #[test]
    fn a_cloud_computer_is_the_cloud_computer_until_there_are_several() {
        let mut state = state();
        state
            .cloud_computer_devices
            .insert("cloud-1".into(), "Halterio Cloud 1".into());
        assert_eq!(
            host_line(&state, &bug("cloud-1"), &crew(&["cloud-1"])),
            "Lives on the Cloud computer · crew there too"
        );
        assert_eq!(
            host_line(&state, &bug("local"), &crew(&["cloud-1"])),
            "Lives on this computer · crew on the Cloud computer"
        );
        state
            .cloud_computer_devices
            .insert("cloud-2".into(), "Big box".into());
        assert_eq!(host_line(&state, &bug("cloud-2"), &[]), "Lives on Big box");
    }

    #[test]
    fn an_unknown_computer_is_another_computer() {
        let state = state();
        assert_eq!(
            host_line(&state, &bug("gone"), &crew(&["gone"])),
            "Lives on another computer · crew there too"
        );
    }
}
