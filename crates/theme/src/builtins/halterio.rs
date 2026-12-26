//! Halterio's own families (docs/design/halterio-identity.md §2).
//!
//! - **Halterio** is the "Wings" identity taken from the app icon. Dark is a
//!   calm Dracula-like gray (the owner's call, 2026-11-12: the first indigo
//!   dark read as too blue; dark blue is Halterio Night, near-black is
//!   Graphite). The sidebar is a quiet step darker than the content, `shell`
//!   is the plane the window paints behind content and `background` the
//!   editor/panel plane, one step deeper in dark, white in light. Light keeps
//!   the tile's indigo tint. The accent is the brand amber and "running" is
//!   periwinkle.
//! - **Graphite** keeps the inherited charcoal palette exactly, with the brand
//!   accent and the same accent discipline, so nobody loses the old look.
//!
//! Both families share one accent discipline, authored here as roles rather
//! than at call sites: amber is for the primary action and "Needs you" only,
//! running is periwinkle (a deep indigo in light), inline code is text on a
//! neutral wash, and list markers are muted.

use super::{ANSI_DARK, ANSI_LIGHT, Seeds, c, resolve, seal, source};
use crate::{
    AccentRoles, Appearance, Color, ShellRoleOverrides, SurfaceTreatment, ThemeVariant, brand,
};

const URL: &str = "https://github.com/zobeli-dev/halterio";

/// The brand amber, at the lightness each appearance can carry: about
/// `oklch(0.79 0.17 64)` on the dark gray plane, a deep amber-orange that
/// clears AA as text on the light paper and shell.
const ACCENT_DARK: &str = "#ff9f23";
const ACCENT_LIGHT: &str = "#b74700";
/// "Running" in light: a deep indigo, the periwinkle's text-safe sibling.
const RUNNING_LIGHT: &str = "#4243b0";
/// "Needs you" in light: the brand amber, darkened until the sidebar's
/// small "Needs you" label reads at 4.5:1 on every sidebar fill, hue halfway
/// between the accent and warning.
const ATTENTION_LIGHT: &str = "#8a5200";

pub(super) fn halterio_dark() -> ThemeVariant {
    let seed = Seeds {
        id: "halterio-dark",
        family_id: "halterio",
        name: "Halterio Dark",
        appearance: Appearance::Dark,
        treatment: SurfaceTreatment::Opaque,
        background: "#21222c",
        shell: "#282a36",
        raised: "#3b3e4f",
        card: "#2e303d",
        text: "#f4f5fa",
        muted: "#c3c6d8",
        // Lifted from #9ea1b8 so faint text clears 4.5:1 on `raised` too.
        faint: "#a7aac1",
        accent: ACCENT_DARK,
        // Lifted from #f87171 so error text clears 4.5:1 on dialogs,
        // popovers, the composer and raised chips.
        danger: "#fc8888",
        warning: "#facc15",
        success: "#34d399",
        terminal_background: "#21222c",
        ansi: ANSI_DARK,
        syntax: [
            "#9599b3", "#9b8ef8", "#34d399", "#facc15", "#c084fc", "#60a5fa", "#f472b6", "#f4f5fa",
            "#a7abc2", "#f472b6", "#22d3ee", "#fc8888",
        ],
        source: source("halterio-dark", "native", URL, "wings-2", "MIT"),
    };
    let shell = ShellRoleOverrides {
        // A quiet step darker than the content, almost flat.
        sidebar_top: Some(c("#22232d")),
        sidebar_bottom: Some(c("#1e1f28")),
        nav_active: Some(c("#ffffff14")),
        nav_hover: Some(c("#ffffff0a")),
        row_selected: Some(c("#ffffff10")),
        row_selected_border: Some(c("#ffffff1f")),
        // Fainter than on the old ink plane: on gray, stronger amber turns
        // the plane brown.
        canvas_glow_a: Some(brand::AMBER.with_alpha(0.07)),
        canvas_glow_b: Some(brand::PERIWINKLE.with_alpha(0.05)),
        ..ShellRoleOverrides::default()
    };
    let mut variant = wings(seed, shell);
    // The composer plate: raised at 64% over background (#323442), between
    // card and raised.
    variant.colors.input = variant.colors.raised.with_alpha(0.64);
    seal(variant)
}

pub(super) fn halterio_light() -> ThemeVariant {
    let seed = Seeds {
        id: "halterio-light",
        family_id: "halterio",
        name: "Halterio Light",
        appearance: Appearance::Light,
        treatment: SurfaceTreatment::Opaque,
        background: "#ffffff",
        shell: "#f6f6fb",
        raised: "#e3e5f2",
        card: "#ffffff",
        text: "#141436",
        muted: "#444865",
        // Darkened from #636783 so faint text clears 4.5:1 on the sidebar's
        // lower fill and on `raised` too.
        faint: "#606480",
        accent: ACCENT_LIGHT,
        danger: "#dc2626",
        warning: "#896600",
        success: "#187a3b",
        terminal_background: "#fafafc",
        ansi: ANSI_LIGHT,
        syntax: [
            "#636783", "#5b43e8", "#187a3b", "#955902", "#7e22ce", "#205bdf", "#be185d", "#141436",
            "#4a4d6b", "#be185d", "#0e7490", "#b91c1c",
        ],
        source: source("halterio-light", "native", URL, "wings-1", "MIT"),
    };
    let ink = |alpha: f32| brand::INK.with_alpha(alpha);
    let shell = ShellRoleOverrides {
        sidebar_top: Some(c("#edeef8")),
        sidebar_bottom: Some(c("#e4e6f3")),
        nav_active: Some(ink(0.07)),
        nav_hover: Some(ink(0.04)),
        row_selected: Some(ink(0.06)),
        row_selected_border: Some(ink(0.12)),
        canvas_glow_a: Some(brand::AMBER.with_alpha(0.14)),
        canvas_glow_b: Some(c("#6366f1").with_alpha(0.09)),
        ..ShellRoleOverrides::default()
    };
    let mut variant = wings(seed, shell);
    // Hairlines and washes carry the Ink hue instead of pure black.
    let colors = &mut variant.colors;
    colors.hover = ink(0.06);
    colors.border = ink(0.12);
    colors.border_strong = ink(0.22);
    colors.solid = colors.text;
    colors.on_solid = Color::WHITE;
    seal(variant)
}

/// The inherited charcoal Halterio Dark, unchanged except for the accent.
pub(super) fn graphite_dark() -> ThemeVariant {
    let seed = Seeds {
        id: "halterio-graphite",
        family_id: "halterio-graphite",
        name: "Graphite",
        appearance: Appearance::Dark,
        treatment: SurfaceTreatment::Frosted,
        background: "#060606",
        shell: "#0d0d0d",
        raised: "#343438",
        card: "#0e0e0e",
        text: "#e8e8ea",
        muted: "#a9a9ae",
        // Lifted from #85858a so faint text clears 4.5:1 on `raised`
        // (popovers, chips), not only on the near-black planes.
        faint: "#9d9da2",
        accent: ACCENT_DARK,
        danger: "#f87171",
        warning: "#facc15",
        success: "#34d399",
        terminal_background: "#090909",
        ansi: ANSI_DARK,
        syntax: [
            "#92929a", "#8b7cf6", "#34d399", "#facc15", "#c084fc", "#60a5fa", "#f472b6", "#e8e8ea",
            "#a1a1aa", "#f472b6", "#22d3ee", "#f87171",
        ],
        source: source("halterio-graphite", "native", URL, "d138049", "MIT"),
    };
    seal(discipline(resolve(seed, ShellRoleOverrides::default())))
}

/// The inherited Halterio Light, unchanged except for the accent.
pub(super) fn graphite_light() -> ThemeVariant {
    let seed = Seeds {
        id: "halterio-graphite-light",
        family_id: "halterio-graphite",
        name: "Graphite Light",
        appearance: Appearance::Light,
        treatment: SurfaceTreatment::Frosted,
        background: "#ffffff",
        shell: "#f3f3f5",
        raised: "#ededf0",
        card: "#ffffff",
        text: "#303035",
        muted: "#62626a",
        // Darkened from #797981 so faint text clears 4.5:1 on the shell and
        // `raised`.
        faint: "#6a6a72",
        accent: ACCENT_LIGHT,
        danger: "#dc2626",
        warning: "#a16207",
        success: "#15803d",
        terminal_background: "#fafafa",
        ansi: ANSI_LIGHT,
        syntax: [
            "#6b7280", "#5b43e8", "#15803d", "#a16207", "#7e22ce", "#2563eb", "#be185d", "#303035",
            "#52525b", "#be185d", "#0e7490", "#b91c1c",
        ],
        source: source("halterio-graphite-light", "native", URL, "d138049", "MIT"),
    };
    seal(discipline(resolve(seed, ShellRoleOverrides::default())))
}

/// A Halterio variant before its final hash: seeds, authored shell and the
/// shared accent discipline. Callers that adjust further seal it themselves.
fn wings(seed: Seeds<'_>, shell: ShellRoleOverrides) -> ThemeVariant {
    discipline(resolve(seed, shell))
}

/// Accent discipline shared by Halterio and Graphite (identity §2): Ink on
/// the amber, amber only for the primary action and "Needs you", periwinkle
/// for running, neutral inline code, muted list markers and a cool diff-hunk
/// wash.
fn discipline(mut variant: ThemeVariant) -> ThemeVariant {
    let dark = variant.appearance.is_dark();
    let colors = &variant.colors;
    variant.accent = AccentRoles::derive_with_label(
        variant.accent.primary,
        variant.appearance,
        colors.background,
        brand::INK,
    );
    // Diff hunk headers take a cool wash, not the amber.
    variant.colors.diff_hunk = if dark {
        brand::PERIWINKLE.with_alpha(0.08)
    } else {
        brand::INK.with_alpha(0.05)
    };
    let colors = &variant.colors;
    let roles = &mut variant.shell_roles;
    roles.status_running = Some(if dark {
        brand::PERIWINKLE
    } else {
        c(RUNNING_LIGHT)
    });
    roles.status_attention = Some(if dark {
        brand::AMBER
    } else {
        c(ATTENTION_LIGHT)
    });
    roles.status_error = Some(colors.danger);
    roles.code_text = Some(colors.text);
    roles.code_wash = Some(if dark {
        Color::WHITE.with_alpha(0.07)
    } else {
        brand::INK.with_alpha(0.055)
    });
    roles.prose_marker = Some(colors.text_muted);
    // One flat amber plate in both appearances, never a gradient.
    roles.plate = Some(brand::PLATE);
    roles.plate_on = Some(brand::INK);
    variant
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccentPreset, AccentSelection, ThemeRegistry};

    fn variant(id: &str) -> &'static ThemeVariant {
        ThemeRegistry::builtin().variant(id).unwrap()
    }

    fn hue(color: Color) -> f32 {
        let [r, g, b] = [color.r, color.g, color.b].map(|v| v as f32 / 255.0);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        let sector = if max == r {
            ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        };
        sector * 60.0
    }

    fn hue_gap(a: Color, b: Color) -> f32 {
        let gap = (hue(a) - hue(b)).abs();
        gap.min(360.0 - gap)
    }

    /// The light repaint must not cost legibility: every text tone keeps at
    /// least the contrast the inherited palette (now Graphite Light) had.
    #[test]
    fn halterio_light_text_is_at_least_as_legible_as_graphite_light() {
        let (new, old) = (variant("halterio-light"), variant("halterio-graphite-light"));
        for (role, pick) in [
            ("text", (|c: &crate::ThemeColors| c.text) as fn(&crate::ThemeColors) -> Color),
            ("muted", |c| c.text_muted),
            ("faint", |c| c.text_faint),
        ] {
            for (surface, on) in [
                ("background", (|c: &crate::ThemeColors| c.background) as fn(&crate::ThemeColors) -> Color),
                ("shell", |c| c.shell),
            ] {
                let now = pick(&new.colors).contrast(on(&new.colors));
                let before = pick(&old.colors).contrast(on(&old.colors));
                assert!(now >= before, "{role} on {surface}: {now:.2}:1, was {before:.2}:1");
            }
        }
    }

    /// Every opaque plane Halterio Dark paints text on, flattened.
    fn dark_surfaces() -> Vec<(&'static str, Color)> {
        let v = variant("halterio-dark");
        let c = &v.colors;
        let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
        vec![
            ("shell", c.shell),
            ("background", c.background),
            ("card", c.card),
            ("raised", c.raised),
            ("dialog", c.dialog),
            ("popover", c.overlay),
            ("input on background", c.input.blend_over(c.background)),
            ("input on shell", c.input.blend_over(c.shell)),
            ("sidebar top", roles.sidebar_top),
            ("sidebar bottom", roles.sidebar_bottom),
            ("selected row", roles.row_selected.blend_over(roles.sidebar_top)),
        ]
    }

    /// The gray dark plane is lighter than the old ink one, so contrast is
    /// held to absolute floors instead of to Graphite's: text 12:1 and muted
    /// 7:1 on the content planes, and faint, muted and every status colour
    /// at 4.5:1 as text wherever they are painted.
    #[test]
    fn halterio_dark_text_meets_absolute_floors() {
        let v = variant("halterio-dark");
        let c = &v.colors;
        for plane in [c.shell, c.background] {
            assert!(c.text.contrast(plane) >= 12.0, "text on {plane}");
            assert!(c.text_muted.contrast(plane) >= 7.0, "muted on {plane}");
        }
        let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
        for (surface, on) in dark_surfaces() {
            for (role, tone) in [
                ("text", c.text),
                ("muted", c.text_muted),
                ("faint", c.text_faint),
                ("accent", v.accent.primary),
                ("running", roles.status_running),
                ("needs you", roles.status_attention),
                ("danger", c.danger),
                ("warning", c.warning),
                ("success", c.success),
            ] {
                let ratio = tone.contrast(on);
                assert!(ratio >= 4.5, "{role} on {surface}: {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn the_amber_accent_stays_apart_from_warning_and_danger() {
        for id in [
            "halterio-dark",
            "halterio-light",
            "halterio-graphite",
            "halterio-graphite-light",
        ] {
            let v = variant(id);
            let accent = v.accent.primary;
            assert!(hue_gap(accent, v.colors.warning) >= 12.0, "{id} accent vs warning");
            assert!(hue_gap(accent, v.colors.danger) >= 20.0, "{id} accent vs danger");
            assert!(accent.contrast(v.colors.background) >= 4.5, "{id} accent as text");
            assert!(accent.contrast(v.colors.shell) >= 4.5, "{id} accent on shell");
        }
    }

    #[test]
    fn ink_sits_on_the_dark_amber_and_on_the_plate() {
        for id in ["halterio-dark", "halterio-graphite"] {
            let v = variant(id);
            assert_eq!(v.accent.on, brand::INK, "{id}");
            assert!(v.accent.on.contrast(v.accent.strong) >= 4.5);
        }
        // The Halterio preset puts Ink on its fills on any theme.
        let dracula = variant("dracula");
        let preset = dracula.accent_for(AccentSelection::Preset(AccentPreset::Halterio));
        assert_eq!(preset.on, brand::INK);
        for id in ["halterio-dark", "halterio-light"] {
            let roles = variant(id).resolved_shell_roles(AccentSelection::ThemeDefault);
            assert_eq!(roles.plate, brand::PLATE);
            assert_eq!(roles.plate_on, brand::INK);
            assert!(roles.plate_on.contrast(roles.plate) >= 4.5);
        }
    }

    /// The brand plate belongs to the brand accent: with another preset the
    /// primary action is the solid accent with its own label, like the caret
    /// and focus ring. The Halterio preset is the theme's own accent here.
    #[test]
    fn a_preset_accent_replaces_the_brand_plate() {
        for id in [
            "halterio-dark",
            "halterio-light",
            "halterio-graphite",
            "halterio-graphite-light",
        ] {
            let v = variant(id);
            let own = v.resolved_shell_roles(AccentSelection::Preset(AccentPreset::Halterio));
            assert_eq!(own.plate, brand::PLATE, "{id}");
            assert_eq!(own.plate_on, brand::INK, "{id}");
            for preset in AccentPreset::ALL.into_iter().filter(|p| *p != AccentPreset::Halterio) {
                let selection = AccentSelection::Preset(preset);
                let accent = v.accent_for(selection);
                let roles = v.resolved_shell_roles(selection);
                assert_eq!(roles.plate, accent.strong, "{id} {preset:?}");
                assert_eq!(roles.plate_on, accent.on, "{id} {preset:?}");
            }
        }
    }

    #[test]
    fn statuses_read_on_every_shell_surface() {
        for id in ["halterio-dark", "halterio-light"] {
            let v = variant(id);
            let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
            for surface in [v.colors.background, roles.sidebar_top, roles.sidebar_bottom] {
                assert!(roles.status_running.contrast(surface) >= 3.0, "{id} running");
                assert!(roles.status_attention.contrast(surface) >= 3.0, "{id} needs you");
            }
            assert!(hue_gap(roles.status_running, v.accent.primary) > 120.0);
            assert_eq!(roles.code_text, v.colors.text);
            assert_eq!(roles.prose_marker, v.colors.text_muted);
        }
    }

    /// "Needs you" is small label text in the light sidebar: AA on both ends
    /// of its gradient and on the selected row, and still its own amber,
    /// apart from warning and the accent.
    #[test]
    fn light_needs_you_reads_as_sidebar_text() {
        let v = variant("halterio-light");
        let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
        let attention = roles.status_attention;
        for fill in [roles.sidebar_top, roles.sidebar_bottom] {
            for surface in [fill, roles.row_selected.blend_over(fill)] {
                let ratio = attention.contrast(surface);
                assert!(ratio >= 4.5, "needs you on {surface}: {ratio:.2}:1");
            }
        }
        assert!(hue_gap(attention, v.colors.warning) >= 8.0, "needs you vs warning");
        assert!(hue_gap(attention, v.accent.primary) >= 8.0, "needs you vs accent");
    }

    /// Light neutrals carry the tile's indigo hue at low chroma: blue leads,
    /// and the channel spread stays small enough to read as tinted.
    #[test]
    fn halterio_light_neutrals_are_indigo_tinted_not_saturated() {
        let c = &variant("halterio-light").colors;
        // Content panels and cards stay pure white; the tint is in the
        // shell, plates and text.
        for color in [c.shell, c.raised, c.text, c.text_muted] {
            assert!(color.b > color.r && color.b > color.g, "{color} is not indigo");
            let spread = color.b as i32 - color.r.min(color.g) as i32;
            assert!(spread <= 36, "{color} is too saturated ({spread})");
        }
    }

    /// Dark is a Dracula-like gray, not blue: cool by a hair, with every
    /// plane's channel spread kept small (dark blue is Halterio Night). The
    /// sidebar is a quiet step darker than the content, not the indigo tile.
    #[test]
    fn halterio_dark_is_gray_not_blue() {
        let v = variant("halterio-dark");
        let c = &v.colors;
        let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
        for color in [
            c.shell,
            c.background,
            c.card,
            c.raised,
            c.dialog,
            c.overlay,
            roles.sidebar_top,
            roles.sidebar_bottom,
        ] {
            let spread = color.b as i32 - color.r.min(color.g) as i32;
            assert!((0..=20).contains(&spread), "{color} is not a neutral gray ({spread})");
        }
        for tile in [brand::TILE_TOP, brand::TILE_BOTTOM] {
            assert_ne!(roles.sidebar_top, tile);
            assert_ne!(roles.sidebar_bottom, tile);
        }
        let luminance = |color: Color| color.contrast(Color::BLACK);
        assert!(luminance(roles.sidebar_top) < luminance(c.shell));
        assert!(luminance(roles.sidebar_bottom) < luminance(roles.sidebar_top));
        // Elevation still steps up: content, card, input, raised.
        let input = c.input.blend_over(c.background);
        assert!(luminance(c.shell) < luminance(c.card));
        assert!(luminance(c.card) < luminance(input));
        assert!(luminance(input) < luminance(c.raised));
    }

    /// Faint is the quiet text tone the UI uses instead of fading muted
    /// (docs/design/halterio-identity.md §2): in every first-party theme it
    /// reads at 4.5:1 on each plane text is painted on.
    #[test]
    fn faint_text_reads_at_4_5_on_every_plane_of_the_first_party_themes() {
        for id in [
            "halterio-dark",
            "halterio-light",
            "halterio-graphite",
            "halterio-graphite-light",
            "halterio-night",
            "halterio-night-light",
        ] {
            let v = variant(id);
            let c = &v.colors;
            let roles = v.resolved_shell_roles(AccentSelection::ThemeDefault);
            for (surface, on) in [
                ("shell", c.shell),
                ("background", c.background),
                ("card", c.card),
                ("raised", c.raised),
                ("dialog", c.dialog),
                ("popover", c.overlay),
                ("sidebar top", roles.sidebar_top),
                ("sidebar bottom", roles.sidebar_bottom),
            ] {
                let ratio = c.text_faint.contrast(on);
                assert!(ratio >= 4.5, "{id}: faint on {surface} is {ratio:.2}:1");
            }
        }
    }
}
