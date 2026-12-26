//! Settings → Providers / accounts (feature-inventory §1.9): provider cards
//! (Claude Code, Codex, Cursor, Antigravity) with account rows — email, plan
//! badge, Active, usage meters (indigo → amber ≥80% → red ≥95%, reset time),
//! Switch / Forget — plus the one sign-in dialog every provider shares (the
//! browser finishes the login on a loopback callback; Claude's paste-code
//! step is its fallback) and account-shaped loading skeletons. Halterio
//! retargets devices from the settings sidebar (`targetDeviceId` passthrough;
//! a remote device's callback is forwarded to this one engine-side).
//! Cloud is one of those targets: its logins and API keys live in the vault,
//! a sign-in runs on this computer and is stored for Cloud, and the active
//! account is what every Cloud machine uses from its next turn.
//!
//! The accounts RPC surface is being implemented engine-side in parallel —
//! every call here surfaces failures as inline UI states rather than assuming
//! the methods exist.

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, Entity, Focusable, Hsla, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use std::time::Duration;

use halterio_proto::{
    AgentAccount, AgentAccountsSnapshot, AgentLoginMode, AgentLoginPoll, AgentLoginStart,
    AgentLoginStatus, CLOUD_ACCOUNTS_DEVICE, HarnessId, VaultProvider,
};
use halterio_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

// ---------------------------------------------------------------------------
// Pure: usage meters + labels
// ---------------------------------------------------------------------------

pub const USAGE_WARN_FRACTION: f32 = 0.80;
pub const USAGE_CRITICAL_FRACTION: f32 = 0.95;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageLevel {
    /// < 80% — indigo.
    Normal,
    /// ≥ 80% — amber.
    Warn,
    /// ≥ 95% — red.
    Critical,
}

/// Threshold classification of a usage fraction. Pure.
pub fn usage_level(fraction: f32) -> UsageLevel {
    if fraction >= USAGE_CRITICAL_FRACTION {
        UsageLevel::Critical
    } else if fraction >= USAGE_WARN_FRACTION {
        UsageLevel::Warn
    } else {
        UsageLevel::Normal
    }
}

/// Usage meter columns: window label, reset time, and the meters' overall
/// measure — long enough to read at a glance, short of a full-width gauge.
/// Compact account list geometry: every row shares one usage column and one
/// action slot, so meters and buttons line up down the list however many
/// accounts there are.
const USAGE_LABEL_WIDTH: f32 = 52.0;
const USAGE_BAR_WIDTH: f32 = 88.0;
const USAGE_PERCENT_WIDTH: f32 = 34.0;
const USAGE_COLUMN_WIDTH: f32 = USAGE_LABEL_WIDTH + USAGE_BAR_WIDTH + USAGE_PERCENT_WIDTH + 16.0;
const ACCOUNT_ACTION_WIDTH: f32 = 112.0;

pub fn usage_color(level: UsageLevel, theme: &Theme) -> Hsla {
    match level {
        UsageLevel::Normal => theme.accent,
        UsageLevel::Warn => theme.warning,
        UsageLevel::Critical => theme.danger,
    }
}

/// Why a `ListAgentAccounts` load is happening. Pure input to
/// [`force_usage_for`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadTrigger {
    /// Page construction — the visit's first list.
    Mount,
    /// "Click to retry" after a failed load — still the visit's first
    /// successful list.
    Retry,
    /// The explicit Refresh button.
    Refresh,
    /// After a completed add-account login flow.
    PostLogin,
    /// After Switch/Forget succeeds.
    PostAction,
}

/// Whether a load should ask the engine to probe usage (`forceUsage`). The
/// engine only hits the provider when forced; non-forced lists serve the 60s
/// usage cache or nothing (engine/src/agent_accounts.rs module docs — the
/// design expects the UI to force "on page mount/refresh"). The visit's first
/// list (mount, or retry after a failure) must force, or every first open
/// renders "Usage unavailable" until a manual Refresh — the old app fetched
/// usage on every list. Post-Switch/Forget lists ride the still-warm cache.
pub fn force_usage_for(trigger: LoadTrigger) -> bool {
    match trigger {
        LoadTrigger::Mount | LoadTrigger::Retry | LoadTrigger::Refresh | LoadTrigger::PostLogin => {
            true
        }
        LoadTrigger::PostAction => false,
    }
}

/// Whether a login URL may be opened. Remote logins relay their URL from
/// another device (or from a CLI's output there), so only web sign-in pages
/// and loopback callbacks pass — never `file://` or custom schemes. Pure.
pub fn is_openable_login_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let authority = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            let host = match authority.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or(""),
                None => authority.split(':').next().unwrap_or(""),
            };
            matches!(host, "localhost" | "127.0.0.1" | "::1")
        }
        _ => false,
    }
}

pub(crate) fn open_login_url(url: &str, cx: &mut gpui::App) {
    if is_openable_login_url(url) {
        cx.open_url(url);
    } else {
        tracing::warn!("refused to open a non-web sign-in URL");
        crate::toast::error(
            cx,
            "Halterio didn\u{2019}t open this sign-in link because it isn\u{2019}t a web page. Try signing in again.",
        );
    }
}

/// Compact absolute reset moment (halterio settings.agents.tsx `formatReset`):
/// a local clock time ("3:45 PM") when it lands within ~22h, a short weekday
/// ("Mon") within a week, else month + day ("Sep 14") — a weekday is noise
/// when the window is a Codex free-tier MONTHLY reset weeks out. The caller
/// prefixes "resets ". Pure given `now`.
pub fn format_reset(resets_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<String> {
    use chrono::Local;
    let at = resets_at?;
    let local = at.with_timezone(&Local);
    Some(if at.signed_duration_since(now).num_hours() < 22 {
        format!("resets {}", local.format("%-I:%M %p"))
    } else if at.signed_duration_since(now).num_hours() < 24 * 7 {
        format!("resets {}", local.format("%a"))
    } else {
        format!("resets {}", local.format("%b %-d"))
    })
}

/// "Session: resets 3:45 PM · Week: resets Thu" — the usage meters' tooltip.
pub(crate) fn usage_resets(
    windows: &[halterio_proto::AgentUsageWindow],
    now: DateTime<Utc>,
) -> String {
    windows
        .iter()
        .map(|window| match format_reset(window.resets_at, now) {
            Some(reset) => format!("{}: {reset}", window.label),
            None => window.label.clone(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub use halterio_proto::providers::{
    LoginOption, PROVIDERS, add_account_label, add_option_label, keeps_one_login, login_options,
    provider_name, provider_note, reports_usage, signs_in, switches_accounts,
};

/// What the sign-in dialog says while the browser finishes — one sentence
/// per provider, same shape. Pure.
fn login_copy(harness: HarnessId, provider: Option<&str>) -> &'static str {
    match (harness, provider) {
        (HarnessId::ClaudeCode, Some(CLOUD_PLAN)) => {
            "Approve access to your Claude plan in your browser. Claude Code makes a one-year \
             token on this computer, and Halterio keeps it for your Cloud machines. The logins \
             on this computer are untouched."
        }
        (HarnessId::ClaudeCode, _) => {
            "Finish signing in to Claude in your browser. Claude Code keeps each account’s \
             login itself — nothing changes until you switch."
        }
        (HarnessId::Codex, _) => {
            "Finish signing in to ChatGPT in your browser. The new login is saved next to \
             your current one — nothing changes until you switch."
        }
        (HarnessId::Cursor, _) => {
            "Finish signing in to Cursor in your browser. This mints a halterio-named API key \
             you can revoke any time from Cursor’s dashboard."
        }
        (HarnessId::Antigravity, _) => {
            "Finish signing in to Google in your browser. Antigravity keeps one login on \
             this device; if it is already signed in, this just confirms it."
        }
        (HarnessId::Grok, _) => {
            "Finish signing in to Grok in your browser — approve the code shown below. The \
             new login is saved next to your current one — nothing changes until you switch."
        }
        (HarnessId::Devin, _) => {
            "Finish signing in to Devin in your browser. The new login is saved next to your \
             current one — nothing changes until you switch."
        }
        (HarnessId::Opencode | HarnessId::Pi, Some("github-copilot")) => {
            "Finish signing in to GitHub in your browser — enter the code shown below. The \
             new login is saved next to your current one — nothing changes until you switch."
        }
        (HarnessId::Opencode | HarnessId::Pi, _) => {
            "Finish signing in to ChatGPT in your browser. The agent gets its own login, saved \
             next to any current one — nothing changes until you switch."
        }
        (HarnessId::Hermes, _) => {
            "Finish signing in in your browser — enter the code shown below. Hermes adds the \
             login to its own credential pool and rotates through it itself."
        }
        (HarnessId::Copilot, _) => {
            "Finish signing in to GitHub in your browser — enter the code shown below. Copilot \
             keeps one login on this device."
        }
        _ => "Finish signing in in your browser.",
    }
}

/// What the dialog says for a device-code sign-in (Codex's
/// `codex login --device-auth` on another computer, Grok's, Hermes'). On
/// another computer (`remote`) the agent signs itself in there, and the page
/// works in any browser. Pure.
fn device_code_copy(harness: HarnessId, remote: bool) -> String {
    let open = if remote {
        format!(
            "{} signs itself in on that computer. Open the page in any browser",
            provider_name(harness)
        )
    } else {
        "Open the page in your browser".to_string()
    };
    match harness {
        // `codex login --device-auth` 0.167: "expires in 15 minutes".
        HarnessId::Codex => {
            format!("{open}, sign in to ChatGPT, and enter this code. It expires in 15 minutes.")
        }
        _ => format!("{open}, sign in, and enter this code."),
    }
}

/// What the sign-in dialog says while it takes a pasted code, the link that
/// switches to it, and the field's placeholder: Claude's manual page shows a
/// code; Pi's ChatGPT login takes the address the browser ended on. Pure.
fn paste_copy(harness: HarnessId) -> (&'static str, &'static str, &'static str) {
    match harness {
        HarnessId::Pi => (
            "Approve access in your browser. If the page it then opens doesn’t load, copy \
             that page’s address from the address bar and paste it below. Your current login \
             is untouched until you switch.",
            "Browser can’t finish? Paste its address instead",
            "Paste the page’s address",
        ),
        _ => (
            "Your browser opened Claude’s sign-in page. Approve access, then paste the \
             code it shows you below. Your current login is untouched until you switch.",
            "Browser can’t finish? Paste a code instead",
            "Paste the authorization code",
        ),
    }
}

/// The `provider` of the sign-in that puts a Claude plan on every Cloud
/// machine (docs/design/agent-sign-in.md §3.6). This computer's engine runs
/// it, whichever Cloud card started it.
pub const CLOUD_PLAN: &str = "cloud-plan";

/// The button that starts [`CLOUD_PLAN`] on a Cloud card (the fallback Cloud
/// entry or a Cloud computer's): Claude Code only. Pure.
pub fn cloud_plan_option(harness: HarnessId, cloud: bool, computer: bool) -> Option<&'static str> {
    (harness == HarnessId::ClaudeCode && (cloud || computer)).then_some("Use my Claude plan")
}

/// Under a card of the fallback Cloud entry (Cloud on, no computer yet):
/// what Cloud keeps for the agent, and where a ChatGPT plan signs in
/// (docs/design/agent-sign-in.md §3.4, §3.6). Pure.
pub fn cloud_plan_hint(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::ClaudeCode => Some(
            "Your Claude plan or an API key added here works on all your Cloud machines. \
             A sign-in on a Cloud computer comes first there.",
        ),
        HarnessId::Codex => Some(
            "To use your ChatGPT plan instead, add a Cloud computer in Settings → Cloud \
             and sign in on its card here.",
        ),
        _ => None,
    }
}

/// Under a Cloud computer's Claude Code or Codex card: what its two kinds
/// of account do. Pure.
pub fn computer_keys_hint(harness: HarnessId) -> Option<&'static str> {
    cloud_api_key(harness).map(|_| match harness {
        HarnessId::ClaudeCode => {
            "Your Claude plan and API keys work on all your Cloud machines. A sign-in on this \
             computer comes first."
        }
        _ => "API keys work on all your Cloud machines. A sign-in on this computer comes first.",
    })
}

/// What a card's add row offers: the sign-ins, and whether it takes an API
/// key too. `cloud`: the fallback Cloud entry, which keeps keys only;
/// `computer`: a Cloud computer, which takes both; `own_empty`: the device
/// has no account of its own for the agent (the Cloud keys don't count). A
/// one-login agent with a sign-in has none to add. Pure.
pub fn add_choices(
    harness: HarnessId,
    cloud: bool,
    computer: bool,
    own_empty: bool,
) -> (Vec<LoginOption>, Option<(VaultProvider, &'static str)>) {
    let api_key = (cloud || computer)
        .then(|| cloud_api_key(harness))
        .flatten();
    let options = if cloud || !(own_empty || !keeps_one_login(harness)) {
        Vec::new()
    } else {
        login_options(harness)
    };
    (options, api_key)
}

/// Whether a row is a Cloud API key (kept by the vault, `provider:slot`)
/// rather than one of the device's own accounts. Pure.
pub fn is_cloud_key(account: &AgentAccount) -> bool {
    account
        .id
        .split_once(':')
        .and_then(|(provider, _)| VaultProvider::parse(provider))
        .is_some_and(|provider| {
            matches!(
                provider,
                VaultProvider::AnthropicKey | VaultProvider::OpenaiKey
            )
        })
}

/// The API key a Cloud provider card also takes: (vault provider, field
/// label). `None` for providers Cloud doesn't run. Pure.
pub fn cloud_api_key(harness: HarnessId) -> Option<(VaultProvider, &'static str)> {
    match harness {
        HarnessId::ClaudeCode => Some((VaultProvider::AnthropicKey, "Anthropic API key")),
        HarnessId::Codex => Some((VaultProvider::OpenaiKey, "OpenAI API key")),
        _ => None,
    }
}

/// Accounts of one provider, in the engine's order (slot creation). No
/// active-first re-sort: switching accounts must not move the switched-to
/// card — the Active badge already says which one is live, and a list that
/// reshuffles under the click reads as broken. Pure.
pub fn provider_accounts(
    snapshot: &AgentAccountsSnapshot,
    harness: HarnessId,
) -> Vec<&AgentAccount> {
    snapshot
        .accounts
        .iter()
        .filter(|a| a.harness == harness)
        .collect()
}

/// What an account row offers. Pure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowActions {
    /// Clicking the row (or the menu) switches to it.
    pub switch: bool,
    /// It has no working login: clicking it signs it in again.
    pub sign_in: bool,
    /// Remove account. Never the CLI's own login on its device, which is
    /// the CLI's to sign out.
    pub remove: bool,
}

pub fn row_actions(account: &AgentAccount) -> RowActions {
    let switch = !account.active && account.switchable;
    RowActions {
        switch,
        sign_in: account.sign_in_needed,
        remove: (account.switchable || account.sign_in_needed) && !account.device_login,
    }
}

/// The optimistic half of a switch: `account` becomes the live login of its
/// group — its agent, or for agents that keep a login per model provider,
/// that provider — and every other group keeps its own. Pure.
pub fn mark_switched(snapshot: &mut AgentAccountsSnapshot, account: &AgentAccount) {
    for row in snapshot.accounts.iter_mut() {
        if row.harness == account.harness && row.provider == account.provider {
            row.active = row.id == account.id;
        }
    }
}

/// One mini meter line of the usage column: label, a short bar, percent.
/// The reset moment rides the row's tooltip instead of taking a column.
pub(crate) fn render_usage_meter(
    window: &halterio_proto::AgentUsageWindow,
    theme: &Theme,
) -> AnyElement {
    let fraction = window.used_fraction.clamp(0.0, 1.0);
    let level = usage_level(fraction);
    let fill = usage_color(level, theme).opacity(match level {
        UsageLevel::Normal => 0.8,
        _ => 0.9,
    });
    div()
        .h(px(16.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .text_size(crate::typography::ui_rems(11.5))
        .child(
            div()
                .w(px(USAGE_LABEL_WIDTH))
                .flex_none()
                .truncate()
                .text_color(theme.text_muted)
                .child(SharedString::from(window.label.clone())),
        )
        .child(
            div()
                .w(px(USAGE_BAR_WIDTH))
                .flex_none()
                .h(px(4.0))
                .rounded_full()
                .overflow_hidden()
                .bg(theme.wash(0.08))
                .when(fraction > 0.0, |el| {
                    el.child(
                        div()
                            .h_full()
                            // A 1.5% floor keeps tiny non-zero usage
                            // visible (halterio `max(used, 1.5)%`).
                            .w(gpui::relative(fraction.max(0.015)))
                            .rounded_full()
                            .bg(fill),
                    )
                }),
        )
        .child(
            div()
                .w(px(USAGE_PERCENT_WIDTH))
                .flex_none()
                .text_right()
                .text_color(match level {
                    UsageLevel::Normal => theme.text_muted,
                    _ => usage_color(level, theme),
                })
                .child(SharedString::from(format!(
                    "{}%",
                    (fraction * 100.0).round() as u32
                ))),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Entity
// ---------------------------------------------------------------------------

/// One sign-in, whichever provider: started, then waiting on the browser
/// (or on a pasted code), until it lands or fails.
struct LoginFlow {
    harness: HarnessId,
    /// The model provider signed in to, for per-provider agents.
    provider: Option<&'static str>,
    /// Which start this is — replies to a cancelled or superseded attempt
    /// must not touch the current one.
    attempt: u64,
    /// Known once StartAgentLogin replied.
    login_id: Option<String>,
    /// The sign-in page, once known (the start reply, or a later poll).
    url: Option<String>,
    /// The page that shows a code to paste instead, when the sign-in takes
    /// one (Claude Code's `claude auth login`).
    paste_url: Option<String>,
    /// A device-code sign-in's one-time code, entered on `url` in any
    /// browser (`codex login --device-auth` on another computer).
    user_code: Option<String>,
    /// The row signed in again (Claude Code: into that account's own config
    /// home); `None` adds an account.
    account_id: Option<String>,
    step: LoginStep,
}

#[derive(Debug, Clone, PartialEq)]
enum LoginStep {
    /// Starting, then waiting for the browser to reach the loopback callback.
    Browser { message: Option<SharedString> },
    /// Waiting for the code the sign-in page shows: Claude Code's fallback
    /// when the browser can't reach its callback.
    PasteCode {
        submitting: bool,
        error: Option<SharedString>,
    },
    /// The start, a poll, or the provider failed — shown with Retry.
    Failed { message: SharedString },
}

impl LoginFlow {
    fn title(&self) -> String {
        if self.provider == Some(CLOUD_PLAN) {
            return "Use your Claude plan on Cloud".into();
        }
        let option = login_options(self.harness)
            .into_iter()
            .find(|option| option.provider == self.provider);
        match option {
            Some(LoginOption {
                provider: Some(_),
                label,
            }) => format!("Sign in to {label} for {}", provider_name(self.harness)),
            _ => format!("Sign in to {}", provider_name(self.harness)),
        }
    }

    /// The Browser step's progress line.
    fn status(&self) -> SharedString {
        match &self.step {
            LoginStep::Browser {
                message: Some(message),
            } => message.clone(),
            LoginStep::Browser { .. } if self.user_code.is_some() => {
                "Waiting for you to enter the code…".into()
            }
            LoginStep::Browser { .. } if self.url.is_some() => {
                "Waiting for you to finish in the browser…".into()
            }
            _ => "Starting sign-in…".into(),
        }
    }
}

/// Cloud's inline API-key field under a provider's accounts.
struct ApiKeyEntry {
    harness: HarnessId,
    input: Entity<ComposerInput>,
    saving: bool,
    error: Option<SharedString>,
    focus_pending: bool,
    _events: Subscription,
}

/// The last accounts list per target device (`None` = this device), shared
/// by every accounts view so a re-opened Settings paints instantly and
/// revalidates in place instead of flashing a skeleton.
#[derive(Default)]
pub(crate) struct AccountsSnapshotCache(
    pub(crate) std::collections::HashMap<Option<String>, AgentAccountsSnapshot>,
);

impl gpui::Global for AccountsSnapshotCache {}

pub struct AccountsPage {
    state: Entity<AppState>,
    embedded: bool,
    embedded_harness: Option<HarnessId>,
    scroll: widgets::PageScroll,
    /// Which device's logins are shown; `None` = this device (no passthrough).
    /// Retargeted by the page-header device switcher (halterio parity: the
    /// accounts RPCs are relay-forwardable, CLI logins are per-device).
    target_device: Option<String>,
    device_select: widgets::SelectState,
    snapshot: Loadable<AgentAccountsSnapshot>,
    /// A list is in flight over an already-painted snapshot.
    refreshing: bool,
    /// Account id with an in-flight Switch/Forget.
    busy_account: Option<String>,
    /// The account whose `⋯` actions menu is open.
    row_menu: popover::Popup<String>,
    login: Option<LoginFlow>,
    login_attempts: u64,
    api_key: Option<ApiKeyEntry>,
    error: Option<SharedString>,
    code_input: Entity<ComposerInput>,
    load_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    _observe: Subscription,
    _code_events: Subscription,
}

impl AccountsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self::new_with_layout(state, false, None, None, cx)
    }

    pub fn new_embedded(
        state: Entity<AppState>,
        target_device: Option<String>,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_layout(state, true, target_device, Some(harness), cx)
    }

    fn new_with_layout(
        state: Entity<AppState>,
        embedded: bool,
        target_device: Option<String>,
        embedded_harness: Option<HarnessId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        let code_input = cx.new(|cx| ComposerInput::new(paste_copy(HarnessId::ClaudeCode).2, cx));
        let code_events = cx.subscribe(&code_input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_code(cx);
            }
        });
        let mut page = Self {
            state,
            embedded,
            embedded_harness,
            scroll: widgets::PageScroll::default(),
            target_device,
            device_select: widgets::SelectState::default(),
            snapshot: Loadable::Idle,
            refreshing: false,
            busy_account: None,
            row_menu: popover::Popup::default(),
            login: None,
            login_attempts: 0,
            api_key: None,
            error: None,
            code_input,
            load_task: None,
            action_task: None,
            poll_task: None,
            _observe: observe,
            _code_events: code_events,
        };
        // Paint from the last list (this session) or the engine's persisted
        // usage, then force one probe to update in place — the skeleton only
        // ever shows on a genuinely first load.
        page.load(force_usage_for(LoadTrigger::Mount), cx);
        page
    }

    /// Fixtures: Claude Code's sign-in dialog, waiting on the browser, or
    /// (`paste`) on a code. Starts nothing and opens no browser.
    #[doc(hidden)]
    pub fn fixture_claude_sign_in(&mut self, paste: bool, cx: &mut Context<Self>) {
        let page = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=\
                    https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
        self.fixture_sign_in(HarnessId::ClaudeCode, None, page, true, paste, None, cx);
    }

    /// Fixtures: an agent's sign-in dialog for `provider` on `page`, waiting
    /// on the browser (and on `user_code`, for a device code), or (`paste`)
    /// on a pasted code where the sign-in takes one (`pastes`). Starts
    /// nothing and opens no browser.
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn fixture_sign_in(
        &mut self,
        harness: HarnessId,
        provider: Option<&'static str>,
        page: &str,
        pastes: bool,
        paste: bool,
        user_code: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.code_input.update(cx, |input, cx| {
            input.set_placeholder(paste_copy(harness).2, cx)
        });
        self.login = Some(LoginFlow {
            harness,
            provider,
            attempt: 0,
            login_id: Some("fixture".into()),
            url: Some(page.into()),
            paste_url: pastes.then(|| page.into()),
            user_code: user_code.map(str::to_string),
            account_id: None,
            step: if paste && pastes {
                LoginStep::PasteCode {
                    submitting: false,
                    error: None,
                }
            } else {
                LoginStep::Browser { message: None }
            },
        });
        cx.notify();
    }

    /// Fixture: Codex signing in on another computer with a device code.
    /// Starts nothing and opens no browser.
    #[doc(hidden)]
    pub fn fixture_codex_device_code(&mut self, cx: &mut Context<Self>) {
        self.target_device = Some("dev-studio".into());
        self.login = Some(LoginFlow {
            harness: HarnessId::Codex,
            provider: None,
            attempt: 0,
            login_id: Some("fixture".into()),
            url: Some("https://auth.openai.com/codex/device".into()),
            paste_url: None,
            user_code: Some("8GT2-45XAV".into()),
            account_id: None,
            step: LoginStep::Browser { message: None },
        });
        cx.notify();
    }

    /// Fixtures: show `snapshot` as the loaded list, with the `⋯` menu of
    /// row `menu` open. Loads nothing.
    #[doc(hidden)]
    pub fn fixture_accounts(
        &mut self,
        snapshot: AgentAccountsSnapshot,
        menu: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.load_task = None;
        self.refreshing = false;
        self.snapshot = Loadable::Ready(snapshot);
        if let Some(id) = menu {
            self.row_menu.open(id);
        }
        cx.notify();
    }

    /// Retarget the page at another device's logins: every accounts RPC is
    /// relay-forwardable, so the whole page — list, usage probes, switch,
    /// forget, login flows — follows the passthrough.
    pub(crate) fn set_target_device(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        widgets::close_select(self, |page: &mut Self| &mut page.device_select, cx);
        if self.target_device == target {
            cx.notify();
            return;
        }
        self.target_device = target;
        // A different device = a different accounts world: drop in-flight
        // login/action state and reload with a forced usage probe (the new
        // device's cache is cold).
        self.login = None;
        self.api_key = None;
        self.busy_account = None;
        self.error = None;
        self.load(force_usage_for(LoadTrigger::Mount), cx);
    }

    pub(crate) fn set_embedded_harness(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if self.embedded_harness != Some(harness) {
            self.embedded_harness = Some(harness);
            self.login = None;
            self.api_key = None;
            self.error = None;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn embedded_harness(&self) -> Option<HarnessId> {
        self.embedded_harness
    }

    /// (API key field open, sign-in started).
    #[cfg(test)]
    pub(crate) fn adding(&self) -> (bool, bool) {
        (self.api_key.is_some(), self.login.is_some())
    }

    /// Whether the page shows Cloud's accounts (kept by the vault).
    fn targets_cloud(&self) -> bool {
        self.target_device.as_deref() == Some(CLOUD_ACCOUNTS_DEVICE)
    }

    /// Whether the page shows a Cloud computer's accounts: its own sign-ins
    /// plus the Cloud API keys.
    fn targets_cloud_computer(&self, cx: &gpui::App) -> bool {
        self.target_device
            .as_deref()
            .is_some_and(|id| self.state.read(cx).is_cloud_computer(id))
    }

    /// [`Self::params`] for the list and a row's switch or removal: on a
    /// Cloud computer they cover the Cloud API keys too (`cloudKeys`).
    fn account_params(&self, value: serde_json::Value, cx: &gpui::App) -> serde_json::Value {
        let mut value = self.params(value);
        if self.targets_cloud_computer(cx)
            && let Some(object) = value.as_object_mut()
        {
            object.insert("cloudKeys".into(), serde_json::json!(true));
        }
        value
    }

    /// [`Self::params`] for a sign-in's own calls. A Claude plan for Cloud
    /// ([`CLOUD_PLAN`]) is made on this computer and kept by the vault, so
    /// its calls go to Cloud whichever card started it.
    fn login_params(&self, cloud_plan: bool, value: serde_json::Value) -> serde_json::Value {
        if !cloud_plan {
            return self.params(value);
        }
        let mut value = value;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "targetDeviceId".into(),
                serde_json::json!(CLOUD_ACCOUNTS_DEVICE),
            );
        }
        value
    }

    /// Whether the open sign-in is a Claude plan for Cloud.
    fn login_is_cloud_plan(&self) -> bool {
        self.login
            .as_ref()
            .is_some_and(|flow| flow.provider == Some(CLOUD_PLAN))
    }

    /// Params with the `targetDeviceId` passthrough merged in.
    fn params(&self, value: serde_json::Value) -> serde_json::Value {
        let mut value = value;
        if let (Some(target), Some(object)) = (&self.target_device, value.as_object_mut()) {
            object.insert("targetDeviceId".into(), serde_json::json!(target));
        }
        value
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// The page-header device switcher (halterio device-switcher.tsx): a quiet
    /// trigger — platform glyph · name · presence dot · sort glyph — opening a
    /// dropdown of every registered device. Selecting one retargets the page.
    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::icons::{self, icon};
        let (mut devices, local_id) = {
            let s = self.state.read(cx);
            // Cloud's accounts are on Providers (the legacy page lists
            // devices only).
            (
                s.provider_devices().cloned().collect::<Vec<_>>(),
                s.local_device_id.clone(),
            )
        };
        // Stable row order (registration time, then id) — halterio's switcher
        // sorts the same way so rows never reshuffle on heartbeats.
        devices.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let effective = self.target_device.clone().or_else(|| local_id.clone());
        let now = chrono::Utc::now();
        // Local device = no passthrough (calls stay direct).
        let mut targets: Vec<Option<String>> = Vec::new();
        let mut options = Vec::new();
        for device in &devices {
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let glyph = crate::cloud::device_glyph(&device.id, &device.platform);
            let muted = theme.text_muted;
            let option = widgets::SelectOption::new(device.name.clone()).leading(move || {
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            // A sleeping Cloud device says so; it wakes when asked.
            let presence = self.state.read(cx).device_presence(&device.id, now);
            options.push(if is_local {
                option.detail("You")
            } else if matches!(
                presence,
                crate::cloud::Presence::Asleep | crate::cloud::Presence::Waking
            ) {
                option.detail(presence.label())
            } else {
                option
            });
            targets.push((!is_local).then(|| device.id.clone()));
        }
        let selected = match devices
            .iter()
            .position(|d| Some(d.id.as_str()) == effective.as_deref())
        {
            Some(ix) => ix,
            // Not registered (yet): keep the current target reachable.
            None => {
                let muted = theme.text_muted;
                options.push(widgets::SelectOption::new("This device").leading(move || {
                    icon(icons::LAPTOP)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(muted)
                        .into_any_element()
                }));
                targets.push(self.target_device.clone());
                options.len() - 1
            }
        };
        widgets::select(
            "accounts-device-switcher",
            "Device",
            theme,
            |page: &mut Self| &mut page.device_select,
        )
        .options(options, selected)
        .menu_width(260.0)
        .heading("Devices")
        .on_select(move |page, ix, _, cx| {
            if let Some(target) = targets.get(ix) {
                page.set_target_device(target.clone(), cx);
            }
        })
        .render(&self.device_select, cx)
        .into_any_element()
    }

    /// Stale-while-revalidate: a painted snapshot stays on screen while the
    /// list runs. With nothing to paint yet, a forced load first takes the
    /// engine's plain list (last known usage, no network) so rows appear at
    /// once, then the probed list replaces it.
    fn load(&mut self, force_usage: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.snapshot = Loadable::Error(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            return;
        };
        let key = self.target_device.clone();
        if !matches!(self.snapshot, Loadable::Ready(_)) {
            self.snapshot = match cx
                .try_global::<AccountsSnapshotCache>()
                .and_then(|cache| cache.0.get(&key))
            {
                Some(cached) => Loadable::Ready(cached.clone()),
                None => Loadable::Loading,
            };
        }
        let paint_first = force_usage && !matches!(self.snapshot, Loadable::Ready(_));
        self.refreshing = true;
        let params = self.account_params(serde_json::json!({ "forceUsage": force_usage }), cx);
        let plain = self.account_params(serde_json::json!({ "forceUsage": false }), cx);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let fetch = |params: serde_json::Value| {
                let engine = engine.clone();
                async move {
                    engine
                        .client()
                        .call(methods::LIST_AGENT_ACCOUNTS, params)
                        .await
                        .map_err(|err| crate::user_error::rpc("load your accounts", &err))
                        .and_then(|value| {
                            serde_json::from_value::<AgentAccountsSnapshot>(value).map_err(
                                |err| crate::user_error::describe("load your accounts", err),
                            )
                        })
                }
            };
            if paint_first && let Ok(snapshot) = fetch(plain).await {
                let key = key.clone();
                this.update(cx, |page, cx| {
                    cx.default_global::<AccountsSnapshotCache>()
                        .0
                        .insert(key, snapshot.clone());
                    page.snapshot = Loadable::Ready(snapshot);
                    cx.notify();
                })
                .ok();
            }
            let result = fetch(params).await;
            this.update(cx, |page, cx| {
                page.refreshing = false;
                match result {
                    Ok(snapshot) => {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(key, snapshot.clone());
                        page.snapshot = Loadable::Ready(snapshot);
                    }
                    // A failed revalidation keeps the painted rows.
                    Err(err) if matches!(page.snapshot, Loadable::Ready(_)) => {
                        page.error = Some(err.into());
                    }
                    Err(err) => page.snapshot = Loadable::Error(err),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Switch / Forget an account, optimistically: the row changes at once
    /// and the engine's reply (the fresh list) replaces it — no reload, no
    /// spinner, no flicker. A refusal restores the previous list.
    fn account_action(
        &mut self,
        method: &'static str,
        account: &AgentAccount,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let previous = self.snapshot.ready().cloned();
        if let Loadable::Ready(snapshot) = &mut self.snapshot {
            if method == methods::ACTIVATE_AGENT_ACCOUNT {
                mark_switched(snapshot, account);
            } else {
                snapshot.accounts.retain(|row| row.id != account.id);
            }
        }
        self.busy_account = Some(account.id.clone());
        self.error = None;
        // Tolerant param shape: both `id` and `accountId` plus the harness.
        let params = self.account_params(
            serde_json::json!({
                "id": account.id,
                "accountId": account.id,
                "harness": account.harness,
            }),
            cx,
        );
        let key = self.target_device.clone();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                page.busy_account = None;
                match result.map(serde_json::from_value::<AgentAccountsSnapshot>) {
                    Ok(Ok(snapshot)) => {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(key, snapshot.clone());
                        page.snapshot = Loadable::Ready(snapshot);
                    }
                    // An older engine's reply without the list: fetch it.
                    Ok(Err(_)) => page.load(force_usage_for(LoadTrigger::PostAction), cx),
                    Err(err) => {
                        if let Some(previous) = previous {
                            page.snapshot = Loadable::Ready(previous);
                        }
                        let action = if method == methods::ACTIVATE_AGENT_ACCOUNT {
                            "switch accounts"
                        } else {
                            "remove the account"
                        };
                        page.error = Some(crate::user_error::rpc(action, &err).into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- add-account flows ----

    /// Start (or Retry) a sign-in: the same dialog for every provider.
    fn start_login(
        &mut self,
        harness: HarnessId,
        provider: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.start_account_login(harness, provider, None, cx);
    }

    /// [`Self::start_login`], signing the row `account_id` in again instead
    /// of adding an account (Claude Code).
    fn start_account_login(
        &mut self,
        harness: HarnessId,
        provider: Option<&'static str>,
        account_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.login_attempts += 1;
        let attempt = self.login_attempts;
        self.login = Some(LoginFlow {
            harness,
            provider,
            attempt,
            login_id: None,
            url: None,
            paste_url: None,
            user_code: None,
            account_id: account_id.clone(),
            step: LoginStep::Browser { message: None },
        });
        self.poll_task = None;
        self.error = None;
        let mut params = serde_json::json!({ "harness": harness });
        if let Some(object) = params.as_object_mut() {
            if let Some(provider) = provider {
                object.insert("provider".into(), serde_json::json!(provider));
            }
            if let Some(account_id) = account_id {
                object.insert("accountId".into(), serde_json::json!(account_id));
            }
        }
        let params = self.login_params(provider == Some(CLOUD_PLAN), params);
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::START_AGENT_LOGIN, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|value| {
                    serde_json::from_value::<AgentLoginStart>(value).map_err(|e| e.to_string())
                });
            this.update(cx, |page, cx| page.apply_start(attempt, result, cx))
                .ok();
        }));
        cx.notify();
    }

    /// Fold a StartAgentLogin reply into the flow `attempt` (if still open).
    fn apply_start(
        &mut self,
        attempt: u64,
        result: Result<AgentLoginStart, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self.login.as_mut().filter(|flow| flow.attempt == attempt) else {
            return;
        };
        match result {
            Ok(start) => {
                if !start.url.is_empty() {
                    open_login_url(&start.url, cx);
                    flow.url = Some(start.url.clone());
                }
                flow.login_id = Some(start.login_id);
                flow.paste_url = start.paste_url;
                flow.user_code = start.user_code;
                match start.mode {
                    AgentLoginMode::PasteCode => {
                        flow.step = LoginStep::PasteCode {
                            submitting: false,
                            error: None,
                        };
                        let placeholder = paste_copy(flow.harness).2;
                        self.code_input.update(cx, |input, cx| {
                            input.set_placeholder(placeholder, cx);
                            input.set_text("", cx);
                        });
                    }
                    AgentLoginMode::Browser => self.spawn_poll(cx),
                }
            }
            Err(error) => {
                flow.step = LoginStep::Failed {
                    message: crate::user_error::describe("start the sign-in", &error).into(),
                };
            }
        }
        cx.notify();
    }

    fn submit_code(&mut self, cx: &mut Context<Self>) {
        let cloud_plan = self.login_is_cloud_plan();
        let Some(LoginFlow {
            login_id: Some(login_id),
            step: LoginStep::PasteCode { submitting, .. },
            attempt,
            ..
        }) = &mut self.login
        else {
            return;
        };
        if *submitting {
            return;
        }
        let code = self.code_input.read(cx).text().trim().to_string();
        if code.is_empty() {
            return;
        }
        let (login_id, attempt) = (login_id.clone(), *attempt);
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        *submitting = true;
        let params = self.login_params(
            cloud_plan,
            serde_json::json!({ "loginId": login_id, "code": code }),
        );
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::COMPLETE_AGENT_LOGIN, params)
                .await;
            this.update(cx, |page, cx| {
                let Some(flow) = page.login.as_mut().filter(|f| f.attempt == attempt) else {
                    return;
                };
                match result {
                    Ok(_) => {
                        page.login = None;
                        page.load(force_usage_for(LoadTrigger::PostLogin), cx);
                    }
                    Err(err) => {
                        flow.step = LoginStep::PasteCode {
                            submitting: false,
                            error: Some(crate::user_error::rpc("sign in", &err).into()),
                        };
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The browser-wait poll loop: PollAgentLogin every 1.5s until the login
    /// lands or fails.
    fn spawn_poll(&mut self, cx: &mut Context<Self>) {
        let Some(LoginFlow {
            login_id: Some(login_id),
            attempt,
            ..
        }) = &self.login
        else {
            return;
        };
        let attempt = *attempt;
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.login_params(
            self.login_is_cloud_plan(),
            serde_json::json!({ "loginId": login_id }),
        );
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let result = engine
                    .client()
                    .call(methods::POLL_AGENT_LOGIN, params.clone())
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|value| {
                        serde_json::from_value::<AgentLoginPoll>(value)
                            .map_err(|_| "malformed reply".to_string())
                    });
                match this.update(cx, |page, cx| page.apply_poll(attempt, result, cx)) {
                    Ok(false) => {}
                    Ok(true) | Err(_) => break,
                }
            }
        }));
    }

    /// Fold one poll into the flow `attempt`. `true` once polling is over —
    /// the login landed (the list reloads and shows it), failed (the dialog
    /// says why and offers Retry), or the dialog is gone. Never a silent
    /// reset: every ending either shows the account or an error.
    fn apply_poll(
        &mut self,
        attempt: u64,
        result: Result<AgentLoginPoll, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(flow) = self.login.as_mut().filter(|flow| flow.attempt == attempt) else {
            return true;
        };
        let finished = match result {
            Ok(poll) => match poll.status {
                AgentLoginStatus::Done => {
                    self.login = None;
                    self.load(force_usage_for(LoadTrigger::PostLogin), cx);
                    true
                }
                AgentLoginStatus::Error => {
                    flow.step = LoginStep::Failed {
                        message: poll
                            .message
                            .unwrap_or_else(|| "The sign-in failed.".to_string())
                            .into(),
                    };
                    true
                }
                // A code is being pasted: the poll only watches for the end.
                AgentLoginStatus::Pending if matches!(flow.step, LoginStep::PasteCode { .. }) => {
                    false
                }
                AgentLoginStatus::Pending => {
                    // A page learned after the start (Antigravity prints its
                    // own once its server is up): open it once.
                    if let Some(url) = poll.url.filter(|url| flow.url.as_ref() != Some(url)) {
                        open_login_url(&url, cx);
                        flow.url = Some(url);
                    }
                    // A device code shows as itself, not as the line older
                    // apps get ("Enter the code … when asked.").
                    let message = match poll.user_code {
                        Some(code) => {
                            flow.user_code = Some(code);
                            None
                        }
                        None => poll.message.map(Into::into),
                    };
                    flow.step = LoginStep::Browser { message };
                    false
                }
            },
            Err(error) => {
                flow.step = LoginStep::Failed {
                    message: crate::user_error::describe("follow the sign-in", &error).into(),
                };
                true
            }
        };
        cx.notify();
        finished
    }

    /// The browser can't reach the sign-in's callback (another device, a
    /// blocked port): open the page that shows a code and take it here. The
    /// poll keeps running, so a browser that lands after all still finishes.
    fn use_paste_code(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.login.as_mut() else {
            return;
        };
        let (Some(paste_url), LoginStep::Browser { .. }) = (flow.paste_url.clone(), &flow.step)
        else {
            return;
        };
        // Pi's paste takes the address of the page already open.
        if flow.url.as_deref() != Some(paste_url.as_str()) {
            open_login_url(&paste_url, cx);
        }
        flow.url = Some(paste_url);
        flow.step = LoginStep::PasteCode {
            submitting: false,
            error: None,
        };
        let placeholder = paste_copy(flow.harness).2;
        self.code_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
            input.set_text("", cx);
        });
        cx.notify();
    }

    fn cancel_login(&mut self, cx: &mut Context<Self>) {
        let cloud_plan = self.login_is_cloud_plan();
        let login_id = match self.login.take() {
            // A failed login is already over engine-side.
            Some(LoginFlow {
                login_id: Some(login_id),
                step: LoginStep::Browser { .. } | LoginStep::PasteCode { .. },
                ..
            }) => Some(login_id),
            _ => None,
        };
        self.poll_task = None;
        if let (Some(login_id), Some(engine)) = (login_id, self.state.read(cx).engine().cloned()) {
            let params =
                self.login_params(cloud_plan, serde_json::json!({ "loginId": login_id }));
            self.action_task = Some(cx.spawn(async move |_, _| {
                if let Err(err) = engine
                    .client()
                    .call(methods::CANCEL_AGENT_LOGIN, params)
                    .await
                {
                    tracing::debug!(error = %err, "CancelAgentLogin failed (best-effort)");
                }
            }));
        }
        cx.notify();
    }

    /// Escape that reached Settings unclaimed cancels an open login first,
    /// so it never closes Settings under the dialog. Returns whether it did.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.api_key.take().is_some() {
            cx.notify();
            return true;
        }
        if self.login.is_none() {
            return false;
        }
        self.cancel_login(cx);
        true
    }

    // ---- Cloud API keys ----

    pub(crate) fn open_api_key(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let Some((_, label)) = cloud_api_key(harness) else {
            return;
        };
        let input = cx.new(|cx| {
            ComposerInput::new(label, cx)
                .with_single_line()
                .with_masked()
        });
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.save_api_key(cx);
            }
        });
        self.api_key = Some(ApiKeyEntry {
            harness,
            input,
            saving: false,
            error: None,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    /// Store the key for Cloud. It becomes Cloud's active key for the agent,
    /// so Cloud machines without a sign-in of their own use it from their
    /// next turn.
    fn save_api_key(&mut self, cx: &mut Context<Self>) {
        let (engine, device) = {
            let state = self.state.read(cx);
            let device = state
                .cloud_status
                .as_ref()
                .and_then(|status| status.device_id.clone())
                .or_else(|| state.cloud_account_device().map(|d| d.id.clone()));
            (state.engine().cloned(), device)
        };
        let Some(entry) = self.api_key.as_mut() else {
            return;
        };
        if entry.saving {
            return;
        }
        let Some((provider, _)) = cloud_api_key(entry.harness) else {
            return;
        };
        let key = entry.input.read(cx).text().trim().to_string();
        let problem = if key.is_empty() {
            Some("Paste a key first.")
        } else if device.is_none() {
            Some("Turn Cloud on in Settings → Cloud first.")
        } else {
            None
        };
        let (Some(engine), Some(device), None) = (engine, device, problem) else {
            entry.error = problem.map(Into::into);
            cx.notify();
            return;
        };
        entry.saving = true;
        entry.error = None;
        let params = serde_json::json!({
            "provider": provider.as_str(),
            "key": key,
            "authorizedDevices": [device],
        });
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::VAULT_PUT_API_KEY, params)
                .await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(_) => {
                        page.api_key = None;
                        page.load(force_usage_for(LoadTrigger::PostAction), cx);
                    }
                    Err(error) => {
                        if let Some(entry) = page.api_key.as_mut() {
                            entry.saving = false;
                            entry.error = Some(crate::user_error::describe("save the API key", &error).into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The masked key field, under the card's add row.
    fn render_api_key_entry(
        &self,
        harness: HarnessId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.api_key.as_ref().filter(|e| e.harness == harness)?;
        let saving = entry.saving;
        Some(
            div()
                .pb(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().min_w(px(160.0)).child(popover::dialog_field(
                            entry.input.clone().into_any_element(),
                        )))
                        .child(
                            widgets::action_button(theme, widgets::ActionTone::Quiet)
                                .id("accounts-api-key-cancel")
                                .role(gpui::Role::Button)
                                .tab_index(0)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.api_key = None;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            widgets::action_button(theme, widgets::ActionTone::Solid)
                                .id("accounts-api-key-save")
                                .role(gpui::Role::Button)
                                .tab_index(0)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .when(saving, |el| el.opacity(0.5))
                                .when(!saving, |el| {
                                    el.on_click(cx.listener(|page, _, _, cx| page.save_api_key(cx)))
                                })
                                .child(if saving { "Saving…" } else { "Save key" }),
                        ),
                )
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(
                            "Stored encrypted in your account. Every Cloud machine can use it.",
                        )),
                )
                .when_some(entry.error.clone(), |el, error| {
                    el.child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.danger_muted.opacity(0.9))
                            .child(error),
                    )
                })
                .into_any_element(),
        )
    }

    /// Sign in with the provider's first option (a failed run's "Log in").
    /// On Cloud, which stores API keys only, it opens the key field instead:
    /// a sign-in there could only fail.
    pub(crate) fn start_first_login(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if self.targets_cloud() {
            self.open_api_key(harness, cx);
            return;
        }
        let provider = login_options(harness)
            .first()
            .and_then(|option| option.provider);
        self.start_login(harness, provider, cx);
    }

    fn retry_login(&mut self, cx: &mut Context<Self>) {
        if let Some((harness, provider, account_id)) = self
            .login
            .as_ref()
            .map(|f| (f.harness, f.provider, f.account_id.clone()))
        {
            self.start_account_login(harness, provider, account_id, cx);
        }
    }

    /// Sign a row with no working login in again (Claude Code runs its own
    /// sign-in into that account's config home).
    fn sign_in_again(&mut self, account: &AgentAccount, cx: &mut Context<Self>) {
        self.start_account_login(account.harness, None, Some(account.id.clone()), cx);
    }

    // ---- render pieces ----

    /// The quiet note an account shows in its meta line instead of meters.
    /// Render hook for the usage data flow: a reason the probe came back
    /// empty belongs here. A provider without usage gets no note at all.
    fn render_usage_missing(&self, account: &AgentAccount, _theme: &Theme) -> Option<AnyElement> {
        if !reports_usage(account.harness) {
            return None;
        }
        // A Cloud API key has no meter; only a key Cloud can't use says so.
        if is_cloud_key(account) {
            return account
                .usage_error
                .clone()
                .map(|note| div().child(SharedString::from(note)).into_any_element());
        }
        // From a Cloud computer's provider: nothing here can measure it.
        if account.id == halterio_proto::PROVIDER_SIGN_IN_ACCOUNT {
            return None;
        }
        let note = if account.sign_in_needed {
            account
                .usage_error
                .clone()
                .unwrap_or_else(|| "Signed out — sign in again".to_string())
        } else if !account.switchable && switches_accounts(account.harness) {
            match account.harness {
                // Keychain denied: the login is there, its secret isn't.
                HarnessId::ClaudeCode => "Credentials unavailable".to_string(),
                // An opaque token whose account couldn't be looked up.
                _ => "Couldn’t identify this login".to_string(),
            }
        } else if let Some(reason) = &account.usage_error {
            // The engine's reason ("Rate limited by Anthropic — retrying in
            // 2m", "Signed out — sign in again"), not a bare shrug.
            reason.clone()
        } else if self.refreshing {
            "Checking usage…".to_string()
        } else {
            "Usage unavailable".to_string()
        };
        Some(div().child(SharedString::from(note)).into_any_element())
    }

    /// Trailing mark on an expanded provider's "Accounts" label: the app's
    /// mini loader while a list is in flight over painted rows, else nothing.
    fn render_accounts_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !(self.refreshing && matches!(self.snapshot, Loadable::Ready(_))) {
            return None;
        }
        let theme = Theme::of(cx).for_settings_surface();
        Some(
            crate::loaders::ring_spinner("accounts-refreshing", 12.0, theme.text_muted)
                .into_any_element(),
        )
    }

    fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.row_menu);
        }
        cx.notify();
    }

    /// One account row. The list is a single choice, so the row itself says
    /// which account is live: its avatar wears an accent ring and its meta
    /// line reads "In use". Any other row switches when clicked; every row
    /// ends in the same quiet `⋯` menu (Switch / Remove), so the trailing
    /// edge never changes shape between states.
    fn render_account_row(
        &self,
        account: &AgentAccount,
        ix: usize,
        first: bool,
        theme: &Theme,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let email: SharedString = account
            .email
            .clone()
            .or_else(|| account.display_name.clone())
            .unwrap_or_else(|| "Unknown account".into())
            .into();
        let actions = row_actions(account);
        let can_switch = actions.switch;
        // A row with no working login signs in again when clicked instead.
        let sign_in = actions.sign_in && !can_switch;
        let removable = actions.remove;
        let switch_account = account.clone();

        // Personal Claude orgs are named "<email>'s Organization" — noise
        // right under the email itself.
        let organization = account.organization.clone().filter(|org| {
            account
                .email
                .as_deref()
                .is_none_or(|email| !org.starts_with(email))
        });
        let mut meta: Vec<AnyElement> = [account.plan_label.clone(), organization]
            .into_iter()
            .flatten()
            .map(|fragment| div().child(SharedString::from(fragment)).into_any_element())
            .collect();
        if account.active {
            meta.push(
                div()
                    .text_color(theme.accent)
                    .child(SharedString::from("In use"))
                    .into_any_element(),
            );
        }
        // Meters XOR the reason they're missing — the reason joins the meta
        // line, so a failed probe never changes the row's height.
        let usage: AnyElement = if account.usage_windows.is_empty() {
            meta.extend(self.render_usage_missing(account, theme));
            div()
                .w(px(USAGE_COLUMN_WIDTH))
                .flex_none()
                .into_any_element()
        } else {
            // Stale meters of a login that's gone still say so.
            if account.sign_in_needed {
                meta.extend(self.render_usage_missing(account, theme));
            }
            let resets = usage_resets(&account.usage_windows, now);
            div()
                .id(("account-usage", ix))
                .w(px(USAGE_COLUMN_WIDTH))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .tooltip(widgets::text_tooltip(resets))
                .children(
                    account
                        .usage_windows
                        .iter()
                        .take(2)
                        .map(|window| render_usage_meter(window, theme)),
                )
                .into_any_element()
        };

        // Avatar: the account's initial on a soft disc; the live account gets
        // an accent ring with a hairline of air between ring and disc.
        let initial: SharedString = email
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".into())
            .into();
        let avatar = div()
            .flex_none()
            .size(px(32.0))
            .rounded_full()
            .border(px(1.5))
            .border_color(if account.active {
                theme.accent
            } else {
                gpui::transparent_black()
            })
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(25.0))
                    .rounded_full()
                    .bg(theme.wash(0.09))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(11.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if account.active {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(initial),
            );

        let menu_open = self.row_menu.get() == Some(&account.id);
        let menu_account = account.clone();
        let menu_trigger_id = account.id.clone();
        let mut more = widgets::action_button(theme, widgets::ActionTone::Quiet)
            .id(("account-more", ix))
            .w(px(28.0))
            .px_0()
            .justify_center()
            .when(menu_open, |el| el.bg(theme.glass_hover()))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(format!("Actions for {email}"))
            .tooltip(widgets::text_tooltip("Account actions"))
            .aria_expanded(menu_open)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |page, _, _, _| {
                    page.row_menu
                        .note_trigger_press_matching(|open| *open == menu_trigger_id);
                }),
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                if page.row_menu.take_press_was_open() {
                    page.close_row_menu(cx);
                } else {
                    page.row_menu.open(menu_account.id.clone());
                    cx.notify();
                }
            }))
            .child(
                crate::icons::icon(crate::icons::MORE_HORIZONTAL)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            );
        if menu_open {
            let popup = Theme::of(cx).for_popup();
            let switch_from_menu = account.clone();
            let sign_in_from_menu = account.clone();
            let forget_account = account.clone();
            let menu = popover::popover_card(&popup)
                .w(px(208.0))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_row_menu(cx)))
                .when(can_switch, |menu| {
                    menu.child(
                        popover::menu_row(&popup, false, format!("account-menu-switch-{ix}"))
                            .id(("account-menu-switch", ix))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.close_row_menu(cx);
                                page.account_action(
                                    methods::ACTIVATE_AGENT_ACCOUNT,
                                    &switch_from_menu,
                                    cx,
                                );
                            }))
                            .child(SharedString::from("Switch to this account")),
                    )
                })
                .when(account.sign_in_needed, |menu| {
                    menu.child(
                        popover::menu_row(&popup, false, format!("account-menu-sign-in-{ix}"))
                            .id(("account-menu-sign-in", ix))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.close_row_menu(cx);
                                page.sign_in_again(&sign_in_from_menu, cx);
                            }))
                            .child(SharedString::from("Sign in again")),
                    )
                })
                // The CLI's own login on its device is the CLI's to sign out.
                .when(removable, |menu| {
                    menu.child(
                        popover::menu_row(&popup, false, format!("account-menu-remove-{ix}"))
                            .id(("account-menu-remove", ix))
                            .text_color(popup.danger_muted)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.close_row_menu(cx);
                                page.account_action(
                                    methods::FORGET_AGENT_ACCOUNT,
                                    &forget_account,
                                    cx,
                                );
                            }))
                            .child(SharedString::from("Remove account")),
                    )
                })
                .into_any_element();
            more = more.relative().child(popover::anchored_menu_below_end(
                format!("account-menu-{ix}"),
                menu,
                self.row_menu.closing_since(),
            ));
        }
        // Accounts with nothing to offer (an unreadable live login,
        // Antigravity's single login) keep the slot for alignment only.
        let has_actions = can_switch || actions.sign_in || removable;

        let body = div()
            .id(("account-row", ix))
            .mx(px(-10.0))
            .px(px(10.0))
            .py(px(10.0))
            .min_h(px(56.0))
            .rounded(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .when(can_switch, |row| {
                let hover_key = format!("account-row-{ix}-hover");
                row.cursor_pointer()
                    .bg(crate::motion::hover_blend(
                        &hover_key,
                        theme.wash(0.0),
                        theme.wash(0.04),
                    ))
                    .on_hover(crate::motion::hover_listener(hover_key))
                    .tooltip(widgets::text_tooltip("Switch to this account"))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.account_action(methods::ACTIVATE_AGENT_ACCOUNT, &switch_account, cx);
                    }))
            })
            .when(sign_in, |row| {
                let hover_key = format!("account-row-{ix}-hover");
                let account = account.clone();
                row.cursor_pointer()
                    .bg(crate::motion::hover_blend(
                        &hover_key,
                        theme.wash(0.0),
                        theme.wash(0.04),
                    ))
                    .on_hover(crate::motion::hover_listener(hover_key))
                    .tooltip(widgets::text_tooltip("Sign in again"))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.sign_in_again(&account, cx);
                    }))
            })
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(theme, email.clone()).truncate())
                    .when(!meta.is_empty(), |el| {
                        el.child(widgets::meta_line(theme, meta))
                    }),
            )
            .child(usage)
            .child(
                div()
                    .w(px(28.0))
                    .flex_none()
                    .when(has_actions, |slot| slot.child(more)),
            );
        div()
            .when(!self.embedded, |el| el.mx(px(16.0)))
            .when(!first, |el| {
                el.border_t_1().border_color(widgets::row_divider(theme))
            })
            .py(px(2.0))
            .child(body)
            .into_any_element()
    }

    /// A ghost of [`Self::render_account_row`] for an expanded provider:
    /// same geometry, so loaded rows land without a layout jump.
    fn render_embedded_skeleton(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::motion;
        let delta = motion::pulse_delta(&motion::HALTERIO_PULSE, cx.entity_id(), cx);
        let ghost = |w: f32, h: f32| {
            div()
                .flex_none()
                .w(px(w))
                .h(px(h))
                .rounded(px(4.0))
                .bg(theme.wash(0.07))
        };
        let row = |first: bool, dim: bool| {
            div()
                .min_h(px(56.0))
                .py(px(10.0))
                .when(!first, |el| {
                    el.border_t_1().border_color(widgets::row_divider(theme))
                })
                .when(dim, |el| el.opacity(0.6))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(ghost(176.0, 11.0))
                        .child(ghost(48.0, 9.0)),
                )
                .child(
                    div()
                        .w(px(USAGE_COLUMN_WIDTH))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children((0..2).map(|_| {
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(ghost(USAGE_LABEL_WIDTH - 12.0, 8.0))
                                .child(
                                    div()
                                        .w(px(USAGE_BAR_WIDTH))
                                        .h(px(4.0))
                                        .rounded_full()
                                        .bg(theme.wash(0.06)),
                                )
                        })),
                )
                .child(div().w(px(ACCOUNT_ACTION_WIDTH)).flex_none())
        };
        div()
            .child(row(true, false))
            .child(row(false, true))
            .opacity(0.55 + 0.35 * motion::pulse_wave(delta))
            .into_any_element()
    }

    /// A device-code sign-in's code, big enough to read off and type on a
    /// phone, with Copy, and the page it goes into: click it to open it here,
    /// or copy it for a browser on another device.
    fn render_device_code(
        &self,
        theme: &Theme,
        code: String,
        url: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy_action = |id: &'static str, text: String| {
            div()
                .id(id)
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text))
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                }))
                .child(SharedString::from("Copy"))
        };
        let code_row = div()
            .mt(px(14.0))
            .px(px(14.0))
            .py(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(
                div()
                    .id("login-device-code")
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(22.0))
                    .text_color(theme.text)
                    .child(SharedString::from(code.clone())),
            )
            .child(copy_action("login-copy-code", code));
        let page_row = url.map(|url| {
            let open = url.clone();
            div()
                .mt(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .id("login-device-page")
                        .min_w_0()
                        .truncate()
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::ui_rems(12.0))
                        // The app's link treatment, like the sheet's other links.
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .tab_index(0)
                        .role(gpui::Role::Link)
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .on_click(cx.listener(move |_, _, _, cx| open_login_url(&open, cx)))
                        .child(SharedString::from(
                            url.strip_prefix("https://").unwrap_or(&url).to_string(),
                        )),
                )
                .child(copy_action("login-copy-page", url))
        });
        div()
            .flex()
            .flex_col()
            .child(code_row)
            .when_some(page_row, |el, row| el.child(row))
            .into_any_element()
    }

    /// The sign-in dialog — one layout for every provider: what to do in the
    /// browser, a way back to the page, then the progress line (or, on
    /// failure, the reason in the same place), with Cancel — or Close and
    /// Retry — on the right. Claude's paste-code fallback swaps the progress
    /// line for the code field.
    fn render_login_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let red_text = theme.danger_muted.opacity(0.9); // red-300
        let login = self.login.as_ref()?;
        let title = login.title();
        let failed = matches!(login.step, LoginStep::Failed { .. });
        let action = |id: &'static str, tone: widgets::ActionTone, label: &'static str| {
            widgets::text_action(&theme, tone, label)
                .id(id)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
        };
        let copy: SharedString = match login.step {
            LoginStep::PasteCode { .. } => paste_copy(login.harness).0.into(),
            LoginStep::Browser { .. } if login.user_code.is_some() => {
                device_code_copy(login.harness, self.target_device.is_some()).into()
            }
            _ => login_copy(login.harness, login.provider).into(),
        };
        // "Reopen the sign-in page" (halterio: `text-[12px]
        // text-muted-foreground/60 hover:underline`), once there is a page.
        // A device-code sign-in shows its page below, with the code.
        let reopen = login
            .url
            .clone()
            .filter(|_| !failed && login.user_code.is_none())
            .map(|url| {
                widgets::text_link(&theme, "Reopen the sign-in page")
                    .id("login-open-url")
                    .mt(px(6.0))
                    .truncate()
                    .tab_index(0)
                    .role(gpui::Role::Link)
                    .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                    .on_click(cx.listener(move |_, _, _, cx| open_login_url(&url, cx)))
            });
        // "Paste a code instead", while the browser is awaited.
        let paste_instead = login
            .paste_url
            .as_ref()
            .filter(|_| matches!(login.step, LoginStep::Browser { .. }))
            .map(|_| {
                widgets::text_link(&theme, paste_copy(login.harness).1)
                    .id("login-paste-code")
                    .mt(px(4.0))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                    .on_click(cx.listener(|this, _, _, cx| this.use_paste_code(cx)))
            });
        let error_line = |message: SharedString| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(red_text)
                .child(message)
        };
        let progress = div()
            .mt(px(16.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(crate::loaders::ring_spinner(
                "login-poll",
                20.0,
                theme.text_muted,
            ))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child(login.status()),
            );
        let middle: AnyElement = match &login.step {
            LoginStep::Browser { .. } => match login.user_code.clone() {
                Some(code) => div()
                    .flex()
                    .flex_col()
                    .child(self.render_device_code(&theme, code, login.url.clone(), cx))
                    .child(progress)
                    .into_any_element(),
                None => progress.into_any_element(),
            },
            LoginStep::PasteCode { error, .. } => div()
                .mt(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    popover::dialog_field(self.code_input.clone().into_any_element())
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::ui_rems(13.0)),
                )
                .when_some(error.clone(), |el, message| el.child(error_line(message)))
                .into_any_element(),
            LoginStep::Failed { message } => div()
                .mt(px(16.0))
                .child(error_line(message.clone()))
                .into_any_element(),
        };
        let buttons = div()
            .mt(px(16.0))
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(8.0));
        let buttons = match &login.step {
            LoginStep::Browser { .. } => buttons.child(
                action("login-cancel", widgets::ActionTone::Quiet, "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_login(cx))),
            ),
            LoginStep::PasteCode { submitting, .. } => {
                let submitting = *submitting;
                buttons
                    .child(
                        action("login-cancel", widgets::ActionTone::Quiet, "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_login(cx))),
                    )
                    .child(
                        action(
                            "login-submit-code",
                            widgets::ActionTone::Solid,
                            if submitting {
                                "Verifying…"
                            } else {
                                "Add account"
                            },
                        )
                        .when(submitting, |el| el.opacity(0.5))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_code(cx))),
                    )
            }
            LoginStep::Failed { .. } => buttons
                .child(
                    action("login-cancel", widgets::ActionTone::Quiet, "Close")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_login(cx))),
                )
                .child(
                    action("login-retry", widgets::ActionTone::Solid, "Retry")
                        .on_click(cx.listener(|this, _, _, cx| this.retry_login(cx))),
                ),
        };
        let card = popover::dialog_card(&theme)
            .id("add-account-card")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_login(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(8.0)).child(popover::dialog_body(&theme, copy)))
            .children(reopen)
            .children(paste_instead)
            .child(middle)
            .child(buttons)
            .into_any_element();
        Some(popover::modal("add-account-dialog", viewport, card))
    }

    /// A ghost account row (halterio settings.agents.tsx `SkeletonRow`): avatar,
    /// email line, two usage-meter ghosts, a badge — same geometry as the real
    /// row so loaded data lands without a layout jump. `dim` fades row two.
    fn render_skeleton_row(
        &self,
        _id: (&'static str, usize),
        dim: bool,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::motion;
        let delta = motion::pulse_delta(&motion::HALTERIO_PULSE, cx.entity_id(), cx);
        let ghost = |w: gpui::Length, h: f32, round_full: bool| {
            div()
                .w(w)
                .h(px(h))
                .flex_none()
                .map(|el| {
                    if round_full {
                        el.rounded_full()
                    } else {
                        el.rounded(px(4.0))
                    }
                })
                .bg(crate::theme::ink(0.05))
        };
        let meters = div()
            .mt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .children((0..2).map(|_| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(ghost(px(48.0).into(), 9.0, false))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(56.0))
                            .max_w(px(230.0))
                            .h(px(5.0))
                            .rounded_full()
                            .bg(crate::theme::ink(0.04)),
                    )
                    .child(ghost(px(64.0).into(), 9.0, false))
            }));
        let inner = div()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .self_center()
                    .size(px(32.0))
                    .rounded_full()
                    .bg(crate::theme::ink(0.05)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ghost(px(176.0).into(), 13.0, false).max_w(gpui::relative(0.6)))
                    .child(meters),
            )
            .child(div().flex_none().flex().flex_col().items_end().child(ghost(
                px(64.0).into(),
                21.0,
                true,
            )));
        div()
            .px(px(20.0))
            .py(px(14.0))
            .when(!first, |el| el.border_t_1().border_color(theme.border))
            .when(dim, |el| el.opacity(0.6))
            .child(inner.opacity(0.55 + 0.35 * motion::pulse_wave(delta)))
            .into_any_element()
    }
}

impl popover::ScrollRailHost for AccountsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl AccountsPage {
    fn render_embedded_provider(
        &self,
        harness: HarnessId,
        theme: &Theme,
        now: DateTime<Utc>,
        dialog: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let refreshing = self.refreshing || matches!(self.snapshot, Loadable::Loading);
        let content: AnyElement =
            match &self.snapshot {
                Loadable::Idle | Loadable::Loading => self.render_embedded_skeleton(theme, cx),
                Loadable::Error(message) => widgets::error_strip(theme, message.clone())
                    .mt(px(4.0))
                    .id("accounts-inline-retry")
                    .role(gpui::Role::Button)
                    .aria_label("Retry loading accounts")
                    .tab_index(0)
                    .cursor_pointer()
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.load(force_usage_for(LoadTrigger::Retry), cx)
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(SharedString::from("Retry")),
                    )
                    .into_any_element(),
                Loadable::Ready(snapshot) => {
                    let rows: Vec<_> = provider_accounts(snapshot, harness)
                        .into_iter()
                        .enumerate()
                        .map(|(ix, account)| {
                            self.render_account_row(account, ix, ix == 0, theme, now, cx)
                        })
                        .collect();
                    let no_rows = rows.is_empty();
                    // Adding is the list's last row, not a header button —
                    // it sits where the next account will appear. A
                    // one-login agent that is connected has nothing to add.
                    let cloud = self.targets_cloud();
                    let computer = self.targets_cloud_computer(cx);
                    let empty = !provider_accounts(snapshot, harness)
                        .into_iter()
                        .any(|account| !is_cloud_key(account));
                    let (options, api_key) = add_choices(harness, cloud, computer, empty);
                    let api_key = api_key.filter(|_| self.api_key.is_none());
                    let cloud_plan = cloud_plan_option(harness, cloud, computer);
                    let hint = if computer {
                        computer_keys_hint(harness)
                    } else {
                        cloud.then(|| cloud_plan_hint(harness)).flatten()
                    };
                    let plan_first = options.is_empty();
                    let key_first = options.is_empty() && cloud_plan.is_none();
                    let any_add = !options.is_empty() || api_key.is_some() || cloud_plan.is_some();
                    let add_row = any_add.then(|| {
                        div()
                            .py(px(8.0))
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(4.0))
                            .when(!no_rows, |el| {
                                el.border_t_1().border_color(widgets::row_divider(theme))
                            })
                            .children(options.into_iter().enumerate().map(
                                |(ix, option)| {
                                    let label = add_option_label(harness, option, empty);
                                    widgets::action_button(theme, widgets::ActionTone::Quiet)
                                        .id(("accounts-add", ix))
                                        .when(ix == 0, |el| el.ml(px(-10.0)))
                                        .role(gpui::Role::Button)
                                        .aria_label(label.clone())
                                        .tab_index(0)
                                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.start_login(harness, option.provider, cx)
                                        }))
                                        .child(
                                            crate::icons::icon(crate::icons::PLUS)
                                                .size(px(14.0))
                                                .text_color(theme.text_muted),
                                        )
                                        .child(SharedString::from(label))
                                },
                            ))
                            .when_some(cloud_plan, |el, label| {
                                el.child(
                                    widgets::action_button(theme, widgets::ActionTone::Quiet)
                                        .id("accounts-add-cloud-plan")
                                        .role(gpui::Role::Button)
                                        .aria_label(label)
                                        .tab_index(0)
                                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                                        .when(plan_first, |el| el.ml(px(-10.0)))
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.start_login(harness, Some(CLOUD_PLAN), cx)
                                        }))
                                        .child(
                                            crate::icons::icon(crate::icons::PLUS)
                                                .size(px(14.0))
                                                .text_color(theme.text_muted),
                                        )
                                        .child(SharedString::from(label)),
                                )
                            })
                            .when_some(api_key, |el, _| {
                                let label = "Add API key";
                                el.child(
                                    widgets::action_button(theme, widgets::ActionTone::Quiet)
                                        .id("accounts-add-api-key")
                                        .role(gpui::Role::Button)
                                        .aria_label(label.clone())
                                        .tab_index(0)
                                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                                        .when(key_first, |el| el.ml(px(-10.0)))
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.open_api_key(harness, cx)
                                        }))
                                        .child(
                                            crate::icons::icon(crate::icons::KEY_MINIMALISTIC)
                                                .size(px(14.0))
                                                .text_color(theme.text_muted),
                                        )
                                        .child(SharedString::from(label)),
                                )
                            })
                    });
                    div()
                        .flex()
                        .flex_col()
                        .children(rows)
                        .children(add_row)
                        .children(self.render_api_key_entry(harness, theme, cx))
                        .children(hint.map(|hint| {
                            div()
                                .id("accounts-cloud-plan-hint")
                                .pt(px(4.0))
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(hint))
                        }))
                        .into_any_element()
                }
            };
        div()
            .id("accounts-embedded")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(widgets::details_label(theme, "Accounts"))
                    .children(
                        self.render_accounts_status(cx)
                            .map(|status| div().ml(px(6.0)).flex_none().child(status)),
                    )
                    .child(div().flex_1())
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Quiet)
                            .id("accounts-refresh")
                            // Optically align the glyph with the badges'
                            // right edge below.
                            .mr(px(-8.0))
                            .w(px(32.0))
                            .px_0()
                            .justify_center()
                            .when(refreshing, |el| el.opacity(0.5))
                            .role(gpui::Role::Button)
                            .aria_label("Refresh accounts")
                            .tooltip(widgets::text_tooltip("Refresh usage"))
                            .tab_index(0)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.load(force_usage_for(LoadTrigger::Refresh), cx)
                            }))
                            .child(
                                crate::icons::icon(crate::icons::REFRESH)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            ),
                    ),
            )
            .children(match &self.snapshot {
                Loadable::Ready(snapshot) => snapshot
                    .warnings
                    .iter()
                    .filter(|warning| warning.harness == harness)
                    .map(|warning| {
                        widgets::warning_strip(theme, warning.message.clone()).mt(px(4.0))
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .when_some(provider_note(harness), |el, note| {
                el.child(
                    div()
                        .mt(px(4.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(note)),
                )
            })
            .child(content)
            .when_some(dialog, |el, dialog| el.child(dialog))
            .into_any_element()
    }
}

impl Render for AccountsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover fades built here repaint this view alone (motion::fade_owner).
        let _fades = crate::motion::fade_owner(cx.entity_id());
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let now = Utc::now();
        let dialog = self.render_login_dialog(window.viewport_size(), cx);
        if let Some(entry) = self.api_key.as_mut()
            && std::mem::take(&mut entry.focus_pending)
        {
            window.focus(&entry.input.focus_handle(cx), cx);
        }
        if let Some(harness) = self.embedded_harness {
            return self.render_embedded_provider(harness, &theme, now, dialog, cx);
        }
        let refreshing = self.refreshing || matches!(self.snapshot, Loadable::Loading);
        let account_count = self
            .snapshot
            .ready()
            .map(|s| s.accounts.len())
            .filter(|&n| n > 0);

        let provider_icon = |harness: HarnessId| match harness {
            HarnessId::Codex => (crate::icons::OPENAI_MARK, None),
            HarnessId::Cursor => (crate::icons::CURSOR_MARK, None),
            HarnessId::Devin => (crate::icons::DEVIN_MARK, None),
            HarnessId::Grok => (crate::icons::GROK_MARK, None),
            HarnessId::Hermes => (crate::icons::HERMES_MARK, None),
            HarnessId::Pi => (crate::icons::PI_MARK, None),
            HarnessId::Opencode => (crate::icons::OPENCODE_MARK, None),
            HarnessId::Antigravity => (crate::icons::ANTIGRAVITY_MARK, None),
            HarnessId::Copilot => (crate::icons::COPILOT_MARK, None),
            _ => (
                crate::icons::CLAUDE_MARK,
                Some(crate::icons::claude_brand()),
            ),
        };
        // Brand mark inside a 24px centered box (halterio: `grid size-6
        // place-items-center [&_svg]:size-4`).
        let provider_mark = |harness: HarnessId, theme: &Theme| {
            let (mark, tint) = provider_icon(harness);
            div()
                .flex_none()
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    crate::icons::icon(mark)
                        .size(px(16.0))
                        .text_color(tint.unwrap_or(theme.text_muted)),
                )
        };

        // One section per provider (halterio settings.agents.tsx `ProviderSection`):
        // brand header + Add account, then the account rows card.
        let sections: Vec<AnyElement> = match &self.snapshot {
            Loadable::Idle | Loadable::Loading => PROVIDERS
                .into_iter()
                .map(|(harness, name, _cli)| {
                    let skeleton_id = match harness {
                        HarnessId::Codex => "accounts-skeleton-codex",
                        HarnessId::Cursor => "accounts-skeleton-cursor",
                        HarnessId::Antigravity => "accounts-skeleton-antigravity",
                        HarnessId::Grok => "accounts-skeleton-grok",
                        HarnessId::Devin => "accounts-skeleton-devin",
                        HarnessId::Opencode => "accounts-skeleton-opencode",
                        HarnessId::Pi => "accounts-skeleton-pi",
                        HarnessId::Hermes => "accounts-skeleton-hermes",
                        HarnessId::Copilot => "accounts-skeleton-copilot",
                        _ => "accounts-skeleton-claude",
                    };
                    div()
                        .mt(px(32.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .min_h(px(32.0))
                                .pl(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(provider_mark(harness, &theme))
                                .child(
                                    div()
                                        .text_size(crate::typography::ui_rems(14.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.text)
                                        .child(SharedString::from(name)),
                                ),
                        )
                        .child(
                            // Ghost rows shaped like real ones (row two dimmed)
                            // so the card keeps its size while data develops.
                            widgets::section_card(&theme)
                                .mt(px(8.0))
                                .child(self.render_skeleton_row(
                                    (skeleton_id, 0),
                                    false,
                                    true,
                                    &theme,
                                    cx,
                                ))
                                .child(self.render_skeleton_row(
                                    (skeleton_id, 1),
                                    true,
                                    false,
                                    &theme,
                                    cx,
                                )),
                        )
                        .into_any_element()
                })
                .collect(),
            Loadable::Error(message) => {
                let message = message.clone();
                vec![
                    widgets::error_strip(&theme, message)
                        .id("accounts-load-error")
                        .cursor_pointer()
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            // Retry IS the visit's first successful list — force usage.
                            this.load(force_usage_for(LoadTrigger::Retry), cx)
                        }))
                        // On the message's line, at the far end: the same
                        // size and top, so the two share a baseline.
                        .child(
                            div()
                                .flex_none()
                                .ml_auto()
                                .text_color(theme.text_muted)
                                .child(SharedString::from("Click to retry")),
                        )
                        .into_any_element(),
                ]
            }
            Loadable::Ready(snapshot) => {
                let snapshot = snapshot.clone();
                PROVIDERS
                    .into_iter()
                    .map(|(harness, name, cli)| {
                        let accounts = provider_accounts(&snapshot, harness);
                        // EVERY warning renders its own strip (halterio maps them).
                        let warnings: Vec<String> = snapshot
                            .warnings
                            .iter()
                            .filter(|w| w.harness == harness)
                            .map(|w| w.message.clone())
                            .collect();
                        let rows: Vec<AnyElement> = accounts
                            .iter()
                            .enumerate()
                            .map(|(ix, account)| {
                                self.render_account_row(account, ix, ix == 0, &theme, now, cx)
                            })
                            .collect();
                        let add_id: SharedString = format!("add-account-{name}").into();
                        let empty = rows.is_empty();
                        let can_add = empty || !keeps_one_login(harness);
                        let card = widgets::section_card(&theme).mt(px(8.0));
                        let empty_copy = match harness {
                            // Cursor's app login is SEPARATE from `cursor-agent
                            // login` — pointing at the CLI would send users to a
                            // sign-in that does not light this up. Antigravity
                            // has no CLI login at all.
                            HarnessId::Cursor | HarnessId::Antigravity => format!(
                                "{name} isn’t connected on this device — connect it to run \
                                 {name} sessions."
                            ),
                            _ => format!(
                                "No {name} login detected on this device — sign in \
                                 with \u{201C}{cli}\u{201D} or add an account."
                            ),
                        };
                        let card = if empty {
                            card.child(
                                div()
                                    .px(px(16.0))
                                    .py(px(16.0))
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(empty_copy)),
                            )
                        } else {
                            card.children(rows)
                        };
                        // A section like every settings page's: the provider
                        // over its flat card, no outline around the two.
                        div()
                            .mt(px(32.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .min_h(px(32.0))
                                    .pl(px(4.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(provider_mark(harness, &theme))
                                    .child(
                                        div()
                                            .text_size(crate::typography::ui_rems(14.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(SharedString::from(name)),
                                    )
                                    .child(div().flex_1())
                                    .when(can_add, |header| {
                                        header.children(
                                            login_options(harness).into_iter().enumerate().map(
                                                |(ix, option)| {
                                                    let label =
                                                        add_option_label(harness, option, empty);
                                                    widgets::ghost_action(&theme)
                                                        .id((add_id.clone(), ix))
                                                        .tab_index(0)
                                                        .role(gpui::Role::Button)
                                                        .focus_visible(|s| {
                                                            s.border_2()
                                                                .border_color(theme.accent)
                                                                .opacity(1.0)
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.start_login(
                                                                    harness,
                                                                    option.provider,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            crate::icons::icon(
                                                                crate::icons::ADD_CIRCLE,
                                                            )
                                                            .size(px(16.0))
                                                            .text_color(theme.text_muted),
                                                        )
                                                        .child(SharedString::from(label))
                                                },
                                            ),
                                        )
                                    }),
                            )
                            .children(
                                warnings
                                    .into_iter()
                                    .map(|warning| widgets::warning_strip(&theme, warning)),
                            )
                            .children(provider_note(harness).map(|note| {
                                div()
                                    .mt(px(8.0))
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(note))
                            }))
                            .child(card)
                            .into_any_element()
                    })
                    .collect()
            }
        };

        let scrollbar = popover::rail(self, "accounts-page-scrollbar", &theme, cx);
        div()
            .id("accounts-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(16.0, true, true, div()
                    .id("accounts-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll.scroll)
                    .child(
                        widgets::page_column()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(widgets::page_header(&theme, "Accounts", account_count))
                                    .child(div().flex_1())
                                    .child(
                                        // `text-[12.5px]` + leading 16px Refresh icon,
                                        // dimmed while a refresh is in flight (halterio
                                        // `disabled:opacity-50`).
                                        widgets::ghost_action(&theme)
                                            .id("accounts-refresh")
                                            .flex_none()
                                            .text_size(crate::typography::ui_rems(12.5))
                                            .when(refreshing, |el| el.opacity(0.5))
                                            .tab_index(0)
.role(gpui::Role::Button)
.focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
.on_click(cx.listener(|this, _, _, cx| {
                                                this.load(
                                                    force_usage_for(LoadTrigger::Refresh),
                                                    cx,
                                                )
                                            }))
                                            .child(
                                                crate::icons::icon(crate::icons::REFRESH)
                                                    .size(px(16.0))
                                                    .text_color(theme.text_muted),
                                            )
                                            .child(SharedString::from("Refresh")),
                                    )
                                    .child(self.render_device_switcher(&theme, cx)),
                            )
                            .children(sections)
                            // Footer note (halterio: `mt-6 text-[12px] leading-relaxed
                            // text-muted-foreground/60`).
                            .child(
                                div()
                                    .mt(px(24.0))
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .line_height(px(19.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(
                                        "Account changes affect new sessions. On macOS, Claude Code may take about 30 seconds to pick up a switched account.",
                                    )),
                            ),
                    )).fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .when_some(dialog, |el, dialog| el.child(dialog))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_web_and_loopback_login_urls_open() {
        assert!(is_openable_login_url(
            "https://claude.com/cai/oauth/authorize?x=1"
        ));
        assert!(is_openable_login_url("http://localhost:1455/auth/callback"));
        assert!(is_openable_login_url("http://127.0.0.1:8080/"));
        assert!(is_openable_login_url("http://[::1]:9000/cb"));
        assert!(!is_openable_login_url("http://evil.example/login"));
        assert!(!is_openable_login_url("http://localhost.evil.example/"));
        assert!(!is_openable_login_url("http://localhost@evil.example/"));
        assert!(!is_openable_login_url("file:///etc/passwd"));
        assert!(!is_openable_login_url("javascript:alert(1)"));
        assert!(!is_openable_login_url("vscode://extension/x"));
    }

    #[gpui::test]
    fn a_refused_sign_in_link_says_so(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| open_login_url("vscode://extension/x", cx));
        assert_eq!(cx.opened_url(), None);
        let toasts = cx.update(|cx| crate::toast::messages(cx));
        assert!(
            toasts
                .iter()
                .any(|m| m.contains("didn’t open this sign-in link")),
            "{toasts:?}"
        );

        cx.update(|cx| open_login_url("https://claude.com/cai/oauth/authorize", cx));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://claude.com/cai/oauth/authorize")
        );
    }

    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn first_load_of_a_visit_forces_the_usage_probe() {
        // The engine only probes usage when forced (M5c); without forcing on
        // mount, the first Accounts open always rendered "Usage unavailable".
        assert!(force_usage_for(LoadTrigger::Mount));
        // A retry after a failed load is still the visit's first successful
        // list — same requirement.
        assert!(force_usage_for(LoadTrigger::Retry));
        // Explicit refresh and a just-completed login always re-probe.
        assert!(force_usage_for(LoadTrigger::Refresh));
        assert!(force_usage_for(LoadTrigger::PostLogin));
        // Switch/Forget re-lists ride the still-warm 60s cache.
        assert!(!force_usage_for(LoadTrigger::PostAction));
    }

    #[test]
    fn usage_thresholds_match_halterio() {
        assert_eq!(usage_level(0.0), UsageLevel::Normal);
        assert_eq!(usage_level(0.79), UsageLevel::Normal);
        assert_eq!(usage_level(0.80), UsageLevel::Warn);
        assert_eq!(usage_level(0.94), UsageLevel::Warn);
        assert_eq!(usage_level(0.95), UsageLevel::Critical);
        assert_eq!(usage_level(1.0), UsageLevel::Critical);
    }

    #[test]
    fn usage_colors_map_to_theme_accents() {
        let theme = Theme::dark();
        assert_eq!(usage_color(UsageLevel::Normal, &theme), theme.accent);
        assert_eq!(usage_color(UsageLevel::Warn, &theme), theme.warning);
        assert_eq!(usage_color(UsageLevel::Critical, &theme), theme.danger);
    }

    #[test]
    fn reset_formatting_is_absolute() {
        use chrono::Local;
        let now = Utc::now();
        assert_eq!(format_reset(None, now), None);
        // Within ~22h: a local clock time ("resets 3:45 PM").
        let soon = now + TimeDelta::minutes(125);
        assert_eq!(
            format_reset(Some(soon), now),
            Some(format!(
                "resets {}",
                soon.with_timezone(&Local).format("%-I:%M %p")
            ))
        );
        // Within a week: a short weekday ("resets Mon").
        let later = now + TimeDelta::days(3);
        assert_eq!(
            format_reset(Some(later), now),
            Some(format!(
                "resets {}",
                later.with_timezone(&Local).format("%a")
            ))
        );
        // Beyond a week (Codex free tier resets ~monthly): month + day
        // ("resets Sep 14") — a weekday 4 weeks out carries no information.
        let monthly = now + TimeDelta::days(26);
        assert_eq!(
            format_reset(Some(monthly), now),
            Some(format!(
                "resets {}",
                monthly.with_timezone(&Local).format("%b %-d")
            ))
        );
    }

    #[test]
    fn usage_resets_lists_every_window() {
        let now = Utc::now();
        let soon = now + TimeDelta::minutes(125);
        let windows = [
            halterio_proto::AgentUsageWindow {
                label: "Session".into(),
                used_fraction: 0.07,
                resets_at: Some(soon),
            },
            halterio_proto::AgentUsageWindow {
                label: "Week".into(),
                used_fraction: 0.44,
                resets_at: None,
            },
        ];
        assert_eq!(
            usage_resets(&windows, now),
            format!("Session: {} · Week", format_reset(Some(soon), now).unwrap())
        );
        assert_eq!(usage_resets(&[], now), "");
    }

    #[test]
    fn every_sign_in_provider_shares_one_accounts_flow() {
        for harness in [
            HarnessId::ClaudeCode,
            HarnessId::Codex,
            HarnessId::Cursor,
            HarnessId::Antigravity,
            HarnessId::Grok,
            HarnessId::Devin,
            HarnessId::Copilot,
        ] {
            assert!(signs_in(harness), "{harness:?}");
            assert!(add_account_label(harness, true).starts_with("Connect a "));
            assert_eq!(add_account_label(harness, false), "Add account");
            assert!(login_copy(harness, None).starts_with("Finish signing in to "));
            // One login per agent: one add button, no provider param.
            let options = login_options(harness);
            assert_eq!(options.len(), 1, "{harness:?}");
            assert_eq!(options[0].provider, None);
            assert_eq!(add_option_label(harness, options[0], false), "Add account");
        }
        assert_eq!(
            add_account_label(HarnessId::Antigravity, true),
            "Connect a Antigravity account"
        );
        // Every agent with a login of its own has an Accounts section.
        for harness in [HarnessId::Opencode, HarnessId::Pi, HarnessId::Hermes] {
            assert!(signs_in(harness), "{harness:?}");
            assert!(reports_usage(harness));
            for option in login_options(harness) {
                assert!(option.provider.is_some(), "{harness:?} names its provider");
                assert!(login_copy(harness, option.provider).starts_with("Finish signing in"));
            }
        }
        assert!(!signs_in(HarnessId::Mock));
        // Antigravity has no quota to show and keeps a single login.
        assert!(!reports_usage(HarnessId::Antigravity) && reports_usage(HarnessId::Codex));
        assert!(keeps_one_login(HarnessId::Antigravity) && !keeps_one_login(HarnessId::Cursor));
        // So does Copilot, whose token halterio never reads.
        assert!(keeps_one_login(HarnessId::Copilot) && !reports_usage(HarnessId::Copilot));
        assert!(!switches_accounts(HarnessId::Copilot));
        // Hermes rotates its own pool; halterio never switches it, and says so.
        assert!(!switches_accounts(HarnessId::Hermes) && switches_accounts(HarnessId::Grok));
        assert!(provider_note(HarnessId::Hermes).is_some_and(|n| n.contains("hermes auth add")));
        assert!(provider_note(HarnessId::Grok).is_none());
    }

    #[test]
    fn per_provider_agents_offer_one_sign_in_per_provider() {
        let opencode = login_options(HarnessId::Opencode);
        let labels: Vec<_> = opencode.iter().map(|o| o.label).collect();
        assert_eq!(labels, ["ChatGPT", "GitHub Copilot"]);
        assert_eq!(
            add_option_label(HarnessId::Opencode, opencode[0], true),
            "Connect ChatGPT"
        );
        assert_eq!(
            add_option_label(HarnessId::Opencode, opencode[1], false),
            "Add GitHub Copilot account"
        );
        let providers: Vec<_> = login_options(HarnessId::Hermes)
            .iter()
            .map(|o| o.provider.unwrap())
            .collect();
        assert_eq!(providers, ["openai-codex", "nous"]);
        let flow = LoginFlow {
            provider: Some("openai-codex"),
            ..waiting(HarnessId::Pi, 1)
        };
        assert_eq!(flow.title(), "Sign in to ChatGPT for Pi");
        assert_eq!(waiting(HarnessId::Grok, 1).title(), "Sign in to Grok");
    }

    #[test]
    fn claude_rows_offer_sign_in_again_and_never_remove_the_devices_own_login() {
        let row = |active, switchable, sign_in_needed, device_login| {
            let account: AgentAccount = serde_json::from_value(serde_json::json!({
                "id": "a", "harness": "claude-code", "active": active,
                "switchable": switchable, "signInNeeded": sign_in_needed,
                "deviceLogin": device_login,
            }))
            .unwrap();
            row_actions(&account)
        };
        let actions = |switch, sign_in, remove| RowActions {
            switch,
            sign_in,
            remove,
        };
        // The device's own login, in use: nothing to do from here.
        assert_eq!(row(true, true, false, true), actions(false, false, false));
        // Not in use: switch back to it, still no Remove.
        assert_eq!(row(false, true, false, true), actions(true, false, false));
        // Another account: switch and remove.
        assert_eq!(row(false, true, false, false), actions(true, false, true));
        // A saved login from before the upgrade: sign in again, or remove.
        assert_eq!(row(false, false, true, false), actions(false, true, true));
        // The device's own login, refused: sign in again, never remove.
        assert_eq!(row(true, true, true, true), actions(false, true, false));
        // An older engine's row (no new fields) keeps Remove.
        let old: AgentAccount = serde_json::from_value(serde_json::json!({
            "id": "a", "harness": "codex", "active": true, "switchable": true,
        }))
        .unwrap();
        assert!(row_actions(&old).remove);
    }

    #[test]
    fn pi_takes_the_browsers_address_where_claude_takes_a_code() {
        assert!(paste_copy(HarnessId::Pi).0.contains("address bar"));
        assert!(
            paste_copy(HarnessId::Pi)
                .1
                .ends_with("Paste its address instead")
        );
        assert!(
            paste_copy(HarnessId::ClaudeCode)
                .0
                .contains("Claude’s sign-in page")
        );
        assert!(
            paste_copy(HarnessId::ClaudeCode)
                .1
                .ends_with("Paste a code instead")
        );
        assert!(paste_copy(HarnessId::Pi).2.contains("address"));
        let pi: Vec<_> = login_options(HarnessId::Pi)
            .iter()
            .map(|o| o.provider.unwrap())
            .collect();
        assert_eq!(pi, ["openai-codex", "github-copilot"]);
        assert!(login_copy(HarnessId::Pi, Some("github-copilot")).contains("enter the code"));
    }

    #[test]
    fn a_switch_only_moves_the_live_login_within_its_provider_group() {
        let row = |id: &str, harness, provider: Option<&str>, active| AgentAccount {
            id: id.into(),
            harness,
            email: None,
            plan_label: None,
            active,
            usage_windows: vec![],
            usage_fetched_at: None,
            usage_error: None,
            display_name: None,
            organization: None,
            auth_kind: None,
            switchable: true,
            saved_at: None,
            provider: provider.map(str::to_string),
            sign_in_needed: false,
            device_login: false,
        };
        let mut snapshot = AgentAccountsSnapshot {
            project_accounts: Vec::new(),
            accounts: vec![
                row("gpt-a", HarnessId::Opencode, Some("openai"), true),
                row("gpt-b", HarnessId::Opencode, Some("openai"), false),
                row("copilot", HarnessId::Opencode, Some("github-copilot"), true),
                row("grok-a", HarnessId::Grok, None, true),
            ],
            warnings: vec![],
        };
        let target = snapshot.accounts[1].clone();
        mark_switched(&mut snapshot, &target);
        let live: Vec<&str> = snapshot
            .accounts
            .iter()
            .filter(|a| a.active)
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(live, ["gpt-b", "copilot", "grok-a"]);
    }

    fn page(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<AccountsPage> {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            AccountsPage::new_embedded(state, None, HarnessId::Antigravity, cx)
        })
    }

    fn waiting(harness: HarnessId, attempt: u64) -> LoginFlow {
        LoginFlow {
            harness,
            provider: None,
            attempt,
            login_id: Some("login-1".into()),
            url: None,
            paste_url: None,
            user_code: None,
            account_id: None,
            step: LoginStep::Browser { message: None },
        }
    }

    fn poll(status: AgentLoginStatus, message: Option<&str>, url: Option<&str>) -> AgentLoginPoll {
        AgentLoginPoll {
            status,
            message: message.map(str::to_string),
            url: url.map(str::to_string),
            callback_port: None,
            user_code: None,
        }
    }

    /// Codex on another computer signs in with a device code: the dialog
    /// shows the code itself (not the older apps' message line) and says the
    /// page works in any browser.
    #[gpui::test]
    fn a_device_code_sign_in_shows_its_code(cx: &mut gpui::TestAppContext) {
        let copy = device_code_copy(HarnessId::Codex, true);
        assert!(copy.starts_with("Codex signs itself in on that computer."));
        assert!(copy.contains("sign in to ChatGPT"));
        // Grok's device code on this computer says nothing about another one.
        assert_eq!(
            device_code_copy(HarnessId::Grok, false),
            "Open the page in your browser, sign in, and enter this code."
        );
        let window = page(cx);
        window
            .update(cx, |page, _, cx| {
                page.login = Some(waiting(HarnessId::Codex, 1));
                // Not a page this test may open: the start's url stays unset.
                page.apply_start(
                    1,
                    Ok(AgentLoginStart {
                        login_id: "login-1".into(),
                        url: String::new(),
                        mode: AgentLoginMode::Browser,
                        callback_port: None,
                        paste_url: None,
                        user_code: Some("8GT2-45XAV".into()),
                    }),
                    cx,
                );
                let flow = page.login.as_ref().unwrap();
                assert_eq!(flow.user_code.as_deref(), Some("8GT2-45XAV"));
                assert_eq!(flow.status().as_ref(), "Waiting for you to enter the code…");
                // A later poll repeats the code; its legacy message stays out.
                let mut pending = poll(
                    AgentLoginStatus::Pending,
                    Some("Enter the code 8GT2-45XAV when asked."),
                    None,
                );
                pending.user_code = Some("8GT2-45XAV".into());
                assert!(!page.apply_poll(1, Ok(pending), cx));
                let flow = page.login.as_ref().unwrap();
                assert_eq!(flow.step, LoginStep::Browser { message: None });
                assert_eq!(flow.status().as_ref(), "Waiting for you to enter the code…");
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
    }

    #[gpui::test]
    fn a_sign_in_ends_with_the_account_or_an_error_never_a_silent_reset(
        cx: &mut gpui::TestAppContext,
    ) {
        let window = page(cx);
        window
            .update(cx, |page, _, cx| {
                // Starting: the dialog's progress line before any page.
                page.login = Some(waiting(HarnessId::Antigravity, 1));
                let flow = page.login.as_ref().unwrap();
                assert_eq!(flow.title(), "Sign in to Antigravity");
                assert_eq!(flow.status().as_ref(), "Starting sign-in…");
                // The page arrives with a poll: opened once, then waited on.
                let url = "https://accounts.google.com/o/oauth2/auth?x=1";
                assert!(!page.apply_poll(
                    1,
                    Ok(poll(AgentLoginStatus::Pending, None, Some(url))),
                    cx
                ));
                let flow = page.login.as_ref().unwrap();
                assert_eq!(flow.url.as_deref(), Some(url));
                assert_eq!(
                    flow.status().as_ref(),
                    "Waiting for you to finish in the browser…"
                );
                // A reply for an older attempt never touches this one.
                assert!(page.apply_poll(0, Ok(poll(AgentLoginStatus::Done, None, None)), cx));
                assert!(page.login.is_some());
                // An already-signed-in agent finishes at once: the dialog
                // closes and the list reloads to show the account.
                assert!(page.apply_poll(1, Ok(poll(AgentLoginStatus::Done, None, None)), cx));
                assert!(page.login.is_none());

                // A failure stays on screen, in the dialog, with Retry.
                page.login = Some(waiting(HarnessId::Codex, 2));
                assert!(page.apply_poll(
                    2,
                    Ok(poll(
                        AgentLoginStatus::Error,
                        Some("Port 1455 is in use"),
                        None
                    )),
                    cx
                ));
                assert_eq!(
                    page.login.as_ref().unwrap().step,
                    LoginStep::Failed {
                        message: "Port 1455 is in use".into()
                    }
                );
                // So does a lost poll or a start that never got going.
                page.login = Some(waiting(HarnessId::Cursor, 3));
                assert!(page.apply_poll(3, Err("engine gone".into()), cx));
                assert!(matches!(
                    &page.login.as_ref().unwrap().step,
                    LoginStep::Failed { message } if message.starts_with("Couldn’t follow the sign-in")
                ));
                page.login = Some(waiting(HarnessId::ClaudeCode, 4));
                page.apply_start(4, Err("no network".into()), cx);
                assert!(matches!(
                    &page.login.as_ref().unwrap().step,
                    LoginStep::Failed { message } if message.starts_with("Couldn’t start the sign-in")
                ));
                // Closing a failed dialog clears it.
                page.cancel_login(cx);
                assert!(page.login.is_none());
            })
            .unwrap();
    }

    /// A per-provider agent's section renders its rows (a live login, a
    /// saved one, an unidentified one) and one add button per provider,
    /// and a device-code sign-in's dialog shows the code line.
    #[gpui::test]
    fn per_provider_accounts_render_with_one_add_button_per_provider(
        cx: &mut gpui::TestAppContext,
    ) {
        let window = page(cx);
        let row = |id: &str, email: &str, active, switchable| AgentAccount {
            id: id.into(),
            harness: HarnessId::Opencode,
            email: Some(email.into()),
            plan_label: Some("ChatGPT Plus".into()),
            active,
            usage_windows: vec![halterio_proto::AgentUsageWindow {
                label: "Session".into(),
                used_fraction: 0.4,
                resets_at: None,
            }],
            usage_fetched_at: None,
            usage_error: None,
            display_name: None,
            organization: None,
            auth_kind: None,
            switchable,
            saved_at: None,
            provider: Some("openai".into()),
            sign_in_needed: false,
            device_login: false,
        };
        window
            .update(cx, |page, _, cx| {
                page.set_embedded_harness(HarnessId::Opencode, cx);
                page.snapshot = Loadable::Ready(AgentAccountsSnapshot {
                    accounts: vec![
                        row("a", "a@example.com", true, true),
                        row("b", "b@example.com", false, true),
                        AgentAccount {
                            usage_windows: vec![],
                            provider: Some("github-copilot".into()),
                            ..row("c", "GitHub account", true, false)
                        },
                    ],
                    warnings: vec![],
                    project_accounts: Vec::new(),
                });
                page.login = Some(LoginFlow {
                    provider: Some("github-copilot"),
                    url: Some("https://github.com/login/device".into()),
                    step: LoginStep::Browser {
                        message: Some("Enter the code ABCD-1234 on GitHub.".into()),
                    },
                    ..waiting(HarnessId::Opencode, 1)
                });
                assert_eq!(
                    page.login.as_ref().unwrap().status().as_ref(),
                    "Enter the code ABCD-1234 on GitHub."
                );
                assert_eq!(
                    page.login.as_ref().unwrap().title(),
                    "Sign in to GitHub Copilot for OpenCode"
                );
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
    }

    /// Claude Code's accounts as config homes render: the device's own login
    /// in use (no menu), another account's Switch / Remove menu, and a saved
    /// login that has to sign in again, with its menu open.
    #[gpui::test]
    fn claude_config_home_rows_render_with_their_menus(cx: &mut gpui::TestAppContext) {
        let window = page(cx);
        let snapshot: AgentAccountsSnapshot = serde_json::from_value(serde_json::json!({
            "accounts": [
                { "id": "0000000000000000", "harness": "claude-code", "active": true,
                  "email": "own@example.com", "switchable": true, "deviceLogin": true,
                  "usageWindows": [{ "label": "Session", "usedFraction": 0.4 }] },
                { "id": "6f1d2c3b4a596877", "harness": "claude-code", "active": false,
                  "email": "work@example.com", "switchable": true },
                { "id": "a1b2c3d4e5f60718", "harness": "claude-code", "active": false,
                  "email": "old@example.com", "switchable": false, "signInNeeded": true },
            ],
            "warnings": [],
        }))
        .unwrap();
        for menu in ["a1b2c3d4e5f60718", "6f1d2c3b4a596877"] {
            window
                .update(cx, |page, _, cx| {
                    page.set_embedded_harness(HarnessId::ClaudeCode, cx);
                    page.fixture_accounts(snapshot.clone(), Some(menu.into()), cx);
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
                .unwrap();
        }
        let actions: Vec<_> = snapshot.accounts.iter().map(row_actions).collect();
        assert!(!actions[0].remove && !actions[0].switch);
        assert!(actions[1].switch && actions[1].remove);
        assert!(actions[2].sign_in && !actions[2].switch);
    }

    /// Cloud's cards take API keys only; the key field refuses an empty key
    /// and a Cloud that isn't on, and the card says where a plan signs in.
    #[gpui::test]
    fn cloud_cards_add_api_keys_inline(cx: &mut gpui::TestAppContext) {
        assert_eq!(
            cloud_api_key(HarnessId::ClaudeCode).map(|(p, _)| p),
            Some(VaultProvider::AnthropicKey)
        );
        assert_eq!(
            cloud_api_key(HarnessId::Codex).map(|(p, _)| p),
            Some(VaultProvider::OpenaiKey)
        );
        assert_eq!(cloud_api_key(HarnessId::Cursor), None);
        let window = page(cx);
        window
            .update(cx, |page, _, cx| {
                page.set_target_device(Some(CLOUD_ACCOUNTS_DEVICE.into()), cx);
                page.set_embedded_harness(HarnessId::ClaudeCode, cx);
                assert!(page.targets_cloud());
                page.snapshot = Loadable::Ready(AgentAccountsSnapshot {
                    project_accounts: Vec::new(),
                    accounts: vec![AgentAccount {
                        id: "anthropic-key:a1".into(),
                        harness: HarnessId::ClaudeCode,
                        email: None,
                        plan_label: Some("API key …abcd".into()),
                        active: true,
                        usage_windows: vec![],
                        usage_fetched_at: None,
                        usage_error: None,
                        display_name: None,
                        organization: None,
                        auth_kind: Some(halterio_proto::AgentAuthKind::ApiKey),
                        switchable: true,
                        saved_at: None,
                        provider: None,
                        sign_in_needed: false,
                        device_login: false,
                    }],
                    warnings: vec![],
                });
                page.open_api_key(HarnessId::ClaudeCode, cx);
                page.save_api_key(cx);
                assert_eq!(
                    page.api_key.as_ref().and_then(|e| e.error.as_deref()),
                    Some("Paste a key first.")
                );
                let input = page.api_key.as_ref().unwrap().input.clone();
                input.update(cx, |input, cx| input.set_text("sk-ant-test", cx));
                page.save_api_key(cx);
                assert_eq!(
                    page.api_key.as_ref().and_then(|e| e.error.as_deref()),
                    Some("Turn Cloud on in Settings → Cloud first.")
                );
                page.login = Some(waiting(HarnessId::ClaudeCode, 1));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        window
            .update(cx, |page, _, cx| {
                assert!(page.dismiss_on_escape(cx), "escape closes the key field");
                assert!(page.api_key.is_none());
            })
            .unwrap();
        assert!(
            cloud_plan_hint(HarnessId::Codex)
                .unwrap()
                .contains("Cloud computer")
        );
        assert!(
            cloud_plan_hint(HarnessId::ClaudeCode)
                .unwrap()
                .contains("all your Cloud machines")
        );
        assert_eq!(cloud_plan_hint(HarnessId::Cursor), None);
    }

    /// A Cloud computer's Claude Code and Codex cards add an account (its own
    /// sign-in) and an API key (the vault's, for every Cloud machine) side
    /// by side; the fallback Cloud entry adds keys only; a laptop, sign-ins.
    #[test]
    fn cloud_computer_cards_add_accounts_and_api_keys() {
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            let (options, key) = add_choices(harness, false, true, true);
            assert_eq!(options, login_options(harness), "{harness:?}");
            assert!(!options.is_empty());
            assert!(key.is_some());
            let (options, key) = add_choices(harness, true, false, true);
            assert!(options.is_empty() && key.is_some(), "{harness:?}");
            let (options, key) = add_choices(harness, false, false, true);
            assert_eq!(options, login_options(harness));
            assert!(key.is_none(), "a laptop keeps no Cloud keys");
        }
        // Signed in on the computer already: both still add another.
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            let (options, key) = add_choices(harness, false, true, false);
            assert!(!options.is_empty() && key.is_some(), "{harness:?}");
        }
        // A one-login agent that is signed in has no sign-in to add.
        assert!(add_choices(HarnessId::Antigravity, false, false, false).0.is_empty());
        // Other agents never take a Cloud key.
        assert!(
            add_choices(HarnessId::Cursor, false, true, true)
                .1
                .is_none()
        );
        assert!(
            computer_keys_hint(HarnessId::Codex)
                .unwrap()
                .contains("all your Cloud machines")
        );
        assert_eq!(computer_keys_hint(HarnessId::Cursor), None);
        // A Claude plan for every Cloud machine starts from either Cloud
        // card, for Claude Code alone, and never from a laptop's.
        assert_eq!(
            cloud_plan_option(HarnessId::ClaudeCode, true, false),
            Some("Use my Claude plan")
        );
        assert!(cloud_plan_option(HarnessId::ClaudeCode, false, true).is_some());
        assert_eq!(cloud_plan_option(HarnessId::ClaudeCode, false, false), None);
        assert_eq!(cloud_plan_option(HarnessId::Codex, true, true), None);
        assert!(login_copy(HarnessId::ClaudeCode, Some(CLOUD_PLAN)).contains("Cloud machines"));

        let row = |id: &str| -> AgentAccount {
            serde_json::from_value(serde_json::json!({
                "id": id, "harness": "codex", "email": null, "planLabel": null, "active": false
            }))
            .unwrap()
        };
        assert!(is_cloud_key(&row("openai-key:a1")));
        assert!(is_cloud_key(&row("anthropic-key:a1")));
        assert!(!is_cloud_key(&row("0000000000000000")));
        assert!(!is_cloud_key(&row("github:a1")));
    }

    /// On a Cloud computer, the list and a row's switch or removal ask for the
    /// Cloud keys too; sign-ins and other devices don't.
    #[gpui::test]
    fn a_cloud_computers_card_asks_for_the_cloud_keys(cx: &mut gpui::TestAppContext) {
        let window = page(cx);
        window
            .update(cx, |page, _, cx| {
                page.state.update(cx, |state, _| {
                    state.cloud_computer_devices =
                        [("cc".to_string(), "Cloud computer".to_string())]
                            .into_iter()
                            .collect();
                });
                page.set_target_device(Some("cc".into()), cx);
                assert!(page.targets_cloud_computer(cx));
                let params = page.account_params(serde_json::json!({ "forceUsage": false }), cx);
                assert_eq!(params["cloudKeys"], true);
                assert_eq!(params["targetDeviceId"], "cc");
                assert!(
                    page.params(serde_json::json!({}))
                        .get("cloudKeys")
                        .is_none()
                );
                // A Claude plan for Cloud is made on this computer: its
                // sign-in calls go to Cloud, not to the computer whose card
                // started it. Any other sign-in stays with the computer.
                assert!(!page.login_is_cloud_plan());
                let other = page.login_params(false, serde_json::json!({ "loginId": "l" }));
                assert_eq!(other["targetDeviceId"], "cc");
                page.login = Some(LoginFlow {
                    provider: Some(CLOUD_PLAN),
                    ..waiting(HarnessId::ClaudeCode, 1)
                });
                assert!(page.login_is_cloud_plan());
                assert_eq!(
                    page.login.as_ref().unwrap().title(),
                    "Use your Claude plan on Cloud"
                );
                let plan = page.login_params(true, serde_json::json!({ "loginId": "l" }));
                assert_eq!(plan["targetDeviceId"], CLOUD_ACCOUNTS_DEVICE);
                assert_eq!(plan["loginId"], "l");
                page.login = None;
                page.set_target_device(Some("pc".into()), cx);
                assert!(!page.targets_cloud_computer(cx));
                let params = page.account_params(serde_json::json!({}), cx);
                assert!(params.get("cloudKeys").is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn claudes_paste_fallback_joins_the_same_dialog(cx: &mut gpui::TestAppContext) {
        let window = page(cx);
        let paste_page = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=\
                          https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
        window
            .update(cx, |page, _, cx| {
                page.login = Some(LoginFlow {
                    login_id: None,
                    ..waiting(HarnessId::ClaudeCode, 1)
                });
                // `claude auth login`: the browser page first, a code as
                // the way out.
                page.apply_start(
                    1,
                    Ok(AgentLoginStart {
                        login_id: "login-1".into(),
                        url: "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=\
                              http%3A%2F%2Flocalhost%3A54545%2Fcallback"
                            .into(),
                        mode: AgentLoginMode::Browser,
                        callback_port: Some(54545),
                        paste_url: Some(paste_page.into()),
                        user_code: None,
                    }),
                    cx,
                );
                let flow = page.login.as_ref().unwrap();
                assert_eq!(flow.title(), "Sign in to Claude Code");
                assert_eq!(flow.step, LoginStep::Browser { message: None });
                assert_eq!(flow.paste_url.as_deref(), Some(paste_page));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        window
            .update(cx, |page, _, cx| {
                page.use_paste_code(cx);
                let flow = page.login.as_ref().unwrap();
                assert_eq!(
                    flow.step,
                    LoginStep::PasteCode {
                        submitting: false,
                        error: None
                    }
                );
                assert_eq!(
                    flow.url.as_deref(),
                    Some(paste_page),
                    "Reopen shows the code page"
                );
                // A poll while the code is typed leaves the field alone.
                let over = page.apply_poll(1, Ok(poll(AgentLoginStatus::Pending, None, None)), cx);
                assert!(!over);
                assert!(matches!(
                    page.login.as_ref().unwrap().step,
                    LoginStep::PasteCode { .. }
                ));
                // The end still lands.
                let over = page.apply_poll(1, Ok(poll(AgentLoginStatus::Done, None, None)), cx);
                assert!(over);
                assert!(page.login.is_none());
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
    }

    #[test]
    fn provider_grouping_keeps_engine_order_even_when_active_is_later() {
        let account = |id: &str, harness: HarnessId, active: bool| AgentAccount {
            id: id.into(),
            harness,
            email: None,
            plan_label: None,
            active,
            usage_windows: vec![],
            usage_fetched_at: None,
            usage_error: None,
            display_name: None,
            organization: None,
            auth_kind: None,
            switchable: true,
            saved_at: None,
            provider: None,
            sign_in_needed: false,
            device_login: false,
        };
        let snapshot = AgentAccountsSnapshot {
            project_accounts: Vec::new(),
            accounts: vec![
                account("c1", HarnessId::ClaudeCode, false),
                account("x1", HarnessId::Codex, false),
                account("c2", HarnessId::ClaudeCode, true),
            ],
            warnings: vec![],
        };
        let claude = provider_accounts(&snapshot, HarnessId::ClaudeCode);
        let ids: Vec<&str> = claude.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            ["c1", "c2"],
            "engine (creation) order holds — switching must not move a card"
        );
        assert_eq!(provider_accounts(&snapshot, HarnessId::Codex).len(), 1);
        assert!(provider_accounts(&snapshot, HarnessId::Cursor).is_empty());
    }
}
