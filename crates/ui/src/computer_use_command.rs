//! `/computer-use <task>`: have the agent do something on this computer's
//! screen. Submitting turns Computer Use on (typing the command is the user's
//! go-ahead, like flipping Settings → Computer Use) and sends the task with an
//! instruction to use the Computer Use tools. The agent sees the rewritten
//! prompt; nothing about it is hidden.

use halterio_proto::invocation::{Invocation, invocation_links};

pub const NAME: &str = "computer-use";
pub const DESCRIPTION: &str =
    "Halterio: have the agent do this on your screen (turns Computer Use on)";
pub const INPUT_HINT: &str = "what to do on your screen";
#[cfg(target_os = "macos")]
pub const MISSING_TASK: &str =
    "Say what to do after /computer-use, for example: /computer-use open TextEdit and type hello";
#[cfg(windows)]
pub const MISSING_TASK: &str =
    "Say what to do after /computer-use, for example: /computer-use open Notepad and type hello";
#[cfg(not(any(windows, target_os = "macos")))]
pub const MISSING_TASK: &str =
    "Say what to do after /computer-use, for example: /computer-use open Files and go to Downloads";

/// Computer Use runs on Windows, macOS and Linux (there, only the `desktop` tool).
pub fn offered() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

/// The task after a leading `/computer-use` (typed, or inserted from the menu
/// as an invocation link). `None` when the draft is something else; `Some("")`
/// when the command has no task yet.
pub fn task(text: &str) -> Option<&str> {
    let rest = if let Some(rest) = text.strip_prefix('/') {
        let rest = rest.strip_prefix(NAME)?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        rest
    } else {
        let (range, invocation) = invocation_links(text).into_iter().next()?;
        match invocation {
            Invocation::Command { name } if range.start == 0 && name == NAME => &text[range.end..],
            _ => return None,
        }
    };
    Some(rest.trim())
}

/// The prompt the agent receives.
pub fn prompt(task: &str) -> String {
    if cfg!(not(any(windows, target_os = "macos"))) {
        return format!(
            "Use Computer Use to do this on my computer: {task}\n\nWork in the apps in the \
             background with the `desktop` tool: `list-apps`, then `snapshot` an app and act on \
             its refs, so I can keep using my computer."
        );
    }
    if cfg!(target_os = "macos") {
        return format!(
            "Use Computer Use to do this on my Mac: {task}\n\nWork in the apps in the \
             background with the `desktop` tool: `list-apps`, then `snapshot` an app and act on \
             its refs, so I can keep using my Mac and watch in the side pane. If it says \
             agent-desktop isn't installed, use the app tools (`list_apps`, `get_app_state`, \
             `click`, `type_text`, `press_key`, `set_value`, `scroll`). Take over my pointer only \
             for a step the background commands can't do."
        );
    }
    // The app tools come first on Windows: they alone reach canvases, context
    // menus and drags in the background.
    let computer = "PC";
    format!(
        "Use Computer Use to do this on my {computer}: {task}\n\nWork in the apps in the \
         background with the app tools (`list_apps`, `get_app_state`, `click`, `drag`, \
         `type_text`, `press_key`, `set_value`, `scroll`), so I can keep using my {computer}. \
         Choose the way that fits each step yourself. Use the whole-screen tools (`screenshot`, \
         `computer_action`) only for a step the app tools say needs the app in front."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_recognized_typed_or_inserted() {
        assert_eq!(task("/computer-use open Notepad"), Some("open Notepad"));
        assert_eq!(task("/computer-use   \n type hi  "), Some("type hi"));
        assert_eq!(task("/computer-use"), Some(""));
        let inserted = format!(
            "{} open the Save dialog",
            Invocation::Command { name: NAME.into() }.link()
        );
        assert_eq!(task(&inserted), Some("open the Save dialog"));
    }

    #[test]
    fn other_drafts_are_left_alone() {
        for text in [
            "/computer-user x",
            "/computer-usefoo",
            " /computer-use indented is literal",
            "please /computer-use later",
            "/model",
            "",
        ] {
            assert_eq!(task(text), None, "{text:?}");
        }
        let other = format!(
            "{} x",
            Invocation::Command {
                name: "model".into()
            }
            .link()
        );
        assert_eq!(task(&other), None);
    }

    #[test]
    fn the_prompt_names_the_tools_and_keeps_the_task() {
        let prompt = prompt("open Notepad");
        assert!(prompt.contains("open Notepad"));
        if cfg!(windows) {
            assert!(prompt.contains("`screenshot`") && prompt.contains("`computer_action`"));
            assert!(prompt.contains("`get_app_state`"), "{prompt}");
        } else {
            assert!(prompt.contains("`desktop`"), "{prompt}");
        }
        if cfg!(target_os = "macos") {
            assert!(prompt.contains("`get_app_state`"), "{prompt}");
        }
    }
}
