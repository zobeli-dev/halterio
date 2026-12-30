//! Settings → About: the version, the diagnostics a bug report carries, and
//! Performance (plan item Q2): live memory and CPU of the UI, the engine and
//! each agent process, against Q1's budget, with the budget line drawn on the
//! memory chart. The numbers come from [`crate::performance::Performance`],
//! which samples at the live rate only while this page renders.

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use halterio_engine::process_usage::MemoryKind;

use super::widgets;
use crate::performance::{self, Budget, Performance, Point, Row};
use crate::popover;
use crate::theme::Theme;

const CHART_HEIGHT: f32 = 96.0;

pub struct AboutPage {
    performance: Entity<Performance>,
    scroll: widgets::PageScroll,
    release_notes: Entity<crate::whats_new::release_notes::ReleaseNotes>,
    _performance: Subscription,
}

impl AboutPage {
    pub fn new(performance: Entity<Performance>, cx: &mut Context<Self>) -> Self {
        let observation = cx.observe(&performance, |_, _, cx| cx.notify());
        let scroll = widgets::PageScroll::default();
        let page_scroll = scroll.scroll.clone();
        let release_notes = cx.new(|_| {
            crate::whats_new::release_notes::ReleaseNotes::new(Some(page_scroll))
        });
        Self {
            performance,
            scroll,
            release_notes,
            _performance: observation,
        }
    }

    /// Settings → About → Release notes (IM6).
    pub fn release_notes(&self) -> &Entity<crate::whats_new::release_notes::ReleaseNotes> {
        &self.release_notes
    }

    /// The page's scroll position, for fixtures.
    pub fn page_scroll(&self) -> gpui::ScrollHandle {
        self.scroll.scroll.clone()
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// The text "Copy diagnostics" puts on the clipboard.
    pub fn diagnostics(&self, cx: &gpui::App) -> String {
        let report = serde_json::json!({
            "app": "Halterio",
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "performance": self.performance.read(cx).diagnostics(),
        });
        serde_json::to_string_pretty(&report).unwrap_or_default()
    }

    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let text = self.diagnostics(cx);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        crate::toast::success(cx, "Diagnostics copied");
    }
}

impl popover::ScrollRailHost for AboutPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

impl Render for AboutPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On screen: sample at the live rate until this stops rendering.
        self.performance.update(cx, |p, cx| p.viewed(cx));
        let theme = Theme::of(cx).for_settings_surface();
        let version = widgets::section_card(&theme).mt_0().child(
            widgets::card_row(&theme, true)
                .child(crate::brand_mark::brand_mark(36.0, &theme))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(
                            &theme,
                            widgets::halterio_version(env!("CARGO_PKG_VERSION")),
                        ))
                        .child(widgets::meta_line(
                            &theme,
                            vec![
                                div().child(platform_name()).into_any_element(),
                                div().child(std::env::consts::ARCH).into_any_element(),
                            ],
                        )),
                )
                .child(
                    widgets::action_button(&theme, widgets::ActionTone::Filled)
                        .id("copy-diagnostics")
                        .debug_selector(|| "copy-diagnostics".into())
                        .role(gpui::Role::Button)
                        .aria_label("Copy diagnostics")
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(theme.accent))
                        .child(
                            crate::icons::icon(crate::icons::COPY)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Copy diagnostics")
                        .on_click(cx.listener(|page, _, _, cx| page.copy_diagnostics(cx)))
                        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                            if !event.is_held
                                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            {
                                cx.stop_propagation();
                                page.copy_diagnostics(cx);
                            }
                        })),
                ),
        )
        .child(report_problem_row(&theme))
        // IM23: Restart to update when idle.
        .children(super::update_when_idle::row(&theme, cx));
        let performance = render_performance(&theme, self.performance.read(cx));
        let scrollbar = popover::rail(self, "about-settings-page-scrollbar", &theme, cx);
        div()
            .id("about-settings-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("about-settings-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "About", None))
                                .child(widgets::section(&theme, "Version", version))
                                .child(widgets::section(&theme, "Performance", performance))
                                .child(widgets::section(
                                    &theme,
                                    "Release notes",
                                    self.release_notes.clone(),
                                )),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

fn report_problem_row(theme: &Theme) -> gpui::Div {
    let accent = theme.accent;
    widgets::card_row(theme, false)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, "Report a problem"))
                .child(widgets::meta_line(
                    theme,
                    vec![
                        div()
                            .child("Open a public issue on GitHub, or write to Halterio by email.")
                            .into_any_element(),
                    ],
                )),
        )
        .child(
            widgets::action_button(theme, widgets::ActionTone::Filled)
                .id("report-problem")
                .debug_selector(|| "report-problem".into())
                .role(gpui::Role::Button)
                .aria_label("Report a problem")
                .tab_index(0)
                .focus_visible(move |s| s.border_1().border_color(accent))
                .child("Report…")
                // The window's Shell draws the dialog.
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::shell::ReportProblem), cx)
                }),
        )
}

fn mib(bytes: u64) -> String {
    format!("{} MiB", performance::format_mib(bytes))
}

fn cpu(rate: Option<f64>) -> String {
    rate.map_or_else(|| "\u{2014}".into(), performance::format_cpu)
}

fn render_performance(theme: &Theme, performance: &Performance) -> AnyElement {
    let budget = Budget::get();
    let figures = performance.figures();
    if performance.memory_kind() == MemoryKind::Unavailable {
        return widgets::section_card(theme)
            .mt_0()
            .child(widgets::card_row(theme, true).child(widgets::meta_line(
                theme,
                vec![
                        div()
                            .child(
                                "Halterio can\u{2019}t measure its processes on this platform yet.",
                            )
                            .into_any_element(),
                    ],
            )))
            .into_any_element();
    }
    let over = figures
        .budgeted_memory
        .is_some_and(|bytes| bytes > budget.memory_bytes);
    let headline = figures.budgeted_memory.map_or_else(
        || "Measuring\u{2026}".to_string(),
        |bytes| format!("{} of {}", mib(bytes), mib(budget.memory_bytes)),
    );
    let summary = widgets::card_row(theme, true)
        .child(
            div()
                .flex_1()
                .min_w(px(200.0))
                .child(widgets::row_title(theme, "UI and engine"))
                .child(widgets::meta_line(
                    theme,
                    vec![
                        div()
                            .child(format!(
                                "Budget {}, and {} CPU when idle in the background",
                                mib(budget.memory_bytes),
                                performance::format_cpu(budget.idle_cpu_percent),
                            ))
                            .into_any_element(),
                    ],
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if over { theme.warning } else { theme.text })
                        .child(headline),
                )
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(format!("CPU {}", cpu(figures.budgeted_cpu))),
                ),
        );
    let chart = div().mx(px(16.0)).pb(px(12.0)).child(memory_chart(
        theme,
        performance.history().copied().collect(),
        budget,
    ));

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut push = |row: &Row, icon: &'static str, note: Option<&str>| {
        let first = rows.is_empty();
        rows.push(process_row(theme, row, icon, note, first));
    };
    if let Some(row) = &figures.ui {
        push(row, crate::icons::MONITOR, None);
    }
    if let Some(row) = &figures.engine {
        push(row, crate::icons::WIDGET, None);
    }
    for row in &figures.harnesses {
        push(row, crate::icons::WIDGET, Some("Not counted"));
    }
    if let Some(row) = &figures.other {
        push(
            row,
            crate::icons::TERMINAL,
            Some("Terminals and tools, not counted"),
        );
    }
    let processes = widgets::section_card(theme).children(rows);

    let footnote = match performance.memory_kind() {
        MemoryKind::Footprint => {
            "Memory is the physical footprint, what Activity Monitor shows. Agents and the \
             programs they run are shown but not counted against the budget. These numbers \
             update while this page is open."
        }
        MemoryKind::PrivateWorkingSet => {
            "Memory is the private working set, what Task Manager shows. Agents and the \
             programs they run are shown but not counted against the budget. These numbers \
             update while this page is open."
        }
        _ => {
            "Memory is resident memory (RSS). Agents and the programs they run are shown but \
             not counted against the budget. These numbers update while this page is open."
        }
    };
    div()
        .flex()
        .flex_col()
        .child(
            widgets::section_card(theme)
                .mt_0()
                .child(summary)
                .child(chart),
        )
        .child(processes.mt(px(12.0)))
        .child(
            div()
                .mt(px(8.0))
                .px(px(8.0))
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(theme.text_muted)
                .child(footnote),
        )
        .into_any_element()
}

/// Bars of UI + engine memory over the last minutes, the budget as a line
/// across, and a legend underneath (a label inside would sit on the bars).
fn memory_chart(theme: &Theme, history: Vec<Point>, budget: Budget) -> AnyElement {
    let slots = 150usize;
    let peak = history
        .iter()
        .map(|p| p.budgeted)
        .max()
        .unwrap_or(0)
        .max(budget.memory_bytes);
    // Headroom above the taller of the budget and the highest bar.
    let scale = peak as f32 * 1.25;
    let height = |bytes: u64| (bytes as f32 / scale * CHART_HEIGHT).min(CHART_HEIGHT);
    let budget_y = CHART_HEIGHT - height(budget.memory_bytes);
    let padding = slots.saturating_sub(history.len());
    let bars = (0..padding)
        .map(|_| div().flex_1().into_any_element())
        .chain(history.iter().map(|point| {
            let fill = if point.budgeted > budget.memory_bytes {
                theme.warning
            } else {
                theme.accent
            };
            div()
                .flex_1()
                .h(px(height(point.budgeted)))
                .rounded_t(px(1.0))
                .bg(fill.opacity(0.7))
                .into_any_element()
        }));
    let seconds = history.len() * performance::LIVE_INTERVAL.as_secs() as usize;
    let span = match seconds {
        0 => "No readings yet".to_string(),
        s if s < 120 => format!("Last {s} s"),
        s => format!("Last {} min", s / 60),
    };
    let caption = |text: String| {
        div()
            .text_size(crate::typography::ui_rems(11.0))
            .text_color(theme.text_muted)
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .id("performance-memory-chart")
                .role(gpui::Role::Image)
                .aria_label(SharedString::from(format!(
                    "UI and engine memory, {}, against a budget of {}",
                    span.to_lowercase(),
                    mib(budget.memory_bytes)
                )))
                .relative()
                .h(px(CHART_HEIGHT))
                .w_full()
                .rounded(px(6.0))
                .overflow_hidden()
                .bg(theme.wash(0.03))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(1.0))
                        .children(bars),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(budget_y.round()))
                        .h(px(1.0))
                        .bg(theme.warning.opacity(0.85)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(span))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(12.0)).h(px(1.0)).bg(theme.warning.opacity(0.85)))
                        .child(caption(format!("Budget {}", mib(budget.memory_bytes)))),
                ),
        )
        .into_any_element()
}

fn process_row(
    theme: &Theme,
    row: &Row,
    fallback_icon: &'static str,
    note: Option<&str>,
    first: bool,
) -> AnyElement {
    let (icon, tint) = row
        .harness
        .map(crate::pickers::harness_brand_icon)
        .unwrap_or((fallback_icon, None));
    let mut meta = Vec::new();
    if row.processes > 1 {
        meta.push(
            div()
                .child(format!("{} processes", row.processes))
                .into_any_element(),
        );
    }
    if let Some(note) = note {
        meta.push(div().child(note.to_string()).into_any_element());
    }
    widgets::card_row(theme, first)
        .min_h(px(48.0))
        .py(px(8.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .flex_1()
                .min_w(px(160.0))
                .child(
                    crate::icons::icon(icon)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tint.unwrap_or(theme.text_muted)),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(widgets::row_title(theme, row.label.clone()))
                        .when(!meta.is_empty(), |el| {
                            el.child(widgets::meta_line(theme, meta))
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(16.0))
                .text_size(crate::typography::ui_rems(12.5))
                .text_color(theme.text)
                .child(div().w(px(84.0)).text_right().child(mib(row.memory_bytes)))
                .child(
                    div()
                        .w(px(56.0))
                        .text_right()
                        .text_color(theme.text_muted)
                        .child(cpu(row.cpu_percent)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::performance::Figures;

    #[gpui::test]
    fn diagnostics_carry_the_version_platform_and_numbers(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| crate::state::AppState::new());
        let figures = Figures {
            ui: Some(Row {
                label: "UI".into(),
                harness: None,
                processes: 1,
                memory_bytes: 120 * 1024 * 1024,
                cpu_percent: Some(0.4),
            }),
            budgeted_memory: Some(120 * 1024 * 1024),
            budgeted_cpu: Some(0.4),
            ..Figures::default()
        };
        let performance = cx.new(|_| Performance::fixed(state, figures, Vec::new(), false));
        let page = cx.new(|cx| AboutPage::new(performance, cx));
        let text = page.read_with(cx, |page, cx| page.diagnostics(cx));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(value["os"], std::env::consts::OS);
        let perf = &value["performance"];
        assert_eq!(perf["budget"]["memoryMiB"], 250.0);
        assert_eq!(perf["budget"]["idleCpuPercent"], 1.0);
        assert_eq!(perf["budgeted"]["memoryMiB"], 120.0);
        assert_eq!(perf["ui"]["cpuPercent"], 0.4);
        assert_eq!(perf["overBudget"]["memory"], false);
        assert!(perf["harnesses"].as_array().unwrap().is_empty());
    }
}
