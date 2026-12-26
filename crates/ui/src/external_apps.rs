//! The apps a folder or file can be opened in (quality-of-life Q5): editors
//! (Cursor, VS Code, Zed), a terminal, the file manager, and for a file its
//! system default app. Detection and launching live here. Each app's own
//! icon is resolved once in [`crate::open_app_icons`] and drawn by the
//! session card (`shell::open_in`) and the file preview (`files::open_with`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gpui::{
    AnyElement, App, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};

use crate::icons::{self, icon};
use crate::theme::Theme;

/// What is being opened: a checkout folder or one file in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    Folder,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenApp {
    Cursor,
    VsCode,
    Zed,
    Terminal,
    FileManager,
    /// Files only: whatever the system opens the file with.
    DefaultApp,
}

impl OpenApp {
    const ALL: [Self; 6] = [
        Self::Cursor,
        Self::VsCode,
        Self::Zed,
        Self::Terminal,
        Self::FileManager,
        Self::DefaultApp,
    ];

    /// Stable key persisted as `UiSettings::open_in_app`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::Zed => "zed",
            Self::Terminal => "terminal",
            Self::FileManager => "files",
            Self::DefaultApp => "default",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|app| app.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::Zed => "Zed",
            Self::Terminal => "Terminal",
            Self::FileManager if cfg!(target_os = "macos") => "Finder",
            Self::FileManager if cfg!(target_os = "windows") => "File Explorer",
            Self::FileManager => "Files",
            Self::DefaultApp => "Default app",
        }
    }

    /// Whether this app is offered for a single file (a terminal isn't) or
    /// for a folder (the system's default app for a folder is the file
    /// manager, already listed).
    pub fn opens(self, target: OpenTarget) -> bool {
        match self {
            Self::Terminal => target == OpenTarget::Folder,
            Self::DefaultApp => target == OpenTarget::File,
            _ => true,
        }
    }

    /// The command palette's row for this app.
    pub fn palette_label(self) -> &'static str {
        match self {
            Self::Cursor => "Open checkout in Cursor",
            Self::VsCode => "Open checkout in VS Code",
            Self::Zed => "Open checkout in Zed",
            Self::Terminal => "Open checkout in Terminal",
            Self::FileManager if cfg!(target_os = "macos") => "Open checkout in Finder",
            Self::FileManager if cfg!(target_os = "windows") => "Open checkout in File Explorer",
            Self::FileManager => "Open checkout in Files",
            Self::DefaultApp => "Open checkout in its default app",
        }
    }

    /// Glyph used when this app's own icon cannot be read. Each target has
    /// its own, so a miss does not paint the same picture on every row.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Cursor => icons::CURSOR_MARK,
            Self::VsCode => icons::VSCODE_MARK,
            Self::Zed => icons::ZED_MARK,
            Self::Terminal => icons::TERMINAL,
            Self::FileManager => icons::FOLDER,
            Self::DefaultApp => icons::ARROW_UP_RIGHT,
        }
    }

    /// Where the app lives, or `None` when it isn't installed. The file
    /// manager is always there (opened through the system).
    fn locate(self) -> Option<Launcher> {
        match self {
            Self::FileManager | Self::DefaultApp => Some(Launcher::System),
            Self::Terminal => terminal(),
            editor => editor_launcher(editor),
        }
    }
}

/// How an app is started on a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launcher {
    /// The platform's own "open this folder" (Finder, Explorer, xdg-open).
    System,
    /// macOS: `open -a <bundle> <folder>`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Bundle(PathBuf),
    /// A program given the folder as its argument (editor CLIs).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Program(PathBuf),
    /// A program started IN the folder (terminals off macOS).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    ProgramIn(PathBuf),
}

/// The apps available on this machine, in menu order. Probed once: the
/// list only changes when an app is installed, which a restart picks up.
pub fn installed_apps() -> &'static [(OpenApp, Launcher)] {
    static APPS: OnceLock<Vec<(OpenApp, Launcher)>> = OnceLock::new();
    APPS.get_or_init(|| {
        OpenApp::ALL
            .into_iter()
            .filter_map(|app| app.locate().map(|launcher| (app, launcher)))
            .collect()
    })
}

/// `app`'s own icon at `size`, or that target's glyph when the icon cannot
/// be read. The lookup finishes before this returns, so the first frame
/// already shows the picture.
pub fn app_icon(app: OpenApp, size: f32, theme: &Theme) -> AnyElement {
    // Headless tests redraw constantly and have nothing to extract.
    #[cfg(not(test))]
    crate::open_app_icons::ensure_installed();
    if let Some(image) = crate::open_app_icons::cached(app) {
        // App icons carry their own transparent margin; a touch larger
        // reads at the same weight as the glyphs.
        return gpui::img(image)
            .size(px(size + 2.0))
            .flex_none()
            .into_any_element();
    }
    icon(app.icon())
        .size(px(size))
        .flex_none()
        .text_color(theme.text_muted)
        .into_any_element()
}

/// The apps offered for `target`, in menu order.
pub fn apps_for(target: OpenTarget) -> impl Iterator<Item = OpenApp> {
    installed_apps()
        .iter()
        .map(|(app, _)| *app)
        .filter(move |app| app.opens(target))
}

/// The app a folder opens in by default: the one picked last if it is still
/// installed, else the first editor found, else the file manager.
pub fn preferred_app(last: Option<&str>) -> OpenApp {
    let installed = || apps_for(OpenTarget::Folder);
    last.and_then(OpenApp::from_key)
        .filter(|app| installed().any(|found| found == *app))
        .or_else(|| installed().next())
        .unwrap_or(OpenApp::FileManager)
}

#[cfg(target_os = "macos")]
fn editor_launcher(app: OpenApp) -> Option<Launcher> {
    let bundles: &[&str] = match app {
        OpenApp::Cursor => &["Cursor.app"],
        OpenApp::VsCode => &[
            "Visual Studio Code.app",
            "Visual Studio Code - Insiders.app",
        ],
        OpenApp::Zed => &["Zed.app", "Zed Preview.app"],
        _ => return None,
    };
    let roots = [PathBuf::from("/Applications")]
        .into_iter()
        .chain(std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications")));
    roots
        .flat_map(|root| bundles.iter().map(move |bundle| root.join(bundle)))
        .find(|path| path.is_dir())
        .map(Launcher::Bundle)
}

#[cfg(not(target_os = "macos"))]
fn editor_launcher(app: OpenApp) -> Option<Launcher> {
    let names: &[&str] = match app {
        OpenApp::Cursor => &["cursor"],
        OpenApp::VsCode => &["code", "code-insiders"],
        OpenApp::Zed => &["zed", "zeditor"],
        _ => return None,
    };
    names
        .iter()
        .find_map(|name| find_on_path(name))
        .map(Launcher::Program)
}

#[cfg(target_os = "macos")]
fn terminal() -> Option<Launcher> {
    // By name: Terminal moved under /System in Catalina.
    Some(Launcher::Bundle(PathBuf::from("Terminal")))
}

#[cfg(target_os = "windows")]
fn terminal() -> Option<Launcher> {
    // Windows Terminal when installed, else a console window.
    find_on_path("wt")
        .or_else(|| find_on_path("cmd"))
        .map(Launcher::ProgramIn)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn terminal() -> Option<Launcher> {
    [
        "x-terminal-emulator",
        "gnome-terminal",
        "konsole",
        "xfce4-terminal",
        "kitty",
        "alacritty",
        "xterm",
    ]
    .into_iter()
    .find_map(find_on_path)
    .map(Launcher::ProgramIn)
}

/// `name` resolved against `PATH` (with `PATHEXT` on Windows, where editor
/// CLIs are `.cmd` shims).
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(target_os = "windows") {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(|ext| ext.to_ascii_lowercase())
            .chain(std::iter::once(String::new()))
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).find_map(|dir| {
        extensions.iter().find_map(|ext| {
            let candidate = dir.join(format!("{name}{ext}"));
            candidate.is_file().then_some(candidate)
        })
    })
}

/// The command that opens `folder` (or a file) with `launcher`, or `None`
/// for the system opener (which goes through GPUI). `Err` when the path
/// can't be handed to the launcher safely (LO-7).
fn command_for(
    launcher: &Launcher,
    folder: &Path,
) -> Result<Option<std::process::Command>, String> {
    let mut command = match launcher {
        Launcher::System => return Ok(None),
        Launcher::Bundle(bundle) => {
            let mut command = std::process::Command::new("open");
            command.arg("-a").arg(bundle).arg(folder);
            command
        }
        Launcher::Program(program) => {
            let (program, args) = launch_plan(
                program,
                vec![folder.as_os_str().to_owned()],
                cfg!(target_os = "windows"),
                |path| path.is_file(),
            )
            .ok_or_else(|| "Couldn’t open a path with characters the editor’s launcher would run as commands".to_string())?;
            let mut command = program_command(&program);
            command.args(args);
            command
        }
        Launcher::ProgramIn(program) => {
            let mut command = program_command(program);
            // Windows Terminal ignores the working directory it is started
            // in; it takes the folder as `-d`.
            if program
                .file_stem()
                .is_some_and(|stem| stem.eq_ignore_ascii_case("wt"))
            {
                command.arg("-d").arg(folder);
            } else if cfg!(target_os = "windows") {
                // `cmd` started from a GUI app has no console of its own;
                // `start` gives it a window. The folder is its working
                // directory, never part of the command line.
                command = program_command(program);
                command.args(["/C", "start", "", "cmd"]);
            }
            command.current_dir(folder);
            command
        }
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    Ok(Some(command))
}

/// The executables a Windows editor's `.cmd` shim starts (VS Code's
/// `bin\code.cmd` → `Code.exe`, Cursor's `resources\app\bin\cursor.cmd` →
/// `Cursor.exe`).
const SHIM_TARGETS: &[&str] = &[
    "Code.exe",
    "Code - Insiders.exe",
    "Cursor.exe",
    "VSCodium.exe",
    "Windsurf.exe",
];

/// Characters `cmd.exe` acts on in a command line, inside quotes (`%`, `!`)
/// or outside them; the same set `ssh_remote::remote_path` refuses.
fn has_cmd_special(arg: &std::ffi::OsStr) -> bool {
    arg.to_string_lossy().chars().any(|c| {
        c.is_control() || matches!(c, '"' | '&' | '|' | '<' | '>' | '^' | '%' | '!')
    })
}

fn is_batch(program: &Path) -> bool {
    program
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// What actually starts for `program args` (LO-7). On Windows a `.cmd` or
/// `.bat` shim would go through `cmd /C`, which runs `x&calc.exe&.md` as two
/// commands: the editor's own executable next to the shim is launched
/// instead, with the arguments as plain argv. With no executable found, the
/// shim runs only when no argument holds a character cmd acts on; `None`
/// refuses the launch. Elsewhere, and for a real executable, unchanged.
fn launch_plan(
    program: &Path,
    args: Vec<std::ffi::OsString>,
    windows: bool,
    exists: impl Fn(&Path) -> bool,
) -> Option<(PathBuf, Vec<std::ffi::OsString>)> {
    if !windows || !is_batch(program) {
        return Some((program.to_path_buf(), args));
    }
    let real = program.parent().into_iter().flat_map(Path::ancestors).take(4).find_map(|dir| {
        SHIM_TARGETS
            .iter()
            .map(|name| dir.join(name))
            .find(|candidate| exists(candidate))
    });
    if let Some(real) = real {
        return Some((real, args));
    }
    (!args.iter().any(|arg| has_cmd_special(arg))).then(|| (program.to_path_buf(), args))
}

/// A command for `program`. Windows batch shims (`code.cmd`) need `cmd /C`
/// (only ever reached through [`launch_plan`], which checks the arguments),
/// and nothing should flash a console window.
fn program_command(program: &Path) -> std::process::Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = if is_batch(program) {
            let mut command = std::process::Command::new("cmd");
            command.arg("/C").arg(program);
            command
        } else {
            std::process::Command::new(program)
        };
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(target_os = "windows"))]
    std::process::Command::new(program)
}

/// Extensions the system opener runs rather than shows: apps, installers,
/// scripts and shortcuts on macOS, Windows and Linux.
const RUNS_CODE: &[&str] = &[
    "app", "command", "tool", "terminal", "workflow", "scpt", "scptd", "applescript",
    "pkg", "mpkg", "dmg", "exe", "com", "bat", "cmd", "msi", "msix", "appx", "ps1", "psm1",
    "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "scr", "cpl", "lnk", "url", "reg",
    "jar", "sh", "bash", "zsh", "csh", "ksh", "fish", "py", "pyw", "pl", "rb", "desktop",
    "appimage", "run", "bin", "deb", "rpm",
    // Review F2-20: more that Windows runs (shortcuts, snap-ins, patches,
    // ClickOnce, help, script components, Java Web Start, disk images it
    // mounts and opens)...
    "pif", "msc", "msp", "settingcontent-ms", "application", "appref-ms", "chm", "wsc", "sct",
    "jnlp", "iso", "vhd", "vhdx",
    // ...and macOS (internet and file locations, configuration profiles).
    "inetloc", "fileloc", "webloc", "mobileconfig",
];

/// Whether opening `path` with the system's default app would run it (a
/// program, an installer, a script or a shortcut) rather than show it, by
/// extension, as an app bundle, or by the executable bit (macOS opens an
/// executable file in Terminal, which runs it). A transcript's "Open with
/// default app" asks first for these (LO-10).
pub fn opening_runs_code(path: &Path) -> bool {
    let by_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| RUNS_CODE.iter().any(|known| known.eq_ignore_ascii_case(ext)));
    if by_extension {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.is_file()
            && meta.permissions().mode() & 0o111 != 0
        {
            return true;
        }
    }
    false
}

/// Open `path` in `app`. A file's "file manager" reveals it there; the
/// default app is the system's own choice. `Err` carries a message for the
/// user.
pub fn open(app: OpenApp, path: &Path, cx: &App) -> Result<(), String> {
    let Some((_, launcher)) = installed_apps().iter().find(|(found, _)| *found == app) else {
        return Err(format!("{} isn’t installed", app.label()));
    };
    if app == OpenApp::FileManager && path.is_file() {
        cx.reveal_path(path);
        return Ok(());
    }
    let Some(mut command) = command_for(launcher, path)? else {
        cx.open_with_system(path);
        return Ok(());
    };
    match command.spawn() {
        // Reap the launcher (`open`, a CLI shim) once it exits.
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(err) => {
            tracing::warn!(error = %err, app = app.key(), "open in app failed");
            Err(format!("Couldn’t open {}", app.label()))
        }
    }
}

/// T13: open `path` on the computer `host` reaches, in an editor over SSH.
/// `crate::ssh_remote` checks the host and the path and builds the
/// arguments; nothing launches when either fails. `Err` carries a message
/// for the user.
pub fn open_remote(app: OpenApp, host: &str, path: &str) -> Result<(), String> {
    let Some(args) = crate::ssh_remote::remote_args(app, host, path) else {
        return Err(format!("Couldn’t open this checkout in {} over SSH", app.label()));
    };
    let Some((_, launcher)) = installed_apps().iter().find(|(found, _)| *found == app) else {
        return Err(format!("{} isn’t installed", app.label()));
    };
    let Some(cli) = editor_cli(app, launcher) else {
        return Err(format!("Couldn’t find {}’s command-line tool", app.label()));
    };
    let windows = cfg!(target_os = "windows");
    let Some((cli, args)) = launch_plan(
        &cli,
        args.into_iter().map(Into::into).collect(),
        windows,
        |path| path.is_file(),
    ) else {
        return Err(format!("Couldn’t open this checkout in {} over SSH", app.label()));
    };
    if shim_splits_path(&cli, path, windows) {
        return Err(format!(
            "Couldn’t open a checkout whose path has a space in {} over SSH from Windows",
            app.label()
        ));
    }
    let mut command = program_command(&cli);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(err) => {
            tracing::warn!(error = %err, app = app.key(), "open over SSH failed");
            Err(format!("Couldn’t open {}", app.label()))
        }
    }
}

/// Whether `cmd /C <shim> … <path>` would break apart on a Windows viewer:
/// with both the `.cmd`/`.bat` shim (VS Code's default install folder has a
/// space) and the path quoted, `cmd /C` strips the first and last quote and
/// runs the wrong program, silently. Such a path is refused instead.
fn shim_splits_path(cli: &Path, path: &str, windows: bool) -> bool {
    windows
        && path.contains(' ')
        && cli
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// The command-line tool that takes `--remote` (VS Code, Cursor) or an
/// `ssh://` address (Zed): the CLI found on `PATH`, or on macOS the one
/// inside the app bundle (`open -a` can't pass arguments to a running app).
fn editor_cli(app: OpenApp, launcher: &Launcher) -> Option<PathBuf> {
    match launcher {
        Launcher::Program(program) => Some(program.clone()),
        Launcher::Bundle(bundle) => bundle_cli(app, bundle),
        Launcher::System | Launcher::ProgramIn(_) => None,
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_cli(app: OpenApp, bundle: &Path) -> Option<PathBuf> {
    let candidates: &[&str] = match app {
        OpenApp::Cursor => &[
            "Contents/Resources/app/bin/cursor",
            "Contents/Resources/app/bin/code",
        ],
        OpenApp::VsCode => &[
            "Contents/Resources/app/bin/code",
            "Contents/Resources/app/bin/code-insiders",
        ],
        OpenApp::Zed => &["Contents/MacOS/cli"],
        _ => &[],
    };
    candidates
        .iter()
        .map(|candidate| bundle.join(candidate))
        .find(|path| path.is_file())
}

/// Resolve the installed apps' icons before the row that shows them is
/// built. The work happens once per process and is cached, so this is cheap
/// on every later render.
pub fn ensure_icons(_cx: &mut App) {
    #[cfg(not(test))]
    crate::open_app_icons::ensure_installed();
}

/// A menu row for `app`: its icon and name, checked when it is the current
/// default. The caller adds the click.
pub fn app_row(
    theme: &Theme,
    id: impl Into<SharedString>,
    app: OpenApp,
    label: impl Into<SharedString>,
    checked: bool,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let selector = id.to_string();
    crate::popover::menu_row(theme, false, id.clone())
        .id(id)
        .debug_selector(move || selector.clone())
        .child(app_icon(app, 16.0, theme))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .when(checked, |row| {
            row.child(
                icon(icons::CHECK)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for app in OpenApp::ALL {
            assert_eq!(OpenApp::from_key(app.key()), Some(app));
        }
        assert_eq!(OpenApp::from_key("emacs"), None);
    }

    #[test]
    fn the_file_manager_is_always_available() {
        assert!(
            installed_apps()
                .iter()
                .any(|(app, _)| *app == OpenApp::FileManager)
        );
    }

    #[test]
    fn files_offer_the_default_app_and_folders_a_terminal() {
        assert!(apps_for(OpenTarget::File).any(|app| app == OpenApp::DefaultApp));
        assert!(!apps_for(OpenTarget::File).any(|app| app == OpenApp::Terminal));
        assert!(!apps_for(OpenTarget::Folder).any(|app| app == OpenApp::DefaultApp));
    }

    #[test]
    fn preferred_app_falls_back_when_the_last_one_is_gone() {
        assert_eq!(preferred_app(Some("files")), OpenApp::FileManager);
        assert_ne!(preferred_app(Some("default")), OpenApp::DefaultApp);
        let first = installed_apps().first().map(|(app, _)| *app);
        assert_eq!(Some(preferred_app(Some("not-an-app"))), first);
        assert_eq!(Some(preferred_app(None)), first);
    }

    #[test]
    fn system_launcher_has_no_command() {
        assert!(command_for(&Launcher::System, Path::new("/tmp")).unwrap().is_none());
    }

    #[test]
    fn remote_opens_use_each_editors_own_cli() {
        let bundle = tempfile::tempdir().unwrap();
        let bin = bundle.path().join("Contents/Resources/app/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("code"), "").unwrap();
        // Cursor ships `cursor` and `code`; its own name wins.
        assert_eq!(bundle_cli(OpenApp::Cursor, bundle.path()), Some(bin.join("code")));
        std::fs::write(bin.join("cursor"), "").unwrap();
        assert_eq!(bundle_cli(OpenApp::Cursor, bundle.path()), Some(bin.join("cursor")));
        assert_eq!(bundle_cli(OpenApp::VsCode, bundle.path()), Some(bin.join("code")));
        assert_eq!(bundle_cli(OpenApp::Zed, bundle.path()), None);
        let macos = bundle.path().join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(macos.join("cli"), "").unwrap();
        assert_eq!(bundle_cli(OpenApp::Zed, bundle.path()), Some(macos.join("cli")));
        assert_eq!(bundle_cli(OpenApp::Terminal, bundle.path()), None);

        let program = PathBuf::from("/usr/bin/code");
        assert_eq!(
            editor_cli(OpenApp::VsCode, &Launcher::Program(program.clone())),
            Some(program)
        );
        assert_eq!(editor_cli(OpenApp::FileManager, &Launcher::System), None);
    }

    #[test]
    fn a_windows_cmd_shim_never_gets_a_path_with_a_space() {
        let shim = Path::new(r"C:\Program Files\Microsoft VS Code\bin\code.cmd");
        assert!(shim_splits_path(shim, "/Users/me/My Repo", true));
        assert!(shim_splits_path(Path::new("code.BAT"), "/a b", true));
        assert!(!shim_splits_path(shim, "/Users/me/repo", true));
        assert!(!shim_splits_path(Path::new("code.exe"), "/a b", true));
        assert!(!shim_splits_path(shim, "/a b", false), "not on macOS or Linux");
    }

    /// LO-7: a Windows `.cmd` shim is replaced by the editor's executable,
    /// so a file name like `x&calc.exe&.md` is one argv entry, never a
    /// command; with no executable found, such a name is refused.
    #[test]
    fn a_windows_shim_never_runs_a_file_name_through_cmd() {
        use std::ffi::OsString;
        let evil = vec![OsString::from("C:/repo/x&calc.exe&.md")];
        let code_shim = Path::new("C:/VS Code/bin/code.cmd");
        let code_exe = Path::new("C:/VS Code").join("Code.exe");
        let plan = launch_plan(code_shim, evil.clone(), true, |p| p == code_exe).unwrap();
        assert_eq!(plan, (code_exe.clone(), evil.clone()));

        let cursor_shim = Path::new("C:/Cursor/resources/app/bin/cursor.cmd");
        let cursor_exe = Path::new("C:/Cursor").join("Cursor.exe");
        let plan = launch_plan(cursor_shim, evil.clone(), true, |p| p == cursor_exe).unwrap();
        assert_eq!(plan.0, cursor_exe);

        // No executable beside the shim: refused with a special character,
        // the shim itself for an ordinary path.
        assert_eq!(launch_plan(code_shim, evil.clone(), true, |_| false), None);
        for name in ["a|b", "a^b", "%PATH%", "a!b", "a\"b", "a<b", "a>b"] {
            let arg = vec![OsString::from(name)];
            assert_eq!(launch_plan(code_shim, arg, true, |_| false), None, "{name}");
        }
        let plain = vec![OsString::from("C:/repo/notes.md")];
        assert_eq!(
            launch_plan(code_shim, plain.clone(), true, |_| false),
            Some((code_shim.to_path_buf(), plain.clone()))
        );
        // A real executable, and macOS/Linux, pass through unchanged.
        let exe = Path::new("C:/Zed/zed.exe");
        assert_eq!(launch_plan(exe, evil.clone(), true, |_| false).unwrap().0, exe);
        assert_eq!(launch_plan(code_shim, evil.clone(), false, |_| false).unwrap().0, code_shim);
    }

    #[test]
    fn programs_and_scripts_are_known_to_run() {
        for name in [
            "x.command", "Thing.app", "setup.EXE", "a.bat", "a.cmd", "run.sh", "a.ps1",
            "a.scpt", "a.jar", "a.vbs", "a.lnk", "a.pkg", "a.settingcontent-ms", "a.appref-ms",
            "a.jnlp", "disk.iso", "Site.webloc", "a.mobileconfig", "a.chm",
        ] {
            assert!(opening_runs_code(Path::new(name)), "{name}");
        }
        for name in ["notes.md", "image.png", "doc.pdf", "Cargo.toml", "README"] {
            assert!(!opening_runs_code(Path::new(name)), "{name}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let tool = dir.path().join("tool");
            std::fs::write(&tool, "#!/bin/sh\n").unwrap();
            assert!(!opening_runs_code(&tool));
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(opening_runs_code(&tool), "an executable file runs in Terminal");
        }
    }

    #[test]
    fn a_refused_host_never_reaches_a_launch() {
        let message = open_remote(OpenApp::VsCode, "-oProxyCommand=calc", "/repo").unwrap_err();
        assert!(message.starts_with("Couldn’t"), "{message}");
        assert!(open_remote(OpenApp::Terminal, "studio", "/repo").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundles_open_through_open_a() {
        let command = command_for(
            &Launcher::Bundle(PathBuf::from("/Applications/Zed.app")),
            Path::new("/tmp/repo"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(command.get_program(), "open");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["-a", "/Applications/Zed.app", "/tmp/repo"]);
    }
}
