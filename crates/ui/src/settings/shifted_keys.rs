//! Shortcuts on shifted punctuation and digits ("mod-shift-." for ⇧⌘.).
//!
//! The keymap stores and shows such a combo as the keys are pressed: Shift
//! plus the unshifted key. gpui never reports that press with Shift held,
//! though. On every platform a shifted key that isn't a letter arrives as the
//! character it types, with Shift cleared:
//!
//! - macOS (`gpui_macos` `events.rs`): a non-letter with Shift becomes
//!   `chars_with_shift` and `shift = false`, so ⌘⇧. is `cmd->`.
//! - Linux (`gpui_linux` `keystroke_from_xkb`): the keysym is `greater`, and
//!   Shift is dropped for any one-character key without case, so ⌃⇧. is
//!   `ctrl->`.
//! - Windows (`gpui_windows` `get_keystroke_key`): OEM and digit keys with
//!   Shift are converted to the shifted character and Shift is cleared, so
//!   ⌃⇧. is `ctrl->`.
//!
//! App bindings go through gpui's dummy keyboard mapper, which doesn't
//! translate, so a binding spelled "cmd-shift-." never matched anything.
//! [`reported`] gives the spelling to bind (`platform_combo` applies it), and
//! [`canonical`] turns a recorded or older stored spelling back into the one
//! the keymap keeps, so a recorded combo, the default and its label agree.
//!
//! The pairs are a U.S. layout's. Other layouts put other characters on these
//! keys; there the press reports a different character and the binding stays
//! unreachable, as gpui's own bindings would be.

/// (unshifted, shifted) on a U.S. keyboard.
const PAIRS: [(char, char); 21] = [
    ('1', '!'),
    ('2', '@'),
    ('3', '#'),
    ('4', '$'),
    ('5', '%'),
    ('6', '^'),
    ('7', '&'),
    ('8', '*'),
    ('9', '('),
    ('0', ')'),
    ('-', '_'),
    ('=', '+'),
    ('[', '{'),
    (']', '}'),
    ('\\', '|'),
    (';', ':'),
    ('\'', '"'),
    (',', '<'),
    ('.', '>'),
    ('/', '?'),
    ('`', '~'),
];

/// A combo's modifiers and its key. The key may itself be "-".
fn split(combo: &str) -> (Vec<&str>, &str) {
    if combo == "-" {
        return (Vec::new(), "-");
    }
    if let Some(mods) = combo.strip_suffix("--") {
        return (mods.split('-').filter(|m| !m.is_empty()).collect(), "-");
    }
    match combo.rsplit_once('-') {
        Some((mods, key)) => (mods.split('-').filter(|m| !m.is_empty()).collect(), key),
        None => (Vec::new(), combo),
    }
}

fn join(mods: &[&str], key: &str) -> String {
    let mut parts = mods.to_vec();
    parts.push(key);
    parts.join("-")
}

fn single(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}

/// The spelling gpui reports for `combo`'s press: "cmd-shift-." → "cmd->".
/// Anything else is returned as it is.
pub(crate) fn reported(combo: &str) -> String {
    let (mods, key) = split(combo);
    let shifted = single(key).and_then(|key| {
        PAIRS
            .iter()
            .find(|(base, _)| *base == key)
            .map(|(_, shifted)| *shifted)
    });
    match shifted {
        Some(shifted) if mods.contains(&"shift") => {
            let mods: Vec<&str> = mods.into_iter().filter(|m| *m != "shift").collect();
            join(&mods, &shifted.to_string())
        }
        _ => combo.to_string(),
    }
}

/// The spelling the keymap keeps for a press reported as `combo`:
/// "mod->" → "mod-shift-.". Anything else is returned as it is.
pub(crate) fn canonical(combo: &str) -> String {
    let (mods, key) = split(combo);
    let base = single(key).and_then(|key| {
        PAIRS
            .iter()
            .find(|(_, shifted)| *shifted == key)
            .map(|(base, _)| *base)
    });
    match base {
        Some(base) if !mods.contains(&"shift") => {
            let mut mods = mods;
            mods.push("shift");
            join(&mods, &base.to_string())
        }
        _ => combo.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shifted_symbol_binds_as_the_character_it_types() {
        assert_eq!(reported("cmd-shift-."), "cmd->");
        assert_eq!(reported("ctrl-shift-,"), "ctrl-<");
        assert_eq!(reported("cmd-shift-/"), "cmd-?");
        assert_eq!(reported("ctrl-alt-shift-1"), "ctrl-alt-!");
        assert_eq!(reported("cmd-shift--"), "cmd-_");
        // Letters, named keys and unshifted symbols stay as they are.
        for combo in [
            "cmd-shift-a",
            "ctrl-shift-tab",
            "cmd-/",
            "cmd--",
            "ctrl-alt-space",
        ] {
            assert_eq!(reported(combo), combo);
        }
    }

    #[test]
    fn a_recorded_press_is_kept_as_shift_and_the_key() {
        assert_eq!(canonical("mod->"), "mod-shift-.");
        assert_eq!(canonical("mod-alt-<"), "mod-alt-shift-,");
        assert_eq!(canonical("mod-?"), "mod-shift-/");
        assert_eq!(canonical("mod-_"), "mod-shift--");
        for combo in [
            "mod-shift-.",
            "mod-.",
            "mod-shift-a",
            "mod-k",
            "shift-enter",
        ] {
            assert_eq!(canonical(combo), combo);
        }
        for (base, _) in PAIRS {
            let stored = format!("mod-shift-{base}");
            assert_eq!(canonical(&reported(&stored)), stored, "round trip {stored}");
        }
    }

    #[test]
    fn the_recorder_default_and_label_agree() {
        use crate::settings::{
            KeymapConfig, ShortcutId, badge_combo_on, combo_from_keystroke_on, platform_combo_on,
        };
        // ⌘⇧. on a Mac and ⌃⇧. elsewhere, as gpui reports them.
        assert_eq!(
            combo_from_keystroke_on(true, false, false, false, true, ">").as_deref(),
            Some("mod-shift-.")
        );
        assert_eq!(
            combo_from_keystroke_on(false, true, false, false, false, "<").as_deref(),
            Some("mod-shift-,")
        );
        assert_eq!(ShortcutId::NextModel.default_combo_on(true), "mod-shift-.");
        assert_eq!(badge_combo_on(true, "mod-shift-."), "⇧⌘.");
        assert_eq!(platform_combo_on(true, "mod-shift-."), "cmd->");
        assert_eq!(platform_combo_on(false, "mod-shift-,"), "ctrl-<");
        assert_eq!(platform_combo_on(true, "mod-shift-/"), "cmd-?");
        // A saved "mod->" loads as the spelling the page shows.
        let mut keymap = KeymapConfig::default();
        keymap.set(ShortcutId::NextModel, "mod->".into());
        keymap.heal_shifted_keys();
        assert_eq!(keymap.get(ShortcutId::NextModel), "mod-shift-.");
    }
}
