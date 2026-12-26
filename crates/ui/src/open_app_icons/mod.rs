//! Icons for the "Open in" targets.
//!
//! The session card and the file preview ask for an icon while they build
//! the first frame. [`ensure_installed`] resolves every installed app on
//! that call and keeps the result, including a miss, so a later frame, a
//! reopened menu, and another workspace do not read the disk again.
//!
//! macOS asks NSWorkspace for the bundle's icon. Windows reads
//! the executable's icon resource — the real `Code.exe` behind a `code.cmd`
//! shim — and asks the shell for aliases such as `wt.exe`. Linux reads the
//! icon named by the app's desktop entry. A target whose picture cannot be
//! read keeps its own glyph.

#[cfg(target_os = "macos")]
mod macos;
mod pe;
#[cfg(windows)]
mod windows;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{Image, ImageFormat};

use crate::external_apps::{Launcher, OpenApp, installed_apps};

static CACHE: OnceLock<Mutex<IconCache>> = OnceLock::new();

struct IconCache {
    /// Set after the installed set has been resolved. The set is fixed for
    /// the process (`installed_apps`), so a second call does not reload.
    filled: bool,
    loads: u32,
    icons: HashMap<&'static str, Option<Arc<Image>>>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self {
            filled: false,
            loads: 0,
            icons: HashMap::new(),
        }
    }
}

impl IconCache {
    fn fill(
        &mut self,
        apps: &[(OpenApp, Launcher)],
        load: &mut dyn FnMut(OpenApp, &Launcher) -> Option<Arc<Image>>,
    ) {
        if self.filled {
            return;
        }
        for (app, launcher) in apps {
            if self.icons.contains_key(app.key()) {
                continue;
            }
            self.loads += 1;
            self.icons.insert(app.key(), load(*app, launcher));
        }
        self.filled = true;
    }
}

/// Which machine the query is for. Tests pass this explicitly so every
/// platform's lookup can be checked from one host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Macos,
    Windows,
    Linux,
}

impl Host {
    fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Where an app's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum IconQuery {
    /// Bundle path (`/Applications/Zed.app`) or bundle id (`com.apple.finder`).
    Macos(String),
    /// An image file, or an executable whose icon resource we read.
    File(PathBuf),
}

/// Resolve installed apps once. Safe to call on every frame.
///
/// Disk and AppKit work happens before the cache lock is taken, so a
/// re-entrant paint cannot deadlock on the cache. A second caller finds
/// the cache already filled and does not read the apps again.
pub(crate) fn ensure_installed() {
    if lock().filled {
        return;
    }
    let apps = installed_apps().to_vec();
    let loaded: Vec<(OpenApp, Option<Arc<Image>>)> = apps
        .iter()
        .map(|(app, launcher)| (*app, load_platform(*app, launcher)))
        .collect();
    let mut cache = lock();
    cache.fill(&apps, &mut |app, _| {
        loaded
            .iter()
            .find(|(candidate, _)| *candidate == app)
            .and_then(|(_, image)| image.clone())
    });
}

pub(crate) fn cached(app: OpenApp) -> Option<Arc<Image>> {
    lock().icons.get(app.key()).cloned().flatten()
}

fn lock() -> std::sync::MutexGuard<'static, IconCache> {
    CACHE
        .get_or_init(|| Mutex::new(IconCache::default()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

fn load_platform(app: OpenApp, launcher: &Launcher) -> Option<Arc<Image>> {
    let query = icon_query(Host::current(), app, launcher)?;
    let image = load_query(&query);
    if image.is_none() {
        tracing::debug!(app = app.key(), "open-in icon unavailable");
    }
    image
}

fn load_query(query: &IconQuery) -> Option<Arc<Image>> {
    match query {
        IconQuery::Macos(source) => macos_image(source),
        IconQuery::File(path) => load_icon_file(path),
    }
}

fn macos_image(source: &str) -> Option<Arc<Image>> {
    // Off macOS this returns None immediately. Calling it on every host keeps
    // the helper live for the Linux test build.
    installed_app_icon(source)
}

/// An installed app's icon, shrunk for list rows: by bundle path
/// (`/Applications/Zed.app`) or by bundle identifier (`com.apple.finder`).
/// macOS only; `None` elsewhere or when the app can't be found. Blocking —
/// call it off the main thread.
pub(crate) fn installed_app_icon(app: &str) -> Option<Arc<Image>> {
    #[cfg(target_os = "macos")]
    {
        let png = if app.starts_with('/') {
            macos::icon_for_path(app)
        } else {
            macos::icon_for_bundle(app)
        }?;
        crate::attachments::queue_thumbnail_image(&Image::from_bytes(gpui::ImageFormat::Png, png))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        None
    }
}

fn icon_query(host: Host, app: OpenApp, launcher: &Launcher) -> Option<IconQuery> {
    if app == OpenApp::DefaultApp {
        return None;
    }
    match host {
        Host::Macos => macos_query(app, launcher),
        Host::Windows => windows_query(app, launcher),
        Host::Linux => linux_query(app, launcher, &data_roots()),
    }
}

fn macos_query(app: OpenApp, launcher: &Launcher) -> Option<IconQuery> {
    let source = match (app, launcher) {
        (OpenApp::FileManager, _) => "com.apple.finder".to_string(),
        (OpenApp::Terminal, _) => "com.apple.Terminal".to_string(),
        (_, Launcher::Bundle(path)) => path.to_string_lossy().into_owned(),
        _ => return None,
    };
    Some(IconQuery::Macos(source))
}

fn windows_query(app: OpenApp, launcher: &Launcher) -> Option<IconQuery> {
    if app == OpenApp::FileManager {
        return Some(IconQuery::File(explorer_exe()));
    }
    let path = program_path(launcher)?;
    resolve_windows_icon_file(path).map(IconQuery::File)
}

fn explorer_exe() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    PathBuf::from(root).join("explorer.exe")
}

/// The executable that actually carries the icon. A `code.cmd` shim has none;
/// the `Code.exe` it starts does. An unresolved shim yields `None` so the
/// row keeps that app's own glyph instead of the shell's generic script icon.
fn resolve_windows_icon_file(program: &Path) -> Option<PathBuf> {
    if !program.exists() {
        return None;
    }
    if is_cmd_shim(program) {
        return exe_from_shim(program).or_else(|| parent_brand_exe(program));
    }
    Some(program.to_path_buf())
}

fn is_cmd_shim(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

fn exe_from_shim(shim: &Path) -> Option<PathBuf> {
    let text = std::fs::read(shim).ok()?;
    if text.len() > 256 * 1024 {
        return None;
    }
    let text = String::from_utf8_lossy(&text);
    let dir = shim.parent()?;
    let mut candidates = Vec::new();
    for quoted in quoted_strings(&text) {
        candidates.push(expand_cmd_token(quoted, dir));
    }
    candidates.extend(dp0_mentions(&text, dir));
    candidates
        .into_iter()
        .find(|path| is_exe(path) && path.is_file())
}

fn parent_brand_exe(shim: &Path) -> Option<PathBuf> {
    let dir = shim.parent()?;
    if !dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        return None;
    }
    let parent = dir.parent()?;
    let stem = shim.file_stem()?.to_string_lossy().to_ascii_lowercase();
    let names: &[&str] = match stem.as_str() {
        "code" => &["Code.exe"],
        "code-insiders" => &["Code - Insiders.exe"],
        "cursor" => &["Cursor.exe"],
        "zed" => &["zed.exe", "Zed.exe"],
        "wt" | "windowsterminal" => &["WindowsTerminal.exe"],
        _ => return None,
    };
    names
        .iter()
        .map(|name| parent.join(name))
        .find(|path| path.is_file())
}

fn quoted_strings(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            if let Some(end) = text[index + 1..].find('"') {
                out.push(&text[index + 1..index + 1 + end]);
                index += end + 2;
                continue;
            }
        }
        index += 1;
    }
    out
}

fn dp0_mentions(text: &str, shim_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut start = 0;
    while let Some(found) = lower[start..].find("%~dp0") {
        let at = start + found;
        let rest = text[at + 5..].trim_start_matches(['\\', '/']);
        let end = rest
            .find(|ch: char| ch == '"' || ch.is_whitespace())
            .unwrap_or(rest.len());
        if end > 0 {
            out.push(join_relative(shim_dir, &rest[..end]));
        }
        start = at + 5;
    }
    out
}

fn expand_cmd_token(token: &str, shim_dir: &Path) -> PathBuf {
    if token.len() >= 5 && token[..5].eq_ignore_ascii_case("%~dp0") {
        let rest = token[5..].trim_start_matches(['\\', '/']);
        return join_relative(shim_dir, rest);
    }
    PathBuf::from(token)
}

fn join_relative(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in relative.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        path.push(part);
    }
    path
}

fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

fn linux_query(app: OpenApp, launcher: &Launcher, roots: &[PathBuf]) -> Option<IconQuery> {
    if let Some(path) = program_path(launcher)
        && let Some(icon) = sidecar_icon(path)
    {
        return Some(IconQuery::File(icon));
    }
    if let Some(icon) = desktop_icon_file(app, roots) {
        return Some(IconQuery::File(icon));
    }
    program_path(launcher)
        .filter(|path| path.is_file())
        .map(|path| IconQuery::File(path.to_path_buf()))
}

fn program_path(launcher: &Launcher) -> Option<&Path> {
    match launcher {
        Launcher::Program(path) | Launcher::ProgramIn(path) | Launcher::Bundle(path) => Some(path),
        Launcher::System => None,
    }
}

fn sidecar_icon(program: &Path) -> Option<PathBuf> {
    let dir = program.parent()?;
    let stem = program.file_stem()?.to_str()?;
    for ext in ["png", "svg"] {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn data_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(home));
    } else if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share"));
    }
    let extra =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    roots.extend(std::env::split_paths(&extra));
    roots
}

fn desktop_ids(app: OpenApp) -> &'static [&'static str] {
    match app {
        OpenApp::Cursor => &["cursor.desktop"],
        OpenApp::VsCode => &[
            "code.desktop",
            "code-oss.desktop",
            "visual-studio-code.desktop",
            "code-insiders.desktop",
        ],
        OpenApp::Zed => &["dev.zed.Zed.desktop", "zed.desktop"],
        OpenApp::Terminal => &[
            "org.gnome.Terminal.desktop",
            "com.mitchellh.ghostty.desktop",
            "kitty.desktop",
            "Alacritty.desktop",
        ],
        OpenApp::FileManager => &[
            "org.gnome.Nautilus.desktop",
            "org.kde.dolphin.desktop",
            "thunar.desktop",
        ],
        OpenApp::DefaultApp => &[],
    }
}

fn desktop_icon_file(app: OpenApp, roots: &[PathBuf]) -> Option<PathBuf> {
    for root in roots {
        for id in desktop_ids(app) {
            let desktop = root.join("applications").join(id);
            let Ok(text) = std::fs::read_to_string(&desktop) else {
                continue;
            };
            let Some(name) = desktop_icon_name(&text) else {
                continue;
            };
            if let Some(path) = resolve_icon_name(name, roots) {
                return Some(path);
            }
        }
    }
    None
}

fn desktop_icon_name(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let value = line.strip_prefix("Icon=")?.trim();
        (!value.is_empty()).then_some(value)
    })
}

fn resolve_icon_name(name: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    if name.contains('/') || name.contains('\\') {
        let path = PathBuf::from(name);
        return path.is_file().then_some(path);
    }
    let sizes = ["64x64", "128x128", "48x48", "256x256", "32x32", "scalable"];
    let exts = ["png", "svg"];
    for root in roots {
        for size in sizes {
            for ext in exts {
                let path = root
                    .join("icons/hicolor")
                    .join(size)
                    .join("apps")
                    .join(format!("{name}.{ext}"));
                if path.is_file() {
                    return Some(path);
                }
            }
        }
        for ext in exts {
            let path = root.join("pixmaps").join(format!("{name}.{ext}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn load_icon_file(path: &Path) -> Option<Arc<Image>> {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("svg") {
        let bytes = read_capped(path, 1024 * 1024)?;
        return Some(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)));
    }
    if is_raster_ext(ext) {
        let bytes = read_capped(path, 8 * 1024 * 1024)?;
        let png = pe::raster_png(&bytes)?;
        return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }
    if let Some(png) = pe::png_from_pe_path(path) {
        return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }
    #[cfg(windows)]
    if let Some(png) = windows::shell_png(path) {
        return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }
    None
}

fn is_raster_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff"
    )
}

fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > cap {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn tiny_image() -> Arc<Image> {
        let png = pe::encode_rgba(1, 1, &[0, 122, 204, 255]).unwrap();
        Arc::new(Image::from_bytes(ImageFormat::Png, png))
    }

    #[test]
    fn icons_are_resolved_once_and_misses_stay_cached() {
        let mut cache = IconCache::default();
        let apps = [
            (OpenApp::VsCode, Launcher::System),
            (OpenApp::Zed, Launcher::System),
        ];
        let mut calls = 0u32;
        cache.fill(&apps, &mut |app, _| {
            calls += 1;
            (app == OpenApp::VsCode).then(tiny_image)
        });
        cache.fill(&apps, &mut |_, _| {
            calls += 1;
            None
        });
        assert_eq!(calls, 2, "a filled cache must not load again");
        assert_eq!(cache.loads, 2);
        assert!(cache.icons.get(OpenApp::VsCode.key()).unwrap().is_some());
        assert!(cache.icons.get(OpenApp::Zed.key()).unwrap().is_none());
    }

    #[test]
    fn each_target_has_its_own_fallback_glyph() {
        let glyphs = [
            OpenApp::Cursor.icon(),
            OpenApp::VsCode.icon(),
            OpenApp::Zed.icon(),
            OpenApp::Terminal.icon(),
            OpenApp::FileManager.icon(),
            OpenApp::DefaultApp.icon(),
        ];
        let unique = glyphs.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), glyphs.len(), "{glyphs:?}");
        assert_eq!(OpenApp::VsCode.icon(), crate::icons::VSCODE_MARK);
        assert_eq!(OpenApp::Zed.icon(), crate::icons::ZED_MARK);
        assert_eq!(OpenApp::Cursor.icon(), crate::icons::CURSOR_MARK);
        assert_ne!(OpenApp::VsCode.icon(), OpenApp::Cursor.icon());
    }

    #[test]
    fn macos_queries_use_bundles_and_apple_ids() {
        assert_eq!(
            macos_query(OpenApp::FileManager, &Launcher::System),
            Some(IconQuery::Macos("com.apple.finder".into()))
        );
        assert_eq!(
            macos_query(
                OpenApp::Terminal,
                &Launcher::Bundle(PathBuf::from("Terminal"))
            ),
            Some(IconQuery::Macos("com.apple.Terminal".into()))
        );
        assert_eq!(
            macos_query(
                OpenApp::Zed,
                &Launcher::Bundle(PathBuf::from("/Applications/Zed.app"))
            ),
            Some(IconQuery::Macos("/Applications/Zed.app".into()))
        );
        assert_eq!(macos_query(OpenApp::DefaultApp, &Launcher::System), None);
    }

    #[test]
    fn windows_file_explorer_points_at_explorer_exe() {
        let IconQuery::File(path) = windows_query(OpenApp::FileManager, &Launcher::System).unwrap()
        else {
            panic!("explorer query");
        };
        assert_eq!(path.file_name().unwrap(), "explorer.exe");
    }

    #[test]
    fn windows_cmd_shim_resolves_to_the_real_executable() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = dir.path().join("Code.exe");
        std::fs::write(
            &exe,
            pe::tests::pe_with_png_icon(&pe::tests::solid_png([0, 122, 204, 255])),
        )
        .unwrap();
        std::fs::write(
            bin.join("code.cmd"),
            "@echo off\r\n\"%~dp0..\\Code.exe\" \"%~dp0..\\resources\\app\\out\\cli.js\" %*\r\n",
        )
        .unwrap();
        let resolved = resolve_windows_icon_file(&bin.join("code.cmd")).unwrap();
        assert_eq!(
            resolved.canonicalize().unwrap(),
            exe.canonicalize().unwrap()
        );
        let png = pe::png_from_pe_path(&resolved).expect("extracted icon");
        let image = image::load_from_memory(&png).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0, 122, 204, 255]);
    }

    #[test]
    fn a_missing_windows_app_has_no_icon_source() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("code.cmd");
        std::fs::write(&shim, "\"%~dp0..\\Code.exe\" %*\r\n").unwrap();
        assert!(resolve_windows_icon_file(&shim).is_none());
        assert!(windows_query(OpenApp::VsCode, &Launcher::Program(shim)).is_none());
    }

    #[test]
    fn windows_bin_shim_finds_a_sibling_executable_the_script_does_not_name() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = dir.path().join("Cursor.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        // A neighboring editor must not steal this shim's icon.
        std::fs::write(dir.path().join("Code.exe"), b"MZ").unwrap();
        std::fs::write(bin.join("cursor.cmd"), "@echo off\r\n").unwrap();
        assert_eq!(
            resolve_windows_icon_file(&bin.join("cursor.cmd")).unwrap(),
            exe
        );
    }

    #[test]
    fn linux_sidecar_and_desktop_icons_resolve_without_the_process_environment() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("code");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let sidecar = bin.join("code.png");
        std::fs::write(&sidecar, pe::tests::solid_png([0, 122, 204, 255])).unwrap();
        let query = linux_query(OpenApp::VsCode, &Launcher::Program(program), &[]).unwrap();
        assert_eq!(query, IconQuery::File(sidecar));

        let root = dir.path().join("share");
        let apps = root.join("applications");
        let icons = root.join("icons/hicolor/48x48/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&icons).unwrap();
        let icon = icons.join("org.gnome.Nautilus.png");
        std::fs::write(&icon, pe::tests::solid_png([240, 180, 40, 255])).unwrap();
        std::fs::write(
            apps.join("org.gnome.Nautilus.desktop"),
            "[Desktop Entry]\nName=Files\nIcon=org.gnome.Nautilus\n",
        )
        .unwrap();
        let query = linux_query(OpenApp::FileManager, &Launcher::System, &[root]).unwrap();
        assert_eq!(query, IconQuery::File(icon));
    }

    #[test]
    fn an_uninstalled_linux_app_has_no_icon_source() {
        let missing = PathBuf::from("/no/such/editor");
        assert!(linux_query(OpenApp::Zed, &Launcher::Program(missing), &[]).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn file_explorer_icon_loads_on_windows() {
        let path = explorer_exe();
        if path.is_file() {
            assert!(
                load_icon_file(&path).is_some(),
                "explorer.exe should yield an icon or the shell fallback"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_icon_loads_on_macos() {
        assert!(macos_image("com.apple.finder").is_some());
    }

    #[test]
    fn ensure_installed_does_not_load_again() {
        ensure_installed();
        let loads = lock().loads;
        ensure_installed();
        assert_eq!(lock().loads, loads);
        assert!(lock().filled);
    }
}
