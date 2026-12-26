//! Comment mode on a real WebKit page (macOS): pick, the comment box, a real
//! click that doesn't reach the page, staging on the chat's composer, and
//! the mode surviving a navigation. Loopback page only.
use super::*;
use gpui::{Entity, PlatformInput, WindowHandle};

const CHAT: &str = "browser-fixture";

async fn wait(
    cx: &mut AsyncApp,
    seconds: u64,
    what: &str,
    mut done: impl FnMut(&mut AsyncApp) -> bool,
) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
    while !done(cx) {
        anyhow::ensure!(std::time::Instant::now() < deadline, "{what}");
        pause(cx, 50).await;
    }
    Ok(())
}

async fn shot(
    window: WindowHandle<shell::Shell>,
    output: &std::path::Path,
    name: &str,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    window.update(cx, |_, w, _| w.on_next_frame(|window, _| window.refresh()))?;
    pause(cx, 300).await;
    capture(output, name)
}

fn open_box(
    page: &Entity<browser::BrowserSurface>,
    cx: &mut AsyncApp,
) -> Option<(String, gpui::Bounds<gpui::Pixels>)> {
    page.read_with(cx, |b, _| b.fixture_comment_box())
}

pub(super) async fn exercise(
    window: WindowHandle<shell::Shell>,
    state: Entity<state::AppState>,
    origin: &str,
    output: &std::path::Path,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let (_, page) = window.update(cx, |shell, w, cx| shell.fixture_open_browser(None, w, cx))?;
    window.update(cx, |_, w, cx| {
        page.update(cx, |b, cx| b.navigate(origin, w, cx))
    })?;
    wait(cx, 25, "page did not load", |cx| {
        page.read_with(cx, |b, _| {
            b.page.title == "Fieldnotes" && !b.page.loading && b.fixture_native_visible()
        })
    })
    .await?;
    pause(cx, 400).await;
    page.update(cx, |b, cx| b.set_commenting(true, cx));
    pause(cx, 200).await;

    // A pick opens the box on the element, cited by address, selector, text.
    page.read_with(cx, |b, _| b.fixture_annotate_pick("#details"));
    wait(cx, 5, "pick did not open a comment box", |cx| {
        open_box(&page, cx).is_some()
    })
    .await?;
    let (location, target) = open_box(&page, cx).unwrap();
    anyhow::ensure!(
        location == format!("{origin}/ › #details “Explore the workspace →”"),
        "unexpected location {location:?}"
    );
    shot(window, output, "browser-comment-box", cx).await?;

    // Escape in the box cancels it. Not through the root view: dispatching
    // can draw, which needs the shell.
    gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
        w.dispatch_event(
            PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("escape").unwrap(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
    })?;
    wait(cx, 3, "Escape did not close the box", |cx| {
        open_box(&page, cx).is_none()
    })
    .await?;
    anyhow::ensure!(
        page.read_with(cx, |b, _| b.commenting()),
        "Escape in the box left the mode"
    );

    // A real (trusted) click on the link picks it and doesn't follow it.
    let center = target.center();
    let (x, y) = (
        f64::from(f32::from(center.x)),
        f64::from(f32::from(center.y)),
    );
    pause(cx, 300).await;
    page.read_with(cx, |b, _| {
        b.fixture_click(
            f64::from(f32::from(center.x)),
            f64::from(f32::from(center.y)),
        )
    });
    wait(cx, 5, "a real click did not open a comment box", |cx| {
        open_box(&page, cx).is_some()
    })
    .await?;
    pause(cx, 400).await;
    anyhow::ensure!(
        page.read_with(cx, |b, _| b.page.title == "Fieldnotes"),
        "the click reached the page"
    );
    anyhow::ensure!(
        open_box(&page, cx).unwrap().0 == location,
        "real click picked something else"
    );
    page.update(cx, |b, cx| {
        b.fixture_comment("Make this the primary call to action", false, cx)
    });
    pause(cx, 100).await;
    shot(window, output, "browser-comment-typing", cx).await?;

    // Written text stays when another element is clicked.
    page.read_with(cx, |b, _| b.fixture_annotate_pick("h1"));
    pause(cx, 400).await;
    anyhow::ensure!(
        open_box(&page, cx).unwrap().0 == location,
        "a pick replaced a written comment"
    );
    page.update(cx, |b, cx| {
        b.fixture_comment("Make this the primary call to action", true, cx)
    });
    pause(cx, 200).await;
    anyhow::ensure!(
        open_box(&page, cx).is_none(),
        "staging did not close the box"
    );

    page.read_with(cx, |b, _| {
        b.fixture_annotate_pick("article:nth-of-type(2) h2")
    });
    wait(cx, 5, "second pick did not open a box", |cx| {
        open_box(&page, cx).is_some()
    })
    .await?;
    page.update(cx, |b, cx| {
        b.fixture_comment("Use the same weight as the first card", true, cx)
    });
    pause(cx, 200).await;
    let staged = state.read_with(cx, |s, _| s.review_comments(CHAT).to_vec());
    anyhow::ensure!(
        staged.len() == 2 && staged.iter().all(|c| c.is_page()),
        "not staged: {staged:?}"
    );
    anyhow::ensure!(
        staged[1].location()
            == format!("{origin}/ › article:nth-of-type(2) > h2 “Find your next step.”"),
        "second location {:?}",
        staged[1].location()
    );
    let prompt = comments::with_comments("Polish the landing page", &staged);
    anyhow::ensure!(
        prompt.contains(comments::PAGE_COMMENT_BLOCK_HEADER),
        "{prompt}"
    );
    // A loopback page also sends the element's context (IM47).
    let context = staged[0]
        .page_context()
        .ok_or_else(|| anyhow::anyhow!("a loopback pick sent no context"))?;
    anyhow::ensure!(
        context.html.starts_with("<a class=\"button\" id=\"details\" href=\"/two\">")
            && context.styles.contains("display: ")
            && prompt.contains(comments::PAGE_CONTEXT_MARKER),
        "unexpected context {context:?}"
    );
    shot(window, output, "browser-comment-staged", cx).await?;

    // The mode follows the tab across a navigation: the new document picks too.
    page.read_with(cx, |b, _| b.fixture_eval("location.href = '/two'"));
    wait(cx, 15, "navigation failed", |cx| {
        page.read_with(cx, |b, _| b.page.title == "Details" && !b.page.loading)
    })
    .await?;
    pause(cx, 300).await;
    page.read_with(cx, |b, _| b.fixture_annotate_pick("h1"));
    wait(cx, 5, "the mode was lost on the new document", |cx| {
        open_box(&page, cx).is_some()
    })
    .await?;
    shot(window, output, "browser-comment-after-navigation", cx).await?;

    // Off: clicks reach the page again.
    page.update(cx, |b, cx| b.set_commenting(false, cx));
    anyhow::ensure!(
        open_box(&page, cx).is_none(),
        "leaving the mode kept the box"
    );
    pause(cx, 200).await;
    page.read_with(cx, |b, _| {
        b.fixture_eval("document.querySelector('a').click()")
    });
    wait(
        cx,
        15,
        "the page did not navigate with the mode off",
        |cx| page.read_with(cx, |b, _| b.page.title == "Fieldnotes"),
    )
    .await?;

    std::fs::write(
        output.join("annotations-result.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "status": "pass",
            "staged": staged.iter().map(|c| c.location()).collect::<Vec<_>>(),
            "context": { "html": context.html, "styles": context.styles, "source": context.source },
        }))?,
    )?;
    Ok(())
}
