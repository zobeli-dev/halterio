//! `/design-canvas <what to design>`: have the agent design something as a
//! self-contained HTML file under `designs/` (docs/design/design-canvas.md
//! §2). Submitting sends the task with instructions for the design workflow
//! and opens the chat's Design surface, where the result shows up and
//! updates live. The agent sees the rewritten prompt; nothing is hidden.

use halterio_proto::invocation::{Invocation, invocation_links};

pub const NAME: &str = "design-canvas";
pub const DESCRIPTION: &str =
    "Halterio: have the agent design this as HTML in designs/ (opens the Design pane)";
pub const INPUT_HINT: &str = "what to design";
pub const MISSING_TASK: &str =
    "Say what to design after /design-canvas, for example: /design-canvas a pricing page with three plans";

/// Where the Design preview runs.
pub fn offered() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux", windows))
}

/// The task after a leading `/design-canvas` (typed, or inserted from the menu as
/// an invocation link). `None` when the draft is something else; `Some("")`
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
    format!(
        "Design this as HTML: {task}\n\n\
         Work in `designs/` in this checkout:\n\
         1. Read `designs/design-system.md` first. If it doesn't exist, write it from the \
         codebase (the project's colours, type, spacing, radii and components) so the design \
         matches the product.\n\
         2. Create or update one self-contained HTML file under `designs/` (for example \
         `designs/<short-name>.html`): CSS in a `<style>` block, any assets under `designs/` \
         (for example `designs/assets/`) by relative path, web fonts and libraries over https.\n\
         3. Declare the main spacing, radius and colour values as CSS custom properties in a \
         `:root` rule with `@tweak` comments, so I can adjust them with sliders: \
         `--gap: 24px; /* @tweak 0 64 4 */`, `--accent: #6d5efc; /* @tweak color */`.\n\
         4. Show it with `design_open`, then check it with `design_screenshot` (also at \
         `viewport: \"mobile\"`) and `design_console`, and fix what's off before you reply."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_recognized_typed_or_inserted() {
        assert_eq!(task("/design-canvas a pricing page"), Some("a pricing page"));
        assert_eq!(
            task("/design-canvas   \n an onboarding flow  "),
            Some("an onboarding flow")
        );
        assert_eq!(task("/design-canvas"), Some(""));
        let inserted = format!(
            "{} a settings screen",
            Invocation::Command { name: NAME.into() }.link()
        );
        assert_eq!(task(&inserted), Some("a settings screen"));
    }

    #[test]
    fn other_drafts_are_left_alone() {
        for text in [
            // Claude Code's own `/design` (Claude Design consent) is not ours.
            "/design consent",
            "/design",
            "/design-canvasx",
            "/design-system",
            " /design-canvas indented is literal",
            "please /design-canvas later",
            "/computer-use x",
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
    fn the_prompt_keeps_the_task_and_names_the_workflow() {
        let prompt = prompt("a pricing page");
        assert!(prompt.starts_with("Design this as HTML: a pricing page"));
        for needle in [
            "`designs/design-system.md`",
            "@tweak",
            "`design_open`",
            "`design_screenshot`",
            "`design_console`",
        ] {
            assert!(prompt.contains(needle), "{needle}: {prompt}");
        }
    }
}
