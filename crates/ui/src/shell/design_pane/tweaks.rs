//! The tweak strip under the Design toolbar (docs/design/design-canvas.md
//! §1, §2): one row per `@tweak` variable the open design declares. Sliders
//! and colours apply live (`DesignView::set_var`) and are written back into
//! the file when let go (`edit.rs`, only that declaration's value changes).
//! The design's source is read again after every load, so the rows follow
//! the agent's edits; Reset puts back the values the design had when it
//! was opened.

use super::edit::Rewrite;
use super::*;
use crate::design::tweaks::{self, Tweak, TweakKind};

/// Rows shown before the strip scrolls.
const VISIBLE_ROWS: f32 = 6.0;
const ROW_HEIGHT: f32 = 26.0;
const NAME_WIDTH: f32 = 112.0;
const VALUE_WIDTH: f32 = 64.0;
const THUMB: f32 = 12.0;
/// A typed colour is saved this long after the last keystroke.
const COLOR_SAVE_DELAY: Duration = Duration::from_millis(900);
/// Swatches offered next to every colour tweak (after the design's own).
const PRESETS: [&str; 6] = [
    "#1f2937", "#6d5efc", "#2563eb", "#0f766e", "#e0a458", "#dc2626",
];

#[derive(Default)]
pub(super) struct TweakStrip {
    /// The design the rows were read from.
    path: Option<String>,
    rows: Vec<TweakRow>,
    /// Values when the design was opened, by name (Reset).
    baseline: std::collections::HashMap<String, String>,
    /// Hidden with the toolbar's toggle (remembered per chat).
    pub(super) hidden: bool,
    /// The row whose slider is being dragged.
    dragging: Option<usize>,
    load_task: Option<Task<()>>,
    /// A typed colour waiting to be saved.
    hex_task: Option<Task<()>>,
    /// A save is being written; saves asked for meanwhile wait here (by
    /// name) and go next with the rows' values by then, so writes land in
    /// order and the last value wins.
    saving: bool,
    queued_saves: Vec<String>,
}

struct TweakRow {
    tweak: Tweak,
    /// What the page shows now (may be ahead of the file while dragging).
    value: String,
    /// The slider's track, measured each frame.
    track: Rc<std::cell::Cell<Option<gpui::Bounds<Pixels>>>>,
    /// The hex field of a colour row.
    hex: Option<Entity<ComposerInput>>,
    _hex_events: Option<Subscription>,
}

#[derive(Clone)]
struct TweakDrag;

impl Render for TweakDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl TweakStrip {
    pub(super) fn has_tweaks(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(super) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Drop another design's rows (the toggle stays as it was). A source
    /// read in flight is kept: it checks which design is open when it lands,
    /// and dropping it would cancel the new design's first read.
    pub(super) fn forget(&mut self) {
        *self = Self {
            hidden: self.hidden,
            load_task: self.load_task.take(),
            ..Default::default()
        };
    }
}

impl Shell {
    /// After the open design loads: read its source for `@tweak` variables.
    pub(super) fn load_design_tweaks(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(path) = self
            .design_view(chat_id)
            .and_then(|view| view.read(cx).design_path().map(str::to_owned))
        else {
            return;
        };
        let Some(files) = self.design_files(chat_id, cx) else {
            return;
        };
        let key = chat_id.to_string();
        let task = cx.spawn(async move |this, cx| {
            let read = files.read(&path).await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(read) => this.tweaks_read(&key, &path, tweaks::parse_tweaks(&read.text), cx),
                Err(error) => tracing::debug!(%error, %path, "design source unreadable"),
            });
        });
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.tweaks.load_task = Some(task);
        }
    }

    fn tweaks_read(
        &mut self,
        chat_id: &str,
        path: &str,
        parsed: Vec<Tweak>,
        cx: &mut Context<Self>,
    ) {
        // Only if that design is still the one open.
        if self
            .design_view(chat_id)
            .and_then(|view| view.read(cx).design_path())
            != Some(path)
        {
            return;
        }
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        let strip = &mut chat.tweaks;
        if strip.path.as_deref() != Some(path) {
            strip.path = Some(path.to_string());
            strip.baseline.clear();
            strip.rows.clear();
            strip.dragging = None;
        }
        for tweak in &parsed {
            strip
                .baseline
                .entry(tweak.name.clone())
                .or_insert_with(|| tweak.value.clone());
        }
        let mut old: Vec<TweakRow> = std::mem::take(&mut strip.rows);
        let key = chat_id.to_string();
        let rows: Vec<TweakRow> = parsed
            .into_iter()
            .map(|tweak| {
                let reused = old
                    .iter()
                    .position(|row| row.tweak.name == tweak.name)
                    .map(|ix| old.swap_remove(ix));
                let value = tweak.value.clone();
                match reused {
                    Some(mut row) => {
                        if let Some(hex) = &row.hex
                            && hex.read(cx).text() != value
                        {
                            hex.update(cx, |input, cx| input.set_text(value.clone(), cx));
                        }
                        if matches!(tweak.kind, TweakKind::Color) != row.hex.is_some() {
                            row = new_row(&key, tweak, cx);
                        } else {
                            row.tweak = tweak;
                            row.value = value;
                        }
                        row
                    }
                    None => new_row(&key, tweak, cx),
                }
            })
            .collect();
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.tweaks.rows = rows;
        }
        cx.notify();
    }

    /// Show `value` on the page now (not saved).
    fn preview_tweak(&mut self, chat_id: &str, ix: usize, value: String, cx: &mut Context<Self>) {
        let Some(view) = self.design_view(chat_id).cloned() else {
            return;
        };
        let Some(row) = self
            .design
            .chats
            .get_mut(chat_id)
            .and_then(|chat| chat.tweaks.rows.get_mut(ix))
        else {
            return;
        };
        if row.value == value || !tweaks::valid_value(&value) {
            return;
        }
        view.read(cx).set_var(&row.tweak.name, &value);
        row.value = value;
        cx.notify();
    }

    /// Write rows' current values into the file (those that differ from it).
    fn save_tweaks(&mut self, chat_id: &str, names: Vec<String>, cx: &mut Context<Self>) {
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        if chat.tweaks.saving {
            for name in names {
                if !chat.tweaks.queued_saves.contains(&name) {
                    chat.tweaks.queued_saves.push(name);
                }
            }
            return;
        }
        let Some(path) = chat.tweaks.path.clone() else {
            return;
        };
        let changes: Vec<(String, String)> = chat
            .tweaks
            .rows
            .iter()
            .filter(|row| names.contains(&row.tweak.name) && row.value != row.tweak.value)
            .map(|row| (row.tweak.name.clone(), row.value.clone()))
            .collect();
        if changes.is_empty() {
            return;
        }
        let Some(files) = self.design_files(chat_id, cx) else {
            return;
        };
        // Saved values are the file's now, until the reload reads it again.
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.tweaks.saving = true;
            for row in &mut chat.tweaks.rows {
                if let Some((_, value)) = changes.iter().find(|(name, _)| *name == row.tweak.name) {
                    row.tweak.value = value.clone();
                }
            }
        }
        let key = chat_id.to_string();
        cx.spawn(async move |this, cx| {
            let outcome = files
                .rewrite(&path, |source| {
                    let mut text = source.to_string();
                    for (name, value) in &changes {
                        text =
                            tweaks::write_tweak(&text, name, value).ok_or_else(|| name.clone())?;
                    }
                    Ok::<_, String>((text != source).then_some(text))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Rewrite::Written | Rewrite::Unchanged => {}
                    Rewrite::Refused(name) => crate::toast::error(
                        cx,
                        format!("{path} no longer declares {name} as a tweak."),
                    ),
                    Rewrite::Failed(error) => {
                        crate::toast::error(cx, crate::user_error::describe("save the tweak", &error))
                    }
                }
                // The next save, if one was asked for meanwhile (for this
                // design: another design's strip starts afresh).
                let queued = match this.design.chats.get_mut(&key) {
                    Some(chat) if chat.tweaks.path.as_deref() == Some(path.as_str()) => {
                        chat.tweaks.saving = false;
                        std::mem::take(&mut chat.tweaks.queued_saves)
                    }
                    _ => Vec::new(),
                };
                if !queued.is_empty() {
                    this.save_tweaks(&key, queued, cx);
                }
            });
        })
        .detach();
    }

    fn reset_tweaks(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(view) = self.design_view(chat_id).cloned() else {
            return;
        };
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        let strip = &mut chat.tweaks;
        let mut names = Vec::new();
        for row in &mut strip.rows {
            let Some(original) = strip.baseline.get(&row.tweak.name) else {
                continue;
            };
            if row.value != *original || row.tweak.value != *original {
                view.read(cx).set_var(&row.tweak.name, original);
                row.value = original.clone();
                if let Some(hex) = &row.hex {
                    hex.update(cx, |input, cx| input.set_text(original.clone(), cx));
                }
                // Make sure the file is written even if only it differs.
                row.tweak.value = String::new();
                names.push(row.tweak.name.clone());
            }
        }
        self.save_tweaks(chat_id, names, cx);
        cx.notify();
    }

    fn drag_tweak_to(&mut self, chat_id: &str, x: Pixels, cx: &mut Context<Self>) {
        let Some(row) = self.design.chats.get(chat_id).and_then(|chat| {
            chat.tweaks
                .dragging
                .and_then(|ix| chat.tweaks.rows.get(ix).map(|row| (ix, row)))
        }) else {
            return;
        };
        let (ix, row) = row;
        let Some(bounds) = row.track.get() else {
            return;
        };
        let TweakKind::Number { min, max, .. } = row.tweak.kind else {
            return;
        };
        let inset = THUMB / 2.0;
        let width = (f32::from(bounds.size.width) - THUMB).max(1.0);
        let fraction = ((f32::from(x - bounds.origin.x) - inset) / width).clamp(0.0, 1.0);
        let value = min + f64::from(fraction) * (max - min);
        if let Some(text) = row.tweak.format(value) {
            self.preview_tweak(chat_id, ix, text, cx);
        }
    }

    fn finish_tweak_drag(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(ix) = self
            .design
            .chats
            .get_mut(chat_id)
            .and_then(|chat| chat.tweaks.dragging.take())
        else {
            return;
        };
        let name = self.design.chats[chat_id]
            .tweaks
            .rows
            .get(ix)
            .map(|row| row.tweak.name.clone());
        if let Some(name) = name {
            self.save_tweaks(chat_id, vec![name], cx);
        }
        cx.notify();
    }

    fn on_tweak_hex(&mut self, chat_id: &str, name: &str, submitted: bool, cx: &mut Context<Self>) {
        let Some((ix, text)) = self.design.chats.get(chat_id).and_then(|chat| {
            chat.tweaks.rows.iter().enumerate().find_map(|(ix, row)| {
                (row.tweak.name == name)
                    .then(|| {
                        row.hex
                            .as_ref()
                            .map(|hex| (ix, hex.read(cx).text().trim().to_string()))
                    })
                    .flatten()
            })
        }) else {
            return;
        };
        let text = if !text.starts_with('#') && tweaks::parse_hex(&format!("#{text}")).is_some() {
            format!("#{text}")
        } else {
            text
        };
        if tweaks::parse_hex(&text).is_none() {
            return;
        }
        let shown = self.design.chats[chat_id].tweaks.rows[ix].value == text;
        if shown && !submitted {
            // Set from here (a load, a preset, Reset): nothing to save.
            return;
        }
        self.preview_tweak(chat_id, ix, text, cx);
        let names = vec![name.to_string()];
        if submitted {
            self.save_tweaks(chat_id, names, cx);
            return;
        }
        // Typing: save once it settles.
        let key = chat_id.to_string();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COLOR_SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save_tweaks(&key, names, cx));
        });
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.tweaks.hex_task = Some(task);
        }
    }

    fn pick_tweak_color(
        &mut self,
        chat_id: &str,
        ix: usize,
        color: String,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .design
            .chats
            .get(chat_id)
            .and_then(|chat| chat.tweaks.rows.get(ix))
        else {
            return;
        };
        let name = row.tweak.name.clone();
        if let Some(hex) = row.hex.clone() {
            hex.update(cx, |input, cx| input.set_text(color.clone(), cx));
        }
        self.preview_tweak(chat_id, ix, color, cx);
        self.save_tweaks(chat_id, vec![name], cx);
    }

    pub(super) fn toggle_design_tweaks(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.tweaks.hidden = !chat.tweaks.hidden;
            cx.notify();
        }
    }

    /// The toolbar's toggle, when the open design has tweaks.
    pub(super) fn render_tweaks_toggle(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let strip = &self.design.chats.get(key)?.tweaks;
        if !strip.has_tweaks() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let shown = !strip.hidden;
        let owner = key.to_string();
        let label = if shown { "Hide tweaks" } else { "Show tweaks" };
        Some(
            div()
                .id("design-tweaks-toggle")
                .size(px(crate::surface_chrome::CONTROL_SIZE))
                .flex_none()
                .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_selected(shown)
                .when(shown, |el| el.bg(crate::theme::wash(0.12)))
                .hover(|s| s.bg(crate::theme::wash(0.10)))
                .tooltip(crate::settings::widgets::text_tooltip(label))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_design_tweaks(&owner, cx)))
                .child(
                    icon(icons::TUNING)
                        .size(px(crate::surface_chrome::ICON_SIZE))
                        .text_color(if shown { theme.text } else { theme.text_muted }),
                ),
        )
    }

    /// The strip itself, under the toolbar.
    pub(super) fn render_tweak_strip(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let strip = &self.design.chats.get(key)?.tweaks;
        if strip.hidden || !strip.has_tweaks() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let muted = theme.text_muted;
        let changed = strip.rows.iter().any(|row| {
            strip
                .baseline
                .get(&row.tweak.name)
                .is_some_and(|original| *original != row.value)
        });
        let dragging = strip.dragging;
        let mut list = div()
            .id("design-tweak-rows")
            .flex()
            .flex_col()
            .max_h(px(ROW_HEIGHT * VISIBLE_ROWS + 4.0))
            .overflow_y_scroll();
        for (ix, row) in strip.rows.iter().enumerate() {
            let name = div()
                .w(px(NAME_WIDTH))
                .flex_none()
                .truncate()
                .text_size(crate::typography::ui_rems(11.5))
                .text_color(theme.text)
                .font_family(crate::typography::code_effective_family_name(cx))
                .child(SharedString::from(
                    row.tweak.name.trim_start_matches("--").to_string(),
                ));
            let control: AnyElement = match &row.tweak.kind {
                TweakKind::Number { .. } => {
                    self.render_slider(key, ix, row, dragging == Some(ix), &theme, cx)
                }
                TweakKind::Color => self.render_color(key, ix, row, &theme, cx),
            };
            let value = div()
                .w(px(VALUE_WIDTH))
                .flex_none()
                .text_right()
                .truncate()
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(muted)
                .font_family(crate::typography::code_effective_family_name(cx))
                .child(SharedString::from(row.value.clone()));
            list = list.child(
                div()
                    .id(("design-tweak-row", ix))
                    .h(px(ROW_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(name)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .child(control),
                    )
                    .when(matches!(row.tweak.kind, TweakKind::Number { .. }), |el| {
                        el.child(value)
                    }),
            );
        }
        let owner = key.to_string();
        let header = div()
            .h(px(22.0))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_size(crate::typography::ui_rems(10.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(muted)
                    .child("Tweaks"),
            )
            .child(
                div()
                    .id("design-tweaks-reset")
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(if changed { theme.text } else { muted })
                    .role(gpui::Role::Button)
                    .aria_label("Reset tweaks")
                    .when(changed, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(crate::theme::wash(0.10)).text_color(theme.text))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reset_tweaks(&owner, cx)),
                            )
                    })
                    .when(!changed, |el| el.opacity(0.45))
                    .tooltip(crate::settings::widgets::text_tooltip(
                        "Put back the values the design had when it was opened",
                    ))
                    .child(icon(icons::RESTART).size(px(11.0)).text_color(if changed {
                        theme.text
                    } else {
                        muted
                    }))
                    .child("Reset"),
            );
        let move_owner = key.to_string();
        let up_owner = key.to_string();
        let out_owner = key.to_string();
        Some(
            div()
                .id("design-tweak-strip")
                .w_full()
                .flex_none()
                .px(px(crate::surface_chrome::EDGE_INSET + 2.0))
                .pt(px(4.0))
                .pb(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .bg(if theme.is_glass() {
                    theme.surface.opacity(0.26)
                } else {
                    theme.surface
                })
                .on_drag_move(cx.listener(
                    move |this, event: &gpui::DragMoveEvent<TweakDrag>, _, cx| {
                        this.drag_tweak_to(&move_owner, event.event.position.x, cx);
                    },
                ))
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                        this.finish_tweak_drag(&up_owner, cx)
                    }),
                )
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                        this.finish_tweak_drag(&out_owner, cx)
                    }),
                )
                .child(header)
                .child(list)
                .into_any_element(),
        )
    }

    fn render_slider(
        &self,
        key: &str,
        ix: usize,
        row: &TweakRow,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fraction = tweaks::split_number(&row.value)
            .map(|(number, _)| row.tweak.fraction(number))
            .unwrap_or(0.0) as f32;
        let track = row.track.clone();
        let owner = key.to_string();
        let accent = theme.accent;
        div()
            .id(("design-tweak-slider", ix))
            .relative()
            .w_full()
            .h(px(20.0))
            .cursor_pointer()
            .role(gpui::Role::Slider)
            .aria_label(SharedString::from(row.tweak.name.clone()))
            .aria_value(SharedString::from(row.value.clone()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    if let Some(chat) = this.design.chats.get_mut(&owner) {
                        chat.tweaks.dragging = Some(ix);
                    }
                    this.drag_tweak_to(&owner, event.position.x, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                }),
            )
            .on_drag(TweakDrag, |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
            .child(
                gpui::canvas(move |bounds, _, _| track.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(THUMB / 2.0))
                    .right(px(THUMB / 2.0))
                    .top(px(8.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(crate::theme::ink(0.10))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(fraction))
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(gpui::relative(fraction))
                            .ml(px(-THUMB / 2.0))
                            .top(px(2.0 - THUMB / 2.0))
                            .size(px(THUMB))
                            .rounded_full()
                            .bg(gpui::white())
                            .border_2()
                            .border_color(accent)
                            .when(active, |el| el.shadow_md()),
                    ),
            )
            .into_any_element()
    }

    fn render_color(
        &self,
        key: &str,
        ix: usize,
        row: &TweakRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let swatch = |color: &str, size: f32| {
            let fill = tweaks::parse_hex(color)
                .map(|[r, g, b, a]| {
                    gpui::Rgba {
                        r: f32::from(r) / 255.0,
                        g: f32::from(g) / 255.0,
                        b: f32::from(b) / 255.0,
                        a: f32::from(a) / 255.0,
                    }
                    .into()
                })
                .unwrap_or(gpui::transparent_black());
            div()
                .size(px(size))
                .flex_none()
                .rounded_full()
                .bg(fill)
                .border_1()
                .border_color(crate::theme::ink(0.16))
        };
        let field = surface_chrome_field()
            .w(px(104.0))
            .flex_none()
            .child(swatch(&row.value, 12.0))
            .children(
                row.hex
                    .clone()
                    .map(|hex| div().flex_1().min_w_0().child(hex)),
            );
        let original = self
            .design
            .chats
            .get(key)
            .and_then(|chat| chat.tweaks.baseline.get(&row.tweak.name))
            .cloned();
        let mut presets: Vec<String> = original.into_iter().collect();
        for preset in PRESETS {
            if presets.len() >= 6 {
                break;
            }
            if !presets.iter().any(|p| p.eq_ignore_ascii_case(preset)) {
                presets.push(preset.to_string());
            }
        }
        let mut dots = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .min_w_0()
            .overflow_hidden();
        for (n, preset) in presets.into_iter().enumerate() {
            let selected = preset.eq_ignore_ascii_case(&row.value);
            let owner = key.to_string();
            let color = preset.clone();
            dots = dots.child(
                div()
                    .id(SharedString::from(format!("design-tweak-{ix}-preset-{n}")))
                    .p(px(2.0))
                    .rounded_full()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected {
                        theme.text_muted
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.border_color(crate::theme::ink(0.25)))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("Use {preset}")))
                    .tooltip(crate::settings::widgets::text_tooltip(preset.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_tweak_color(&owner, ix, color.clone(), cx)
                    }))
                    .child(swatch(&preset, 12.0)),
            );
        }
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(field)
            .child(dots)
            .into_any_element()
    }
}

fn surface_chrome_field() -> gpui::Div {
    crate::surface_chrome::input()
        .h(px(22.0))
        .px(px(6.0))
        .gap(px(6.0))
}

fn new_row(chat_id: &str, tweak: Tweak, cx: &mut Context<Shell>) -> TweakRow {
    let (hex, events) = if matches!(tweak.kind, TweakKind::Color) {
        let input = cx.new(|cx| {
            let mut input = ComposerInput::with_context("#000000", "PaletteSearch", cx)
                .with_text_metrics(11.0, 16.0)
                .with_single_line()
                .with_accessibility_role(gpui::Role::TextInput);
            input.set_text(tweak.value.clone(), cx);
            input
        });
        let key = chat_id.to_string();
        let name = tweak.name.clone();
        let events = cx.subscribe(&input, move |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Edited => this.on_tweak_hex(&key, &name, false, cx),
            ComposerInputEvent::Submitted => this.on_tweak_hex(&key, &name, true, cx),
            _ => {}
        });
        (Some(input), Some(events))
    } else {
        (None, None)
    };
    TweakRow {
        value: tweak.value.clone(),
        tweak,
        track: Rc::new(std::cell::Cell::new(None)),
        hex,
        _hex_events: events,
    }
}

#[cfg(feature = "design-fixture")]
impl Shell {
    /// The active chat's tweaks as `(name, value now)`.
    pub fn fixture_design_tweaks(&self) -> Vec<(String, String)> {
        self.design
            .chats
            .get(&self.active_chat)
            .map(|chat| {
                chat.tweaks
                    .rows
                    .iter()
                    .map(|row| (row.tweak.name.clone(), row.value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drag `name`'s slider to `fraction` of its track; `release` lets go
    /// (saving it), as the pointer would.
    pub fn fixture_drag_tweak(
        &mut self,
        name: &str,
        fraction: f32,
        release: bool,
        cx: &mut Context<Self>,
    ) {
        let key = self.active_chat.clone();
        let Some((ix, bounds)) = self.design.chats.get(&key).and_then(|chat| {
            chat.tweaks
                .rows
                .iter()
                .enumerate()
                .find(|(_, row)| row.tweak.name == name)
                .and_then(|(ix, row)| row.track.get().map(|bounds| (ix, bounds)))
        }) else {
            eprintln!("no slider for {name}");
            return;
        };
        if let Some(chat) = self.design.chats.get_mut(&key) {
            chat.tweaks.dragging = Some(ix);
        }
        let x =
            bounds.origin.x + px(THUMB / 2.0 + fraction * (f32::from(bounds.size.width) - THUMB));
        self.drag_tweak_to(&key, x, cx);
        if release {
            self.finish_tweak_drag(&key, cx);
        }
    }

    /// Pick a preset colour for `name`, as clicking its swatch does.
    pub fn fixture_pick_tweak_color(&mut self, name: &str, color: &str, cx: &mut Context<Self>) {
        let key = self.active_chat.clone();
        let ix = self.design.chats.get(&key).and_then(|chat| {
            chat.tweaks
                .rows
                .iter()
                .position(|row| row.tweak.name == name)
        });
        if let Some(ix) = ix {
            self.pick_tweak_color(&key, ix, color.to_string(), cx);
        }
    }
}
