//! Keyboard input for a focused simulator. iOS takes HID usages (US
//! layout, Shift for capitals and symbols), so text is typed key by key;
//! Android takes key codes for editing and navigation keys and text for the
//! rest.

use super::stream::{Button, Input, Key};

/// The HID usage and Shift for a character on a US keyboard.
pub fn hid_for_char(c: char) -> Option<(u8, bool)> {
    const SHIFTED_DIGITS: &str = "!@#$%^&*()";
    Some(match c {
        'a'..='z' => (0x04 + (c as u8 - b'a'), false),
        'A'..='Z' => (0x04 + (c as u8 - b'A'), true),
        '1'..='9' => (0x1e + (c as u8 - b'1'), false),
        '0' => (0x27, false),
        '\n' | '\r' => (0x28, false),
        '\t' => (0x2b, false),
        ' ' => (0x2c, false),
        '-' => (0x2d, false),
        '_' => (0x2d, true),
        '=' => (0x2e, false),
        '+' => (0x2e, true),
        '[' => (0x2f, false),
        '{' => (0x2f, true),
        ']' => (0x30, false),
        '}' => (0x30, true),
        '\\' => (0x31, false),
        '|' => (0x31, true),
        ';' => (0x33, false),
        ':' => (0x33, true),
        '\'' => (0x34, false),
        '"' => (0x34, true),
        '`' => (0x35, false),
        '~' => (0x35, true),
        ',' => (0x36, false),
        '<' => (0x36, true),
        '.' => (0x37, false),
        '>' => (0x37, true),
        '/' => (0x38, false),
        '?' => (0x38, true),
        _ => {
            let index = SHIFTED_DIGITS.find(c)?;
            // `!` is Shift+1 … `(` is Shift+9, `)` is Shift+0.
            let usage = if c == ')' { 0x27 } else { 0x1e + index as u8 };
            (usage, true)
        }
    })
}

/// HID usages for gpui's named keys.
fn hid_for_named(key: &str) -> Option<u8> {
    Some(match key {
        "enter" => 0x28,
        "escape" => 0x29,
        "backspace" => 0x2a,
        "tab" => 0x2b,
        "space" => 0x2c,
        "delete" => 0x4c,
        "home" => 0x4a,
        "pageup" => 0x4b,
        "end" => 0x4d,
        "pagedown" => 0x4e,
        "right" => 0x4f,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        _ => return None,
    })
}

/// `android.view.KeyEvent` codes for gpui's named keys.
fn android_code(key: &str) -> Option<u32> {
    Some(match key {
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "tab" => 61,
        "enter" => 66,
        "backspace" => 67,
        "pageup" => 92,
        "pagedown" => 93,
        "delete" => 112,
        "home" => 122,
        "end" => 123,
        _ => return None,
    })
}

/// Text as iOS key presses; characters with no US-layout key are skipped.
pub fn ios_text(text: &str) -> Vec<Input> {
    text.chars()
        .filter_map(hid_for_char)
        .map(|(usage, shift)| Input::Key(Key::Hid { usage, shift }))
        .collect()
}

/// What one key press sends, or `None` to leave it to the app (shortcuts
/// with Cmd or Ctrl).
pub fn key_input(ios: bool, keystroke: &gpui::Keystroke) -> Option<Vec<Input>> {
    let modifiers = &keystroke.modifiers;
    if modifiers.platform || modifiers.control {
        return None;
    }
    let key = keystroke.key.as_str();
    if ios {
        if let Some(usage) = hid_for_named(key) {
            return Some(vec![Input::Key(Key::Hid {
                usage,
                shift: modifiers.shift,
            })]);
        }
        let typed = keystroke.key_char.as_deref()?;
        let inputs = ios_text(typed);
        return (!inputs.is_empty()).then_some(inputs);
    }
    if key == "escape" {
        return Some(vec![Input::Button(Button::Back)]);
    }
    if let Some(code) = android_code(key) {
        return Some(vec![Input::Key(Key::AndroidCode(code))]);
    }
    let typed = keystroke.key_char.as_deref()?;
    (!typed.is_empty() && !typed.chars().any(char::is_control))
        .then(|| vec![Input::Text(typed.to_string())])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(source: &str, key_char: Option<&str>) -> gpui::Keystroke {
        let mut keystroke = gpui::Keystroke::parse(source).unwrap();
        keystroke.key_char = key_char.map(str::to_string);
        keystroke
    }

    #[test]
    fn us_layout_characters_map_to_hid_with_shift() {
        assert_eq!(hid_for_char('a'), Some((0x04, false)));
        assert_eq!(hid_for_char('Z'), Some((0x1d, true)));
        assert_eq!(hid_for_char('1'), Some((0x1e, false)));
        assert_eq!(hid_for_char('!'), Some((0x1e, true)));
        assert_eq!(hid_for_char('('), Some((0x26, true)));
        assert_eq!(hid_for_char(')'), Some((0x27, true)));
        assert_eq!(hid_for_char('?'), Some((0x38, true)));
        assert_eq!(hid_for_char('é'), None);
    }

    #[test]
    fn shortcuts_stay_with_the_app() {
        assert_eq!(key_input(true, &stroke("cmd-w", Some("w"))), None);
        assert_eq!(key_input(false, &stroke("ctrl-c", Some("c"))), None);
    }

    #[test]
    fn android_gets_codes_for_editing_keys_and_text_for_the_rest() {
        assert_eq!(
            key_input(false, &stroke("backspace", None)),
            Some(vec![Input::Key(Key::AndroidCode(67))])
        );
        assert_eq!(
            key_input(false, &stroke("escape", None)),
            Some(vec![Input::Button(Button::Back)])
        );
        assert_eq!(
            key_input(false, &stroke("shift-a", Some("A"))),
            Some(vec![Input::Text("A".into())])
        );
    }

    #[test]
    fn ios_gets_hid_usages() {
        assert_eq!(
            key_input(true, &stroke("enter", None)),
            Some(vec![Input::Key(Key::Hid {
                usage: 0x28,
                shift: false
            })])
        );
        assert_eq!(
            key_input(true, &stroke("shift-a", Some("A"))),
            Some(vec![Input::Key(Key::Hid {
                usage: 0x04,
                shift: true
            })])
        );
        assert_eq!(ios_text("Hi!").len(), 3);
    }
}
