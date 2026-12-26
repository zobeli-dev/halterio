//! What the session's agent is waiting on (docs/design/waiting.md): CI on a
//! pull request, a build, or the person. The agent says so with the
//! `waiting_on` tool; the chat's host keeps it in the chat's doc, so every
//! device reads it from the transcript (`halterio_doc::current_wait`).
//!
//! Shown as a centered line under the conversation, at the top of the
//! composer dock: the wings, "Waiting on", what, and Dismiss. With a link,
//! what it waits on is the link: a web page opens in the browser, and a
//! Halterio place (`halterio://settings/computer-use`) opens here, in the
//! app. The copy and the link parsing are pure, so they're tested without a
//! window.

use gpui::{AnyElement, App, Context, SharedString, Window, div, prelude::*, px};
use halterio_rpc::methods;

use crate::composer::Composer;
use crate::shell::SettingsSection;
use crate::theme::Theme;

/// Where a wait's link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WaitLink {
    /// A Settings page, opened in this window.
    Settings(SettingsSection),
    /// Another Halterio link (a session, a folder), handled like one opened
    /// from outside.
    App(String),
    /// An http(s) page, opened in the browser.
    Web(String),
}

/// The settings page a `halterio://settings/<page>` link names.
pub(crate) fn settings_place(link: &str) -> Option<SettingsSection> {
    let rest = link.strip_prefix("halterio://settings/")?;
    let slug = rest.split(['?', '#']).next()?.trim_end_matches('/');
    SettingsSection::from_slug(slug)
}

pub(crate) fn parse_link(link: &str) -> Option<WaitLink> {
    if halterio_doc::check_link(link).is_err() {
        return None;
    }
    if let Some(section) = settings_place(link) {
        return Some(WaitLink::Settings(section));
    }
    if link.starts_with("halterio://") {
        // A settings page this build doesn't have is a dead end, not a
        // link to hand to the OS.
        return (!link.starts_with("halterio://settings/")).then(|| WaitLink::App(link.into()));
    }
    Some(WaitLink::Web(link.into()))
}

/// The wait the line shows, owned so rendering doesn't hold the state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShownWait {
    pub chat_id: String,
    pub device_id: String,
    pub on: String,
    pub needs_you: bool,
    pub link: Option<WaitLink>,
}

/// What the line says: the lead in front of what it waits on.
pub(crate) fn lead(needs_you: bool) -> &'static str {
    if needs_you {
        "Waiting on you:"
    } else {
        "Waiting on"
    }
}

/// What it waits on, as the line shows it. "Waiting on you: you to turn on
/// Computer Use" reads twice, so a needs-you wait drops a leading "you to".
pub(crate) fn subject(on: &str, needs_you: bool) -> String {
    if !needs_you {
        return on.to_owned();
    }
    let rest = ["you to ", "You to "]
        .iter()
        .find_map(|prefix| on.strip_prefix(prefix))
        .filter(|rest| !rest.trim().is_empty());
    match rest {
        Some(rest) => {
            let mut chars = rest.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
        None => on.to_owned(),
    }
}

impl Composer {
    /// The selected session's wait, if one is on. None while a message the
    /// person just sent is on its way: it ends the wait.
    pub(crate) fn shown_wait(&self, cx: &App) -> Option<ShownWait> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        if !state.transcript_replayed || !state.pending_echoes().is_empty() {
            return None;
        }
        let wait = halterio_doc::current_wait(&state.transcript)?;
        Some(ShownWait {
            chat_id: chat.id.clone(),
            device_id: chat.device_id.clone(),
            on: wait.on.to_owned(),
            needs_you: wait.needs_you,
            link: wait.link.and_then(parse_link),
        })
    }

    /// Dismiss: end the wait on the chat's host, which writes the chat.
    fn dismiss_wait(&mut self, wait: &ShownWait, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = serde_json::json!({
            "chatId": wait.chat_id,
            "ended": true,
            "targetDeviceId": wait.device_id,
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine
                .client()
                .call(methods::SET_CHAT_WAITING, params)
                .await
            {
                let message = crate::user_error::rpc("dismiss the wait", &error);
                this.update(cx, |composer, cx| {
                    composer.failure = Some(message.into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn render_waiting_line(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let wait = self.shown_wait(cx)?;
        let needs_you = wait.needs_you;
        let theme = Theme::of(cx).clone();
        let wings: AnyElement = if wait.needs_you {
            crate::loaders::wing_spinner_mono(
                "waiting-line-wings",
                2.5,
                theme.warning,
                cx.entity_id(),
                cx,
            )
            .into_any_element()
        } else {
            crate::loaders::wing_spinner("waiting-line-wings", 2.5, theme.glyph, cx.entity_id(), cx)
                .into_any_element()
        };
        let subject = SharedString::from(subject(&wait.on, wait.needs_you));
        let what = div()
            .id("waiting-line-what")
            .debug_selector(|| "waiting-line-what".into())
            .min_w_0()
            .child(subject.clone());
        let what = match wait.link.clone() {
            Some(link) => {
                let accent = theme.accent;
                let tooltip = match &link {
                    WaitLink::Settings(section) => {
                        format!("Open Settings \u{2192} {}", section.label())
                    }
                    WaitLink::App(_) => "Open in Halterio".to_owned(),
                    WaitLink::Web(url) => url.clone(),
                };
                what.text_color(accent)
                    .cursor_pointer()
                    .role(gpui::Role::Link)
                    .aria_label(subject)
                    .tab_index(0)
                    .hover(|style| style.underline())
                    .focus_visible(|style| style.underline())
                    .tooltip(crate::settings::widgets::text_tooltip(tooltip))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_wait_link(&link, window, cx)
                    }))
                    .into_any_element()
            }
            None => what.text_color(theme.text).into_any_element(),
        };
        let muted = theme.text_muted;
        let dismiss = div()
            .id("waiting-line-dismiss")
            .debug_selector(|| "waiting-line-dismiss".into())
            .flex_none()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .tab_index(0)
            .text_color(theme.text_faint)
            .hover(move |style| style.text_color(muted))
            .focus_visible(|style| style.underline())
            .child("Dismiss")
            .on_click(cx.listener(move |this, _, _, cx| this.dismiss_wait(&wait, cx)));
        Some(
            div()
                .debug_selector(|| "waiting-line".into())
                .w_full()
                .px(px(24.0))
                .pb(px(6.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .items_center()
                .gap_x(px(6.0))
                .gap_y(px(2.0))
                .text_size(crate::typography::ui_rems(13.0))
                .child(div().flex_none().child(wings))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_muted)
                        .child(lead(needs_you)),
                )
                .child(what)
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child("\u{b7}"),
                )
                .child(dismiss)
                .into_any_element(),
        )
    }
}

/// Open `halterio://settings/<page>` in this window. False when `url` isn't
/// one, or names a page this build doesn't have.
pub(crate) fn open_settings_place(url: &str, window: &mut Window, cx: &mut App) -> bool {
    let Some(section) = settings_place(url) else {
        return false;
    };
    if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
        shell.update(cx, |shell, cx| shell.open_settings(section, cx));
    }
    true
}

impl Composer {
    /// Follow a wait's link: Settings in this window, other Halterio links
    /// as if opened from outside, web pages in the browser.
    fn open_wait_link(&mut self, link: &WaitLink, window: &mut Window, cx: &mut Context<Self>) {
        match link {
            WaitLink::Settings(section) => {
                let section = *section;
                if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
                    shell.update(cx, |shell, cx| shell.open_settings(section, cx));
                }
            }
            WaitLink::App(url) => self
                .state
                .update(cx, |state, cx| state.open_deep_link(url, cx)),
            WaitLink::Web(url) => cx.open_url(url),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_links_open_their_page() {
        assert_eq!(
            parse_link("halterio://settings/computer-use"),
            Some(WaitLink::Settings(SettingsSection::ComputerUse))
        );
        assert_eq!(
            parse_link("halterio://settings/providers/"),
            Some(WaitLink::Settings(SettingsSection::Harnesses))
        );
        assert_eq!(
            parse_link("halterio://settings/cloud?from=agent"),
            Some(WaitLink::Settings(SettingsSection::Cloud))
        );
        assert_eq!(parse_link("halterio://settings/nope"), None);
    }

    #[test]
    fn other_links_go_where_they_belong() {
        assert_eq!(
            parse_link("https://github.com/o/r/pull/3/checks"),
            Some(WaitLink::Web("https://github.com/o/r/pull/3/checks".into()))
        );
        assert_eq!(
            parse_link("halterio://open/chat/c1?workspace=w"),
            Some(WaitLink::App("halterio://open/chat/c1?workspace=w".into()))
        );
        assert_eq!(parse_link("javascript:alert(1)"), None);
        assert_eq!(parse_link("file:///tmp/x"), None);
    }

    #[test]
    fn the_line_reads_as_a_sentence() {
        assert_eq!(lead(false), "Waiting on");
        assert_eq!(subject("CI on PR #314", false), "CI on PR #314");
        assert_eq!(lead(true), "Waiting on you:");
        assert_eq!(
            subject("you to turn on Computer Use", true),
            "Turn on Computer Use"
        );
        assert_eq!(
            subject("your review of the plan", true),
            "your review of the plan"
        );
        assert_eq!(subject("you to ", true), "you to ");
    }
}
