//! The keyboard shortcut overlay (quality-of-life Q6): every shortcut on one
//! sheet, opened with `ShowShortcuts` (Mod+Shift+/) or from the command
//! palette. Settings → Shortcuts already lists and rebinds the rebindable
//! ones; this sheet adds the fixed ones (⌘K, ⌘,, composer keys) and is
//! there to look something up mid-task. It reads the live keymap, so custom
//! bindings show as bound.

use super::*;
use crate::settings::{ComposerSendBehavior, UiSettings, badge_combo};

/// The open sheet: its content is rebuilt from settings on each render; the
/// list's scroll position lives here.
#[derive(Default)]
pub(super) struct ShortcutSheet {
    scroll: gpui::ScrollHandle,
}

/// One sheet row: what the shortcut does and its key badge.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SheetRow {
    label: &'static str,
    keys: String,
}

/// The sheet's groups, in display order. Rebindable shortcuts read the
/// keymap; an empty (cleared) binding is left out.
fn sheet_groups(settings: &UiSettings) -> Vec<(&'static str, Vec<SheetRow>)> {
    let bound = |id: ShortcutId| {
        let combo = settings.keymap.get(id);
        (!combo.is_empty()).then(|| SheetRow {
            label: id.label(),
            keys: badge_combo(combo),
        })
    };
    let fixed = |label: &'static str, keys: String| Some(SheetRow { label, keys });
    let jump = {
        let first = settings.keymap.get(ShortcutId::JumpSession(0));
        let last = settings.keymap.get(ShortcutId::JumpSession(JUMP_SLOTS - 1));
        (!first.is_empty() && !last.is_empty()).then(|| SheetRow {
            label: "Open sidebar session 1–9",
            keys: format!("{}–{}", badge_combo(first), badge_combo(last)),
        })
    };
    let send = match settings.composer_send_behavior {
        ComposerSendBehavior::Enter => ("enter", "shift-enter", "mod-enter"),
        ComposerSendBehavior::ModEnter => ("mod-enter", "enter", "mod-shift-enter"),
    };
    let groups = [
        (
            "General",
            vec![
                fixed("Command palette", badge_combo("mod-k")),
                fixed("Settings", badge_combo("mod-,")),
                bound(ShortcutId::ShowShortcuts),
                bound(ShortcutId::RandomWallpaper),
            ],
        ),
        (
            "Sessions",
            vec![
                bound(ShortcutId::NewSession),
                fixed("New tab", badge_combo("mod-t")),
                fixed("Close tab", badge_combo("mod-w")),
                fixed(
                    "Next and previous tab",
                    format!("{} {}", badge_combo("mod-shift-]"), badge_combo("mod-shift-[")),
                ),
                bound(ShortcutId::NewProject),
                bound(ShortcutId::NextNeedsYou),
                bound(ShortcutId::NextSession),
                bound(ShortcutId::PrevSession),
                jump,
                bound(ShortcutId::ArchiveSession),
                fixed("Undo a settle or snooze", badge_combo("mod-z")),
                bound(ShortcutId::OpenCheckoutIn),
                fixed("Find in session", badge_combo("mod-f")),
                fixed(
                    "Next and previous match",
                    format!("{} {}", badge_combo("mod-g"), badge_combo("mod-shift-g")),
                ),
            ],
        ),
        (
            "Composer",
            vec![
                fixed("Send", badge_combo(send.0)),
                fixed("New line", badge_combo(send.1)),
                fixed("Start a new session in the background", badge_combo(send.2)),
                fixed("Previous and next sent prompt", "↑ ↓".into()),
                settings
                    .prompt_library
                    .then(|| bound(ShortcutId::OpenPromptLibrary))
                    .flatten(),
                (!settings.keymap.save_file.is_empty()).then(|| SheetRow {
                    label: "Save the prompt as a draft",
                    keys: badge_combo(&settings.keymap.save_file),
                }),
                bound(ShortcutId::OpenModelPicker),
                bound(ShortcutId::NextModel),
                bound(ShortcutId::PrevModel),
                bound(ShortcutId::ToggleDictation),
                settings.escape_stops_active_agent.then(|| SheetRow {
                    label: "Stop the agent",
                    keys: badge_combo("escape"),
                }),
            ],
        ),
        (
            "Panels",
            vec![
                bound(ShortcutId::ToggleSidebar),
                bound(ShortcutId::ToggleChanges),
                bound(ShortcutId::ToggleFiles),
                bound(ShortcutId::ToggleTerminal),
            ],
        ),
        (
            "Files and browser",
            vec![
                bound(ShortcutId::SaveFile),
                bound(ShortcutId::BrowserReload),
            ],
        ),
    ];
    groups
        .into_iter()
        .map(|(title, rows)| (title, rows.into_iter().flatten().collect::<Vec<_>>()))
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

impl Shell {
    pub(super) fn toggle_shortcut_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcut_sheet.take().is_none() {
            if self.overlay_owns_keyboard(cx) {
                return;
            }
            self.close_chat_menu(cx);
            self.shortcut_sheet = Some(ShortcutSheet::default());
        } else {
            restore_focus_if_empty_on_next_frame(self.composer.focus_handle(cx), window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_shortcut_sheet(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.shortcut_sheet.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub(super) fn render_shortcut_sheet(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let scroll = self.shortcut_sheet.as_ref()?.scroll.clone();
        let theme = Theme::of(cx).for_popup();
        let groups = sheet_groups(&self.settings);
        let mut list = div().flex().flex_col().gap(px(14.0));
        for (title, rows) in groups {
            let mut group = div().flex().flex_col().gap(px(2.0)).child(
                div()
                    .pb(px(4.0))
                    .text_size(crate::typography::ui_rems(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(SharedString::from(title)),
            );
            for row in rows {
                group = group.child(
                    div()
                        .h(px(26.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(SharedString::from(row.label)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(5.0))
                                .bg(crate::theme::ink(0.06))
                                .font_family(popover::KEY_GLYPH_FONT)
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(row.keys)),
                        ),
                );
            }
            list = list.child(group);
        }
        let card = popover::dialog_card(&theme)
            .id("shortcut-sheet")
            .w(px(420.0))
            .max_h(viewport.height * 0.8)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_shortcut_sheet(cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(popover::dialog_title(&theme, "Keyboard shortcuts")),
                    )
                    .child(
                        popover::btn_ghost(&theme, "Customize", "shortcut-sheet-customize")
                            .id("shortcut-sheet-customize")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_shortcut_sheet(cx);
                                this.open_settings(SettingsSection::Shortcuts, cx);
                            })),
                    ),
            )
            .child(
                // A row the sheet's edge cuts through fades instead.
                crate::edge_fade::edge_faded(
                    28.0,
                    true,
                    true,
                    div()
                        .id("shortcut-sheet-list")
                        .mt(px(12.0))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(list),
                )
                .fade_overflow_y(&scroll),
            )
            .into_any_element();
        Some(popover::modal("shortcut-sheet-dialog", viewport, card))
    }
}

impl Shell {
    /// Open the quality-of-life surfaces for the sidebar review fixture:
    /// `"shortcuts"` (the shortcut sheet), `"open-in"` (the session card with
    /// its Open in list expanded) or `"notifications"`
    /// (Settings → Notifications).
    #[cfg(any(test, feature = "project-palette-fixture"))]
    pub fn fixture_open_quality_of_life(&mut self, what: &str, cx: &mut Context<Self>) {
        match what {
            "shortcuts" => self.shortcut_sheet = Some(ShortcutSheet::default()),
            "open-in" => {
                self.open_in_expanded = true;
                self.show_session_info(cx);
            }
            "notifications" => self.open_settings(SettingsSection::Notifications, cx),
            "general" => self.open_settings(SettingsSection::General, cx),
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(settings: &UiSettings) -> Vec<&'static str> {
        sheet_groups(settings)
            .into_iter()
            .flat_map(|(_, rows)| rows.into_iter().map(|row| row.label))
            .collect()
    }

    #[test]
    fn lists_fixed_and_rebindable_shortcuts() {
        let settings = UiSettings::default();
        let labels = labels(&settings);
        for label in [
            "Command palette",
            "Send",
            "Previous and next sent prompt",
            "Next session that needs you",
            "Show keyboard shortcuts",
            "Toggle terminal",
            "Next favorite model",
            "Previous favorite model",
        ] {
            assert!(labels.contains(&label), "missing {label}");
        }
    }

    #[test]
    fn custom_bindings_show_and_cleared_ones_drop_out() {
        let mut settings = UiSettings::default();
        settings
            .keymap
            .set(ShortcutId::NextNeedsYou, "mod-shift-y".into());
        settings
            .keymap
            .set(ShortcutId::ToggleTerminal, String::new());
        let groups = sheet_groups(&settings);
        let row = groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|row| row.label == "Next session that needs you")
            .unwrap();
        assert_eq!(row.keys, badge_combo("mod-shift-y"));
        assert!(!labels(&settings).contains(&"Toggle terminal"));
    }

    #[test]
    fn send_keys_follow_the_send_setting() {
        let mut settings = UiSettings::default();
        settings.composer_send_behavior = ComposerSendBehavior::ModEnter;
        let groups = sheet_groups(&settings);
        let send = groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|row| row.label == "Send")
            .unwrap();
        assert_eq!(send.keys, badge_combo("mod-enter"));
    }

    #[test]
    fn background_send_keys_follow_the_send_setting() {
        let keys = |settings: &UiSettings| {
            sheet_groups(settings)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .find(|row| row.label == "Start a new session in the background")
                .unwrap()
                .keys
        };
        let mut settings = UiSettings::default();
        assert_eq!(keys(&settings), badge_combo("mod-enter"));
        settings.composer_send_behavior = ComposerSendBehavior::ModEnter;
        assert_eq!(keys(&settings), badge_combo("mod-shift-enter"));
    }
}
