//! The Changes pane under its toolbar: a fourteen-file diff (edits, a new
//! file, a deleted one, a rename, a very long path) with three files marked
//! viewed, `!*.test.ts` typed into the filter and whitespace changes hidden
//! (IM16). `--plain` shows the same diff with none of that. `--split` lays
//! it out side by side, `--jump` opens the file list, `--clean` shows the
//! pane with nothing to list and `--width <px>` sets the window's width (the
//! pane is often 420 wide in the app). `HALTERIO_PALETTE_LIGHT` shows the
//! light appearance; `--capture <dir>` saves `diff-review.png` there and
//! quits (macOS; on Linux, capture the window with xwd). No engine runs.
//!
//! `--bench <files>` measures instead: it opens a generated diff of that many
//! files, times how long the pane takes to list it and draw it, then scrolls
//! through it a frame at a time, and prints the numbers as JSON.
//!
//! `cargo run -p halterio-ui --example diff-review-fixture --features diff-review-fixture`
use std::time::{Duration, Instant};

use chrono::{TimeDelta, Utc};
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::{CheckoutDiff, DiffFileSummary};
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DEVICE: &str = "dev-laptop";
const CHECKOUT: &str = "fixture-checkout";
const CWD: &str = "/Users/you/code/halterio";

struct Fixture {
    changes: Entity<changes::Changes>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        // The shell mounts the pane's controls in the band above it.
        let controls = self
            .changes
            .update(cx, |changes, cx| changes.render_header_controls(cx));
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(36.0))
                    .px(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(controls),
            )
            .child(self.changes.clone())
    }
}

fn chat() -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": CHAT, "deviceId": DEVICE, "title": "Review the diff", "archived": false,
        "checkoutId": CHECKOUT, "cwd": CWD,
        "createdAt": Utc::now() - TimeDelta::hours(1),
    }))
    .unwrap()
}

/// One file's patch section.
struct Section {
    path: String,
    patch: String,
    additions: u32,
    deletions: u32,
    status: &'static str,
}

/// `hunks` are (first line, the function git names after `@@`, lines).
fn modified(path: &str, hunks: &[(u32, &str, &[&str])]) -> Section {
    let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    let (mut additions, mut deletions) = (0, 0);
    for (start, context, lines) in hunks {
        let old = lines.iter().filter(|l| !l.starts_with('+')).count();
        let new = lines.iter().filter(|l| !l.starts_with('-')).count();
        patch.push_str(&format!("@@ -{start},{old} +{start},{new} @@ {context}\n"));
        for line in *lines {
            additions += u32::from(line.starts_with('+'));
            deletions += u32::from(line.starts_with('-'));
            patch.push_str(line);
            patch.push('\n');
        }
    }
    Section {
        path: path.into(),
        patch,
        additions,
        deletions,
        status: "M",
    }
}

fn added(path: &str, lines: &[&str]) -> Section {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for line in lines {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    Section {
        path: path.into(),
        patch,
        additions: lines.len() as u32,
        deletions: 0,
        status: "A",
    }
}

fn renamed(from: &str, to: &str, start: u32, lines: &[&str]) -> Section {
    let old = lines.iter().filter(|l| !l.starts_with('+')).count();
    let new = lines.iter().filter(|l| !l.starts_with('-')).count();
    let mut patch = format!(
        "diff --git a/{from} b/{to}\nsimilarity index 90%\nrename from {from}\nrename to {to}\n--- a/{from}\n+++ b/{to}\n@@ -{start},{old} +{start},{new} @@\n"
    );
    let (mut additions, mut deletions) = (0, 0);
    for line in lines {
        additions += u32::from(line.starts_with('+'));
        deletions += u32::from(line.starts_with('-'));
        patch.push_str(line);
        patch.push('\n');
    }
    Section {
        path: to.into(),
        patch,
        additions,
        deletions,
        status: "R",
    }
}

fn deleted(path: &str, lines: &[&str]) -> Section {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\ndeleted file mode 100644\n--- a/{path}\n+++ /dev/null\n@@ -1,{} +0,0 @@\n",
        lines.len()
    );
    for line in lines {
        patch.push('-');
        patch.push_str(line);
        patch.push('\n');
    }
    Section {
        path: path.into(),
        patch,
        additions: 0,
        deletions: lines.len() as u32,
        status: "D",
    }
}

fn review_sections() -> Vec<Section> {
    vec![
        modified(
            "crates/ui/src/changes.rs",
            &[(
                120,
                "",
                &[
                    " pub enum DiffMode {",
                    "     Unified,",
                    "-    Split,",
                    "+    /// Old and new side by side.",
                    "+    Split,",
                    " }",
                ],
            )],
        ),
        modified(
            "crates/ui/src/changes/review.rs",
            &[(
                10,
                "impl DiffReview {",
                &[
                    " fn build_view(source: &[FileDiff]) -> DiffView {",
                    "-    let files = source.to_vec();",
                    "+    let files = source",
                    "+        .iter()",
                    "+        .filter(|file| filter.shows(&file.path))",
                    "+        .cloned()",
                    "+        .collect();",
                    "     DiffView { files }",
                    " }",
                ],
            )],
        ),
        // Re-indented only: hidden with whitespace changes.
        modified(
            "crates/engine/src/diff_sync.rs",
            &[(
                40,
                "impl DiffSync {",
                &[
                    " async fn reconcile(inner: &Inner) {",
                    "-  let chats = inner.chats();",
                    "-  publish(inner, chats);",
                    "+    let chats = inner.chats();",
                    "+    publish(inner, chats);",
                    " }",
                ],
            )],
        ),
        modified(
            "crates/engine/src/repos.rs",
            &[(
                431,
                "impl Repos {",
                &[
                    "     pub async fn checkout_identity(&self, path: &Path) -> Result<CheckoutIdentity> {",
                    "-        let out = self.git(&[\"rev-parse\", \"--show-toplevel\"], Some(path)).await?;",
                    "+        let out = self",
                    "+            .git(&[\"rev-parse\", \"--show-toplevel\", \"--git-dir\"], Some(path))",
                    "+            .await?;",
                    "         let root = out.trim();",
                ],
            )],
        ),
        added(
            "docs/design/diff-review.md",
            &[
                "# Diff review",
                "",
                "Mark a file viewed and it stays collapsed until its diff changes.",
            ],
        ),
        modified(
            "docs/guides/development.md",
            &[(
                12,
                "",
                &[
                    " ## Layout",
                    "-The Changes pane lives in `changes.rs`.",
                    "+The Changes pane lives in `changes.rs` and `changes/`.",
                ],
            )],
        ),
        modified(
            "README.md",
            &[(
                3,
                "",
                &[
                    " Halterio runs coding agents.",
                    "+",
                    "+Review their diffs file by file.",
                ],
            )],
        ),
        renamed(
            "crates/ui/src/diff_filter.rs",
            "crates/ui/src/changes/file_filter.rs",
            1,
            &[
                " //! Which files the Changes pane lists.",
                "-pub struct DiffFilter {",
                "+pub struct FileFilter {",
                "     terms: Vec<Term>,",
            ],
        ),
        modified(
            "apps/android/app/src/main/java/com/halterio/app/sessions/changes/ChangedFileRow.kt",
            &[(
                42,
                "fun ChangedFileRow(file: ChangedFile) {",
                &[
                    "     Text(",
                    "-        text = file.path,",
                    "+        text = file.name,",
                    "         style = MaterialTheme.typography.bodyMedium,",
                ],
            )],
        ),
        deleted(
            "crates/ui/src/old_diff_filter.rs",
            &["pub fn filter(_: &str) -> bool {", "    true", "}"],
        ),
        modified(
            "web/src/diff.test.ts",
            &[(
                1,
                "",
                &[
                    "-import { filter } from './diff'",
                    "+import { filter, viewed } from './diff'",
                ],
            )],
        ),
        modified(
            "web/src/diff.ts",
            &[(
                8,
                "import { minimatch } from 'minimatch'",
                &[
                    " export function filter(path: string) {",
                    "-  return true",
                    "+  return !path.endsWith('.lock')",
                    " }",
                ],
            )],
        ),
        modified(
            "Cargo.toml",
            &[(
                120,
                "",
                &[
                    " [workspace.dependencies]",
                    "-similar = \"2.5\"",
                    "+similar = \"2\"",
                ],
            )],
        ),
        modified(
            "crates/ui/Cargo.toml",
            &[(
                18,
                "",
                &[" composer-polish-fixture = []", "+diff-review-fixture = []"],
            )],
        ),
    ]
}

/// A large diff for `--bench`: `files` files of four hunks each, about 40
/// changed and context lines per file.
fn bench_sections(files: usize) -> Vec<Section> {
    let mut sections = Vec::with_capacity(files);
    let body: Vec<String> = (0..10)
        .map(|n| {
            format!("    let value_{n} = compute_something(input, {n}) + offset; // keep going")
        })
        .collect();
    for ix in 0..files {
        let path = format!("crates/module_{}/src/file_{ix:03}.rs", ix % 17);
        let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
        let (mut additions, mut deletions) = (0, 0);
        for hunk in 0..4u32 {
            let start = 10 + hunk * 60;
            patch.push_str(&format!(
                "@@ -{start},7 +{start},8 @@ fn function_{hunk}()\n"
            ));
            patch.push_str(&format!(" {}\n {}\n {}\n", body[0], body[1], body[2]));
            patch.push_str(&format!("-{}\n", body[3]));
            patch.push_str(&format!("+{}\n+{}\n", body[4], body[5]));
            patch.push_str(&format!(" {}\n {}\n {}\n", body[6], body[7], body[8]));
            additions += 2;
            deletions += 1;
        }
        sections.push(Section {
            path,
            patch,
            additions,
            deletions,
            status: "M",
        });
    }
    sections
}

fn checkout_diff(sections: &[Section]) -> CheckoutDiff {
    CheckoutDiff {
        checkout_id: CHECKOUT.into(),
        device_id: DEVICE.into(),
        cwd: CWD.into(),
        patch: sections.iter().map(|s| s.patch.as_str()).collect(),
        files: sections
            .iter()
            .map(|s| DiffFileSummary {
                path: s.path.clone(),
                old_path: None,
                status: s.status.into(),
                additions: s.additions,
                deletions: s.deletions,
                binary: false,
            })
            .collect(),
        additions: sections.iter().map(|s| s.additions).sum(),
        deletions: sections.iter().map(|s| s.deletions).sum(),
        truncated: false,
        checksum: format!("fixture-{}", sections.len()),
        updated_at: Utc::now(),
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted
        .get(((sorted.len() as f64 * p) as usize).min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0)
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    let bench = argument("--bench").and_then(|n| n.parse::<usize>().ok());
    let plain = std::env::args().any(|arg| arg == "--plain");
    let split = std::env::args().any(|arg| arg == "--split");
    let jump = std::env::args().any(|arg| arg == "--jump");
    let clean = std::env::args().any(|arg| arg == "--clean");
    let width = argument("--width")
        .and_then(|px| px.parse::<f32>().ok())
        .unwrap_or(760.0);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.diff_split = split;
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![chat()];
                state.selected_chat = Some(CHAT.into());
                state
            });
            let mut changes_entity = None;
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(width), px(856.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let changes = cx.new(|cx| changes::Changes::new(state, cx));
                        changes_entity = Some(changes.clone());
                        cx.new(|_| Fixture { changes })
                    },
                )
                .expect("open the diff review fixture");
            let changes = changes_entity.expect("the window built the pane");
            cx.activate(true);
            let window: gpui::AnyWindowHandle = window.into();

            if let Some(files) = bench {
                let diff = checkout_diff(&bench_sections(files));
                cx.spawn(async move |cx| {
                    // Let the window settle before timing anything.
                    cx.background_executor()
                        .timer(Duration::from_millis(800))
                        .await;
                    let opened = Instant::now();
                    changes.update(cx, |changes, cx| changes.load_diff_for_fixture(diff, cx));
                    loop {
                        let listed =
                            changes.read_with(cx, |changes, _| changes.listed_files_for_fixture());
                        if listed.is_some() {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(1))
                            .await;
                    }
                    let parsed_ms = opened.elapsed().as_secs_f64() * 1000.0;
                    let first = Instant::now();
                    let _ = window.update(cx, |_, w, cx| w.draw(cx).clear());
                    let first_draw_ms = first.elapsed().as_secs_f64() * 1000.0;
                    let open_ms = opened.elapsed().as_secs_f64() * 1000.0;
                    let rows = changes.read_with(cx, |changes, _| changes.row_count_for_fixture());
                    let mut frames = Vec::new();
                    let started = Instant::now();
                    for step in 0..600 {
                        let distance = if step < 400 { 48.0 } else { -96.0 };
                        changes.update(cx, |changes, cx| changes.scroll_for_fixture(-distance, cx));
                        let frame = Instant::now();
                        let _ = window.update(cx, |_, w, cx| w.draw(cx).clear());
                        frames.push(frame.elapsed().as_secs_f64() * 1000.0);
                        // Yield so background highlighting can land as it would.
                        cx.background_executor()
                            .timer(Duration::from_millis(1))
                            .await;
                    }
                    let scroll_seconds = started.elapsed().as_secs_f64();
                    let mean = frames.iter().sum::<f64>() / frames.len() as f64;
                    frames.sort_by(f64::total_cmp);
                    // The review controls themselves: one filter keystroke,
                    // then hiding whitespace (computed off the main thread)
                    // until the list shows the result.
                    let filter = Instant::now();
                    changes.update(cx, |changes, cx| {
                        changes.set_review_for_fixture("*.rs !module_3", false, false, false, cx)
                    });
                    let _ = window.update(cx, |_, w, cx| w.draw(cx).clear());
                    let filter_ms = filter.elapsed().as_secs_f64() * 1000.0;
                    let filtered = changes
                        .read_with(cx, |changes, _| changes.listed_files_for_fixture())
                        .unwrap_or(0);
                    let whitespace = Instant::now();
                    changes.update(cx, |changes, cx| {
                        changes.set_review_for_fixture("", false, false, true, cx)
                    });
                    while changes
                        .read_with(cx, |changes, _| changes.whitespace_pending_for_fixture())
                    {
                        cx.background_executor()
                            .timer(Duration::from_millis(1))
                            .await;
                    }
                    let _ = window.update(cx, |_, w, cx| w.draw(cx).clear());
                    let whitespace_ms = whitespace.elapsed().as_secs_f64() * 1000.0;
                    let report = serde_json::json!({
                        "filterKeystrokeMs": filter_ms,
                        "filteredFiles": filtered,
                        "hideWhitespaceMs": whitespace_ms,
                        "files": files,
                        "rows": rows,
                        "openParsedMs": parsed_ms,
                        "openFirstDrawMs": first_draw_ms,
                        "openTotalMs": open_ms,
                        "scrollFrames": frames.len(),
                        "scrollDrawMeanMs": mean,
                        "scrollDrawP50Ms": percentile(&frames, 0.5),
                        "scrollDrawP95Ms": percentile(&frames, 0.95),
                        "scrollDrawMaxMs": frames.last().copied().unwrap_or(0.0),
                        "scrollSeconds": scroll_seconds,
                    });
                    println!("{report}");
                    cx.update(|cx| cx.quit());
                })
                .detach();
                return;
            }

            let diff = checkout_diff(&if clean { Vec::new() } else { review_sections() });
            let interactive = capture.is_none();
            changes.update(cx, |changes, cx| changes.load_diff_for_fixture(diff, cx));
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if !plain {
                    changes.update(cx, |changes, cx| {
                        changes.mark_viewed_for_fixture(
                            &[
                                "crates/engine/src/repos.rs",
                                "docs/guides/development.md",
                                "README.md",
                            ],
                            cx,
                        );
                        changes.set_review_for_fixture("!*.test.ts", false, false, true, cx);
                    });
                }
                if jump {
                    let _ = window.update(cx, |_, window, cx| {
                        changes.update(cx, |changes, cx| {
                            changes.open_jump_menu_for_fixture(window, cx)
                        });
                    });
                }
                if let Some(dir) = capture {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let file = dir.join("diff-review.png");
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            if interactive {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
        });
    Ok(())
}
