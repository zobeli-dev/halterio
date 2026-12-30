//! "Connect Claude plan" in the composer (docs/design/cloud-computer.md §2,
//! "The first Cloud chat").
//!
//! A Cloud send with Claude Code is refused when nothing can run it there:
//! no Claude plan or Anthropic key saved for Cloud, and no sign-in on the
//! computer ([`halterio_proto::cloud_chats::needs_claude_plan`]). The send's
//! failure notice then offers the Claude plan sign-in right there instead of
//! a trip to Settings: the same `claude setup-token` sign-in as Settings →
//! Providers → Claude Code → Use my Claude plan (docs/design/agent-sign-in.md
//! §3.6), run by this computer's engine and kept by the vault for every Cloud
//! computer. Once it lands, the draft the failure handed back is sent again.
//!
//! Only the browser half lives here: a sign-in that wants a pasted code (the
//! browser can't reach the CLI's callback) says to finish in Settings, whose
//! dialog takes one.

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::theme::Theme;

/// The notice's label while it offers the plan.
pub const LABEL: &str = "Claude plan";

/// The notice's message: what connecting does.
pub const MESSAGE: &str = "Claude Code needs your Claude plan in Cloud. Approve once in your \
     browser: every Cloud computer then uses it, and your message sends by itself.";

/// While the browser is open.
pub const WAITING: &str = "Approve in your browser. Your message sends once it\u{2019}s done.";

/// The sign-in wants a code pasted: Settings' dialog takes one.
pub const PASTE_IN_SETTINGS: &str = "Your browser couldn\u{2019}t finish the sign-in here. \
     Finish it in Settings \u{2192} Providers \u{2192} Claude Code \u{2192} Use my Claude plan, then send again.";

/// Whether this computer's engine can run the plan sign-in: it needs a
/// pseudo-terminal the engine has on macOS and Linux only
/// (engine `agent_accounts/claude_plan_token.rs`).
pub const RUNS_HERE: bool = cfg!(unix);

/// The notice's message where it can't: Claude signs in on the Cloud computer.
pub const SIGN_IN_THERE: &str = "Claude Code isn\u{2019}t signed in on your Cloud computer. \
     Sign in there once in Settings \u{2192} Cloud, then send again.";

/// What the notice says and offers at `step`. Without the plan sign-in
/// (`runs_here` false) it leads to Settings → Cloud.
pub fn offer(step: &PlanConnect, runs_here: bool) -> (SharedString, Option<&'static str>) {
    if runs_here {
        (step.message(), step.action_label())
    } else {
        (SIGN_IN_THERE.into(), Some("Open Settings"))
    }
}

/// How long the browser may take before the sign-in is given up.
pub const DEADLINE: Duration = Duration::from_secs(10 * 60);

/// How often the sign-in is asked how it's going (Settings' pace).
pub const POLL: Duration = Duration::from_millis(1500);

/// Polls that may fail in a row (the engine for a moment) before giving up.
pub const POLL_FAILURES: u32 = 5;

/// Where the composer's Claude plan sign-in stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum PlanConnect {
    #[default]
    Idle,
    /// Asking the engine to start it.
    Starting,
    /// The browser is open; `url` opens it again.
    Waiting { url: Option<String> },
    /// It failed: why, with Try again.
    Failed { message: SharedString },
}

impl PlanConnect {
    /// The notice's message for this step.
    pub fn message(&self) -> SharedString {
        match self {
            Self::Idle | Self::Starting => MESSAGE.into(),
            Self::Waiting { .. } => WAITING.into(),
            Self::Failed { message } => message.clone(),
        }
    }

    /// The button's label, `None` while starting (nothing to press).
    pub fn action_label(&self) -> Option<&'static str> {
        match self {
            Self::Idle => Some("Connect Claude plan"),
            Self::Starting => None,
            Self::Waiting { url: Some(_) } => Some("Open the browser again"),
            Self::Waiting { url: None } => None,
            Self::Failed { .. } => Some("Try again"),
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Starting | Self::Waiting { .. })
    }
}

/// The notice's button, in the warning tint of the chip it sits in (the
/// transcript's "Sign in" metrics).
pub fn action_button(
    label: impl Into<SharedString>,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let warning = theme.warning;
    div()
        .id("composer-notice-action")
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .bg(warning.opacity(0.14))
        .text_color(theme.warning_muted)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_size(crate::typography::ui_rems(12.0))
        .cursor_pointer()
        .hover(move |s| s.bg(warning.opacity(0.22)))
        .on_click(move |event, window, cx| {
            // The notice under it dismisses on click.
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(label.into())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_says_what_happens_and_offers_what_can_be_done() {
        assert_eq!(
            PlanConnect::Idle.action_label(),
            Some("Connect Claude plan")
        );
        assert!(PlanConnect::Idle.message().contains("Approve once"));
        assert_eq!(PlanConnect::Starting.action_label(), None);
        assert!(PlanConnect::Starting.is_busy());
        let waiting = PlanConnect::Waiting {
            url: Some("https://claude.ai/oauth".into()),
        };
        assert_eq!(waiting.action_label(), Some("Open the browser again"));
        assert_eq!(waiting.message().as_ref(), WAITING);
        assert!(waiting.is_busy());
        let failed = PlanConnect::Failed {
            message: "Couldn’t connect your Claude plan: denied.".into(),
        };
        assert_eq!(failed.action_label(), Some("Try again"));
        assert!(!failed.is_busy());
        assert!(failed.message().contains("denied"));
    }

    /// Windows can't run the plan sign-in, so it never offers a button that
    /// only fails.
    #[test]
    fn where_the_plan_sign_in_cant_run_the_notice_leads_to_the_computer() {
        let (message, button) = offer(&PlanConnect::Idle, false);
        assert!(message.contains("Sign in there once"));
        assert_eq!(button, Some("Open Settings"));
        assert_eq!(
            offer(&PlanConnect::Idle, true),
            (MESSAGE.into(), Some("Connect Claude plan"))
        );
    }
}
