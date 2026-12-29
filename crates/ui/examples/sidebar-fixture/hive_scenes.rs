//! Scenes of the Hive for `sidebar-fixture` (H18 to H21, docs/design/hive.md):
//! faces in their own colours, outcomes, "Needs you" with what was put off,
//! and the Hive page. Run with `HALTERIO_SIDEBAR_HIVE=<scene>`:
//!
//! - `outcome-proposed`, `outcome-review` (its panel; `outcome-review-long`
//!   with a command taller than its field), `outcome-first` (measured once,
//!   no goal), `outcome-goal` (its panel), `outcome`, `outcome-90` (ninety
//!   measurements), `outcome-spent`, `outcome-reached`, `outcome-failing`,
//!   `outcome-none` ("Track a number…"): Checkout's Overview.
//! - `needs`: a suggested answer, a conversation's line with answers, one
//!   that names a pull request, and two put off; `needs-open` with those
//!   unfolded; `needs-later` with the Later menu up.
//! - `talk`: Checkout's session, for its face in the titlebar and tab and
//!   "Message Checkout…"; `settings`: the Overview, for its last group.
//! - `page`: the Hive page with four bugs; `page-put-off` with the put-off
//!   lines unfolded; `page-30`; `page-empty`.

use chrono::{DateTime, Duration, Utc};
use gpui::{Context, Window, point, px};
use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
use halterio_proto::hive::{
    Better, HiveBug, HiveNeeds, HiveOutcome, HiveThread, NeedSnooze, OutcomeProposal,
    OutcomeStatus, need_key, week_of,
};
use halterio_ui::{shell::Shell, state::AppState};

const CHECKOUT: &str = "hive-checkout";
const FLAKE: &str = "The totals test fails one run in ten. Fix it before the next pull request, or \
quarantine it? [Fix first (suggested) | Quarantine it]";
const PULL: &str = "Approve the coupon codes pull request #412 so the cart drawer can build on it";
const RELEASE: &str = "Ship 0.9 on Thursday, or wait for the tax fix? [Thursday | Wait for the fix]";
const COPY: &str = "Pick the wording for the empty cart";
const NAME: &str = "Decide who owns the confirmation emails";
const COMMAND: &str = "set -euo pipefail\npnpm test --run --reporter=json > /tmp/checkout-tests.json\n\
node scripts/count-flaky.js /tmp/checkout-tests.json --since=7d";

/// Whether `what` is one of this file's scenes.
pub fn is(what: &str) -> bool {
    ["outcome", "needs", "talk", "settings", "page"]
        .iter()
        .any(|scene| what == *scene || what.strip_prefix(scene).is_some_and(|rest| rest.starts_with('-')))
}

fn outcome(bug: &str, title: &str, values: &[f64], now: DateTime<Utc>) -> HiveOutcome {
    let mut outcome = OutcomeProposal {
        title: title.into(),
        unit: None,
        better: Better::Lower,
        command: COMMAND.into(),
        every: Default::default(),
        timeout_secs: Some(300),
        why: Some("Every flaky run costs a rerun and hides a real failure.".into()),
        target: Some(5.0),
        weekly_turns: Some(60),
    }
    .validate()
    .unwrap()
    .into_outcome(bug, format!("{bug}-outcome"), now - Duration::days(30));
    if values.is_empty() {
        return outcome;
    }
    outcome.status = OutcomeStatus::Tracking;
    let first = now - Duration::hours(3) - Duration::days(values.len() as i64 - 1);
    for (ix, value) in values.iter().enumerate() {
        outcome.record(*value, first + Duration::days(ix as i64));
    }
    outcome
}

fn active(mut outcome: HiveOutcome, target: f64, used: u32) -> HiveOutcome {
    outcome.status = OutcomeStatus::Active;
    outcome.target = Some(target);
    outcome.weekly_turns = Some(60);
    outcome.week = Some(week_of(chrono::Local::now().date_naive()));
    outcome.turns_used = used;
    outcome
}

fn checkout_outcome(what: &str, now: DateTime<Utc>) -> Option<HiveOutcome> {
    let title = "Flaky tests in checkout";
    let days = [14.0, 14.0, 13.0, 15.0, 12.0, 11.0, 11.0, 9.0, 10.0, 8.0];
    let running = || active(outcome(CHECKOUT, title, &days, now), 5.0, 31);
    Some(match what {
        "outcome-none" | "needs" | "needs-open" | "needs-later" | "talk" | "settings" => return None,
        "outcome-proposed" | "outcome-review" => outcome(CHECKOUT, title, &[], now),
        "outcome-review-long" => {
            let mut outcome = outcome(CHECKOUT, title, &[], now);
            let steps: Vec<String> = (1..=24).map(|n| format!("pnpm test --run shard-{n}/24")).collect();
            outcome.command = format!("set -euo pipefail\n{}\nnode scripts/count-flaky.js", steps.join("\n"));
            outcome
        }
        "outcome-first" | "outcome-goal" => outcome(CHECKOUT, title, &[14.0], now),
        "outcome-90" => {
            let many: Vec<f64> = (0..90)
                .map(|n| (310.0 - f64::from(n) * 1.1 + (f64::from(n) * 0.9).sin() * 18.0).round())
                .collect();
            let mut outcome = active(outcome(CHECKOUT, "Checkout page load", &many, now), 200.0, 12);
            outcome.unit = Some("ms".into());
            outcome
        }
        "outcome-spent" => {
            let mut outcome = running();
            outcome.turns_used = 60;
            outcome
        }
        "outcome-reached" => {
            let mut outcome = running();
            outcome.record(5.0, now - Duration::hours(1));
            outcome.status = OutcomeStatus::Reached;
            outcome
        }
        "outcome-failing" => {
            let mut outcome = running();
            outcome.failures = 3;
            outcome.failure = Some("It exited with code 1: pnpm: command not found".into());
            outcome
        }
        _ => running(),
    })
}

fn needs(bug: &str, lines: &[(&str, &str)], put_off: &[(&str, Option<i64>)], now: DateTime<Utc>) -> HiveNeeds {
    HiveNeeds {
        session_id: bug.into(),
        items: lines.iter().map(|(line, _)| (*line).to_owned()).collect(),
        updated_at: now - Duration::minutes(9),
        from: lines.iter().map(|(_, from)| (*from).to_owned()).collect(),
        snoozed: put_off
            .iter()
            .map(|(line, until_ms)| NeedSnooze { item: need_key(line), until_ms: *until_ms })
            .collect(),
    }
}

/// `state` as the fixture's three bugs left it, made into `what`.
pub fn arrange(state: &mut AppState, what: &str) {
    let now = Utc::now();
    let base = state.chats.iter().find(|chat| chat.id == CHECKOUT).cloned().unwrap();
    for device in &mut state.devices {
        device.capabilities.push(HIVE_OUTCOMES_V1.into());
    }
    let bug = |id: &str, species: &str, hue: Option<u16>, hours: i64| -> HiveBug {
        serde_json::from_value(serde_json::json!({
            "sessionId": id, "species": species, "createdAt": now - Duration::hours(hours), "hue": hue,
        }))
        .unwrap()
    };
    let prefs = &mut state.sidebar_preferences;
    // Two of the three wear a colour the person picked.
    prefs.hive[0].hue = Some(200);
    prefs.hive[1].hue = Some(320);
    prefs.hive_outcomes = checkout_outcome(what, now).into_iter().collect();
    if what.starts_with("outcome") || what == "talk" || what == "settings" {
        return;
    }

    let mut thread = base.clone();
    thread.id = "thread-release".into();
    thread.title = Some("Release notes for 0.9".into());
    state.chats.push(thread);
    prefs.hive_threads = vec![HiveThread {
        session_id: "thread-release".into(),
        bug_id: CHECKOUT.into(),
        created_at: now - Duration::hours(5),
    }];
    prefs.pull_requests = vec![
        serde_json::from_value(serde_json::json!({
            "sessionId": "crew-coupons", "url": "https://github.com/acme/fieldnotes/pull/412",
            "source": "agent", "linkedAtMs": 0,
        }))
        .unwrap(),
    ];
    let evening = (now + Duration::hours(5)).timestamp_millis();
    prefs.hive_needs = vec![needs(
        CHECKOUT,
        &[(FLAKE, CHECKOUT), (RELEASE, "thread-release"), (PULL, CHECKOUT), (COPY, CHECKOUT), (NAME, CHECKOUT)],
        &[(COPY, Some(evening)), (NAME, None)],
        now,
    )];
    if !what.starts_with("page") {
        return;
    }

    // The page: a fourth bug, paused, and two more outcomes.
    let mut docs = base.clone();
    docs.id = "hive-docs".into();
    docs.title = Some("Docs".into());
    docs.last_message_preview = Some("The install page matches 0.9".into());
    state.chats.push(docs);
    let prefs = &mut state.sidebar_preferences;
    let mut paused = bug("hive-docs", "ladybug", None, 12);
    paused.paused = true;
    paused.held = 2;
    prefs.hive.push(paused);
    prefs.hive_needs.push(needs(
        "hive-green",
        &[("Merge #281 once ui-tests are green again? [Merge it (suggested) | Leave it to me]", "hive-green")],
        &[],
        now,
    ));
    let mut triage = outcome("hive-triage", "Open bugs without an owner", &[], now);
    triage.proposed_at = now - Duration::minutes(40);
    prefs.hive_outcomes.push(triage);
    match what {
        "page-empty" => {
            prefs.hive.clear();
            prefs.hive_needs.clear();
            prefs.hive_threads.clear();
            prefs.hive_outcomes.clear();
            state.chats.retain(|chat| {
                !chat.id.starts_with("hive-") && !chat.id.starts_with("crew-") && chat.id != "thread-release"
            });
        }
        "page-30" => {
            let species = ["ant", "bee", "firefly", "ladybug", "beetle", "moth"];
            for n in 4..30_usize {
                let id = format!("hive-many-{n}");
                let mut chat = base.clone();
                chat.id = id.clone();
                chat.title = Some(format!("Area {n}"));
                chat.last_message_preview = Some("Nothing new since this morning".into());
                state.chats.push(chat);
                let hue = (n % 3 == 0).then_some((n * 37 % 360) as u16);
                state.sidebar_preferences.hive.push(bug(&id, species[n % species.len()], hue, 100 + n as i64));
                if n % 5 == 0 {
                    state.sidebar_preferences.hive_needs.push(needs(
                        &id,
                        &[("Which of the two designs should it build?", &id)],
                        &[],
                        now,
                    ));
                }
            }
        }
        _ => {}
    }
}

/// `shell` opened on `what`.
pub fn open(shell: &mut Shell, what: &str, window: &mut Window, cx: &mut Context<Shell>) {
    if what.starts_with("page") {
        if what == "page-put-off" {
            shell.fixture_unfold_put_off(None, cx);
        }
        shell.fixture_open_hive_page(cx);
        return;
    }
    if what == "talk" {
        shell.open_chat_for_attention(CHECKOUT.into(), cx);
        return;
    }
    let file = |name: &str, preview: &str, minutes: i64| halterio_proto::hive::HomeFile {
        name: name.into(),
        bytes: preview.len() as u64,
        modified_ms: Utc::now().timestamp_millis() - minutes * 60_000,
        preview: preview.into(),
        tidied: None,
    };
    let files = halterio_proto::hive::HomeFiles {
        home: "/Users/alex/Library/Application Support/Halterio/hive/hive-checkout".into(),
        files: vec![file(
            "NOTES.md",
            "# Checkout: notes\n\nThe new checkout: cart, totals, payment and the confirmation page.\n",
            4,
        )],
    };
    shell.fixture_hive_overview(CHECKOUT.into(), files, None, cx);
    match what {
        "outcome-review" | "outcome-review-long" | "outcome-goal" => {
            shell.fixture_open_outcome_panel(CHECKOUT, window, cx);
        }
        "needs-open" => shell.fixture_unfold_put_off(Some(CHECKOUT.into()), cx),
        "needs-later" => {
            let at = std::env::var("HALTERIO_SIDEBAR_HIVE_MENU_AT").ok().and_then(|at| {
                let (x, y) = at.split_once(',')?;
                Some((x.parse().ok()?, y.parse().ok()?))
            });
            let (x, y) = at.unwrap_or((1000.0, 420.0));
            shell.fixture_open_later(CHECKOUT.into(), FLAKE.into(), point(px(x), px(y)), cx);
        }
        _ => {}
    }
}
