//! Embedded icon assets + the gpui [`AssetSource`] that serves them.
//!
//! - The interface glyphs are IBM's **Carbon** icons (`@carbon/icons` 11.92.0,
//!   Apache-2.0): the 16 px drawings where Carbon has one, else the 32 px ones,
//!   with `fill="currentColor"` added. Each keeps the name of the glyph it
//!   replaced, so call sites did not change; several names share one Carbon
//!   glyph. The panel toggles below are Carbon's `open-panel--*` redrawn from
//!   quads so they can morph.
//! - Not Carbon either: `pull-request-draft` and the Linux caption glyphs
//!   `window-minimize`, `window-maximize`, `window-restore`.
//! - The provider and product marks (`*-mark.svg`, `halterio-logo.svg`) are not
//!   Carbon. gpui tints SVGs with the text color, so the Claude mark's brand
//!   orange is applied at the call site ([`CLAUDE_BRAND`]).
//!
//! THIRD_PARTY_NOTICES.md ("Carbon icons") has the credits.
//!
//! Icons render via [`icon`]: `icon(icons::PAPERCLIP).size(px(16.)).text_color(…)`.

use std::borrow::Cow;

use gpui::{
    AssetSource, Div, Hsla, ParentElement as _, Result, SharedString, Styled as _, Svg, div, px,
    svg,
};

macro_rules! icon_assets {
    ($(($const_name:ident, $path:literal)),+ $(,)?) => {
        $(pub const $const_name: &str = concat!("icons/", $path, ".svg");)+

        /// Serves the embedded control icons to gpui's SVG renderer.
        struct ControlAssets;

        impl AssetSource for ControlAssets {
            fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
                Ok(match path {
                    $(concat!("icons/", $path, ".svg") => Some(Cow::Borrowed(
                        include_bytes!(concat!("../assets/icons/", $path, ".svg")).as_slice(),
                    )),)+
                    _ => None,
                })
            }

            fn list(&self, path: &str) -> Result<Vec<SharedString>> {
                let all = [$(concat!("icons/", $path, ".svg")),+];
                Ok(all
                    .iter()
                    .filter(|p| p.starts_with(path))
                    .map(|p| SharedString::from(*p))
                    .collect())
            }
        }
    };
}

icon_assets![
    (PROJECT_DEFAULT, "project-default"),
    (REMOTE_SERVER, "remote-server"),
    // A Cloud sandbox (a machine of a session's own): drawn on Carbon's
    // 32 px grid after its `server` shapes, as Carbon has no sandbox.
    (SANDBOX, "sandbox"),
    // The HTTP request surface: a request out and its response back, so it
    // does not read as the browser beside it in the add-surface menu.
    (HTTP_REQUEST, "http-request"),
    // Service-tier bolt; the filled twin marks fast mode on.
    (FAST_TIER, "fast-tier"),
    (FAST_TIER_BOLD, "fast-tier-bold"),
    (MONITOR, "monitor"),
    (SUN, "sun"),
    (MOON, "moon"),
    // Browser globe.
    (GLOBE, "globe"),
    (LAPTOP, "laptop"),
    (PEN_NEW_SQUARE, "pen-new-square"),
    // Carbon's edit pencil again, for a session row left with unsent
    // composer text (DAN-105); its own file so New session can change alone.
    (SESSION_DRAFT, "session-draft"),
    (SORT, "sort"),
    (MORE_HORIZONTAL, "more-horizontal"),
    (SORT_VERTICAL, "sort-vertical"),
    // Compact six-dot grip used to reorder queued prompts.
    (DRAG_HANDLE, "drag-handle"),
    // The queued-prompt row's own glyphs, kept as separate files so the queue
    // can change its look without touching the shared ones.
    (QUEUE_DRAG_HANDLE, "queue-drag-handle"),
    (QUEUE_SEND, "queue-send"),
    (QUEUE_CHECK, "queue-check"),
    (QUEUE_CLOSE, "queue-close"),
    (QUEUE_PAPERCLIP, "queue-paperclip"),
    (CLOCK_CIRCLE, "clock-circle"),
    // A session's persistent goal (IM3).
    (GOAL_TARGET, "goal-target"),
    // Automations: template, trigger and tool glyphs, and simplified service
    // marks (tinted at the call site).
    (AUTOMATION_BUG, "automation-bug"),
    (AUTOMATION_SHIELD, "automation-shield"),
    (AUTOMATION_BOOK, "automation-book"),
    (AUTOMATION_PACKAGE, "automation-package"),
    (AUTOMATION_WRENCH, "automation-wrench"),
    (AUTOMATION_MAIL, "automation-mail"),
    (AUTOMATION_INBOX, "automation-inbox"),
    (AUTOMATION_PLUG, "automation-plug"),
    (AUTOMATION_BOOKMARK, "automation-bookmark"),
    (AUTOMATION_CHECK, "automation-check"),
    (SLACK_MARK, "slack-mark"),
    (LINEAR_MARK, "linear-mark"),
    (SENTRY_MARK, "sentry-mark"),
    (NOTION_MARK, "notion-mark"),
    (CALENDAR, "calendar"),
    (LIST, "list"),
    (FOLDER_WITH_FILES, "folder-with-files"),
    // Tree glyphs for the independent Files panel.
    (FILE_TREE, "file-tree"),
    (FOLDER_TREE, "folder-tree"),
    // Floppy disk: workspace editor save.
    (FLOPPY_DISK, "floppy-disk"),
    // Settings → Storage.
    (HARD_DRIVES, "hard-drives"),
    // Folders, git and navigation arrows. `pull-request-draft` isn't Carbon's.
    (FOLDER, "folder"),
    (FORK, "fork"),
    (GIT_BRANCH, "git-branch"),
    (PULL_REQUEST, "pull-request"),
    // The session card's git row: Commit, Commit & push / Push, Pull.
    (GIT_COMMIT, "git-commit"),
    (CLOUD_UPLOAD, "cloud-upload"),
    (CLOUD_DOWNLOAD, "cloud-download"),
    (WORKTREE, "worktree"),
    (PLUS, "plus"),
    (MINUS, "minus"),
    (ARROW_LEFT, "arrow-left"),
    (ARROW_RIGHT, "arrow-right"),
    (ALT_ARROW_DOWN, "alt-arrow-down"),
    (ALT_ARROW_UP, "alt-arrow-up"),
    (ALT_ARROW_LEFT, "alt-arrow-left"),
    (ALT_ARROW_RIGHT, "alt-arrow-right"),
    (PULL_REQUEST_DRAFT, "pull-request-draft"),
    // History-ref glyphs.
    (CLOUD, "cloud"),
    (TAG, "tag"),
    (KEY_MINIMALISTIC, "key-minimalistic"),
    (KEYBOARD, "keyboard"),
    (ARROW_UP, "arrow-up"),
    (ARROW_DOWN, "arrow-down"),
    // The sidebar footer's agent-update pill.
    (DOWNLOAD, "download"),
    // The "opens elsewhere" glyph on spawn chips.
    (ARROW_UP_RIGHT, "arrow-up-right"),
    // Carbon `popup`: open in a window of its own (Cloud desktop/browser).
    (POPUP, "popup"),
    // Return/enter arrow.
    (RETURN, "return"),
    // Expand a pane.
    (EXPAND_ARROWS, "expand-arrows"),
    // Inward-pointing companion used to restore an expanded pane.
    (COLLAPSE_ARROWS, "collapse-arrows"),
    // Fold-all chevrons.
    (FOLD_VERTICAL, "fold-vertical"),
    // The changes pane's unified/split toggle.
    (SPLIT_COLUMNS, "split-columns"),
    // Long-line wrapping toggle shared by changes and agent Markdown fences.
    (WRAP_TEXT, "wrap-text"),
    (SMARTPHONE, "smartphone"),
    (ARCHIVE_UP_MINIMALISTIC, "archive-up-minimalistic"),
    (REFRESH, "refresh"),
    (RESTART, "restart"),
    (ADD_CIRCLE, "add-circle"),
    (TUNING, "tuning"),
    (EYE, "eye"),
    (EYE_CLOSED, "eye-closed"),
    (PAPERCLIP, "paperclip"),
    // Pushpin for local sidebar pins.
    (PIN, "pin"),
    (PEN, "pen"),
    // Quote marks: a cited selection's chip.
    (QUOTES, "quotes"),
    // Settings → Projects: a row's "Change icon…".
    (PALETTE, "palette"),
    (ARCHIVE_MINIMALISTIC, "archive-minimalistic"),
    (TRASH_BIN_MINIMALISTIC, "trash-bin-minimalistic"),
    // Shared settings glyph: horizontal sliders.
    (SETTINGS, "settings"),
    (SETTINGS_MINIMALISTIC, "settings-minimalistic"),
    (LOGOUT_2, "logout-2"),
    (MAGNIFER, "magnifer"),
    // The command palette's magnifier.
    (PALETTE_SEARCH, "palette-search"),
    (COMMAND, "command"),
    (DOCUMENT, "document"),
    (DOCUMENT_ADD, "document-add"),
    // File-kind glyphs for transcript badges.
    (FILE_CODE, "file-code"),
    (FILE_STYLE, "file-style"),
    (FILE_DATA, "file-data"),
    (FILE_MARKDOWN, "file-markdown"),
    (FILE_IMAGE, "file-image"),
    // A framed picture: the icon of `Image N` chips.
    (GALLERY, "gallery"),
    (GLOBAL, "global"),
    (CHECKLIST, "checklist"),
    (WIDGET, "widget"),
    (MAGIC_STICK_3, "magic-stick-3"),
    (WIFI_OFF, "wifi-off"),
    (CLOSE_CIRCLE, "close-circle"),
    (INFO_CIRCLE, "info-circle"),
    (DANGER_TRIANGLE, "danger-triangle"),
    (CHAT_ROUND_LINE, "chat-round-line"),
    // Bot head: subagent tabs.
    (BOT, "bot"),
    (BELL, "bell"),
    (VOLUME_LOUD, "volume-loud"),
    // Gauge: the sidebar's agent usage.
    (GAUGE, "gauge"),
    // Microphone pair: voice controls.
    (MICROPHONE, "microphone"),
    (MICROPHONE_OFF, "microphone-off"),
    (PHONE_HANG_UP, "phone-hang-up"),
    (TERMINAL, "terminal"),
    (CLOSE, "close"),
    // Linux caption glyphs (minimize dash, maximize square, restore
    // stacked squares) for the client-side-decoration window controls; no
    // system glyph font exists on Linux the way Segoe Fluent Icons does on
    // Windows.
    (WINDOW_MINIMIZE, "window-minimize"),
    (WINDOW_MAXIMIZE, "window-maximize"),
    (WINDOW_RESTORE, "window-restore"),
    // Hard drive and home: the add-space palette's Locations rail.
    (HARD_DRIVE, "hard-drive"),
    (HOME, "home"),
    (STOP, "stop"),
    (CHECK, "check"),
    (COPY, "copy"),
    // Project Action icon family.
    (ACTION_PLAY, "action-play"),
    (ACTION_TEST, "action-test"),
    (ACTION_LINT, "action-lint"),
    (ACTION_CONFIGURE, "action-configure"),
    (ACTION_BUILD, "action-build"),
    (ACTION_DEBUG, "action-debug"),
    // Star pair: outline for the favorite affordance, filled for the
    // favorited state and the picker's favorites rail tab.
    (STAR, "star"),
    (STAR_BOLD, "star-bold"),
    (HALTERIO_LOGO, "halterio-logo"),
    // Harness brand marks (not Carbon).
    (CLAUDE_MARK, "claude-mark"),
    (OPENAI_MARK, "openai-mark"),
    (CURSOR_MARK, "cursor-mark"),
    // Distinct "Open in" fallbacks (not Carbon).
    // The installed app's own icon replaces these when it can be read.
    (VSCODE_MARK, "vscode-mark"),
    (ZED_MARK, "zed-mark"),
    (DEVIN_MARK, "devin-mark"),
    (GROK_MARK, "grok-mark"),
    (HERMES_MARK, "hermes-mark"),
    (PI_MARK, "pi-mark"),
    (OPENCODE_MARK, "opencode-mark"),
    // GitHub's mark (Octicons `mark-github`, MIT) for the Cloud page's
    // GitHub connection.
    (GITHUB_MARK, "github-mark"),
    // A project icon.
    (WALLET, "wallet"),
    (ANTIGRAVITY_MARK, "antigravity-mark"),
    // GitHub Copilot's mark (Octicons `copilot`, MIT), monochrome.
    (COPILOT_MARK, "copilot-mark"),
    // oh-my-pi's mark (its repo's assets/icon.svg, MIT), monochrome.
    (OH_MY_PI_MARK, "oh-my-pi-mark"),
];

/// Serves both the compact control-icon set and the complete file-identity
/// icon theme through the single asset source registered at app startup.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(asset) = ControlAssets.load(path)? {
            return Ok(Some(asset));
        }
        if let Some(asset) = crate::brand_mark::Assets.load(path)? {
            return Ok(Some(asset));
        }
        crate::file_icons::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = ControlAssets.list(path)?;
        assets.extend(crate::file_icons::Assets.list(path)?);
        Ok(assets)
    }
}

/// The Claude mark's brand orange (`#D97757`) — halterio keeps it even on the
/// monochrome surface.
pub fn claude_brand() -> Hsla {
    gpui::rgb(0xD97757).into()
}

/// An icon element for an embedded asset path. Size and colour are set by the
/// caller (`.size(..)`, `.text_color(..)`), matching the web app's
/// `[&_svg]:size-4` idiom.
/// GPUI's SVG painter reads the SVG's own text color; a color on its parent
/// does not provide the paint input. Always set `.text_color(..)` on the icon.
pub fn icon(path: &'static str) -> Svg {
    svg().path(path).flex_none()
}

/// The panel toggles' shared frame, after Carbon's `open-panel--*` glyphs:
/// `M28,4H4A2,2,0,0,0,2,6V26a2,2,0,0,0,2,2H28a2,2,0,0,0,2-2V6…` in a 32-unit
/// box, i.e. a 28 × 24 outline at (2, 4) with a 2-unit stroke and corner
/// radius 2. Drawn from quads (gpui SVGs are static) so the panel inside can
/// morph; at 16 px every edge lands on a whole pixel.
fn panel_frame(s: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .left(px(2.0 * s))
        .top(px(4.0 * s))
        .w(px(28.0 * s))
        .h(px(24.0 * s))
        .rounded(px(2.0 * s))
        .border(px(2.0 * s))
        .border_color(color)
}

/// A solid quad in the 32-unit box.
fn panel_quad(color: Hsla) -> Div {
    div().absolute().bg(color)
}

/// How far the open panel's solid block reaches in from the frame's outer
/// edge: the 2-unit border, plus `open` of the 6-unit inside and the 2-unit
/// divider, so at 1 it is border, inside and divider as one quad.
///
/// One quad, not a fill beside the border and divider, because quads snap to
/// device pixels: at a fractional scale (Windows at 125 %) the abutting edges
/// rounded apart and left dark seams, so the open glyph never read as filled.
fn panel_block(open: f32) -> f32 {
    2.0 + crate::motion::lerp(0.0, 8.0, open.clamp(0.0, 1.0))
}

/// The sidebar toggles, Carbon's `open-panel--left` / `--right` pair: the
/// frame split by a divider 6 units from its inner edge. The panel side fills
/// in from the frame's edge toward the divider as it opens, ending as
/// `open-panel--filled--*`. `open` is the morph progress (1 = open; drive it
/// with [`crate::motion::state_t`]); `right` mirrors it.
pub fn sidebar_glyph(open: f32, right: bool, size: f32, color: Hsla) -> Div {
    let s = size / 32.0;
    let block = panel_block(open);
    // Divider x 20..22 (right) or 10..12 (left), running under the frame's
    // border so it meets it at any scale. The block starts on the frame's
    // outer edge (x 30 or 2) with its rounded corners and covers the divider
    // when open (see [`panel_block`]). Every edge is placed from the left so
    // the block's and the divider's round to the same pixel.
    let divider = panel_quad(color)
        .top(px(4.0 * s))
        .w(px(2.0 * s))
        .h(px(24.0 * s));
    let panel = panel_quad(color)
        .top(px(4.0 * s))
        .w(px(block * s))
        .h(px(24.0 * s));
    let (divider, panel) = if right {
        (
            divider.left(px(20.0 * s)),
            panel
                .left(px((30.0 - block) * s))
                .rounded_tr(px(2.0 * s))
                .rounded_br(px(2.0 * s)),
        )
    } else {
        (
            divider.left(px(10.0 * s)),
            panel
                .left(px(2.0 * s))
                .rounded_tl(px(2.0 * s))
                .rounded_bl(px(2.0 * s)),
        )
    };
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(panel_frame(s, color))
        .child(divider)
        .child(panel)
}

/// The bottom terminal toggle, Carbon's `open-panel--bottom`: the divider
/// runs across at y 18..20 and the drawer below it fills upward from the
/// frame's bottom edge as it opens. `open` is the morph progress.
pub fn bottom_panel_glyph(open: f32, size: f32, color: Hsla) -> Div {
    let s = size / 32.0;
    // The divider runs under the frame's border so it meets it at any scale.
    let divider = panel_quad(color)
        .left(px(2.0 * s))
        .w(px(28.0 * s))
        .top(px(18.0 * s))
        .h(px(2.0 * s));
    // From the frame's outer bottom edge (y 28) up, placed from the top so
    // its edge and the divider's round alike; covers the divider when open
    // (see [`panel_block`]).
    let block = panel_block(open);
    let panel = panel_quad(color)
        .left(px(2.0 * s))
        .w(px(28.0 * s))
        .top(px((28.0 - block) * s))
        .h(px(block * s))
        .rounded_bl(px(2.0 * s))
        .rounded_br(px(2.0 * s));
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(panel_frame(s, color))
        .child(divider)
        .child(panel)
}

/// The session card toggle: the toggles' frame with a solid card filling its
/// top-right corner (x 16..28, y 6..16), flush with the frame like Carbon's
/// filled panels, so it reads as one of the set beside them.
pub fn corner_card_glyph(size: f32, color: Hsla) -> Div {
    let s = size / 32.0;
    let card = panel_quad(color)
        .top(px(6.0 * s))
        .right(px(4.0 * s))
        .w(px(12.0 * s))
        .h(px(10.0 * s));
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(panel_frame(s, color))
        .child(card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_icons_produce_visible_pixels() {
        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(Assets));
        for path in [
            PULL_REQUEST,
            DOCUMENT,
            FILE_CODE,
            VSCODE_MARK,
            ZED_MARK,
            FOLDER_WITH_FILES,
            CHECK,
            CHECKLIST,
            DANGER_TRIANGLE,
            CLOCK_CIRCLE,
            GLOBAL,
            COPY,
            REFRESH,
            ALT_ARROW_LEFT,
            ALT_ARROW_DOWN,
            ARROW_UP_RIGHT,
            POPUP,
            EXPAND_ARROWS,
            COLLAPSE_ARROWS,
            CHAT_ROUND_LINE,
            GIT_BRANCH,
            GIT_COMMIT,
            CLOUD_UPLOAD,
            CLOUD_DOWNLOAD,
            CLOSE_CIRCLE,
            FOLDER_TREE,
        ] {
            let bytes = Assets.load(path).unwrap().unwrap();
            let image = renderer.render_single_frame(&bytes, 1.0).unwrap();
            assert!(
                image
                    .as_bytes(0)
                    .unwrap()
                    .chunks_exact(4)
                    .any(|pixel| pixel[3] != 0),
                "{path} rasterizes to an empty image"
            );
        }
    }

    #[test]
    fn every_registered_icon_loads_and_parses() {
        let assets = Assets;
        for path in assets.list("icons/").unwrap() {
            let bytes = assets
                .load(&path)
                .unwrap()
                .unwrap_or_else(|| panic!("missing asset {path}"));
            let text = std::str::from_utf8(&bytes).expect("icon svg is utf-8");
            assert!(text.contains("<svg"), "{path} is not an svg");
            assert!(text.contains("viewBox"), "{path} lacks a viewBox");
        }
    }

    #[test]
    fn unknown_paths_are_none() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }

    #[test]
    fn list_filters_by_prefix() {
        assert!(!Assets.list("icons/").unwrap().is_empty());
        assert!(Assets.list("fonts/").unwrap().is_empty());
    }
}
