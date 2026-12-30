//! "Report a problem" (the account menu, Settings → About, the command
//! palette). The person writes what happened and picks where it goes: a
//! public issue on GitHub, or an email only Halterio reads. Halterio posts
//! nothing itself: it opens the filled-in issue form in the browser, or a
//! message in the email app, and the person sends it from there. The report
//! holds what they wrote, the version and the system. An email can come with
//! logs, off until asked for: a link can't carry a file, so Halterio writes
//! one (`crate::log_report`) and shows it in its folder to attach.

use super::*;
use crate::log_report::{self, REPORT_FILE};

const NEW_ISSUE: &str = "https://github.com/zobeli-dev/halterio/issues/new";
/// `.github/ISSUE_TEMPLATE/bug_report.yml`; the parameters below are the ids
/// of its fields.
const ISSUE_TEMPLATE: &str = "bug_report.yml";
const SUPPORT_EMAIL: &str = "support@halterio.com";
const TITLE_CHARS: usize = 80;
const FIELD_HEIGHT: f32 = 132.0;

/// The longest link handed to the system. Windows drops links over about
/// 2,080 characters without an error; GitHub refuses ones over about 8,000.
const MAX_LINK: usize = if cfg!(windows) { 2_000 } else { 7_000 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Issue,
    Email,
}

impl Destination {
    const ALL: [Self; 2] = [Self::Issue, Self::Email];

    fn id(self) -> &'static str {
        match self {
            Self::Issue => "report-problem-issue",
            Self::Email => "report-problem-email",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Issue => "Public issue on GitHub",
            Self::Email => "Private email",
        }
    }

    fn detail(self) -> String {
        match self {
            Self::Issue => "Anyone can read it and reply. Needs a GitHub account.".into(),
            Self::Email => format!("Goes to {SUPPORT_EMAIL}. Best for anything private."),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Issue => icons::GITHUB_MARK,
            Self::Email => icons::AUTOMATION_MAIL,
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Issue => "Continue on GitHub",
            Self::Email => "Continue in email",
        }
    }

    /// What the dialog says once the link was handed to the system, which
    /// doesn't tell whether anything opened.
    fn opened(self, on_clipboard: bool, logs: bool) -> String {
        let copy = match (self, on_clipboard) {
            (Self::Issue, false) => {
                "The filled-in issue opens in your browser. It’s posted once you create it there."
                    .into()
            }
            (Self::Issue, true) => {
                "Your report is too long to fill in, so it’s on your clipboard. Paste it into the form that opens in your browser."
                    .into()
            }
            (Self::Email, false) => format!(
                "The message opens in your email app. It’s sent once you send it there. If nothing opens, copy the report and write to {SUPPORT_EMAIL}."
            ),
            (Self::Email, true) => format!(
                "Your report is too long to fill in, so it’s on your clipboard. Paste it into the message that opens in your email app, or write to {SUPPORT_EMAIL}."
            ),
        };
        if logs {
            format!("Attach {REPORT_FILE} from the folder that opens. {copy}")
        } else {
            copy
        }
    }
}

fn system_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

/// "0.14.0 (Windows, x86_64)".
fn version_line() -> String {
    format!(
        "{} ({}, {})",
        env!("CARGO_PKG_VERSION"),
        system_name(),
        std::env::consts::ARCH
    )
}

/// The report's first line, cut at a word when it's long.
fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= TITLE_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(TITLE_CHARS).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end())
}

/// The report as plain text: the email's body, and what Copy report copies.
fn plain_report(text: &str) -> String {
    format!("{}\n\nHalterio {}", text.trim(), version_line())
}

/// `name=value` pairs, percent-encoded. A space is `%20`: email apps show a
/// `+` as it is.
fn query(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| {
            let value: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
            format!("{name}={}", value.replace('+', "%20"))
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn link(destination: Destination, title: &str, text: Option<&str>) -> String {
    match destination {
        Destination::Issue => {
            let version = version_line();
            let mut pairs = vec![
                ("template", ISSUE_TEMPLATE),
                ("title", title),
                ("version", version.as_str()),
                ("system", system_name()),
            ];
            pairs.extend(text.map(|text| ("what", text.trim())));
            format!("{NEW_ISSUE}?{}", query(&pairs))
        }
        Destination::Email => {
            // Line breaks in a mailto body are CRLF (RFC 6068).
            let body = text.map(|text| plain_report(text).replace("\r\n", "\n").replace('\n', "\r\n"));
            let mut pairs = vec![("subject", title)];
            pairs.extend(body.as_deref().map(|body| ("body", body)));
            format!("mailto:{SUPPORT_EMAIL}?{}", query(&pairs))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Handoff {
    url: String,
    /// What to put on the clipboard because the link can't hold it.
    clipboard: Option<String>,
}

fn handoff(destination: Destination, text: &str, max_link: usize) -> Handoff {
    let title = title_of(text);
    let url = link(destination, &title, Some(text));
    if url.len() <= max_link {
        return Handoff {
            url,
            clipboard: None,
        };
    }
    Handoff {
        url: link(destination, &title, None),
        clipboard: Some(match destination {
            // The form has a field of its own for the version.
            Destination::Issue => text.trim().to_owned(),
            Destination::Email => plain_report(text),
        }),
    }
}

pub(super) struct ReportDialog {
    input: Entity<ComposerInput>,
    destination: Destination,
    /// "Add logs", which only an email offers.
    logs: bool,
    /// Writing the log file; the email opens after it.
    preparing: Option<Task<()>>,
    /// Closed with an unsent report, the text stays for the next time.
    open: bool,
    focus_pending: bool,
    /// What was opened last, until the report changes.
    opened: Option<SharedString>,
    error: Option<SharedString>,
    _events: Subscription,
}

impl ReportDialog {
    fn sends_logs(&self) -> bool {
        self.logs && self.destination == Destination::Email
    }

    /// The report isn't the one last handed over, or being prepared.
    fn changed(&mut self) {
        self.opened = None;
        self.error = None;
        self.preparing = None;
    }
}

impl Shell {
    pub(super) fn open_report_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(report) = self.report_problem.as_mut() {
            report.focus_pending |= !report.open;
            report.open = true;
            cx.notify();
            return;
        }
        let input = cx.new(|cx| {
            ComposerInput::new("What did you do, what did you expect, and what happened?", cx)
                .with_viewport_height(FIELD_HEIGHT)
                .with_tab_stop()
        });
        let events = cx.subscribe_in(
            &input,
            window,
            |this: &mut Shell, _, event, window, cx| match event {
                // Enter starts a new line here: it's a text to write, and a
                // stray Enter shouldn't open a browser.
                ComposerInputEvent::Submitted => {
                    window.dispatch_action(Box::new(crate::composer::Newline), cx)
                }
                ComposerInputEvent::Edited => {
                    if let Some(report) = this.report_problem.as_mut() {
                        report.changed();
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        self.report_problem = Some(ReportDialog {
            input,
            destination: Destination::Issue,
            logs: false,
            preparing: None,
            open: true,
            focus_pending: true,
            opened: None,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn report_problem_open(&self) -> bool {
        self.report_problem
            .as_ref()
            .is_some_and(|report| report.open)
    }

    /// Whether it was open. A report that was handed over, or is empty, is
    /// forgotten; any other keeps its text.
    pub(super) fn close_report_problem(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(report) = self.report_problem.as_mut().filter(|report| report.open) else {
            return false;
        };
        report.open = false;
        report.preparing = None;
        if report.opened.is_some() || report.input.read(cx).text().trim().is_empty() {
            self.report_problem = None;
        }
        cx.notify();
        true
    }

    fn pick_report_destination(&mut self, destination: Destination, cx: &mut Context<Self>) {
        if let Some(report) = self.report_problem.as_mut()
            && report.destination != destination
        {
            report.destination = destination;
            report.changed();
            cx.notify();
        }
    }

    fn toggle_report_logs(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = self.report_problem.as_mut() {
            report.logs = !report.logs;
            report.changed();
            cx.notify();
        }
    }

    fn submit_report_problem(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.report_problem.as_mut() else {
            return;
        };
        let text = report.input.read(cx).text().to_owned();
        if text.trim().is_empty() || report.preparing.is_some() {
            return;
        }
        report.error = None;
        if !report.sends_logs() {
            self.hand_over_report(&text, None, cx);
            return;
        }
        let data_dir = self.data_dir.clone();
        let written = cx.background_executor().spawn(async move {
            let about = format!("Halterio {}", version_line());
            log_report::write(&data_dir, &about, log_report::home_dir().as_deref())
        });
        report.preparing = Some(cx.spawn(async move |this, cx| {
            let written = written.await;
            this.update(cx, |this, cx| {
                let Some(report) = this.report_problem.as_mut() else {
                    return;
                };
                report.preparing = None;
                match written {
                    Ok(path) => this.hand_over_report(&text, Some(&path), cx),
                    Err(error) => {
                        report.error =
                            Some(crate::user_error::describe("collect the logs", error).into());
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Open the filled-in issue or email, and the folder with the log file.
    fn hand_over_report(
        &mut self,
        text: &str,
        logs: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        let Some(report) = self.report_problem.as_mut() else {
            return;
        };
        let handoff = handoff(report.destination, text, MAX_LINK);
        report.opened = Some(
            report
                .destination
                .opened(handoff.clipboard.is_some(), logs.is_some())
                .into(),
        );
        if let Some(text) = handoff.clipboard {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        cx.open_url(&handoff.url);
        // GPUI's test platform has no folders to show.
        #[cfg(not(test))]
        if let Some(path) = logs {
            cx.reveal_path(path);
        }
        cx.notify();
    }

    fn copy_report_problem(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.report_problem.as_ref() else {
            return;
        };
        let text = plain_report(report.input.read(cx).text());
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        crate::toast::success(cx, "Report copied");
    }

    pub(super) fn render_report_problem(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let report = self.report_problem.as_mut().filter(|report| report.open)?;
        if std::mem::take(&mut report.focus_pending) {
            window.focus(&report.input.focus_handle(cx), cx);
        }
        let input = report.input.clone();
        let picked = report.destination;
        let opened = report.opened.clone();
        let error = report.error.clone();
        let (logs, sends_logs) = (report.logs, report.sends_logs());
        let preparing = report.preparing.is_some();
        let empty = input.read(cx).text().trim().is_empty();
        let accent = theme.accent;

        let small = |copy: SharedString| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(theme.text_muted)
                .child(copy)
        };
        let choices = Destination::ALL.map(|destination| {
            let on = destination == picked;
            div()
                .id(destination.id())
                .debug_selector(move || destination.id().into())
                .role(gpui::Role::RadioButton)
                .aria_label(destination.label())
                .aria_toggled(on.into())
                .tab_index(0)
                .focus_visible(move |style| style.border_color(accent))
                .flex()
                .items_start()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(if on {
                    theme.text_muted
                } else {
                    crate::theme::hairline(0.08)
                })
                .when(on, |row| row.bg(crate::theme::ink(0.06)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_report_destination(destination, cx)
                }))
                .child(
                    icon(destination.icon())
                        .mt(px(1.0))
                        .size(px(16.0))
                        .flex_none()
                        .text_color(if on { theme.text } else { theme.text_muted }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(destination.label()),
                        )
                        .child(small(destination.detail().into())),
                )
                .when(on, |row| {
                    row.child(
                        icon(icons::CHECK)
                            .mt(px(1.0))
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text),
                    )
                })
        });

        let logs_row = (picked == Destination::Email).then(|| {
            div()
                .id("report-problem-logs")
                .debug_selector(|| "report-problem-logs".into())
                .role(gpui::Role::Switch)
                .aria_label("Add logs")
                .aria_toggled(logs.into())
                .tab_index(0)
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(move |style| style.border_color(accent))
                .rounded(px(8.0))
                .mt(px(6.0))
                .px(px(12.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_report_logs(cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child("Add logs"),
                        )
                        .child(small(
                            "A file for you to attach. Tokens, email addresses and your home folder are taken out; project names can remain."
                                .into(),
                        )),
                )
                .child(crate::settings::widgets::toggle_switch(
                    &theme,
                    logs,
                    "report-problem-logs",
                ))
        });

        let submit = popover::btn_primary(&theme, picked.action())
            .id("report-problem-submit")
            .debug_selector(|| "report-problem-submit".into());
        let copy = popover::btn_ghost(&theme, "Copy report", "report-problem-copy")
            .id("report-problem-copy")
            .debug_selector(|| "report-problem-copy".into());
        let (submit, copy) = if empty {
            (
                submit.opacity(0.4).cursor_default(),
                copy.opacity(0.4).cursor_default(),
            )
        } else {
            (
                submit.on_click(cx.listener(|this, _, _, cx| this.submit_report_problem(cx))),
                copy.on_click(cx.listener(|this, _, _, cx| this.copy_report_problem(cx))),
            )
        };
        let close = if opened.is_some() { "Done" } else { "Cancel" };
        let note_color = if error.is_some() {
            theme.danger
        } else {
            theme.text_muted
        };
        let note = error.or(opened).unwrap_or_else(|| {
            if preparing {
                "Collecting the logs…".into()
            } else if sends_logs {
                format!(
                    "Includes Halterio {} and its recent logs. No sessions or files.",
                    version_line()
                )
                .into()
            } else {
                format!(
                    "Includes Halterio {}. No logs, sessions or files.",
                    version_line()
                )
                .into()
            }
        });

        let card = popover::dialog_card(&theme)
            .id("report-problem-card")
            .role(gpui::Role::Dialog)
            .aria_label("Report a problem")
            .w(px(480.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_report_problem(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Report a problem"))
            .child(
                div().mt(px(12.0)).child(
                    popover::dialog_field(input.into_any_element())
                        .min_h(px(FIELD_HEIGHT + 16.0)),
                ),
            )
            .child(
                div()
                    .id("report-problem-destination")
                    .role(gpui::Role::RadioGroup)
                    .aria_label("Where to send it")
                    .mt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(choices),
            )
            .children(logs_row)
            .child(
                div()
                    .debug_selector(|| "report-problem-note".into())
                    .mt(px(12.0))
                    .child(small(note).text_color(note_color)),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(copy)
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                popover::btn_ghost(&theme, close, "report-problem-close")
                                    .id("report-problem-close")
                                    .debug_selector(|| "report-problem-close".into())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_report_problem(cx);
                                    })),
                            )
                            .child(submit),
                    ),
            )
            .into_any_element();
        Some(popover::modal("report-problem-dialog", viewport, card))
    }

    /// Fixture hook (`sidebar-fixture`, `HALTERIO_SIDEBAR_REPORT`): the
    /// dialog `empty`, written for GitHub (`issue`) or for email (`email`,
    /// `logs` with logs), or after the email was opened (`opened`; nothing is opened here).
    pub fn fixture_report_problem(
        &mut self,
        what: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_report_problem(window, cx);
        let Some(report) = self.report_problem.as_mut() else {
            return;
        };
        if what == "empty" {
            return;
        }
        if what != "issue" {
            report.destination = Destination::Email;
        }
        report.logs = matches!(what, "logs" | "opened");
        let input = report.input.clone();
        input.update(cx, |input, cx| {
            input.set_text(
                "The terminal goes blank when I drag it to the side pane.\n\nI expected my shell to stay as it was. Resizing the window brings it back.",
                cx,
            )
        });
        if what == "opened" {
            // Once the edit above was handled, which clears the note.
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| {
                    if let Some(report) = this.report_problem.as_mut() {
                        report.opened = Some(report.destination.opened(false, true).into());
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(test)]
#[path = "report_problem_tests.rs"]
mod tests;
