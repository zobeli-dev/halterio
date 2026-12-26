//! Shell roles: the sidebar, nav, thread-row, usage-dock and new-thread canvas
//! colors from the sidebar redesign (docs/design/sidebar-redesign.md §4).
//!
//! A variant may author any of them in [`ShellRoleOverrides`]; every role it
//! leaves out is derived from the variant's existing roles, so imported VS Code
//! themes and older custom-library entries render the new shell without
//! knowing it exists.

use serde::{Deserialize, Serialize};

use crate::{AccentSelection, Color, ThemeVariant};

/// Authored shell roles. `None` means "derive from the variant".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShellRoleOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_top: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_bottom: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_active: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_hover: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_selected: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_selected_border: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_running: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_attention: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_error: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_add: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_del: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter_ok: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter_warn: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter_critical: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dock_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dock_border: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_fg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas_glow_a: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas_glow_b: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_wash: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prose_marker: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plate: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plate_on: Option<Color>,
}

impl ShellRoleOverrides {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Fully resolved shell roles for one variant and accent selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellRoles {
    /// Top and bottom stops of the sidebar's vertical gradient.
    pub sidebar_top: Color,
    pub sidebar_bottom: Color,
    /// Primary-nav fills: the active route's row and a hovered row.
    pub nav_active: Color,
    pub nav_hover: Color,
    /// The selected thread row's fill and 1px border.
    pub row_selected: Color,
    pub row_selected_border: Color,
    /// Thread status pills: running, needs you, failed.
    pub status_running: Color,
    pub status_attention: Color,
    pub status_error: Color,
    /// `+adds -dels` on thread rows.
    pub diff_add: Color,
    pub diff_del: Color,
    /// Usage meter bands: under 70%, 70–90%, 90% and up.
    pub meter_ok: Color,
    pub meter_warn: Color,
    pub meter_critical: Color,
    /// The provider usage dock card.
    pub dock_bg: Color,
    pub dock_border: Color,
    /// Count pills (Pull requests, Settled).
    pub badge_bg: Color,
    pub badge_fg: Color,
    /// New-thread canvas plane and its two optional soft glows (top right,
    /// bottom). Themes without glows paint none.
    pub canvas_bg: Color,
    pub canvas_glow_a: Option<Color>,
    pub canvas_glow_b: Option<Color>,
    /// Inline-code text and the wash behind it.
    pub code_text: Color,
    pub code_wash: Color,
    /// List bullets, ordered-list numbers and the blockquote rail.
    pub prose_marker: Color,
    /// The primary-action plate: one flat fill carrying `plate_on`. Without
    /// an authored plate, or when the person paints with an accent other
    /// than the theme's own, it is the solid accent with its on-accent
    /// colour.
    pub plate: Color,
    pub plate_on: Color,
}

impl ThemeVariant {
    /// Resolve the shell roles, authored values first and derived fallbacks
    /// for the rest. `accent` is the selection the UI is painting with, so a
    /// preset accent also recolors derived accent roles (running status).
    pub fn resolved_shell_roles(&self, accent: AccentSelection) -> ShellRoles {
        let o = &self.shell_roles;
        let colors = &self.colors;
        let accent_roles = self.accent_for(accent);
        // An authored plate belongs to the theme's own accent: a preset
        // that changes the accent (Violet on Halterio) takes the solid
        // accent plate, like the caret and focus ring do.
        let own_accent = match accent {
            AccentSelection::ThemeDefault => true,
            AccentSelection::Preset(_) => accent_roles == self.accent,
        };
        let plate = |authored: Option<Color>| authored.filter(|_| own_accent);
        let wash = |alpha: f32| {
            let tone = if self.appearance.is_dark() {
                Color::WHITE
            } else {
                Color::BLACK
            };
            tone.with_alpha(alpha)
        };
        ShellRoles {
            sidebar_top: o.sidebar_top.unwrap_or(colors.shell),
            sidebar_bottom: o.sidebar_bottom.unwrap_or(colors.shell),
            nav_active: o.nav_active.unwrap_or_else(|| wash(0.08)),
            nav_hover: o.nav_hover.unwrap_or_else(|| wash(0.04)),
            row_selected: o.row_selected.unwrap_or_else(|| wash(0.06)),
            row_selected_border: o.row_selected_border.unwrap_or(colors.border),
            status_running: o.status_running.unwrap_or(accent_roles.primary),
            status_attention: o.status_attention.unwrap_or(colors.warning),
            status_error: o.status_error.unwrap_or(colors.danger),
            diff_add: o.diff_add.unwrap_or(colors.diff_add),
            diff_del: o.diff_del.unwrap_or(colors.diff_delete),
            meter_ok: o.meter_ok.unwrap_or(colors.success),
            meter_warn: o.meter_warn.unwrap_or(colors.warning),
            meter_critical: o.meter_critical.unwrap_or(colors.danger),
            dock_bg: o.dock_bg.unwrap_or(colors.overlay),
            dock_border: o.dock_border.unwrap_or(colors.border),
            badge_bg: o.badge_bg.unwrap_or_else(|| wash(0.10)),
            badge_fg: o.badge_fg.unwrap_or(colors.text),
            canvas_bg: o.canvas_bg.unwrap_or(colors.background),
            canvas_glow_a: o.canvas_glow_a,
            canvas_glow_b: o.canvas_glow_b,
            code_text: o.code_text.unwrap_or(accent_roles.primary),
            code_wash: o.code_wash.unwrap_or(accent_roles.wash),
            prose_marker: o.prose_marker.unwrap_or(accent_roles.primary),
            plate: plate(o.plate).unwrap_or(accent_roles.strong),
            plate_on: plate(o.plate_on).unwrap_or(accent_roles.on),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccentPreset, ThemeRegistry};

    fn variant(id: &str) -> ThemeVariant {
        ThemeRegistry::builtin().variant(id).unwrap().clone()
    }

    #[test]
    fn unauthored_roles_derive_from_the_variant() {
        let dracula = variant("dracula");
        assert!(dracula.shell_roles.is_empty());
        let roles = dracula.resolved_shell_roles(AccentSelection::ThemeDefault);
        let colors = &dracula.colors;
        assert_eq!(roles.sidebar_top, colors.shell);
        assert_eq!(roles.sidebar_bottom, colors.shell);
        assert_eq!(roles.nav_active, Color::WHITE.with_alpha(0.08));
        assert_eq!(roles.nav_hover, Color::WHITE.with_alpha(0.04));
        assert_eq!(roles.row_selected, Color::WHITE.with_alpha(0.06));
        assert_eq!(roles.row_selected_border, colors.border);
        assert_eq!(roles.status_running, dracula.accent.primary);
        assert_eq!(roles.status_attention, colors.warning);
        assert_eq!(roles.status_error, colors.danger);
        assert_eq!(roles.diff_add, colors.diff_add);
        assert_eq!(roles.diff_del, colors.diff_delete);
        assert_eq!(roles.meter_ok, colors.success);
        assert_eq!(roles.meter_warn, colors.warning);
        assert_eq!(roles.meter_critical, colors.danger);
        assert_eq!(roles.dock_bg, colors.overlay);
        assert_eq!(roles.dock_border, colors.border);
        assert_eq!(roles.badge_bg, Color::WHITE.with_alpha(0.10));
        assert_eq!(roles.badge_fg, colors.text);
        assert_eq!(roles.canvas_bg, colors.background);
        assert_eq!(roles.canvas_glow_a, None);
        assert_eq!(roles.canvas_glow_b, None);
        assert_eq!(roles.code_text, dracula.accent.primary);
        assert_eq!(roles.code_wash, dracula.accent.wash);
        assert_eq!(roles.prose_marker, dracula.accent.primary);
        assert_eq!(roles.plate, dracula.accent.strong);
        assert_eq!(roles.plate_on, dracula.accent.on);
    }

    #[test]
    fn light_variants_wash_with_black() {
        let roles = variant("github-light").resolved_shell_roles(AccentSelection::ThemeDefault);
        assert_eq!(roles.nav_active, Color::BLACK.with_alpha(0.08));
        assert_eq!(roles.badge_bg, Color::BLACK.with_alpha(0.10));
    }

    #[test]
    fn derived_running_status_follows_a_preset_accent() {
        let dracula = variant("dracula");
        let preset = AccentSelection::Preset(AccentPreset::Violet);
        assert_eq!(
            dracula.resolved_shell_roles(preset).status_running,
            dracula.accent_for(preset).primary
        );
    }

    #[test]
    fn authored_roles_win_over_fallbacks() {
        let mut dracula = variant("dracula");
        let navy: Color = "#0F1C40".parse().unwrap();
        dracula.shell_roles.sidebar_top = Some(navy);
        dracula.shell_roles.canvas_glow_a = Some(navy);
        let roles = dracula.resolved_shell_roles(AccentSelection::ThemeDefault);
        assert_eq!(roles.sidebar_top, navy);
        assert_eq!(roles.sidebar_bottom, dracula.colors.shell);
        assert_eq!(roles.canvas_glow_a, Some(navy));
    }

    #[test]
    fn empty_overrides_stay_out_of_the_serialized_variant() {
        let dracula = variant("dracula");
        let json = serde_json::to_value(&dracula).unwrap();
        assert!(json.get("shellRoles").is_none());
        let roundtrip: ThemeVariant = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, dracula);
    }

    #[test]
    fn authored_overrides_round_trip() {
        let night = variant("halterio-night");
        assert!(!night.shell_roles.is_empty());
        let json = serde_json::to_string(&night).unwrap();
        let roundtrip: ThemeVariant = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, night);
    }
}
