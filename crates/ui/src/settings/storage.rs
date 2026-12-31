//! Settings → Storage (IM25, `halterio_proto::storage`): what Halterio keeps
//! on one computer (the session database, run journals, attachments, logs,
//! the agents it installed, each worktree) and the agents' own files it doesn't manage, measured on
//! that computer when the page opens or someone asks again
//! (`GetStorageUsage`, device-addressed like the worktree settings).
//!
//! Clean up lists exactly what it will remove and asks first; the engine
//! checks each item again (`CleanUpStorage`), and keeps a worktree with
//! uncommitted changes or commits on no other branch whatever the page sent.

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};

use halterio_proto::storage::{
    CleanupRequest, CleanupResult, StorageUsage, WorktreeOwner, WorktreeUsage, format_bytes,
};
use halterio_rpc::methods;

use crate::icons::{self, icon};
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// How many worktrees the confirmation names before "and N more".
const NAMED_IN_DIALOG: usize = 5;

/// What a worktree's owner reads as.
pub fn owner_label(owner: WorktreeOwner) -> &'static str {
    match owner {
        WorktreeOwner::Active => "In use",
        WorktreeOwner::Settled => "Settled",
        WorktreeOwner::RecentlyDeleted => "In Recently deleted",
        WorktreeOwner::Gone => "Session removed",
        WorktreeOwner::Unknown => "Not known here",
    }
}

/// A worktree's name: its session's title, else its folder's name.
pub fn worktree_name(worktree: &WorktreeUsage) -> String {
    worktree
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| {
            std::path::Path::new(&worktree.path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| worktree.path.clone())
        })
}

/// The page's order: what a cleanup removes first, then what it keeps, then
/// worktrees in use; the largest first within each.
pub fn ordered(worktrees: &[WorktreeUsage]) -> Vec<&WorktreeUsage> {
    let group = |w: &WorktreeUsage| {
        if w.removable() {
            0
        } else if matches!(w.owner, WorktreeOwner::Settled | WorktreeOwner::Gone) {
            1
        } else {
            2
        }
    };
    let mut out: Vec<&WorktreeUsage> = worktrees.iter().collect();
    out.sort_by(|a, b| {
        group(a)
            .cmp(&group(b))
            .then(b.bytes.cmp(&a.bytes))
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

/// Everything measured, in bytes (agents' own files apart).
pub fn total_bytes(usage: &StorageUsage) -> u64 {
    usage.database.bytes
        + usage.journals.bytes
        + usage.uploads.bytes
        + usage.logs.bytes
        + usage.agent_installs.bytes
        + usage.worktrees.iter().map(|w| w.bytes).sum::<u64>()
}

/// The confirmation's list: one line per thing a cleanup removes.
pub fn cleanup_lines(usage: &StorageUsage) -> Vec<String> {
    let removable: Vec<&WorktreeUsage> = ordered(&usage.worktrees)
        .into_iter()
        .filter(|w| w.removable())
        .collect();
    let mut lines: Vec<String> = removable
        .iter()
        .take(NAMED_IN_DIALOG)
        .map(|w| {
            format!(
                "The worktree \u{201C}{}\u{201D} ({})",
                worktree_name(w),
                format_bytes(w.bytes)
            )
        })
        .collect();
    if removable.len() > NAMED_IN_DIALOG {
        let rest = &removable[NAMED_IN_DIALOG..];
        let bytes = rest.iter().map(|w| w.bytes).sum();
        lines.push(format!(
            "{} more worktree{} ({})",
            rest.len(),
            if rest.len() == 1 { "" } else { "s" },
            format_bytes(bytes)
        ));
    }
    let journals = &usage.orphan_journals;
    if !journals.is_empty() {
        lines.push(format!(
            "Run journals of {} session{} that no longer exist ({})",
            journals.count,
            if journals.count == 1 { "" } else { "s" },
            format_bytes(journals.bytes)
        ));
    }
    let staging = &usage.upload_staging;
    if !staging.is_empty() {
        lines.push(format!(
            "{} abandoned upload{} ({})",
            staging.count,
            if staging.count == 1 { "" } else { "s" },
            format_bytes(staging.bytes)
        ));
    }
    if !usage.unused_installs.is_empty() {
        lines.push(format!(
            "Old agent versions and install files ({})",
            format_bytes(usage.unused_installs.bytes)
        ));
    }
    if usage.database_reclaimable > 0 {
        lines.push(format!(
            "Free space in the session database ({})",
            format_bytes(usage.database_reclaimable)
        ));
    }
    lines
}

/// What the toast says after a cleanup.
pub fn result_message(result: &CleanupResult) -> String {
    let freed = format!("Freed {}", format_bytes(result.freed_bytes));
    match result.kept_worktrees.len() {
        0 => freed,
        1 => format!("{freed}. 1 worktree changed since it was measured and was kept."),
        n => format!("{freed}. {n} worktrees changed since they were measured and were kept."),
    }
}

pub struct StoragePage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    device_select: widgets::SelectState,
    /// The computer measured; `None` is this one.
    target: Option<String>,
    usage: Loadable<StorageUsage>,
    /// The confirmation, with what it would send.
    confirm: Option<CleanupRequest>,
    cleaning: bool,
    error: Option<SharedString>,
    task: Option<Task<()>>,
    _observe: Subscription,
}

impl StoragePage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            device_select: widgets::SelectState::default(),
            target: None,
            usage: Loadable::Idle,
            confirm: None,
            cleaning: false,
            error: None,
            task: None,
            _observe: observe,
        };
        page.measure(cx);
        page
    }

    /// Escape that reached Settings unclaimed closes the dialog first.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.confirm.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// The selected computer's name, when it isn't this one.
    fn target_name(&self, cx: &App) -> Option<String> {
        let target = self.target.as_deref()?;
        self.state
            .read(cx)
            .devices
            .iter()
            .find(|device| device.id == target)
            .map(|device| device.name.clone())
            .filter(|name| !name.trim().is_empty())
    }

    fn params(&self, mut params: serde_json::Value) -> serde_json::Value {
        params["targetDeviceId"] = serde_json::json!(self.target);
        params
    }

    /// Measure the selected computer (on demand: the page opened, the
    /// computer changed, or Measure again).
    fn measure(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.usage =
                Loadable::Error(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.usage = Loadable::Loading;
        let params = self.params(serde_json::json!({}));
        let outdated = match self.target_name(cx) {
            Some(name) => format!("Update Halterio on {name} to see its storage."),
            None => "Update Halterio on this computer to see its storage.".to_string(),
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::GET_STORAGE_USAGE, params)
                .await
                .map_err(|error| match error {
                    halterio_rpc::RpcError::UnknownMethod(_) => outdated,
                    _ => crate::user_error::rpc("measure the storage", &error),
                })
                .and_then(|value| {
                    serde_json::from_value::<StorageUsage>(value)
                        .map_err(|error| crate::user_error::describe("measure the storage", error))
                });
            this.update(cx, |page, cx| {
                page.task = None;
                page.usage = match result {
                    Ok(usage) => Loadable::Ready(usage),
                    Err(error) => Loadable::Error(error),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn open_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(usage) = self.usage.ready() else {
            return;
        };
        let request = usage.cleanup_request();
        if request.is_empty() || self.task.is_some() {
            return;
        }
        self.confirm = Some(request);
        cx.notify();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.confirm.take() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.params(serde_json::to_value(&request).unwrap_or_default());
        self.cleaning = true;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CLEAN_UP_STORAGE, params)
                .await
                .map_err(|error| crate::user_error::rpc("clean up", &error))
                .and_then(|value| {
                    serde_json::from_value::<CleanupResult>(value)
                        .map_err(|error| crate::user_error::describe("clean up", error))
                });
            this.update(cx, |page, cx| {
                page.task = None;
                page.cleaning = false;
                match result {
                    Ok(result) => crate::toast::success(cx, result_message(&result)),
                    Err(error) => page.error = Some(error.into()),
                }
                page.measure(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// Fixture hook: show `usage` as if measured, optionally with the
    /// cleanup confirmation open.
    pub fn fixture_usage(&mut self, usage: StorageUsage, confirm: bool, cx: &mut Context<Self>) {
        self.task = None;
        self.usage = Loadable::Ready(usage);
        if confirm {
            self.open_confirm(cx);
        }
        cx.notify();
    }

    /// Fixture hook: show the end of the page.
    pub fn fixture_scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (mut devices, local_id) = {
            let s = self.state.read(cx);
            (s.devices.clone(), s.local_device_id.clone())
        };
        // Phones keep no sessions of their own.
        devices.retain(|device| !matches!(device.platform.as_str(), "ios" | "android"));
        devices.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let effective = self.target.clone().or_else(|| local_id.clone());
        let glyph = |platform: &str| match platform {
            "macos" | "darwin" => icons::LAPTOP,
            _ => icons::MONITOR,
        };
        let mut targets: Vec<Option<String>> = Vec::new();
        let mut options = Vec::new();
        for device in &devices {
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let glyph = glyph(&device.platform);
            let muted = theme.text_muted;
            let option = widgets::SelectOption::new(device.name.clone()).leading(move || {
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            options.push(if is_local {
                option.detail("You")
            } else {
                option
            });
            targets.push((!is_local).then(|| device.id.clone()));
        }
        let selected = match devices
            .iter()
            .position(|d| Some(d.id.as_str()) == effective.as_deref())
        {
            Some(ix) => ix,
            None => {
                let muted = theme.text_muted;
                options.push(
                    widgets::SelectOption::new("This computer").leading(move || {
                        icon(icons::LAPTOP)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(muted)
                            .into_any_element()
                    }),
                );
                targets.push(self.target.clone());
                options.len() - 1
            }
        };
        widgets::select(
            "storage-device-switcher",
            "Computer",
            theme,
            |page: &mut Self| &mut page.device_select,
        )
        .options(options, selected)
        .menu_width(260.0)
        .heading("Computers")
        .on_select(move |page, ix, _, cx| {
            if let Some(target) = targets.get(ix) {
                widgets::close_select(page, |page: &mut Self| &mut page.device_select, cx);
                // A cleanup running keeps its computer: switching would drop
                // its result.
                if page.target != *target && !page.cleaning {
                    page.target = target.clone();
                    page.confirm = None;
                    page.measure(cx);
                }
            }
        })
        .render(&self.device_select, cx)
        .into_any_element()
    }

    fn render_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.confirm.as_ref()?;
        let usage = self.usage.ready()?;
        let theme = Theme::of(cx).for_popup();
        let lines = cleanup_lines(usage);
        let kept = usage
            .worktrees
            .iter()
            .filter(|w| {
                !w.removable() && matches!(w.owner, WorktreeOwner::Settled | WorktreeOwner::Gone)
            })
            .count();
        let mut list = div().mt(px(10.0)).flex().flex_col().gap(px(4.0));
        for line in lines {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .line_height(px(18.0))
                    .text_color(theme.text)
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child("\u{2022}"),
                    )
                    .child(div().min_w_0().child(SharedString::from(line))),
            );
        }
        let note = match kept {
            0 => "This can\u{2019}t be undone.".to_string(),
            1 => "1 worktree with work in it stays. This can\u{2019}t be undone.".to_string(),
            n => format!("{n} worktrees with work in them stay. This can\u{2019}t be undone."),
        };
        let title = match self.target_name(cx) {
            Some(name) => format!("Clean up {name}?"),
            None => "Clean up this computer?".to_string(),
        };
        let card = popover::dialog_card(&theme)
            .w(px(420.0))
            .child(popover::dialog_title(&theme, &title))
            .child(
                div()
                    .mt(px(6.0))
                    .child(popover::dialog_body(&theme, "These will be removed:")),
            )
            .child(list)
            .child(div().mt(px(10.0)).child(popover::dialog_body(&theme, note)))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "storage-cancel")
                            .id("storage-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_danger(&theme, "Clean up")
                            .id("storage-confirm")
                            .debug_selector(|| "storage-confirm".into())
                            .on_click(cx.listener(|this, _, _, cx| this.confirmed(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("storage-dialog", viewport, card))
    }
}

impl popover::ScrollRailHost for StoragePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// One measured row: a glyph, a title over muted lines, the size on the right.
fn size_row(
    theme: &Theme,
    first: bool,
    glyph: &'static str,
    title: String,
    lines: Vec<Vec<String>>,
    bytes: u64,
) -> gpui::Div {
    let mut text = div().flex_1().min_w_0().flex().flex_col().child(
        div()
            .min_w_0()
            .truncate()
            .text_size(crate::typography::ui_rems(13.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(SharedString::from(title)),
    );
    for fragments in lines.into_iter().filter(|line| !line.is_empty()) {
        text = text.child(widgets::meta_line(
            theme,
            fragments
                .into_iter()
                .map(|fragment| div().truncate().child(fragment).into_any_element())
                .collect(),
        ));
    }
    widgets::card_row(theme, first)
        .flex_nowrap()
        .gap(px(12.0))
        .child(widgets::row_tile(theme, glyph))
        .child(text)
        .child(
            div()
                .flex_none()
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text)
                .child(SharedString::from(format_bytes(bytes))),
        )
}

impl Render for StoragePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let dialog = self.render_dialog(window.viewport_size(), cx);
        let theme = Theme::of(cx).for_settings_surface();
        let switcher = self.render_device_switcher(&theme, cx);
        let busy = self.task.is_some();
        let cleaning = self.cleaning;
        let cleanable = self
            .usage
            .ready()
            .map(|usage| !usage.cleanup_request().is_empty())
            .unwrap_or(false);

        let clean_up = widgets::action_button(&theme, widgets::ActionTone::QuietDanger)
            .id("storage-clean-up")
            .debug_selector(|| "storage-clean-up".into())
            .flex_none()
            .when(!cleanable || busy, |el| el.opacity(0.4).cursor_default())
            .tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_click(cx.listener(|this, _, _, cx| this.open_confirm(cx)))
            .child(
                icon(icons::TRASH_BIN_MINIMALISTIC)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .child(SharedString::from(if cleaning {
                "Cleaning up\u{2026}"
            } else {
                "Clean up\u{2026}"
            }));
        let again = widgets::action_button(&theme, widgets::ActionTone::Quiet)
            .id("storage-measure")
            .flex_none()
            .when(busy, |el| el.opacity(0.4).cursor_default())
            .tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.task.is_none() {
                    this.measure(cx);
                }
            }))
            .child(
                icon(icons::REFRESH)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .child(SharedString::from("Measure again"));

        let body: AnyElement = match &self.usage {
            Loadable::Ready(usage) => self.render_usage(usage, &theme),
            Loadable::Error(error) => div()
                .mt(px(24.0))
                .px(px(8.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(error.clone()))
                .into_any_element(),
            Loadable::Idle | Loadable::Loading => div()
                .mt(px(24.0))
                .px(px(8.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(
                    "Measuring\u{2026} Large worktrees take a moment.",
                ))
                .into_any_element(),
        };

        let scrollbar = popover::rail(self, "storage-page-scrollbar", &theme, cx);
        div()
            .id("storage-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("storage-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_end()
                                        .gap(px(16.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(widgets::page_header(&theme, "Storage", None))
                                                .child(widgets::page_subtitle(
                                                    &theme,
                                                    "What Halterio keeps on each computer. Worktrees stay until you clean up.",
                                                )),
                                        )
                                        .child(clean_up),
                                )
                                .child(
                                    div()
                                        .mt(px(16.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(switcher)
                                        .child(div().flex_1())
                                        .child(again),
                                )
                                .child(body),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

impl StoragePage {
    fn render_usage(&self, usage: &StorageUsage, theme: &Theme) -> AnyElement {
        let measured = DateTime::<Utc>::from_timestamp_millis(usage.measured_at_ms)
            .map(|at| crate::state::format_time_ago(at, Utc::now()))
            .unwrap_or_default();
        let cleanable = usage.cleanable_bytes();
        let mut summary = vec![
            format!("{} in all", format_bytes(total_bytes(usage))),
            if cleanable > 0 {
                format!("{} can be cleaned up", format_bytes(cleanable))
            } else {
                "Nothing to clean up".into()
            },
        ];
        if !measured.is_empty() {
            summary.insert(0, format!("Measured {measured}"));
        }
        if !usage.in_sync {
            summary.push("Waiting to sync before offering removed sessions\u{2019} files".into());
        }

        // Halterio's own data.
        let mut database_lines = vec![vec![usage.database.path.clone()]];
        if usage.database_reclaimable > 0 {
            database_lines.insert(
                0,
                vec![format!(
                    "{} of free space can be reclaimed",
                    format_bytes(usage.database_reclaimable)
                )],
            );
        }
        let mut journal_lines = vec![
            vec!["Halterio trims these on its own".to_string()],
            vec![usage.journals.path.clone()],
        ];
        if !usage.orphan_journals.is_empty() {
            journal_lines[0].push(format!(
                "{} from sessions that no longer exist ({})",
                usage.orphan_journals.count,
                format_bytes(usage.orphan_journals.bytes)
            ));
        }
        let mut upload_lines = vec![
            vec!["Shared between sessions, so they stay".to_string()],
            vec![usage.uploads.path.clone()],
        ];
        if !usage.upload_staging.is_empty() {
            upload_lines[0].push(format!(
                "{} abandoned ({})",
                usage.upload_staging.count,
                format_bytes(usage.upload_staging.bytes)
            ));
        }
        let data = widgets::section_card(theme)
            .mt_0()
            .child(size_row(
                theme,
                true,
                icons::DOCUMENT,
                "Sessions".into(),
                database_lines,
                usage.database.bytes,
            ))
            .child(size_row(
                theme,
                false,
                icons::LIST,
                "Run journals".into(),
                journal_lines,
                usage.journals.bytes,
            ))
            .child(size_row(
                theme,
                false,
                icons::PAPERCLIP,
                "Attachments".into(),
                upload_lines,
                usage.uploads.bytes,
            ))
            .child(size_row(
                theme,
                false,
                icons::FOLDER,
                "Logs".into(),
                vec![vec![usage.logs.path.clone()]],
                usage.logs.bytes,
            ))
            // An older Halterio doesn't say.
            .when(!usage.agent_installs.path.is_empty(), |card| {
                let mut lines = vec![vec![usage.agent_installs.path.clone()]];
                if !usage.unused_installs.is_empty() {
                    lines.insert(
                        0,
                        vec![format!(
                            "{} of old versions and install files can go",
                            format_bytes(usage.unused_installs.bytes)
                        )],
                    );
                }
                card.child(size_row(
                    theme,
                    false,
                    icons::DOWNLOAD,
                    "Agents Halterio installed".into(),
                    lines,
                    usage.agent_installs.bytes,
                ))
            });

        let worktrees: AnyElement = if usage.worktrees.is_empty() {
            widgets::section_card(theme)
                .mt_0()
                .child(
                    div()
                        .px(px(16.0))
                        .py(px(16.0))
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from("No worktrees on this computer")),
                )
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = ordered(&usage.worktrees)
                .into_iter()
                .enumerate()
                .map(|(ix, w)| {
                    let mut first = vec![owner_label(w.owner).to_string()];
                    if let Some(branch) = &w.branch {
                        first.push(branch.clone());
                    }
                    if w.removable() {
                        first.push("Removed when you clean up".into());
                    } else if let Some(kept) = &w.kept {
                        first.push(format!("Kept: {kept}"));
                    }
                    size_row(
                        theme,
                        ix == 0,
                        icons::GIT_BRANCH,
                        worktree_name(w),
                        vec![first, vec![w.path.clone()]],
                        w.bytes,
                    )
                    .id(("storage-worktree", ix))
                    .into_any_element()
                })
                .collect();
            widgets::section_card(theme)
                .mt_0()
                .children(rows)
                .into_any_element()
        };

        let agents: Option<AnyElement> = (!usage.agent_files.is_empty()).then(|| {
            let rows: Vec<AnyElement> = usage
                .agent_files
                .iter()
                .enumerate()
                .map(|(ix, files)| {
                    size_row(
                        theme,
                        ix == 0,
                        icons::FOLDER,
                        files.agent.clone(),
                        vec![
                            vec!["Not managed by Halterio".into()],
                            vec![files.size.path.clone()],
                        ],
                        files.size.bytes,
                    )
                    .into_any_element()
                })
                .collect();
            widgets::section(
                theme,
                "Agents\u{2019} own files",
                widgets::section_card(theme).mt_0().children(rows),
            )
            .child(widgets::section_footnote(
                theme,
                "Halterio leaves these alone",
                "Each agent keeps its session history here and cleans it up itself.",
            ))
            .into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .child(
                div().mt(px(12.0)).px(px(8.0)).child(widgets::meta_line(
                    theme,
                    summary
                        .into_iter()
                        .map(|text| div().child(text).into_any_element())
                        .collect(),
                )),
            )
            .child(widgets::section(theme, "Halterio\u{2019}s data", data))
            .child(widgets::section(theme, "Worktrees", worktrees))
            .children(agents)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::storage::{Cleanable, KeptWorktree, SizedPath};

    fn worktree(path: &str, owner: WorktreeOwner, kept: Option<&str>, bytes: u64) -> WorktreeUsage {
        WorktreeUsage {
            path: path.into(),
            bytes,
            owner,
            session_id: None,
            title: None,
            branch: None,
            kept: kept.map(str::to_owned),
        }
    }

    pub(super) fn usage() -> StorageUsage {
        StorageUsage {
            measured_at_ms: 0,
            database: SizedPath {
                path: "/d/docs.sqlite3".into(),
                bytes: 10_000_000,
                files: 2,
            },
            database_reclaimable: 40_000_000,
            journals: SizedPath::default(),
            orphan_journals: Cleanable {
                count: 3,
                bytes: 2_500_000,
            },
            uploads: SizedPath::default(),
            upload_staging: Cleanable::default(),
            logs: SizedPath::default(),
            agent_installs: SizedPath::default(),
            unused_installs: Cleanable {
                count: 2,
                bytes: 61_000_000,
            },
            worktrees: vec![
                worktree("/w/small-settled", WorktreeOwner::Settled, None, 1_000_000),
                worktree("/w/live", WorktreeOwner::Active, None, 900_000_000),
                worktree("/w/big-gone", WorktreeOwner::Gone, None, 3_000_000_000),
                worktree(
                    "/w/dirty",
                    WorktreeOwner::Settled,
                    Some("It has uncommitted changes"),
                    5_000_000,
                ),
            ],
            agent_files: Vec::new(),
            in_sync: true,
        }
    }

    #[test]
    fn removable_worktrees_come_first_largest_first() {
        let usage = usage();
        let order: Vec<&str> = ordered(&usage.worktrees)
            .iter()
            .map(|w| w.path.as_str())
            .collect();
        assert_eq!(
            order,
            ["/w/big-gone", "/w/small-settled", "/w/dirty", "/w/live"]
        );
    }

    #[test]
    fn the_confirmation_names_everything_it_removes() {
        assert_eq!(
            cleanup_lines(&usage()),
            [
                "The worktree \u{201C}big-gone\u{201D} (3.0 GB)",
                "The worktree \u{201C}small-settled\u{201D} (1.0 MB)",
                "Run journals of 3 sessions that no longer exist (2.5 MB)",
                "Old agent versions and install files (61.0 MB)",
                "Free space in the session database (40.0 MB)",
            ]
        );
        let mut many = usage();
        many.worktrees = (0..7)
            .map(|i| worktree(&format!("/w/{i}"), WorktreeOwner::Gone, None, 1_000))
            .collect();
        let lines = cleanup_lines(&many);
        assert_eq!(lines[NAMED_IN_DIALOG], "2 more worktrees (2.0 KB)");
    }

    #[test]
    fn the_result_says_what_was_freed_and_what_stayed() {
        let mut result = CleanupResult {
            freed_bytes: 1_400_000_000,
            ..Default::default()
        };
        assert_eq!(result_message(&result), "Freed 1.4 GB");
        result.kept_worktrees.push(KeptWorktree {
            path: "/w".into(),
            reason: "x".into(),
        });
        assert_eq!(
            result_message(&result),
            "Freed 1.4 GB. 1 worktree changed since it was measured and was kept."
        );
    }

    fn page(
        cx: &mut gpui::TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui::WindowHandle<StoragePage>,
        tokio::runtime::Runtime,
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        use gpui::AppContext;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.set_test_engine(engine);
                state
            });
            StoragePage::new(state, cx)
        });
        (dir, window, runtime, requests, replies)
    }

    /// The next call the page sent, answered with `reply`.
    fn answer(
        cx: &mut gpui::TestAppContext,
        runtime: &tokio::runtime::Runtime,
        requests: &mut tokio::sync::mpsc::Receiver<String>,
        replies: &tokio::sync::mpsc::Sender<String>,
        reply: serde_json::Value,
    ) -> serde_json::Value {
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().expect("a request")).unwrap();
        let reply = serde_json::json!({"id": request["id"], "ok": reply});
        runtime.block_on(async {
            replies.send(reply.to_string()).await.unwrap();
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
        request
    }

    #[gpui::test]
    fn opening_measures_and_clean_up_sends_only_what_it_listed(cx: &mut gpui::TestAppContext) {
        let (_dir, window, runtime, mut requests, replies) = page(cx);
        let _guard = runtime.enter();
        let measured = answer(
            cx,
            &runtime,
            &mut requests,
            &replies,
            serde_json::to_value(usage()).unwrap(),
        );
        assert_eq!(measured["method"], methods::GET_STORAGE_USAGE);
        assert_eq!(
            measured["params"]["targetDeviceId"],
            serde_json::Value::Null
        );

        // Clean up asks first; Escape takes the question back.
        window
            .update(cx, |page, _, cx| {
                page.open_confirm(cx);
                assert!(page.dismiss_on_escape(cx));
                assert!(page.confirm.is_none());
                page.open_confirm(cx);
                page.confirmed(cx);
            })
            .unwrap();
        let cleaned = answer(
            cx,
            &runtime,
            &mut requests,
            &replies,
            serde_json::to_value(CleanupResult {
                freed_bytes: 3_000_000_000,
                ..Default::default()
            })
            .unwrap(),
        );
        assert_eq!(cleaned["method"], methods::CLEAN_UP_STORAGE);
        let mut sent = cleaned["params"].clone();
        sent.as_object_mut().unwrap().remove("targetDeviceId");
        let sent: CleanupRequest = serde_json::from_value(sent).unwrap();
        assert_eq!(sent.worktrees, ["/w/small-settled", "/w/big-gone"]);
        assert!(sent.journals && sent.database && sent.unused_installs && !sent.upload_staging);
        window
            .update(cx, |_, _, cx| {
                assert!(
                    crate::toast::messages(cx)
                        .iter()
                        .any(|m| m.as_ref() == "Freed 3.0 GB"),
                    "{:?}",
                    crate::toast::messages(cx)
                );
            })
            .unwrap();
        // Then it measures again.
        let again = answer(
            cx,
            &runtime,
            &mut requests,
            &replies,
            serde_json::to_value(StorageUsage::default()).unwrap(),
        );
        assert_eq!(again["method"], methods::GET_STORAGE_USAGE);
        window
            .update(cx, |page, _, cx| {
                // Nothing left to clean: the button does nothing.
                page.open_confirm(cx);
                assert!(page.confirm.is_none());
            })
            .unwrap();
    }
}
