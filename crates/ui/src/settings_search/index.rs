//! What Settings search knows: one [`Entry`] per settings row, plus the
//! registries the source test (`source_tests.rs`) checks the pages against.
//!
//! **Adding a settings row?** Add an entry to [`ENTRIES`] with the row's
//! exact title, under its page. `every_settings_row_is_indexed` fails with
//! the line to paste when a `widgets::row_title` has no entry.

use super::{Anchor, Entry, Shown};
use crate::settings::ShortcutId;
use crate::shell::SettingsSection as Page;

const fn row(
    page: Page,
    title: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> Entry {
    Entry {
        page,
        title,
        description,
        keywords,
        anchor: Anchor::Row,
        shown: Shown::Always,
    }
}

/// A group of rows, found by its section label rather than a row title.
const fn section(
    page: Page,
    title: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> Entry {
    Entry {
        anchor: Anchor::Section,
        ..row(page, title, description, keywords)
    }
}

const fn only(shown: Shown, entry: Entry) -> Entry {
    Entry { shown, ..entry }
}

/// Every hand-drawn settings row, by page, in page order.
#[rustfmt::skip]
pub const ENTRIES: &[Entry] = &[
    // General
    row(Page::General, "Send messages with", "Enter or the modifier and Enter sends a message.", &["send", "enter", "newline", "submit", "return"]),
    row(Page::General, "Compact mode", "Collapse thinking and tools.", &["density", "transcript", "condensed"]),
    row(Page::General, "Compact model picker", "A small card with an effort slider; the model list opens from it.", &["model", "effort", "reasoning"]),
    row(Page::General, "One-line session composer", "Shrink the composer in sessions until your draft wraps.", &["composer", "input", "compact"]),
    row(Page::General, "Ask before resuming a large idle session", "Before a message to a large Claude session that sat idle past its cache, offer to compact it or start a new session.", &["cache", "compact", "tokens", "idle"]),
    row(Page::General, "Suggest the next prompt", "After a reply, the empty composer shows what you might say next; Tab takes it.", &["prediction", "autocomplete", "suggestion", "tab", "follow-up"]),
    row(Page::General, "Stop agent with Escape", "When no dialog or menu is open.", &["esc", "interrupt", "cancel", "stop"]),
    row(Page::General, "Settle when the pull request merges", "Sessions move to Settled once they have nothing left open.", &["archive", "merged", "done", "pr"]),
    row(Page::General, "Settle idle sessions", "Untouched sessions move to Settled, unless pinned, snoozed or unread.", &["archive", "idle", "days", "inactive"]),
    row(Page::General, "Fix failing checks on new pull requests", "Ask the session to fix failing checks and push, up to 3 times.", &["ci", "checks", "auto fix", "pr", "github actions"]),
    row(Page::General, "Keep session details open", "In a narrow window, session details stay open over the conversation until you press their button again.", &["session card", "details", "pin", "toggle", "popover", "floating"]),
    row(Page::General, "Retry after provider errors", "A turn that fails because the provider is overloaded or the connection dropped is sent again, up to 3 times.", &["retry", "overloaded", "connection", "backoff", "error"]),
    row(Page::General, "Resume after usage limits", "A turn a plan limit stopped starts again when the limit resets.", &["rate limit", "quota", "plan", "retry"]),
    row(Page::General, "Restart without resuming", "Restart Halterio and leave cut-off turns, retries, scheduled messages, goals and automations waiting.", &["no resume", "unfinished work", "interrupted", "safe start", "copy", "waiting work"]),
    row(Page::General, "Let side chats report back to their parent", "Side chats can send their results to the session that started them.", &["subagent", "child", "parent"]),
    row(Page::General, "How deep side chats go", "How many levels of side chats agents may start.", &["depth", "nesting", "subagent"]),
    row(Page::General, "Side chats running at once", "How many side chats may run at the same time.", &["concurrency", "parallel", "limit", "subagent"]),
    row(Page::General, "When an agent can’t hold Read only", "Ask, or run with Full access, when a session’s agent can’t enforce Read only or Can edit here.", &["sandbox", "access level", "read only", "full access", "windows", "fallback"]),
    row(Page::General, "Keep a prompt library", "Prompts you send from this device, to search, star and use again.", &["prompt history", "prompts", "favorites", "starred", "recall"]),
    row(Page::General, "Clear prompt history", "Removes every prompt in the library except the starred ones.", &["prompt library", "delete", "history", "prompts"]),
    row(Page::General, "Open pull requests in", "Applies to PR badges and the Pull requests board.", &["pr", "github", "browser", "links"]),
    row(Page::General, "Session naming", "Name sessions with a small model or by their own agent.", &["title", "rename", "thread naming"]),
    row(Page::General, "Writing style", "How agents write commit messages and pull request descriptions.", &["commit message", "pr description", "tone"]),
    row(Page::General, "Follow pull request templates", "Fill in the repository’s template for pull request descriptions when it has one.", &["pr template", "description"]),
    row(Page::General, "Writer model", "The model that drafts commit messages and pull request descriptions.", &["commit message", "model"]),
    row(Page::General, "Credit Halterio in commits", "Agents’ commits add halterio[bot] as a co-author.", &["co-author", "attribution", "bot", "commit"]),
    row(Page::General, "Custom worktree location", "Choose a folder for new worktrees.", &["worktree", "folder", "directory", "git"]),
    row(Page::General, "Shell for new terminals", "The shell new terminals start on Windows devices.", &["terminal", "powershell", "cmd", "wsl", "bash"]),
    row(Page::General, "Copy on select", "Selecting text in a terminal copies it.", &["terminal", "clipboard", "copy", "selection"]),
    row(Page::General, "Keep this computer awake", "Holds off idle sleep, on battery too.", &["sleep", "caffeinate", "power", "battery", "awake"]),
    // Appearance
    section(Page::Appearance, "Color scheme", "Light, dark or follow the system.", &["dark mode", "light mode", "system", "theme", "appearance"]),
    row(Page::Appearance, "Light theme", "The theme used when the scheme is light.", &["theme", "colors"]),
    row(Page::Appearance, "Dark theme", "The theme used when the scheme is dark.", &["theme", "colors"]),
    row(Page::Appearance, "Theme library", "Add and update imported themes.", &["import", "themes", "vscode"]),
    row(Page::Appearance, "Accent color", "The color of buttons, highlights and selections.", &["color", "highlight", "tint"]),
    row(Page::Appearance, "Match wallpaper colors", "Use wallpaper colors for accents, highlights, and subtle surface tints.", &["wallpaper", "accent", "colors"]),
    row(Page::Appearance, "Glass", "See-through window surfaces.", &["transparency", "translucent", "blur", "vibrancy", "frost"]),
    row(Page::Appearance, "New session background", "An image, GIF or video behind the new session composer.", &["wallpaper", "background", "image", "video", "gif"]),
    row(Page::Appearance, "Wallpaper folder", "A folder of images; a shortcut picks a random one.", &["random", "shuffle", "wallpaper", "background"]),
    row(Page::Appearance, "Background effect", "An effect drawn over the new session background.", &["blur", "effect", "background"]),
    row(Page::Appearance, "Reduce motion", "Fewer and shorter animations.", &["animation", "accessibility", "motion"]),
    row(Page::Appearance, "Pause animations in background", "Hold animations still while Halterio isn’t the focused window.", &["animation", "battery", "cpu"]),
    row(Page::Appearance, "Interface font", "The font and size of the interface.", &["font", "size", "typeface", "text"]),
    row(Page::Appearance, "Terminal font", "The font and size of terminals.", &["font", "size", "monospace"]),
    row(Page::Appearance, "Code & diff font", "The font and size of code and diffs.", &["font", "size", "monospace", "code"]),
    row(Page::Appearance, "Render math", "Typeset LaTeX in messages. Off shows the source as code.", &["latex", "katex", "equations", "math"]),
    row(Page::Appearance, "Math font", "The font of typeset math.", &["latex", "font", "equations"]),
    row(Page::Appearance, "Math size", "Relative to the text around it.", &["latex", "size", "equations"]),
    row(Page::Appearance, "Conversation width", "Maximum width for messages and the composer.", &["width", "transcript", "layout", "column"]),
    // Notifications
    row(Page::Notifications, "Session sounds", "Play sounds for session events.", &["sound", "audio", "chime"]),
    row(Page::Notifications, "Task completed", "A sound when an agent finishes.", &["sound", "done", "finished"]),
    row(Page::Notifications, "Input required", "A sound when a session needs you.", &["sound", "question", "approval"]),
    row(Page::Notifications, "Errors and disconnections", "A sound when something goes wrong.", &["sound", "error", "failure"]),
    row(Page::Notifications, "Desktop notifications", "Banners when sessions finish or need you.", &["banner", "alert", "notify"]),
    row(Page::Notifications, "Agent updates", "Show a banner and a sidebar pill when monitored agent CLIs have updates.", &["update", "cli", "version"]),
    row(Page::Notifications, "Not for the session you’re viewing", "Skip a session that’s open in Halterio while Halterio is in front.", &["focus", "current session", "quiet"]),
    row(Page::Notifications, "Run a command", "When a notification fires, run a program with it as JSON on standard input.", &["script", "hook", "shell", "automation", "ntfy", "pushover"]),
    row(Page::Notifications, "Call a URL", "When a notification fires, post it as JSON to a URL.", &["webhook", "hook", "http", "slack", "discord", "ntfy"]),
    only(Shown::MacOs, row(Page::Notifications, "Working at the notch", "Show a small pill at the notch while agents work on this computer.", &["notch", "menu bar", "activity", "working", "spinner", "dynamic island"])),
    row(Page::Notifications, "Needs you count", "Show how many sessions need you on the app icon.", &["badge", "dock", "taskbar", "count"]),
    only(Shown::MacOs, row(Page::Notifications, "Bounce for questions", "Bounce the Dock icon once when a session asks you something.", &["dock", "bounce", "attention"])),
    // Voice
    row(Page::Voice, "Dictation", "Talk instead of typing in the composer.", &["voice", "speech", "transcribe", "speak"]),
    row(Page::Voice, "Microphone", "The microphone dictation listens to.", &["mic", "input", "audio"]),
    row(Page::Voice, "Click to start and stop", "Click the microphone once to start and again to transcribe, instead of holding it.", &["one click", "toggle", "hold", "push to talk", "dictation", "tap"]),
    row(Page::Voice, "Shortcut", "Hold to talk, release to transcribe.", &["key", "push to talk", "hotkey"]),
    row(Page::Voice, "Remove filler words", "Drop um, uh and hmm from dictated text.", &["filler", "um", "uh", "clean up", "dictation"]),
    row(Page::Voice, "Read answers aloud", "Read a finished answer with this computer’s voice.", &["read aloud", "speak", "text to speech", "tts", "voice"]),
    row(Page::Voice, "Read when an answer finishes", "Read the focused session’s answer when its turn ends.", &["read aloud", "auto", "speak", "tts"]),
    row(Page::Voice, "Reply by voice", "Start dictation when reading ends.", &["dictation", "answer", "speak", "hands free"]),
    row(Page::Voice, "Vocabulary", "Names and terms dictation should spell your way, everywhere or per project.", &["words", "spelling", "names", "terms", "replace", "dictation", "repository"]),
    row(Page::Voice, "Speech model", "The on-device model that transcribes your speech.", &["parakeet", "download", "transcription"]),
    row(Page::Voice, "Codex voice device", "Where Codex voice runs; audio stays on this device.", &["codex", "realtime", "voice"]),
    row(Page::Voice, "Codex voice style", "The voice Codex speaks with.", &["codex", "voice", "speaker"]),
    // Annotate
    row(Page::Annotate, "Annotate", "Record your screen, draw on it and talk; the session gets keyframes with your marks.", &["screen recording", "draw", "record"]),
    row(Page::Annotate, "Narration", "Transcribe what you say while recording.", &["voice", "dictation", "speech"]),
    row(Page::Annotate, "Shortcut", "Tap to start and stop; hold while recording to draw.", &["key", "hotkey"]),
    row(Page::Annotate, "Shift draws", "Hold ⇧ alone while recording to draw too.", &["shift", "draw"]),
    row(Page::Annotate, "Annotations folder", "Where annotations are saved.", &["folder", "storage", "files"]),
    row(Page::Annotate, "Keep", "How long screen samples and audio are kept.", &["storage", "delete", "privacy"]),
    // Providers
    row(Page::Harnesses, "Use $ for skills", "Type $ in the composer to pick a skill. Under each provider.", &["skills", "completion", "dollar"]),
    row(Page::Harnesses, "Separate / commands", "Keep skills out of the / menu. Under each provider.", &["slash", "commands", "skills", "completion"]),
    row(Page::Harnesses, "Update policy", "How the provider’s CLI is updated. Under each provider.", &["update", "auto update", "cli", "version"]),
    // Skills (IM37)
    section(Page::Skills, "Install a skill", "From a folder or a Git repository, once for every agent on the computer.", &["skills", "SKILL.md", "git", "agents skills", "add"]),
    section(Page::Skills, "Installed skills", "Every skill the agents see outside a project, and where it lives.", &["skills", "remove", "update", "global"]),
    // Devices
    row(Page::Devices, "Let agents start side chats on my other devices", "An agent can run side chats on your other devices and the computers you control.", &["mesh", "remote", "side chats"]),
    section(Page::Devices, "Updates", "Halterio and agent updates on every computer, and Update all.", &["update", "upgrade", "version", "agents"]),
    section(Page::Devices, "Mesh", "Which devices take work from agents on other devices.", &["side chats", "remote"]),
    only(Shown::Windows, section(Page::Devices, "WSL", "Run Halterio’s engine inside your WSL distros.", &["linux", "ubuntu", "distro", "subsystem"])),
    // Remote access
    row(Page::RemoteAccess, "Allow remote control", "Paired phones and computers can watch and steer sessions on this computer.", &["direct link", "remote", "phone", "control"]),
    row(Page::RemoteAccess, "Network", "Which networks paired devices can reach this computer on.", &["lan", "interface", "bind", "tailscale"]),
    row(Page::RemoteAccess, "Address", "An IP address of this computer.", &["ip", "bind"]),
    row(Page::RemoteAccess, "Port", "Changing it reconnects paired devices.", &["port", "network"]),
    row(Page::RemoteAccess, "Listening on", "Devices connect to these addresses.", &["address", "ip", "port"]),
    row(Page::RemoteAccess, "This computer’s key", "Compare this on the other device when you pair.", &["fingerprint", "security", "pairing"]),
    row(Page::RemoteAccess, "Pair a phone or computer", "Show a QR code to scan, or a code to type on another computer.", &["pair", "qr", "phone", "iphone", "android"]),
    row(Page::RemoteAccess, "Connect to another computer", "Control another computer from this one.", &["pair", "remote", "host", "control"]),
    section(Page::RemoteAccess, "Devices", "Devices that can control this computer, paired or signed in.", &["revoke", "phones", "paired", "account"]),
    row(Page::RemoteAccess, "Delete account", "Delete your Halterio account and everything synced with it.", &["remove", "close", "erase", "privacy", "data", "sign out"]),
    row(Page::RemoteAccess, "Allow older Halterio apps", "Run commands from Halterio apps that don’t sign them yet.", &["unsigned", "older apps", "signed commands", "security", "compatibility"]),
    // Cloud
    section(Page::Cloud, "Cloud provider", "The account your Cloud computers and sandboxes are made in, and who bills you for them.", &["connect", "api key", "sign in", "disconnect", "billing", "cost", "boat", "sprites", "fly.io", "freestyle", "railway", "daytona"]),
    row(Page::Cloud, "New Cloud computers", "Which cloud provider account new Cloud computers are made in.", &["default", "provider"]),
    row(Page::Cloud, "New sandboxes", "Which cloud provider account new sandboxes are made in.", &["default", "provider"]),
    row(Page::Cloud, "Another cloud provider", "Several can be connected at once.", &["connect", "api key"]),
    row(Page::Cloud, "Your own server", "Install Halterio on any Linux machine and pair it.", &["vps", "linux", "install", "pair", "self hosted", "ssh"]),
    row(Page::Cloud, "Cloud", "Your Cloud computer: start, stop and update it.", &["cloud computer", "vm", "machine"]),
    row(Page::Cloud, "GitHub", "Connect GitHub so Cloud machines can clone and push.", &["git", "repositories", "connect"]),
    row(Page::Cloud, "Repositories", "The repositories Cloud machines can use.", &["repo", "github"]),
    section(Page::Cloud, "Cloud computers", "Your Cloud computers and their sizes.", &["machines", "vm"]),
    section(Page::Cloud, "Sandboxes", "Short-lived Cloud machines a session’s agent builds and tests on.", &["sandbox", "build", "test", "machine"]),
    row(Page::Cloud, "What a sandbox is", "A short-lived machine an agent works on, and what’s running.", &["sandbox", "running"]),
    section(Page::Cloud, "How agents use Cloud", "As many machines as they need or at most your number, a warning, and when idle ones stop.", &["limit", "maximum", "warning", "cost", "bill", "sandbox"]),
    row(Page::Cloud, "Machines agents may run at once", "As many as they need, or at most your number.", &["limit", "maximum", "at most", "how many", "parallel", "sandboxes", "cost"]),
    row(Page::Cloud, "Warn me when many run", "A warning from this many Cloud machines on. It stops nothing.", &["warning", "machines", "cost", "bill"]),
    row(Page::Cloud, "Stop idle Cloud computers", "How long one may be idle, or never.", &["idle", "auto stop", "sleep", "minutes", "cost"]),
    row(Page::Cloud, "Stop idle sandboxes", "How long one may be idle, or never.", &["idle", "auto stop", "sleep", "minutes", "cost"]),
    row(Page::Cloud, "Delete stopped sandboxes", "How long a stopped one is kept, or for good.", &["delete", "keep", "days", "clean up"]),
    row(Page::Cloud, "Agents on this computer can use sandboxes", "Sessions on this computer run commands in sandboxes, in your cloud provider account.", &["sandbox", "local"]),
    // Projects
    row(Page::Projects, "Name", "The project’s name in the sidebar and session lists.", &["rename", "project name"]),
    row(Page::Projects, "Project icon", "The icon next to the project in the sidebar.", &["icon", "image", "logo"]),
    section(Page::Projects, "Accounts", "Which agent account each project uses.", &["account", "sign in", "provider"]),
    row(Page::Projects, "Copy files into new worktrees", "Files a .worktreeinclude names, such as .env, are copied into each new worktree.", &[".worktreeinclude", "env", "dotenv", "worktree", "environment"]),
    row(Page::Projects, "Project variables", "Environment variables for this project’s agents, terminals and Actions on this computer.", &["environment", "env", "variables", "secrets", "dotenv"]),
    // Files
    row(Page::Files, "Autosave", "Save edited files on their own.", &["save", "editor"]),
    row(Page::Files, "Autosave delay", "How long after an edit files save.", &["save", "delay", "editor"]),
    row(Page::Files, "Word wrap", "Wrap long lines in the editor.", &["wrap", "lines", "editor"]),
    row(Page::Files, "Show hidden and ignored files", "List dotfiles and gitignored files in the file tree.", &["dotfiles", "gitignore", "hidden"]),
    // Computer Use
    row(Page::ComputerUse, "Let agents use this computer", "Agents can see and use your apps, one action at a time.", &["computer use", "control", "desktop", "automation"]),
    only(Shown::Windows, row(Page::ComputerUse, "Hidden desktop", "Agents open apps on a desktop of their own that you don’t see.", &["background", "experimental", "invisible", "virtual desktop"])),
    row(Page::ComputerUse, "Clipboard and notifications", "Agents can read and change the clipboard, and read and answer notifications.", &["clipboard", "notifications", "privacy"]),
    only(Shown::MacOs, row(Page::ComputerUse, "Copied passwords", "Agents can also read a password you copied from a password manager.", &["password", "clipboard", "secrets"])),
    only(Shown::MacOs, section(Page::ComputerUse, "macOS permissions", "Screen Recording and Accessibility for Computer Use.", &["permission", "screen recording", "accessibility"])),
    // Connectors
    section(Page::Connectors, "Add a connector", "Slack, Sentry, Notion or any stdio MCP server, for every new session on this computer.", &["mcp", "server", "slack", "sentry", "notion", "token", "tools"]),
    // Integrations (the Halterio bot)
    row(Page::Integrations, "Linear", "Connect Linear, so an issue delegated to Halterio becomes a session.", &["linear", "connect", "delegate", "bot"]),
    row(Page::Integrations, "GitHub", "Link GitHub, so a mention of @halterio becomes a session.", &["github", "mention", "bot", "app"]),
    section(Page::Integrations, "Tasks run on", "The computer Linear and GitHub tasks start on.", &["cloud computer", "computer", "target"]),
    row(Page::Integrations, "Computer", "Pick the Cloud computer or one of your computers for new tasks.", &["cloud computer", "target", "where", "run on"]),
    row(Page::Integrations, "Take tasks from Linear and GitHub", "Tasks sent to this computer start sessions here.", &["bot", "tasks", "enable"]),
    row(Page::Integrations, "Confirm before running", "Each task waits for your approval first.", &["approve", "approval", "confirm", "phone"]),
    row(Page::Integrations, "Have another agent review the changes", "Codex reviews what Claude Code wrote, and the other way round.", &["review", "pull request", "codex", "claude", "cross review"]),
    row(Page::Integrations, "Permissions", "What sessions started by tasks may do on this computer.", &["read only", "can edit", "access", "sandbox", "preset"]),
    section(Page::Integrations, "Recent tasks", "Tasks from Linear and GitHub, with their sessions and pull requests.", &["history", "tasks", "pull request"]),
    // About
    section(Page::About, "Version", "This build of Halterio and its diagnostics.", &["version", "update", "diagnostics", "build"]),
    row(Page::About, "Report a problem", "Open a public issue on GitHub, or write to Halterio by email.", &["bug", "issue", "feedback", "support", "contact", "email", "github", "help"]),
    row(Page::About, "Restart to update when idle", "Once an update has downloaded, restart into it after 15 quiet minutes.", &["update", "auto update", "upgrade", "restart", "idle", "overnight"]),
    row(Page::About, "UI and engine", "How much CPU and memory Halterio uses now.", &["performance", "cpu", "memory", "ram"]),
    section(Page::About, "Release notes", "What changed in each release.", &["changelog", "whats new", "release"]),
];

/// Words that find a page beyond its name.
pub fn page_keywords(page: Page) -> &'static [&'static str] {
    match page {
        Page::General => &["composer", "sessions", "behavior", "preferences"],
        Page::Appearance => &[
            "theme",
            "look",
            "colors",
            "fonts",
            "dark mode",
            "light mode",
        ],
        Page::Notifications => &["sounds", "alerts", "badge", "notify"],
        Page::Voice => &["dictation", "speech", "microphone", "talk"],
        Page::Annotate => &["screen recording", "draw", "record"],
        Page::Shortcuts => &["keyboard", "keys", "keybindings", "hotkeys"],
        Page::Harnesses | Page::Agents => &[
            "agents",
            "harnesses",
            "claude",
            "codex",
            "cursor",
            "accounts",
            "sign in",
            "models",
            "cli",
        ],
        Page::Usage => &["limits", "quota", "plan", "tokens", "rate limit"],
        Page::Skills => &["skill", "SKILL.md", "agents skills", "install", "commands"],
        Page::Devices => &["computers", "phones", "mesh", "wsl"],
        Page::RemoteAccess => &["direct link", "pairing", "phone", "control"],
        Page::Cloud => &["cloud computer", "github", "vm", "billing"],
        Page::Projects => &["repository", "repo", "folders"],
        Page::Files => &["editor", "autosave"],
        Page::ComputerUse => &["control", "accessibility", "desktop"],
        Page::Connectors => &["mcp", "servers", "tools", "integrations"],
        Page::Integrations => &["linear", "github", "bot", "tasks", "mentions", "delegate"],
        Page::Customizations => &["agent changes", "ui", "customize"],
        Page::Archived => &["settled", "archive", "archived"],
        Page::RecentlyDeleted => &["trash", "deleted", "restore", "bin"],
        Page::Storage => &["disk", "space", "worktrees", "clean up", "size", "journals", "uploads"],
        Page::About => &[
            "version",
            "diagnostics",
            "performance",
            "release notes",
            "update",
        ],
    }
}

/// Shortcuts drawn on other pages (Settings → Voice).
fn shortcut_elsewhere(id: ShortcutId) -> bool {
    matches!(id, ShortcutId::ToggleDictation)
}

/// One entry per row of Settings → Shortcuts.
pub fn shortcut_entries() -> impl Iterator<Item = Entry> {
    ShortcutId::ALL
        .into_iter()
        .filter(|id| !shortcut_elsewhere(*id))
        .map(|id| {
            row(
                Page::Shortcuts,
                id.label(),
                "Keyboard shortcut.",
                &["shortcut", "key", "binding", "hotkey"],
            )
        })
}

// ---- What the source test checks the pages against ----

/// Where a source file's settings rows are drawn.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    Page(Page),
    /// Draws rows with `widgets::row_title` outside Settings.
    NotSettings,
}

/// Every file under `crates/ui/src` that calls `row_title(`, by path from
/// `src/`. A Settings page composed of several files lists each of them.
#[cfg_attr(not(test), allow(dead_code))]
#[rustfmt::skip]
pub(super) const SOURCES: &[(&str, Source)] = &[
    ("settings/about.rs", Source::Page(Page::About)),
    ("settings/update_when_idle.rs", Source::Page(Page::About)),
    ("whats_new/release_notes.rs", Source::Page(Page::About)),
    ("settings/accounts.rs", Source::Page(Page::Harnesses)),
    ("settings/harnesses.rs", Source::Page(Page::Harnesses)),
    ("settings/completion.rs", Source::Page(Page::Harnesses)),
    ("settings/appearance.rs", Source::Page(Page::Appearance)),
    ("settings/cloud.rs", Source::Page(Page::Cloud)),
    ("settings/cloud/agent_use.rs", Source::Page(Page::Cloud)),
    ("settings/cloud/provider.rs", Source::Page(Page::Cloud)),
    ("settings/cloud/sandboxes.rs", Source::Page(Page::Cloud)),
    ("settings/computer_use.rs", Source::Page(Page::ComputerUse)),
    ("settings/connectors.rs", Source::Page(Page::Connectors)),
    ("settings/integrations.rs", Source::Page(Page::Integrations)),
    ("settings/customizations.rs", Source::Page(Page::Customizations)),
    ("settings/devices.rs", Source::Page(Page::Devices)),
    ("settings/wsl.rs", Source::Page(Page::Devices)),
    ("settings/device_updates.rs", Source::Page(Page::Devices)),
    ("settings/files.rs", Source::Page(Page::Files)),
    ("settings/notifications.rs", Source::Page(Page::Notifications)),
    ("settings/notify_hook.rs", Source::Page(Page::Notifications)),
    ("settings/projects.rs", Source::Page(Page::Projects)),
    ("settings/projects/accounts.rs", Source::Page(Page::Projects)),
    ("settings/projects/environment.rs", Source::Page(Page::Projects)),
    ("settings/projects/list.rs", Source::Page(Page::Projects)),
    ("settings/remote_access.rs", Source::Page(Page::RemoteAccess)),
    ("settings/remote_access/hosts.rs", Source::Page(Page::RemoteAccess)),
    ("settings/remote_access/account_lock.rs", Source::Page(Page::RemoteAccess)),
    ("settings/remote_access/delete_account.rs", Source::Page(Page::RemoteAccess)),
    ("settings/usage.rs", Source::Page(Page::Usage)),
    ("settings/skills.rs", Source::Page(Page::Skills)),
    // Settings → General: the shortcuts page draws it, with these cards.
    ("settings/shortcuts.rs", Source::Page(Page::General)),
    ("idle_resume.rs", Source::Page(Page::General)),
    ("settings/session_settling.rs", Source::Page(Page::General)),
    ("settings/limit_resume.rs", Source::Page(Page::General)),
    ("settings/side_chats.rs", Source::Page(Page::General)),
    ("prompt_library/settings_card.rs", Source::Page(Page::General)),
    ("settings/thread_naming.rs", Source::Page(Page::General)),
    ("settings/commit_writing.rs", Source::Page(Page::General)),
    ("settings/worktrees.rs", Source::Page(Page::General)),
    ("settings/terminal_shell.rs", Source::Page(Page::General)),
    ("settings/keep_awake.rs", Source::Page(Page::General)),
    ("settings/turn_retry.rs", Source::Page(Page::General)),
    ("settings/unfinished_work.rs", Source::Page(Page::General)),
    ("settings/prompt_suggestions.rs", Source::Page(Page::General)),
    ("terminal/panel/copy_on_select.rs", Source::Page(Page::General)),
    ("dictation/model.rs", Source::Page(Page::Voice)),
    ("dictation/vocabulary.rs", Source::Page(Page::Voice)),
    ("read_aloud/settings_card.rs", Source::Page(Page::Voice)),
    ("annotate/page.rs", Source::Page(Page::Annotate)),
    ("automations/editor.rs", Source::NotSettings),
    ("automations/editor/webhook.rs", Source::NotSettings),
    ("automations/mod.rs", Source::NotSettings),
    ("cloud_sandbox/page.rs", Source::NotSettings),
    ("automations/overview.rs", Source::NotSettings),
    ("automations/webhook_calls.rs", Source::NotSettings),
    ("customizations/approval.rs", Source::NotSettings),
    ("onboarding.rs", Source::NotSettings),
    ("pull_request_detail.rs", Source::NotSettings),
    ("pull_request_handoff.rs", Source::NotSettings),
    ("pull_request_merge.rs", Source::NotSettings),
    ("pull_request_skeleton.rs", Source::NotSettings),
    ("shell.rs", Source::NotSettings),
    ("shell/session_lanes.rs", Source::NotSettings),
];

/// Where the titles of a `row_title` whose argument isn't a string literal
/// (or a `const`) come from.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(super) enum Titles {
    /// A helper (fn or closure) named `callee` passes its argument number
    /// `arg` (from 0) as the title: each string literal in that argument of
    /// each call in the same file is a row title.
    Calls { callee: &'static str, arg: usize },
    /// Rows drawn from an array of tuples in the same fn: field `field` of
    /// each tuple is the title.
    Tuples { field: usize },
    /// A fixed set of titles from an enum or an `if`.
    Listed(&'static [&'static str]),
    /// The Shortcuts page: one row per [`shortcut_entries`].
    Shortcuts,
    /// Names from data (devices, accounts, themes): no fixed rows.
    Data,
}

/// Each non-literal `row_title` call in a page's files: (file, enclosing
/// fn, the argument as written with its whitespace collapsed).
#[cfg_attr(not(test), allow(dead_code))]
#[rustfmt::skip]
pub(super) const DYNAMIC_ROWS: &[(&str, &str, &str, Titles)] = &[
    ("settings/about.rs", "render", "widgets::halterio_version(env!(\"CARGO_PKG_VERSION\"))", Titles::Data),
    ("settings/about.rs", "process_row", "row.label.clone()", Titles::Data),
    ("settings/remote_access/account_lock.rs", "device_heading", "title", Titles::Data),
    ("whats_new/release_notes.rs", "render", "label", Titles::Data),
    ("settings/accounts.rs", "render_account_row", "email.clone()", Titles::Data),
    ("settings/harnesses.rs", "rows", "descriptor.name.clone()", Titles::Data),
    ("settings/completion.rs", "render_completion_for", "label", Titles::Tuples { field: 1 }),
    ("settings/appearance.rs", "render_library_entry", "&entry.name", Titles::Data),
    ("settings/appearance.rs", "render", "label", Titles::Listed(&["Light theme", "Dark theme"])),
    ("settings/appearance.rs", "render", "kind.label()", Titles::Listed(&["Interface font", "Terminal font", "Code & diff font"])),
    ("settings/cloud.rs", "noted_row", "title.to_string()", Titles::Calls { callee: "row", arg: 3 }),
    ("settings/cloud/agent_use.rs", "setting_row", "title", Titles::Calls { callee: "setting_row", arg: 2 }),
    ("settings/cloud/sandboxes.rs", "sandbox_switch", "title", Titles::Calls { callee: "sandbox_switch", arg: 1 }),
    ("settings/commit_writing.rs", "row", "title.to_owned()", Titles::Calls { callee: "row", arg: 2 }),
    ("read_aloud/settings_card.rs", "row", "title", Titles::Calls { callee: "row", arg: 2 }),
    ("settings/computer_use.rs", "render_permission", "title", Titles::Data),
    ("settings/computer_use.rs", "render", "status", Titles::Data),
    ("settings/connectors.rs", "render_row", "label", Titles::Data),
    ("settings/connectors.rs", "render_add", "name", Titles::Data),
    ("settings/integrations.rs", "row_text", "title.to_string()", Titles::Calls { callee: "row_text", arg: 1 }),
    ("settings/integrations.rs", "render_task", "title", Titles::Data),
    ("settings/customizations.rs", "render_item", "item.name.clone()", Titles::Data),
    ("settings/skills.rs", "render_skill", "skill.name.clone()", Titles::Data),
    ("settings/devices.rs", "render_mesh", "title", Titles::Calls { callee: "text", arg: 0 }),
    ("settings/devices.rs", "render", "device.name.clone()", Titles::Data),
    ("settings/wsl.rs", "render_row", "title", Titles::Data),
    ("settings/device_updates.rs", "render_row", "row.name.clone()", Titles::Data),
    ("settings/notifications.rs", "render", "title", Titles::Calls { callee: "described_row", arg: 0 }),
    ("settings/projects/accounts.rs", "render_accounts", "title", Titles::Data),
    ("settings/projects/list.rs", "render_row", "row.name.clone()", Titles::Data),
    ("settings/projects/list.rs", "render_list", "title", Titles::Data),
    ("settings/remote_access.rs", "row_text", "title", Titles::Calls { callee: "row_text", arg: 1 }),
    ("settings/remote_access.rs", "render_scope_list", "crate::remote_access::scope_label(scope)", Titles::Data),
    ("settings/remote_access.rs", "render_approval", "format!(\"{} wants to pair\", pending.name)", Titles::Data),
    ("settings/remote_access.rs", "render_devices", "device.name.clone()", Titles::Data),
    ("settings/remote_access/hosts.rs", "render_host_row", "host.name.clone()", Titles::Data),
    ("settings/remote_access/account_lock.rs", "render_request", "al::join_title(device)", Titles::Data),
    ("settings/remote_access/hosts.rs", "render_connect", "format!(\"Waiting for {address} to approve\\u{2026}\")", Titles::Data),
    ("settings/shortcuts.rs", "render_row", "id.label()", Titles::Shortcuts),
    ("settings/side_chats.rs", "row", "title", Titles::Calls { callee: "row", arg: 1 }),
    ("prompt_library/settings_card.rs", "text", "title", Titles::Calls { callee: "text", arg: 1 }),
    ("settings/usage.rs", "render_account", "format!(\"{} · {identity}\", provider_name(account.harness))", Titles::Data),
    ("annotate/page.rs", "text_column", "SharedString::from(title.to_owned())", Titles::Calls { callee: "text_column", arg: 1 }),
    ("annotate/page.rs", "render", "title", Titles::Tuples { field: 0 }),
];

/// Literal row titles that aren't settings: steps of a flow, empty states,
/// status lines. (file, title, why).
#[cfg_attr(not(test), allow(dead_code))]
#[rustfmt::skip]
pub(super) const NOT_SETTINGS: &[(&str, &str, &str)] = &[
    ("settings/projects/environment.rs", "Variables and worktree files", "shown in their place when the project has no checkout here"),
    ("settings/remote_access.rs", "Scan with Halterio on your phone", "a step of pairing"),
    ("settings/remote_access.rs", "The other device shows the same key for this computer", "a step of pairing"),
    ("settings/cloud.rs", "Enter this code on GitHub", "a step of connecting GitHub"),
    ("settings/cloud/sandboxes.rs", "Agents on {name} can use sandboxes", "one per Cloud computer, named by it; found by the Sandboxes section"),
    ("annotate/page.rs", "Shortcut unavailable", "a warning in place of the shortcut row"),
    ("annotate/page.rs", "Start", "a How it works step"),
    ("annotate/page.rs", "Draw", "a How it works step"),
    ("annotate/page.rs", "Stop", "a How it works step"),
    ("annotate/page.rs", "Send", "a How it works step"),
];
