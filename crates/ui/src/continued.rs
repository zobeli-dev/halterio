//! How a session that goes on on another computer, and that computer, are
//! named (DAN-130, docs/design/continue-on-another-computer.md).

use crate::rail::truncate_preview;

/// Longest a title is in a line or a dialog.
const TITLE_CHARS: usize = 60;
/// Longest a computer's name is.
const NAME_CHARS: usize = 40;

/// A session's title on one line, clipped; a session without one is new.
pub(crate) fn title_or_new(title: &str) -> String {
    match truncate_preview(title, TITLE_CHARS) {
        title if title.is_empty() => "New session".into(),
        title => title,
    }
}

/// A computer's name on one line, clipped.
pub(crate) fn computer_or_another(name: &str) -> String {
    match truncate_preview(name, NAME_CHARS) {
        name if name.is_empty() => "another computer".into(),
        name => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_one_line_and_never_empty() {
        assert_eq!(title_or_new("  "), "New session");
        assert_eq!(title_or_new("a\nb"), "a b");
        assert_eq!(title_or_new(&"x".repeat(200)).chars().count(), 60);
        assert_eq!(computer_or_another(""), "another computer");
    }
}
