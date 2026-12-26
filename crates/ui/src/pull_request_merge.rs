//! The merge line on the Summary tab (DAN-106), like GitHub's merge box: a
//! split button that merges with GitHub's default method for you, or the
//! one picked from its ▾ menu. A merge can't be taken back, so the first
//! click only arms it and a second, explicit "Confirm" click merges. The merge is pinned to the head commit on screen
//! when it was armed: commits pushed after that are never merged unseen, and
//! a reload that brings a new head (or a state GitHub would refuse) disarms
//! it. Only pull requests read on this computer offer it: a merge runs with
//! this computer's GitHub account.
use super::*;
use halterio_proto::change_request_merge::MergeMethod;

#[derive(Default)]
pub(super) struct MergeUi {
    /// The method clicked once and the head on screen then, waiting for the
    /// confirming click.
    confirm: Option<(MergeMethod, String)>,
    task: Option<Task<()>>,
    /// The last failure and the head it was about.
    error: Option<(String, String)>,
    /// The method picked from the ▾ menu; GitHub's default until then.
    method: Option<MergeMethod>,
    menu_open: bool,
}

impl PullRequestDetailPage {
    /// One line, like GitHub's merge box: "Merge" and a split button whose
    /// main half merges with the chosen method and whose ▾ picks another.
    /// `None` when there is nothing to merge or you can't: merged, closed,
    /// no write access, or an engine that doesn't report merge options.
    pub(super) fn merge_card(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let merge = detail.merge.as_ref()?;
        let state = detail.state.to_ascii_uppercase();
        if matches!(state.as_str(), "MERGED" | "CLOSED")
            || !merge.viewer_can_merge
            || merge.methods.is_empty()
            || !self.on_this_device(cx)
        {
            return None;
        }
        let busy = self.merge.task.is_some();
        let blocked = merge.readiness().err();
        let armed = self.armed(detail);
        let method = self.chosen(detail)?;
        let short_head: String = detail.head_ref_oid.chars().take(7).collect();
        let base = if detail.base_ref_name.is_empty() {
            "its base branch".to_owned()
        } else {
            detail.base_ref_name.clone()
        };
        let error = self
            .merge
            .error
            .as_ref()
            .filter(|(head, _)| *head == detail.head_ref_oid)
            .map(|(_, error)| error.clone());
        // Only what stops a merge, or what Confirm would do, is said.
        let note: Option<String> = if busy {
            Some("Merging…".into())
        } else if let Some(armed) = armed {
            Some(format!("{} {short_head} into {base}?", armed.label()))
        } else {
            error.clone().or(blocked.map(str::to_owned))
        };
        let button = |id: &'static str, tone: widgets::ActionTone| {
            widgets::action_button(theme, tone)
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(gpui::Role::Button)
                .tab_index(0)
                .flex_none()
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| style.border_2().border_color(theme.accent))
        };
        let mut actions = div()
            .id("pr-merge-actions")
            .debug_selector(|| "pr-merge-actions".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0));
        if let (Some(armed), false) = (armed, busy) {
            actions = actions
                .child(
                    button("pr-merge-confirm", widgets::ActionTone::Solid)
                        .aria_label(format!("Confirm: {}", armed.label()))
                        .child(format!("Confirm {}", button_label(armed).to_lowercase()))
                        .on_click(cx.listener(move |page, _, _, cx| page.start_merge(armed, cx))),
                )
                .child(
                    button("pr-merge-cancel", widgets::ActionTone::Quiet)
                        .aria_label("Cancel")
                        .child("Cancel")
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.merge.confirm = None;
                            cx.notify();
                        })),
                );
        } else {
            let enabled = blocked.is_none() && !busy;
            let main = button("pr-merge-button", widgets::ActionTone::Filled)
                .aria_label(button_label(method))
                .rounded_r(px(0.0))
                .child(button_label(method));
            let main = if enabled {
                main.on_click(cx.listener(move |page, _, _, cx| {
                    page.merge.confirm = page
                        .detail
                        .as_ref()
                        .map(|detail| (method, detail.head_ref_oid.clone()));
                    page.merge.error = None;
                    page.merge.menu_open = false;
                    cx.notify();
                }))
            } else {
                main.opacity(0.5).cursor_default()
            };
            let mut split = div().flex().items_center().gap(px(1.0)).child(main);
            if merge.methods.len() > 1 {
                let open = self.merge.menu_open;
                let mut chevron = button("pr-merge-methods", widgets::ActionTone::Filled)
                    .aria_label("Merge methods")
                    .aria_expanded(open)
                    .rounded_l(px(0.0))
                    .px(px(8.0))
                    .relative()
                    .child(
                        crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.merge.menu_open = !page.merge.menu_open;
                        cx.notify();
                    }));
                if open {
                    chevron = chevron.child(crate::popover::anchored_menu_below_end(
                        "pr-merge-menu",
                        self.method_menu(merge, method, theme, cx),
                        None,
                    ));
                }
                split = split.child(chevron);
            }
            actions = actions.child(split);
        }
        Some(
            widgets::section_card(theme)
                .mt(px(CARD_GAP))
                .id("pr-merge")
                .debug_selector(|| "pr-merge".into())
                .child(
                    widgets::card_row(theme, true)
                        .flex_nowrap()
                        .items_center()
                        .gap(px(12.0))
                        .child(div().flex_none().child(widgets::row_title(theme, "Merge")))
                        .child(
                            div()
                                .id("pr-merge-status")
                                .debug_selector(|| "pr-merge-status".into())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(if error.is_some() && armed.is_none() && !busy {
                                    theme.danger_muted
                                } else {
                                    theme.text_muted
                                })
                                .when_some(note.clone(), |el, note| {
                                    el.tooltip(widgets::text_tooltip(note.clone())).child(note)
                                }),
                        )
                        .child(actions),
                )
                .into_any_element(),
        )
    }

    /// GitHub's method menu: each method with its explanation, a check on
    /// the chosen one.
    fn method_menu(
        &self,
        merge: &halterio_proto::change_request_merge::ChangeRequestMerge,
        chosen: MergeMethod,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let popup = theme.for_popup();
        let mut menu = crate::popover::popover_card(&popup)
            .id("pr-merge-menu-card")
            .debug_selector(|| "pr-merge-menu-card".into())
            .w(px(320.0))
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                page.merge.menu_open = false;
                cx.notify();
            }));
        for method in merge.methods.iter().copied() {
            let id = format!("pr-merge-method-{}", method.flag().trim_start_matches('-'));
            menu =
                menu.child(
                    crate::popover::menu_row(&popup, method == chosen, id.clone())
                        .id(SharedString::from(id.clone()))
                        .debug_selector(move || id.clone())
                        .items_start()
                        .child(div().w(px(14.0)).pt(px(2.0)).flex_none().when(
                            method == chosen,
                            |el| {
                                el.child(
                                    crate::icons::icon(crate::icons::CHECK)
                                        .size(px(14.0))
                                        .text_color(popup.text),
                                )
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(method.label()),
                                )
                                .child(
                                    div()
                                        .text_size(crate::typography::ui_rems(12.0))
                                        .text_color(popup.text_muted)
                                        .child(description(method)),
                                ),
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.merge.method = Some(method);
                            page.merge.menu_open = false;
                            page.merge.confirm = None;
                            cx.notify();
                        })),
                );
        }
        menu.into_any_element()
    }

    /// The method the main button merges with: the one picked from the
    /// menu while the repository allows it, else GitHub's default.
    fn chosen(&self, detail: &ChangeRequestDetail) -> Option<MergeMethod> {
        let methods = &detail.merge.as_ref()?.methods;
        self.merge
            .method
            .filter(|method| methods.contains(method))
            .or_else(|| methods.first().copied())
    }

    /// The armed method, while it still applies: the same head, a method
    /// the repository allows, and a state GitHub would merge.
    fn armed(&self, detail: &ChangeRequestDetail) -> Option<MergeMethod> {
        let (method, head) = self.merge.confirm.as_ref()?;
        let merge = detail.merge.as_ref()?;
        (*head == detail.head_ref_oid
            && merge.methods.contains(method)
            && merge.readiness().is_ok())
        .then_some(*method)
    }

    /// Read on this computer (not forwarded to another device).
    fn on_this_device(&self, cx: &App) -> bool {
        self.target
            .as_deref()
            .is_none_or(|target| self.state.read(cx).local_device_id.as_deref() == Some(target))
    }

    /// Fixture: arm the default method, as its first click does.
    pub fn fixture_arm_merge(&mut self, cx: &mut Context<Self>) {
        self.merge.confirm = self.detail.as_ref().and_then(|detail| {
            let method = detail.merge.as_ref()?.methods.first().copied()?;
            Some((method, detail.head_ref_oid.clone()))
        });
        cx.notify();
    }

    /// Fixture: open or close the ▾ method menu.
    pub fn fixture_merge_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        self.merge.menu_open = open;
        cx.notify();
    }

    pub fn fixture_disarm_merge(&mut self, cx: &mut Context<Self>) {
        self.merge.confirm = None;
        cx.notify();
    }

    /// Fixture: scroll the Summary by `distance` px (negative scrolls up).
    pub fn fixture_scroll_summary(&mut self, distance: f32, cx: &mut Context<Self>) {
        let handle = &self.scroll.scroll;
        let mut offset = handle.offset();
        offset.y = (offset.y - px(distance)).min(px(0.0));
        handle.set_offset(offset);
        cx.notify();
    }

    /// The confirming click: merge `method` at the head commit on screen,
    /// then reload. Never retried; a failure says why and leaves the buttons.
    fn start_merge(&mut self, method: MergeMethod, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        // Re-checked at the click: a reload may have changed what's armed.
        if self.armed(detail) != Some(method) {
            self.merge.confirm = None;
            cx.notify();
            return;
        }
        let head = detail.head_ref_oid.clone();
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.merge.error = Some((
                head,
                "Couldn’t merge it. Connect to your device first.".into(),
            ));
            cx.notify();
            return;
        };
        let mut params = serde_json::json!({
            "url": if detail.url.is_empty() { &self.url } else { &detail.url },
            "method": method,
            "headRefOid": head,
        });
        if let Some(target) = &self.target {
            params["targetDeviceId"] = target.clone().into();
        }
        self.merge.confirm = None;
        self.merge.error = None;
        self.merge.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::MERGE_CHANGE_REQUEST, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.merge.task = None;
                match result {
                    Ok(_) => page.load(true, cx),
                    Err(error) => {
                        page.merge.error = Some((head, merge_failure(&error)));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// The main button's words, as on GitHub.
fn button_label(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => "Merge pull request",
        MergeMethod::Squash => "Squash and merge",
        MergeMethod::Rebase => "Rebase and merge",
    }
}

/// GitHub's explanation of each method, in its menu.
fn description(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => {
            "All commits from this branch will be added to the base branch via a merge commit."
        }
        MergeMethod::Squash => {
            "The commits from this branch will be combined into one commit in the base branch."
        }
        MergeMethod::Rebase => {
            "The commits from this branch will be rebased and added to the base branch."
        }
    }
}

/// Why a merge failed, in a sentence. GitHub's refusals arrive already
/// written for people (`RpcError::Failed`, from the engine).
fn merge_failure(error: &halterio_rpc::RpcError) -> String {
    match error {
        halterio_rpc::RpcError::Failed(reason) => format!("Couldn’t merge it. {reason}"),
        error => format!("Couldn’t merge it. {}", failure_reason(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_failures_keep_github_reasons() {
        assert_eq!(
            merge_failure(&halterio_rpc::RpcError::Failed(
                "The branch has new commits since you loaded it. Refresh and look at them first."
                    .into()
            )),
            "Couldn’t merge it. The branch has new commits since you loaded it. Refresh and look at them first."
        );
        assert!(
            merge_failure(&halterio_rpc::RpcError::Capability(
                halterio_rpc::capability_errors::PULL_REQUESTS_AUTHENTICATION.into()
            ))
            .contains("gh auth login")
        );
    }

    #[gpui::test]
    fn merging_takes_a_confirming_click_and_pins_the_head(cx: &mut gpui::TestAppContext) {
        use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
        use halterio_proto::change_request_merge::ChangeRequestMerge;
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        };
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let url = "https://github.com/a/b/pull/7";
        let head = "c".repeat(40);
        let open = ChangeRequestDetail {
            url: url.into(),
            number: 7,
            state: "OPEN".into(),
            base_ref_name: "main".into(),
            head_ref_oid: head.clone(),
            merge: Some(ChangeRequestMerge {
                methods: vec![MergeMethod::Squash, MergeMethod::Merge],
                state: "CLEAN".into(),
                viewer_can_merge: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let merged = Arc::new(AtomicBool::new(false));
        let merges = Arc::new(Mutex::new(Vec::new()));
        let rpc = ScriptedRpc::new({
            let (open, merged, merges) = (open.clone(), merged.clone(), merges.clone());
            move |method, params| {
                let (open, merged, merges) = (open.clone(), merged.clone(), merges.clone());
                async move {
                    if method == methods::MERGE_CHANGE_REQUEST {
                        merges.lock().unwrap().push(params);
                        merged.store(true, Ordering::SeqCst);
                        return halterio_rpc::RpcReply::value(&serde_json::json!({}));
                    }
                    assert_eq!(method, methods::GET_CHANGE_REQUEST);
                    let mut detail = open;
                    if merged.load(Ordering::SeqCst) {
                        detail.state = "MERGED".into();
                    }
                    halterio_rpc::RpcReply::value(&detail)
                }
            }
        });
        let state = cx.update(|cx| fixture::state(cx, Some(rpc.client())));
        let (page, cx) = cx.add_window_view(|window, cx| {
            let mut page = PullRequestDetailPage::new(
                state,
                url.into(),
                None,
                Default::default(),
                None,
                window,
                cx,
            );
            page.error = None;
            page.detail = Some(open.clone());
            page.body = Some(crate::markdown::parse_full(""));
            page
        });
        cx.simulate_resize(gpui::size(px(1000.0), px(900.0)));
        cx.run_until_parked();
        let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is shown"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        // The first click only arms the method.
        click(cx, "pr-merge-button");
        assert!(
            merges.lock().unwrap().is_empty(),
            "nothing merges on one click"
        );
        assert!(cx.debug_bounds("pr-merge-confirm").is_some());
        click(cx, "pr-merge-cancel");
        assert!(cx.debug_bounds("pr-merge-confirm").is_none());
        // A reload with a new head disarms it: nothing pushed after the
        // first click is merged on the second.
        click(cx, "pr-merge-button");
        page.update(cx, |page, cx| {
            page.detail.as_mut().unwrap().head_ref_oid = "e".repeat(40);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-merge-confirm").is_none());
        page.update(cx, |page, cx| {
            page.detail.as_mut().unwrap().head_ref_oid = head.clone();
            page.merge.confirm = None;
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "pr-merge-methods");
        assert!(cx.debug_bounds("pr-merge-menu-card").is_some());
        click(cx, "pr-merge-method-merge");
        assert!(
            cx.debug_bounds("pr-merge-menu-card").is_none(),
            "picking a method closes the menu"
        );
        click(cx, "pr-merge-button");
        click(cx, "pr-merge-confirm");
        rpc.settle(cx, &runtime, |cx| {
            page.read_with(cx, |page, _| {
                page.merge.task.is_none()
                    && !page.loading
                    && page
                        .detail
                        .as_ref()
                        .is_some_and(|detail| detail.state == "MERGED")
            })
        });
        let sent = merges.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["url"], url);
        assert_eq!(sent[0]["method"], "merge");
        assert_eq!(sent[0]["headRefOid"], head.as_str());
        // Reloaded after the merge: merged, so no merge card.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-merge").is_none());
    }

    #[gpui::test]
    fn merge_buttons_wait_while_github_would_refuse(cx: &mut gpui::TestAppContext) {
        use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
        use halterio_proto::change_request_merge::ChangeRequestMerge;
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let detail = ChangeRequestDetail {
            url: "https://github.com/a/b/pull/8".into(),
            state: "OPEN".into(),
            head_ref_oid: "d".repeat(40),
            merge: Some(ChangeRequestMerge {
                methods: vec![MergeMethod::Squash],
                state: "BLOCKED".into(),
                viewer_can_merge: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let rpc = ScriptedRpc::new({
            let detail = detail.clone();
            move |_, _| {
                let detail = detail.clone();
                async move { halterio_rpc::RpcReply::value(&detail) }
            }
        });
        let state = cx.update(|cx| fixture::state(cx, Some(rpc.client())));
        let (_page, cx) = cx.add_window_view(|window, cx| {
            let mut page = PullRequestDetailPage::new(
                state,
                "https://github.com/a/b/pull/8".into(),
                None,
                Default::default(),
                None,
                window,
                cx,
            );
            page.error = None;
            page.detail = Some(detail.clone());
            page.body = Some(crate::markdown::parse_full(""));
            page
        });
        cx.simulate_resize(gpui::size(px(1000.0), px(900.0)));
        cx.run_until_parked();
        let bounds = cx.debug_bounds("pr-merge-button").expect("button");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("pr-merge-confirm").is_none(),
            "a blocked merge can't be armed"
        );
    }
}
