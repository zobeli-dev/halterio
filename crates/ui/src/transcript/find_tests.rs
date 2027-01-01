use super::*;
use crate::markdown::parser::parse_full;
use crate::state::AppState;
use gpui::Focusable as _;
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::ToolCall;

fn parse(_: &str, text: &str) -> Arc<crate::markdown::parser::BlockTree> {
    Arc::new(parse_full(text))
}

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 0,
        device_id: "dev".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn exec(id: &str, command: &str, output: &str) -> MessagePart {
    MessagePart::Tool {
        id: id.into(),
        call: ToolCall::Exec {
            command: command.into(),
        },
        is_error: false,
        resolved: true,
        output: Some(output.into()),
        diff: None,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        diff_stats: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
    }
}

fn rows_of(entries: &[SessionMessageEntry]) -> Vec<Row> {
    entries
        .iter()
        .flat_map(|entry| super::super::rows_for_entry(entry, false, false, &mut parse))
        .collect()
}

fn index_of(rows: &[Row]) -> FindIndex {
    let mut index = FindIndex::default();
    index.rebuild(rows.iter().map(|row| IndexInput {
        row,
        details: Vec::new(),
        detail_key: 0,
        compact_mode: false,
    }));
    index
}

/// A long session: `turns` user prompts, each answered with prose, a code
/// block, a table, and a tool group.
fn long_session(turns: usize) -> Vec<SessionMessageEntry> {
    let mut entries = Vec::with_capacity(turns * 2);
    for turn in 0..turns {
        entries.push(entry(
            &format!("u{turn}"),
            MessageRole::User,
            vec![text(
                "t",
                &format!("Turn {turn}: please look at the flaky login test again."),
            )],
        ));
        entries.push(entry(
            &format!("a{turn}"),
            MessageRole::Assistant,
            vec![
                exec(
                    "k",
                    &format!("cargo test -p auth login_{turn}"),
                    &"running 12 tests\ntest login::signs_in ... ok\n".repeat(3),
                ),
                text(
                    "p",
                    &format!(
                        "The test asserted before the session cookie was written (turn {turn}).\n\n\
                         ```rust\nlet cookie = jar.get(\"session\");\nassert!(cookie.is_some());\n```\n\n\
                         | step | result |\n| --- | --- |\n| sign in | ok |\n| cookie | missing |\n\n\
                         - waits for the cookie now\n- 50 runs pass\n\n{}",
                        "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(20)
                    ),
                ),
            ],
        ));
    }
    entries
}

// ---- matching ----

#[test]
fn matching_ignores_case_and_keeps_original_offsets() {
    assert_eq!(
        match_ranges("Cookie cookie COOKIE", "cookie"),
        vec![0..6, 7..13, 14..20]
    );
    assert_eq!(
        match_ranges("aaaa", "aa"),
        vec![0..2, 2..4],
        "non-overlapping"
    );
    assert!(match_ranges("anything", "").is_empty());
    // Non-ASCII: offsets are in the original text's bytes.
    let text = "Größe ÄNDERN, ändern";
    let ranges = match_ranges(text, &fold("Ändern"));
    assert_eq!(ranges.len(), 2);
    assert_eq!(&text[ranges[0].clone()], "ÄNDERN");
    assert_eq!(&text[ranges[1].clone()], "ändern");
    // A character whose lowercase is longer ('İ' → "i̇") still maps back
    // onto whole characters.
    let text = "İstanbul";
    for range in match_ranges(text, &fold("İs")) {
        assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
        assert_eq!(&text[range], "İs");
    }
    // The fold agrees with the matcher on counts.
    let folded = fold("ΣΑΣ σας");
    assert_eq!(
        count_in(&folded, &fold("σ")),
        match_ranges("ΣΑΣ σας", &fold("σ")).len()
    );
}

#[test]
fn pasted_line_breaks_become_spaces() {
    assert_eq!(needle("Session\nCookie"), "session cookie");
}

#[test]
fn a_scope_owns_its_rows_keys_only() {
    let row = Scope::Row("a1#p.1".into());
    assert!(row.owns("a1#p.1:0"));
    assert!(row.owns("a1#p.1:u"));
    assert!(row.owns("a1#p.1-code0-line3"));
    assert!(!row.owns("a1#p.10:0"), "a longer row id is another row");
    assert!(!row.owns("a1#p.1#d0-out-0"));
    let chip = Scope::Prefix("a1#g0#d2-out-".into());
    assert!(chip.owns("a1#g0#d2-out-14"));
    assert!(!chip.owns("a1#g0#d2-call-0"));
    assert!(!chip.owns("a1#g0#d21-out-0"));
}

// ---- index ----

#[test]
fn the_index_reads_every_block_kind_in_render_order() {
    let entries = vec![
        entry(
            "u",
            MessageRole::User,
            vec![text("t", "Where is the Cookie set?")],
        ),
        entry(
            "a",
            MessageRole::Assistant,
            vec![text(
                "p",
                "In **session.rs**.\n\n> quoted cookie\n\n- one cookie\n- two\n\n\
                 | h | cookie |\n| - | - |\n| cookie | x |\n\n```rust\nlet cookie = 1;\n```",
            )],
        ),
    ];
    let rows = rows_of(&entries);
    let index = index_of(&rows);
    let all: Vec<(&str, &str)> = index
        .rows
        .iter()
        .flat_map(|row| {
            row.segments
                .iter()
                .map(move |seg| (row.id.as_ref(), seg.text.as_ref()))
        })
        .collect();
    assert!(
        all.iter()
            .any(|(_, t)| t.contains("Where is the Cookie set?"))
    );
    assert!(
        all.iter().any(|(_, t)| t.contains("In session.rs.")),
        "{all:?}"
    );
    assert!(all.iter().any(|(_, t)| *t == "quoted cookie\n"));
    assert!(all.iter().any(|(_, t)| *t == "one cookie\ntwo\n"));
    assert!(
        all.iter().any(|(_, t)| *t == "h\ncookie\ncookie\nx\n"),
        "{all:?}"
    );
    assert!(all.iter().any(|(_, t)| t.contains("let cookie = 1;")));
    let results = search(&index, &needle("cookie"));
    assert_eq!(results.total, 6);
    // Transcript order, numbered within each segment.
    let rows: Vec<u32> = results.matches.iter().map(|m| m.row).collect();
    let mut sorted = rows.clone();
    sorted.sort();
    assert_eq!(rows, sorted);
    let table = results
        .matches
        .iter()
        .filter(|m| index.segment(**m).unwrap().1.text.starts_with("h\n"))
        .map(|m| m.nth)
        .collect::<Vec<_>>();
    assert_eq!(table, vec![0, 1]);
}

#[test]
fn tool_chips_index_their_invocation_and_output_under_their_line_keys() {
    let entries = vec![entry(
        "a",
        MessageRole::Assistant,
        vec![
            exec(
                "k1",
                "cargo test -p auth",
                "test login::signs_in ... FAILED",
            ),
            exec("k2", "git status", "nothing to commit"),
        ],
    )];
    let rows = rows_of(&entries);
    let group = rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::ToolGroup { .. }))
        .expect("a tool group row");
    let segments = row_segments(&IndexInput {
        row: group,
        details: Vec::new(),
        detail_key: 0,
        compact_mode: false,
    });
    let failed = segments
        .iter()
        .find(|seg| seg.text.contains("FAILED"))
        .expect("the output is indexed");
    assert_eq!(
        failed.scope,
        Scope::Prefix(format!("{}#d0-out-", group.id).into())
    );
    assert_eq!(failed.reveal.group.as_ref(), Some(&group.id));
    assert_eq!(
        failed.reveal.detail.as_deref(),
        Some(format!("{}#d0", group.id).as_str())
    );
    assert!(
        segments.iter().any(|seg| seg.text.contains("git status")
            && seg.scope == Scope::Prefix(format!("{}#d1-call-", group.id).into())),
        "{segments:?}"
    );
}

#[test]
fn unchanged_rows_keep_their_indexed_segments() {
    let entries = long_session(20);
    let rows = rows_of(&entries);
    let mut index = index_of(&rows);
    let first = index.rows[0].segments.clone();
    let mut changed = rows.clone();
    changed[0].version ^= 1;
    if let RowKind::User { text, .. } = &mut changed[0].kind {
        *text = "Brand new prompt".into();
    }
    let second_before = index.rows[1].segments.clone();
    index.rebuild(changed.iter().map(|row| IndexInput {
        row,
        details: Vec::new(),
        detail_key: 0,
        compact_mode: false,
    }));
    assert!(!Arc::ptr_eq(&first, &index.rows[0].segments));
    assert_eq!(&*index.rows[0].segments[0].text, "Brand new prompt");
    assert!(Arc::ptr_eq(&second_before, &index.rows[1].segments));
}

// ---- search and navigation ----

#[test]
fn search_counts_past_the_cap() {
    let entries = vec![entry(
        "a",
        MessageRole::Assistant,
        vec![text("p", &"ab ".repeat(MATCH_CAP + 500))],
    )];
    let rows = rows_of(&entries);
    let index = index_of(&rows);
    let results = search(&index, "ab");
    assert_eq!(results.matches.len(), MATCH_CAP);
    assert_eq!(results.total, MATCH_CAP + 500);
    assert_eq!(count_label(Some(0), &results, false), "1 of 10,000+");
}

#[test]
fn labels_and_steps() {
    let results = FindResults {
        matches: vec![
            FindMatch {
                row: 0,
                segment: 0,
                nth: 0,
            };
            3
        ],
        total: 3,
    };
    assert_eq!(count_label(Some(1), &results, false), "2 of 3");
    assert_eq!(
        count_label(None, &FindResults::default(), false),
        "No results"
    );
    assert_eq!(count_label(None, &FindResults::default(), true), "");
    assert_eq!(group_thousands(1234567), "1,234,567");
    assert_eq!(step(Some(2), 3, true), Some(0));
    assert_eq!(step(Some(0), 3, false), Some(2));
    assert_eq!(step(None, 3, false), Some(2));
    assert_eq!(step(None, 0, true), None);
    let matches: Vec<FindMatch> = [1, 4, 9]
        .into_iter()
        .map(|row| FindMatch {
            row,
            segment: 0,
            nth: 0,
        })
        .collect();
    assert_eq!(first_from(&matches, 5), Some(2));
    assert_eq!(first_from(&matches, 10), Some(0), "wraps to the first");
}

#[test]
fn reveal_places_out_of_band_matches_a_third_down() {
    let band = Bounds::new(point(px(0.), px(100.)), gpui::size(px(800.), px(600.)));
    let inside = Bounds::new(point(px(10.), px(300.)), gpui::size(px(40.), px(20.)));
    assert_eq!(reveal_delta(inside, band), None);
    let below = Bounds::new(point(px(10.), px(2000.)), gpui::size(px(40.), px(20.)));
    assert_eq!(reveal_delta(below, band), Some(2000.0 - 300.0));
    let above = Bounds::new(point(px(10.), px(-500.)), gpui::size(px(40.), px(20.)));
    assert_eq!(reveal_delta(above, band), Some(-500.0 - 300.0));
}

#[test]
fn clipped_user_matches_open_the_bubble() {
    let text = "line\n".repeat(10);
    assert!(!user_match_clipped(&text, 0));
    assert!(user_match_clipped(&text, text.len() - 3));
    assert!(user_match_clipped(&"x".repeat(1000), 600));
}

/// Index and keystroke timings on a long transcript. Prints the numbers and
/// fails only far above them (debug builds on CI are slow).
#[test]
fn typing_stays_fast_on_a_long_transcript() {
    let entries = long_session(2_000);
    let rows = rows_of(&entries);
    let bytes: usize = entries
        .iter()
        .flat_map(|entry| entry.parts.iter())
        .map(|part| match part {
            MessagePart::Text { text, .. } => text.len(),
            MessagePart::Tool { output, .. } => output.as_ref().map_or(0, String::len),
            _ => 0,
        })
        .sum();
    let started = Instant::now();
    let mut index = index_of(&rows);
    let cold = started.elapsed();
    let started = Instant::now();
    index.rebuild(rows.iter().map(|row| IndexInput {
        row,
        details: Vec::new(),
        detail_key: 0,
        compact_mode: false,
    }));
    let warm = started.elapsed();
    let mut worst = Duration::ZERO;
    let mut last = FindResults::default();
    let query = "session cookie";
    for end in 1..=query.len() {
        let started = Instant::now();
        last = search(&index, &needle(&query[..end]));
        worst = worst.max(started.elapsed());
    }
    eprintln!(
        "find: {} rows, {:.1} MB of text; index {cold:?} cold, {warm:?} warm; \
         worst keystroke {worst:?}; {} matches for {query:?}",
        rows.len(),
        bytes as f64 / 1e6,
        last.total
    );
    assert_eq!(last.total, 2_000);
    assert!(
        worst < Duration::from_millis(250),
        "keystroke took {worst:?}"
    );
    assert!(
        warm < Duration::from_millis(250),
        "warm re-index took {warm:?}"
    );
}

// ---- on a window ----

fn with_window(test: impl FnOnce(Entity<Transcript>, gpui::AnyWindowHandle, &mut App) + 'static) {
    let run = move |cx: &mut App| {
        cx.set_global(Theme::dark());
        crate::composer::init(cx, Default::default());
        let state = cx.new(|_| AppState::new());
        let mut transcript = None;
        let window = cx
            .open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                        gpui::Point::default(),
                        gpui::size(px(1000.0), px(800.0)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let entity = cx.new(|cx| Transcript::new(state, cx));
                    transcript = Some(entity.clone());
                    entity
                },
            )
            .unwrap();
        test(transcript.unwrap(), window.into(), cx);
    };
    // macOS requires the native application on the process main thread.
    // libtest runs each test on a worker, even with one test thread.
    #[cfg(target_os = "macos")]
    {
        let cx = gpui::TestAppContext::single();
        cx.update(run);
        cx.quit();
    }
    #[cfg(not(target_os = "macos"))]
    gpui_platform::headless().run(move |cx| {
        run(cx);
        cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
    });
}

fn feed(this: &mut Transcript, entries: Vec<SessionMessageEntry>, cx: &mut Context<Transcript>) {
    this.state.update(cx, |state, _| {
        state.selected_chat = Some("chat".into());
        state.transcript_replayed = true;
        state.transcript = entries;
        state.transcript_revision += 1;
    });
    this.sync(cx);
}

/// Draw a frame, then run what the frame scheduled for the next one.
fn frames(window: gpui::AnyWindowHandle, count: usize, cx: &mut App) {
    for _ in 0..count {
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
    }
}

fn open_with(
    transcript: &Entity<Transcript>,
    window: gpui::AnyWindowHandle,
    query: &str,
    cx: &mut App,
) {
    cx.update_window(window, |_, window, cx| {
        transcript.update(cx, |this, cx| this.open_find(window, cx));
    })
    .unwrap();
    transcript.update(cx, |this, cx| this.set_find_query(query, cx));
    frames(window, 1, cx);
    // Headless windows don't run next-frame callbacks: focus the bar the way
    // `open_find`'s callback does.
    cx.update_window(window, |_, window, cx| {
        let input = transcript.read(cx).find.as_ref().unwrap().input.clone();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    })
    .unwrap();
}

fn active_row(transcript: &Entity<Transcript>, cx: &App) -> Option<SharedString> {
    let this = transcript.read(cx);
    let find = this.find.as_ref()?;
    let found = find.results.matches.get(find.active?)?;
    Some(find.index.segment(*found)?.0.id.clone())
}

#[test]
fn finds_rows_that_were_never_laid_out_and_scrolls_them_into_view() {
    with_window(|transcript, window, cx| {
        let mut entries = long_session(200);
        // One needle, far above the bottom the chat opens at.
        entries[6] = entry(
            "needle",
            MessageRole::Assistant,
            vec![text("p", "The zanzibar flag is only set in turn three.")],
        );
        transcript.update(cx, |this, cx| {
            this.rail_enabled = false;
            feed(this, entries, cx);
        });
        frames(window, 2, cx);
        let ix = transcript
            .read(cx)
            .rows
            .iter()
            .position(|row| row.entry_id.as_ref() == "needle")
            .unwrap();
        assert!(
            transcript.read(cx).list.bounds_for_item(ix).is_none(),
            "the needle's row starts off screen"
        );
        open_with(&transcript, window, "ZANZIBAR", cx);
        frames(window, 4, cx);
        let this = transcript.read(cx);
        let find = this.find.as_ref().unwrap();
        assert_eq!(find.results.total, 1);
        assert_eq!(count_label(find.active, &find.results, false), "1 of 1");
        let bounds = this
            .list
            .bounds_for_item(ix)
            .expect("revealed row is laid out");
        let viewport = this.list.viewport_bounds();
        assert!(
            bounds.origin.y < viewport.origin.y + viewport.size.height
                && bounds.origin.y + bounds.size.height > viewport.origin.y,
            "row {bounds:?} inside {viewport:?}"
        );
        assert!(!this.pinned, "navigation releases the bottom pin");
    });
}

#[test]
fn next_and_previous_wrap_and_keep_transcript_order() {
    with_window(|transcript, window, cx| {
        transcript.update(cx, |this, cx| {
            this.rail_enabled = false;
            feed(this, long_session(30), cx);
        });
        frames(window, 1, cx);
        open_with(&transcript, window, "flaky login", cx);
        frames(window, 2, cx);
        let total = transcript.read(cx).find.as_ref().unwrap().results.total;
        assert_eq!(total, 30);
        let mut seen = Vec::new();
        for _ in 0..total {
            transcript.update(cx, |this, cx| this.find_step(true, cx));
            frames(window, 1, cx);
            seen.push(transcript.read(cx).find.as_ref().unwrap().active.unwrap());
        }
        // Forward through every match once, wrapping.
        let mut sorted = seen.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), total);
        let before = transcript.read(cx).find.as_ref().unwrap().active.unwrap();
        transcript.update(cx, |this, cx| this.find_step(false, cx));
        let after = transcript.read(cx).find.as_ref().unwrap().active.unwrap();
        assert_eq!(after, (before + total - 1) % total);
    });
}

#[test]
fn a_match_in_a_collapsed_tool_call_opens_it() {
    with_window(|transcript, window, cx| {
        let entries = vec![
            entry("u", MessageRole::User, vec![text("t", "Run the tests.")]),
            entry(
                "a",
                MessageRole::Assistant,
                vec![
                    exec("k1", "cargo build", "Finished dev profile"),
                    exec(
                        "k2",
                        "cargo test",
                        "test login::signs_in ... FAILED\nquokka",
                    ),
                    text("p", "One test failed."),
                ],
            ),
        ];
        transcript.update(cx, |this, cx| {
            this.rail_enabled = false;
            feed(this, entries, cx);
        });
        frames(window, 1, cx);
        let group = transcript
            .read(cx)
            .rows
            .iter()
            .find(|row| matches!(row.kind, RowKind::ToolGroup { .. }))
            .unwrap()
            .id
            .clone();
        assert_ne!(
            transcript
                .read(cx)
                .folds
                .get(&group)
                .and_then(|fold| fold.open),
            Some(true)
        );
        open_with(&transcript, window, "quokka", cx);
        frames(window, 2, cx);
        let this = transcript.read(cx);
        assert_eq!(this.folds[&group].open, Some(true), "the group opened");
        let chip: SharedString = format!("{group}#d1").into();
        assert_eq!(this.tool_details[&chip].open, Some(true), "the chip opened");
        assert_eq!(active_row(&transcript, cx), Some(group));
    });
}

#[test]
fn enter_steps_and_escape_closes_from_the_bar() {
    with_window(|transcript, window, cx| {
        transcript.update(cx, |this, cx| {
            this.rail_enabled = false;
            feed(this, long_session(5), cx);
        });
        frames(window, 1, cx);
        open_with(&transcript, window, "cookie", cx);
        frames(window, 2, cx);
        let start = transcript.read(cx).find.as_ref().unwrap().active.unwrap();
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        })
        .unwrap();
        let total = transcript
            .read(cx)
            .find
            .as_ref()
            .unwrap()
            .results
            .matches
            .len();
        assert_eq!(
            transcript.read(cx).find.as_ref().unwrap().active,
            Some((start + 1) % total)
        );
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("shift-enter").unwrap(), cx);
        })
        .unwrap();
        assert_eq!(
            transcript.read(cx).find.as_ref().unwrap().active,
            Some(start)
        );
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        })
        .unwrap();
        assert!(!transcript.read(cx).find_is_open());
    });
}

#[test]
fn streamed_rows_reindex_and_keep_the_active_match() {
    with_window(|transcript, window, cx| {
        let mut entries = long_session(3);
        transcript.update(cx, |this, cx| {
            this.rail_enabled = false;
            feed(this, entries.clone(), cx);
        });
        frames(window, 1, cx);
        open_with(&transcript, window, "flaky", cx);
        transcript.update(cx, |this, cx| this.find_step(true, cx));
        frames(window, 1, cx);
        let before = active_row(&transcript, cx);
        entries.push(entry(
            "late",
            MessageRole::Assistant,
            vec![text("p", "Another flaky run.")],
        ));
        transcript.update(cx, |this, cx| feed(this, entries, cx));
        frames(window, 1, cx);
        let this = transcript.read(cx);
        assert_eq!(this.find.as_ref().unwrap().results.total, 4);
        assert_eq!(active_row(&transcript, cx), before);
    });
}
