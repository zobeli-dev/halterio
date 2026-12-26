//! The Cloud boot card: a send that targets a Cloud computer that isn't up
//! yet shows, under the person's message and in place of the working line,
//! the working wings beside one line, "Setting up Cloud computer" (the
//! first one, made by the send), "Starting Cloud computer" or "Waking Cloud
//! computer" (identity §6: wings mean "working"; the card's old
//! dot-matrix cloud went with the pixel-glyph spinner). Once the computer
//! is up (its link is, or the chat's `createChat` came back) the card goes
//! and the ordinary working line takes over; a failure takes the send's
//! ordinary error path. Nothing here is persisted: the card is only for
//! chats this window started.
//!
//! The web app draws the same card from the same spec (wording; its loader
//! should follow the wings too), so the two read alike.

use std::collections::HashMap;

use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, px,
};

use crate::theme::Theme;

/// What the computer is doing for the send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootKind {
    /// Made for this send, or still being set up for the first time: the
    /// longest wait (Halterio is installed first).
    SettingUp,
    /// Starting, stopped by hand, or not paired with this
    /// computer yet.
    Starting,
    /// It slept (its engine is paired here; it idled to a stop).
    Waking,
}

impl BootKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::SettingUp => "Setting up Cloud computer",
            Self::Starting => "Starting Cloud computer",
            Self::Waking => "Waking Cloud computer",
        }
    }
}

/// The card a send to a computer shows, from what this app knows of it: its
/// state on the edge (`None` when the list hasn't said), whether it is paired
/// with this computer (it has an engine we know), and whether its link is up
/// now. `None`: it is up, no card.
pub fn boot_kind(state: Option<&str>, paired: bool, awake: bool) -> Option<BootKind> {
    if paired && awake {
        return None;
    }
    if state == Some("provisioning") {
        return Some(BootKind::SettingUp);
    }
    if !paired {
        return Some(BootKind::Starting);
    }
    match state {
        // A paired computer that stopped (idle) or is stopping: it slept.
        Some("stopped" | "stopping") => Some(BootKind::Waking),
        // Listed as running but its link isn't up: it is still coming up.
        Some("ready") | None => Some(BootKind::Waking),
        Some(_) => Some(BootKind::Starting),
    }
}

/// One send waiting for its computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudBoot {
    /// The computer's device id, when it has one (its link coming up ends
    /// the card), else its `CloudComputers` id.
    pub computer: String,
    pub kind: BootKind,
}

/// Sends waiting for their Cloud computer, by chat id.
#[derive(Debug, Default)]
pub struct CloudBoots(HashMap<String, CloudBoot>);

impl CloudBoots {
    pub fn begin(&mut self, chat_id: &str, boot: CloudBoot) {
        self.0.insert(chat_id.to_string(), boot);
    }

    /// The computer is up (`createChat` came back) or the send failed.
    pub fn finish(&mut self, chat_id: &str) -> bool {
        self.0.remove(chat_id).is_some()
    }

    pub fn get(&self, chat_id: &str) -> Option<&CloudBoot> {
        self.0.get(chat_id)
    }
}

impl crate::state::AppState {
    /// The card a send to Cloud computer `id` (a device id, or a
    /// `CloudComputers` id for one with no engine here yet) would show now.
    pub fn cloud_boot_kind(&self, id: &str) -> Option<BootKind> {
        let listed = self
            .cloud_computer_list
            .iter()
            .find(|c| c.id == id || c.device_id.as_deref() == Some(id));
        let device = listed.and_then(|c| c.device_id.as_deref()).unwrap_or(id);
        // Its engine is known here (a link to it may be down: it sleeps).
        let paired = self.is_cloud_computer(device);
        boot_kind(
            listed.map(|c| c.state.as_str()),
            paired,
            self.cloud_computer_awake(device),
        )
    }

    /// The boot card `chat_id` shows now: its send is still waiting and the
    /// computer's link isn't up yet.
    pub fn cloud_boot(&self, chat_id: &str) -> Option<BootKind> {
        let boot = self.cloud_boots.get(chat_id)?;
        if self.cloud_computer_awake(&boot.computer) {
            return None;
        }
        Some(boot.kind)
    }
}

/// The card: the wings in the working line's slot, then the line. The wings
/// keep their own clock and hold still under reduce motion.
pub fn render(kind: BootKind, theme: &Theme) -> AnyElement {
    div()
        .id("cloud-boot-card")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Theme::SPACE_SM))
        .pt(px(Theme::SPACE_LG))
        .child(crate::loaders::wing_spinner_square(
            "cloud-boot-wings",
            2.5,
            theme.glyph,
        ))
        .child(
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text)
                .child(SharedString::from(kind.title())),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_or_waking_follows_the_computers_state() {
        // Up: no card.
        assert_eq!(boot_kind(Some("ready"), true, true), None);
        // Asleep (paired, idled to a stop): waking.
        assert_eq!(
            boot_kind(Some("stopped"), true, false),
            Some(BootKind::Waking)
        );
        assert_eq!(
            boot_kind(Some("stopping"), true, false),
            Some(BootKind::Waking)
        );
        // Being set up for the first time, paired or not.
        for paired in [true, false] {
            assert_eq!(
                boot_kind(Some("provisioning"), paired, false),
                Some(BootKind::SettingUp)
            );
        }
        // Starting or updating: starting.
        for state in ["starting", "updating"] {
            assert_eq!(
                boot_kind(Some(state), true, false),
                Some(BootKind::Starting),
                "{state}"
            );
        }
        // Not paired with this computer yet: starting, whatever its state.
        assert_eq!(
            boot_kind(Some("ready"), false, false),
            Some(BootKind::Starting)
        );
        assert_eq!(
            boot_kind(Some("stopped"), false, false),
            Some(BootKind::Starting)
        );
        assert_eq!(BootKind::SettingUp.title(), "Setting up Cloud computer");
        assert_eq!(BootKind::Starting.title(), "Starting Cloud computer");
        assert_eq!(BootKind::Waking.title(), "Waking Cloud computer");
    }

    #[test]
    fn a_boot_ends_when_its_send_does() {
        let mut boots = CloudBoots::default();
        boots.begin(
            "c1",
            CloudBoot {
                computer: "dev-cc".into(),
                kind: BootKind::Waking,
            },
        );
        assert_eq!(boots.get("c1").map(|b| b.kind), Some(BootKind::Waking));
        assert!(boots.finish("c1"));
        assert!(!boots.finish("c1"));
    }
}
