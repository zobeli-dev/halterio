//! Hooks for `examples/diff-review-fixture.rs`: feed the pane a diff without
//! an engine, and drive it for the measurements. Only in the fixture build.

use super::*;

impl Changes {
    /// Show `diff` as if the watch stream had delivered it.
    pub fn load_diff_for_fixture(&mut self, diff: CheckoutDiff, cx: &mut Context<Self>) {
        self.started = true;
        self.diffs = vec![diff];
        self.sync(cx);
        cx.notify();
    }

    /// How many files the list shows, once the parse has landed.
    pub fn listed_files_for_fixture(&self) -> Option<usize> {
        self.parsed.as_ref().map(|parsed| parsed.files.len())
    }

    pub fn row_count_for_fixture(&self) -> usize {
        self.rows.len()
    }

    pub fn scroll_for_fixture(&mut self, distance: f32, cx: &mut Context<Self>) {
        self.list.scroll_by(px(distance));
        cx.notify();
    }
}
