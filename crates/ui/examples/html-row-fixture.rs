//! Agent pages in a real transcript, with isolated data: the row, the pane and
//! `html_preview` through the real engine read and the real `PageRenderer`.
//! Close the window to exit. No agent runs.
//!
//! `--capture <dir>` walks docs/design/inline-html.md §7's list and writes a
//! PNG of each step plus `result.txt`: rows scrolling past the composer, the
//! theme flipping, a resize, the pane opening, a second page replacing the
//! first, a link waiting for a confirmation, and leaving the chat. A live page
//! is a native view that a GPUI capture can't see, so it's snapshotted too.
//!
//! With `--engine <halterio-engine>` it also goes end to end with no model: the
//! real MCP server, as an agent in a held turn, calls `html_preview` and
//! `show_html` against this isolated engine, and the page arrives in the
//! transcript through the same watch a real chat uses.
//!
//! Link clicks are `NSEvent`s through the window's `sendEvent:`, which WebKit
//! treats as trusted, so they go through `may_open_external` and the strip's
//! real press handling. They need no permission and don't move the cursor. The
//! one URL they could open is recorded instead of sent to a browser.
//!
//! `--quit-spin`, built with `html-page-fixture` too, opens a spinning page,
//! prints `SPIN_PID=<web process>` and quits: run by something that watches
//! how long that process outlives the app.
//!
//! On a platform with no pages every row is the tile, and that's the check.
use async_trait::async_trait;
use futures::{StreamExt as _, stream::BoxStream};
use gpui::{AppContext, Bounds, SharedString, WindowBounds, WindowOptions, px, size};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_ui::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;

const CHART: &str = r##"<!doctype html><meta charset=utf-8>
<style>
  body { margin: 0; padding: 20px 24px; }
  h1 { margin: 0 0 12px; font-size: 16px; font-weight: 600 }
  .bar { height: 26px; margin: 6px 0; border-radius: var(--radius); }
</style>
<h1>Latency by region</h1>
<div id=bars></div>
<small id=stamp></small>
<script>
  stamp.textContent = performance.timeOrigin + performance.now();
  [[92, 1], [64, 2], [41, 3], [78, 4]].forEach(([width, color]) => {
    const bar = document.createElement("div");
    bar.className = "bar";
    bar.style.width = width + "%";
    bar.style.background = `var(--chart-${color})`;
    bars.appendChild(bar);
  });
</script>"##;

const FANCY: &str = r##"<!doctype html><meta charset=utf-8>
<style>
  body { margin: 0; padding: 24px; background: var(--card); }
  canvas { width: 100%; height: 160px; display: block; }
  canvas { border-top: 6px solid var(--accent); }
  p { color: var(--muted-foreground); }
</style>
<canvas id=c width=1200 height=320></canvas>
<p>A canvas drawn in requestAnimationFrame, and a link:
<a href="https://example.com/?from=page">example.com</a></p>
<script>
  requestAnimationFrame(() => {
    const g = c.getContext("2d");
    g.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--chart-2");
    for (let i = 0; i < 24; i++) g.fillRect(i * 50, 320 - 14 * i, 40, 14 * i);
  });
</script>"##;

const LINK: &str = r##"<!doctype html><meta charset=utf-8>
<style>body { margin: 0 } a { display: block; height: 100vh; padding: 24px; }</style>
<a href="https://example.com/report?from=page">The whole page is a link.</a>"##;

/// The whole page a link past 8 KiB. A script tries it first, which must say
/// nothing: nobody clicked.
fn long_link() -> String {
    let long = "x".repeat(9 * 1024);
    format!(
        r##"<!doctype html><meta charset=utf-8>
<style>body {{ margin: 0 }} a {{ display: block; height: 100vh; padding: 24px; }}</style>
<a id=far href="https://example.com/?{long}">This link is too long to show.</a>
<script>setTimeout(() => far.click(), 200)</script>"##
    )
}

const SPIN: &str = "<!doctype html><p>Never finishes.</p><script>for (;;);</script>";

const EMPTY: &str = "<!doctype html><meta charset=utf-8><style>body{margin:0}</style>";

fn tall() -> String {
    let lines: String = (1..=120)
        .map(|n| format!("<p style='margin:0;height:50px'>Line {n} of a page that goes on.</p>"))
        .collect();
    format!(
        "<!doctype html><meta charset=utf-8><style>body{{margin:0;padding:0 24px}}</style>{lines}"
    )
}

const REPORT: &str = r##"<!doctype html><meta charset=utf-8>
<style>body { margin: 0; padding: 20px 24px; } img { width: 64px; display: block; }</style>
<img src="asset:logo.png" alt="">
<h1 style="font-size:16px">From an agent</h1>
<p style="color:var(--muted-foreground)">Written to a file and passed by path.</p>
<script>console.log("the page ran")</script>"##;

/// A turn that stays open until the fixture ends it: `show_html` only works
/// inside one, and no model is involved.
struct HeldTurn {
    events: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
}

#[async_trait]
impl Harness for HeldTurn {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held turn"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let events = self.events.lock().unwrap().take().expect("one turn");
        Ok(futures::stream::unfold(events, |mut events| async move {
            events.recv().await.map(|event| (Ok(event), events))
        })
        .boxed())
    }
}

/// `halterio-engine mcp`, spoken to the way a harness does.
struct AgentMcp {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
    next: u64,
}

impl AgentMcp {
    fn start(binary: &Path, port: u16, data: &Path, chat: &str, device: &str, cwd: &Path) -> Self {
        let mut child = Command::new(binary)
            .arg("mcp")
            .current_dir(cwd)
            .env("HALTERIO_IPC_PORT", port.to_string())
            .env("HALTERIO_DATA_DIR", data)
            .env("HALTERIO_CHAT_ID", chat)
            .env("HALTERIO_DEVICE_ID", device)
            // Agents aren't offered pages any more (DAN-101); this fixture
            // still checks the page path end to end.
            .env("HALTERIO_SHOW_HTML", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the MCP server starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 0,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next += 1;
        let request =
            json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        writeln!(self.stdin, "{request}")?;
        self.stdin.flush()?;
        loop {
            let mut line = String::new();
            anyhow::ensure!(self.stdout.read_line(&mut line)? > 0, "the server closed");
            let reply: Value = serde_json::from_str(&line)?;
            if reply["id"] == self.next {
                return Ok(reply);
            }
        }
    }

    /// `tools/call`'s content, or what the server refused with.
    fn tool(&mut self, name: &str, arguments: Value) -> anyhow::Result<Vec<Value>> {
        let reply = self.call(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )?;
        anyhow::ensure!(reply["result"]["isError"] != true, "{name}: {reply}");
        anyhow::ensure!(reply.get("error").is_none(), "{name}: {reply}");
        Ok(reply["result"]["content"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
}

impl Drop for AgentMcp {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// What an end-to-end run needs: the MCP server, and the way to end the turn.
struct Agent {
    binary: PathBuf,
    port: u16,
    data: PathBuf,
    device: String,
    cwd: PathBuf,
    turn: mpsc::UnboundedSender<AgentEvent>,
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn pause(cx: &mut gpui::AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn capture(
    window: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
    dir: &Path,
    name: &str,
) -> anyhow::Result<()> {
    window.update(cx, |_, window, cx| {
        window.draw(cx).clear();
        if let Ok(image) = window.render_to_image() {
            image.save(dir.join(format!("{name}.png"))).ok();
        }
    })?;
    Ok(())
}

type Pages = Vec<(SharedString, String)>;

fn pages(transcript: &gpui::Entity<transcript::Transcript>, cx: &mut gpui::AsyncApp) -> Pages {
    transcript.read_with(cx, |transcript, cx| transcript.fixture_pages(cx))
}

/// Keep the transcript drawing until `done`, or say what it shows instead.
async fn wait_for(
    transcript: &gpui::Entity<transcript::Transcript>,
    window: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
    what: &str,
    done: impl Fn(&Pages) -> bool,
) -> anyhow::Result<Pages> {
    for _ in 0..240 {
        window.update(cx, |_, window, cx| window.draw(cx).clear())?;
        let now = pages(transcript, cx);
        if done(&now) {
            return Ok(now);
        }
        pause(cx, 100).await;
    }
    anyhow::bail!("gave up waiting for {what}: {:?}", pages(transcript, cx));
}

fn shown<'a>(pages: &'a Pages, row: &str) -> &'a str {
    pages
        .iter()
        .find(|(id, _)| id.ends_with(row))
        .map_or("(no row)", |(_, shown)| shown.as_str())
}

/// The whole walk. Each `ensure!` is a thing §7 asks for.
async fn self_check(
    shell: gpui::WindowHandle<shell::Shell>,
    state: gpui::Entity<state::AppState>,
    dir: &Path,
    other_chat: &str,
    agent: Option<Agent>,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let window: gpui::AnyWindowHandle = shell.into();
    let transcript = shell.update(cx, |shell, _, _| shell.fixture_transcript())?;
    let mut log = String::new();
    pause(cx, 1200).await;
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(0, 0.0, cx)
    });

    let supported = cx.update(|_| design::model::ViewPolicy::pages_supported());
    log += &format!("pages_supported: {supported}\n");
    if !supported {
        let now = wait_for(&transcript, window, cx, "tiles", |pages| {
            !pages.is_empty() && pages.iter().all(|(_, shown)| shown.starts_with("tile"))
        })
        .await?;
        capture(window, cx, dir, "1-tiles")?;
        log += &format!("{now:?}\nPASS\n");
        print!("{log}");
        std::fs::write(dir.join("result.txt"), log)?;
        return Ok(());
    }

    let settled = |pages: &Pages| {
        !pages.is_empty()
            && pages
                .iter()
                .filter(|(id, _)| id.ends_with("chart") || id.ends_with("tall"))
                .count()
                == 2
            && shown(pages, "chart").starts_with("picture")
            && shown(pages, "tall").starts_with("picture")
    };
    let now = wait_for(&transcript, window, cx, "first pictures", settled).await?;
    capture(window, cx, dir, "1-pictures")?;
    log += &format!("pictures: {now:?}\n");
    anyhow::ensure!(shown(&now, "chart") == "picture", "chart isn't a picture");
    anyhow::ensure!(shown(&now, "tall") == "picture, cut", "tall isn't cut");

    // The rest of the rows, as they're scrolled to.
    let rows = transcript.read_with(cx, |transcript, _| transcript.fixture_row_count());
    for row in 0..rows {
        transcript.update(cx, |transcript, cx| {
            transcript.fixture_scroll_to(row, 0.0, cx)
        });
        pause(cx, 250).await;
    }
    let now = wait_for(&transcript, window, cx, "every row", |pages| {
        [
            "fancy", "spin", "empty", "secret", "forged", "link", "far", "gone",
        ]
        .iter()
        .all(|row| shown(pages, row) != "unpainted" && shown(pages, row) != "(no row)")
            && !pages.iter().any(|(_, shown)| shown == "placeholder")
    })
    .await?;
    log += &format!("all rows: {now:?}\n");
    anyhow::ensure!(shown(&now, "fancy") == "picture", "rAF page");
    anyhow::ensure!(
        shown(&now, "spin").contains("didn’t finish rendering"),
        "spinning page: {now:?}"
    );
    anyhow::ensure!(shown(&now, "empty") == "empty", "empty page: {now:?}");
    anyhow::ensure!(
        shown(&now, "secret").contains("isn’t a page file"),
        "a peer's path was rendered: {now:?}"
    );
    anyhow::ensure!(
        shown(&now, "forged").contains("isn’t a page file"),
        "a forged upload was rendered: {now:?}"
    );
    anyhow::ensure!(
        shown(&now, "gone").contains("file is missing"),
        "missing page: {now:?}"
    );
    // Look at the rest: the bottom of a cut page, and the tiles.
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(3, 780.0, cx)
    });
    pause(cx, 400).await;
    capture(window, cx, dir, "2-cut")?;
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(rows.saturating_sub(10), 0.0, cx)
    });
    pause(cx, 400).await;
    capture(window, cx, dir, "2-tiles")?;
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(rows.saturating_sub(4), 0.0, cx)
    });
    pause(cx, 400).await;
    capture(window, cx, dir, "2-tiles-2")?;
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(0, 0.0, cx)
    });
    pause(cx, 400).await;

    // The hover pill.
    window.update(cx, |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: gpui::point(px(760.), px(320.)),
                pressed_button: None,
                modifiers: gpui::Modifiers::default(),
            }),
            cx,
        );
    })?;
    pause(cx, 300).await;
    capture(window, cx, dir, "2-hover")?;

    // Right-click, Copy image: the picture, back as a PNG. The clipboard is
    // the user's, so it's put back.
    let chart = pages(&transcript, cx)
        .into_iter()
        .find(|(id, _)| id.ends_with("chart"))
        .map(|(id, _)| id)
        .expect("chart row");
    let previous = cx.update(|cx| cx.read_from_clipboard());
    window.update(cx, |_, window, cx| {
        transcript.update(cx, |transcript, cx| {
            transcript.fixture_copy_page(&chart, window, cx)
        })
    })?;
    pause(cx, 1500).await;
    let copied = cx.update(|cx| {
        cx.read_from_clipboard().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                gpui::ClipboardEntry::Image(image) => Some(image.bytes().len()),
                _ => None,
            })
        })
    });
    if let Some(previous) = previous {
        cx.update(|cx| cx.write_to_clipboard(previous));
    }
    log += &format!("copy image: {copied:?} bytes\n");
    anyhow::ensure!(copied.is_some_and(|bytes| bytes > 0), "no image copied");

    // Rows past the composer: a picture fades under the glass like anything.
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(1, 40.0, cx)
    });
    pause(cx, 400).await;
    capture(window, cx, dir, "2-scrolled")?;
    let idle = transcript.read_with(cx, |transcript, cx| transcript.fixture_page_stats(cx));
    log += &format!("resident: {idle:?}\n");

    // The theme flips: the rows on screen render again and keep their
    // pictures until the new ones land.
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_scroll_to(0, 0.0, cx)
    });
    pause(cx, 300).await;
    let dark = transcript.read_with(cx, |transcript, cx| transcript.fixture_page_themes(cx));
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
    window.update(cx, |_, window, cx| window.draw(cx).clear())?;
    let during = pages(&transcript, cx);
    log += &format!("theme flipped, right away: {during:?}\n");
    anyhow::ensure!(
        shown(&during, "chart").starts_with("picture"),
        "the old picture should stay until the new one lands"
    );
    pause(cx, 3000).await;
    let now = wait_for(&transcript, window, cx, "light pictures", settled).await?;
    capture(window, cx, dir, "3-light")?;
    let light = transcript.read_with(cx, |transcript, cx| transcript.fixture_page_themes(cx));
    log += &format!("light: {now:?}\n");
    anyhow::ensure!(
        dark != light && !light.is_empty(),
        "the pictures on screen didn't render again"
    );
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Dark, cx));
    pause(cx, 3000).await;
    wait_for(&transcript, window, cx, "dark pictures", settled).await?;

    // A resize: the old picture scales at once, a new one lands soon after.
    window.update(cx, |_, window, _| window.resize(size(px(980.), px(900.))))?;
    pause(cx, 120).await;
    capture(window, cx, dir, "4-resized-at-once")?;
    pause(cx, 3000).await;
    wait_for(&transcript, window, cx, "resized pictures", settled).await?;
    capture(window, cx, dir, "5-resized")?;
    window.update(cx, |_, window, _| window.resize(size(px(1400.), px(900.))))?;
    pause(cx, 1500).await;
    wait_for(&transcript, window, cx, "wide pictures", settled).await?;

    // A click opens the live page.
    let row = |name: &str, cx: &mut gpui::AsyncApp| {
        pages(&transcript, cx)
            .into_iter()
            .find(|(id, _)| id.ends_with(name))
            .map(|(id, _)| id)
    };
    let chart = row("chart", cx).expect("chart row");
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_open_page(&chart, cx)
    });
    let view = wait_view(shell, cx).await?;
    window.update(cx, |_, window, cx| window.draw(cx).clear())?;
    pause(cx, 1500).await;
    capture(window, cx, dir, "6-pane")?;
    let (first, title) = shell
        .update(cx, |shell, _, _| shell.fixture_live_page())?
        .expect("a live page");
    log += &format!("pane: {first} {title}\n");
    anyhow::ensure!(title == "Latency by region", "pane title");
    let presented = shell.update(cx, |shell, _, cx| shell.fixture_page_presented(cx))?;
    anyhow::ensure!(presented, "the live page isn't on screen");
    let before = snapshot(&view, dir, "6-pane-page", cx).await?;

    // Reload goes through the host, the one way in. The page stamps when it
    // ran, so a new picture means it really ran again.
    shell.update(cx, |shell, _, cx| shell.fixture_reload_page(cx))?;
    pause(cx, 800).await;
    let loaded = view.update(cx, |view, cx| view.when_loaded(Duration::from_secs(8), cx));
    loaded.await.map_err(anyhow::Error::msg)?;
    pause(cx, 300).await;
    let after = snapshot(&view, dir, "6-pane-page-reloaded", cx).await?;
    let failed = view.read_with(cx, |view, _| view.error().map(str::to_owned));
    log += &format!("reload: error {failed:?}, ran again {}\n", before != after);
    anyhow::ensure!(failed.is_none(), "Reload failed: {failed:?}");
    anyhow::ensure!(before != after, "Reload didn't run the page again");

    // A link waits in GPUI's strip with its whole URL, Open dead at first.
    let long = format!(
        "https://example.com/report?token={}&next=/a/very/long/path",
        "s3cret".repeat(160)
    );
    let far = gpui::point(px(20.), px(800.));
    shell.update(cx, |shell, _, _| shell.fixture_set_pointer(far))?;
    shell.update(cx, |shell, _, cx| shell.fixture_page_link(&long, cx))?;
    window.update(cx, |_, window, cx| window.draw(cx).clear())?;
    pause(cx, 100).await;
    capture(window, cx, dir, "7-link-disarmed")?;
    let waiting = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
    anyhow::ensure!(
        waiting == Some((long.clone(), false)),
        "the link: {waiting:?}"
    );
    // Another can't take its place.
    shell.update(cx, |shell, _, cx| {
        shell.fixture_page_link("https://b.example/", cx)
    })?;
    // It's alive once the delay is out and the pointer has moved.
    let moved = gpui::point(px(420.), px(800.));
    shell.update(cx, |shell, _, _| shell.fixture_set_pointer(moved))?;
    pause(cx, 700).await;
    capture(window, cx, dir, "7-link-armed")?;
    let waiting = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
    anyhow::ensure!(
        waiting == Some((long.clone(), true)),
        "the link: {waiting:?}"
    );
    shell.update(cx, |shell, _, cx| shell.fixture_cancel_page_link(cx))?;
    // Past 8 KiB there's nothing to confirm.
    let huge = format!("https://example.com/?{}", "x".repeat(2 * 1024 * 1024));
    shell.update(cx, |shell, _, cx| shell.fixture_page_link(&huge, cx))?;
    window.update(cx, |_, window, cx| window.draw(cx).clear())?;
    pause(cx, 100).await;
    capture(window, cx, dir, "7-link-too-long")?;
    let waiting = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
    anyhow::ensure!(waiting == Some(("(too long)".into(), false)), "{waiting:?}");
    shell.update(cx, |shell, _, cx| shell.fixture_cancel_page_link(cx))?;

    log += &pointer_frames_agree(shell, cx)?;
    log += &real_link_click(shell, &transcript, dir, cx).await?;
    log += &real_long_link(shell, &transcript, dir, cx).await?;

    // A second page replaces the first, in place.
    let fancy = row("fancy", cx).expect("fancy row");
    transcript.update(cx, |transcript, cx| {
        transcript.fixture_open_page(&fancy, cx)
    });
    for _ in 0..50 {
        let id = shell.update(cx, |shell, _, _| shell.fixture_live_page())?;
        if id.is_some_and(|(id, _)| id != first) {
            break;
        }
        pause(cx, 100).await;
    }
    let view = wait_view(shell, cx).await?;
    pause(cx, 1500).await;
    capture(window, cx, dir, "8-replaced")?;
    snapshot(&view, dir, "8-replaced-page", cx).await?;

    // The theme, live: the same view for an accent, a new one for a flip to
    // light, because `prefers-color-scheme` is fixed when a view is made.
    cx.update(|cx| {
        appearance::set_accent(
            halterio_theme::AccentSelection::Preset(halterio_theme::AccentPreset::Pink),
            cx,
        )
    });
    pause(cx, 500).await;
    let same = shell
        .update(cx, |shell, _, _| shell.fixture_live_page_view())?
        .is_some_and(|live| live == view);
    anyhow::ensure!(same, "an accent shouldn't cost the page its state");
    snapshot(&view, dir, "8-accent-page", cx).await?;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
    pause(cx, 300).await;
    let light = wait_view(shell, cx).await?;
    anyhow::ensure!(light != view, "a flip to light needs a new view");
    pause(cx, 600).await;
    snapshot(&light, dir, "8-light-page", cx).await?;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Dark, cx));
    pause(cx, 300).await;
    wait_view(shell, cx).await?;

    let tabs = shell.update(cx, |shell, _, cx| shell.fixture_page_tabs(cx))?;
    let (second, _) = shell
        .update(cx, |shell, _, _| shell.fixture_live_page())?
        .expect("a live page");
    log += &format!("replaced: {first} -> {second}, {tabs} page tab(s)\n");
    anyhow::ensure!(second != first && tabs == 1, "one live page per window");

    // `html_preview` needs no tab, and answers with the page's own console.
    let html = "<!doctype html><p>hello</p><script>console.error('from the page')</script>";
    let preview = shell.update(cx, |shell, _, cx| {
        shell.fixture_html_preview(html, Some(320), Some("light"), cx)
    })?;
    let preview = preview.await.expect("an answer");
    let summary = json!({
        "ok": preview["ok"], "error": preview["error"], "width": preview["width"],
        "height": preview["height"], "contentHeight": preview["contentHeight"],
        "console": preview["console"], "bytes": preview["base64"].as_str().map(str::len),
    });
    log += &format!("preview: {summary}\n");
    anyhow::ensure!(preview["ok"] == true, "preview: {summary}");
    anyhow::ensure!(
        preview["contentHeight"].as_f64().unwrap_or(0.0) > 10.0,
        "{summary}"
    );
    anyhow::ensure!(
        preview["console"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("from the page")),
        "{summary}"
    );

    // Leaving the chat closes it.
    state.update(cx, |state, cx| {
        state.select_chat(Some(other_chat.into()), cx)
    });
    pause(cx, 500).await;
    window.update(cx, |_, window, cx| window.draw(cx).clear())?;
    capture(window, cx, dir, "9-left-the-chat")?;
    let live = shell.update(cx, |shell, _, _| shell.fixture_live_page())?;
    anyhow::ensure!(live.is_none(), "the page outlived its chat");
    let stats = transcript.read_with(cx, |transcript, cx| transcript.fixture_page_stats(cx));
    log += &format!("after the switch: {stats:?}\n");
    anyhow::ensure!(stats == (0, 0), "pictures outlived the chat");

    match agent {
        Some(agent) => log += &agent_walk(agent, shell, state, &transcript, dir, cx).await?,
        None => log += "end to end: not run (no --engine)\n",
    }
    log += "PASS\n";
    print!("{log}");
    std::fs::write(dir.join("result.txt"), log)?;
    Ok(())
}

/// A click and a press as AppKit would deliver them.
#[cfg(target_os = "macos")]
fn native_click(
    window: gpui::AnyWindowHandle,
    at: gpui::Point<gpui::Pixels>,
    cx: &mut gpui::AsyncApp,
) {
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{MainThreadMarker, NSPoint};
    let height = window
        .update(cx, |_, window, _| f32::from(window.viewport_size().height))
        .unwrap_or_default();
    let mtm = MainThreadMarker::new().expect("the main thread");
    let windows = NSApplication::sharedApplication(mtm).windows();
    let Some(ns_window) = windows.iter().find(|window| window.canBecomeMainWindow()) else {
        return;
    };
    let location = NSPoint::new(
        f64::from(f32::from(at.x)),
        f64::from(height - f32::from(at.y)),
    );
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            location,
            NSEventModifierFlags::empty(),
            // WebKit drops an event no newer than the one before it.
            objc2_foundation::NSProcessInfo::processInfo().systemUptime(),
            ns_window.windowNumber(),
            None,
            0,
            1,
            1.0,
        );
        if let Some(event) = event {
            ns_window.sendEvent(&event);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn native_click(_: gpui::AnyWindowHandle, _: gpui::Point<gpui::Pixels>, _: &mut gpui::AsyncApp) {}

/// The parked-pointer rule compares the platform's pointer with GPUI's press
/// position, and everything else here fakes the first. If the two disagreed,
/// every press would look like one that had moved. So: the real read against
/// another AppKit API, and its conversion against what GPUI makes of an event.
#[cfg(target_os = "macos")]
fn pointer_frames_agree(
    shell: gpui::WindowHandle<shell::Shell>,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<String> {
    use objc2_app_kit::{NSApplication, NSEvent};
    use objc2_foundation::MainThreadMarker;
    let window: gpui::AnyWindowHandle = shell.into();
    let (read, height) = shell.update(cx, |shell, window, _| {
        let height = f32::from(window.viewport_size().height);
        (shell.fixture_platform_pointer(window), height)
    })?;
    let read = read.ok_or_else(|| anyhow::anyhow!("the platform gave no pointer"))?;
    let mtm = MainThreadMarker::new().expect("the main thread");
    let windows = NSApplication::sharedApplication(mtm).windows();
    let ns_window = windows
        .iter()
        .find(|window| window.canBecomeMainWindow())
        .ok_or_else(|| anyhow::anyhow!("no window"))?;
    let other = ns_window.convertPointFromScreen(NSEvent::mouseLocation());
    let other = gpui::point(px(other.x as f32), px(height - other.y as f32));
    let apart = (read.x - other.x).abs().max((read.y - other.y).abs());
    anyhow::ensure!(apart < px(1.), "platform {read:?} and AppKit {other:?}");
    // A real press on the strip's label, which does nothing. `native_click`
    // converts as the read does, so GPUI lands on the same point only if the
    // two frames are one.
    let view = shell
        .update(cx, |shell, _, _| shell.fixture_live_page_view())?
        .ok_or_else(|| anyhow::anyhow!("no live page"))?;
    let web = view
        .read_with(cx, |view, _| view.geometry())
        .ok_or_else(|| anyhow::anyhow!("the page was never drawn"))?
        .web;
    let want = web.origin + gpui::point(px(60.), px(-26.));
    native_click(window, want, cx);
    let seen = window.update(cx, |_, window, _| window.mouse_position())?;
    let apart = (seen.x - want.x).abs().max((seen.y - want.y).abs());
    anyhow::ensure!(apart < px(1.), "GPUI saw {seen:?} for {want:?}");
    Ok(format!(
        "real pointer {read:?} agrees with AppKit, and its conversion with GPUI's events\n"
    ))
}

#[cfg(not(target_os = "macos"))]
fn pointer_frames_agree(
    _: gpui::WindowHandle<shell::Shell>,
    _: &mut gpui::AsyncApp,
) -> anyhow::Result<String> {
    Ok(String::new())
}

/// A real click in a page, through `may_open_external`, then the same double
/// click a hostile page would line up.
async fn real_link_click(
    shell: gpui::WindowHandle<shell::Shell>,
    transcript: &gpui::Entity<transcript::Transcript>,
    dir: &Path,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<String> {
    if !cfg!(target_os = "macos") {
        return Ok("real link click: not run off macOS\n".into());
    }
    let window: gpui::AnyWindowHandle = shell.into();
    let (row, _) = pages(transcript, cx)
        .into_iter()
        .find(|(id, _)| id.ends_with("link"))
        .ok_or_else(|| anyhow::anyhow!("no link row"))?;
    cx.update(|cx| cx.activate(true));
    transcript.update(cx, |transcript, cx| transcript.fixture_open_page(&row, cx));
    let first = shell.update(cx, |shell, _, _| shell.fixture_live_page())?;
    let view = wait_view(shell, cx).await?;
    for _ in 0..50 {
        let shown = shell.update(cx, |shell, _, _| shell.fixture_live_page())?;
        if shown.map(|(_, title)| title) == Some("All link".into()) {
            break;
        }
        pause(cx, 100).await;
    }
    let view = wait_view(shell, cx).await.unwrap_or(view);
    let _ = first;
    pause(cx, 800).await;
    let geometry = view
        .read_with(cx, |view, _| view.geometry())
        .ok_or_else(|| anyhow::anyhow!("the page was never drawn"))?;
    let in_page = geometry.web.origin + gpui::point(gpui::px(120.), gpui::px(120.));
    let offered = async |shell: gpui::WindowHandle<shell::Shell>, cx: &mut gpui::AsyncApp| {
        let window: gpui::AnyWindowHandle = shell.into();
        for _ in 0..60 {
            window.update(cx, |_, window, cx| window.draw(cx).clear())?;
            let shown = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
            if let Some(shown) = shown {
                return Ok(shown);
            }
            pause(cx, 16).await;
        }
        anyhow::bail!("a real click on a link offered nothing: may_open_external refused it")
    };
    let pointer = |shell: gpui::WindowHandle<shell::Shell>,
                   at: gpui::Point<gpui::Pixels>,
                   cx: &mut gpui::AsyncApp| {
        shell.update(cx, |shell, _, _| shell.fixture_set_pointer(at))
    };
    let opened = |shell: gpui::WindowHandle<shell::Shell>, cx: &mut gpui::AsyncApp| {
        shell.update(cx, |shell, _, _| shell.fixture_opened_links().len())
    };

    // A click in the page, through `may_open_external`, with the pointer there.
    pointer(shell, in_page, cx)?;
    native_click(window, in_page, cx);
    let (url, alive) = offered(shell, cx).await?;
    anyhow::ensure!(
        url == "https://example.com/report?from=page",
        "offered {url}"
    );
    anyhow::ensure!(!alive, "Open came up alive");
    let mut log = format!("real link click: offered {url}\n");
    // The second press of a double-click, on the button that just appeared.
    let open = shell
        .update(cx, |shell, _, _| shell.fixture_open_button())?
        .ok_or_else(|| anyhow::anyhow!("Open wasn't drawn"))?
        .center();
    native_click(window, open, cx);
    pause(cx, 50).await;
    capture(window, cx, dir, "7-real-second-press")?;
    anyhow::ensure!(opened(shell, cx)? == 0, "the second press reached Open");
    // A click game: a press every 150 ms, well past the delay.
    for _ in 0..8 {
        native_click(window, open, cx);
        pause(cx, 150).await;
    }
    anyhow::ensure!(opened(shell, cx)? == 0, "steady clicking reached Open");
    log += "real steady clicks, every 150 ms for 1.2 s: opened nothing\n";
    // A reader: stops, reads, moves over and clicks, and it works the first time.
    pause(cx, 700).await;
    pointer(shell, open, cx)?;
    pause(cx, 120).await;
    native_click(window, open, cx);
    pause(cx, 100).await;
    anyhow::ensure!(opened(shell, cx)? == 1, "a reader's one click did nothing");
    log += "real press after reading: opened on the first click\n";

    // A pointer parked where Open will come up: the page's best case.
    pause(cx, 1200).await;
    pointer(shell, open, cx)?;
    native_click(window, in_page, cx);
    offered(shell, cx).await?;
    pause(cx, 700).await;
    capture(window, cx, dir, "7-real-parked")?;
    let (_, alive) = shell
        .update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?
        .ok_or_else(|| anyhow::anyhow!("the link went"))?;
    anyhow::ensure!(!alive, "Open is alive under a parked pointer");
    native_click(window, open, cx);
    pause(cx, 100).await;
    anyhow::ensure!(opened(shell, cx)? == 1, "a parked pointer reached Open");
    log += "real unmoved click at 700 ms: opened nothing\n";
    let away = gpui::point(open.x - gpui::px(200.), open.y + gpui::px(200.));
    pointer(shell, away, cx)?;
    pause(cx, 150).await;
    pointer(shell, open, cx)?;
    pause(cx, 700).await;
    native_click(window, open, cx);
    pause(cx, 100).await;
    anyhow::ensure!(
        opened(shell, cx)? == 2,
        "leaving and coming back did nothing"
    );
    log += "real press after leaving and coming back: opened\n";

    // Three turned down, and the page gets no more, reload or not.
    for n in 0..3 {
        let url = format!("https://example.com/{n}");
        shell.update(cx, |shell, _, cx| shell.fixture_page_link(&url, cx))?;
        shell.update(cx, |shell, _, cx| shell.fixture_cancel_page_link(cx))?;
    }
    shell.update(cx, |shell, _, cx| shell.fixture_reload_page(cx))?;
    pause(cx, 300).await;
    capture(window, cx, dir, "7-link-stopped")?;
    let shown = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
    anyhow::ensure!(shown == Some(("(stopped)".into(), false)), "{shown:?}");
    log += "three cancels: stopped, through a reload\n";
    Ok(log)
}

/// A link past the limit is dropped before it's copied. A script trying one
/// gets nothing at all; a reader who clicks one is told.
async fn real_long_link(
    shell: gpui::WindowHandle<shell::Shell>,
    transcript: &gpui::Entity<transcript::Transcript>,
    dir: &Path,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<String> {
    if !cfg!(target_os = "macos") {
        return Ok(String::new());
    }
    let window: gpui::AnyWindowHandle = shell.into();
    let (row, _) = pages(transcript, cx)
        .into_iter()
        .find(|(id, _)| id.ends_with("far"))
        .ok_or_else(|| anyhow::anyhow!("no long link row"))?;
    transcript.update(cx, |transcript, cx| transcript.fixture_open_page(&row, cx));
    for _ in 0..50 {
        let shown = shell.update(cx, |shell, _, _| shell.fixture_live_page())?;
        if shown.map(|(_, title)| title) == Some("A link past the limit".into()) {
            break;
        }
        pause(cx, 100).await;
    }
    let view = wait_view(shell, cx).await?;
    // The script has had its go by now.
    pause(cx, 900).await;
    let shown = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
    anyhow::ensure!(shown.is_none(), "a script raised {shown:?}");
    let geometry = view
        .read_with(cx, |view, _| view.geometry())
        .ok_or_else(|| anyhow::anyhow!("the page was never drawn"))?;
    native_click(
        window,
        geometry.web.origin + gpui::point(px(120.), px(120.)),
        cx,
    );
    let mut shown = None;
    for _ in 0..60 {
        window.update(cx, |_, window, cx| window.draw(cx).clear())?;
        shown = shell.update(cx, |shell, _, cx| shell.fixture_page_link_shown(cx))?;
        if shown.is_some() {
            break;
        }
        pause(cx, 16).await;
    }
    pause(cx, 100).await;
    capture(window, cx, dir, "7-real-too-long")?;
    anyhow::ensure!(
        shown == Some(("(too long)".into(), false)),
        "a real click on a link past the limit showed {shown:?}"
    );
    Ok("real click on a link past 8 KiB: the strip said so; a script's said nothing\n".into())
}

/// An agent's two calls, from the MCP server's stdin to the pane. The chat's
/// transcript comes over the real watch here, not from a canned frame.
async fn agent_walk(
    agent: Agent,
    shell: gpui::WindowHandle<shell::Shell>,
    state: gpui::Entity<state::AppState>,
    transcript: &gpui::Entity<transcript::Transcript>,
    dir: &Path,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<String> {
    let window: gpui::AnyWindowHandle = shell.into();
    let mut log = String::new();
    state.update(cx, |state, cx| state.select_chat(Some("agent".into()), cx));
    pause(cx, 500).await;
    let Agent {
        binary,
        port,
        data,
        device,
        cwd,
        turn,
    } = agent;
    let mcp = cx.background_spawn({
        let dir = dir.to_owned();
        async move {
            let mut mcp = AgentMcp::start(&binary, port, &data, "agent", &device, &cwd);
            let setup = json!({
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "html-row-fixture", "version": "1" },
            });
            mcp.call("initialize", setup)?;
            let tools = mcp.call("tools/list", json!({}))?;
            let names: Vec<&str> = tools["result"]["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| tool["name"].as_str())
                .collect();
            anyhow::ensure!(
                names.contains(&"show_html") && names.contains(&"html_preview"),
                "not offered: {names:?}"
            );
            let assets = json!({ "logo.png": "logo.png" });
            let preview = mcp.tool(
                "html_preview",
                json!({ "path": "report.html", "assets": assets, "width": 600, "appearance": "light" }),
            )?;
            use base64::Engine as _;
            let image = preview
                .iter()
                .find(|block| block["type"] == "image")
                .and_then(|block| block["data"].as_str())
                .ok_or_else(|| anyhow::anyhow!("no image: {preview:?}"))?;
            std::fs::write(
                dir.join("10-agent-preview.png"),
                base64::engine::general_purpose::STANDARD.decode(image)?,
            )?;
            let text = preview
                .iter()
                .find(|block| block["type"] == "text")
                .and_then(|block| block["text"].as_str())
                .unwrap_or_default()
                .to_owned();
            let shown = mcp.tool(
                "show_html",
                json!({ "title": "From an agent", "path": "report.html", "assets": assets }),
            )?;
            anyhow::Ok((mcp, text, shown))
        }
    });
    // The agent is off the UI thread, but its calls need this one running.
    let (mcp, preview, shown) = mcp.await?;
    log += &format!("agent: html_preview said {preview}\n");
    log += &format!("agent: show_html said {}\n", shown[0]["text"]);
    anyhow::ensure!(preview.contains("contentHeight"), "{preview}");
    anyhow::ensure!(preview.contains("the page ran"), "console: {preview}");
    let now = wait_for(transcript, window, cx, "the agent's page", |pages| {
        pages.iter().any(|(_, shown)| shown == "picture")
    })
    .await?;
    pause(cx, 300).await;
    capture(window, cx, dir, "10-agent-row")?;
    log += &format!("agent's row: {now:?}\n");
    let (row, _) = now.first().cloned().expect("a row");
    transcript.update(cx, |transcript, cx| transcript.fixture_open_page(&row, cx));
    let view = wait_view(shell, cx).await?;
    pause(cx, 800).await;
    capture(window, cx, dir, "10-agent-pane")?;
    snapshot(&view, dir, "10-agent-pane-page", cx).await?;
    let (_, title) = shell
        .update(cx, |shell, _, _| shell.fixture_live_page())?
        .expect("a live page");
    anyhow::ensure!(title == "From an agent", "pane title: {title}");
    drop(mcp);
    turn.send(AgentEvent::Done {
        status: DoneStatus::Completed,
        result: None,
        error: None,
        session_id: Some("held".into()),
    })
    .ok();
    log += "end to end: passed\n";
    Ok(log)
}

/// Open a spinning page live, say which process it is, and quit.
#[cfg(feature = "html-page-fixture")]
async fn spin_and_quit(shell: gpui::WindowHandle<shell::Shell>, cx: &mut gpui::AsyncApp) {
    let window: gpui::AnyWindowHandle = shell.into();
    let transcript = shell
        .update(cx, |shell, _, _| shell.fixture_transcript())
        .expect("a window");
    pause(cx, 1200).await;
    let row = loop {
        window
            .update(cx, |_, window, cx| window.draw(cx).clear())
            .ok();
        let row = pages(&transcript, cx)
            .into_iter()
            .find(|(id, _)| id.ends_with("spin"));
        if let Some((row, _)) = row {
            break row;
        }
        transcript.update(cx, |transcript, cx| {
            transcript.fixture_scroll_to(5, 0.0, cx)
        });
        pause(cx, 100).await;
    };
    transcript.update(cx, |transcript, cx| transcript.fixture_open_page(&row, cx));
    let pid = loop {
        window
            .update(cx, |_, window, cx| window.draw(cx).clear())
            .ok();
        let view = shell
            .update(cx, |shell, _, _| shell.fixture_live_page_view())
            .ok()
            .flatten();
        let pid = view.and_then(|view| view.read_with(cx, |view, _| view.fixture_web_process()));
        if let Some(pid) = pid {
            break pid;
        }
        pause(cx, 50).await;
    };
    // Time to start spinning, and then for whoever's watching to see it.
    pause(cx, 3000).await;
    println!("SPIN_PID={pid}");
    std::io::stdout().flush().ok();
    pause(cx, 1000).await;
    cx.update(|cx| cx.quit());
}

async fn wait_view(
    shell: gpui::WindowHandle<shell::Shell>,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<gpui::Entity<design::DesignView>> {
    for _ in 0..100 {
        if let Some(view) = shell.update(cx, |shell, _, _| shell.fixture_live_page_view())? {
            let window: gpui::AnyWindowHandle = shell.into();
            window.update(cx, |_, window, cx| window.draw(cx).clear())?;
            let loaded = view.update(cx, |view, cx| view.when_loaded(Duration::from_secs(8), cx));
            loaded.await.map_err(anyhow::Error::msg)?;
            return Ok(view);
        }
        pause(cx, 100).await;
    }
    anyhow::bail!("no live view");
}

async fn snapshot(
    view: &gpui::Entity<design::DesignView>,
    dir: &Path,
    name: &str,
    cx: &mut gpui::AsyncApp,
) -> anyhow::Result<Vec<u8>> {
    let snapshot = view.update(cx, |view, cx| view.snapshot(false, cx)).await;
    let snapshot = snapshot.map_err(anyhow::Error::msg)?;
    std::fs::write(dir.join(format!("{name}.png")), &snapshot.png)?;
    Ok(snapshot.png)
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace)?;
    let cwd = workspace.to_string_lossy().into_owned();
    let runtime = tokio::runtime::Runtime::new()?;
    let (turn, events) = mpsc::unbounded_channel();
    let registry = halterio_engine::default_registry();
    registry.register(Arc::new(HeldTurn {
        events: Mutex::new(Some(events)),
    }));
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(registry),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let store = |n: u32, html: &str| {
        // What `PublishHtml` makes up for a page.
        let id = format!("h:{n:08x}-37fe-471c-9ea2-d54dadbaf4a9");
        core.uploads.store_html_page(&id, html)
    };
    let (chart, fancy, tall, empty) = (
        store(1, CHART)?,
        store(2, FANCY)?,
        store(3, &tall())?,
        store(4, EMPTY)?,
    );
    let (spin, link) = (store(5, SPIN)?, store(6, LINK)?);
    let far_link = store(7, &long_link())?;
    // A peer chose this upload's id: right place, right ending, not a page.
    let forged = core.uploads.dir().join("h_abcdef-report-page.html");
    std::fs::write(&forged, CHART)?;
    let secret = workspace.join("id_rsa");
    std::fs::write(&secret, "-----BEGIN KEY-----")?;
    let gone = core
        .uploads
        .dir()
        .join("h_0000dead-37fe-471c-9ea2-d54dadbaf4a9-page.html");
    for (id, title) in [
        ("pages", "Agent pages"),
        ("other", "Another chat"),
        ("agent", "An agent's page"),
    ] {
        core.workspace
            .create_chat(id, None, Some(&core.device_id), None, Some(cwd.clone()))?;
        core.workspace.rename_chat(id, title)?;
    }
    let ipc_port = port();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let _ipc = runtime.block_on(halterio_engine::serve_ipc(
        ipc_port,
        &data,
        core.rpc_service(),
    ))?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    #[cfg(feature = "html-page-fixture")]
    let quit_spin = std::env::args().any(|arg| arg == "--quit-spin");
    let capture_dir = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    let agent = match std::env::args().skip_while(|arg| arg != "--engine").nth(1) {
        Some(binary) => {
            std::fs::write(workspace.join("report.html"), REPORT)?;
            image::RgbaImage::from_pixel(64, 64, image::Rgba([240, 120, 40, 255]))
                .save(workspace.join("logo.png"))?;
            let request = RunRequest {
                account: None,
                mcp: None,
                prompt: "Show me a page.".into(),
                harness: None,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: cwd.clone(),
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: true,
                attachments: Vec::new(),
                worktree: None,
                resume: None,
                env: Default::default(),
            };
            runtime.block_on(
                core.sessions
                    .dispatch("agent", HarnessId::Mock, request, None),
            )?;
            turn.send(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "held".into(),
                tools: vec![],
                cwd: cwd.clone(),
                session_id: "held".into(),
                assistant_message_id: "a-held".into(),
            })
            .ok();
            turn.send(AgentEvent::TextDelta {
                text: "Here it is.".into(),
            })
            .ok();
            for _ in 0..100 {
                if core.sessions.turn_in_flight("agent") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            anyhow::ensure!(
                core.sessions.turn_in_flight("agent"),
                "the turn didn't start"
            );
            Some(Agent {
                binary: binary.into(),
                port: ipc_port,
                data: data.clone(),
                device: device.clone(),
                cwd: workspace.clone(),
                turn,
            })
        }
        None => None,
    };
    let part = |id: &str, path: &str, name: &str| json!({"id": id, "kind": "htmlPage", "path": path, "title": name});
    let text = |id: &str, body: String| json!({"id": id, "kind": "text", "text": body});
    let filler: String = (1..=14)
        .map(|n| format!("Paragraph {n}, so the transcript has somewhere to scroll.\n\n"))
        .collect();
    let entries = json!([
        {"id": "u1", "role": "user", "createdAt": 1788900000000_i64, "deviceId": device,
         "parts": [{"id": "t", "kind": "text", "text": "Show me the numbers."}]},
        {"id": "a1", "role": "assistant", "createdAt": 1788900001000_i64, "deviceId": device,
         "status": "complete",
         "parts": [
            text("p0", "A short page, from inline script:".into()),
            part("chart", &chart, "Latency by region"),
            text("p1", "One taller than a card:".into()),
            part("tall", &tall, "A long report"),
            text("p2", filler),
            part("fancy", &fancy, "Canvas in requestAnimationFrame"),
            text("p6", "A page that never finishes:".into()),
            part("spin", &spin, "Spins"),
            text("p3", "An empty page:".into()),
            part("empty", &empty, "Nothing here"),
            text("p4", "A peer's part naming a file that isn't a page:".into()),
            part("secret", &secret.to_string_lossy(), "Not a page"),
            part("forged", &forged.to_string_lossy(), "An upload in a page's clothes"),
            part("link", &link, "All link"),
            part("far", &far_link, "A link past the limit"),
            text("p5", "And one whose file is gone:".into()),
            part("gone", &gone.to_string_lossy(), "Gone"),
         ]},
    ]);

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![
                    serde_json::from_value(json!({"id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats = chats;
                s.selected_chat = Some("pages".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1400.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            cx.spawn(async move |cx| {
                pause(cx, 800).await;
                state.update(cx, |s, cx| {
                    s.receive_transcript_frame(
                        halterio_doc::TranscriptFrame::Reset {
                            reset: serde_json::from_value(entries).unwrap(),
                        },
                        cx,
                    )
                    .unwrap();
                    cx.notify();
                });
                #[cfg(feature = "html-page-fixture")]
                if quit_spin {
                    spin_and_quit(window, cx).await;
                    return;
                }
                if let Some(dir) = capture_dir {
                    if let Err(error) = self_check(window, state, &dir, "other", agent, cx).await {
                        eprintln!("self-check failed: {error:#}");
                        std::fs::write(dir.join("result.txt"), format!("FAILED: {error:#}\n")).ok();
                    }
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
