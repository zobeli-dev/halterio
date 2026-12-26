//! Open file paths and links from terminal output (IM19).
//!
//! With the link modifier held (Cmd on macOS, Ctrl elsewhere — what a
//! transcript link uses for "open outside"), the path, web link or OSC 8
//! hyperlink under the pointer is underlined and a click opens it: a path
//! where Halterio opens a transcript's file link (the file preview, editable
//! inside the session's checkout), a web link the way a transcript link's
//! plain click does (the in-app browser or the default browser, per
//! Settings). Without the modifier the terminal's own clicks are untouched:
//! a click focuses and selects, as before.
//!
//! The cost stays off the output path. Nothing happens while the modifier is
//! up; with it down, a pointer move reads only the logical line under the
//! pointer ([`crate::terminal::grid_text`]) and runs the pure detector
//! ([`crate::terminal::links`]) on it. A path is a link only when the file
//! exists on the terminal's device, and each path is checked once: locally
//! with one `metadata` call off the main thread, on another device or a
//! Cloud machine with one `ReadWorkspaceFile` routed to it. The answer is
//! cached (a missing file is asked again after [`MISSING_TTL`]).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line, Point};
use gpui::{Action, ModifiersChangedEvent};

use super::*;
use crate::terminal::grid_text;
use crate::terminal::links::{self, LinkKind};
use crate::terminal::search::RowSpan;

/// How long "no such file" holds before the path is checked again: long
/// enough that waving the pointer around costs nothing, short enough that a
/// file a build just wrote turns into a link.
const MISSING_TTL: Duration = Duration::from_secs(10);
/// Probe cache bound; past it the cache starts over.
const MAX_PROBES: usize = 4096;
/// Rows a wrapped line may span each way from the pointer's row.
const MAX_WRAP_ROWS: usize = 16;

/// Open a terminal link where the session that owns the terminal opens its
/// links. Dispatched from the terminal; the shell handles it.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = terminal, no_json)]
pub struct OpenTerminalLink {
    /// The terminal's session key (a session id, or the new-session page's).
    pub session: String,
    pub target: TerminalLinkTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkTarget {
    Url(String),
    /// An absolute path on the terminal's device.
    File {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProbeKey {
    /// The device the terminal runs on (`None`: this one).
    device: Option<String>,
    path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    Pending,
    File,
    Missing(Instant),
}

#[derive(Debug, Clone)]
struct Hovered {
    tab: u64,
    /// Grid rows and columns (end exclusive) the link covers.
    spans: Vec<(Line, std::ops::Range<usize>)>,
    target: TerminalLinkTarget,
    /// Set for a file: the probe that decides whether it is a link.
    probe: Option<ProbeKey>,
    /// An OSC 8 hyperlink: the program chose the text, so the target is
    /// shown while the link is hovered (LO-10).
    osc8: bool,
}

#[derive(Default)]
pub(super) struct LinkHover {
    /// Last pointer position over the terminal, window space.
    pointer: Option<gpui::Point<Pixels>>,
    /// The link modifier is down.
    modifier: bool,
    hovered: Option<Hovered>,
    probes: HashMap<ProbeKey, Probe>,
    probes_started: usize,
    /// Each tab's working directory, as the device reported it.
    cwds: HashMap<u64, String>,
}

impl LinkHover {
    pub(super) fn set_cwd(&mut self, tab: u64, cwd: String) {
        self.cwds.insert(tab, cwd);
    }
}

impl TerminalPanel {
    /// Whether the hovered link is live (a web link, or a file that exists).
    pub fn link_ready(&self) -> bool {
        self.links
            .hovered
            .as_ref()
            .is_some_and(|hovered| self.hover_ready(hovered))
    }

    fn hover_ready(&self, hovered: &Hovered) -> bool {
        match &hovered.probe {
            None => true,
            Some(key) => self.links.probes.get(key) == Some(&Probe::File),
        }
    }

    /// The hovered link's target (tests and the fixture read it).
    pub fn hovered_link(&self) -> Option<TerminalLinkTarget> {
        self.links
            .hovered
            .as_ref()
            .filter(|hovered| self.hover_ready(hovered))
            .map(|hovered| hovered.target.clone())
    }

    /// What a hovered OSC 8 hyperlink really opens, for the label under the
    /// pointer: its text is whatever the program printed (LO-10). `None`
    /// for links whose text is their target.
    pub fn hovered_link_label(&self) -> Option<String> {
        let hovered = self.links.hovered.as_ref()?;
        if !hovered.osc8 || !self.hover_ready(hovered) {
            return None;
        }
        Some(match &hovered.target {
            TerminalLinkTarget::Url(url) => url.clone(),
            TerminalLinkTarget::File { path, .. } => path.clone(),
        })
    }

    /// The hovered OSC 8 link's target, in a label at the terminal's
    /// bottom-left corner, as a browser's status bubble.
    pub(super) fn render_link_target(&self, cx: &App) -> Option<gpui::AnyElement> {
        let label = self.hovered_link_label()?;
        let theme = Theme::of(cx);
        Some(
            div()
                .id("terminal-link-target")
                .absolute()
                .left(px(8.0))
                .bottom(px(8.0))
                .max_w(px(560.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(theme.surface_overlay)
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .truncate()
                .child(label)
                .into_any_element(),
        )
    }

    /// Paths checked on disk or on a device so far (tests).
    #[cfg(test)]
    fn probes_started(&self) -> usize {
        self.links.probes_started
    }

    /// Give a fixture tab a working directory.
    #[doc(hidden)]
    pub fn fixture_set_cwd(&mut self, tab: u64, cwd: &str) {
        self.links.set_cwd(tab, cwd.to_owned());
    }

    /// Hold the link modifier over a viewport cell (the fixture's hover).
    #[doc(hidden)]
    pub fn fixture_hover_cell(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry else {
            return;
        };
        let position = gpui::point(
            geometry.origin.x + px(geometry.cell_w * (col as f32 + 0.5)),
            geometry.origin.y + px(geometry.line_h * (row as f32 + 0.5)),
        );
        self.links.pointer = Some(position);
        self.links.modifier = true;
        self.update_hover(cx);
    }

    /// Hold the link modifier over the first on-screen occurrence of
    /// `text` (ASCII), at its middle. Returns whether it was found.
    #[doc(hidden)]
    pub fn fixture_hover_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.active_tab(cx) else {
            return false;
        };
        let found = (0..tab.emulator.rows()).find_map(|row| {
            tab.emulator
                .row_text(row)
                .find(text)
                .map(|col| (row, col + text.len() / 2))
        });
        let Some((row, col)) = found else {
            return false;
        };
        self.fixture_hover_cell(row, col, cx);
        true
    }

    /// Every pointer move: remember where it is, and only with the modifier
    /// down look for a link under it.
    pub(super) fn link_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.links.pointer = Some(event.position);
        self.links.modifier = event.modifiers.secondary();
        if self.links.modifier && !event.dragging() {
            self.update_hover(cx);
        } else {
            self.clear_hover(cx);
        }
    }

    /// The modifier went down or up with the pointer still.
    pub(super) fn link_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let down = event.modifiers.secondary();
        if down == self.links.modifier {
            return;
        }
        self.links.modifier = down;
        if down {
            self.update_hover(cx);
        } else {
            self.clear_hover(cx);
        }
    }

    /// Output reached tab `key`: the text under the pointer may have moved.
    pub(super) fn link_output(&mut self, key: u64, cx: &mut Context<Self>) {
        if self
            .links
            .hovered
            .as_ref()
            .is_some_and(|hovered| hovered.tab == key)
        {
            self.links.hovered = None;
            if self.links.modifier {
                self.update_hover(cx);
            }
        }
    }

    fn clear_hover(&mut self, cx: &mut Context<Self>) {
        if self.links.hovered.take().is_some() {
            cx.notify();
        }
    }

    /// A modifier-click on a live link opens it instead of selecting.
    pub(super) fn link_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !event.modifiers.secondary() || event.click_count != 1 {
            return false;
        }
        self.links.pointer = Some(event.position);
        self.links.modifier = true;
        self.update_hover(cx);
        let Some(target) = self.hovered_link() else {
            return false;
        };
        let session = self.selected_chat(cx);
        window.dispatch_action(Box::new(OpenTerminalLink { session, target }), cx);
        true
    }

    /// Find the link under the pointer: an OSC 8 hyperlink on the cell, else
    /// a web link or path shape in the logical line through it.
    fn update_hover(&mut self, cx: &mut Context<Self>) {
        let found = self.link_under_pointer(cx);
        let changed = match (&self.links.hovered, &found) {
            (Some(old), Some(new)) => old.spans != new.spans || old.target != new.target,
            (None, None) => false,
            _ => true,
        };
        if let Some(probe) = found.as_ref().and_then(|hovered| hovered.probe.clone()) {
            self.start_probe(probe, cx);
        }
        self.links.hovered = found;
        if changed {
            cx.notify();
        }
    }

    fn link_under_pointer(&self, cx: &App) -> Option<Hovered> {
        let geometry = self.geometry?;
        let pointer = self.links.pointer?;
        let x = f32::from(pointer.x - geometry.origin.x);
        let y = f32::from(pointer.y - geometry.origin.y);
        if x < 0.0
            || y < 0.0
            || x >= geometry.cell_w * geometry.cols as f32
            || y >= geometry.line_h * geometry.rows as f32
        {
            return None;
        }
        let hit = cell_at(
            x,
            y,
            geometry.cell_w,
            geometry.line_h,
            geometry.cols as usize,
            geometry.rows as usize,
        );
        let session = self.selected_chat(cx);
        let tab = self.active_tab(cx)?;
        let emulator = &tab.emulator;
        let point = emulator.grid_point(hit.row, hit.col);
        let grid = emulator.grid();
        if point.line < grid.topmost_line() || point.line > grid.bottommost_line() {
            return None;
        }
        let (first, last) = grid_text::logical_bounds(grid, point.line, MAX_WRAP_ROWS);

        // OSC 8: the program said what this text links to.
        let cell = &grid[point.line][point.column];
        let osc8 = cell.hyperlink().is_some();
        let (spans, kind) = if let Some(hyperlink) = cell.hyperlink() {
            let kind = links::osc8_kind(hyperlink.uri())?;
            (osc8_spans(grid, first, last, point, &hyperlink), kind)
        } else {
            let text = grid_text::line_text(grid, first, last);
            let byte = text.byte_at(point)?;
            let found = links::link_at(&text.text, byte)?;
            let (start, end) = text.cell_range(found.bytes)?;
            (line_spans(start, end, emulator.cols()), found.kind)
        };

        let local = tab.target_device_id.is_none();
        let (target, probe) = match kind {
            LinkKind::Url(url) => {
                crate::markdown::links::LinkTarget::new(&url, &url)
                    .navigation
                    .ok()?;
                (TerminalLinkTarget::Url(url), None)
            }
            LinkKind::Path(path) => {
                // A file opens in its session's file context; the
                // new-session page has none.
                if session.starts_with(crate::state::CANVAS_PANEL_PREFIX) || session.is_empty() {
                    return None;
                }
                let home = local.then(|| std::env::var("HOME").ok()).flatten();
                let absolute = links::resolve(
                    &path.path,
                    self.links.cwds.get(&tab.key).map(String::as_str),
                    home.as_deref(),
                )?;
                // A device's file reads take POSIX paths only.
                if !local && !absolute.starts_with('/') {
                    return None;
                }
                let probe = ProbeKey {
                    device: tab.target_device_id.clone(),
                    path: absolute.clone(),
                };
                (
                    TerminalLinkTarget::File {
                        path: absolute,
                        line: path.line,
                        column: path.column,
                    },
                    Some(probe),
                )
            }
        };
        Some(Hovered {
            tab: tab.key,
            spans,
            target,
            probe,
            osc8,
        })
    }

    /// Ask whether a path is a file, once (and again after a "missing" ages
    /// out). Locally a `metadata` call on the background executor; for a
    /// terminal on another device, a file read routed to that device.
    fn start_probe(&mut self, key: ProbeKey, cx: &mut Context<Self>) {
        match self.links.probes.get(&key) {
            Some(Probe::Pending | Probe::File) => return,
            Some(Probe::Missing(at)) if at.elapsed() < MISSING_TTL => return,
            _ => {}
        }
        if self.links.probes.len() >= MAX_PROBES {
            self.links.probes.clear();
        }
        self.links.probes.insert(key.clone(), Probe::Pending);
        self.links.probes_started += 1;
        let session = self.selected_chat(cx);
        let engine = self.engine(cx);
        cx.spawn(async move |this, cx| {
            let is_file = match &key.device {
                None => {
                    let path = key.path.clone();
                    cx.background_executor().spawn(async move {
                        std::fs::metadata(&path).is_ok_and(|meta| meta.is_file())
                    })
                    .await
                }
                Some(_) => match engine {
                    Some(engine) => engine
                        .client()
                        .call(
                            methods::READ_WORKSPACE_FILE,
                            with_target(
                                serde_json::json!({ "chatId": session, "path": key.path }),
                                &key.device,
                            ),
                        )
                        .await
                        .is_ok(),
                    None => false,
                },
            };
            let _ = this.update(cx, |panel, cx| {
                panel.links.probes.insert(
                    key,
                    if is_file {
                        Probe::File
                    } else {
                        Probe::Missing(Instant::now())
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// The underline for tab `key`'s rows on screen.
    pub(super) fn link_overlay(&self, key: u64, emulator: &Emulator) -> Vec<RowSpan> {
        let Some(hovered) = self
            .links
            .hovered
            .as_ref()
            .filter(|hovered| hovered.tab == key && self.hover_ready(hovered))
        else {
            return Vec::new();
        };
        let offset = emulator.display_offset() as i32;
        let rows = emulator.rows() as i32;
        hovered
            .spans
            .iter()
            .filter_map(|(line, cols)| {
                let row = line.0 + offset;
                (0..rows).contains(&row).then(|| RowSpan {
                    row: row as usize,
                    cols: cols.clone(),
                    active: false,
                })
            })
            .collect()
    }
}

/// Per-row spans for the inclusive cell range `start..=end`.
fn line_spans(start: Point, end: Point, cols: usize) -> Vec<(Line, std::ops::Range<usize>)> {
    let mut spans = Vec::new();
    let mut line = start.line;
    while line <= end.line {
        let from = if line == start.line {
            start.column.0
        } else {
            0
        };
        let to = if line == end.line {
            end.column.0 + 1
        } else {
            cols
        };
        spans.push((line, from..to.min(cols)));
        line += 1;
    }
    spans
}

/// The run of cells around `point` carrying the same OSC 8 hyperlink.
fn osc8_spans(
    grid: &alacritty_terminal::Grid<alacritty_terminal::term::cell::Cell>,
    first: Line,
    last: Line,
    point: Point,
    hyperlink: &alacritty_terminal::term::cell::Hyperlink,
) -> Vec<(Line, std::ops::Range<usize>)> {
    let cols = grid.columns();
    let same =
        |line: Line, col: usize| grid[line][Column(col)].hyperlink().as_ref() == Some(hyperlink);
    // Walk back and forward from the pointer through the logical line.
    let mut start = point;
    loop {
        let prev = if start.column.0 > 0 {
            Point::new(start.line, start.column - 1)
        } else if start.line > first {
            Point::new(start.line - 1, Column(cols - 1))
        } else {
            break;
        };
        if !same(prev.line, prev.column.0) {
            break;
        }
        start = prev;
    }
    let mut end = point;
    loop {
        let next = if end.column.0 + 1 < cols {
            Point::new(end.line, end.column + 1)
        } else if end.line < last {
            Point::new(end.line + 1, Column(0))
        } else {
            break;
        };
        if !same(next.line, next.column.0) {
            break;
        }
        end = next;
    }
    line_spans(start, end, cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel_with<'a>(
        bytes: &[u8],
        cwd: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<TerminalPanel>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let bytes = bytes.to_vec();
        let cwd = cwd.to_owned();
        let (panel, cx) = cx.add_window_view(move |_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("chat".into());
                state
            });
            let mut panel = TerminalPanel::new(state, cx);
            let key = panel.fixture_terminal("chat", "Shell", &bytes, cx);
            panel.fixture_set_cwd(key, &cwd);
            panel
        });
        cx.update(|window, cx| window.draw(cx).clear());
        (panel, cx)
    }

    #[gpui::test]
    fn a_path_is_a_link_only_once_the_file_exists_and_is_checked_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let (panel, cx) = panel_with(b"  --> src/main.rs:12:3\r\nsee src/gone.rs\r\n", &cwd, cx);

        panel.update(cx, |panel, cx| panel.fixture_hover_cell(0, 9, cx));
        // Not a link until the check comes back.
        panel.read_with(cx, |panel, _| assert_eq!(panel.hovered_link(), None));
        cx.run_until_parked();
        let expected = TerminalLinkTarget::File {
            path: format!("{cwd}/src/main.rs"),
            line: Some(12),
            column: Some(3),
        };
        panel.update(cx, |panel, cx| {
            assert_eq!(panel.hovered_link(), Some(expected.clone()));
            let overlay = panel.active_grid_snapshot(cx).unwrap().overlay;
            assert_eq!(overlay.link.len(), 1);
            assert_eq!(overlay.link[0].cols, 6..22);
            // Moving along the same path, and back onto it, asks nothing new.
            for col in 6..22 {
                panel.fixture_hover_cell(0, col, cx);
            }
            assert_eq!(panel.probes_started(), 1);
            // A missing file never becomes a link, and is asked about once.
            panel.fixture_hover_cell(1, 8, cx);
            panel.fixture_hover_cell(1, 9, cx);
        });
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            assert_eq!(panel.hovered_link(), None);
            panel.fixture_hover_cell(1, 10, cx);
            assert_eq!(panel.probes_started(), 2);
            assert!(
                panel
                    .active_grid_snapshot(cx)
                    .unwrap()
                    .overlay
                    .link
                    .is_empty()
            );
        });
    }

    #[gpui::test]
    fn web_links_and_osc8_hyperlinks_need_no_check(cx: &mut gpui::TestAppContext) {
        let out = b"docs: https://example.com/a.\r\n\x1b]8;;https://example.org/pr/7\x1b\\PR #7\x1b]8;;\x1b\\ merged\r\n";
        let (panel, cx) = panel_with(out, "/nowhere", cx);
        panel.update(cx, |panel, cx| {
            panel.fixture_hover_cell(0, 10, cx);
            assert_eq!(
                panel.hovered_link(),
                Some(TerminalLinkTarget::Url("https://example.com/a".into()))
            );
            assert_eq!(panel.hovered_link_label(), None, "a plain link shows its target already");
            panel.fixture_hover_cell(1, 2, cx);
            assert_eq!(
                panel.hovered_link(),
                Some(TerminalLinkTarget::Url("https://example.org/pr/7".into()))
            );
            // LO-10: the text says "PR #7"; the label says where it goes.
            assert_eq!(
                panel.hovered_link_label().as_deref(),
                Some("https://example.org/pr/7")
            );
            // The underline covers exactly the hyperlinked text.
            let overlay = panel.active_grid_snapshot(cx).unwrap().overlay;
            assert_eq!(overlay.link[0].cols, 0..5);
            panel.fixture_hover_cell(1, 8, cx);
            assert_eq!(panel.hovered_link(), None);
            assert_eq!(panel.probes_started(), 0);
        });
    }

    #[gpui::test]
    fn a_modifier_click_opens_and_a_plain_click_selects(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        let (panel, cx) = panel_with(b"see https://example.com/x now\r\n", "/", cx);
        let opened: Rc<RefCell<Vec<OpenTerminalLink>>> = Rc::default();
        let sink = opened.clone();
        cx.update(|_, cx| {
            cx.on_action(move |action: &OpenTerminalLink, _| {
                sink.borrow_mut().push(action.clone())
            });
        });
        let geometry = panel.read_with(cx, |panel, _| panel.geometry.unwrap());
        let at = gpui::point(
            geometry.origin.x + px(geometry.cell_w * 8.5),
            geometry.origin.y + px(geometry.line_h * 0.5),
        );
        cx.simulate_click(at, gpui::Modifiers::default());
        assert!(opened.borrow().is_empty(), "a plain click never opens");
        cx.simulate_click(at, gpui::Modifiers::secondary_key());
        assert_eq!(
            opened.borrow().as_slice(),
            &[OpenTerminalLink {
                session: "chat".into(),
                target: TerminalLinkTarget::Url("https://example.com/x".into()),
            }]
        );
    }
}
