//! How a bug looks, in its dialog (docs/design/hive.md §3): its face large,
//! the nine species and the nine colours. A colour is the bug's own field
//! (`hue`, H18), apart from the species; the first swatch is the species'
//! own. Each row is one tab stop, and the arrows move the pick.

use super::*;
use halterio_proto::hive::{FACE_HUES, face_hue, face_palette_in};

/// The first swatch: no colour of the bug's own.
pub(super) const OWN_COLOUR: &str = "Its own color";

const SWATCH: f32 = 18.0;
const SWATCH_DOT: f32 = 12.0;

/// The swatches for `species`, as drawn: its own, then the other eight.
pub(super) fn swatches(species: Species) -> Vec<Option<u16>> {
    std::iter::once(None)
        .chain(
            FACE_HUES
                .into_iter()
                .filter(|hue| f32::from(*hue) != face_hue(species))
                .map(Some),
        )
        .collect()
}

/// The swatch that is `hue`: a picked colour that is the species' own is
/// the first one.
fn swatch_of(species: Species, hue: Option<u16>) -> Option<u16> {
    hue.filter(|hue| f32::from(*hue) != face_hue(species))
}

/// What a swatch is called: colour alone says nothing to a screen reader.
pub(super) fn hue_label(hue: Option<u16>) -> &'static str {
    match hue {
        None => OWN_COLOUR,
        Some(18) => "Orange",
        Some(44) => "Yellow",
        Some(96) => "Lime",
        Some(132) => "Green",
        Some(168) => "Teal",
        Some(192) => "Cyan",
        Some(228) => "Blue",
        Some(262) => "Purple",
        Some(356) => "Red",
        Some(_) => "Another color",
    }
}

/// What `setHiveBug` says about the colour: nothing when it is as the dialog
/// opened, so a colour picked meanwhile on another device stays.
pub(super) fn hue_to_send(opened: Option<u16>, now: Option<u16>) -> Option<i64> {
    (now != opened).then(|| now.map_or(-1, i64::from))
}

/// Where an arrow key takes a pick among `count`, round the ends.
pub(super) fn choice_step(key: &str, at: Option<usize>, count: usize) -> Option<usize> {
    let back = match key {
        "left" | "up" => true,
        "right" | "down" => false,
        _ => return None,
    };
    if count == 0 {
        return None;
    }
    Some(match (at, back) {
        (None, false) => 0,
        (None, true) => count - 1,
        (Some(ix), false) => (ix + 1) % count,
        (Some(ix), true) => (ix + count - 1) % count,
    })
}

/// The ring a control wears while the keyboard is on it. Paint only.
/// `inset`: inside its edge, where a clip would cut it outside.
pub(in crate::shell::hive) fn focus_ring<E: InteractiveElement>(
    el: E,
    theme: &Theme,
    inset: bool,
) -> E {
    let color = theme.accent;
    el.focus_visible(move |style| {
        style.shadow(vec![gpui::BoxShadow {
            color,
            offset: gpui::point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(2.0),
            inset,
        }])
    })
}

impl Shell {
    pub(super) fn set_bug_species(&mut self, species: Species, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.species = species;
        }
        cx.notify();
    }

    pub(super) fn set_bug_hue(&mut self, hue: Option<u16>, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.hue = hue;
        }
        cx.notify();
    }

    /// The nine faces to pick from, in the colour picked; `tile` px each.
    pub(super) fn render_bug_faces(
        &self,
        dialog: &BugDialog,
        tile: f32,
        pitch: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (species, hue) = (dialog.species, dialog.hue);
        let group = div()
            .id("bug-faces")
            .debug_selector(|| "bug-faces".into())
            .track_focus(&dialog.faces_focus)
            .role(gpui::Role::RadioGroup)
            .aria_label("Face")
            .rounded(px(10.0));
        focus_ring(group, theme, false)
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(4.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let Some(species) = this.hive.dialog.as_ref().map(|dialog| dialog.species) else {
                    return;
                };
                let key = event.keystroke.key.as_str();
                let at = Species::ALL.iter().position(|other| *other == species);
                if let Some(ix) = choice_step(key, at, Species::ALL.len()) {
                    this.set_bug_species(Species::ALL[ix], cx);
                } else if key == "enter" {
                    this.submit_bug_dialog(cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .children(Species::ALL.into_iter().map(|option| {
                let picked = option == species;
                face::Face { species: option, hue }
                    .plate(tile, pitch, picked.then_some(theme.accent))
                    .id(SharedString::from(format!("bug-face-{}", option.as_str())))
                    .debug_selector(move || format!("bug-face-{}", option.as_str()))
                    .role(gpui::Role::RadioButton)
                    .aria_label(option.label())
                    .aria_toggled(picked.into())
                    .when(picked, |el| el.aria_active_descendant())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_bug_species(option, cx)))
            }))
            .into_any_element()
    }

    /// The nine colours. None with a background service too old to keep one.
    pub(super) fn render_bug_hues(
        &self,
        dialog: &BugDialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !knows_looks(self.state.read(cx)) {
            return None;
        }
        let dark = crate::theme::current_appearance().is_dark();
        let species = dialog.species;
        let picked = swatch_of(species, dialog.hue);
        let group = div()
            .id("bug-hues")
            .debug_selector(|| "bug-hues".into())
            .track_focus(&dialog.hues_focus)
            .role(gpui::Role::RadioGroup)
            .aria_label("Color")
            .rounded(px(9.0));
        Some(
            focus_ring(group, theme, false)
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(3.0))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    let Some(dialog) = this.hive.dialog.as_ref() else {
                        return;
                    };
                    let key = event.keystroke.key.as_str();
                    let options = swatches(dialog.species);
                    let now = swatch_of(dialog.species, dialog.hue);
                    let at = options.iter().position(|option| *option == now);
                    if let Some(ix) = choice_step(key, at, options.len()) {
                        this.set_bug_hue(options[ix], cx);
                    } else if key == "enter" {
                        this.submit_bug_dialog(cx);
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                }))
                .children(swatches(species).into_iter().map(|option| {
                    let tone = face_palette_in(species, option, dark).body;
                    let on = option == picked;
                    let key = option.map_or_else(|| "own".to_owned(), |hue| hue.to_string());
                    let selector = format!("bug-hue-{key}");
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .role(gpui::Role::RadioButton)
                        .aria_label(hue_label(option))
                        .aria_toggled(on.into())
                        .when(on, |el| el.aria_active_descendant())
                        .tooltip(crate::settings::widgets::text_tooltip(hue_label(option)))
                        .size(px(SWATCH))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(if on {
                            theme.text
                        } else {
                            gpui::transparent_black()
                        })
                        .cursor_pointer()
                        .child(div().size(px(SWATCH_DOT)).rounded_full().bg(gpui::hsla(
                            tone.h / 360.0,
                            tone.s,
                            tone.l,
                            tone.a,
                        )))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_bug_hue(option, cx)))
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_swatches_start_with_the_species_own() {
        for species in Species::ALL {
            let options = swatches(species);
            assert_eq!(options.len(), 9, "{species:?}");
            assert_eq!(options[0], None);
            assert!(options[1..].iter().all(|hue| hue.is_some_and(|hue| {
                FACE_HUES.contains(&hue) && f32::from(hue) != face_hue(species)
            })));
            // Picked by hand, the species' own colour is the first swatch.
            assert_eq!(swatch_of(species, Some(face_hue(species) as u16)), None);
            let names: std::collections::HashSet<&str> =
                options.iter().map(|hue| hue_label(*hue)).collect();
            assert_eq!(names.len(), 9, "each has its own name");
        }
        assert_eq!(hue_label(None), "Its own color");
    }

    #[test]
    fn only_a_changed_colour_is_sent() {
        assert_eq!(hue_to_send(None, None), None);
        assert_eq!(hue_to_send(Some(228), Some(228)), None);
        assert_eq!(hue_to_send(None, Some(228)), Some(228));
        assert_eq!(hue_to_send(Some(228), Some(18)), Some(18));
        assert_eq!(hue_to_send(Some(228), None), Some(-1), "the species' own");
    }

    #[test]
    fn arrows_go_round_the_choices() {
        assert_eq!(choice_step("right", Some(8), 9), Some(0));
        assert_eq!(choice_step("left", Some(0), 9), Some(8));
        assert_eq!(choice_step("down", None, 9), Some(0));
        assert_eq!(choice_step("up", None, 9), Some(8));
        assert_eq!(choice_step("tab", Some(0), 9), None);
        assert_eq!(choice_step("right", None, 0), None);
    }
}
