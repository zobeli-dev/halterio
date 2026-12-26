//! The reference customizations. `examples/checkout-status`: its manifest
//! passes, its window code draws a chip from its service's answer, and its
//! service reads a real git checkout through the guard.

use std::rc::Rc;

use halterio_customize::service::{ServiceHost, ServiceVm, Store};
use halterio_customize::window::WindowRuntime;
use halterio_customize::{Capability, Manifest, Slot, guard};
use halterio_visual::NodeKind;
use serde_json::{Value as Json, json};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/checkout-status");

fn read(file: &str) -> String {
    std::fs::read_to_string(format!("{DIR}/{file}")).unwrap()
}

/// What the engine's host does for a service allowed to run `commands`.
struct Guarded(Vec<String>);

impl ServiceHost for Guarded {
    fn run(&self, asked: Json) -> Result<Json, String> {
        guard::commands::run(&asked, &self.0)
    }
    fn fetch(&self, _: Json) -> Result<Json, String> {
        Err("not allowed".into())
    }
}

fn texts(node: &halterio_visual::Node) -> Vec<String> {
    let mut out = Vec::new();
    if let NodeKind::Text(text) = &node.kind {
        out.push(text.spans.iter().map(|s| s.text.as_str()).collect());
    }
    for child in halterio_visual::children(node) {
        out.extend(texts(child));
    }
    out
}

#[test]
fn the_manifest_asks_for_git_only() {
    let checked = Manifest::parse(read("halterio-customization.json").as_bytes())
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(checked.manifest.id, "checkout-status");
    assert!(checked.capabilities.needs_approval());
    assert_eq!(checked.capabilities.granted, vec![Capability::Service, Capability::Commands]);
    assert_eq!(checked.capabilities.commands, vec!["git"]);
}

#[test]
fn the_window_draws_the_services_answer() {
    let window = WindowRuntime::load("checkout-status", &read("init.luau")).unwrap();
    assert_eq!(window.placements_in(Slot::Composer), vec![0]);
    let ctx = json!({ "session": { "id": "c1", "cwd": "/work/app", "branch": "main" } });
    let mut view = window.view(0, &ctx).unwrap();
    assert_eq!(texts(&view.render().unwrap()), vec!["Reading git…"]);
    let calls = window.take_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].args, json!({ "cwd": "/work/app" }));
    window
        .answer(calls[0].id, Ok(json!({ "branch": "main", "ahead": 2, "behind": 0, "changed": 3 })))
        .unwrap();
    assert_eq!(texts(&view.render().unwrap()), vec!["main ↑2", "3 files changed"]);
    // No session (the new-session canvas): nothing.
    let mut none = window.view(0, &json!({ "session": null })).unwrap();
    assert!(halterio_customize::window::is_nothing(&none.render().unwrap()));
}

#[test]
fn the_service_reads_a_real_checkout() {
    let have_git = std::process::Command::new("git").arg("--version").output().is_ok();
    if !have_git {
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q", "-b", "trunk"]);
    std::fs::write(repo.path().join("a.txt"), "a").unwrap();
    std::fs::write(repo.path().join("b.txt"), "b").unwrap();
    let vm = ServiceVm::load(
        "checkout-status",
        &read("service.luau"),
        Rc::new(Guarded(vec!["git".into()])),
        Store::default(),
    )
    .unwrap();
    let status = vm
        .call("status", &json!({ "cwd": repo.path().display().to_string() }))
        .unwrap();
    assert_eq!(status["branch"], "trunk", "{status}");
    assert_eq!(status["changed"], 2, "{status}");
    let not_a_checkout = tempfile::tempdir().unwrap();
    assert!(vm
        .call("status", &json!({ "cwd": not_a_checkout.path().display().to_string() }))
        .is_err());
}

/// `examples/gmt-clock`: it only draws, so it asks for nothing, and it
/// draws a dial and the time on the new-session canvas, every second.
#[test]
fn the_gmt_clock_draws_on_the_canvas_without_asking() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/gmt-clock");
    let file = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
    let checked = Manifest::parse(file("halterio-customization.json").as_bytes())
        .unwrap()
        .check()
        .unwrap();
    assert!(!checked.with_code(&file("init.luau")).capabilities.needs_approval());

    let window = WindowRuntime::load("gmt-clock", &file("init.luau")).unwrap();
    assert_eq!(window.placements_in(Slot::NewSession), vec![0]);
    assert_eq!(window.timers(), vec![std::time::Duration::from_secs(1)]);
    let mut view = window.view(0, &json!({ "session": null, "project": null })).unwrap();
    let tree = view.render().unwrap();
    let texts = texts(&tree);
    assert_eq!(texts[0], "GMT / UTC");
    let clock = texts[1].as_bytes();
    assert!(clock.len() == 8 && clock[2] == b':' && clock[5] == b':', "{texts:?}");
    assert!(texts[3].starts_with("Here: "), "{texts:?}");
    let canvas = halterio_visual::children(&tree)
        .find_map(|n| match &n.kind {
            NodeKind::Canvas(c) => Some(c.draw),
            _ => None,
        })
        .expect("a dial");
    let drawn = view.draw_canvas(canvas, 150.0, 150.0, 0.0, None).unwrap();
    assert!(drawn.len() > 60, "60 ticks, three hands: {}", drawn.len());
}

/// `examples/own-rows`: the reference for drawing in place of Halterio's
/// own. Its code is what asks the person, it passes the check every load
/// runs, and it hands a compact row back.
#[test]
fn own_rows_replaces_rows_and_the_title_and_hands_compact_rows_back() {
    use halterio_customize::window::Side;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/own-rows");
    let checked = Manifest::parse(&std::fs::read(format!("{dir}/halterio-customization.json")).unwrap())
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(checked.api, 1);
    let source = std::fs::read_to_string(format!("{dir}/init.luau")).unwrap();
    assert_eq!(checked.with_code(&source).capabilities.granted, vec![Capability::Window]);
    let window = WindowRuntime::load("own-rows", &source).unwrap();
    window.self_check().unwrap();
    let placed: Vec<(Slot, Side)> = window.placements().iter().map(|p| (p.slot, p.side)).collect();
    assert_eq!(placed, vec![(Slot::SessionRow, Side::Replace), (Slot::SessionHeader, Side::Replace)]);
    assert_eq!(window.hidden().len(), 2);

    let session = json!({
        "id": "c1", "title": "Fix login", "status": "needs_you", "branch": "fix/login",
        "project": "app", "updated": 0,
    });
    let row = |compact: bool| json!({
        "session": session, "row": { "selected": true, "compact": compact, "height": 37 },
    });
    let mut full = window.view(0, &row(false)).unwrap();
    let lines = texts(&full.render().unwrap());
    assert_eq!(lines[0], "Fix login");
    assert!(lines[1].ends_with('d'), "{lines:?}");
    assert_eq!(lines[2], "fix/login  ·  app");
    let mut compact = window.view(0, &row(true)).unwrap();
    assert!(halterio_customize::window::is_nothing(&compact.render().unwrap()));
}
