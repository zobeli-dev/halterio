//! Apps Computer Use never sends input to, whatever the agent was asked.
//!
//! Before an action's input is sent, the platform names the app that would
//! receive it ([`super::Desktop::target`]): the app whose window is under a
//! click, drag or scroll, or the focused app for typing and keys. These apps
//! are refused:
//!
//! - Halterio itself, so an agent cannot approve its own requests, answer its
//!   own questions or change its own settings.
//! - Terminals, which would run commands outside the agent's own sandbox and
//!   approvals.
//! - Password managers and system authentication prompts.
//!
//! Looking is never refused: a screenshot shows whatever is on screen.

/// The app that would receive an action's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetApp {
    pub name: String,
    /// The macOS bundle identifier when the app has one; on Windows the
    /// executable's file name (`WindowsTerminal.exe`).
    pub id: Option<String>,
    /// The process is Halterio (this or any other installation).
    pub own: bool,
}

/// macOS bundle identifiers, Windows executables and Linux process names,
/// matched ignoring case.
const TERMINALS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp",
    "dev.warp.Warp-Stable",
    "dev.warp.Warp-Preview",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "com.mitchellh.ghostty",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
    "org.tabby",
    "WindowsTerminal.exe",
    "OpenConsole.exe",
    "conhost.exe",
    "cmd.exe",
    "powershell.exe",
    "powershell_ise.exe",
    "pwsh.exe",
    "bash.exe",
    "wsl.exe",
    "mintty.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "Hyper.exe",
    "Tabby.exe",
    "ConEmu.exe",
    "ConEmu64.exe",
    "warp.exe",
    "putty.exe",
    "MobaXterm.exe",
    "gnome-terminal-server",
    "gnome-terminal",
    "org.gnome.Terminal",
    "kgx",
    "org.gnome.Console",
    "ptyxis",
    "org.gnome.Ptyxis",
    "konsole",
    "org.kde.konsole",
    "xterm",
    "uxterm",
    "rxvt",
    "urxvt",
    "xfce4-terminal",
    "mate-terminal",
    "lxterminal",
    "qterminal",
    "tilix",
    "terminator",
    "kitty",
    "alacritty",
    "wezterm-gui",
    "foot",
    "ghostty",
    "blackbox",
];

const PASSWORD_MANAGERS: &[&str] = &[
    "com.apple.Passwords",
    "com.apple.keychainaccess",
    "com.1password.1password",
    "com.agilebits.onepassword7",
    "com.bitwarden.desktop",
    "org.keepassxc.keepassxc",
    "com.lastpass.lastpassmacdesktop",
    "1Password.exe",
    "Bitwarden.exe",
    "KeePass.exe",
    "KeePassXC.exe",
    "1password",
    "bitwarden",
    "keepassxc",
    "seahorse",
    "org.gnome.seahorse.Application",
    "kwalletmanager5",
    "kwalletmanager6",
];

/// The system's password, Touch ID, Windows Hello and consent prompts.
const AUTHENTICATION: &[&str] = &[
    "com.apple.SecurityAgent",
    "com.apple.LocalAuthentication.UIAgent",
    "com.apple.UserNotificationCenter",
    "com.apple.universalaccessAuthWarn",
    // UAC when it is not on the secure desktop, Windows Security credential
    // prompts, and the sign-in and lock screens.
    "consent.exe",
    "CredentialUIBroker.exe",
    "LogonUI.exe",
    "LockApp.exe",
    // Polkit agents and the keyring and pinentry prompts.
    "polkit-gnome-authentication-agent-1",
    "polkit-kde-authentication-agent-1",
    "lxpolkit",
    "gcr-prompter",
    "pinentry-gnome3",
    "pinentry-gtk-2",
    "pinentry-qt",
];

/// The same prompts by process name, for windows whose owner has no bundle.
const AUTHENTICATION_PROCESSES: &[&str] = &[
    "SecurityAgent",
    "coreautha",
    "UserNotificationCenter",
    "universalAccessAuthWarn",
];

fn listed(list: &[&str], id: &str) -> bool {
    list.iter().any(|listed| listed.eq_ignore_ascii_case(id))
}

/// Why `app` may not receive input, or `None` when it may.
pub fn refusal(app: &TargetApp) -> Option<&'static str> {
    if app.own {
        return Some(
            "agents may not operate Halterio itself, so they cannot approve their own requests \
             or change its settings",
        );
    }
    let id = app.id.as_deref().unwrap_or_default();
    if listed(TERMINALS, id) {
        return Some("a terminal would run commands outside the agent's sandbox and approvals");
    }
    if listed(PASSWORD_MANAGERS, id) {
        return Some("it holds the user's passwords");
    }
    if listed(AUTHENTICATION, id) || AUTHENTICATION_PROCESSES.contains(&app.name.as_str()) {
        return Some("it is a system authentication or permission prompt");
    }
    None
}
