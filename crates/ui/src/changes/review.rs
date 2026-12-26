//! Diff review comforts in the Changes pane (IM16): mark a file viewed, hide
//! whitespace changes, filter the file list. The pure parts live beside this
//! file ([`super::viewed`], [`super::whitespace`], [`super::file_filter`]);
//! this module is the pane's glue: which files the list shows, the review
//! bar, the Viewed box on each file header and the pane's keys.
//!
//! The pane keeps the parse it already makes (`ParsedDiff::source`). The list
//! shows a *view* of it: the whitespace-hidden copy when that is on, minus
//! the files the filter and the switches hide. With nothing hidden the view
//! shares the parse's `Arc`, so the normal diff pays nothing.

use super::file_filter::FileFilter;
use super::whitespace::{ignore_whitespace, is_whitespace_only};
use super::*;

/// The pane's review controls.
#[derive(Default)]
pub(super) struct DiffReview {
    filter_input: Option<Entity<ComposerInput>>,
    filter: FileFilter,
    hide_viewed: bool,
    hide_deleted: bool,
    hide_whitespace: bool,
    whitespace_task: Option<Task<()>>,
    _filter_events: Option<Subscription>,
}

impl DiffReview {
    pub(super) fn hides_whitespace(&self) -> bool {
        self.hide_whitespace
    }
}

/// What the list shows of a parse.
pub(super) struct DiffView {
    pub files: Arc<Vec<FileDiff>>,
    /// View index → index into the parse's files.
    pub source_ix: Vec<usize>,
    /// Files the filter, the switches or whitespace-only changes hide.
    pub hidden: usize,
}

pub(super) struct ViewOptions<'a> {
    pub filter: &'a FileFilter,
    pub hide_viewed: bool,
    pub hide_deleted: bool,
}

/// The files to list. `whitespace` is the parse with whitespace changes
/// ignored, when they are hidden; `viewed(ix)` says whether source file `ix`
/// is marked viewed.
pub(super) fn build_view(
    source: &Arc<Vec<FileDiff>>,
    whitespace: Option<&Arc<Vec<FileDiff>>>,
    options: ViewOptions<'_>,
    viewed: impl Fn(usize) -> bool,
) -> DiffView {
    let base = whitespace
        .filter(|ws| ws.len() == source.len())
        .unwrap_or(source);
    let source_ix: Vec<usize> = (0..source.len())
        .filter(|&ix| {
            let file = &source[ix];
            if options.hide_deleted && file.status == FileStatus::Deleted {
                return false;
            }
            if whitespace.is_some() && is_whitespace_only(file, &base[ix]) {
                return false;
            }
            if options.hide_viewed && viewed(ix) {
                return false;
            }
            options.filter.shows(&file.path, file.old_path.as_deref())
        })
        .collect();
    let files = if source_ix.len() == base.len() {
        base.clone()
    } else {
        Arc::new(source_ix.iter().map(|&ix| base[ix].clone()).collect())
    };
    DiffView {
        hidden: source.len() - source_ix.len(),
        files,
        source_ix,
    }
}

/// The review state a parse carries: built off the main thread with it.
pub(super) struct ParsedReview {
    /// Every file the patch holds, as parsed.
    pub source: Arc<Vec<FileDiff>>,
    /// [`super::viewed::file_fingerprint`] per source file, hashed with the
    /// parse only when this scope already has marks, else when a file is
    /// first marked: most diffs are never marked and pay nothing.
    pub fingerprints: Vec<Option<String>>,
    /// `source` with whitespace changes ignored, once asked for.
    pub whitespace: Option<Arc<Vec<FileDiff>>>,
    /// Where this diff's viewed marks are kept.
    pub scope: String,
    pub source_ix: Vec<usize>,
    pub hidden: usize,
}

/// Background part of a parse: fingerprints when the scope has marks to
/// check, the whitespace copy while whitespace is hidden.
pub(super) fn prepare(
    files: &[FileDiff],
    fingerprint: bool,
    hide_whitespace: bool,
) -> (Vec<Option<String>>, Option<Vec<FileDiff>>) {
    let fingerprints = files
        .iter()
        .map(|file| fingerprint.then(|| viewed::file_fingerprint(file)))
        .collect();
    let whitespace = hide_whitespace.then(|| files.iter().map(ignore_whitespace).collect());
    (fingerprints, whitespace)
}

impl ParsedReview {
    /// Source files whose fingerprint is known, as (path, fingerprint).
    fn hashed(&self) -> impl Iterator<Item = (&str, &str)> {
        self.source
            .iter()
            .zip(&self.fingerprints)
            .filter_map(|(file, fp)| Some((file.path.as_str(), fp.as_deref()?)))
    }

    /// Whether each source file is viewed. A file not hashed yet can't be:
    /// its scope had no marks when the diff landed.
    fn viewed_flags(&self, marks: &viewed::ViewedMarks) -> Vec<bool> {
        self.source
            .iter()
            .zip(&self.fingerprints)
            .map(|(file, fp)| {
                fp.as_deref()
                    .is_some_and(|fp| marks.is_viewed(&self.scope, &file.path, fp))
            })
            .collect()
    }

    fn fingerprint(&mut self, src: usize) -> String {
        self.fingerprints[src]
            .get_or_insert_with(|| viewed::file_fingerprint(&self.source[src]))
            .clone()
    }
}

impl Changes {
    /// The parse just landed: clear marks whose file changed, start viewed
    /// files collapsed, and build the first view. Returns the files to list.
    pub(super) fn land_review(
        &mut self,
        review: &mut ParsedReview,
        truncated: bool,
        cx: &mut Context<Self>,
    ) -> Arc<Vec<FileDiff>> {
        let all_hashed = review.fingerprints.iter().all(Option::is_some);
        {
            let review = &*review;
            viewed::update(cx, |marks| {
                marks.reconcile(&review.scope, review.hashed(), !truncated && all_hashed)
            });
        }
        let viewed: Vec<bool> = viewed::read(cx, |marks| review.viewed_flags(marks));
        for (file, viewed) in review.source.iter().zip(&viewed) {
            if *viewed {
                self.folds.entry(file.path.clone()).or_default().collapsed = true;
            }
        }
        let view = build_view(
            &review.source,
            review
                .whitespace
                .as_ref()
                .filter(|_| self.review.hide_whitespace),
            ViewOptions {
                filter: &self.review.filter,
                hide_viewed: self.review.hide_viewed,
                hide_deleted: self.review.hide_deleted,
            },
            |ix| viewed[ix],
        );
        review.source_ix = view.source_ix;
        review.hidden = view.hidden;
        view.files
    }

    /// Is the listed file at `ix` marked viewed?
    pub(super) fn file_viewed(&self, ix: usize, cx: &mut App) -> bool {
        let Some(parsed) = &self.parsed else {
            return false;
        };
        let review = &parsed.review;
        let Some(&src) = review.source_ix.get(ix) else {
            return false;
        };
        let (Some(file), Some(Some(fp))) = (review.source.get(src), review.fingerprints.get(src))
        else {
            return false;
        };
        let scope = &review.scope;
        viewed::read(cx, |marks| marks.is_viewed(scope, &file.path, fp))
    }

    /// (viewed, total) over every file in the diff, filtered or not.
    fn viewed_progress(&self, cx: &mut App) -> Option<(usize, usize)> {
        let review = &self.parsed.as_ref()?.review;
        let viewed = viewed::read(cx, |marks| marks.count(&review.scope, review.hashed()));
        Some((viewed, review.source.len()))
    }

    /// Flip the viewed mark of listed file `ix`. Marking collapses it;
    /// clearing expands it. With `advance` (the keyboard), marking also
    /// brings the next file to the top, so `V` walks the diff.
    pub(super) fn toggle_viewed(&mut self, ix: usize, advance: bool, cx: &mut Context<Self>) {
        let Some(parsed) = &mut self.parsed else {
            return;
        };
        let review = &mut parsed.review;
        let Some(&src) = review.source_ix.get(ix) else {
            return;
        };
        let path = review.source[src].path.clone();
        let fp = review.fingerprint(src);
        let scope = review.scope.clone();
        let now_viewed = !viewed::read(cx, |marks| marks.is_viewed(&scope, &path, &fp));
        viewed::update(cx, |marks| marks.set(&scope, &path, &fp, now_viewed));
        if now_viewed && self.review.hide_viewed {
            self.folds.entry(path).or_default().collapsed = true;
            self.rebuild_view(Some(ix), cx);
        } else {
            let collapsed = self.folds.get(&path).is_some_and(|fold| fold.collapsed);
            if collapsed != now_viewed {
                self.toggle_fold(ix, cx);
            }
            if advance
                && now_viewed
                && let Some(next) = self.row_ranges.get(ix + 1).map(|range| range.start)
            {
                self.list.scroll_to(gpui::ListOffset {
                    item_ix: next,
                    offset_in_item: px(0.0),
                });
            }
        }
        cx.notify();
    }

    /// The listed file at the top of the viewport: what `V` marks.
    pub(super) fn top_file(&self) -> Option<usize> {
        let top = self.list.logical_scroll_top().item_ix;
        self.row_ranges
            .partition_point(|range| range.start <= top)
            .checked_sub(1)
            .filter(|ix| *ix < self.row_ranges.len())
    }

    /// Rebuild the view after the filter, a switch or a mark changed, and
    /// re-flatten. The file at the top stays at the top when it still shows;
    /// `top_ix` names it when the caller knows it (it may be leaving).
    pub(super) fn rebuild_view(&mut self, top_ix: Option<usize>, cx: &mut Context<Self>) {
        let top_ix = top_ix.or_else(|| self.top_file());
        let hide_whitespace = self.review.hide_whitespace;
        let Some(parsed) = &mut self.parsed else {
            cx.notify();
            return;
        };
        // The source file at the top, or the first one after it that stays.
        let anchor_src = top_ix.and_then(|ix| parsed.review.source_ix.get(ix).copied());
        let review = &parsed.review;
        let viewed: Vec<bool> = viewed::read(cx, |marks| review.viewed_flags(marks));
        let view = build_view(
            &review.source,
            review.whitespace.as_ref().filter(|_| hide_whitespace),
            ViewOptions {
                filter: &self.review.filter,
                hide_viewed: self.review.hide_viewed,
                hide_deleted: self.review.hide_deleted,
            },
            |ix| viewed[ix],
        );
        let anchor = anchor_src.and_then(|src| view.source_ix.iter().position(|&ix| ix >= src));
        parsed.horizontal = view.files.iter().map(FileHorizontalState::new).collect();
        parsed.files = view.files;
        // Emphasis is keyed by view index, and hiding whitespace rewrites hunks.
        self.emphasis.clear();
        parsed.review.source_ix = view.source_ix;
        parsed.review.hidden = view.hidden;
        let files = parsed.files.clone();

        let staged = self.staged_comments(cx);
        let draft = self.draft_anchor();
        let collapsed: Vec<bool> = files
            .iter()
            .map(|file| {
                self.folds
                    .get(&file.path)
                    .is_some_and(|fold| fold.collapsed)
            })
            .collect();
        self.fold_settle = None;
        for fold in self.folds.values_mut() {
            fold.toggled_at = None;
        }
        let (rows, ranges) = flatten_rows(
            &files,
            &staged,
            draft
                .as_ref()
                .map(|(path, side, line)| (path.as_str(), *side, *line)),
            self.mode,
            |ix| collapsed.get(ix).copied().unwrap_or(false),
        );
        let row_height = px(diff_line_height(Theme::of(cx)));
        self.list.reset_with_uniform_height(rows.len(), row_height);
        self.rows = rows;
        self.row_ranges = ranges;
        self.reset_horizontal_scroll();
        if let Some(start) = anchor
            .and_then(|ix| self.row_ranges.get(ix))
            .map(|range| range.start)
        {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: start,
                offset_in_item: px(0.0),
            });
        }
        cx.notify();
    }

    fn set_hide_whitespace(&mut self, hide: bool, cx: &mut Context<Self>) {
        self.review.hide_whitespace = hide;
        let missing = hide
            && self
                .parsed
                .as_ref()
                .is_some_and(|parsed| parsed.review.whitespace.is_none());
        if !missing {
            self.review.whitespace_task = None;
            self.rebuild_view(None, cx);
            return;
        }
        let Some(parsed) = &self.parsed else {
            return;
        };
        let key = parsed.key.clone();
        let source = parsed.review.source.clone();
        self.review.whitespace_task = Some(cx.spawn(async move |this, cx| {
            let ignored = cx
                .background_executor()
                .spawn(async move { source.iter().map(ignore_whitespace).collect::<Vec<_>>() })
                .await;
            this.update(cx, |changes, cx| {
                changes.review.whitespace_task = None;
                let Some(parsed) = &mut changes.parsed else {
                    return;
                };
                if parsed.key != key {
                    return;
                }
                parsed.review.whitespace = Some(Arc::new(ignored));
                if changes.review.hide_whitespace {
                    changes.rebuild_view(None, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn ensure_filter_input(&mut self, cx: &mut Context<Self>) -> Entity<ComposerInput> {
        if let Some(input) = &self.review.filter_input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            ComposerInput::with_context(
                "Filter files: name, *.md, docs/**, !*.lock",
                "PaletteSearch",
                cx,
            )
            .with_single_line()
            .with_text_metrics(12.0, 16.0)
            .with_tab_stop()
        });
        let events = cx.subscribe(&input, |this: &mut Self, input, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                let filter = FileFilter::parse(input.read(cx).text());
                if filter != this.review.filter {
                    this.review.filter = filter;
                    this.rebuild_view(None, cx);
                }
            }
        });
        self.review.filter_input = Some(input.clone());
        self.review._filter_events = Some(events);
        input
    }

    fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.ensure_filter_input(cx);
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The pane's own keys, only while the pane itself (not a field or a
    /// comment draft inside it) has focus: `/` filters, `V` marks the file at
    /// the top viewed, `J` and `K` step to the next and previous file.
    pub(super) fn review_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) || self.parsed.is_none() {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt || modifiers.function {
            return;
        }
        if keystroke.key == "/" || keystroke.key_char.as_deref() == Some("/") {
            self.focus_filter(window, cx);
            cx.stop_propagation();
        } else if keystroke.key == "v" && !modifiers.shift {
            if let Some(ix) = self.top_file() {
                self.toggle_viewed(ix, true, cx);
            }
            cx.stop_propagation();
        } else if matches!(keystroke.key.as_str(), "j" | "k") && !modifiers.shift {
            self.step_file(if keystroke.key == "j" { 1 } else { -1 }, cx);
            cx.stop_propagation();
        }
    }

    /// Escape in the filter clears it, then hands the keys back to the pane;
    /// Enter hands them back too, so `V` works right after filtering.
    fn filter_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.review.filter_input.clone() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" => {
                if input.read(cx).text().is_empty() {
                    window.focus(&self.focus, cx);
                } else {
                    input.update(cx, |input, cx| input.set_text("", cx));
                }
                cx.stop_propagation();
            }
            "enter" => {
                window.focus(&self.focus, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The Viewed box at the end of a file header; `on` is the file's mark,
    /// which the header has already read.
    pub(super) fn render_viewed_box(
        &mut self,
        ix: usize,
        on: bool,
        sticky: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.focus.clone();
        div()
            .id(if sticky {
                ("diff-viewed-sticky", ix)
            } else {
                ("diff-viewed", ix)
            })
            .debug_selector(move || format!("diff-viewed-{ix}"))
            .flex_none()
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .px(px(5.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .cursor_pointer()
            .hover(|style| style.bg(theme.ink(0.08)))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                window.focus(&focus, cx);
                this.toggle_viewed(ix, false, cx);
            }))
            .tooltip(|_, cx| cx.new(|_| DiffHeaderTooltip("Mark viewed (V)")).into())
            .tooltip_show_delay(Duration::from_millis(350))
            .child(viewed_checkbox(theme, on))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(if on {
                        theme.text_muted
                    } else {
                        theme.text_faint
                    })
                    .child(SharedString::from("Viewed")),
            )
            .into_any_element()
    }

    /// Review progress for the summary strip: a slim bar and "3 of 12
    /// viewed", then "2 hidden" when the filter or a switch hides files.
    pub(super) fn render_review_status(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (viewed, total) = self.viewed_progress(cx)?;
        let hidden = self.parsed.as_ref()?.review.hidden;
        if viewed == 0 && hidden == 0 {
            return None;
        }
        Some(
            div()
                .id("diff-review-status")
                .debug_selector(|| "diff-review-status".into())
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .when(viewed > 0, |el| {
                    el.child(chrome::viewed_progress(viewed, total, theme))
                })
                .when(hidden > 0, |el| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child(SharedString::from(format!("{hidden} hidden"))),
                    )
                })
                .into_any_element(),
        )
    }

    /// The filter field and the three switches, under the header strip.
    pub(super) fn render_review_bar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.ensure_filter_input(cx);
        let has_text = !input.read(cx).text().is_empty();
        let field = div()
            .id("diff-filter")
            .debug_selector(|| "diff-filter".into())
            .flex_1()
            .min_w(px(110.0))
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pl(px(8.0))
            .pr(px(2.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .bg(crate::theme::ink(0.035))
            .capture_key_down(cx.listener(Self::filter_key_down))
            .child(
                crate::icons::icon(crate::icons::MAGNIFER)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(16.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(input.clone()),
            )
            .when(has_text, |el| {
                el.child(
                    div()
                        .id("diff-filter-clear")
                        .size(px(18.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(crate::theme::ink(0.08)))
                        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                            window.prevent_default()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(input) = this.review.filter_input.clone() {
                                input.update(cx, |input, cx| input.set_text("", cx));
                            }
                        }))
                        .tooltip(|_, cx| cx.new(|_| DiffHeaderTooltip("Clear filter")).into())
                        .tooltip_show_delay(Duration::from_millis(350))
                        .child(
                            crate::icons::icon(crate::icons::CLOSE)
                                .size(px(9.0))
                                .text_color(theme.text_faint),
                        ),
                )
            });
        let switch = |id: &'static str, label: &'static str, tip: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .h(px(22.0))
                .px(px(8.0))
                .flex()
                .items_center()
                // Halterio's chips are rounded rectangles, never full pills.
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(11.0))
                .map(|el| {
                    if on {
                        el.bg(theme.accent_wash).text_color(theme.text)
                    } else {
                        el.border_1()
                            .border_color(crate::theme::hairline(0.10))
                            .text_color(theme.text_muted)
                            .hover(|style| style.bg(crate::theme::ink(0.05)))
                    }
                })
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .tooltip(move |_, cx| cx.new(|_| DiffHeaderTooltip(tip)).into())
                .tooltip_show_delay(Duration::from_millis(350))
                .child(SharedString::from(label))
        };
        let hide_viewed = self.review.hide_viewed;
        let hide_deleted = self.review.hide_deleted;
        let hide_whitespace = self.review.hide_whitespace;
        div()
            .flex_none()
            .h(px(36.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(Theme::SPACE_MD))
            .border_b_1()
            .border_color(crate::theme::hairline(0.06))
            .child(field)
            .child(
                div()
                    .flex_none()
                    .pl(px(2.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_faint)
                    .child(SharedString::from("Hide")),
            )
            .child(
                switch(
                    "diff-hide-viewed",
                    "Viewed",
                    "Hide viewed files",
                    hide_viewed,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.review.hide_viewed = !this.review.hide_viewed;
                    this.rebuild_view(None, cx);
                })),
            )
            .child(
                switch(
                    "diff-hide-deleted",
                    "Deleted",
                    "Hide deleted files",
                    hide_deleted,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.review.hide_deleted = !this.review.hide_deleted;
                    this.rebuild_view(None, cx);
                })),
            )
            .child(
                switch(
                    "diff-hide-whitespace",
                    "Whitespace",
                    "Hide whitespace changes",
                    hide_whitespace,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_hide_whitespace(!hide_whitespace, cx);
                })),
            )
            .into_any_element()
    }

    /// Shown in place of the list when every file is hidden.
    pub(super) fn render_all_hidden(&self, theme: &Theme) -> Option<AnyElement> {
        let parsed = self.parsed.as_ref()?;
        if !parsed.files.is_empty() || parsed.review.source.is_empty() {
            return None;
        }
        let message = if self.review.filter.is_empty() {
            "Every file is hidden"
        } else {
            "No files match the filter"
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child(SharedString::from(message))
                .into_any_element(),
        )
    }

    /// Fixture hook: whether the whitespace copy is still being computed.
    #[cfg(any(test, feature = "diff-review-fixture"))]
    pub fn whitespace_pending_for_fixture(&self) -> bool {
        self.review.whitespace_task.is_some()
    }

    /// Test and fixture hook: mark the listed files at `paths` viewed.
    #[cfg(any(test, feature = "diff-review-fixture"))]
    pub fn mark_viewed_for_fixture(&mut self, paths: &[&str], cx: &mut Context<Self>) {
        for path in paths {
            let ix = self
                .parsed
                .as_ref()
                .and_then(|parsed| parsed.files.iter().position(|file| file.path == *path));
            if let Some(ix) = ix
                && !self.file_viewed(ix, cx)
            {
                self.toggle_viewed(ix, false, cx);
            }
        }
    }

    /// Test and fixture hook: type into the filter and set the switches.
    #[cfg(any(test, feature = "diff-review-fixture"))]
    pub fn set_review_for_fixture(
        &mut self,
        filter: &str,
        hide_viewed: bool,
        hide_deleted: bool,
        hide_whitespace: bool,
        cx: &mut Context<Self>,
    ) {
        let input = self.ensure_filter_input(cx);
        input.update(cx, |input, cx| input.set_text(filter, cx));
        self.review.filter = FileFilter::parse(filter);
        self.review.hide_viewed = hide_viewed;
        self.review.hide_deleted = hide_deleted;
        self.set_hide_whitespace(hide_whitespace, cx);
    }
}

/// A 14px box in the theme's accent.
fn viewed_checkbox(theme: &Theme, on: bool) -> gpui::Div {
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(3.5))
        .flex()
        .items_center()
        .justify_center()
        .map(|el| {
            if on {
                el.bg(theme.accent).child(
                    crate::icons::icon(crate::icons::CHECK)
                        .size(px(11.0))
                        .text_color(theme.on_accent),
                )
            } else {
                el.border_1().border_color(theme.text_muted.opacity(0.5))
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "\
diff --git a/docs/a.md b/docs/a.md
--- a/docs/a.md
+++ b/docs/a.md
@@ -1 +1 @@
-one  two
+one two
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1 @@
-old
+new
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
--- a/gone.rs
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/web/a.test.ts b/web/a.test.ts
--- a/web/a.test.ts
+++ b/web/a.test.ts
@@ -1 +1 @@
-a
+b
";

    fn paths(view: &DiffView) -> Vec<&str> {
        view.files.iter().map(|f| f.path.as_str()).collect()
    }

    fn view(filter: &str, viewed: bool, deleted: bool, ws: bool, marked: &[usize]) -> DiffView {
        let source = Arc::new(parse_patch(PATCH));
        let whitespace = ws.then(|| Arc::new(source.iter().map(ignore_whitespace).collect()));
        build_view(
            &source,
            whitespace.as_ref(),
            ViewOptions {
                filter: &FileFilter::parse(filter),
                hide_viewed: viewed,
                hide_deleted: deleted,
            },
            |ix| marked.contains(&ix),
        )
    }

    #[test]
    fn nothing_hidden_shares_the_parse() {
        let source = Arc::new(parse_patch(PATCH));
        let view = build_view(
            &source,
            None,
            ViewOptions {
                filter: &FileFilter::default(),
                hide_viewed: true,
                hide_deleted: false,
            },
            |_| false,
        );
        assert!(Arc::ptr_eq(&view.files, &source));
        assert_eq!(view.hidden, 0);
        assert_eq!(view.source_ix, vec![0, 1, 2, 3]);
    }

    #[test]
    fn filter_switches_and_whitespace_each_hide_and_count() {
        let v = view("!*.test.ts", false, false, false, &[]);
        assert_eq!(paths(&v), ["docs/a.md", "src/lib.rs", "gone.rs"]);
        assert_eq!(v.hidden, 1);

        let v = view("", false, true, false, &[]);
        assert_eq!(paths(&v), ["docs/a.md", "src/lib.rs", "web/a.test.ts"]);

        let v = view("", true, false, false, &[1]);
        assert_eq!(paths(&v), ["docs/a.md", "gone.rs", "web/a.test.ts"]);
        assert_eq!(v.source_ix, vec![0, 2, 3]);

        // docs/a.md changed only whitespace.
        let v = view("", false, false, true, &[]);
        assert_eq!(paths(&v), ["src/lib.rs", "gone.rs", "web/a.test.ts"]);
        assert_eq!(v.hidden, 1);

        let v = view("docs/** *.rs", true, true, true, &[1]);
        assert!(v.files.is_empty());
        assert_eq!(v.hidden, 4);
    }

    #[test]
    fn whitespace_on_with_nothing_hidden_lists_the_ignored_copy() {
        let source = Arc::new(parse_patch(&PATCH.replace("+one two", "+one three")));
        let whitespace = Arc::new(source.iter().map(ignore_whitespace).collect::<Vec<_>>());
        let view = build_view(
            &source,
            Some(&whitespace),
            ViewOptions {
                filter: &FileFilter::default(),
                hide_viewed: false,
                hide_deleted: false,
            },
            |_| false,
        );
        assert!(Arc::ptr_eq(&view.files, &whitespace));
    }

    fn checkout_diff(patch: &str) -> CheckoutDiff {
        CheckoutDiff {
            checkout_id: "checkout".into(),
            device_id: "device".into(),
            cwd: "/repo".into(),
            patch: patch.into(),
            files: Vec::new(),
            additions: 0,
            deletions: 0,
            truncated: false,
            checksum: format!("{:x}", hash64(&[patch])),
            updated_at: chrono::Utc::now(),
        }
    }

    fn pane(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<Changes> {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("device".into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": "chat", "deviceId": "device", "title": "t", "archived": false,
                        "checkoutId": "checkout", "cwd": "/repo",
                        "createdAt": chrono::Utc::now(),
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some("chat".into());
                state
            });
            Changes::new(state, cx)
        })
    }

    fn listed(changes: &Changes) -> Vec<String> {
        changes
            .parsed
            .as_ref()
            .map(|parsed| parsed.files.iter().map(|f| f.path.clone()).collect())
            .unwrap_or_default()
    }

    fn collapsed(changes: &Changes, path: &str) -> bool {
        changes.folds.get(path).is_some_and(|fold| fold.collapsed)
    }

    #[gpui::test]
    fn a_viewed_file_stays_collapsed_until_its_own_diff_changes(cx: &mut gpui::TestAppContext) {
        let window = pane(cx);
        window
            .update(cx, |changes, _, cx| {
                changes.load_diff_for_fixture(checkout_diff(PATCH), cx)
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, _, cx| {
                assert_eq!(listed(changes).len(), 4);
                assert!(!changes.file_viewed(1, cx));
                changes.toggle_viewed(1, false, cx);
                assert!(changes.file_viewed(1, cx));
                assert!(collapsed(changes, "src/lib.rs"));
                assert_eq!(changes.viewed_progress(cx), Some((1, 4)));
            })
            .unwrap();
        cx.run_until_parked();

        // Another file changes: the mark stays and the file opens collapsed.
        window
            .update(cx, |changes, _, cx| {
                let patch = PATCH.replace("+b\n", "+c\n");
                changes.load_diff_for_fixture(checkout_diff(&patch), cx)
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, _, cx| {
                assert!(changes.file_viewed(1, cx));
                assert!(collapsed(changes, "src/lib.rs"));
                assert_eq!(changes.row_ranges[1].len(), 1, "only the header row");
            })
            .unwrap();

        // Its own diff changes: the mark clears by itself and it expands.
        window
            .update(cx, |changes, _, cx| {
                let patch = PATCH.replace("+new\n", "+newer\n");
                changes.load_diff_for_fixture(checkout_diff(&patch), cx)
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, _, cx| {
                assert!(!changes.file_viewed(1, cx));
                assert!(!collapsed(changes, "src/lib.rs"));
                assert!(changes.row_ranges[1].len() > 1);
                assert_eq!(changes.viewed_progress(cx), Some((0, 4)));
            })
            .unwrap();
    }

    /// Six files of sixty added lines each: taller than any test window, so
    /// a file can be scrolled to the top.
    fn tall_patch() -> String {
        (0..6)
            .map(|file| {
                let mut patch = format!(
                    "diff --git a/src/f{file}.rs b/src/f{file}.rs\n--- a/src/f{file}.rs\n+++ b/src/f{file}.rs\n@@ -1,1 +1,61 @@\n context\n"
                );
                for line in 0..60 {
                    patch.push_str(&format!("+let value_{line} = {line};\n"));
                }
                patch
            })
            .collect()
    }

    #[gpui::test]
    fn j_and_k_step_between_files_and_the_file_list_jumps_to_one(cx: &mut gpui::TestAppContext) {
        let window = pane(cx);
        window
            .update(cx, |changes, _, cx| {
                changes.load_diff_for_fixture(checkout_diff(&tall_patch()), cx)
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, window, cx| {
                assert_eq!(listed(changes).len(), 6);
                assert_eq!(changes.top_file(), Some(0));
                window.focus(&changes.focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes("j");
        visual.run_until_parked();
        window
            .update(&mut visual, |changes, _, _| {
                assert_eq!(changes.top_file(), Some(1))
            })
            .unwrap();
        visual.simulate_keystrokes("j k");
        visual.run_until_parked();
        window
            .update(&mut visual, |changes, _, cx| {
                assert_eq!(changes.top_file(), Some(1));
                // Mid-file, K returns to that file's own header first.
                changes.scroll_for_fixture(200.0, cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.simulate_keystrokes("k");
        visual.run_until_parked();
        window
            .update(&mut visual, |changes, window, cx| {
                assert_eq!(changes.top_file(), Some(1));
                let top = changes.list.logical_scroll_top();
                assert_eq!(top.item_ix, changes.row_ranges[1].start);
                // The file list picks any file, closes, and hands the keys
                // back to the pane.
                changes.open_jump_menu_for_fixture(window, cx);
                assert!(changes.jump_menu.is_open());
                changes.pick_jump_for_fixture(3, window, cx);
                assert!(!changes.jump_menu.is_open());
                assert_eq!(changes.top_file(), Some(3));
                assert!(changes.focus.is_focused(window));
                // Escape closes an open list before anything else hears it.
                changes.open_jump_menu_for_fixture(window, cx);
                assert!(changes.handle_escape(cx));
                assert!(!changes.jump_menu.is_open());
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_filter_switches_and_keys_shape_the_list(cx: &mut gpui::TestAppContext) {
        let window = pane(cx);
        window
            .update(cx, |changes, _, cx| {
                changes.load_diff_for_fixture(checkout_diff(PATCH), cx)
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, _, cx| {
                changes.set_review_for_fixture("!*.test.ts", false, true, false, cx);
                assert_eq!(listed(changes), ["docs/a.md", "src/lib.rs"]);
                assert_eq!(changes.parsed.as_ref().unwrap().review.hidden, 2);
                changes.set_review_for_fixture("", false, false, true, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |changes, window, cx| {
                // docs/a.md only changed whitespace.
                assert_eq!(listed(changes), ["src/lib.rs", "gone.rs", "web/a.test.ts"]);
                changes.set_review_for_fixture("", true, false, false, cx);
                assert_eq!(listed(changes).len(), 4);
                // `V` on the pane marks the file at the top; with viewed files
                // hidden it leaves the list.
                window.focus(&changes.focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes("v");
        visual.run_until_parked();
        window
            .update(&mut visual, |changes, _, cx| {
                assert!(!listed(changes).contains(&"docs/a.md".to_string()));
                assert_eq!(changes.viewed_progress(cx), Some((1, 4)));
            })
            .unwrap();
        visual.simulate_keystrokes("/");
        visual.run_until_parked();
        window
            .update(&mut visual, |changes, window, cx| {
                let input = changes.review.filter_input.clone().unwrap();
                assert!(input.read(cx).focus_handle(cx).is_focused(window));
            })
            .unwrap();
    }

    #[test]
    fn prepare_hashes_and_ignores_whitespace_only_when_asked() {
        let files = parse_patch(PATCH);
        let (fingerprints, whitespace) = prepare(&files, false, false);
        assert_eq!(fingerprints, vec![None; files.len()]);
        assert!(whitespace.is_none());
        let (fingerprints, whitespace) = prepare(&files, true, true);
        assert!(fingerprints.iter().all(Option::is_some));
        assert_eq!(whitespace.map(|ws| ws.len()), Some(4));
    }
}
