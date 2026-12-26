//! The action vocabulary: one request is exactly one action.
//!
//! Requests arrive as a flat object (`{"action": "click", "x": .., "y": ..}`)
//! and are checked field by field, so a request that also carries `text` or a
//! list of steps is refused instead of being half-performed. Actions are then
//! lowered to platform-neutral [`InputEvent`]s in screen pixels.

use std::time::Duration;

use serde::Deserialize;

use super::geometry::ScreenPoint;

pub const MAX_TEXT_CHARS: usize = 2_000;
pub const MAX_SCROLL: u32 = 20;
pub const MAX_WAIT_SECONDS: f64 = 10.0;

/// The wire shape. Unknown fields are refused, which is what turns
/// `{"actions": [..]}` or `{"action": "click", .., "then": ..}` into an error.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    pub action: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub to_x: Option<f64>,
    pub to_y: Option<f64>,
    pub button: Option<String>,
    pub clicks: Option<u8>,
    pub direction: Option<String>,
    pub amount: Option<u32>,
    pub text: Option<String>,
    pub keys: Option<String>,
    pub seconds: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

/// A position in the latest frame's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Click {
        at: FramePoint,
        button: MouseButton,
        clicks: u8,
    },
    Move {
        at: FramePoint,
    },
    Drag {
        from: FramePoint,
        to: FramePoint,
    },
    Scroll {
        at: FramePoint,
        direction: ScrollDirection,
        amount: u32,
    },
    Type {
        text: String,
    },
    Key {
        chord: Chord,
    },
    Wait {
        seconds: f64,
    },
    Zoom {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::Click { .. } => "click",
            Action::Move { .. } => "move",
            Action::Drag { .. } => "drag",
            Action::Scroll { .. } => "scroll",
            Action::Type { .. } => "type",
            Action::Key { .. } => "key",
            Action::Wait { .. } => "wait",
            Action::Zoom { .. } => "zoom",
        }
    }

    /// One line for the viewport and the tool result.
    pub fn summary(&self) -> String {
        let at = |p: &FramePoint| format!("({}, {})", p.x, p.y);
        match self {
            Action::Click {
                at: p,
                button,
                clicks,
            } => {
                let button = match button {
                    MouseButton::Left => "",
                    MouseButton::Right => "right ",
                    MouseButton::Middle => "middle ",
                };
                let kind = if *clicks == 2 {
                    "double-click"
                } else {
                    "click"
                };
                format!("{button}{kind} at {}", at(p))
            }
            Action::Move { at: p } => format!("move to {}", at(p)),
            Action::Drag { from, to } => format!("drag {} to {}", at(from), at(to)),
            Action::Scroll {
                at: p,
                direction,
                amount,
            } => format!("scroll {direction:?} {amount} at {}", at(p)).to_lowercase(),
            Action::Type { text } => format!("type {} characters", text.chars().count()),
            Action::Key { chord } => format!("press {}", chord.label),
            Action::Wait { seconds } => format!("wait {seconds} s"),
            Action::Zoom {
                x,
                y,
                width,
                height,
            } => format!("zoom into {width}x{height} at ({x}, {y})"),
        }
    }
}

const FIELDS: [&str; 13] = [
    "x",
    "y",
    "to_x",
    "to_y",
    "button",
    "clicks",
    "direction",
    "amount",
    "text",
    "keys",
    "seconds",
    "width",
    "height",
];

impl ActionRequest {
    fn present(&self) -> Vec<&'static str> {
        let flags = [
            self.x.is_some(),
            self.y.is_some(),
            self.to_x.is_some(),
            self.to_y.is_some(),
            self.button.is_some(),
            self.clicks.is_some(),
            self.direction.is_some(),
            self.amount.is_some(),
            self.text.is_some(),
            self.keys.is_some(),
            self.seconds.is_some(),
            self.width.is_some(),
            self.height.is_some(),
        ];
        FIELDS
            .iter()
            .zip(flags)
            .filter_map(|(name, set)| set.then_some(*name))
            .collect()
    }

    pub fn parse(self) -> Result<Action, String> {
        let kind = self.action.trim().to_ascii_lowercase();
        let allowed: &[&str] = match kind.as_str() {
            "click" => &["x", "y", "button", "clicks"],
            "move" => &["x", "y"],
            "drag" => &["x", "y", "to_x", "to_y"],
            "scroll" => &["x", "y", "direction", "amount"],
            "type" => &["text"],
            "key" => &["keys"],
            "wait" => &["seconds"],
            "zoom" => &["x", "y", "width", "height"],
            "screenshot" => {
                return Err("Use the screenshot tool to look; it is not an action.".into());
            }
            other => {
                return Err(format!(
                    "Unknown action `{other}`. Use one of: click, move, drag, scroll, type, key, wait, zoom."
                ));
            }
        };
        if let Some(extra) = self.present().into_iter().find(|f| !allowed.contains(f)) {
            return Err(format!(
                "`{extra}` does not belong to a `{kind}` action. Send one action per call and \
                 look at its result before the next one."
            ));
        }
        let need = |v: Option<f64>, name: &str| {
            v.ok_or_else(|| format!("a `{kind}` action needs `{name}`"))
        };
        let point = |x: Option<f64>, y: Option<f64>, xn: &str, yn: &str| {
            Ok::<_, String>(FramePoint {
                x: need(x, xn)?,
                y: need(y, yn)?,
            })
        };
        Ok(match kind.as_str() {
            "click" => Action::Click {
                at: point(self.x, self.y, "x", "y")?,
                button: match self
                    .button
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    None | Some("left") => MouseButton::Left,
                    Some("right") => MouseButton::Right,
                    Some("middle") => MouseButton::Middle,
                    Some(other) => {
                        return Err(format!("`button` is left, right or middle, not `{other}`"));
                    }
                },
                clicks: match self.clicks.unwrap_or(1) {
                    n @ (1 | 2) => n,
                    _ => return Err("`clicks` is 1 (single) or 2 (double)".into()),
                },
            },
            "move" => Action::Move {
                at: point(self.x, self.y, "x", "y")?,
            },
            "drag" => Action::Drag {
                from: point(self.x, self.y, "x", "y")?,
                to: point(self.to_x, self.to_y, "to_x", "to_y")?,
            },
            "scroll" => Action::Scroll {
                at: point(self.x, self.y, "x", "y")?,
                direction: match self
                    .direction
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("up") => ScrollDirection::Up,
                    Some("down") => ScrollDirection::Down,
                    Some("left") => ScrollDirection::Left,
                    Some("right") => ScrollDirection::Right,
                    _ => return Err("a `scroll` needs `direction`: up, down, left or right".into()),
                },
                amount: match self.amount.unwrap_or(3) {
                    n @ 1..=MAX_SCROLL => n,
                    _ => return Err(format!("`amount` is 1 to {MAX_SCROLL} wheel steps")),
                },
            },
            "type" => {
                let text = self
                    .text
                    .filter(|t| !t.is_empty())
                    .ok_or("a `type` action needs non-empty `text`")?;
                if text.chars().count() > MAX_TEXT_CHARS {
                    return Err(format!(
                        "`text` is limited to {MAX_TEXT_CHARS} characters per action"
                    ));
                }
                Action::Type { text }
            }
            "key" => Action::Key {
                chord: Chord::parse(self.keys.as_deref().ok_or("a `key` action needs `keys`")?)?,
            },
            "wait" => {
                let seconds = self.seconds.unwrap_or(1.0);
                if !(0.0..=MAX_WAIT_SECONDS).contains(&seconds) {
                    return Err(format!("`seconds` is 0 to {MAX_WAIT_SECONDS}"));
                }
                Action::Wait { seconds }
            }
            "zoom" => Action::Zoom {
                x: need(self.x, "x")?,
                y: need(self.y, "y")?,
                width: need(self.width, "width")?,
                height: need(self.height, "height")?,
            },
            _ => unreachable!("kind was matched above"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Win,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedKey {
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    Space,
    PrintScreen,
    CapsLock,
    ContextMenu,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Modifier(Modifier),
    Named(NamedKey),
    /// A character key, lowercased; the platform resolves it on the active layout.
    Char(char),
}

/// A key with the modifiers held while it is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub modifiers: Vec<Modifier>,
    pub key: Key,
    pub label: String,
}

fn modifier(token: &str) -> Option<Modifier> {
    Some(match token {
        "ctrl" | "control" => Modifier::Ctrl,
        "shift" => Modifier::Shift,
        "alt" | "option" => Modifier::Alt,
        "win" | "windows" | "super" | "meta" | "cmd" | "command" => Modifier::Win,
        _ => return None,
    })
}

fn named(token: &str) -> Option<Key> {
    let key = match token {
        "enter" | "return" => NamedKey::Enter,
        "tab" => NamedKey::Tab,
        "escape" | "esc" => NamedKey::Escape,
        "backspace" => NamedKey::Backspace,
        "delete" | "del" => NamedKey::Delete,
        "insert" | "ins" => NamedKey::Insert,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" | "page_up" | "pgup" => NamedKey::PageUp,
        "pagedown" | "page_down" | "pgdn" => NamedKey::PageDown,
        "left" | "arrowleft" => NamedKey::Left,
        "right" | "arrowright" => NamedKey::Right,
        "up" | "arrowup" => NamedKey::Up,
        "down" | "arrowdown" => NamedKey::Down,
        "space" => NamedKey::Space,
        "printscreen" | "prtsc" => NamedKey::PrintScreen,
        "capslock" => NamedKey::CapsLock,
        "menu" | "apps" | "contextmenu" => NamedKey::ContextMenu,
        "plus" => return Some(Key::Char('+')),
        _ => {
            let n: u8 = token.strip_prefix('f')?.parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            NamedKey::F(n)
        }
    };
    Some(Key::Named(key))
}

impl Chord {
    /// `ctrl+s`, `alt+f4`, `shift+tab`, `enter`, `win`, `ctrl+shift+esc`.
    pub fn parse(raw: &str) -> Result<Chord, String> {
        let label = raw.trim().to_ascii_lowercase();
        let invalid = || {
            format!(
                "`{raw}` is not a key or chord. Examples: enter, escape, tab, ctrl+s, alt+f4, \
                 shift+tab, ctrl+shift+esc, win+r, f5, pagedown, a."
            )
        };
        let tokens: Vec<&str> = label.split('+').map(str::trim).collect();
        if label.is_empty() || tokens.iter().any(|t| t.is_empty()) {
            return Err(invalid());
        }
        let (last, held) = tokens.split_last().ok_or_else(invalid)?;
        let mut modifiers = Vec::new();
        for token in held {
            let m = modifier(token).ok_or_else(invalid)?;
            if !modifiers.contains(&m) {
                modifiers.push(m);
            }
        }
        let key = if let Some(m) = modifier(last) {
            Key::Modifier(m)
        } else if let Some(key) = named(last) {
            key
        } else {
            let mut chars = last.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Key::Char(c),
                _ => return Err(invalid()),
            }
        };
        Ok(Chord {
            modifiers,
            key,
            label,
        })
    }
}

/// One platform input step, in screen pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    MoveTo(ScreenPoint),
    Button {
        button: MouseButton,
        down: bool,
    },
    /// Wheel steps: positive `vertical` scrolls up, positive `horizontal` right.
    Wheel {
        vertical: i32,
        horizontal: i32,
    },
    Key {
        key: Key,
        down: bool,
    },
    /// A character delivered as text, independent of the keyboard layout.
    Text(char),
    Pause(Duration),
}

const HOVER: Duration = Duration::from_millis(40);
const PRESS: Duration = Duration::from_millis(30);
const DOUBLE_GAP: Duration = Duration::from_millis(70);
const DRAG_HOLD: Duration = Duration::from_millis(90);
const DRAG_STEPS: i32 = 12;
const DRAG_STEP: Duration = Duration::from_millis(12);
const WHEEL_GAP: Duration = Duration::from_millis(25);
const TYPE_GAP: Duration = Duration::from_millis(4);
const SUBMIT_GAP: Duration = Duration::from_millis(40);

fn click(events: &mut Vec<InputEvent>, button: MouseButton) {
    events.push(InputEvent::Button { button, down: true });
    events.push(InputEvent::Pause(PRESS));
    events.push(InputEvent::Button {
        button,
        down: false,
    });
}

fn tap(events: &mut Vec<InputEvent>, key: Key) {
    events.push(InputEvent::Key { key, down: true });
    events.push(InputEvent::Key { key, down: false });
}

/// Pointer actions in screen pixels, already mapped from the frame.
pub enum Lowering<'a> {
    Click {
        at: ScreenPoint,
        button: MouseButton,
        clicks: u8,
    },
    Move(ScreenPoint),
    Drag(ScreenPoint, ScreenPoint),
    Scroll {
        at: ScreenPoint,
        direction: ScrollDirection,
        amount: u32,
    },
    Type(&'a str),
    Key(&'a Chord),
}

pub fn lower(step: Lowering<'_>) -> Vec<InputEvent> {
    let mut events = Vec::new();
    match step {
        Lowering::Click { at, button, clicks } => {
            events.push(InputEvent::MoveTo(at));
            events.push(InputEvent::Pause(HOVER));
            click(&mut events, button);
            if clicks == 2 {
                events.push(InputEvent::Pause(DOUBLE_GAP));
                click(&mut events, button);
            }
        }
        Lowering::Move(at) => events.push(InputEvent::MoveTo(at)),
        Lowering::Drag(from, to) => {
            events.push(InputEvent::MoveTo(from));
            events.push(InputEvent::Pause(HOVER));
            events.push(InputEvent::Button {
                button: MouseButton::Left,
                down: true,
            });
            events.push(InputEvent::Pause(DRAG_HOLD));
            for step in 1..=DRAG_STEPS {
                let lerp = |a: i32, b: i32| a + (b - a) * step / DRAG_STEPS;
                events.push(InputEvent::MoveTo(ScreenPoint {
                    x: lerp(from.x, to.x),
                    y: lerp(from.y, to.y),
                }));
                events.push(InputEvent::Pause(DRAG_STEP));
            }
            events.push(InputEvent::Pause(DRAG_HOLD));
            events.push(InputEvent::Button {
                button: MouseButton::Left,
                down: false,
            });
        }
        Lowering::Scroll {
            at,
            direction,
            amount,
        } => {
            events.push(InputEvent::MoveTo(at));
            events.push(InputEvent::Pause(HOVER));
            let (vertical, horizontal) = match direction {
                ScrollDirection::Up => (1, 0),
                ScrollDirection::Down => (-1, 0),
                ScrollDirection::Left => (0, -1),
                ScrollDirection::Right => (0, 1),
            };
            for _ in 0..amount {
                events.push(InputEvent::Wheel {
                    vertical,
                    horizontal,
                });
                events.push(InputEvent::Pause(WHEEL_GAP));
            }
        }
        Lowering::Type(text) => {
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    // A newline is Enter, which submits in most controls.
                    '\r' | '\n' => {
                        if c == '\r' && chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                        tap(&mut events, Key::Named(NamedKey::Enter));
                        events.push(InputEvent::Pause(SUBMIT_GAP));
                    }
                    '\t' => {
                        tap(&mut events, Key::Named(NamedKey::Tab));
                        events.push(InputEvent::Pause(TYPE_GAP));
                    }
                    c => {
                        events.push(InputEvent::Text(c));
                        events.push(InputEvent::Pause(TYPE_GAP));
                    }
                }
            }
        }
        Lowering::Key(chord) => {
            for m in &chord.modifiers {
                events.push(InputEvent::Key {
                    key: Key::Modifier(*m),
                    down: true,
                });
            }
            tap(&mut events, chord.key);
            for m in chord.modifiers.iter().rev() {
                events.push(InputEvent::Key {
                    key: Key::Modifier(*m),
                    down: false,
                });
            }
        }
    }
    events
}
