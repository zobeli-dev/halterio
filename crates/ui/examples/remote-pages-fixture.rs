//! A page another computer runs, in the browser pane of a real shell, at its
//! own `localhost` address (docs/design/cloud-computer.md, "Pages the session
//! runs"). Windows only, like the context it shows.
//!
//! "Studio" is this process: its ports 5173 and 3001 are answered by servers
//! on ports of their own, through the engine's real `ComputerProxy`. The page
//! checks itself (its address, a cookie shared with its API on 3001, a
//! WebSocket, a sign-in on another site that comes back) and shows the
//! result, and comes back by itself when the engine restarts; the run ends with PASS or what went wrong.
//!
//! HALTERIO_REMOTE_PAGES picks what stays on screen: `page` (the default),
//! `closed` (a port nothing answers) or `start` (the tab's start page).
//! HALTERIO_REMOTE_PAGES_LIGHT uses the light theme.
#[cfg(not(windows))]
fn main() {
    eprintln!("Another computer's pages open at their own address on Windows only.");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    fixture::run()
}

#[cfg(windows)]
mod fixture {
    use futures::StreamExt;
    use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
    use halterio_preview::computer_proxy::{ComputerProxy, Opener, USERNAME};
    use halterio_preview::mux::{self, BoxIo, Connector};
    use halterio_rpc::{RpcError, RpcReply, RpcService, methods};
    use halterio_ui::*;
    use serde_json::json;
    use std::{
        collections::HashMap,
        sync::Arc,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_util::sync::CancellationToken;

    const CHAT: &str = "remote-pages-fixture";
    const DEVICE: &str = "studio";

    const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Checking</title>
<style>body{background:#f6f5ed;color:#263d31;font:15px system-ui;padding:32px}h1{font:38px Georgia}li{line-height:1.9}</style>
<h1>Fieldnotes</h1><p>This page runs on Studio.</p><ul id=list></ul>
<script>
const say = (name, ok) => { const li = document.createElement('li'); li.textContent = (ok ? '✓ ' : '✗ ') + name; list.append(li); return ok };
(async () => {
  const signedIn = location.pathname === '/callback';
  const results = [];
  const check = async (name, run) => { let ok = false; try { ok = await run() } catch (e) { name += ': ' + e } results.push([name, say(name, ok)]) };
  await check('its own address, ' + location.host, () => location.host === 'localhost:5173');
  await check('the API on port 3001 has the cookie', async () => {
    const answer = await (await fetch('http://localhost:3001/api', { credentials: 'include' })).json();
    return answer.cookie.includes('visit=1');
  });
  await check('hot reload’s WebSocket', () => new Promise((yes, no) => {
    const socket = new WebSocket('ws://localhost:5173/hmr');
    socket.onmessage = () => yes(true); socket.onerror = () => no('no connection');
  }));
  if (signedIn) await check('back from the sign-in, still the same visit', () => document.cookie.includes('visit=1') && location.search === '?code=1');
  const failed = results.filter(([, ok]) => !ok).map(([name]) => name);
  document.title = failed.length ? 'Failed: ' + failed.join('; ') : signedIn ? 'Signed in' : 'Loaded';
})();
</script>"#;

    /// Studio: its ports, as this process serves them.
    struct Studio(HashMap<String, u16>);
    #[async_trait::async_trait]
    impl Connector for Studio {
        async fn connect(&self, service: &str) -> anyhow::Result<BoxIo> {
            let port = self.0.get(service);
            let port = port.ok_or_else(|| anyhow::anyhow!("nothing listens there"))?;
            Ok(Box::new(TcpStream::connect(("127.0.0.1", *port)).await?))
        }
    }

    /// This computer's engine, as far as a browser tab needs it.
    struct Engine {
        ports: HashMap<String, u16>,
        /// Replaced by a restart, which ends what the last one opened.
        proxy: tokio::sync::watch::Sender<Arc<ComputerProxy>>,
        /// How often the page was served.
        served: Arc<AtomicUsize>,
    }
    impl Engine {
        async fn restart(&self) -> anyhow::Result<()> {
            self.proxy.send_replace(way_to(&self.ports).await?);
            Ok(())
        }
    }
    #[async_trait::async_trait]
    impl RpcService for Engine {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            let first = match method {
                methods::ENGINE_INFO => {
                    let info: halterio_proto::EngineInfo = serde_json::from_value(json!({
                        "version": env!("CARGO_PKG_VERSION"), "deviceId": "local", "workspaceScope": "local",
                    }))
                    .map_err(|err| RpcError::Failed(err.to_string()))?;
                    return RpcReply::value(&info);
                }
                methods::OPEN_COMPUTER_PROXY if params["deviceId"] == DEVICE => {
                    let mut restarted = self.proxy.subscribe();
                    let proxy = restarted.borrow_and_update().clone();
                    let way = json!({
                        "port": proxy.port, "username": USERNAME, "password": proxy.password,
                    });
                    let held = (proxy.lease(), restarted);
                    let open = futures::stream::unfold(held, |(lease, mut restarted)| async move {
                        let _held = lease;
                        let _ = restarted.changed().await;
                        None::<(serde_json::Value, _)>
                    });
                    let way = futures::stream::once(async { way });
                    return Ok(RpcReply::Stream(way.chain(open).boxed()));
                }
                methods::WATCH_PREVIEWS => json!({
                    "proxyPort": 7331, "error": null, "remote": true,
                    "services": [{
                        "id": "web", "projectId": "project", "projectName": "fieldnotes",
                        "projectCwd": "/home/me/fieldnotes", "deviceId": DEVICE, "deviceName": "Studio",
                        "hostname": "studio.fieldnotes.localhost", "name": "Vite", "port": 5173, "pid": 1,
                        "cwd": "/home/me/fieldnotes", "startedAt": 0, "halterioOwned": true,
                    }],
                }),
                _ => return Err(RpcError::UnknownMethod(method.to_owned())),
            };
            let first = futures::stream::once(async { first });
            Ok(RpcReply::Stream(first.chain(futures::stream::pending()).boxed()))
        }
    }

    /// Answers each connection's one request with `answer(path, cookie)`.
    async fn serve(
        answer: impl Fn(&str, &str) -> String + Send + Sync + 'static,
    ) -> std::io::Result<u16> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        match socket.read_u8().await {
                            Ok(byte) => head.push(byte),
                            Err(_) => return,
                        }
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let header = |name: &str| {
                        head.lines()
                            .find(|line| line.to_ascii_lowercase().starts_with(name))
                            .and_then(|line| line.split_once(": "))
                            .map_or("", |(_, value)| value.trim())
                            .to_owned()
                    };
                    let key = header("sec-websocket-key");
                    if !key.is_empty() {
                        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
                        let reply = format!(
                            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                        );
                        let _ = socket.write_all(reply.as_bytes()).await;
                        let _ = socket.write_all(b"\x81\x02hi").await;
                        let _ = socket.read_u8().await;
                        return;
                    }
                    let path = head.split(' ').nth(1).unwrap_or("/");
                    let reply = answer(path, &header("cookie"));
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        Ok(port)
    }

    fn reply(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{headers}\r\n{body}",
            body.len()
        )
    }

    async fn studio() -> anyhow::Result<Engine> {
        // Another site, where the person signs in: a public name, so the
        // browser takes it for one, that resolves to this computer.
        let site = serve(|_, _| {
            let back = "Location: http://localhost:5173/callback?code=1\r\n";
            reply("302 Found", back, "")
        })
        .await?;
        let served = Arc::new(AtomicUsize::new(0));
        let count = served.clone();
        let web = serve(move |path, _| match path {
            "/login" => {
                let to = format!("Location: http://localtest.me:{site}/authorize\r\n");
                reply("302 Found", &to, "")
            }
            "/favicon.ico" => reply("404 Not Found", "", ""),
            _ => {
                count.fetch_add(1, Ordering::Relaxed);
                let headers = "Content-Type: text/html\r\nSet-Cookie: visit=1\r\n";
                reply("200 OK", headers, PAGE)
            }
        })
        .await?;
        let api = serve(|_, cookie| {
            let headers = "Content-Type: application/json\r\nAccess-Control-Allow-Origin: http://localhost:5173\r\nAccess-Control-Allow-Credentials: true\r\n";
            reply("200 OK", headers, &json!({ "cookie": cookie }).to_string())
        })
        .await?;
        let ports = HashMap::from([("port:5173".into(), web), ("port:3001".into(), api)]);
        let proxy = tokio::sync::watch::Sender::new(way_to(&ports).await?);
        Ok(Engine {
            ports,
            proxy,
            served,
        })
    }

    async fn way_to(ports: &HashMap<String, u16>) -> anyhow::Result<Arc<ComputerProxy>> {
        let stop = CancellationToken::new();
        let mux = mux::local(Arc::new(Studio(ports.clone())), stop.clone());
        let open: Opener = Arc::new(move |port| {
            let mux = mux.clone();
            Box::pin(async move { mux.open(&format!("port:{port}"), false).await })
        });
        Ok(Arc::new(ComputerProxy::start(open, stop).await?))
    }

    async fn pause(cx: &AsyncApp, ms: u64) {
        cx.background_executor().timer(Duration::from_millis(ms)).await;
    }

    pub fn run() -> anyhow::Result<()> {
        let runtime = tokio::runtime::Runtime::new()?;
        let _guard = runtime.enter();
        tracing_subscriber::fmt().with_env_filter("warn").init();
        let temp = tempfile::tempdir()?;
        let data = temp.path().to_path_buf();
        let what = std::env::var("HALTERIO_REMOTE_PAGES").unwrap_or_else(|_| "page".into());
        let ipc_port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let engine = Arc::new(runtime.block_on(studio())?);
        let _ipc = runtime.block_on(halterio_engine::serve_ipc(ipc_port, &data, engine.clone()))?;
        let tokio = runtime.handle().clone();
        let boot = EngineBootConfig { data_dir: data.clone(), ipc_port, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
        gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings.save(&data).unwrap();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
            theme_library::init(data.clone(), cx);
            let light = std::env::var_os("HALTERIO_REMOTE_PAGES_LIGHT").is_some();
            appearance::init(if light { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
            history::init(settings.git_history_columns, settings.git_history_column_widths, settings.git_history_column_order, settings.git_history_author_display, cx);
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
                s.local_device_id = Some("local".into());
                let now = chrono::Utc::now().to_rfc3339();
                s.devices = vec![
                    serde_json::from_value(json!({"id":"local","name":"This device","platform":"windows","lastSeenAt":null})).unwrap(),
                    serde_json::from_value(json!({"id":DEVICE,"name":"Studio","platform":"macos","lastSeenAt":now})).unwrap(),
                ];
                s.selected_chat = Some(CHAT.into());
                s.selected_space = Some("project".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.spaces = vec![serde_json::from_value(json!({"id":"project","deviceId":DEVICE,"path":"/home/me/fieldnotes","createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
                s.chats = vec![serde_json::from_value(json!({"id":CHAT,"deviceId":DEVICE,"spaceId":"project","title":"Build the Fieldnotes page","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];
                s
            });
            let window = cx.open_window(WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.), px(30.)), size(px(1280.), px(800.))))),
                ..Default::default()
            }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
            state.update(cx, |_, cx| cx.notify());
            cx.spawn(async move |cx| {
                let run: anyhow::Result<()> = async {
                    pause(cx, 1200).await;
                    let (_, browser) = window.update(cx, |shell, window, cx| shell.fixture_open_browser(None, window, cx))?;
                    browser.update(cx, |browser, cx| {
                        browser.set_other_computer(Some(browser::OtherComputer { name: "Studio".into(), ..Default::default() }));
                        browser.set_reach(Some(browser::Reach { engine: handle.clone(), device_id: DEVICE.into(), root: data.join("studio") }));
                        browser.watch_previews(handle.clone(), CHAT.into(), cx);
                    });
                    let go = |to: &'static str, cx: &mut AsyncApp| window.update(cx, |_, window, cx| browser.update(cx, |browser, cx| browser.navigate(to, window, cx)));
                    let title = |cx: &AsyncApp| browser.read_with(cx, |browser, _| browser.page.title.clone());
                    let wait_for = async |wanted: &str, cx: &mut AsyncApp| {
                        for _ in 0..200 {
                            let now = title(cx);
                            if now == wanted { return Ok(()); }
                            anyhow::ensure!(!now.starts_with("Failed"), "{now}");
                            pause(cx, 100).await;
                        }
                        anyhow::bail!("waited for “{wanted}”: {:?}", browser.read_with(cx, |browser, _| browser.page.clone()))
                    };
                    match what.as_str() {
                        "start" => return Ok(()),
                        "closed" => return go("http://localhost:4000/pricing", cx),
                        _ => {}
                    }
                    go("5173", cx)?;
                    wait_for("Loaded", cx).await?;
                    go("http://localhost:5173/login", cx)?;
                    wait_for("Signed in", cx).await?;
                    // The page is gone while the tab shows another site's.
                    go("http://localhost:4000/", cx)?;
                    pause(cx, 1500).await;
                    go("http://localhost:5173/", cx)?;
                    wait_for("Loaded", cx).await?;
                    // The engine restarts: the page comes back at its new port.
                    let before = engine.served.load(Ordering::Relaxed);
                    let restarting = engine.clone();
                    tokio.spawn(async move { restarting.restart().await }).await??;
                    for _ in 0..100 {
                        if engine.served.load(Ordering::Relaxed) > before { break; }
                        pause(cx, 100).await;
                    }
                    anyhow::ensure!(engine.served.load(Ordering::Relaxed) > before, "the page didn't come back after a restart: {:?}", browser.read_with(cx, |browser, _| browser.page.clone()));
                    wait_for("Loaded", cx).await?;
                    Ok(())
                }
                .await;
                match run {
                    Ok(()) => eprintln!("PASS: {what}"),
                    Err(error) => eprintln!("FAIL: {error:#}"),
                }
            })
            .detach();
        });
        Ok(())
    }
}
