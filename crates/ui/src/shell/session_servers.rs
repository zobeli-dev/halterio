//! The session card's Servers section: the dev servers running in the open
//! chat's project (an agent's `npm run dev`, yours from a terminal), from the
//! same `WatchPreviews` stream the browser pane's start page lists. A row
//! opens the server in a browser tab; the section hides while none runs.
use super::*;

/// The open chat's previews, kept while the card shows.
#[derive(Default)]
pub(super) struct SessionServers {
    snapshot: halterio_proto::PreviewSnapshot,
    /// The chat `snapshot` describes; it outlives the watch, so reopening
    /// the card shows the last list until the stream answers again.
    snapshot_chat: Option<String>,
    /// The chat the running watch follows.
    chat_id: Option<String>,
    _watch: Option<Task<()>>,
}

/// Who started a server, for its row: the open session, another session
/// (by title), an agent Halterio can't place, or nobody it knows of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owner {
    ThisSession,
    Session(String),
    Agent,
    Outside,
}

impl Owner {
    /// `title`: a session's title by chat id, None when this device doesn't
    /// know the chat (or it has none yet).
    fn of(
        service: &halterio_proto::PreviewService,
        open_chat: &str,
        title: impl Fn(&str) -> Option<String>,
    ) -> Self {
        match service.chat_id.as_deref() {
            Some(chat) if chat == open_chat => Self::ThisSession,
            Some(chat) => Self::Session(title(chat).unwrap_or_else(|| "Another session".into())),
            None if service.halterio_owned => Self::Agent,
            None => Self::Outside,
        }
    }

    /// The open session's servers first, then other sessions', then the rest.
    fn rank(&self) -> u8 {
        match self {
            Self::ThisSession => 0,
            Self::Session(_) => 1,
            Self::Agent => 2,
            Self::Outside => 3,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::ThisSession => "This session".into(),
            Self::Session(title) => truncate_title(title),
            Self::Agent => "Agent".into(),
            Self::Outside => "Not from an agent".into(),
        }
    }
}

fn truncate_title(title: &str) -> String {
    const MAX: usize = 32;
    if title.chars().count() <= MAX {
        title.to_owned()
    } else {
        title.chars().take(MAX - 1).collect::<String>().trim_end().to_owned() + "…"
    }
}

/// What a server is, beside its address: its framework ("Vite"), or for a
/// generic name ("Node HTTP server") the command that runs it.
fn server_kind(service: &halterio_proto::PreviewService) -> String {
    let generic = matches!(service.name.as_str(), "HTTP server" | "Node HTTP server");
    match service.command.as_deref() {
        Some(command) if generic => command.to_owned(),
        _ => service.name.clone(),
    }
}

/// A row's second line: who started it and how long it has run ("This
/// session · 5m ago", "Fix the login redirect · 12m ago").
fn server_detail(
    service: &halterio_proto::PreviewService,
    owner: &Owner,
    remote: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let mut parts = Vec::new();
    if remote {
        parts.push(service.device_name.clone());
    }
    parts.push(owner.label());
    if service.started_at > 0
        && let Some(started) = chrono::DateTime::from_timestamp_millis(service.started_at as i64)
    {
        parts.push(crate::pull_requests::compact_relative_time(started, now));
    }
    parts.join(" · ")
}

/// The services in row order with each one's owner: grouped by owner (see
/// [`Owner::rank`]), newest first within a group.
fn ordered_servers<'a>(
    services: &'a [halterio_proto::PreviewService],
    open_chat: &str,
    title: impl Fn(&str) -> Option<String>,
) -> Vec<(&'a halterio_proto::PreviewService, Owner)> {
    let mut rows: Vec<_> = services
        .iter()
        .map(|service| (service, Owner::of(service, open_chat, &title)))
        .collect();
    rows.sort_by_key(|(service, owner)| (owner.rank(), std::cmp::Reverse(service.started_at)));
    rows
}

impl Shell {
    /// Where `url`, a localhost address in `chat_id`'s session, opens on
    /// this computer, if the list at hand has its server.
    pub(super) fn session_server_address(&self, chat_id: &str, url: &str) -> Option<String> {
        let servers = &self.session_servers;
        (servers.snapshot_chat.as_deref() == Some(chat_id) && servers._watch.is_some())
            .then(|| crate::browser::model::preview_address(url, &servers.snapshot))
            .flatten()
    }

    /// Follow the open chat's previews (idempotent per chat); retries every
    /// 2s while the stream fails or ends.
    fn ensure_session_servers(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.session_servers.chat_id.as_deref() == Some(chat_id) {
            return;
        }
        // Engine still booting: the next render retries.
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.session_servers.chat_id = Some(chat_id.to_owned());
        let chat_id = chat_id.to_owned();
        self.session_servers._watch = Some(cx.spawn(async move |this, cx| {
            loop {
                if let Ok(mut rx) = engine
                    .client()
                    .subscribe(
                        methods::WATCH_PREVIEWS,
                        serde_json::json!({ "chatId": chat_id }),
                    )
                    .await
                {
                    while let Some(value) = rx.recv().await {
                        let Ok(snapshot) =
                            serde_json::from_value::<halterio_proto::PreviewSnapshot>(value)
                        else {
                            continue;
                        };
                        let alive = this.update(cx, |this, cx| {
                            let servers = &mut this.session_servers;
                            if servers.snapshot_chat.as_deref() != Some(chat_id.as_str())
                                || servers.snapshot != snapshot
                            {
                                servers.snapshot = snapshot;
                                servers.snapshot_chat = Some(chat_id.clone());
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }

    /// Fixture hook: the open session's project runs four dev servers: one
    /// this session's agent started, one another session's, a test run's
    /// from a session this device doesn't know, and one from your own
    /// terminal.
    #[cfg(any(test, feature = "project-palette-fixture"))]
    pub fn fixture_session_servers(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let chat_id = state.selected_chat.clone().unwrap_or_default();
        let other_chat = state
            .chats
            .iter()
            .find(|c| c.id != chat_id && c.title.is_some())
            .map(|c| c.id.clone());
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let service = |id: &str,
                       name: &str,
                       command: &str,
                       port: u16,
                       chat: Option<String>,
                       minutes_ago: u64| halterio_proto::PreviewService {
            id: id.into(),
            project_id: "fieldnotes".into(),
            project_name: "fieldnotes".into(),
            project_cwd: "/tmp/fieldnotes".into(),
            device_id: "local".into(),
            device_name: "This device".into(),
            hostname: format!("{id}.fieldnotes.localhost"),
            name: name.into(),
            port,
            pid: u32::from(port),
            cwd: "/tmp/fieldnotes".into(),
            started_at: now - minutes_ago * 60_000,
            halterio_owned: chat.is_some(),
            chat_id: chat,
            command: Some(command.into()),
        };
        self.session_servers = SessionServers {
            snapshot: halterio_proto::PreviewSnapshot {
                services: vec![
                    service("api", "Node HTTP server", "node server", 9225, None, 130),
                    service("web", "Vite", "node vite", 5173, Some(chat_id.clone()), 4),
                    service(
                        "worker",
                        "Node HTTP server",
                        "node wrangler dev",
                        8788,
                        other_chat,
                        12,
                    ),
                    service(
                        "stub",
                        "HTTP server",
                        "test halterio_engine",
                        50911,
                        Some("subagent-run".into()),
                        0,
                    ),
                ],
                ..Default::default()
            },
            snapshot_chat: Some(chat_id.clone()),
            chat_id: Some(chat_id),
            _watch: None,
        };
        self.show_session_info(cx);
    }

    /// Stop following previews while nothing shows them; the last list stays
    /// for the chat it describes.
    pub(super) fn release_session_servers(&mut self) {
        self.session_servers.chat_id = None;
        self.session_servers._watch = None;
    }

    /// The Servers section for `chat`: a heading and a row per server, or
    /// nothing while none runs.
    pub(super) fn render_session_info_servers(
        &mut self,
        chat: &halterio_proto::Chat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.ensure_session_servers(&chat.id, cx);
        let snapshot = &self.session_servers.snapshot;
        if self.session_servers.snapshot_chat.as_deref() != Some(chat.id.as_str())
            || snapshot.services.is_empty()
        {
            return Vec::new();
        }
        let mut rows: Vec<AnyElement> = vec![
            popover::picker_divider().into_any_element(),
            popover::menu_heading(theme, "Servers").into_any_element(),
        ];
        let titles: std::collections::HashMap<&str, String> = self
            .state
            .read(cx)
            .chats
            .iter()
            .filter_map(|c| {
                let title = c.title.clone().filter(|t| !t.trim().is_empty())?;
                Some((c.id.as_str(), title))
            })
            .collect();
        let now = chrono::Utc::now();
        let ordered: Vec<_> = ordered_servers(&snapshot.services, &chat.id, |id| {
            titles.get(id).cloned()
        })
        .into_iter()
        .map(|(service, owner)| {
            let detail = server_detail(service, &owner, snapshot.remote, now);
            (service.clone(), server_kind(service), detail)
        })
        .collect();
        drop(titles);
        for (service, kind, detail) in &ordered {
            // Without the proxy the pane opens the port itself, or says why
            // it can't when the server is on another computer.
            let url = match &snapshot.error {
                None => service.url(snapshot.proxy_port),
                Some(_) => format!("http://localhost:{}/", service.port),
            };
            let address = SharedString::from(format!("localhost:{}", service.port));
            let detail = SharedString::from(detail.clone());
            let kind = SharedString::from(kind.clone());
            let row_id = SharedString::from(format!("session-info-server-{}", service.id));
            rows.push(
                popover::picker_row(theme, false, false, row_id.clone())
                    .id(row_id)
                    .py(px(4.0))
                    .tooltip(crate::settings::widgets::text_tooltip(format!(
                        "Open {address} in a browser tab"
                    )))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_session_info_overlay(cx);
                        this.add_browser_surface(Some(url.clone()), window, cx);
                    }))
                    .child(popover::picker_icon_slot(session_info::row_glyph(
                        icons::GLOBE,
                        theme,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().flex_none().child(address))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(theme.text_muted)
                                            .child(kind),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .text_color(theme.text_muted)
                                    .child(detail),
                            ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(owned: bool) -> halterio_proto::PreviewService {
        halterio_proto::PreviewService {
            id: "web".into(),
            project_id: "p".into(),
            project_name: "site".into(),
            project_cwd: "/site".into(),
            device_id: "d".into(),
            device_name: "Studio".into(),
            hostname: "web.site.localhost".into(),
            name: "Vite".into(),
            port: 5173,
            pid: 1,
            cwd: "/site".into(),
            started_at: 0,
            halterio_owned: owned,
            chat_id: None,
            command: Some("node vite".into()),
        }
    }

    fn started_by(chat: &str, started_at: u64) -> halterio_proto::PreviewService {
        halterio_proto::PreviewService {
            chat_id: Some(chat.into()),
            started_at,
            ..service(true)
        }
    }

    fn titles(id: &str) -> Option<String> {
        (id == "other").then(|| "Fix the login redirect loop on Safari".into())
    }

    #[test]
    fn the_detail_says_who_started_it_and_when() {
        let now = chrono::DateTime::from_timestamp_millis(10 * 60_000).unwrap();
        let detail = |service: &halterio_proto::PreviewService, remote: bool| {
            server_detail(service, &Owner::of(service, "open", titles), remote, now)
        };
        assert_eq!(detail(&service(true), false), "Agent");
        assert_eq!(detail(&service(false), false), "Not from an agent");
        assert_eq!(detail(&service(true), true), "Studio · Agent");
        assert_eq!(detail(&started_by("open", 5 * 60_000), false), "This session · 5m ago");
        assert_eq!(
            detail(&started_by("other", 10 * 60_000), false),
            "Fix the login redirect loop on… · now"
        );
        assert_eq!(detail(&started_by("gone", 0), false), "Another session");
    }

    #[test]
    fn a_generic_name_gives_way_to_the_command() {
        assert_eq!(server_kind(&service(false)), "Vite");
        let generic = halterio_proto::PreviewService {
            name: "Node HTTP server".into(),
            command: Some("node wrangler dev".into()),
            ..service(false)
        };
        assert_eq!(server_kind(&generic), "node wrangler dev");
        let unnamed = halterio_proto::PreviewService { command: None, ..generic };
        assert_eq!(server_kind(&unnamed), "Node HTTP server");
    }

    #[test]
    fn rows_put_this_session_first_then_other_sessions_newest_first() {
        let services = vec![
            service(false),
            started_by("other", 1),
            started_by("open", 1),
            service(true),
            started_by("other", 2),
            started_by("open", 2),
        ];
        let order: Vec<_> = ordered_servers(&services, "open", titles)
            .into_iter()
            .map(|(s, owner)| (owner.rank(), s.started_at))
            .collect();
        assert_eq!(order, [(0, 2), (0, 1), (1, 2), (1, 1), (2, 0), (3, 0)]);
    }
}
