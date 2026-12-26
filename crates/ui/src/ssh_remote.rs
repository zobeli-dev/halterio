//! Open a checkout on another computer in VS Code, Cursor or Zed over SSH
//! (T13). The person types an SSH host per computer in Settings → Devices
//! (`me@studio`, or an alias from `~/.ssh/config`); it stays in this
//! computer's settings and is never synced. Halterio sets up no keys and
//! runs no `ssh` itself: the editor connects with the person's own setup.
//!
//! The host and the remote path both end up on an editor's command line, so
//! both are checked here before anything is launched: the host against a
//! short allowlist (never a leading `-`), the path as an absolute POSIX path
//! without shell metacharacters. Terminal and the file manager stay
//! local-only, and Cloud computers have no SSH (HC9).

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::external_apps::{self, OpenApp, OpenTarget, app_icon};
use crate::icons::{self, icon};
use crate::popover;
use crate::settings::{self, SavePolicy};
use crate::theme::Theme;

/// The apps that can open a folder over SSH, in menu order.
pub const EDITORS: [OpenApp; 3] = [OpenApp::Cursor, OpenApp::VsCode, OpenApp::Zed];

/// The SSH host field's placeholder.
pub const HOST_PLACEHOLDER: &str = "me@studio or an alias from ~/.ssh/config";

/// The row shown when the session's computer has no SSH host yet.
pub const SET_UP_LABEL: &str = "Set up SSH…";

/// `raw` as an SSH host the editors can be given, or why not. It becomes a
/// command-line argument (`ssh-remote+<host>`, `ssh://<host>/…`), so only
/// letters, digits, `.`, `-`, `_` and one `@` pass, and nothing may start
/// with `-`. A port or any other option belongs in `~/.ssh/config`.
pub fn validate_host(raw: &str) -> Result<&str, &'static str> {
    let host = raw.trim();
    if host.is_empty() {
        return Err("Type an SSH host, like me@studio");
    }
    if host.len() > 253 {
        return Err("That SSH host is too long");
    }
    if host.chars().any(char::is_whitespace) {
        return Err("An SSH host can’t contain spaces");
    }
    if host.starts_with('-') {
        return Err("An SSH host can’t start with “-”");
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
    {
        return Err(
            "Use letters, digits, “.”, “-”, “_” and one “@”. Put a port in ~/.ssh/config",
        );
    }
    if let Some((user, name)) = host.split_once('@')
        && (user.is_empty() || name.is_empty() || name.contains('@') || name.starts_with('-'))
    {
        return Err("Write the host as user@name, or just the name");
    }
    Ok(host)
}

/// `raw` as a checkout path on the other computer that can go on a command
/// line: absolute, POSIX (a Windows computer isn't offered SSH), and free of
/// control characters and of the characters `cmd.exe` would act on when
/// the editor is a `.cmd` shim on a Windows viewer.
pub fn remote_path(raw: &str) -> Option<&str> {
    let path = raw.trim();
    (path.starts_with('/')
        && !path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '&' | '|' | '<' | '>' | '^' | '%' | '!')))
    .then_some(path)
}

/// Whether a computer on `platform` is offered an SSH host: Macs and Linux
/// machines. Phones, the web and Windows computers aren't.
pub fn platform_offers_ssh(platform: &str) -> bool {
    matches!(platform, "macos" | "darwin" | "linux")
}

/// Zed's address for `path` on `host`: `ssh://me@studio/home/me/repo`, the
/// path percent-encoded.
pub fn zed_url(host: &str, path: &str) -> Option<String> {
    let mut url = url::Url::parse(&format!("ssh://{host}")).ok()?;
    url.set_path(path);
    Some(url.to_string())
}

/// The arguments that make `app`'s command-line tool open `path` on `host`,
/// or `None` for an app that can't, or a host or path that didn't pass the
/// checks above.
pub fn remote_args(app: OpenApp, host: &str, path: &str) -> Option<Vec<String>> {
    let host = validate_host(host).ok()?;
    let path = remote_path(path)?;
    match app {
        OpenApp::Cursor | OpenApp::VsCode => Some(vec![
            "--remote".into(),
            format!("ssh-remote+{host}"),
            path.to_owned(),
        ]),
        OpenApp::Zed => zed_url(host, path).map(|url| vec![url]),
        _ => None,
    }
}

/// The SSH host saved for `device_id`, when there is a valid one.
pub fn host_for(device_id: &str, cx: &App) -> Option<String> {
    settings::current(cx)
        .ssh_hosts
        .get(device_id)
        .filter(|host| validate_host(host).is_ok())
        .cloned()
}

/// Save (`Some`) or forget (`None`) `device_id`'s SSH host. A host that
/// doesn't pass [`validate_host`] is refused with the reason.
pub fn set_host(device_id: &str, host: Option<&str>, cx: &mut App) -> Result<(), &'static str> {
    let host = host.map(validate_host).transpose()?.map(str::to_owned);
    let device_id = device_id.to_owned();
    settings::update(SavePolicy::Immediate, cx, |settings| match host {
        Some(host) => {
            settings.ssh_hosts.insert(device_id, host);
        }
        None => {
            settings.ssh_hosts.remove(&device_id);
        }
    });
    Ok(())
}

/// The editors found on this computer that can open a folder over SSH.
pub fn installed_editors() -> impl Iterator<Item = OpenApp> {
    external_apps::apps_for(OpenTarget::Folder).filter(|app| EDITORS.contains(app))
}

/// The editor a remote checkout opens in: `last` (the app "Open in" used
/// last) when it is an installed editor, else the first editor found.
pub fn preferred_editor(last: Option<&str>) -> Option<OpenApp> {
    last.and_then(OpenApp::from_key)
        .filter(|app| installed_editors().any(|found| found == *app))
        .or_else(|| installed_editors().next())
}

/// "Open in VS Code over SSH".
pub fn open_label(app: OpenApp) -> String {
    format!("Open in {} over SSH", app.label())
}

/// The session card's "Open in <editor> over SSH" row, its chevron calling
/// `on_more`. The caller adds the row's own click.
pub fn open_row(
    theme: &Theme,
    app: OpenApp,
    host: &str,
    path: &str,
    expanded: bool,
    on_more: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    popover::picker_row(theme, false, false, "session-info-open-remote")
        .id("session-info-open-remote")
        .debug_selector(|| "session-info-open-remote".into())
        .tooltip(crate::settings::widgets::text_tooltip(format!(
            "{host}:{path}"
        )))
        .child(popover::picker_icon_slot(app_icon(app, 15.0, theme)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(open_label(app))),
        )
        .child(
            div()
                .id("session-info-open-remote-more")
                .debug_selector(|| "session-info-open-remote-more".into())
                .size(px(22.0))
                .mr(px(-4.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .hover(|style| style.bg(crate::theme::ink(0.08)))
                .role(gpui::Role::Button)
                .aria_label("Choose the editor")
                .tooltip(crate::settings::widgets::text_tooltip("Choose the editor"))
                .on_click(on_more)
                .child(
                    icon(if expanded {
                        icons::ALT_ARROW_UP
                    } else {
                        icons::ALT_ARROW_DOWN
                    })
                    .size(px(14.0))
                    .text_color(theme.text_muted),
                ),
        )
}

/// The frame the editor list sits in under [`open_row`].
pub fn editor_list(theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("session-info-open-remote-list")
        .debug_selector(|| "session-info-open-remote-list".into())
        .flex()
        .flex_col()
        .gap(px(2.0))
        .p(px(4.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme.border)
        .bg(crate::theme::ink(0.03))
}

/// One editor in [`editor_list`]. The caller adds the click.
pub fn editor_row(theme: &Theme, app: OpenApp, checked: bool) -> gpui::Stateful<gpui::Div> {
    external_apps::app_row(
        theme,
        format!("session-info-open-remote-{}", app.key()),
        app,
        app.label(),
        checked,
    )
}

/// The row offered instead of [`open_row`] while the session's computer has
/// no SSH host: it opens that computer in Settings → Devices.
pub fn set_up_row(theme: &Theme) -> gpui::Stateful<gpui::Div> {
    popover::picker_row(theme, false, false, "session-info-set-up-ssh")
        .id("session-info-set-up-ssh")
        .debug_selector(|| "session-info-set-up-ssh".into())
        .tooltip(crate::settings::widgets::text_tooltip(
            "Open this computer’s checkouts in VS Code, Cursor or Zed over SSH",
        ))
        .child(popover::picker_icon_slot(
            icon(icons::KEY_MINIMALISTIC)
                .size(px(15.0))
                .text_color(theme.text_muted)
                .into_any_element(),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_muted)
                .child(SharedString::from(SET_UP_LABEL)),
        )
}

/// Every row the card shows for a remote checkout, for fixtures that draw
/// the card without a Shell.
pub fn fixture_rows(
    theme: &Theme,
    host: Option<&str>,
    path: &str,
    expanded: bool,
) -> Vec<AnyElement> {
    let Some(host) = host else {
        return vec![set_up_row(theme).into_any_element()];
    };
    let Some(app) = preferred_editor(Some("vscode")) else {
        return Vec::new();
    };
    let mut rows = vec![open_row(theme, app, host, path, expanded, |_, _, _| {}).into_any_element()];
    if expanded {
        let mut list = editor_list(theme);
        for choice in installed_editors() {
            list = list.child(editor_row(theme, choice, choice == app));
        }
        rows.push(list.into_any_element());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_people_type_pass() {
        for host in ["studio", "me@studio", "me@studio.local", "dev_box", "10.0.0.7", " me@studio "] {
            assert!(validate_host(host).is_ok(), "{host}");
        }
        assert_eq!(validate_host("  me@studio\n"), Ok("me@studio"));
    }

    #[test]
    fn hosts_that_could_turn_into_options_are_refused() {
        for host in [
            "",
            "   ",
            "-oProxyCommand=calc",
            "-studio",
            "me@-oProxyCommand=x",
            "me studio",
            "me\tstudio",
            "studio;rm",
            "studio&calc",
            "studio:2222",
            "me@studio/../x",
            "$(whoami)@studio",
            "`id`",
            "a@b@c",
            "@studio",
            "me@",
            "ssh://studio",
            "stüdio",
        ] {
            assert!(validate_host(host).is_err(), "{host:?} should be refused");
        }
        assert!(validate_host(&"a".repeat(254)).is_err());
    }

    #[test]
    fn remote_paths_are_absolute_posix_and_quiet() {
        assert_eq!(remote_path(" /home/me/repo "), Some("/home/me/repo"));
        assert_eq!(remote_path("/Users/me/My Repo"), Some("/Users/me/My Repo"));
        for path in [
            "",
            "repo",
            "~/repo",
            "-rf",
            "C:\\Users\\me",
            "/home/me/a\nb",
            "/home/me/a&calc",
            "/home/me/%PATH%",
            "/home/me/a|b",
            "/home/me/\"x",
        ] {
            assert_eq!(remote_path(path), None, "{path:?}");
        }
    }

    #[test]
    fn vs_code_and_cursor_take_an_ssh_remote_authority() {
        for app in [OpenApp::VsCode, OpenApp::Cursor] {
            assert_eq!(
                remote_args(app, "me@studio", "/home/me/repo").unwrap(),
                ["--remote", "ssh-remote+me@studio", "/home/me/repo"]
            );
        }
    }

    #[test]
    fn zed_takes_an_ssh_url_with_the_path_encoded() {
        assert_eq!(
            remote_args(OpenApp::Zed, "me@studio", "/home/me/repo").unwrap(),
            ["ssh://me@studio/home/me/repo"]
        );
        assert_eq!(
            remote_args(OpenApp::Zed, "dev_box", "/Users/me/My Repo#2").unwrap(),
            ["ssh://dev_box/Users/me/My%20Repo%232"]
        );
    }

    #[test]
    fn nothing_launches_for_a_bad_host_a_bad_path_or_a_local_only_app() {
        assert!(remote_args(OpenApp::VsCode, "-oProxyCommand=calc", "/repo").is_none());
        assert!(remote_args(OpenApp::Zed, "studio", "repo").is_none());
        assert!(remote_args(OpenApp::VsCode, "studio", "/repo&calc").is_none());
        for app in [OpenApp::Terminal, OpenApp::FileManager, OpenApp::DefaultApp] {
            assert!(remote_args(app, "studio", "/repo").is_none(), "{app:?}");
        }
    }

    #[test]
    fn only_macs_and_linux_machines_offer_ssh() {
        assert!(platform_offers_ssh("macos"));
        assert!(platform_offers_ssh("linux"));
        for platform in ["windows", "ios", "android", "web", halterio_proto::CLOUD_PLATFORM] {
            assert!(!platform_offers_ssh(platform), "{platform}");
        }
    }

    #[gpui::test]
    fn hosts_save_per_device_and_bad_ones_are_refused(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path().to_path_buf(), cx);
            assert_eq!(host_for("dev-studio", cx), None);
            set_host("dev-studio", Some(" me@studio "), cx).unwrap();
            assert_eq!(host_for("dev-studio", cx).as_deref(), Some("me@studio"));
            assert_eq!(host_for("dev-mini", cx), None);
            assert!(set_host("dev-studio", Some("-oProxyCommand=x"), cx).is_err());
            assert_eq!(host_for("dev-studio", cx).as_deref(), Some("me@studio"));
            set_host("dev-studio", None, cx).unwrap();
            assert_eq!(host_for("dev-studio", cx), None);
        });
    }

    #[gpui::test]
    fn a_hand_edited_bad_host_is_ignored(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = settings::UiSettings::default();
        prefs
            .ssh_hosts
            .insert("dev-studio".into(), "-oProxyCommand=calc".into());
        cx.update(|cx| {
            settings::init(prefs, dir.path().to_path_buf(), cx);
            assert_eq!(host_for("dev-studio", cx), None);
        });
    }
}
