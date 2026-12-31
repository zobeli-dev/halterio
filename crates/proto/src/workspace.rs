//! Workspace lifecycle types shared by the engine and its clients.

use serde::{Deserialize, Serialize};

/// Protocol features are advertised explicitly because personal/integration
/// builds may share a semver with upstream while exposing a different RPC and
/// document surface.
pub mod capabilities {
    /// The host decodes durable composer references at the harness boundary.
    pub const COMPOSER_REFERENCES_V1: &str = "composer-references-v1";
    pub const MESSAGE_QUEUE_V1: &str = "message-queue-v1";
    pub const MESSAGE_QUEUE_ACTIONS_V1: &str = "message-queue-actions-v1";
    pub const MESSAGE_QUEUE_ATTACHMENTS_V1: &str = "message-queue-attachments-v1";
    pub const MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1: &str =
        "message-queue-clean-attachment-text-v1";
    pub const MESSAGE_QUEUE_EDIT_LEASE_V1: &str = "message-queue-edit-lease-v1";
    pub const HARNESS_UPDATES_V1: &str = "harness-updates-v1";
    /// The host creates a projectless chat's scratch folder
    /// (`crate::projectless`) when it runs; older hosts only know `~`.
    pub const PROJECTLESS_SCRATCH_V1: &str = "projectless-scratch-v1";
    /// The host accepts `SidebarSectionChange::Move` and orders sections by
    /// their placed key; older hosts reject the action outright.
    pub const SIDEBAR_SECTION_ORDER_V1: &str = "sidebar-section-order-v1";
    /// The engine posts the desktop banners (finished runs, questions,
    /// failures, connection loss, agent updates) and takes viewport focus
    /// through `SetViewportFocus`; a viewport attached to it posts none of
    /// its own. Advertised only by desktop engines, so not in [`CURRENT`].
    pub const DESKTOP_NOTIFICATIONS_V1: &str = "desktop-notifications-v1";
    /// Halterio: the engine lists and runs customizations
    /// (docs/customizations.md). Advertised by assembled engines only, so
    /// not in [`CURRENT`]: a viewport follows them only where they exist.
    pub const CUSTOMIZATIONS_V1: &str = "customizations-v1";
    /// The host runs a chat on whichever provider its config names, resuming
    /// each provider's own session and marking the switch in the transcript.
    /// Older hosts resume the chat's one stored session whatever the
    /// provider, so a switch there hands one provider another's session id.
    pub const PROVIDER_SWITCH_V1: &str = "provider-switch-v1";
    /// The host takes `ForkChatAt { fromSummary }` (IM1): a new session
    /// started from a summary rather than a copy of the harness session.
    pub const FORK_FROM_SUMMARY_V1: &str = "fork-from-summary-v1";
    /// The host forks a turn parked on an unanswered question (IM40,
    /// "Answer two ways"). An older host refuses any turn still streaming.
    pub const QUESTION_FORK_V1: &str = "question-fork-v1";
    /// The host holds a queued message until its `sendAt` time and takes
    /// `SetQueuedMessageTime` (IM14). An older host would send it at once.
    pub const SEND_LATER_V1: &str = "send-later-v1";
    /// The host keeps the Hive: `setHiveBug` and the other Hive ops on
    /// `Mutate` (docs/design/hive.md). 0.7.0 shipped the Hive before this
    /// was advertised; see [`super::EngineInfo::supports_hive`].
    pub const HIVE_V1: &str = "hive-v1";
    /// The host keeps a bug's other conversations (H13): `Mutate
    /// setHiveThread`, a conversation leads from its bug's home with a
    /// digest of its own, and their needs are merged into the bug's row.
    /// It came in the same release as a bug's pause (H11) and upkeep (H14),
    /// so the engine also reads it as "knows `paused` and `tidyNotes`".
    pub const HIVE_THREADS_V1: &str = "hive-threads-v1";
    /// The host keeps a bug's outcome (H20): `HiveOutcome` and
    /// `ApproveHiveOutcome`. It came with own templates, a face's colour and
    /// lines put off (H18, H19), so it also reads as "knows those".
    pub const HIVE_OUTCOMES_V1: &str = "hive-outcomes-v1";
    /// The host starts a Hive lead's next turn in a fresh provider session,
    /// handed its home, once its context passes 100k tokens, instead of
    /// letting it grow to a compact. The composer doesn't offer to compact
    /// such a session when it sits idle (IM1).
    pub const HIVE_FRESH_SESSION_V1: &str = "hive-fresh-session-v1";
    /// The engine hosts Direct Link and answers the remote-access RPCs
    /// (docs/design/remote-control.md §4.4, §5.2). Advertised only by
    /// engines that have a remote-access host, so not in [`CURRENT`].
    pub const REMOTE_LINK_V1: &str = "remote-link-v1";
    /// The engine answers `AccountLockStatus`, `WatchAccountLock` and
    /// `ChangeAccountLock` (account lock, docs/design/one-connection-model.md
    /// §6). Advertised with [`REMOTE_LINK_V1`], so not in [`CURRENT`].
    pub const ACCOUNT_LOCK_V1: &str = "account-lock-v1";
    /// On a device row: the engine serves Direct Link through the account
    /// relay (`dl` frames, Noise end to end, docs/design/one-connection-model.md
    /// §5.1) to the devices of the account directory and its QR-paired ones.
    /// Clients reach it that way rather than with plaintext `rpc` frames.
    /// Advertised by engines that mirror the directory, so not in [`CURRENT`].
    pub const RELAY_NOISE_V1: &str = "relay-noise-v1";
    /// The engine answers `TranscribeStatus` and `TranscribeAudio`: a phone
    /// can have this computer transcribe what it records (phone voice mode).
    pub const TRANSCRIBE_AUDIO_V1: &str = "transcribe-audio-v1";
    /// The engine forwards an `ApplyUpdate` to the app open on this computer
    /// (`WatchAppUpdateRequests` / `AnswerAppUpdateRequest`). Advertised by
    /// engines with a release checker, so not in [`CURRENT`].
    pub const APP_UPDATE_REQUESTS_V1: &str = "app-update-requests-v1";
    /// On a device row, not an engine: this engine reaches the device as a
    /// Direct Link host it paired with (RC3), not through the account. Its
    /// rows come from that host and its calls go over the link.
    pub const DIRECT_LINK_HOST: &str = "direct-link-host";
    /// On a device row, not an engine: the Direct Link host that served the
    /// row isn't this device but reaches it for its paired devices (a WSL
    /// distro of a Windows host, docs/design/wsl.md §2.9). Calls for it go
    /// to that host, which passes them on.
    pub const RELAYED_DEVICE: &str = "relayed-device";
    /// On a device row, with [`RELAYED_DEVICE`]: the device is one of the
    /// account's Cloud computers, relayed by the host to a paired device that
    /// holds the `cloud` scope (docs/design/remote-control.md §5.3a).
    pub const CLOUD_COMPUTER: &str = "cloud-computer";
    /// The host checks command seals of version 2
    /// ([`crate::signed_rows::command_body_v2`]): a command's expiry and the
    /// agent that asked are signed with its payload. Rows for an older host
    /// are sealed as before.
    pub const SIGNED_ROWS_V2: &str = "signed-rows-v2";
    /// The engine runs agents' programs in its chats' terminals and answers
    /// `RunChatProgram`, `WatchChatPrograms`, `ReadChatProgramOutput` and
    /// `StopChatProgram` (DAN-113, docs/design/agent-terminals.md).
    pub const CHAT_PROGRAMS_V1: &str = "chat-programs-v1";
    /// The engine takes a session another computer hands off
    /// ([`crate::chat_handoff`]) and can hand one off itself.
    pub const CHAT_HANDOFF_V1: &str = "chat-handoff-v1";
    /// The engine lists its dev servers to computers paired with it over
    /// Direct Link and tunnels their pages (`WatchHostPreviews`,
    /// `OpenPreviewTunnel`, `SendPreviewTunnel`;
    /// docs/design/cloud-computer.md, "Pages the session runs").
    pub const HOST_PREVIEWS_V1: &str = "host-previews-v1";
    /// Those tunnels also reach any loopback port, not only the servers
    /// listed.
    pub const HOST_PORTS_V1: &str = "host-ports-v1";
    /// The engine lets its sessions go on elsewhere and takes those of other
    /// computers: `PrepareChatContinuation`, `PrepareContinuationTarget`,
    /// `StartChatContinuation`, `ContinueChat` and the `setChatContinuedTo`
    /// op (DAN-130, docs/design/continue-on-another-computer.md).
    pub const CONTINUE_CHAT_V1: &str = "continue-chat-v1";

    pub const CURRENT: &[&str] = &[
        COMPOSER_REFERENCES_V1,
        MESSAGE_QUEUE_V1,
        MESSAGE_QUEUE_ACTIONS_V1,
        MESSAGE_QUEUE_ATTACHMENTS_V1,
        MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1,
        MESSAGE_QUEUE_EDIT_LEASE_V1,
        HARNESS_UPDATES_V1,
        PROJECTLESS_SCRATCH_V1,
        SIDEBAR_SECTION_ORDER_V1,
        PROVIDER_SWITCH_V1,
        FORK_FROM_SUMMARY_V1,
        QUESTION_FORK_V1,
        SEND_LATER_V1,
        HIVE_V1,
        HIVE_THREADS_V1,
        HIVE_OUTCOMES_V1,
        HIVE_FRESH_SESSION_V1,
        TRANSCRIBE_AUDIO_V1,
        crate::voice::remote::CAPABILITY,
        SIGNED_ROWS_V2,
        CHAT_PROGRAMS_V1,
        CHAT_HANDOFF_V1,
        HOST_PREVIEWS_V1,
        HOST_PORTS_V1,
        CONTINUE_CHAT_V1,
    ];

    pub fn current() -> Vec<String> {
        CURRENT.iter().map(|value| (*value).to_string()).collect()
    }
}

/// The fixed data boundary selected when an engine runtime is assembled.
///
/// Authentication can change while a runtime is alive, but its workspace scope
/// cannot. Switching scopes requires assembling a new runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceScope {
    Local,
    Synced,
    Development,
}

/// Stable information about the engine runtime reached by a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub device_id: String,
    pub workspace_scope: WorkspaceScope,
    /// SDK selected by the owning engine, absent on older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_sdk_version: Option<String>,
    /// Supported protocol/document features. Missing on older engines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// The engine's release version ("0.7.1"). Missing on engines from
    /// 0.7.0 and before, which are older than any app that reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl EngineInfo {
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|value| value == capability)
    }

    /// Whether the engine keeps the Hive. 0.7.0 shipped it before
    /// [`capabilities::HIVE_V1`] existed, together with
    /// [`capabilities::SEND_LATER_V1`], which no released engine without
    /// the Hive advertises.
    pub fn supports_hive(&self) -> bool {
        self.supports(capabilities::HIVE_V1) || self.supports(capabilities::SEND_LATER_V1)
    }

    /// Whether this engine is an older release than `app_version`: it says
    /// a lower version, or none at all (every engine before the field).
    pub fn older_than(&self, app_version: &str) -> bool {
        match &self.version {
            None => true,
            Some(version) => version_lt(version, app_version),
        }
    }
}

/// `a < b` for dotted release versions; a pre-release or build suffix
/// (`0.7.1-dev`) compares by its numeric core. Unparseable versions never
/// compare as older.
fn version_lt(a: &str, b: &str) -> bool {
    fn parts(version: &str) -> Option<Vec<u64>> {
        let core = version.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next()?;
        core.split('.').map(|part| part.parse().ok()).collect()
    }
    match (parts(a), parts(b)) {
        (Some(a), Some(b)) => a < b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_scope_uses_wire_safe_names() {
        for (scope, encoded) in [
            (WorkspaceScope::Local, "\"local\""),
            (WorkspaceScope::Synced, "\"synced\""),
            (WorkspaceScope::Development, "\"development\""),
        ] {
            assert_eq!(serde_json::to_string(&scope).unwrap(), encoded);
            assert_eq!(
                serde_json::from_str::<WorkspaceScope>(encoded).unwrap(),
                scope
            );
        }
    }

    #[test]
    fn engine_info_uses_camel_case_fields() {
        let info = EngineInfo {
            device_id: "device-1".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: Some("1.0.31".into()),
            capabilities: capabilities::current(),
            version: Some("0.7.1".into()),
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            serde_json::json!({
                "deviceId": "device-1",
                "workspaceScope": "local",
                "cursorSdkVersion": "1.0.31",
                "capabilities": [
                    "composer-references-v1",
                    "message-queue-v1",
                    "message-queue-actions-v1",
                    "message-queue-attachments-v1",
                    "message-queue-clean-attachment-text-v1",
                    "message-queue-edit-lease-v1",
                    "harness-updates-v1",
                    "projectless-scratch-v1",
                    "sidebar-section-order-v1",
                    "provider-switch-v1",
                    "fork-from-summary-v1",
                    "question-fork-v1",
                    "send-later-v1",
                    "hive-v1",
                    "hive-threads-v1",
                    "hive-outcomes-v1",
                    "hive-fresh-session-v1",
                    "transcribe-audio-v1",
                    "voice-client-media-v1",
                    "signed-rows-v2",
                    "chat-programs-v1",
                    "chat-handoff-v1",
                    "host-previews-v1",
                    "host-ports-v1",
                    "continue-chat-v1"
                ],
                "version": "0.7.1",
            })
        );
    }

    #[test]
    fn engines_without_a_version_are_older_than_any_app() {
        let mut info = EngineInfo {
            device_id: "device-1".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
            version: None,
        };
        assert!(info.older_than("0.7.1"));
        info.version = Some("0.7.0".into());
        assert!(info.older_than("0.7.1"));
        assert!(info.older_than("0.10.0"), "numeric, not text");
        info.version = Some("0.7.1".into());
        assert!(!info.older_than("0.7.1"));
        assert!(!info.older_than("0.7.1-dev"));
        info.version = Some("0.8.0".into());
        assert!(!info.older_than("0.7.1"), "a newer engine is not older");
        info.version = Some("garbage".into());
        assert!(!info.older_than("0.7.1"));
    }

    #[test]
    fn the_hive_is_on_released_engines_that_predate_its_capability() {
        let info = |caps: &[&str]| EngineInfo {
            device_id: "device-1".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: None,
            capabilities: caps.iter().map(|cap| cap.to_string()).collect(),
            version: None,
        };
        assert!(info(capabilities::CURRENT).supports_hive());
        // 0.7.0: send-later and the Hive, no hive-v1 yet.
        assert!(info(&[capabilities::SEND_LATER_V1]).supports_hive());
        // 0.6.0 and before.
        assert!(!info(&[capabilities::PROVIDER_SWITCH_V1]).supports_hive());
        assert!(!info(&[]).supports_hive());
    }

    #[test]
    fn old_engine_info_defaults_to_no_capabilities() {
        let info: EngineInfo = serde_json::from_value(serde_json::json!({
            "deviceId": "old",
            "workspaceScope": "synced"
        }))
        .unwrap();
        assert!(info.capabilities.is_empty());
        assert!(info.cursor_sdk_version.is_none());
        assert!(!info.supports(capabilities::MESSAGE_QUEUE_V1));
        assert!(!info.supports(capabilities::COMPOSER_REFERENCES_V1));
    }
}
