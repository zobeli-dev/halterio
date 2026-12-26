//! Paint tokens for the redesigned sidebar and shell (sidebar-redesign.md §4),
//! resolved from [`halterio_theme::ShellRoles`]. Colors only; layout never
//! reads them.

use gpui::Hsla;
use halterio_theme::{AccentSelection, ShellRoles, ThemeRegistry, ThemeVariant};

use super::{AccentColor, Appearance, model_color};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellPaint {
    /// Whether the variant authors its own sidebar (gradient, nav fills).
    /// Themes that don't keep the inherited translucent sidebar wash and
    /// glass hovers, which is what frost needs.
    pub authored_sidebar: bool,
    pub sidebar_top: Hsla,
    pub sidebar_bottom: Hsla,
    pub nav_active: Hsla,
    pub nav_hover: Hsla,
    pub row_selected: Hsla,
    pub row_selected_border: Hsla,
    pub status_running: Hsla,
    pub status_attention: Hsla,
    pub status_error: Hsla,
    pub diff_add: Hsla,
    pub diff_del: Hsla,
    pub meter_ok: Hsla,
    pub meter_warn: Hsla,
    pub meter_critical: Hsla,
    pub dock_bg: Hsla,
    pub dock_border: Hsla,
    pub badge_bg: Hsla,
    pub badge_fg: Hsla,
    pub canvas_bg: Hsla,
    pub canvas_glow_a: Option<Hsla>,
    pub canvas_glow_b: Option<Hsla>,
    /// Whether the variant authors its running status: busy and the working
    /// glyph then follow it instead of the accent (`identity`).
    pub authored_activity: bool,
    /// Inline-code text and wash, and list / quote markers in prose.
    pub code_text: Hsla,
    pub code_wash: Hsla,
    pub prose_marker: Hsla,
    /// The primary-action plate: one flat fill and the content on it. The
    /// solid accent unless the theme authors its own plate.
    pub plate: Hsla,
    pub plate_on: Hsla,
    /// Whether the plate is the theme's authored brand plate (Halterio and
    /// Graphite with their own accent), not the solid accent.
    pub brand_plate: bool,
}

impl ShellPaint {
    pub(super) fn from_variant(variant: &ThemeVariant, accent: AccentSelection) -> Self {
        let authored = &variant.shell_roles;
        let mut paint = Self::from_roles(variant.resolved_shell_roles(accent));
        paint.authored_sidebar = authored.sidebar_top.is_some()
            || authored.sidebar_bottom.is_some()
            || authored.nav_active.is_some()
            || authored.nav_hover.is_some();
        paint.authored_activity = authored.status_running.is_some();
        paint.brand_plate = authored
            .plate
            .is_some_and(|plate| model_color(plate) == paint.plate);
        paint
    }

    /// The hand-tuned Halterio themes paint the built-in Halterio variant's
    /// roles, with running status in the chosen accent.
    pub(super) fn halterio(appearance: Appearance, accent: AccentColor) -> Self {
        let id = match appearance {
            Appearance::Dark => "halterio-dark",
            Appearance::Light => "halterio-light",
        };
        let registry = ThemeRegistry::active();
        let variant = registry
            .variant(id)
            .expect("the built-in registry contains both Halterio appearances");
        Self::from_variant(variant, AccentSelection::Preset(accent.into()))
    }

    fn from_roles(roles: ShellRoles) -> Self {
        Self {
            authored_sidebar: false,
            sidebar_top: model_color(roles.sidebar_top),
            sidebar_bottom: model_color(roles.sidebar_bottom),
            nav_active: model_color(roles.nav_active),
            nav_hover: model_color(roles.nav_hover),
            row_selected: model_color(roles.row_selected),
            row_selected_border: model_color(roles.row_selected_border),
            status_running: model_color(roles.status_running),
            status_attention: model_color(roles.status_attention),
            status_error: model_color(roles.status_error),
            diff_add: model_color(roles.diff_add),
            diff_del: model_color(roles.diff_del),
            meter_ok: model_color(roles.meter_ok),
            meter_warn: model_color(roles.meter_warn),
            meter_critical: model_color(roles.meter_critical),
            dock_bg: model_color(roles.dock_bg),
            dock_border: model_color(roles.dock_border),
            badge_bg: model_color(roles.badge_bg),
            badge_fg: model_color(roles.badge_fg),
            canvas_bg: model_color(roles.canvas_bg),
            canvas_glow_a: roles.canvas_glow_a.map(model_color),
            canvas_glow_b: roles.canvas_glow_b.map(model_color),
            authored_activity: false,
            code_text: model_color(roles.code_text),
            code_wash: model_color(roles.code_wash),
            prose_marker: model_color(roles.prose_marker),
            plate: model_color(roles.plate),
            plate_on: model_color(roles.plate_on),
            brand_plate: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Theme;
    use super::*;
    use halterio_theme::SurfacePreference;

    #[test]
    fn halterio_paints_its_own_sidebar_and_two_glows() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let theme = Theme::for_appearance(appearance);
            assert_eq!(theme.shell.status_attention.a, 1.0);
            assert!(theme.shell.authored_sidebar);
            assert!(theme.shell.authored_activity);
            assert_ne!(theme.shell.sidebar_top, theme.shell.sidebar_bottom);
            assert!(theme.shell.canvas_glow_a.is_some());
            assert!(theme.shell.canvas_glow_b.is_some());
        }
    }

    #[test]
    fn graphite_keeps_the_inherited_sidebar() {
        for (appearance, id) in [
            (Appearance::Dark, "halterio-graphite"),
            (Appearance::Light, "halterio-graphite-light"),
        ] {
            let theme = Theme::for_selection(
                appearance,
                id,
                AccentSelection::ThemeDefault,
                SurfacePreference::ThemeDefault,
            );
            assert_eq!(&*theme.variant_id, id);
            assert!(!theme.shell.authored_sidebar);
            assert!(theme.shell.authored_activity);
            assert!(theme.shell.canvas_glow_a.is_none());
            assert_eq!(theme.surface_treatment, halterio_theme::SurfaceTreatment::Frosted);
        }
    }

    #[test]
    fn night_paints_its_authored_shell() {
        let theme = Theme::for_selection(
            Appearance::Dark,
            "halterio-night",
            AccentSelection::ThemeDefault,
            SurfacePreference::ThemeDefault,
        );
        assert_eq!(&*theme.variant_id, "halterio-night");
        assert!(theme.shell.authored_sidebar);
        assert_ne!(theme.shell.sidebar_top, theme.shell.sidebar_bottom);
        assert!(theme.shell.canvas_glow_a.is_some());
        assert!(theme.shell.canvas_glow_b.is_some());
    }

    #[test]
    fn authored_running_status_ignores_the_accent_preset() {
        let amber = Theme::for_preferences(Appearance::Dark, AccentColor::default());
        let violet = Theme::for_preferences(Appearance::Dark, AccentColor::Violet);
        assert_eq!(violet.shell.status_running, amber.shell.status_running);
        assert_ne!(violet.accent, amber.accent);
    }

    #[test]
    fn derived_running_status_follows_the_accent_preset() {
        let theme = |accent: AccentColor| {
            Theme::for_selection(
                Appearance::Dark,
                "dracula",
                AccentSelection::Preset(accent.into()),
                SurfacePreference::ThemeDefault,
            )
        };
        let (amber, violet) = (theme(AccentColor::Halterio), theme(AccentColor::Violet));
        assert!(!amber.shell.authored_activity);
        assert_ne!(violet.shell.status_running, amber.shell.status_running);
    }
}
