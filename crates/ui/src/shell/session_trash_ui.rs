//! The sidebar's side of Recently deleted (docs/design/inbox.md, "Trash"):
//! Delete moves a session there (`Shell::trash_chats` in `sidebar_undo.rs`,
//! with the toast's Undo), and Settings → Recently deleted lists it
//! (`crate::settings::recently_deleted`).

/// The Delete session dialog's text.
pub(super) fn delete_dialog_body(title: &str, on_cloud: bool) -> String {
    let machine = if on_cloud {
        " Its Cloud machine sleeps until then."
    } else {
        ""
    };
    format!(
        "\u{201C}{title}\u{201D} moves to Recently deleted in Settings. You can restore it \
         there for 30 days, then it\u{2019}s removed for good.{machine}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_says_where_the_session_goes() {
        let body = delete_dialog_body("Fix the build", false);
        assert!(body.starts_with("\u{201C}Fix the build\u{201D} moves to Recently deleted"));
        assert!(!body.contains("Cloud"));
        assert!(delete_dialog_body("x", true).ends_with("Its Cloud machine sleeps until then."));
    }
}
