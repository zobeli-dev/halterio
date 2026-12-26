//! The app's theme as a page sees it: the CSS variables `show_html` promises
//! agents (docs/design/inline-html.md §2), injected from the private world at
//! document start, so the page's stored bytes stay the agent's and its own
//! CSS still wins.

use crate::theme::Theme;
use gpui::{Hsla, SharedString};
use std::{
    fmt::Write as _,
    hash::{Hash, Hasher},
    sync::Arc,
};

/// The app's theme as a page sees it.
#[derive(Clone, PartialEq)]
pub struct PageTheme {
    /// `:root{…}` and base rules; the variables in §2.
    pub css: Arc<str>,
    pub dark: bool,
    /// Hash of `css`; part of a picture's cache key.
    pub key: u64,
}

fn color(color: Hsla) -> String {
    let rgba = color.to_rgb();
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (byte(rgba.r), byte(rgba.g), byte(rgba.b));
    if rgba.a >= 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r},{g},{b},{:.3})", rgba.a.clamp(0.0, 1.0))
    }
}

/// The surface a picture is opaque on, whatever glass the theme has.
fn opaque(mut value: Hsla) -> Hsla {
    value.a = 1.0;
    value
}

/// A font family as a quoted CSS name. Families are the user's own settings,
/// but they end up in a stylesheet.
fn family(name: &SharedString) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !matches!(c, '"' | '\\' | '<' | ';' | '{' | '}') && !c.is_control())
        .collect();
    format!("\"{clean}\"")
}

impl PageTheme {
    pub fn from_theme(theme: &Theme) -> Self {
        let dark = !theme.appearance.is_light();
        let mut css = format!(
            ":root{{color-scheme:{};",
            if dark { "dark" } else { "light" }
        );
        let chart = crate::visuals::chart_series(theme);
        for (name, value) in [
            ("background", opaque(theme.bg)),
            ("foreground", theme.text),
            ("muted", theme.surface_raised),
            ("muted-foreground", theme.text_muted),
            ("card", theme.surface_card),
            ("border", theme.border),
            ("accent", theme.accent_strong),
            ("accent-foreground", theme.on_accent),
            ("destructive", theme.danger),
            ("warning", theme.warning),
            ("success", theme.success),
            ("info", theme.accent),
            ("code-background", theme.code_wash),
        ] {
            let _ = write!(css, "--{name}:{};", color(value));
        }
        for (index, value) in chart.iter().enumerate() {
            let _ = write!(css, "--chart-{}:{};", index + 1, color(*value));
        }
        let _ = write!(
            css,
            "--radius:8px;--font-sans:{},{},system-ui,sans-serif;\
             --font-mono:{},{},ui-monospace,monospace}}",
            family(&theme.font_sans),
            family(&theme.font_sans_fallback),
            family(&theme.font_mono),
            family(&theme.font_mono_fallback),
        );
        css.push_str(
            "html{background:var(--background);color:var(--foreground);\
             font-family:var(--font-sans);font-size:14px;line-height:1.5}\
             code,kbd,pre,samp{font-family:var(--font-mono)}",
        );
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        css.hash(&mut hasher);
        Self {
            css: css.into(),
            dark,
            key: hasher.finish(),
        }
    }

    /// The private-world script that gives a page this theme. Its `<style>`
    /// goes first in the document, so any CSS of the page's comes later and
    /// wins. Chromium runs it before the root element exists; WebKit after.
    ///
    /// A background on the root stops the `body`'s from filling the canvas,
    /// which would leave a frame of the theme's around any page that sets
    /// one. So a page with its own gives the root's up.
    pub(crate) fn world_script(&self) -> Arc<str> {
        let css = serde_json::to_string(&*self.css).unwrap_or_else(|_| "\"\"".into());
        format!(
            r#"(() => {{
  const add = () => {{
    const root = document.documentElement;
    if (!root) return false;
    const style = document.createElement("style");
    style.textContent = {css};
    root.insertBefore(style, root.firstChild);
    document.addEventListener("DOMContentLoaded", () => {{
      const body = getComputedStyle(document.body || root);
      if (body.backgroundColor === "rgba(0, 0, 0, 0)" && body.backgroundImage === "none") return;
      for (const rule of style.sheet.cssRules) {{
        if (rule.selectorText === "html") rule.style.removeProperty("background");
      }}
    }});
    return true;
  }};
  if (!add()) {{
    const observer = new MutationObserver(() => {{ if (add()) observer.disconnect(); }});
    observer.observe(document, {{ childList: true }});
  }}
}})();"#
        )
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_differ_across_themes() {
        let dark = PageTheme::from_theme(&Theme::dark());
        let light = PageTheme::from_theme(&Theme::light());
        assert!(dark.dark);
        assert!(!light.dark);
        assert_ne!(dark.key, light.key);
        assert_ne!(dark.css, light.css);
        assert_eq!(dark.key, PageTheme::from_theme(&Theme::dark()).key);
        assert!(dark == PageTheme::from_theme(&Theme::dark()));
    }

    #[test]
    fn every_promised_variable_is_set() {
        let css = PageTheme::from_theme(&Theme::dark()).css;
        for name in [
            "--background:",
            "--foreground:",
            "--muted:",
            "--muted-foreground:",
            "--card:",
            "--border:",
            "--accent:",
            "--accent-foreground:",
            "--destructive:",
            "--warning:",
            "--success:",
            "--info:",
            "--code-background:",
            "--chart-1:",
            "--chart-2:",
            "--chart-3:",
            "--chart-4:",
            "--chart-5:",
            "--chart-6:",
            "--radius:",
            "--font-sans:",
            "--font-mono:",
        ] {
            assert!(css.contains(name), "{name}");
        }
        assert!(css.contains("color-scheme:dark"));
    }

    #[test]
    fn the_background_is_opaque_and_transparency_survives_elsewhere() {
        let mut theme = Theme::dark();
        theme.bg.a = 0.4;
        let css = PageTheme::from_theme(&theme).css;
        assert!(css.contains("--background:#"), "{css}");
        assert_eq!(
            color(gpui::hsla(0.0, 0.0, 1.0, 0.5)),
            "rgba(255,255,255,0.500)"
        );
    }

    #[test]
    fn a_font_name_cant_leave_its_quotes() {
        assert_eq!(
            family(&"Evil\"}body{display:none".into()),
            "\"Evilbodydisplay:none\""
        );
    }

    #[test]
    fn the_world_script_carries_the_css_as_a_string() {
        let theme = PageTheme::from_theme(&Theme::light());
        let script = theme.world_script();
        let quoted = serde_json::to_string(&*theme.css).unwrap();
        assert!(script.contains(&quoted));
        assert!(script.contains("insertBefore"));
    }
}
