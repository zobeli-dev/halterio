//! The Annotate shortcut as Windows sees it: `RegisterHotKey`'s modifier
//! flags and virtual-key code, and its name in Settings. Pure, so it's tested
//! on every OS; `windows_hotkey.rs` registers it.
use super::hotkey::Combo;

pub(crate) const MOD_ALT: u32 = 0x0001;
pub(crate) const MOD_CONTROL: u32 = 0x0002;
pub(crate) const MOD_SHIFT: u32 = 0x0004;
pub(crate) const MOD_WIN: u32 = 0x0008;
/// Holding the shortcut sends one `WM_HOTKEY`, not one per key repeat.
pub(crate) const MOD_NOREPEAT: u32 = 0x4000;

/// `VK_MENU` (Alt), `VK_LWIN`, `VK_RWIN`.
pub(crate) const VK_MENU: u16 = 0x12;
pub(crate) const VK_LWIN: u16 = 0x5B;
pub(crate) const VK_RWIN: u16 = 0x5C;
/// An unassigned virtual key. Tapped while Alt or Win is still down after the
/// shortcut, so letting go of it doesn't open the menu bar of the app in front
/// (or the Start menu), as Scrawl does.
pub(crate) const VK_MASK: u16 = 0xE8;

/// The virtual-key code of a key name as GPUI writes it: letters and digits
/// are their upper-case ASCII code on every layout, F1–F24 are 0x70–0x87.
pub(crate) fn virtual_key(key: &str) -> Option<u16> {
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then_some(0x70 + n - 1);
    }
    match key.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(u16::from(c.to_ascii_uppercase())),
        _ => None,
    }
}

/// `RegisterHotKey`'s modifiers for the combo (the platform key is Win).
pub(crate) fn modifiers(combo: &Combo) -> u32 {
    MOD_NOREPEAT
        | (if combo.alt { MOD_ALT } else { 0 })
        | (if combo.control { MOD_CONTROL } else { 0 })
        | (if combo.shift { MOD_SHIFT } else { 0 })
        | (if combo.platform { MOD_WIN } else { 0 })
}

/// The shortcut as Windows writes it: "Alt+Shift+S".
pub(crate) fn label(combo: &str) -> String {
    crate::settings::display_combo_on(false, combo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_virtual_keys() {
        assert_eq!(virtual_key("s"), Some(0x53));
        assert_eq!(virtual_key("a"), Some(0x41));
        assert_eq!(virtual_key("7"), Some(0x37));
        assert_eq!(virtual_key("f1"), Some(0x70));
        assert_eq!(virtual_key("f8"), Some(0x77));
        assert_eq!(virtual_key("f9"), Some(0x78));
        assert_eq!(virtual_key("f24"), Some(0x87));
        assert_eq!(virtual_key("f25"), None);
        assert_eq!(virtual_key("f"), Some(0x46));
        assert_eq!(virtual_key("space"), None);
        assert_eq!(virtual_key("-"), None);
        assert_eq!(virtual_key(""), None);
    }

    #[test]
    fn every_offered_shortcut_registers_on_windows() {
        let expected = [
            ("alt-shift-s", MOD_ALT | MOD_SHIFT, 0x53, "Alt+Shift+S"),
            ("ctrl-alt-s", MOD_CONTROL | MOD_ALT, 0x53, "Ctrl+Alt+S"),
            ("f9", 0, 0x78, "F9"),
            ("f8", 0, 0x77, "F8"),
        ];
        for (offered, (combo, mods, key, name)) in super::super::SHORTCUTS.iter().zip(expected) {
            assert_eq!(offered.0, combo);
            let parsed = Combo::parse(combo).unwrap();
            assert_eq!(modifiers(&parsed), mods | MOD_NOREPEAT, "{combo}");
            assert_eq!(virtual_key(&parsed.key), Some(key), "{combo}");
            assert_eq!(label(combo), name);
        }
    }
}
