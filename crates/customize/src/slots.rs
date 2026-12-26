//! The places in Halterio's window a customization can draw into. Each is a
//! hook in Halterio's own code (`crates/ui`), so this list is exactly what
//! the window offers; `describe_elements` returns it.

use serde::Serialize;

/// A place in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    /// A row of chips above the message box.
    Composer,
    /// After the session's title in the title bar.
    SessionHeader,
    /// The end of each session's row in the sidebar.
    SessionRow,
    /// A tab of the customization's own in the right panel.
    Panel,
    /// The new-session canvas, under the message box.
    NewSession,
    /// A page of the customization's own, opened from an item it adds to
    /// the sidebar's navigation.
    Page,
}

/// One slot, as agents read it.
#[derive(Debug, Clone, Serialize)]
pub struct SlotInfo {
    pub selector: &'static str,
    /// Where it is in the window.
    pub place: &'static str,
    /// The room a node gets there, and what to draw.
    pub shape: &'static str,
    /// What the build function's `ctx` holds there.
    pub provides: &'static [&'static str],
    /// How to place there.
    pub how: &'static str,
    /// What `replace = function(ctx) … end` draws in place of, where the
    /// slot can be replaced. Halterio's own stays in the app as the
    /// fallback: it draws whenever the replacement returns nil or fails.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<&'static str>,
}

impl Slot {
    pub const ALL: [Slot; 6] = [
        Slot::Composer,
        Slot::SessionHeader,
        Slot::SessionRow,
        Slot::NewSession,
        Slot::Panel,
        Slot::Page,
    ];

    pub fn selector(self) -> &'static str {
        self.info().selector
    }

    pub fn parse(selector: &str) -> Option<Slot> {
        Self::ALL.into_iter().find(|s| s.selector() == selector.trim())
    }

    pub fn info(self) -> SlotInfo {
        match self {
            Slot::Composer => SlotInfo {
                selector: "#chat-composer",
                place: "Above the message box, in the row where staged attachments and review comments sit",
                shape: "One line, 24 px high: a chip (ui.row of ui.text, small; a ui.button). Taller content is cut off",
                provides: &["session (nil on the new-session canvas)", "project"],
                how: "halterio.place { at = \"#chat-composer\", after = function(ctx) … end }",
                replaces: None,
            },
            Slot::SessionHeader => SlotInfo {
                selector: "#session-header",
                place: "After the open session's title in the title bar",
                shape: "One line, 22 px high, about 240 px wide at most: a short label or a button",
                provides: &["session"],
                how: "halterio.place { at = \"#session-header\", after = function(ctx) … end }",
                replaces: Some(
                    "The agent's glyph and the session's title. One line, 22 px high; the bar's buttons stay",
                ),
            },
            Slot::SessionRow => SlotInfo {
                selector: ".session-row",
                place: "The end of every session's row in the sidebar, before its time",
                shape: "A short badge, 14 px high, about 64 px wide at most (ui.text, size xs). Built once per row: keep it cheap",
                provides: &["session", "row (selected, compact, height: the room the lines get)"],
                how: "halterio.place { at = \".session-row\", after = function(ctx) … end }",
                replaces: Some(
                    "The row's lines (project, title, status, time). The row itself stays Halterio's: its \
                     height (ctx.row.height), hover and selection, the click that opens the session, its menu \
                     and its drag. Rows in the command palette, and a row being renamed, stay Halterio's own",
                ),
            },
            Slot::Panel => SlotInfo {
                selector: "#panel",
                place: "A tab of the customization's own in the right panel, opened from the panel's picker",
                shape: "A whole pane: any ui.* node (columns, tables, charts, canvases, scenes)",
                provides: &["session (the open session, if any)"],
                how: "halterio.panel { title = \"Notes\", build = function(ctx) … end }",
                replaces: None,
            },
            Slot::Page => SlotInfo {
                selector: "#page",
                place: "An item of the customization's own in the sidebar's navigation (under Pull requests), \
                        and the page it opens in the main area",
                shape: "A whole page under Halterio's page title: any ui.* node (columns, tables, charts, \
                        canvases, scenes). The item shows `title` and the glyph `icon` names",
                provides: &["session (always nil here)", "project (the sidebar's project filter)"],
                how: "halterio.page { title = \"Dashboard\", icon = \"list\", build = function(ctx) … end }",
                replaces: None,
            },
            Slot::NewSession => SlotInfo {
                selector: "#new-session",
                place: "The new-session canvas (the window before a session starts), centred under the message box",
                shape: "A block up to 560 px wide and 200 px high: a clock, a dashboard line, a few stats, a ui.canvas. \
                        Halterio's mark and headline above the box make way when the window is short",
                provides: &["session (always nil here)", "project"],
                how: "halterio.place { at = \"#new-session\", after = function(ctx) … end }",
                replaces: Some(
                    "Halterio's mark and headline above the message box: a block up to 560 px wide and \
                     120 px high. A window too short for it shows neither",
                ),
            },
        }
    }

    /// Whether `replace = function(ctx) … end` is offered here.
    pub fn replaceable(self) -> bool {
        self.info().replaces.is_some()
    }
}

/// A part of Halterio's own window a customization can hide
/// (`halterio.hide`). Each is a hook in Halterio's code, so this list is
/// exactly what can be hidden; nothing else of Halterio's goes away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Element {
    /// The colour mark above the new-session headline.
    NewSessionMark,
    /// "What should your agents build?" (and the mark with it).
    NewSessionHeadline,
    /// "3 running · 2 need you" under the new-session message box.
    NewSessionSummary,
    /// The agent's glyph before the open session's title.
    SessionHeaderAgent,
    /// The agent's glyph before each sidebar row's title.
    SessionRowAgent,
}

/// One hideable element, as agents read it.
#[derive(Debug, Clone, Serialize)]
pub struct ElementInfo {
    pub selector: &'static str,
    pub what: &'static str,
}

impl Element {
    pub const ALL: [Element; 5] = [
        Element::NewSessionMark,
        Element::NewSessionHeadline,
        Element::NewSessionSummary,
        Element::SessionHeaderAgent,
        Element::SessionRowAgent,
    ];

    pub fn selector(self) -> &'static str {
        self.info().selector
    }

    pub fn parse(selector: &str) -> Option<Element> {
        Self::ALL.into_iter().find(|e| e.selector() == selector.trim())
    }

    pub fn info(self) -> ElementInfo {
        match self {
            Element::NewSessionMark => ElementInfo {
                selector: "#new-session-mark",
                what: "Halterio's colour mark above the new-session headline",
            },
            Element::NewSessionHeadline => ElementInfo {
                selector: "#new-session-headline",
                what: "The new-session headline, and the mark above it",
            },
            Element::NewSessionSummary => ElementInfo {
                selector: "#new-session-summary",
                what: "The line under the new-session message box (\"3 running · 2 need you\")",
            },
            Element::SessionHeaderAgent => ElementInfo {
                selector: "#session-header-agent",
                what: "The agent's glyph before the open session's title",
            },
            Element::SessionRowAgent => ElementInfo {
                selector: ".session-row-agent",
                what: "The agent's glyph before each sidebar row's title",
            },
        }
    }
}

/// What every slot's `ctx.session` holds, when there is one.
pub const SESSION_FIELDS: &[&str] = &[
    "id", "title", "status", "harness", "device", "cwd", "branch", "project", "updated",
];

/// What `ctx.row` holds in `.session-row`.
pub const ROW_FIELDS: &[&str] = &["selected", "compact", "height"];

/// What a slot's sample `ctx` is: the one Halterio builds each placement
/// with before it lets it draw ([`crate::window::WindowRuntime::self_check`]).
pub fn sample_ctx(slot: Slot) -> serde_json::Value {
    let session = serde_json::json!({
        "id": "sample", "title": "Fix the login redirect", "status": "working",
        "harness": "claude-code", "device": "This computer", "cwd": "/work/app",
        "branch": "main", "project": "app", "updated": 1_700_000_000,
    });
    match slot {
        Slot::NewSession | Slot::Page => serde_json::json!({ "session": null, "project": "app" }),
        Slot::SessionRow => serde_json::json!({
            "session": session, "project": "app",
            "row": { "selected": false, "compact": false, "height": 37 },
        }),
        _ => serde_json::json!({ "session": session, "project": "app" }),
    }
}

/// The whole list, for `describe_elements`.
pub fn describe() -> serde_json::Value {
    serde_json::json!({
        "api": crate::api::API_VERSION,
        "manifest": crate::api::MANIFEST_RULE,
        "elements": Slot::ALL.iter().map(|s| s.info()).collect::<Vec<_>>(),
        "session": SESSION_FIELDS,
        "row": ROW_FIELDS,
        "hide": Element::ALL.iter().map(|e| e.info()).collect::<Vec<_>>(),
        "icons": crate::api::ICONS,
        "how": "Place nodes with halterio.place { at = <selector>, after = function(ctx) return ui.text { … } end } \
                (or before =). Where an element says `replaces`, replace = function(ctx) … end draws in place of \
                Halterio's own, which comes back whenever yours returns nil or fails. halterio.hide { <selector>, … } \
                hides the parts listed under `hide`. Nothing else of Halterio's can be replaced or removed. \
                Return nil to draw nothing there. What isn't listed here can't be done by a customization: say so \
                and name the closest thing that is, rather than changing Halterio's own code.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_parse_back() {
        for slot in Slot::ALL {
            assert_eq!(Slot::parse(slot.selector()), Some(slot));
        }
        assert_eq!(Slot::parse("#sidebar"), None);
        for element in Element::ALL {
            assert_eq!(Element::parse(element.selector()), Some(element));
            assert_eq!(Slot::parse(element.selector()), None, "a hideable part is not a slot");
        }
        assert_eq!(
            Slot::ALL.into_iter().filter(|s| s.replaceable()).collect::<Vec<_>>(),
            vec![Slot::SessionHeader, Slot::SessionRow, Slot::NewSession]
        );
        assert_eq!(describe()["elements"].as_array().unwrap().len(), Slot::ALL.len());
    }
}
