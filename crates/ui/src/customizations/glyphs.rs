//! `ui.icon`: the glyphs of the customization API, by their stable names
//! ([`halterio_customize::api::ICONS`]), and what Halterio draws each with
//! today. The names are the contract; the files behind them can change with
//! Halterio's look, and a customization never names a file.

use crate::icons;

/// The asset `name` draws with, if it's a glyph of the API.
pub fn path(name: &str) -> Option<&'static str> {
    Some(match name {
        "archive" => icons::ARCHIVE_MINIMALISTIC,
        "arrow-down" => icons::ARROW_DOWN,
        "arrow-left" => icons::ARROW_LEFT,
        "arrow-right" => icons::ARROW_RIGHT,
        "arrow-up" => icons::ARROW_UP,
        "bell" => icons::BELL,
        "bolt" => icons::FAST_TIER,
        "bot" => icons::BOT,
        "branch" => icons::GIT_BRANCH,
        "calendar" => icons::CALENDAR,
        "chat" => icons::CHAT_ROUND_LINE,
        "check" => icons::CHECK,
        "chevron-down" => icons::ALT_ARROW_DOWN,
        "chevron-left" => icons::ALT_ARROW_LEFT,
        "chevron-right" => icons::ALT_ARROW_RIGHT,
        "chevron-up" => icons::ALT_ARROW_UP,
        "clock" => icons::CLOCK_CIRCLE,
        "close" => icons::CLOSE,
        "cloud" => icons::CLOUD,
        "copy" => icons::COPY,
        "download" => icons::DOWNLOAD,
        "error" => icons::CLOSE_CIRCLE,
        "eye" => icons::EYE,
        "file" => icons::DOCUMENT,
        "folder" => icons::FOLDER,
        "github" => icons::GITHUB_MARK,
        "globe" => icons::GLOBAL,
        "halterio" => icons::HALTERIO_LOGO,
        "home" => icons::HOME,
        "info" => icons::INFO_CIRCLE,
        "key" => icons::KEY_MINIMALISTIC,
        "laptop" => icons::LAPTOP,
        "list" => icons::LIST,
        "minus" => icons::MINUS,
        "moon" => icons::MOON,
        "paperclip" => icons::PAPERCLIP,
        "pen" => icons::PEN,
        "phone" => icons::SMARTPHONE,
        "pin" => icons::PIN,
        "play" => icons::ACTION_PLAY,
        "plus" => icons::PLUS,
        "pull-request" => icons::PULL_REQUEST,
        "refresh" => icons::REFRESH,
        "search" => icons::MAGNIFER,
        "settings" => icons::SETTINGS,
        "star" => icons::STAR,
        "stop" => icons::STOP,
        "sun" => icons::SUN,
        "tag" => icons::TAG,
        "target" => icons::GOAL_TARGET,
        "terminal" => icons::TERMINAL,
        "trash" => icons::TRASH_BIN_MINIMALISTIC,
        "warning" => icons::DANGER_TRIANGLE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every glyph the API names is one this app draws: a customization
    /// that asks for "branch" never gets an empty box after an update.
    #[test]
    fn every_glyph_of_the_api_is_drawn() {
        for name in halterio_customize::api::ICONS {
            assert!(path(name).is_some(), "ui.icon {{ \"{name}\" }} has no glyph");
        }
        assert!(path("no-such-glyph").is_none());
    }
}
