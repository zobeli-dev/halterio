//! The Halterio identity's theme-level rules (docs/design/halterio-identity.md
//! §2): which roles follow the accent and which follow the theme's authored
//! shell roles, the built-in Halterio themes behind [`Theme::dark`] /
//! [`Theme::light`], and the primary-action plate.
//!
//! Kept out of `theme.rs` so upstream syncs of the inherited token set merge
//! cleanly; `Theme::from_variant` calls [`apply`] once at the end.

use gpui::{Background, Hsla};
use halterio_theme::{AccentRoles, AccentSelection, SurfacePreference, ThemeRegistry, ThemeVariant};

use super::{AccentColor, Appearance, GlyphPalette, Theme, flatten, model_color};

/// Families whose palettes Halterio authors itself (not imports).
const OWN_FAMILIES: [&str; 2] = ["halterio", "halterio-graphite"];

/// Route the accent-discipline roles from the variant's resolved shell roles
/// into the theme tokens components already read. Variants that author
/// nothing (imported and VS Code themes, Night) resolve these roles to the
/// accent, exactly as before.
pub(super) fn apply(theme: &mut Theme, variant: &ThemeVariant) {
    let shell = theme.shell;
    theme.code_text = shell.code_text;
    theme.code_wash = shell.code_wash;
    if shell.authored_activity {
        // Busy, the running pill and the working glyph are "running", not
        // the accent.
        let running = variant
            .shell_roles
            .status_running
            .expect("authored_activity implies an authored running status");
        let glyph = AccentRoles::derive(running, variant.appearance, variant.colors.background).glyph;
        theme.busy = shell.status_running;
        theme.glyph = GlyphPalette {
            light: model_color(glyph[0]),
            mid: model_color(glyph[1]),
            deep: model_color(glyph[2]),
        };
    }
    if OWN_FAMILIES.contains(&variant.family_id.as_str()) {
        // An opaque raised plate (chips, the jump-to-bottom pill) must move
        // on hover; the generic mapping paints the plate itself.
        theme.surface_raised_hover = flatten(theme.element_hover, theme.surface_raised);
    }
    if variant.family_id == "halterio" {
        lift_preset_accent(theme, variant);
    }
}

/// Halterio Dark's gray shell and cards are lighter than the editor plane a
/// preset accent is derived against, so a preset (Violet) can fall under AA
/// as text there. Lift the preset until it reads at 4.5:1 on the shell, cards
/// and background, and re-derive its roles from the lifted colour. A preset
/// that already reads (every one on Halterio Light) is left untouched.
fn lift_preset_accent(theme: &mut Theme, variant: &ThemeVariant) {
    let AccentSelection::Preset(preset) = theme.accent_selection else {
        return;
    };
    let colors = &variant.colors;
    let primary = variant.accent_for(theme.accent_selection).primary;
    let lifted = [colors.shell, colors.card, colors.background]
        .into_iter()
        .fold(primary, |color, plane| color.ensure_contrast(plane, 4.5));
    if lifted == primary {
        return;
    }
    let accent = AccentRoles::derive_with_label(
        lifted,
        variant.appearance,
        colors.background,
        preset.dark_label(),
    );
    theme.accent = model_color(accent.primary);
    theme.accent_strong = model_color(accent.strong);
    theme.accent_wash = model_color(accent.wash);
    theme.on_accent = model_color(accent.on);
    theme.selection = model_color(accent.selection);
    theme.caret = model_color(accent.caret);
    if !theme.has_brand_plate() {
        theme.shell.plate = theme.accent_strong;
        theme.shell.plate_on = theme.on_accent;
    }
}

/// Lightness steps of the plate's hover and pressed states.
const PLATE_HOVER_STEP: f32 = 0.06;
const PLATE_PRESSED_STEP: f32 = -0.08;

fn plate_step(plate: Hsla, step: f32) -> Hsla {
    Hsla {
        l: (plate.l + step).clamp(0.0, 1.0),
        ..plate
    }
}

impl Theme {
    /// The user's own message bubble keeps one tight corner, bottom right
    /// (§5, "the wing cut"); the others stay [`Theme::BUBBLE_RADIUS`].
    pub const BUBBLE_TAIL_RADIUS: f32 = 6.0;

    /// The built-in Halterio theme for `appearance` with a preset accent,
    /// resolved exactly the way the app resolves the selected variant. This
    /// is what [`Theme::dark`] and [`Theme::light`] return, so tests and
    /// fixtures that build a theme without settings paint the shipped one.
    pub(super) fn builtin_halterio(appearance: Appearance, accent: AccentColor) -> Self {
        let id = match appearance {
            Appearance::Dark => "halterio-dark",
            Appearance::Light => "halterio-light",
        };
        let registry = ThemeRegistry::active();
        let variant = registry
            .variant(id)
            .expect("the built-in registry contains both Halterio appearances");
        Self::from_variant(
            variant,
            AccentSelection::Preset(accent.into()),
            SurfacePreference::ThemeDefault,
        )
    }

    /// Whether this theme authors its own primary-action plate (Halterio
    /// and Graphite: flat amber with Ink on top). Other themes, and a preset
    /// accent, paint their primary actions with the solid accent.
    pub fn has_brand_plate(&self) -> bool {
        self.shell.brand_plate
    }

    /// Fill of the primary-action plate: one flat colour (`shell.plate`),
    /// never a gradient (the owner's call, 2026-11-12).
    pub fn primary_plate(&self) -> Background {
        self.shell.plate.into()
    }

    /// The plate under the pointer: a step lighter.
    pub fn primary_plate_hover(&self) -> Hsla {
        plate_step(self.shell.plate, PLATE_HOVER_STEP)
    }

    /// The plate while pressed: a step darker.
    pub fn primary_plate_pressed(&self) -> Hsla {
        plate_step(self.shell.plate, PLATE_PRESSED_STEP)
    }

    /// The accent as a three-tone family, for previews of the accent itself
    /// (the Settings swatch). [`Self::glyph`] is the running tone instead
    /// wherever the theme authors one.
    pub fn accent_glyph(&self) -> GlyphPalette {
        let mut glyph = GlyphPalette::for_accent(self.accent, self.accent_strong, self.appearance);
        if glyph.deep == glyph.mid {
            // A dark label leaves `accent_strong` at the accent itself.
            glyph.deep = flatten(gpui::black().opacity(0.18), self.accent);
        }
        glyph
    }

    /// Text and icons on [`Self::primary_plate`]: Ink on the brand plate,
    /// `on_accent` otherwise.
    pub fn on_primary_plate(&self) -> Hsla {
        self.shell.plate_on
    }
}

#[cfg(test)]
mod tests {
    use super::super::contrast_ratio;
    use super::*;

    #[test]
    fn the_shape_tokens_are_the_identity_s() {
        assert_eq!(Theme::PANEL_RADIUS, 12.0);
        assert_eq!(Theme::CONTROL_RADIUS, 8.0);
        assert_eq!(Theme::BUBBLE_RADIUS, 16.0);
        assert_eq!(Theme::BUBBLE_TAIL_RADIUS, 6.0);
    }

    #[test]
    fn halterio_routes_running_code_and_markers_off_the_accent() {
        for theme in [Theme::dark(), Theme::light()] {
            assert_eq!(theme.busy, theme.shell.status_running);
            assert_eq!(theme.glyph.mid, theme.shell.status_running);
            assert_ne!(theme.busy, theme.accent);
            assert_eq!(theme.code_text, theme.text);
            assert_eq!(theme.shell.prose_marker, theme.text_muted);
            assert!(theme.has_brand_plate());
            // One flat amber with Ink, the same in both appearances, and
            // the label still reads on its hover and pressed steps.
            assert_eq!(theme.shell.plate, Theme::dark().shell.plate);
            for fill in [
                theme.shell.plate,
                theme.primary_plate_hover(),
                theme.primary_plate_pressed(),
            ] {
                assert!(contrast_ratio(theme.on_primary_plate(), fill) >= 4.5);
            }
            assert_ne!(theme.primary_plate_hover(), theme.shell.plate);
            assert_ne!(theme.primary_plate_pressed(), theme.shell.plate);
        }
    }

    #[test]
    fn imported_themes_keep_the_accent_roles() {
        for id in ["catppuccin-mocha", "github-light", "halterio-night"] {
            let variant = ThemeRegistry::builtin().variant(id).unwrap();
            let theme = Theme::from_variant(
                variant,
                AccentSelection::ThemeDefault,
                SurfacePreference::ThemeDefault,
            );
            assert_eq!(theme.code_text, theme.accent, "{id}");
            assert_eq!(theme.busy, theme.accent, "{id}");
            assert_eq!(theme.glyph.mid, theme.accent, "{id}");
            assert_eq!(theme.shell.prose_marker, theme.accent, "{id}");
            assert!(!theme.has_brand_plate(), "{id}");
            assert_eq!(theme.shell.plate, theme.accent_strong, "{id}");
            assert_eq!(theme.on_primary_plate(), theme.on_accent, "{id}");
        }
    }

    /// Every preset accent reads as text on Halterio Dark's gray planes.
    #[test]
    fn preset_accents_read_on_the_gray_dark_planes() {
        for accent in AccentColor::ALL {
            let theme = Theme::dark_with_accent(accent);
            for plane in [theme.bg, theme.surface, theme.surface_card] {
                assert!(contrast_ratio(theme.accent, plane) >= 4.5, "{accent:?}");
            }
            assert!(contrast_ratio(theme.on_accent, theme.accent_strong) >= 4.0, "{accent:?}");
            if !theme.has_brand_plate() {
                assert_eq!(theme.shell.plate, theme.accent_strong, "{accent:?}");
            }
            // Halterio Light keeps every preset exactly as derived.
            let light = Theme::light_with_accent(accent);
            let variant = ThemeRegistry::builtin().variant("halterio-light").unwrap();
            let derived = variant.accent_for(AccentSelection::Preset(accent.into()));
            assert_eq!(light.accent, model_color(derived.primary), "{accent:?}");
        }
    }

    #[test]
    fn running_stays_periwinkle_under_a_preset_accent() {
        let violet = Theme::dark_with_accent(AccentColor::Violet);
        assert_eq!(violet.busy, Theme::dark().busy);
        assert_ne!(violet.accent, Theme::dark().accent);
    }
}
