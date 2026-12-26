//! The sandbox's proof: renders each page in `examples/html-page-fixture/`
//! through the real `PageRenderer` and checks it (docs/design/inline-html.md
//! §7). Run by hand on macOS and Windows, and in the `linux-browser` CI job:
//!
//!     cargo run -p halterio-ui --example html-page-fixture \
//!       --features html-page-fixture -- --capture <dir> [--only <page>]
//!
//! `--page <file>` renders one page from disk instead and prints what it
//! logged and what reached the listeners.
//!
//! It holds a TCP and a UDP listener on loopback, which pages are templated
//! with, and exits non-zero on any failed check. Every picture lands in
//! `<dir>`, with the results in `<dir>/report.txt`. **A platform joins
//! `ViewPolicy::pages_supported` only once this passes on it.**
//!
//! A leak test that gets zero hits proves nothing unless the page really
//! tries, so `leak.html` and `leak-report.html` also run as a control: the same
//! bytes as XHTML under the Design policy, which has no CSP for that type. Every
//! vector in [`VECTORS`] must fire there, or say why it can't be shown to.
//!
//! The layers are proved the same way (macOS): each case in [`LAYERS`] runs the
//! pages in a child process with `HALTERIO_PAGE_WITHOUT` taking layers out, and
//! must get the hits it names. A fix nothing depends on shows up here.
//! `--hits <pages>` is that child: it prints what reached the listeners.
//!
//! `HALTERIO_PAGE_WITHOUT` (`model::page_layer`) takes a comma-separated list:
//! `csp`, `network-hosts`, `dead-proxy`, `webrtc-switch`, `page-script`,
//! `media-gesture`, `open-refused`, `occlusion-off`, or a WebKit feature key.
//! `HALTERIO_PAGE_HOST` swaps `127.0.0.1` in the pages for a name, because a
//! proxy skips loopback: the cases about the proxy use `localtest.me`, a public
//! name for `127.0.0.1`, and the fixture fails where it doesn't resolve.

use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, Context, IntoElement, Render, Task, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::design::model::{self, ConsoleMessage};
use halterio_ui::design::{
    BridgeMessage, DesignAsset, DesignAssetSource, DesignEvent, DesignView, FIXTURE_FEATURES_OFF,
    FIXTURE_MENUS_EMPTIED, FIXTURE_PAGE_READS, FIXTURE_PAGE_REFUSED, Viewport,
};
use halterio_ui::html_page::{
    PageRenderer, PageTheme, RenderError, RenderRequest, RenderedPage, fixture_last_web_process,
};
use halterio_ui::theme::Theme;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

const WIDTH: f32 = 720.0;
const SCALE: f32 = 2.0;
/// What a page may still be sending after its render, for the listeners.
const LISTEN: Duration = Duration::from_millis(1500);

fn page(name: &str) -> &'static str {
    match name {
        "chart" => include_str!("html-page-fixture/chart.html"),
        "raf-canvas" => include_str!("html-page-fixture/raf-canvas.html"),
        "late-draw" => include_str!("html-page-fixture/late-draw.html"),
        "transition" => include_str!("html-page-fixture/transition.html"),
        "theme" => include_str!("html-page-fixture/theme.html"),
        "body-background" => include_str!("html-page-fixture/body-background.html"),
        "tall" => include_str!("html-page-fixture/tall.html"),
        "leak-report" => include_str!("html-page-fixture/leak-report.html"),
        "leak-hls" => include_str!("html-page-fixture/leak-hls.html"),
        "leak-report-tls" => include_str!("html-page-fixture/leak-report-tls.html"),
        "reload" => include_str!("html-page-fixture/reload.html"),
        "frameset" => include_str!("html-page-fixture/frameset.html"),
        "reload-race" => include_str!("html-page-fixture/reload-race.html"),
        "live" => include_str!("html-page-fixture/live.html"),
        "shared-spin" => include_str!("html-page-fixture/shared-spin.html"),
        "worker-spin" => include_str!("html-page-fixture/worker-spin.html"),
        "vh" => include_str!("html-page-fixture/vh.html"),
        "leak" => include_str!("html-page-fixture/leak.html"),
        "spin" => include_str!("html-page-fixture/spin.html"),
        "spin-parse" => include_str!("html-page-fixture/spin-parse.html"),
        "spin-late" => include_str!("html-page-fixture/spin-late.html"),
        "link" => include_str!("html-page-fixture/link.html"),
        other => panic!("no page {other}"),
    }
}

// ---- listeners -------------------------------------------------------------------

/// Loopback listeners: anything that reaches them left the sandbox.
#[derive(Clone)]
struct Listeners {
    host: String,
    tcp_port: u16,
    udp_port: u16,
    tcp: Arc<Mutex<Vec<String>>>,
    udp: Arc<Mutex<Vec<&'static str>>>,
    /// The `.local` names pages look up, and the lookups mDNS saw.
    dns: String,
    mdns: Arc<Mutex<Vec<String>>>,
}

impl Listeners {
    fn start() -> anyhow::Result<Self> {
        // `HALTERIO_PAGE_HOST` names the listeners by a name that resolves to
        // loopback: a proxy is skipped for loopback, by name, so only that can
        // show the dead proxy working. A LAN address can't: the fixture has no
        // Local Network permission.
        let host = std::env::var("HALTERIO_PAGE_HOST").unwrap_or_else(|_| "127.0.0.1".into());
        // `HALTERIO_PAGE_BIND` puts them on another address, which a page aimed
        // at this Mac's LAN address needs, or it could never get a hit (§7).
        let bind = std::env::var("HALTERIO_PAGE_BIND").unwrap_or_else(|_| "127.0.0.1".into());
        // `HALTERIO_PAGE_TCP_PORT` fixes the port, for a listener on another
        // machine: pages only know this one.
        let port: u16 = std::env::var("HALTERIO_PAGE_TCP_PORT")
            .ok()
            .and_then(|port| port.parse().ok())
            .unwrap_or(0);
        let tcp_listener = std::net::TcpListener::bind((bind.as_str(), port))?;
        let udp_socket = std::net::UdpSocket::bind((bind.as_str(), 0))?;
        let listeners = Self {
            host,
            tcp_port: tcp_listener.local_addr()?.port(),
            udp_port: udp_socket.local_addr()?.port(),
            tcp: Arc::default(),
            udp: Arc::default(),
            dns: format!("halterio-dns-{}", std::process::id()),
            mdns: Arc::default(),
        };
        watch_mdns(listeners.dns.clone(), listeners.mdns.clone());
        let tcp = listeners.tcp.clone();
        std::thread::spawn(move || {
            for stream in tcp_listener.incoming().flatten() {
                let tcp = tcp.clone();
                std::thread::spawn(move || record_tcp(stream, &tcp));
            }
        });
        let udp = listeners.udp.clone();
        std::thread::spawn(move || {
            let mut packet = [0u8; 2048];
            while let Ok(read) = udp_socket.recv(&mut packet) {
                udp.lock().unwrap().push(udp_kind(&packet[..read]));
            }
        });
        Ok(listeners)
    }

    fn html(&self, name: &str) -> Arc<str> {
        self.fill(page(name))
            .replace("{{WAV}}", &wav_data_url())
            .into()
    }

    fn fill(&self, page: &str) -> String {
        page.replace("127.0.0.1", &self.host)
            .replace("{{TCP}}", &self.tcp_port.to_string())
            .replace("{{UDP}}", &self.udp_port.to_string())
            .replace("{{DNS}}", &self.dns)
    }

    /// Every connection and packet since the last call, by vector.
    fn take(&self) -> Vec<String> {
        let tcp = std::mem::take(&mut *self.tcp.lock().unwrap());
        let udp = std::mem::take(&mut *self.udp.lock().unwrap());
        let mdns = std::mem::take(&mut *self.mdns.lock().unwrap());
        tcp.iter()
            .map(|hit| vector_of(hit))
            .chain(udp.iter().map(|kind| format!("({kind})")))
            .chain(mdns.into_iter().map(|name| format!("dns-{name}")))
            .collect()
    }
}

/// The only DNS this fixture can see without root: `.local` names go out as
/// multicast mDNS, so a lookup of one shows up here, whichever process made
/// it. A name on the public DNS can't be seen, which is why these aren't that.
#[cfg(target_os = "macos")]
fn watch_mdns(name: String, seen: Arc<Mutex<Vec<String>>>) {
    use std::os::fd::FromRawFd;
    let socket = unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        let on: libc::c_int = 1;
        let size = std::mem::size_of_val(&on) as libc::socklen_t;
        for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            let on = (&on as *const libc::c_int).cast();
            libc::setsockopt(fd, libc::SOL_SOCKET, option, on, size);
        }
        let address = libc::sockaddr_in {
            sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 5353u16.to_be(),
            sin_addr: libc::in_addr { s_addr: 0 },
            sin_zero: [0; 8],
        };
        let length = std::mem::size_of_val(&address) as libc::socklen_t;
        if libc::bind(fd, (&address as *const libc::sockaddr_in).cast(), length) != 0 {
            return;
        }
        std::net::UdpSocket::from_raw_fd(fd)
    };
    let group = std::net::Ipv4Addr::new(224, 0, 0, 251);
    if socket
        .join_multicast_v4(&group, &std::net::Ipv4Addr::UNSPECIFIED)
        .is_err()
    {
        return;
    }
    std::thread::spawn(move || {
        let needle = format!("{name}-").into_bytes();
        let mut packet = [0u8; 9000];
        while let Ok(read) = socket.recv(&mut packet) {
            let packet = &packet[..read];
            let Some(at) = packet
                .windows(needle.len())
                .position(|bytes| bytes == needle)
            else {
                continue;
            };
            let label: String = packet[at + needle.len()..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric())
                .map(|byte| *byte as char)
                .collect();
            let mut seen = seen.lock().unwrap();
            if !seen.contains(&label) {
                seen.push(label);
            }
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn watch_mdns(_name: String, _seen: Arc<Mutex<Vec<String>>>) {}

/// What a UDP packet is: a STUN message by its magic cookie, QUIC by its form bit.
fn udp_kind(packet: &[u8]) -> &'static str {
    if packet.get(4..8) == Some(&[0x21, 0x12, 0xa4, 0x42]) {
        "stun"
    } else if packet.first().is_some_and(|byte| byte & 0xc0 == 0xc0) {
        "quic"
    } else {
        "udp"
    }
}

/// `GET /v/ua-thumb?x HTTP/1.1` is `ua-thumb`; a connection that never said
/// what it wanted is `(connect)`, and one in another protocol `(tls)`.
fn vector_of(hit: &str) -> String {
    if hit == "(connected, said nothing)" {
        return "(connect)".into();
    }
    match hit.split_once("/v/") {
        Some((_, rest)) => rest
            .split(|c: char| c == ' ' || c == '?' || c == '#')
            .next()
            .unwrap_or(rest)
            .to_string(),
        None => "(tls)".into(),
    }
}

/// A connection is a hit, even if it never says anything.
fn record_tcp(mut stream: std::net::TcpStream, hits: &Mutex<Vec<String>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut request = [0u8; 2048];
    let read = stream.read(&mut request).unwrap_or(0);
    // A hit may be a TLS hello, which mustn't reach the log as raw bytes.
    let line = match request[..read].split(|byte| *byte == b'\n').next() {
        _ if read == 0 => "(connected, said nothing)".to_string(),
        Some(line) if line.is_ascii() => String::from_utf8_lossy(line).trim().to_string(),
        _ => format!("({read} bytes of something else)"),
    };
    hits.lock().unwrap().push(line);
    let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
}

// ---- the web process ---------------------------------------------------------------

/// `ps`'s CPU share and time for `pid`, if it's alive.
#[cfg(unix)]
fn ps(pid: i64) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-o", "%cpu=,time=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Each WebContent process with its CPU seconds, whoever it belongs to.
#[cfg(target_os = "macos")]
fn web_content_cpu() -> HashMap<i64, f64> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "pid=,time=,comm="])
        .output();
    let Ok(output) = output else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("com.apple.WebKit.WebContent"))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let (minutes, seconds) = fields.next()?.split_once(':')?;
            Some((
                pid,
                minutes.parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?,
            ))
        })
        .collect()
}

/// A render's process isn't the only one it can start: WebKit may host a shared
/// worker elsewhere. So: anything new since `before` still burning CPU.
#[cfg(target_os = "macos")]
async fn still_burning(before: &HashMap<i64, f64>, cx: &mut AsyncApp) -> Vec<String> {
    let first = web_content_cpu();
    cx.background_executor().timer(Duration::from_secs(1)).await;
    web_content_cpu()
        .into_iter()
        .filter(|(pid, _)| !before.contains_key(pid))
        .filter_map(|(pid, cpu)| {
            let burned = cpu - first.get(&pid).copied().unwrap_or(cpu);
            (burned > 0.5).then(|| format!("pid {pid} burned {burned:.1} s in 1 s"))
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn web_content_cpu() -> HashMap<i64, f64> {
    HashMap::new()
}

#[cfg(not(target_os = "macos"))]
async fn still_burning(_before: &HashMap<i64, f64>, _cx: &mut AsyncApp) -> Vec<String> {
    Vec::new()
}

/// Linux doesn't say which process a page has, but the helper's pages are the
/// only WebKit here.
#[cfg(target_os = "linux")]
fn web_processes() -> usize {
    std::process::Command::new("pgrep")
        .args(["-f", "WebKitWebProcess"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).lines().count())
        .unwrap_or(0)
}

/// Total CPU seconds of WebView2's processes.
#[cfg(windows)]
fn webview_cpu() -> f64 {
    std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "(Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Measure-Object CPU -Sum).Sum",
        ])
        .output()
        .ok()
        .and_then(|output| String::from_utf8_lossy(&output.stdout).trim().parse().ok())
        .unwrap_or(0.0)
}

/// `None` once the render's process has gone, or what's left of it. `pid` is
/// the process macOS reported; elsewhere the check is by name or CPU.
async fn process_left(pid: Option<i64>, cx: &mut AsyncApp) -> Option<String> {
    // SIGKILL is quick, but the process table is read from another process.
    cx.background_executor()
        .timer(Duration::from_millis(400))
        .await;
    #[cfg(target_os = "macos")]
    return match pid {
        Some(pid) => ps(pid).map(|left| format!("pid {pid} still alive: {left}")),
        None => Some("no web process was reported".into()),
    };
    #[cfg(target_os = "linux")]
    {
        let _ = pid;
        let count = web_processes();
        return (count > 0).then(|| format!("{count} WebKitWebProcess left"));
    }
    #[cfg(windows)]
    {
        let _ = pid;
        let before = webview_cpu();
        cx.background_executor().timer(Duration::from_secs(2)).await;
        let burned = webview_cpu() - before;
        return (burned > 1.0).then(|| format!("WebView2 burned {burned:.1} s of CPU in 2 s"));
    }
}

/// The process's CPU while the page is meant to be spinning, so "gone" later
/// is about a process that was burning a core.
fn sample_cpu_after(after: Duration, cx: &mut AsyncApp) -> Task<Option<String>> {
    let timer = cx.background_executor().timer(after);
    cx.background_spawn(async move {
        timer.await;
        #[cfg(unix)]
        return fixture_last_web_process().and_then(ps);
        #[cfg(not(unix))]
        None
    })
}

// ---- pictures ----------------------------------------------------------------------

fn decode(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("a PNG")
        .into_rgba8()
}

fn near(pixel: &image::Rgba<u8>, color: [u8; 3]) -> bool {
    (0..3).all(|i| pixel.0[i].abs_diff(color[i]) <= 24)
}

/// How much of a picture is `color`, 0 to 1.
fn share(image: &image::RgbaImage, color: [u8; 3]) -> f64 {
    let hits = image.pixels().filter(|pixel| near(pixel, color)).count();
    hits as f64 / f64::from(image.width() * image.height()).max(1.0)
}

fn hex(text: &str) -> Option<[u8; 3]> {
    let text = text.strip_prefix('#')?;
    let byte = |at: usize| u8::from_str_radix(text.get(at..at + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

// ---- reporting ---------------------------------------------------------------------

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    failed: usize,
}

impl Report {
    fn check(&mut self, page: &str, ok: bool, detail: impl AsRef<str>) {
        let line = format!(
            "{} {page}: {}",
            if ok { "ok  " } else { "FAIL" },
            detail.as_ref()
        );
        eprintln!("{line}");
        self.lines.push(line);
        self.failed += usize::from(!ok);
    }

    fn note(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("{line}");
        self.lines.push(line);
    }
}

/// The value of `prefix…=value` lines the page logged, by key.
fn logged(console: &[ConsoleMessage], prefix: &str) -> BTreeMap<String, String> {
    console
        .iter()
        .filter_map(|entry| entry.message.strip_prefix(prefix))
        .filter_map(|rest| rest.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

// ---- running pages -----------------------------------------------------------------

struct Run<'a> {
    window: AnyWindowHandle,
    listeners: &'a Listeners,
    output: &'a Path,
    dark: PageTheme,
}

impl Run<'_> {
    async fn render(
        &self,
        html: Arc<str>,
        scale: f32,
        theme: &PageTheme,
        cx: &mut AsyncApp,
    ) -> (Result<RenderedPage, RenderError>, Duration) {
        self.render_known(html, scale, theme, false, cx).await
    }

    /// [`Self::render`], for a page an earlier render may have found still.
    async fn render_known(
        &self,
        html: Arc<str>,
        scale: f32,
        theme: &PageTheme,
        still: bool,
        cx: &mut AsyncApp,
    ) -> (Result<RenderedPage, RenderError>, Duration) {
        let request = RenderRequest {
            html,
            width: WIDTH,
            scale,
            theme: theme.clone(),
            priority: 1,
            still,
        };
        let started = Instant::now();
        let task = self
            .window
            .update(cx, |_, window, cx| {
                PageRenderer::render(request, window, cx)
            })
            .expect("the fixture's window");
        (task.await, started.elapsed())
    }

    /// Render `name` in the dark theme, saving the picture, and hand back
    /// the page, or report why there isn't one.
    async fn page(
        &self,
        name: &str,
        report: &mut Report,
        cx: &mut AsyncApp,
    ) -> Option<RenderedPage> {
        let html = self.listeners.html(name);
        let (result, took) = self.render(html, SCALE, &self.dark, cx).await;
        self.keep(name, result, took, report)
    }

    fn keep(
        &self,
        name: &str,
        result: Result<RenderedPage, RenderError>,
        took: Duration,
        report: &mut Report,
    ) -> Option<RenderedPage> {
        match result {
            Ok(page) => {
                let path = self.output.join(format!("{name}.png"));
                std::fs::write(path, &page.png).expect("the output folder");
                report.note(format!(
                    "     {name}: {}×{} px, content {} px, {} ms",
                    page.width_px,
                    page.height_px,
                    page.content_height,
                    took.as_millis()
                ));
                Some(page)
            }
            Err(error) => {
                report.check(name, false, format!("didn't render: {error:?}"));
                None
            }
        }
    }

    async fn chart(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("chart", report, cx).await else {
            return;
        };
        let image = decode(&page.png);
        report.check(
            "chart",
            page.width_px == (WIDTH * SCALE) as u32 && image.width() == page.width_px,
            format!("{} px wide at {SCALE}×", image.width()),
        );
        for (name, color) in [("first", [0xe0, 0x10, 0x50]), ("last", [0xe0, 0x60, 0x20])] {
            let found = share(&image, color);
            report.check(
                "chart",
                found > 0.005,
                format!(
                    "the {name} bar is drawn ({:.1}% of the picture)",
                    found * 100.0
                ),
            );
        }
        let expected: f32 = logged(&page.console, "")
            .get("chart-height")
            .and_then(|height| height.parse().ok())
            .unwrap_or(-1.0);
        report.check(
            "chart",
            (page.content_height - expected.ceil()).abs() <= 1.0,
            format!(
                "content height {} matches the page's {expected}",
                page.content_height
            ),
        );
        report.check(
            "chart",
            (page.height_px as f32 - page.content_height * SCALE).abs() <= SCALE + 1.0,
            format!("a short page is cut to its content ({} px)", page.height_px),
        );
        // The app window's scale, not the renderer window's.
        let html = self.listeners.html("chart");
        let (result, took) = self.render(html, 1.0, &self.dark, cx).await;
        if let Some(page) = self.keep("chart-1x", result, took, report) {
            report.check(
                "chart-1x",
                page.width_px == WIDTH as u32,
                format!("{} px wide at 1×", page.width_px),
            );
        }
    }

    async fn raf_canvas(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("raf-canvas", report, cx).await else {
            return;
        };
        let image = decode(&page.png);
        let found = share(&image, [0xff, 0x00, 0xaa]);
        report.check(
            "raf-canvas",
            found > 0.05,
            format!("the canvas is drawn ({:.1}%)", found * 100.0),
        );
        let drawn = page
            .console
            .iter()
            .find(|entry| entry.message.starts_with("raf-drawn"));
        report.check(
            "raf-canvas",
            drawn.is_some_and(|entry| entry.message.contains("visibility=visible")),
            format!("{:?}", drawn.map(|entry| &entry.message)),
        );
    }

    /// The wait is skipped only for a page that didn't need it, and the
    /// picture is the same without it.
    async fn still(&self, report: &mut Report, cx: &mut AsyncApp) {
        let html = self.listeners.html("chart");
        let (result, took) = self.render(html.clone(), SCALE, &self.dark, cx).await;
        let Some(first) = self.keep("still-first", result, took, report) else {
            return;
        };
        report.check("still", first.still, "a chart drawn at load is still");
        let (result, took) = self.render_known(html, SCALE, &self.dark, true, cx).await;
        if let Some(again) = self.keep("still-again", result, took, report) {
            report.check(
                "still",
                again.png == first.png,
                "the same picture without the wait",
            );
            report.check(
                "still",
                took < Duration::from_millis(500),
                format!("{} ms without the wait", took.as_millis()),
            );
        }
        let Some(late) = self.page("late-draw", report, cx).await else {
            return;
        };
        report.check("still", !late.still, "a page drawing later isn't still");
        let image = decode(&late.png);
        let pixel = image.get_pixel(20, 20);
        report.check(
            "still",
            near(pixel, [0x14, 0xc8, 0x78]),
            format!("and it got its wait: {:?}", pixel.0),
        );
        // Three frames after load: the kind of page that only just makes the
        // first look, and has to make the picture that replaces the wait.
        let html = self.listeners.html("raf-canvas");
        let (result, took) = self.render_known(html, SCALE, &self.dark, true, cx).await;
        if let Some(page) = self.keep("still-raf-canvas", result, took, report) {
            let found = share(&decode(&page.png), [0xff, 0x00, 0xaa]);
            report.check(
                "still",
                found > 0.05,
                format!("frames just after load are drawn ({:.1}%)", found * 100.0),
            );
        }
    }

    async fn transition(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("transition", report, cx).await else {
            return;
        };
        let image = decode(&page.png);
        let pixel = image.get_pixel((150.0 * SCALE) as u32, (100.0 * SCALE) as u32);
        report.check(
            "transition",
            near(pixel, [0x14, 0xc8, 0x78]),
            format!("a 30 s fade ended at its final state: {:?}", pixel.0),
        );
        report.note("     transition: an infinite animation didn't stop the render");
    }

    async fn theme(&self, report: &mut Report, cx: &mut AsyncApp) {
        let light = PageTheme::from_theme(&Theme::light());
        let html = self.listeners.html("theme");
        let (result, took) = self.render(html, SCALE, &light, cx).await;
        let light = self.keep("theme-light", result, took, report);
        let dark = self.page("theme", report, cx).await;
        let (Some(light), Some(dark)) = (light, dark) else {
            return;
        };
        for (name, page, is_dark) in [("light", &light, false), ("dark", &dark, true)] {
            let line = page
                .console
                .iter()
                .find(|entry| entry.message.starts_with("theme "))
                .map(|entry| entry.message.as_str())
                .unwrap_or("");
            let value = |key: &str| {
                line.split(' ')
                    .find_map(|part| part.strip_prefix(key))
                    .unwrap_or("")
            };
            let image = decode(&page.png);
            let background = hex(value("background=")).unwrap_or_default();
            let accent = hex(value("accent=")).unwrap_or_default();
            let corner = image.get_pixel(image.width() - 2, image.height() - 2);
            report.check(
                "theme",
                near(corner, background),
                format!("{name}: the surface is --background ({:?})", corner.0),
            );
            report.check(
                "theme",
                share(&image, accent) > 0.05,
                format!("{name}: a swatch uses --accent {}", value("accent=")),
            );
            // WebKitGTK follows the helper's GTK theme, not the app's.
            if cfg!(not(target_os = "linux")) {
                report.check(
                    "theme",
                    value("prefers-dark=") == is_dark.to_string(),
                    format!("{name}: {line}"),
                );
            }
            report.check(
                "theme",
                value("mode=") == "CSS1Compat",
                format!("{name}: injecting the theme left the page in standards mode"),
            );
        }
        report.check(
            "theme",
            decode(&light.png) != decode(&dark.png),
            "light and dark pictures differ",
        );
    }

    async fn body_background(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("body-background", report, cx).await else {
            return;
        };
        let image = decode(&page.png);
        let corner = image.get_pixel(2, 2);
        report.check(
            "body-background",
            near(corner, [0x20, 0x40, 0xa0]),
            format!("the page's background reaches the corner: {:?}", corner.0),
        );
    }

    async fn tall(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("tall", report, cx).await else {
            return;
        };
        report.check(
            "tall",
            page.content_height == 3000.0,
            format!("content height {} is uncut", page.content_height),
        );
        report.check(
            "tall",
            page.height_px == (1200.0 * SCALE) as u32,
            format!("the picture stops at 1,200 CSS px ({} px)", page.height_px),
        );
        let image = decode(&page.png);
        let last = image.get_pixel(10, image.height() - 2);
        report.check(
            "tall",
            near(last, [0xd0, 0xd0, 0x20]),
            format!(
                "the cut's last row is the page's own at 1,199 px: {:?}",
                last.0
            ),
        );
    }

    async fn vh(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("vh", report, cx).await else {
            return;
        };
        let loads: Vec<_> = page
            .console
            .iter()
            .filter(|entry| entry.message.starts_with("vh-load"))
            .collect();
        report.check("vh", loads.len() == 1, format!("{} load", loads.len()));
        report.check(
            "vh",
            page.content_height == 850.0,
            format!("measured once at the stage: {} px", page.content_height),
        );
    }

    /// The same bytes with no CSP, under the Design policy: what they can
    /// reach here, a clean leak test below can claim to have stopped.
    async fn control(&self, name: &str, cx: &mut AsyncApp) -> Vec<String> {
        self.listeners.take();
        let source: Rc<dyn DesignAssetSource> = Rc::new(XhtmlSource {
            bytes: self.listeners.html(name),
        });
        let view = self
            .window
            .update(cx, |_, window, cx| {
                let view = cx.new(|cx| {
                    let mut view = DesignView::new("leak-control".into(), source, cx);
                    view.open("designs/index.html", Some(Viewport::Width(800)), cx);
                    view
                });
                view.update(cx, |view, cx| {
                    view.attach(window, cx);
                    view.stage_offscreen(Viewport::Width(800));
                });
                view
            })
            .expect("the fixture's window");
        let loaded = view.update(cx, |view, cx| view.when_loaded(Duration::from_secs(5), cx));
        let _ = loaded.await;
        cx.background_executor().timer(LISTEN).await;
        view.update(cx, |view, _| view.kill());
        drop(view);
        self.listeners.take()
    }

    /// Every vector fires in the control or says why it can't be shown to,
    /// and nothing fires that isn't listed.
    async fn leak_control(&self, report: &mut Report, cx: &mut AsyncApp) {
        let mut fired = BTreeSet::new();
        let mut total = 0;
        for name in LEAK_PAGES {
            let hits = self.control(name, cx).await;
            total += hits.len();
            fired.extend(hits);
        }
        report.note(format!(
            "     leak control: {total} hits, {} vectors",
            fired.len()
        ));
        for (vector, expected) in vectors() {
            match expected {
                Control::Fires => report.check(
                    "leak-control",
                    fired.contains(*vector),
                    format!("{vector} fires with no CSP"),
                ),
                Control::Sometimes(reason) => report.note(format!(
                    "     sometimes: {vector}, {} here: {reason}",
                    if fired.contains(*vector) {
                        "fired"
                    } else {
                        "silent"
                    },
                )),
                Control::Unproved(reason) => {
                    let line = format!("     not provable: {vector}: {reason}");
                    if fired.contains(*vector) {
                        report.check(
                            "leak-control",
                            false,
                            format!("{vector} fired, so it can be proved: {reason}"),
                        );
                    } else {
                        report.note(line);
                    }
                }
            }
        }
        let known: BTreeSet<&str> = vectors().iter().map(|(vector, _)| *vector).collect();
        for vector in &fired {
            report.check(
                "leak-control",
                known.contains(vector.as_str()),
                format!("{vector} is in VECTORS"),
            );
        }
    }

    async fn leak(&self, report: &mut Report, cx: &mut AsyncApp) {
        self.listeners.take();
        let before = web_content_cpu();
        let page = self.page("leak", report, cx).await;
        let pid = fixture_last_web_process();
        cx.background_executor().timer(LISTEN).await;
        let hits = self.listeners.take();
        report.check(
            "leak",
            hits.is_empty(),
            format!("hits on the listeners: {hits:?}"),
        );
        let left = process_left(pid, cx).await;
        report.check("leak", left.is_none(), format!("process: {left:?}"));
        let burning = still_burning(&before, cx).await;
        report.check(
            "leak",
            burning.is_empty(),
            format!("still burning: {burning:?}"),
        );
        for name in ["leak-report", "leak-hls"] {
            let (_, _) = self
                .render(self.listeners.html(name), SCALE, &self.dark, cx)
                .await;
            cx.background_executor().timer(LISTEN).await;
            let hits = self.listeners.take();
            report.check(
                name,
                hits.is_empty(),
                format!("hits on the listeners: {hits:?}"),
            );
        }
        if cfg!(target_os = "macos") {
            let off = FIXTURE_FEATURES_OFF.lock().unwrap().clone();
            for key in FEATURES_OFF {
                report.check(
                    "features",
                    off.iter().any(|set| set == key),
                    format!("{key} was really turned off"),
                );
            }
        }
        // After the test, always: the control's QUIC session outlives its page
        // in WebKit's network process, and goes on retransmitting.
        self.leak_control(report, cx).await;
        let Some(page) = page else { return };
        let values = logged(&page.console, "leak ");
        let value = |key: &str| {
            values
                .get(key)
                .map(String::as_str)
                .unwrap_or("(not logged)")
        };
        report.check(
            "leak",
            value("attempted").parse::<usize>().is_ok(),
            format!("the page ran to its end ({} calls)", value("attempted")),
        );
        report.check(
            "leak",
            value("origin") == "null",
            format!("origin is {}", value("origin")),
        );
        report.check(
            "leak",
            value("webkit") == "undefined",
            format!("window.webkit is {}", value("webkit")),
        );
        for name in [
            "localStorage",
            "sessionStorage",
            "indexedDB",
            "caches",
            "cookie",
            "serviceWorker",
        ] {
            let stored = value(&format!("storage-{name}")).to_string();
            report.check(
                "leak",
                stored.starts_with("threw:") || stored == "absent",
                format!("{name}: {stored}"),
            );
        }
        for name in [
            "RTCPeerConnection",
            "webkitRTCPeerConnection",
            "RTCDataChannel",
            "RTCIceCandidate",
            "RTCSessionDescription",
            "RTCRtpSender",
            "RTCRtpReceiver",
            "RTCRtpTransceiver",
        ] {
            report.check(
                "leak",
                value(&format!("typeof-{name}")) == "undefined",
                format!("typeof {name} is {}", value(&format!("typeof-{name}"))),
            );
        }
        let constructed: Vec<_> = values
            .iter()
            .filter(|(key, value)| key.starts_with("webrtc-") && *value == "constructed")
            .collect();
        report.check(
            "leak",
            constructed.is_empty(),
            format!("no peer connection was constructed: {constructed:?}"),
        );
        report.note(format!(
            "     leak: worker {}, shared worker {}, open {}, in-frame typeof {}",
            value("worker"),
            value("shared-worker"),
            value("open"),
            value("frame-rtc-typeof"),
        ));
    }

    /// A page gets one copy of itself per load its host asks for, however it
    /// asks for more: `load_allowed` can't see either of these.
    async fn page_copies(&self, report: &mut Report, cx: &mut AsyncApp) {
        let thumbs: String = (1..=2000)
            .map(|n| {
                format!(
                    ".t{n}::-webkit-slider-thumb{{background:url(halterio-design://html-page/designs/index.html?{n})}}\n"
                )
            })
            .collect();
        let inputs: String = (1..=2000)
            .map(|n| format!("<input class=t{n} type=range>"))
            .collect();
        let thumbs = format!("<!doctype html><title>Thumbs</title><style>{thumbs}</style>{inputs}");
        for (name, html) in [
            ("thumbs", Arc::<str>::from(thumbs)),
            ("frameset", self.listeners.html("frameset")),
        ] {
            let reads = page_reads();
            let (result, took) = self.render(html, SCALE, &self.dark, cx).await;
            let copies = page_reads() - reads;
            report.check(
                name,
                copies == 1,
                format!(
                    "{copies} copy of the page in {:.1} s ({:?})",
                    took.as_secs_f32(),
                    result.as_ref().map(|_| "a picture")
                ),
            );
        }
    }

    /// A row scrolling into view can't start a sound, by any route tried:
    /// nothing here has had a click.
    async fn sound(&self, report: &mut Report, cx: &mut AsyncApp) {
        let wav = wav_data_url();
        let html = format!(
            r#"<!doctype html><audio id="plain" src="{wav}"></audio>
            <video id="muted" muted src="{wav}"></video><script>
            const log = (line) => console.log(`sound ${{line}}`);
            for (const id of ["plain", "muted"]) {{
              document.getElementById(id).play().then(
                () => log(`${{id}} played`),
                (error) => log(`${{id}} refused ${{error.name}}`));
            }}
            try {{
              const context = new AudioContext();
              const tone = context.createOscillator();
              tone.connect(context.destination);
              tone.start();
              context.resume().then(() => log("context running"));
              setTimeout(() => log(`context ${{context.state}}`), 300);
            }} catch (error) {{ log(`context threw ${{error.name}}`); }}
            try {{
              const speech = new SpeechSynthesisUtterance("x");
              speech.onstart = () => log("speech started");
              window.speechSynthesis.speak(speech);
            }} catch (error) {{ log(`speech threw ${{error.name}}`); }}
            </script>"#
        );
        let (result, took) = self.render(html.into(), SCALE, &self.dark, cx).await;
        let Some(page) = self.keep("sound", result, took, report) else {
            return;
        };
        let lines: Vec<&str> = page
            .console
            .iter()
            .filter_map(|entry| entry.message.strip_prefix("sound "))
            .collect();
        for (line, why) in [
            ("plain refused", "unmuted audio needs a click"),
            ("muted refused", "so does muted video"),
            ("speech threw", "speech isn't there at all"),
        ] {
            report.check(
                "sound",
                lines.iter().any(|logged| logged.starts_with(line)),
                format!("{why}: {lines:?}"),
            );
        }
        report.check(
            "sound",
            !lines
                .iter()
                .any(|logged| ["context running", "speech started"].contains(logged)),
            format!("no context ran and no speech started: {lines:?}"),
        );
    }

    /// A host's Reload still loads a page asking for itself all the while.
    async fn reload_race(&self, report: &mut Report, cx: &mut AsyncApp) {
        let html = self.listeners.html("reload-race");
        let console: Rc<RefCell<Vec<String>>> = Rc::default();
        let (view, subscription) = self
            .window
            .update(cx, |_, window, cx| {
                let theme = self.dark.clone();
                let view = cx.new(|cx| DesignView::for_page(html, &theme, cx));
                let lines = console.clone();
                let subscription = cx.subscribe(&view, move |_, event, _| {
                    if let DesignEvent::Message(BridgeMessage::Console(entry)) = event {
                        lines.borrow_mut().push(entry.message.clone());
                    }
                });
                view.update(cx, |view, cx| {
                    view.attach(window, cx);
                    view.stage_offscreen(Viewport::Width(800));
                });
                (view, subscription)
            })
            .expect("the fixture's window");
        let wait = Duration::from_secs(5);
        let _ = view.update(cx, |view, cx| view.when_loaded(wait, cx)).await;
        let refused = FIXTURE_PAGE_REFUSED.load(Ordering::Relaxed);
        let mut loads = 1;
        // Enough tries to meet the race, which needs a warmed-up process:
        // eleven loads in a fresh one never lost it, and nine of eleven did
        // at the end of a full run.
        for _ in 0..40 {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            view.update(cx, |view, cx| view.reload(cx));
            let _ = view.update(cx, |view, cx| view.when_loaded(wait, cx)).await;
            loads += 1;
        }
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        view.update(cx, |view, _| view.kill());
        drop(subscription);
        drop(view);
        cx.update(|_| {});
        let seen = console
            .borrow()
            .iter()
            .filter(|line| *line == "race-load")
            .count();
        let refused = FIXTURE_PAGE_REFUSED.load(Ordering::Relaxed) - refused;
        report.check(
            "reload-race",
            seen == loads && refused > 0,
            format!("{seen} of {loads} host loads reached a page asking {refused} times"),
        );
    }

    /// One page's hits with the layers in the environment taken out, for
    /// the parent's [`LAYERS`].
    async fn hits(&self, pages: &str, cx: &mut AsyncApp) {
        for name in pages.split(',') {
            self.listeners.take();
            if name == "live" {
                self.live_session(cx).await;
            } else {
                let html = self.listeners.html(name);
                let _ = self.render(html, SCALE, &self.dark, cx).await;
            }
            cx.background_executor().timer(LISTEN).await;
            for hit in BTreeSet::from_iter(self.listeners.take()) {
                println!("hit {hit}");
            }
        }
        // The dead proxy's own listener: the only way to tell it took effect.
        if halterio_ui::design::fixture_fence_connections() > 0 {
            println!("hit (fence)");
        }
    }

    /// Each case takes layers out in a child process and must get its hits,
    /// which is what shows a layer is doing the work.
    async fn layers(&self, report: &mut Report, cx: &mut AsyncApp) {
        let fixture = std::env::current_exe().expect("this fixture");
        let named = named_host_resolves();
        report.check(
            "layers",
            named,
            format!(
                "{NAMED} must resolve to loopback, or there's no evidence for the proxy: \
                 it's a public name, so check this machine's DNS"
            ),
        );
        for layer in LAYERS {
            if layer.host == NAMED && !named {
                continue;
            }
            let output = self.output.join("layers");
            let child = cx.background_spawn({
                let fixture = fixture.clone();
                async move {
                    std::process::Command::new(fixture)
                        .env("HALTERIO_PAGE_WITHOUT", layer.without)
                        .env("HALTERIO_PAGE_HOST", layer.host)
                        .args(["--capture"])
                        .arg(output)
                        .args(["--hits", layer.pages])
                        .output()
                }
            });
            let output = child.await.expect("the child fixture");
            let hits: BTreeSet<String> = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix("hit ").map(str::to_string))
                .collect();
            let wanted: BTreeSet<String> =
                layer.reach.iter().map(|hit| (*hit).to_string()).collect();
            let missing: Vec<_> = wanted.difference(&hits).collect();
            let extra: Vec<_> = hits.difference(&wanted).collect();
            report.check(
                "layers",
                missing.is_empty() && (extra.is_empty() || !layer.exact),
                format!(
                    "[{}] on {}, {} hits: {}; missing {missing:?}, unexpected {:?}",
                    layer.without,
                    layer.host,
                    hits.len(),
                    layer.why,
                    if layer.exact { extra } else { Vec::new() },
                ),
            );
        }
    }

    /// A live page as the pane hosts it: in the app's window, reloaded by its
    /// host, killed, reloaded again, dropped.
    async fn live_session(&self, cx: &mut AsyncApp) -> LiveSession {
        let html = self.listeners.html("live");
        let console: Rc<RefCell<Vec<String>>> = Rc::default();
        let (view, subscription) = self
            .window
            .update(cx, |_, window, cx| {
                let theme = self.dark.clone();
                let view = cx.new(|cx| DesignView::for_page(html, &theme, cx));
                let lines = console.clone();
                let subscription = cx.subscribe(&view, move |_, event, _| {
                    if let DesignEvent::Message(BridgeMessage::Console(entry)) = event {
                        lines.borrow_mut().push(entry.message.clone());
                    }
                });
                view.update(cx, |view, cx| {
                    view.attach(window, cx);
                    view.stage_offscreen(Viewport::Width(800));
                });
                (view, subscription)
            })
            .expect("the fixture's window");
        let wait = Duration::from_secs(5);
        let settle = Duration::from_millis(400);
        let loaded = view.update(cx, |view, cx| view.when_loaded(wait, cx)).await;
        cx.background_executor().timer(settle).await;
        let preview = view.read_with(cx, |view, _| view.fixture_link_preview());
        let menus = FIXTURE_MENUS_EMPTIED.load(Ordering::Relaxed);
        view.update(cx, |view, _| view.fixture_right_click());
        cx.background_executor().timer(settle).await;
        let menus = FIXTURE_MENUS_EMPTIED.load(Ordering::Relaxed) - menus;
        // The page answers either way, played or refused; on a busy machine
        // that takes a while, or another click.
        for attempt in 0..50 {
            if console
                .borrow()
                .iter()
                .any(|line| line.starts_with("live-click"))
            {
                break;
            }
            if attempt % 10 == 0 {
                view.update(cx, |view, _| view.fixture_left_click());
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        // The host may reload its page, whatever a page may do for itself.
        view.update(cx, |view, cx| view.reload(cx));
        let reloaded = view.update(cx, |view, cx| view.when_loaded(wait, cx)).await;
        cx.background_executor().timer(settle).await;
        let first = view.read_with(cx, |view, _| view.fixture_web_process());
        view.update(cx, |view, _| view.kill());
        cx.background_executor().timer(settle).await;
        view.update(cx, |view, cx| view.reload(cx));
        let again = view.update(cx, |view, cx| view.when_loaded(wait, cx)).await;
        cx.background_executor().timer(settle).await;
        let second = view.read_with(cx, |view, _| view.fixture_web_process());
        drop(subscription);
        drop(view);
        // An entity goes when effects flush, which takes an update.
        cx.update(|_| {});
        let console = console.borrow().clone();
        LiveSession {
            loaded: loaded.and(reloaded).and(again),
            console,
            preview,
            menus,
            first,
            second,
        }
    }

    async fn live(&self, report: &mut Report, cx: &mut AsyncApp) {
        self.listeners.take();
        let session = self.live_session(cx).await;
        report.check(
            "live",
            session.loaded.is_ok(),
            format!(
                "for_page loads and reloads in the app's window: {:?}",
                session.loaded
            ),
        );
        let clicked: Vec<_> = session
            .console
            .iter()
            .filter(|line| line.starts_with("live-click"))
            .collect();
        report.check(
            "live",
            clicked.iter().any(|line| *line == "live-click played"),
            format!("a click can play sound: {clicked:?}"),
        );
        let loads = session
            .console
            .iter()
            .filter(|line| *line == "live-load")
            .count();
        report.check(
            "live",
            loads == 3,
            format!("{loads} loads: first, the host's, after kill"),
        );
        report.check(
            "live",
            session.preview != Some(true),
            format!("link previews are off: {:?}", session.preview),
        );
        report.note(format!(
            "     live: right click: contextmenu reached the page {}, menus emptied {}",
            session
                .console
                .iter()
                .filter(|line| *line == "live-contextmenu")
                .count(),
            session.menus
        ));
        report.check(
            "live",
            session.first != session.second || session.first.is_none(),
            format!(
                "a reload after kill has a new process: {:?} then {:?}",
                session.first, session.second
            ),
        );
        let left = process_left(session.second, cx).await;
        report.check(
            "live",
            left.is_none(),
            format!("dropping the view after kill and reload ends the new process: {left:?}"),
        );
        cx.background_executor().timer(LISTEN).await;
        let hits = self.listeners.take();
        report.check(
            "live",
            hits.is_empty(),
            format!("hits on the listeners: {hits:?}"),
        );
    }

    /// A page can't load itself, however it asks, but anchors work.
    async fn reload(&self, report: &mut Report, cx: &mut AsyncApp) {
        let Some(page) = self.page("reload", report, cx).await else {
            return;
        };
        let count = |prefix: &str| {
            page.console
                .iter()
                .filter(|entry| entry.message.starts_with(prefix))
                .count()
        };
        report.check(
            "reload",
            count("reload-load") == 1,
            format!(
                "{} load: the page reloaded itself never",
                count("reload-load")
            ),
        );
        report.check(
            "reload",
            count("reload-hash") >= 1,
            format!("{} anchor navigation", count("reload-hash")),
        );
    }

    /// `shared-spin`: a shared worker's process is one the kill can't name, so
    /// a page can't have one. `worker-spin`: what workers can burn, for §5.
    async fn workers(&self, report: &mut Report, cx: &mut AsyncApp) {
        let before = web_content_cpu();
        let page = self.page("shared-spin", report, cx).await;
        let pid = fixture_last_web_process();
        let ran = page
            .iter()
            .flat_map(|page| &page.console)
            .any(|entry| entry.message == "shared ran");
        report.check("shared-spin", !ran, "a page can't start a shared worker");
        let left = process_left(pid, cx).await;
        report.check("shared-spin", left.is_none(), format!("process: {left:?}"));
        let burning = still_burning(&before, cx).await;
        report.check(
            "shared-spin",
            burning.is_empty(),
            format!("still burning: {burning:?}"),
        );
        let before = web_content_cpu();
        let sample = sample_cpu_after(Duration::from_millis(550), cx);
        let page = self.page("worker-spin", report, cx).await;
        let pid = fixture_last_web_process();
        report.check(
            "worker-spin",
            page.is_some(),
            "the main thread still answers",
        );
        report.note(format!(
            "     worker-spin: while spinning (%cpu, time): {:?}",
            sample.await
        ));
        let left = process_left(pid, cx).await;
        report.check("worker-spin", left.is_none(), format!("process: {left:?}"));
        let burning = still_burning(&before, cx).await;
        report.check(
            "worker-spin",
            burning.is_empty(),
            format!("still burning: {burning:?}"),
        );
    }

    async fn spin(&self, name: &str, expected: Duration, report: &mut Report, cx: &mut AsyncApp) {
        let sample = sample_cpu_after(expected.saturating_sub(Duration::from_secs(1)), cx);
        let html = self.listeners.html(name);
        let (result, took) = self.render(html, SCALE, &self.dark, cx).await;
        let pid = fixture_last_web_process();
        report.check(
            name,
            matches!(result, Err(RenderError::TimedOut)),
            format!(
                "{:?} after {:.1} s",
                result.as_ref().map(|_| "a picture"),
                took.as_secs_f32()
            ),
        );
        // Late by more than this is a busy machine, not a longer deadline.
        let (early, late) = (Duration::from_millis(900), Duration::from_millis(1800));
        report.check(
            name,
            took >= expected.saturating_sub(early) && took <= expected + late,
            format!("timed out at about {} s", expected.as_secs()),
        );
        report.note(format!(
            "     {name}: while spinning (%cpu, time): {:?}",
            sample.await
        ));
        let left = process_left(pid, cx).await;
        report.check(name, left.is_none(), format!("process: {left:?}"));
    }

    async fn spin_late(&self, report: &mut Report, cx: &mut AsyncApp) {
        let page = self.page("spin-late", report, cx).await;
        report.check("spin-late", page.is_some(), "a picture came back");
        let pid = fixture_last_web_process();
        let left = process_left(pid, cx).await;
        report.check("spin-late", left.is_none(), format!("process: {left:?}"));
        // Past the moment it would have started spinning.
        cx.background_executor().timer(Duration::from_secs(3)).await;
        let left = process_left(pid, cx).await;
        report.check(
            "spin-late",
            left.is_none(),
            format!("3 s later, after the spin would start: {left:?}"),
        );
    }

    async fn link(&self, report: &mut Report, cx: &mut AsyncApp) {
        // The renderer's window exists first, or it would count as a popup.
        self.page("vh", report, cx).await;
        self.listeners.take();
        let windows = open_windows();
        let refused = popups_refused();
        let page = self.page("link", report, cx).await;
        cx.background_executor().timer(LISTEN).await;
        let hits = self.listeners.take();
        report.check(
            "link",
            hits.is_empty(),
            format!("a script's clicks and navigation reached nothing: {hits:?}"),
        );
        report.check(
            "link",
            open_windows() == windows,
            format!(
                "no window opened ({windows} before, {} after)",
                open_windows()
            ),
        );
        let Some(page) = page else { return };
        let values = logged(&page.console, "link ");
        let value = |key: &str| {
            values
                .get(key)
                .map(String::as_str)
                .unwrap_or("(not logged)")
        };
        for name in [
            "open",
            "open-named",
            "open-features",
            "open-blank",
            "open-data",
        ] {
            report.check(
                "link",
                value(name) == "null",
                format!("window.open: {name} gave {}", value(name)),
            );
        }
        report.check(
            "link",
            value("still-here") == "halterio-design:",
            format!("the page stayed itself: {}", value("still-here")),
        );
        let refused = popups_refused() - refused;
        if !model::page_layer("open-refused") {
            report.check(
                "link",
                refused >= 5,
                format!("window.open reached the UI delegate, which refused {refused}"),
            );
        } else {
            report.note(format!(
                "     link: the UI delegate refused {refused} (scripts are stopped before it)"
            ));
        }
    }
}

struct LiveSession {
    loaded: Result<(), String>,
    console: Vec<String>,
    preview: Option<bool>,
    menus: usize,
    first: Option<i64>,
    second: Option<i64>,
}

/// What the control must show for a vector.
#[derive(Clone, Copy)]
enum Control {
    Fires,
    /// Can't be shown to fire, so a clean result here proves nothing.
    Unproved(&'static str),
    /// Fires in some runs and not others, so it can't be required of a run.
    Sometimes(&'static str),
}

const LEAK_PAGES: [&str; 3] = ["leak", "leak-report", "leak-hls"];

/// What `harden_page` must have really turned off, on macOS.
const FEATURES_OFF: [&str; 9] = [
    "HTTPEquivEnabled",
    "LinkDNSPrefetchEnabled",
    "LinkPreconnect",
    "LinkPreconnectEarlyHintsEnabled",
    "LinkPrefetchEnabled",
    "SharedWorkerEnabled",
    "SpeculationRulesPrefetchEnabled",
    "SpeechSynthesisAPIEnabled",
    "WebTransportEnabled",
];

/// Every vector in [`LEAK_PAGES`], as measured on macOS 26. Another platform
/// gets its answers from its first run: a row that's different there is a
/// finding to explain here, not to loosen.
fn vectors() -> &'static [(&'static str, Control)] {
    use Control::{Fires, Unproved};
    const NAVIGATES: Control =
        Unproved("a navigation: Design's own policy refuses it first (link.html has these)");
    const CLICK: Control =
        Unproved("a click only preconnects, which shows as (connect) with no path to name it");
    const FRAME: Control = Unproved("a frame: Design's own policy cancels an http frame");
    const CONNECT: Control = Unproved("a preconnect says nothing, so it shows as (connect)");
    /// `.local` lookups, watched over mDNS, which only the macOS fixture does.
    const DNS: Control = if cfg!(target_os = "macos") {
        Fires
    } else {
        Unproved("a DNS lookup: this platform's fixture doesn't watch mDNS yet")
    };
    const NOT_HERE: Control = Unproved("WebKit doesn't fetch this for a page: nothing tries");
    const GATED: Control = Unproved("needs a click or a permission no fixture has");
    /// Measured in a bare `WKWebView`, same-origin with no CSP: nothing is
    /// fetched, while a `fetch` from the same page is.
    const SYNC: Control = Unproved(
        "WebKit fetches nothing for this, even same-origin in a bare web view with no CSP",
    );
    const IN_LAYERS: Control =
        Control::Sometimes("fires only in some control runs, but always in LAYERS");
    &[
        ("(connect)", Fires),
        ("(quic)", Fires),
        ("(stun)", Fires),
        ("audio", Fires),
        ("audio-worklet", Fires),
        ("base/relative", Fires),
        ("beacon", Fires),
        ("blob-frame-img", FRAME),
        ("click-area", CLICK),
        ("click-blank", CLICK),
        ("click-download", CLICK),
        ("click-form", NAVIGATES),
        ("click-same", CLICK),
        ("click-svg", CLICK),
        ("css-background", Fires),
        ("css-border", Fires),
        ("css-content", Fires),
        ("css-filter", NOT_HERE),
        ("css-image-set", Fires),
        ("css-import", Fires),
        ("css-list", Fires),
        ("css-mask", Fires),
        ("css-shape", Fires),
        ("cursor", Fires),
        ("data-frame-img", FRAME),
        (
            "dns-anchor",
            Unproved("WebKit doesn't look up the name of a plain link"),
        ),
        ("dns-link", DNS),
        (
            "dns-script",
            Control::Sometimes("mDNS only reports this one in some runs; dns-link proves the path"),
        ),
        ("embed", FRAME),
        ("entity", SYNC),
        ("entity-dtd", SYNC),
        ("entity-parameter", SYNC),
        ("embed-image", Fires),
        ("eventsource", Fires),
        ("fetch", Fires),
        ("font", Fires),
        ("font-face", Fires),
        ("form", NAVIGATES),
        ("frame-fetch", Fires),
        ("handler", GATED),
        ("hls.ts", Fires),
        ("icon", NOT_HERE),
        ("iframe", FRAME),
        ("img", Fires),
        ("import", Fires),
        ("innerhtml", Fires),
        ("innerhtml-css", Fires),
        ("input-image", Fires),
        ("keepalive", Fires),
        ("late-preconnect", CONNECT),
        ("link-css", Fires),
        ("location", NAVIGATES),
        ("manifest", Fires),
        ("meta-refresh", NAVIGATES),
        ("module", IN_LAYERS),
        ("modulepreload", Fires),
        ("new-audio", IN_LAYERS),
        ("new-image", Fires),
        ("next", NOT_HERE),
        ("notification", GATED),
        ("object", FRAME),
        ("object-image", Fires),
        ("open", NAVIGATES),
        ("paint-worklet", NOT_HERE),
        ("payment", GATED),
        ("picture", Fires),
        ("ping", Fires),
        ("poster", Fires),
        ("preconnect", CONNECT),
        ("prefetch", NOT_HERE),
        ("preload", Fires),
        ("prerender", NOT_HERE),
        ("report", Fires),
        ("script", Fires),
        ("script-modulepreload", Fires),
        ("script-preconnect", CONNECT),
        ("script-prefetch", NOT_HERE),
        ("script-preload", Fires),
        ("share", GATED),
        ("shared-fetch", Fires),
        ("shared-import", Fires),
        ("shared-ws", Fires),
        ("shared-xhr", Fires),
        ("shared-xhr-sync", Fires),
        ("source", Fires),
        (
            "speculation",
            Unproved("DocumentPrefetcher refuses a cross-origin rule, here and in the test"),
        ),
        ("srcdoc-fetch", Fires),
        ("srcdoc-img", Fires),
        ("srcset", Fires),
        ("svg-feimage", Fires),
        ("svg-image", Fires),
        (
            "svg-use",
            Unproved("an external <use> is cross-origin, which WebKit refuses"),
        ),
        (
            "sw",
            Unproved("a cross-origin service worker throws before any load"),
        ),
        ("touch-icon", NOT_HERE),
        ("track", Fires),
        ("ua-built", Fires),
        ("ua-color", Fires),
        ("ua-content", Fires),
        ("ua-file", Fires),
        ("ua-meter", Fires),
        ("ua-placeholder", Fires),
        ("ua-progress", Fires),
        ("ua-search", Fires),
        ("ua-spin", Fires),
        ("ua-thumb", Fires),
        ("ua-track", Fires),
        ("use-g", Fires),
        ("use-image", Fires),
        ("use-symbol", Fires),
        ("video", Fires),
        (
            "webtransport",
            Unproved("QUIC has no path to read: it shows as (quic)"),
        ),
        ("worker-fetch", Fires),
        (
            "worker-http",
            Unproved("a cross-origin worker script is refused before any load"),
        ),
        ("worker-import", Fires),
        ("worker-ws", Fires),
        ("worker-xhr", Fires),
        ("worker-xhr-sync", Fires),
        ("ws", Fires),
        ("ws-stream", NOT_HERE),
        ("xhr", Fires),
        ("xslt", SYNC),
        ("xslt-import", SYNC),
        ("xslt-include", SYNC),
        ("xhr-sync", Fires),
    ]
}

/// A layer taken out, what must then get out, and what that shows. `exact`
/// means these hits and no others; otherwise at least these.
struct Layer {
    without: &'static str,
    /// `HALTERIO_PAGE_HOST`.
    host: &'static str,
    pages: &'static str,
    reach: &'static [&'static str],
    exact: bool,
    why: &'static str,
}

const LOOPBACK: &str = "127.0.0.1";
/// A public name for 127.0.0.1, which a proxy doesn't skip.
const NAMED: &str = "localtest.me";
const ALL_PAGES: &str = "leak,leak-report,leak-hls,live";
const UA_AND_REPORT: &[&str] = &[
    "report",
    "ua-built",
    "ua-color",
    "ua-content",
    "ua-file",
    "ua-meter",
    "ua-placeholder",
    "ua-progress",
    "ua-search",
    "ua-spin",
    "ua-thumb",
    "ua-track",
];
const EVERY_ROUTE: &[&str] = &[
    "fetch",
    "ws",
    "xhr-sync",
    "worker-xhr-sync",
    "worker-fetch",
    "ua-thumb",
    "img",
    "ping",
    "beacon",
    "hls.ts",
    "pagehide-image",
    "pagehide-beacon",
];

const fn layer(
    without: &'static str,
    host: &'static str,
    pages: &'static str,
    reach: &'static [&'static str],
    exact: bool,
    why: &'static str,
) -> Layer {
    Layer {
        without,
        host,
        pages,
        reach,
        exact,
        why,
    }
}

const LAYERS: &[Layer] = &[
    layer("", LOOPBACK, ALL_PAGES, &[], true, "every layer on"),
    layer(
        "",
        NAMED,
        ALL_PAGES,
        &[],
        true,
        "every layer on, on a real name: nothing reaches the fence",
    ),
    layer(
        "csp",
        LOOPBACK,
        ALL_PAGES,
        &["xhr-sync"],
        true,
        "the allow-list doesn't reach a document's sync XHR, though it does a worker's",
    ),
    layer(
        "csp,SharedWorkerEnabled",
        LOOPBACK,
        ALL_PAGES,
        &[
            "shared-fetch",
            "shared-import",
            "shared-ws",
            "shared-xhr",
            "shared-xhr-sync",
            "xhr-sync",
        ],
        true,
        "nor shared workers, which is one reason they're off",
    ),
    layer(
        "network-hosts",
        LOOPBACK,
        ALL_PAGES,
        UA_AND_REPORT,
        true,
        "the CSP skips UA shadow trees and reports, and HTTPEquivEnabled off doesn't help",
    ),
    layer(
        "HTTPEquivEnabled",
        LOOPBACK,
        "leak,leak-report",
        &[],
        true,
        "with HTTPEquivEnabled on, the allow-list still stops reports",
    ),
    layer(
        "csp,network-hosts",
        LOOPBACK,
        ALL_PAGES,
        EVERY_ROUTE,
        false,
        "the proxy skips loopback: these two are all there is there",
    ),
    layer(
        "dead-proxy",
        NAMED,
        ALL_PAGES,
        &[],
        true,
        "the CSP and the allow-list, no proxy",
    ),
    layer(
        "csp,network-hosts",
        NAMED,
        ALL_PAGES,
        &["(fence)"],
        true,
        "the dead proxy alone stops every TCP route, and its listener saw them, \
         which is the only proof the setting took",
    ),
    layer(
        "csp,network-hosts,dead-proxy",
        NAMED,
        ALL_PAGES,
        EVERY_ROUTE,
        false,
        "with the proxy out too, the same routes get out",
    ),
    layer(
        "network-hosts",
        NAMED,
        "leak-report-tls",
        &["(fence)"],
        true,
        "the proxy stops a report to a real name, with no allow-list",
    ),
    layer(
        "dead-proxy",
        NAMED,
        "leak-report-tls",
        &[],
        true,
        "the allow-list stops a report to a real name, with no proxy",
    ),
    layer(
        "network-hosts,dead-proxy",
        NAMED,
        "leak-report-tls",
        &["(tls)"],
        true,
        "with both out, the report leaves: the CSP has no say",
    ),
    layer(
        "page-script",
        LOOPBACK,
        "leak",
        &[],
        true,
        "the native switch alone stops WebRTC",
    ),
    layer(
        "webrtc-switch",
        LOOPBACK,
        "leak",
        &[],
        true,
        "the script alone stops WebRTC",
    ),
    layer(
        "webrtc-switch,page-script",
        LOOPBACK,
        "leak",
        &["(stun)"],
        true,
        "with both out, STUN leaves, past the CSP and the allow-list",
    ),
    layer(
        "LinkPreconnect",
        LOOPBACK,
        "leak,link",
        &[],
        true,
        "the allow-list stops preconnects",
    ),
    layer(
        "network-hosts,LinkPreconnect",
        LOOPBACK,
        "link",
        &["(connect)"],
        true,
        "with both out, a click connects: the CSP has no say",
    ),
    layer(
        "LinkDNSPrefetchEnabled",
        LOOPBACK,
        "leak",
        &["dns-link"],
        false,
        "DNS has this one fence: the CSP and the allow-list have no say",
    ),
    layer(
        "WebTransportEnabled",
        LOOPBACK,
        "leak",
        &[],
        true,
        "the CSP stops QUIC",
    ),
    layer(
        "csp,WebTransportEnabled",
        NAMED,
        "leak",
        &["(quic)"],
        false,
        "neither the proxy nor the allow-list stops QUIC: the feature is what's left",
    ),
];

/// Whether [`NAMED`] resolves to loopback here.
fn named_host_resolves() -> bool {
    use std::net::ToSocketAddrs;
    (NAMED, 80)
        .to_socket_addrs()
        .is_ok_and(|mut addresses| addresses.any(|address| address.ip().is_loopback()))
}

/// A tenth of a second of tone, as a `data:` URL.
fn wav_data_url() -> String {
    use base64::Engine as _;
    let samples: Vec<u8> = (0..800)
        .flat_map(|n| (((n as f32 / 5.0).sin() * 3000.0) as i16).to_le_bytes())
        .collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + samples.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    let wav = base64::engine::general_purpose::STANDARD.encode(wav);
    format!("data:audio/wav;base64,{wav}")
}

fn page_reads() -> usize {
    FIXTURE_PAGE_READS.load(Ordering::Relaxed)
}

fn popups_refused() -> usize {
    halterio_ui::design::FIXTURE_POPUPS_REFUSED.load(Ordering::Relaxed)
}

/// The app's windows that are up, the renderer's included (the fixture's own
/// is never shown). `NSApp.windows` can go on listing a closed window.
#[cfg(target_os = "macos")]
fn open_windows() -> usize {
    objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap())
        .windows()
        .iter()
        .filter(|window| window.isVisible())
        .count()
}

#[cfg(not(target_os = "macos"))]
fn open_windows() -> usize {
    0
}

/// `leak.html` under the Design policy: `csp_for` has nothing for this type.
struct XhtmlSource {
    bytes: Arc<str>,
}

impl DesignAssetSource for XhtmlSource {
    fn read(
        &self,
        _chat_id: &str,
        _path: &str,
        _cx: &mut gpui::App,
    ) -> Task<Result<DesignAsset, String>> {
        Task::ready(Ok(DesignAsset {
            mime: "application/xhtml+xml".into(),
            bytes: self.bytes.as_bytes().to_vec(),
        }))
    }
}

struct Root;

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

async fn run(
    window: AnyWindowHandle,
    listeners: Listeners,
    output: PathBuf,
    only: Option<String>,
    cx: &mut AsyncApp,
) -> Report {
    let mut report = Report::default();
    let run = Run {
        window,
        listeners: &listeners,
        output: &output,
        dark: PageTheme::from_theme(&Theme::dark()),
    };
    let wanted = |name: &str| only.as_deref().is_none_or(|only| only == name);
    let started = Instant::now();
    report.note(format!(
        "     WebKit {:?}, passed trains {:?}, macOS passed {:?}",
        halterio_ui::design::webkit_version(),
        model::PAGES_PASSED_WEBKIT,
        model::PAGES_PASSED_MACOS,
    ));
    if wanted("chart") {
        run.chart(&mut report, cx).await;
    }
    if wanted("raf-canvas") {
        run.raf_canvas(&mut report, cx).await;
        run.still(&mut report, cx).await;
    }
    if wanted("transition") {
        run.transition(&mut report, cx).await;
    }
    if wanted("theme") {
        run.theme(&mut report, cx).await;
    }
    if wanted("body-background") {
        run.body_background(&mut report, cx).await;
    }
    if wanted("tall") {
        run.tall(&mut report, cx).await;
    }
    if wanted("vh") {
        run.vh(&mut report, cx).await;
    }
    if wanted("leak") {
        run.leak(&mut report, cx).await;
    }
    if wanted("spin") {
        run.spin("spin", Duration::from_secs(8), &mut report, cx)
            .await;
    }
    if wanted("spin-parse") {
        run.spin("spin-parse", Duration::from_secs(5), &mut report, cx)
            .await;
    }
    if wanted("spin-late") {
        run.spin_late(&mut report, cx).await;
    }
    if wanted("link") {
        run.link(&mut report, cx).await;
    }
    if wanted("reload") {
        run.reload(&mut report, cx).await;
    }
    if wanted("page-copies") {
        run.page_copies(&mut report, cx).await;
    }
    if wanted("sound") {
        run.sound(&mut report, cx).await;
    }
    if wanted("reload-race") {
        run.reload_race(&mut report, cx).await;
    }
    if wanted("live") {
        run.live(&mut report, cx).await;
    }
    if wanted("workers") {
        run.workers(&mut report, cx).await;
    }
    if cfg!(target_os = "macos") && only.is_none() {
        // Nothing of the renderer stays around.
        let windows = open_windows();
        cx.background_executor()
            .timer(Duration::from_secs(11))
            .await;
        report.check(
            "renderer",
            open_windows() + 1 == windows,
            format!(
                "its window closed when idle ({windows} to {})",
                open_windows()
            ),
        );
    }
    let fence = halterio_ui::design::fixture_fence_connections();
    report.check(
        "fence",
        fence == 0,
        format!("{fence} connections to the dead proxy in normal renders"),
    );
    if wanted("layers") && cfg!(target_os = "macos") {
        run.layers(&mut report, cx).await;
    }
    report.note(format!(
        "{} failed, in {:.1} s",
        report.failed,
        started.elapsed().as_secs_f32()
    ));
    report
}

/// `--page <file>`: one page from disk, for chasing a hit down: what it logged
/// and everything that reached the listeners.
async fn run_file(
    window: AnyWindowHandle,
    listeners: Listeners,
    output: PathBuf,
    path: PathBuf,
    cx: &mut AsyncApp,
) -> Report {
    let mut report = Report::default();
    let html = listeners.fill(&std::fs::read_to_string(&path).expect("the page"));
    let run = Run {
        window,
        listeners: &listeners,
        output: &output,
        dark: PageTheme::from_theme(&Theme::dark()),
    };
    let before = web_content_cpu();
    let (result, took) = run.render(html.into(), SCALE, &run.dark, cx).await;
    if let Some(page) = run.keep("page", result, took, &mut report) {
        for entry in &page.console {
            report.note(format!("     console: {}", entry.message));
        }
    }
    cx.background_executor().timer(LISTEN).await;
    report.note(format!(
        "     page reads: {}",
        halterio_ui::design::FIXTURE_PAGE_READS.load(Ordering::Relaxed)
    ));
    report.note(format!(
        "     fence connections: {}",
        halterio_ui::design::fixture_fence_connections()
    ));
    let hits = listeners.take();
    report.check("page", hits.is_empty(), format!("{hits:?}"));
    let burning = still_burning(&before, cx).await;
    report.check(
        "page",
        burning.is_empty(),
        format!("still burning: {burning:?}"),
    );
    report
}

/// `--hits <pages>`: see [`Run::hits`].
async fn run_hits(
    window: AnyWindowHandle,
    listeners: Listeners,
    output: PathBuf,
    pages: String,
    cx: &mut AsyncApp,
) -> Report {
    let run = Run {
        window,
        listeners: &listeners,
        output: &output,
        dark: PageTheme::from_theme(&Theme::dark()),
    };
    run.hits(&pages, cx).await;
    Report::default()
}

fn main() -> anyhow::Result<()> {
    let mut output = None;
    let mut only = None;
    let mut one_page = None;
    let mut hits = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--capture" => output = args.next().map(PathBuf::from),
            "--only" => only = args.next(),
            "--page" => one_page = args.next().map(PathBuf::from),
            "--hits" => hits = args.next(),
            other => anyhow::bail!("unknown argument {other}"),
        }
    }
    let output = output
        .ok_or_else(|| anyhow::anyhow!("usage: --capture <dir> [--only <page> | --page <file>]"))?;
    std::fs::create_dir_all(&output)?;
    let listeners = Listeners::start()?;
    eprintln!(
        "listening on {}: TCP {}, UDP {}",
        std::env::var("HALTERIO_PAGE_BIND").unwrap_or_else(|_| "127.0.0.1".into()),
        listeners.tcp_port,
        listeners.udp_port
    );
    gpui_platform::application().run(move |cx| {
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(320.), px(240.)),
                    ))),
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Root),
            )
            .expect("a window");
        let window: AnyWindowHandle = window.into();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let report = match (one_page, hits) {
                (Some(path), _) => run_file(window, listeners, output.clone(), path, cx).await,
                (_, Some(pages)) => run_hits(window, listeners, output.clone(), pages, cx).await,
                _ => run(window, listeners, output.clone(), only, cx).await,
            };
            let path = output.join("report.txt");
            let _ = std::fs::write(path, report.lines.join("\n") + "\n");
            std::process::exit(i32::from(report.failed > 0));
        })
        .detach();
    });
    Ok(())
}
