//! How agents use Cloud (docs/design/cloud-providers.md §5): Halterio sets
//! no limit on Cloud machines. There is the person's own maximum for their
//! agents, and a warning when many machines run, in the edge's words. It is
//! a line on the Cloud pages and under Add, and one toast when the count
//! goes over the person's number, not again until it has been under it. It
//! never stands in the way of anything. The setting itself is
//! `settings::cloud`'s `agent_use`.
//!
//! An edge from before all this says nothing about it: no setting, no
//! warning, and its own limits as they were.

use gpui::{App, Context};
use halterio_proto::CloudUse;

use crate::settings::SavePolicy;
use crate::state::AppState;

impl AppState {
    /// The edge's warning that many machines run.
    pub fn cloud_warning(&self) -> Option<&str> {
        self.cloud_use.as_ref()?.warning()
    }

    /// The person set idle Cloud computers never to stop.
    pub fn cloud_computers_never_stop(&self) -> bool {
        self.cloud_use
            .as_ref()
            .is_some_and(|set| set.computer_idle_minutes.is_none())
    }

    /// What a list says of it, if it does: only the status tells an older
    /// edge apart ([`Self::set_cloud_use`]).
    pub fn see_cloud_use(&mut self, set: Option<&CloudUse>, cx: &mut Context<Self>) {
        if let Some(set) = set {
            self.set_cloud_use(Some(set.clone()), cx);
        }
    }

    /// What the edge just said of it; `None` from an older one. Says so once
    /// when many machines run now.
    pub fn set_cloud_use(&mut self, set: Option<CloudUse>, cx: &mut Context<Self>) {
        if let Some(set) = &set {
            match set.warning() {
                Some(warning) if !said(cx) => {
                    let warning = warning.to_string();
                    remember_said(true, cx);
                    crate::toast::show_with_action(
                        cx,
                        crate::toast::ToastKind::Info,
                        warning,
                        "Open Cloud",
                        |_, cx| cx.defer(open_cloud_page),
                    );
                }
                Some(_) => {}
                None => remember_said(false, cx),
            }
        }
        self.keep_cloud_use(set, cx);
    }

    fn keep_cloud_use(&mut self, set: Option<CloudUse>, cx: &mut Context<Self>) {
        if self.cloud_use != set {
            self.cloud_use = set;
            cx.notify();
        }
    }

    /// The person changed it here and the edge answered. They are looking at
    /// it: a number set lower than what runs is no news to them.
    pub fn cloud_use_changed(&mut self, mut set: CloudUse, cx: &mut Context<Self>) {
        if set.running.is_none() {
            set.running = self.cloud_use.as_ref().and_then(|set| set.running);
        }
        let many = set.warning().is_some()
            || set
                .warn_at
                .zip(set.running)
                .is_some_and(|(at, now)| now >= at);
        remember_said(many, cx);
        self.keep_cloud_use(Some(set), cx);
    }
}

/// Said already, by this window, another one or before a restart.
fn said(cx: &App) -> bool {
    crate::settings::current(cx).cloud_many_running_said
}

fn remember_said(said: bool, cx: &mut App) {
    if self::said(cx) != said {
        crate::settings::update(SavePolicy::Debounced, cx, |settings| {
            settings.cloud_many_running_said = said
        });
    }
}

/// The Cloud page in the window in front, where what runs can be stopped.
fn open_cloud_page(cx: &mut App) {
    let Some(handle) = cx.active_window() else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
            shell.update(cx, |shell, cx| shell.open_cloud_overview(cx));
        }
    });
}

/// "9 machines running", for a page that lists them.
pub fn running_text(running: u32) -> String {
    match running {
        1 => "1 machine running".into(),
        n => format!("{n} machines running"),
    }
}

/// "At most 4 at once for agents"; `None` with no maximum.
pub fn maximum_text(set: &CloudUse) -> Option<String> {
    set.max_running
        .map(|most| format!("At most {most} at once for agents"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    const MANY: &str = "9 machines are running in your Boat account. Boat bills you for each one.";

    fn using(running: u32, warning: Option<&str>) -> CloudUse {
        CloudUse {
            running: Some(running),
            warning: warning.map(str::to_owned),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn many_machines_are_said_once_until_fewer_run(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| crate::settings::init(Default::default(), dir.path(), cx));
        let state = cx.new(|_| AppState::new());
        // A second window of the app hears the same.
        let other = cx.new(|_| AppState::new());
        let said = |cx: &mut gpui::TestAppContext| cx.update(|cx| crate::toast::messages(cx));
        let hear = |cx: &mut gpui::TestAppContext, set: CloudUse| {
            for state in [&state, &other] {
                state.update(cx, |state, cx| state.set_cloud_use(Some(set.clone()), cx));
            }
        };

        hear(cx, using(7, None));
        assert!(said(cx).is_empty());
        hear(cx, using(9, Some(MANY)));
        assert_eq!(said(cx), vec![gpui::SharedString::from(MANY)]);
        let more = "12 machines are running in your Boat account. Boat bills you for each one.";
        hear(cx, using(12, Some(more)));
        assert_eq!(said(cx).len(), 1, "still over: said already");
        state.read_with(cx, |state, _| assert_eq!(state.cloud_warning(), Some(more)));

        // Under it, then over it again.
        hear(cx, using(3, None));
        let again = "8 machines are running in your Boat account. Boat bills you for each one.";
        hear(cx, using(8, Some(again)));
        assert_eq!(said(cx).last().unwrap().as_ref(), again);
        assert_eq!(said(cx).len(), 2);
    }

    #[gpui::test]
    fn the_persons_own_change_is_no_news_to_them(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| crate::settings::init(Default::default(), dir.path(), cx));
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.set_cloud_use(Some(using(3, None)), cx);
            // The answer may leave out what runs.
            state.cloud_use_changed(
                CloudUse {
                    warn_at: Some(2),
                    ..Default::default()
                },
                cx,
            );
            assert_eq!(state.cloud_use.as_ref().unwrap().running, Some(3));
            state.set_cloud_use(Some(using(3, Some(MANY))), cx);
        });
        assert!(cx.update(|cx| crate::toast::messages(cx)).is_empty());
    }

    #[gpui::test]
    fn an_older_edge_has_no_setting_and_lists_dont_clear_it(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.see_cloud_use(None, cx);
            assert_eq!(state.cloud_use, None);
            state.see_cloud_use(Some(&using(1, None)), cx);
            state.see_cloud_use(None, cx);
            assert!(state.cloud_use.is_some(), "only the status says it is gone");
            state.set_cloud_use(None, cx);
            assert_eq!(state.cloud_use, None);
        });
    }

    #[test]
    fn what_runs_reads_as_a_sentence_part() {
        assert_eq!(running_text(1), "1 machine running");
        assert_eq!(running_text(0), "0 machines running");
        assert_eq!(maximum_text(&CloudUse::default()), None);
        let most = CloudUse {
            max_running: Some(4),
            ..Default::default()
        };
        assert_eq!(
            maximum_text(&most).as_deref(),
            Some("At most 4 at once for agents")
        );
    }
}
