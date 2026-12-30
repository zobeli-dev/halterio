use super::super::panel_interaction_tests::{change, setup};
use super::*;
use gpui::{TestAppContext, VisualTestContext};

fn pairs(url: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

#[test]
fn an_issue_fills_in_the_bug_report_form() {
    let report = handoff(
        Destination::Issue,
        "The terminal & pane go blank #1\nC++ build, 100% of the time ",
        MAX_LINK,
    );
    assert_eq!(report.clipboard, None);
    assert!(report.url.starts_with(NEW_ISSUE), "{}", report.url);
    let pairs = pairs(&report.url);
    assert_eq!(pairs["title"], "The terminal & pane go blank #1");
    assert_eq!(
        pairs["what"],
        "The terminal & pane go blank #1\nC++ build, 100% of the time"
    );
    assert_eq!(pairs["version"], version_line());

    // Every parameter is a field of the form this repository serves.
    let form = include_str!("../../../../.github/ISSUE_TEMPLATE/bug_report.yml");
    assert_eq!(pairs["template"], "bug_report.yml");
    for field in pairs.keys().filter(|key| !["template", "title"].contains(&key.as_str())) {
        assert!(form.contains(&format!("id: {field}")), "{field}");
    }
    assert!(form.contains(pairs["system"].as_str()));
}

#[test]
fn an_email_goes_to_support_with_plain_spaces_and_line_breaks() {
    let report = handoff(Destination::Email, "Blank pane\nC++ too", MAX_LINK);
    assert!(
        report
            .url
            .starts_with("mailto:support@halterio.com?subject=Blank%20pane&body="),
        "{}",
        report.url
    );
    assert!(!report.url.contains('+'), "{}", report.url);
    assert!(report.url.contains("Blank%20pane%0D%0AC%2B%2B%20too"));
    assert!(pairs(&report.url)["body"].ends_with(&format!("Halterio {}", version_line())));
}

#[test]
fn a_report_too_long_for_a_link_goes_through_the_clipboard() {
    // Three bytes a character: far longer in the link than on screen.
    let text = "画面が消える".repeat(500);
    for destination in Destination::ALL {
        let report = handoff(destination, &text, 2_000);
        assert!(report.url.len() <= 2_000, "{}", report.url.len());
        assert!(report.clipboard.unwrap().starts_with(&text));
        let pairs = pairs(&report.url);
        assert!(!pairs.contains_key("what") && !pairs.contains_key("body"));
    }
}

#[test]
fn the_title_is_the_first_line_cut_at_a_word() {
    assert_eq!(title_of("\n  Blank pane \nmore"), "Blank pane");
    let long = title_of(&"word ".repeat(40));
    assert!(long.ends_with("word…"), "{long}");
    assert!(long.chars().count() <= TITLE_CHARS + 1);
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear());
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, gpui::Modifiers::default());
    draw(cx);
}

fn write(shell: &Entity<Shell>, text: &str, cx: &mut VisualTestContext) {
    let input = shell.read_with(cx, |shell, _| {
        shell.report_problem.as_ref().unwrap().input.clone()
    });
    input.update(cx, |input, cx| input.set_text(text, cx));
    draw(cx);
}

#[gpui::test]
fn the_report_goes_where_the_person_picks(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, window, cx| shell.open_report_problem(window, cx));
    draw(cx);

    // The field has the keyboard, not the composer behind the dialog.
    let input = shell.read_with(cx, |shell, _| {
        shell.report_problem.as_ref().unwrap().input.clone()
    });
    cx.update(|window, cx| assert!(input.focus_handle(cx).is_focused(window)));

    // Nothing written, nothing opened.
    click("report-problem-submit", cx);
    assert_eq!(cx.opened_url(), None);

    write(&shell, "The pane goes blank", cx);
    click("report-problem-submit", cx);
    assert!(cx.opened_url().unwrap().starts_with(NEW_ISSUE));

    click("report-problem-email", cx);
    click("report-problem-submit", cx);
    assert!(cx.opened_url().unwrap().starts_with("mailto:support@halterio.com?"));

    // Handed over: closing forgets it.
    click("report-problem-close", cx);
    shell.read_with(cx, |shell, _| assert!(shell.report_problem.is_none()));
}

#[gpui::test]
fn enter_writes_a_line_and_escape_keeps_the_text(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    cx.update(|_, cx| crate::composer::init(cx, Default::default()));
    // From Settings → About, as its button does.
    change(&shell, cx, |shell, _, _| {
        shell.route = Route::Settings(SettingsSection::About)
    });
    draw(cx);
    click("report-problem", cx);
    write(&shell, "The pane goes blank", cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    let text = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let report = shell.report_problem.as_ref().unwrap();
            report.input.read(cx).text().to_owned()
        })
    };
    assert_eq!(text(&shell, cx), "The pane goes blank\n");
    assert_eq!(cx.opened_url(), None);

    cx.simulate_keystrokes("escape");
    draw(cx);
    shell.read_with(cx, |shell, _| assert!(!shell.report_problem_open()));
    change(&shell, cx, |shell, window, cx| shell.open_report_problem(window, cx));
    assert_eq!(text(&shell, cx), "The pane goes blank\n");
}

#[gpui::test]
fn logs_go_only_with_an_email(cx: &mut TestAppContext) {
    let (dir, shell, cx) = setup(cx);
    std::fs::create_dir(dir.path().join("logs")).unwrap();
    std::fs::write(dir.path().join("logs/halterio-engine.log"), "it broke\n").unwrap();
    let file = dir.path().join("reports").join(REPORT_FILE);
    change(&shell, cx, |shell, window, cx| shell.open_report_problem(window, cx));
    draw(cx);
    write(&shell, "The pane goes blank", cx);
    assert!(cx.debug_bounds("report-problem-logs").is_none());

    // Off until asked for.
    click("report-problem-email", cx);
    click("report-problem-submit", cx);
    assert!(!file.exists());

    click("report-problem-logs", cx);
    click("report-problem-submit", cx);
    assert!(std::fs::read_to_string(&file).unwrap().contains("it broke"));
    assert!(cx.opened_url().unwrap().starts_with("mailto:"));
    shell.read_with(cx, |shell, _| {
        let opened = shell.report_problem.as_ref().unwrap().opened.clone();
        assert!(opened.unwrap().contains(REPORT_FILE));
    });

    // Back to a public issue: no switch, and no logs although it was on.
    std::fs::remove_file(&file).unwrap();
    click("report-problem-issue", cx);
    assert!(cx.debug_bounds("report-problem-logs").is_none());
    click("report-problem-submit", cx);
    assert!(cx.opened_url().unwrap().starts_with(NEW_ISSUE));
    assert!(!file.exists());

    // Logs that can't be written: the reason, and no email yet.
    std::fs::remove_dir(dir.path().join("reports")).unwrap();
    std::fs::write(dir.path().join("reports"), "in the way").unwrap();
    click("report-problem-email", cx);
    click("report-problem-submit", cx);
    assert!(cx.opened_url().unwrap().starts_with(NEW_ISSUE));
    shell.read_with(cx, |shell, _| {
        assert!(shell.report_problem.as_ref().unwrap().error.is_some());
    });
}
