//! The new chat's "Run on" menu (the device chip): Cloud while it is on and
//! reaches the project, this machine, and every other machine behind one
//! "Remote machines" row that opens a submenu. The rows are
//! [`Pickers::device_rows`]; this module groups and draws them.

use super::*;

/// The menu card's width, and its submenu's.
pub(super) const MENU_WIDTH: f32 = 240.0;
const SUBMENU_WIDTH: f32 = 248.0;
const REMOTES_LABEL: &str = "Remote computers";

/// What this machine is called in the menu and on its chip.
pub(crate) fn this_machine_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else if cfg!(target_os = "windows") {
        "This PC"
    } else {
        "This computer"
    }
}

/// One top-level row of the menu.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RunOnEntry {
    /// A Cloud computer, or where to add one.
    Cloud(DeviceRow),
    /// This machine: one row per checkout when it holds several.
    Local(DeviceRow),
    /// Every other machine, in a submenu.
    Remotes(Vec<DeviceRow>),
}

/// The menu's entries for `rows`: Cloud first, then this machine, then one
/// entry holding the rest. Pure.
pub(super) fn group_entries(
    rows: Vec<DeviceRow>,
    local: Option<&str>,
    is_cloud: impl Fn(&DeviceRow) -> bool,
) -> Vec<RunOnEntry> {
    let mut entries = Vec::new();
    let mut here = Vec::new();
    let mut remotes = Vec::new();
    for row in rows {
        if is_cloud(&row) {
            entries.push(RunOnEntry::Cloud(row));
        } else if local == Some(row.device_id.as_str()) {
            here.push(RunOnEntry::Local(row));
        } else {
            remotes.push(row);
        }
    }
    entries.extend(here);
    if !remotes.is_empty() {
        entries.push(RunOnEntry::Remotes(remotes));
    }
    entries
}

/// Whether a project's checkout on a Cloud computer is left out of the menu.
/// Once a Cloud chat has cloned the project there, that clone is a checkout
/// like any other, and listing it put the same computer in the menu twice
/// ("Cloud computer" next to "Cloud"). The Cloud row stands for the computer:
/// its chats get a worktree of that clone. The checkout the person already
/// picked stays, so the menu can mark it.
pub(super) fn behind_cloud_row(cloud_rows: bool, picked: bool, on_cloud_computer: bool) -> bool {
    cloud_rows && on_cloud_computer && !picked
}

/// The submenu's state. The top-level cursor is [`Pickers::active`].
#[derive(Default)]
pub(super) struct RunOnMenu {
    remotes_open: bool,
    /// The keyboard cursor in the submenu; `None` while the pointer opened it.
    remote_active: Option<usize>,
    bounds: Option<gpui::Bounds<gpui::Pixels>>,
    on_left: bool,
    hover: popover::HoverIntent<()>,
    scroll: gpui::ScrollHandle,
}

impl RunOnMenu {
    /// `HALTERIO_OPEN_PICKER=remotes` boots the device menu with its submenu
    /// open (captures: synthetic input doesn't reach the app).
    pub(super) fn at_boot() -> Self {
        Self {
            remotes_open: std::env::var("HALTERIO_OPEN_PICKER").as_deref() == Ok("remotes"),
            ..Self::default()
        }
    }

    pub(super) fn close(&mut self) {
        self.remotes_open = false;
        self.remote_active = None;
        self.bounds = None;
        self.hover.reset();
    }

    #[cfg(test)]
    pub(super) fn remote_cursor(&self) -> Option<usize> {
        self.remote_active.filter(|_| self.remotes_open)
    }

    /// Whether a press at `position` is inside the open submenu, which sits
    /// outside the menu card's own bounds.
    pub(super) fn owns(&self, position: gpui::Point<gpui::Pixels>) -> bool {
        self.remotes_open && self.bounds.is_some_and(|bounds| bounds.contains(&position))
    }
}

/// Where a new chat runs now, to mark its row.
struct RunOnTarget {
    on_cloud: bool,
    cloud: Option<String>,
    space: Option<String>,
    device: Option<String>,
}

impl RunOnTarget {
    fn is(&self, row: &DeviceRow) -> bool {
        match &row.space {
            _ if self.on_cloud || row.cloud => {
                self.on_cloud && row.cloud && cloud_row_is(row, self.cloud.as_deref())
            }
            Some(space) => self.space.as_deref() == Some(space.id.as_str()),
            None => self.device.as_deref() == Some(row.device_id.as_str()),
        }
    }
}

/// What a row shows beside its name.
struct RowFace {
    glyph: &'static str,
    detail: Option<SharedString>,
    presence: crate::cloud::Presence,
    selected: bool,
    /// It can't be picked (the menu's note says why).
    disabled: bool,
}

/// A menu row: glyph, name, a muted detail, and the device's state.
/// Why the person's Cloud computer can't run the picked project: said under
/// the menu's rows, beside its muted row, so a computer that is up and
/// connected doesn't just go missing from the menu. `None` while there is
/// nothing sure to say (GitHub's list is still being read). Pure.
pub(super) fn cloud_cant_run_project(
    cloud_on: bool,
    repo: Option<&str>,
    github_connected: bool,
    reached: Option<bool>,
) -> Option<String> {
    if !cloud_on {
        return Some(
            "Turn on Cloud in Settings \u{2192} Cloud to run this project on your Cloud computer."
                .into(),
        );
    }
    let Some(repo) = repo else {
        return Some(
            "This project isn\u{2019}t on GitHub, so your Cloud computer can\u{2019}t get it.".into(),
        );
    };
    if !github_connected {
        return Some(
            "Connect GitHub in Settings \u{2192} Cloud to run this project on your Cloud computer."
                .into(),
        );
    }
    match reached {
        Some(false) => Some(format!(
            "Halterio\u{2019}s GitHub access doesn\u{2019}t include {repo}. Add it in Settings \u{2192} Cloud."
        )),
        _ => None,
    }
}

fn device_row(
    theme: &Theme,
    highlighted: bool,
    fade_key: String,
    label: SharedString,
    face: RowFace,
) -> gpui::Div {
    let asleep = matches!(
        face.presence,
        crate::cloud::Presence::Asleep | crate::cloud::Presence::Waking
    );
    let detailed = face.detail.is_some();
    popover::picker_row(
        theme,
        face.selected,
        highlighted && !face.disabled,
        fade_key,
    )
    .when(face.disabled, |el| el.opacity(0.45).cursor_default())
    .child(popover::picker_icon_slot(
        crate::icons::icon(face.glyph)
            .size(px(14.0))
            .text_color(theme.text_muted)
            .into_any_element(),
    ))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(6.0))
            // The name gives way only when nothing else can.
            .child(
                div()
                    .when(detailed, |el| el.flex_none())
                    .when(!detailed, |el| el.min_w_0().truncate())
                    .child(label),
            )
            .when_some(face.detail, |el, detail| {
                el.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::typography::ui_rems(10.0))
                        .text_color(theme.text_muted)
                        .child(detail),
                )
            }),
    )
    .when(face.presence.warns(), |el| {
        el.child(
            crate::icons::icon(crate::icons::WIFI_OFF)
                .size(px(12.0))
                .flex_none()
                .text_color(theme.warning.opacity(0.8)),
        )
    })
    // A sleeping Cloud computer is not a fault: it wakes when used.
    .when(asleep, |el| {
        el.child(
            crate::icons::icon(crate::icons::MOON)
                .size(px(12.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
    })
}

impl Pickers {
    pub(super) fn run_on_entries(&self, cx: &App) -> Vec<RunOnEntry> {
        let rows = self.device_rows(cx);
        let state = self.state.read(cx);
        group_entries(rows, state.local_device_id.as_deref(), |row| {
            row.cloud
                || state.is_cloud_computer(&row.device_id)
                || halterio_proto::is_cloud_device(&row.device_id, device_platform(state, row))
        })
    }

    fn run_on_target(&self, cx: &App) -> RunOnTarget {
        let state = self.state.read(cx);
        RunOnTarget {
            on_cloud: self.runs_on_cloud(cx),
            cloud: self.cloud_target(cx),
            space: state.selected_space_row().map(|space| space.id.clone()),
            device: state.effective_device_id(),
        }
    }

    /// The entry a new chat runs on now: where the keyboard cursor starts.
    pub(super) fn run_on_selected_index(&self, cx: &App) -> usize {
        let target = self.run_on_target(cx);
        self.run_on_entries(cx)
            .iter()
            .position(|entry| match entry {
                RunOnEntry::Cloud(row) | RunOnEntry::Local(row) => target.is(row),
                RunOnEntry::Remotes(rows) => rows.iter().any(|row| target.is(row)),
            })
            .unwrap_or(0)
    }

    fn remote_rows(&self, cx: &App) -> Vec<DeviceRow> {
        self.run_on_entries(cx)
            .into_iter()
            .find_map(|entry| match entry {
                RunOnEntry::Remotes(rows) => Some(rows),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Open the submenu. From the keyboard its cursor starts on the machine
    /// in use, else the first.
    fn open_remotes(&mut self, keyboard: bool, cx: &mut Context<Self>) {
        self.run_on.remotes_open = true;
        self.run_on.remote_active = keyboard.then(|| {
            let target = self.run_on_target(cx);
            self.remote_rows(cx)
                .iter()
                .position(|row| target.is(row))
                .unwrap_or(0)
        });
        cx.notify();
    }

    /// Enter on the highlighted entry.
    pub(super) fn run_on_activate(&mut self, cx: &mut Context<Self>) {
        match self.run_on_entries(cx).into_iter().nth(self.active) {
            Some(RunOnEntry::Cloud(row) | RunOnEntry::Local(row)) => self.pick_device_row(row, cx),
            Some(RunOnEntry::Remotes(_)) => self.open_remotes(true, cx),
            None => {}
        }
    }

    /// The keys the submenu takes ahead of the menu's own. Returns whether it
    /// took `event`.
    pub(super) fn run_on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        if !self.run_on.remotes_open {
            let on_remotes = matches!(
                self.run_on_entries(cx).get(self.active),
                Some(RunOnEntry::Remotes(_))
            );
            if key != "right" || !on_remotes {
                return false;
            }
            self.open_remotes(true, cx);
            cx.stop_propagation();
            return true;
        }
        match key {
            "escape" | "left" => self.run_on.close(),
            "up" | "down" => {
                let count = self.remote_rows(cx).len();
                let delta = if key == "up" { -1 } else { 1 };
                self.run_on.remote_active =
                    popover::menu_step(self.run_on.remote_active, count, delta);
                if let Some(ix) = self.run_on.remote_active {
                    self.run_on.scroll.scroll_to_item(ix);
                }
            }
            "enter" => {
                let row = self
                    .run_on
                    .remote_active
                    .and_then(|ix| self.remote_rows(cx).into_iter().nth(ix));
                if let Some(row) = row {
                    self.pick_device_row(row, cx);
                }
            }
            _ => return false,
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// The device chip's name and glyph off Cloud: this machine by what it
    /// is, any other by its own name.
    pub(super) fn run_on_chip(&self, cx: &App) -> (SharedString, &'static str) {
        let state = self.state.read(cx);
        let device_id = state.effective_device_id();
        let Some(id) = device_id.as_deref() else {
            return (this_machine_label().into(), crate::icons::LAPTOP);
        };
        if state.local_device_id.as_deref() == Some(id) {
            return (this_machine_label().into(), crate::icons::LAPTOP);
        }
        let platform = state
            .devices
            .iter()
            .find(|device| device.id == id)
            .map_or("", |device| device.platform.as_str());
        let glyph = if state.is_cloud_computer(id) {
            crate::icons::CLOUD
        } else {
            remote_glyph(id, platform)
        };
        let name = state.device_name(id).unwrap_or("Unknown device");
        (name.to_string().into(), glyph)
    }

    fn row_face(
        &self,
        row: &DeviceRow,
        target: &RunOnTarget,
        glyph: &'static str,
        cx: &App,
    ) -> RowFace {
        let state = self.state.read(cx);
        let presence = if row.cloud && !state.is_cloud_computer(&row.device_id) {
            crate::cloud::Presence::Available
        } else if row.cloud && !state.cloud_computer_awake(&row.device_id) {
            // An asleep Cloud computer wakes when used.
            crate::cloud::Presence::Asleep
        } else {
            state.device_presence(&row.device_id, chrono::Utc::now())
        };
        RowFace {
            glyph,
            detail: row.detail.clone().map(SharedString::from),
            presence,
            selected: target.is(row),
            disabled: row.disabled.is_some(),
        }
    }

    /// The menu: a heading, then Cloud, this machine and the remote
    /// machines' row.
    pub(super) fn render_run_on_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let target = self.run_on_target(cx);
        let entries = self.run_on_entries(cx);
        let active = self.active;
        let scrollbar = popover::rail(self, "device-scrollbar", &theme, cx);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(entries.len());
        for (ix, entry) in entries.into_iter().enumerate() {
            let (row, glyph, label): (DeviceRow, _, SharedString) = match entry {
                RunOnEntry::Cloud(row) => {
                    let label = row.name.clone().into();
                    (row, crate::icons::CLOUD, label)
                }
                RunOnEntry::Local(row) => (row, crate::icons::LAPTOP, this_machine_label().into()),
                RunOnEntry::Remotes(remotes) => {
                    rows.push(self.render_remotes_entry(ix, remotes, &target, &theme, cx));
                    continue;
                }
            };
            let face = self.row_face(&row, &target, glyph, cx);
            rows.push(
                device_row(
                    &theme,
                    ix == active,
                    format!("run-on-row-{ix}"),
                    label,
                    face,
                )
                .id(("run-on-row", ix))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_device_row(row.clone(), cx);
                }))
                .into_any_element(),
            );
        }
        // What the picked Cloud computer does on the send, then why the
        // muted rows can't be picked, each said once.
        let mut notes: Vec<SharedString> = Vec::new();
        for row in self.device_rows(cx) {
            let picked = row.cloud && target.is(&row);
            for note in [row.note.filter(|_| picked), row.disabled]
                .into_iter()
                .flatten()
            {
                let note = SharedString::from(note);
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
        }
        let body: AnyElement = if rows.is_empty() {
            div()
                .p(px(Theme::SPACE_SM))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_faint)
                .child(SharedString::from("No computers yet."))
                .into_any_element()
        } else {
            popover::menu_scroll_host("device-list-host")
                .on_hover(cx.listener(Self::on_menu_list_hover))
                .child(popover::faded_menu_list(
                    &self.menu_scroll,
                    popover::menu_scroll_list("device-list", &self.menu_scroll)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .max_h(px(self.list_budget(40.0)))
                        .children(rows),
                ))
                .children(scrollbar)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .child(popover::menu_heading(&theme, "Run on"))
            .child(body)
            .children(notes.into_iter().map(|note| {
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_muted)
                    .child(note)
            }))
            .into_any_element()
    }

    /// The "Remote machines" row. Hovering, clicking or pressing Right opens
    /// its submenu; leaving both, other than toward the submenu, closes it.
    fn render_remotes_entry(
        &mut self,
        ix: usize,
        remotes: Vec<DeviceRow>,
        target: &RunOnTarget,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.run_on.remotes_open;
        let in_use: Option<SharedString> = remotes
            .iter()
            .find(|row| target.is(row))
            .map(|row| row.name.clone().into());
        let entity = cx.entity().downgrade();
        let exit_entity = cx.entity().downgrade();
        let mut row = popover::picker_row(
            theme,
            in_use.is_some(),
            open || ix == self.active,
            "run-on-remotes".to_string(),
        )
        .id("run-on-remotes")
        .relative()
        .on_click(cx.listener(|this, _, _, cx| {
            this.run_on.hover.reset();
            if !this.run_on.remotes_open {
                this.open_remotes(false, cx);
            }
            cx.stop_propagation();
        }))
        .child(popover::picker_icon_slot(
            crate::icons::icon(crate::icons::MONITOR)
                .size(px(14.0))
                .text_color(theme.text_muted)
                .into_any_element(),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(REMOTES_LABEL)),
        )
        .when_some(in_use, |el, name| {
            el.child(
                div()
                    .max_w(px(84.0))
                    .truncate()
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_muted)
                    .child(name),
            )
        })
        .child(
            crate::icons::icon(crate::icons::ALT_ARROW_RIGHT)
                .size(px(12.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
        .child(
            gpui::canvas(
                move |bounds, window, cx| {
                    let left =
                        bounds.right() + px(SUBMENU_WIDTH + 12.0) > window.viewport_size().width;
                    let _ = entity.update(cx, |this, cx| {
                        if this.run_on.on_left != left {
                            this.run_on.on_left = left;
                            cx.notify();
                        }
                    });
                },
                move |trigger, _, window, _| {
                    if !open {
                        return;
                    }
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Bubble {
                            return;
                        }
                        let _ = exit_entity.update(cx, |this, cx| {
                            let (bounds, left) = (this.run_on.bounds, this.run_on.on_left);
                            if !this.run_on.remotes_open
                                || this.run_on.hover.contains_pointer(
                                    trigger,
                                    bounds,
                                    event.position,
                                    left,
                                )
                            {
                                return;
                            }
                            this.run_on.close();
                            cx.notify();
                        });
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
        if open {
            let submenu = self.render_remotes_submenu(remotes, target, theme, cx);
            row = row.child(popover::nested_menu(
                "run-on-remotes-menu",
                submenu,
                self.run_on.on_left,
            ));
        }
        // Hover on a stable wrapper: the row restyles as the submenu opens.
        div()
            .id("run-on-remotes-hover")
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if *hovered && !this.run_on.remotes_open {
                    this.run_on.hover.record_origin(window.mouse_position());
                    this.open_remotes(false, cx);
                }
            }))
            .child(row)
            .into_any_element()
    }

    /// The submenu's card: one row per remote machine (per checkout when a
    /// machine holds several of the project).
    fn render_remotes_submenu(
        &mut self,
        remotes: Vec<DeviceRow>,
        target: &RunOnTarget,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.run_on.remote_active;
        let mut rows: Vec<AnyElement> = Vec::with_capacity(remotes.len());
        for (ix, row) in remotes.into_iter().enumerate() {
            let glyph = {
                let state = self.state.read(cx);
                remote_glyph(&row.device_id, device_platform(state, &row))
            };
            let face = self.row_face(&row, target, glyph, cx);
            let label: SharedString = row.name.clone().into();
            rows.push(
                device_row(
                    theme,
                    active == Some(ix),
                    format!("run-on-remote-{ix}"),
                    label,
                    face,
                )
                .id(("run-on-remote", ix))
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_device_row(row.clone(), cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
            );
        }
        let entity = cx.entity().downgrade();
        popover::popover_card(theme)
            .w(px(SUBMENU_WIDTH))
            .relative()
            .child(
                div()
                    .id("run-on-remote-list")
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.run_on.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |this, _| this.run_on.bounds = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

fn device_platform<'a>(state: &'a AppState, row: &DeviceRow) -> &'a str {
    state
        .devices
        .iter()
        .find(|device| device.id == row.device_id)
        .map_or("", |device| device.platform.as_str())
}

/// A remote machine's glyph: its platform's, never this machine's laptop.
fn remote_glyph(device_id: &str, platform: &str) -> &'static str {
    match crate::cloud::device_glyph(device_id, platform) {
        crate::icons::LAPTOP => crate::icons::MONITOR,
        glyph => glyph,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(device: &str, cloud: bool) -> DeviceRow {
        DeviceRow {
            device_id: device.into(),
            name: device.into(),
            space: None,
            detail: None,
            cloud,
            disabled: None,
            note: None,
        }
    }

    #[test]
    fn a_cloud_computer_that_cant_run_the_project_says_why() {
        let repo = Some("acme/site");
        assert_eq!(
            cloud_cant_run_project(false, repo, true, Some(true)).as_deref(),
            Some("Turn on Cloud in Settings \u{2192} Cloud to run this project on your Cloud computer.")
        );
        assert_eq!(
            cloud_cant_run_project(true, None, true, None).as_deref(),
            Some("This project isn\u{2019}t on GitHub, so your Cloud computer can\u{2019}t get it.")
        );
        assert_eq!(
            cloud_cant_run_project(true, repo, false, None).as_deref(),
            Some("Connect GitHub in Settings \u{2192} Cloud to run this project on your Cloud computer.")
        );
        assert_eq!(
            cloud_cant_run_project(true, repo, true, Some(false)).as_deref(),
            Some("Halterio\u{2019}s GitHub access doesn\u{2019}t include acme/site. Add it in Settings \u{2192} Cloud.")
        );
        // Still reading GitHub's list: nothing sure to say yet.
        assert_eq!(cloud_cant_run_project(true, repo, true, None), None);
    }

    #[test]
    fn cloud_leads_then_this_machine_then_one_entry_for_the_rest() {
        let rows = vec![
            row("vps", false),
            row("mac", false),
            row("cc", true),
            row("nas", false),
        ];
        assert_eq!(
            group_entries(rows, Some("mac"), |row| row.cloud),
            [
                RunOnEntry::Cloud(row("cc", true)),
                RunOnEntry::Local(row("mac", false)),
                RunOnEntry::Remotes(vec![row("vps", false), row("nas", false)]),
            ]
        );
    }

    #[test]
    fn a_cloud_computers_clone_is_not_a_second_cloud_row() {
        // Cloud reaches the project: the Cloud row stands for the computer.
        assert!(behind_cloud_row(true, false, true));
        // The checkout the person picked stays in the menu.
        assert!(!behind_cloud_row(true, true, true));
        // Cloud doesn't reach the repository: the clone is the only way there.
        assert!(!behind_cloud_row(false, false, true));
        assert!(!behind_cloud_row(true, false, false));
    }

    #[test]
    fn no_remote_machines_means_no_submenu_row() {
        assert_eq!(
            group_entries(vec![row("mac", false)], Some("mac"), |row| row.cloud),
            [RunOnEntry::Local(row("mac", false))]
        );
        assert!(group_entries(Vec::new(), Some("mac"), |row| row.cloud).is_empty());
    }
}
