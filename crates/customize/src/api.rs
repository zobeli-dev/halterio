//! The customization API, as a contract (docs/customizations.md, "Updates").
//!
//! A customization is written once, by an agent, and then has to keep
//! working as Halterio updates. So what it can depend on is this API and
//! nothing else of Halterio's: the manifest's fields, the slots and what
//! their `ctx` holds, the parts it can hide, the `halterio.*` and `ui.*`
//! functions, the glyphs and the colour tokens. A manifest says which API
//! it was written for (`"api": 1`).
//!
//! The rule that keeps updates safe: **within an API number, Halterio only
//! adds.** Nothing a customization could have used is renamed or removed.
//! [`describe`] reads the API off the code that implements it, and the
//! tests below hold it to `api/v1.json`, the API as first shipped:
//!
//! - everything in the snapshot must still be offered (a removal fails);
//! - the snapshot must list everything offered (an addition is recorded
//!   with `HALTERIO_UPDATE_API=1 cargo test -p halterio-customize api::`,
//!   which refuses to write a snapshot that lost anything);
//! - the customizations in `api/v1/`, written against API 1 and never
//!   edited since, must load and build.
//!
//! A change that can't be made by adding gets a new number: Halterio then
//! offers both, and a manifest that names 1 keeps the API it was written
//! for.

use mlua::{Table, Value};
use serde_json::{Value as Json, json};

use crate::slots::{Element, ROW_FIELDS, SESSION_FIELDS, Slot, sample_ctx};
use crate::{Capability, Manifest};

/// The newest API this Halterio offers.
pub const API_VERSION: u32 = 1;
/// The oldest one it still offers.
pub const OLDEST_API: u32 = 1;

/// When a customization's manifest changes its `"api"`, as agents read it
/// (`describe_elements`). The guide has the table
/// (docs/customizations.md, "When `"api"` changes, and when it doesn't").
pub const MANIFEST_RULE: &str = "\"api\" in halterio-customization.json is the API the code was written for (`api` here is \
the newest this Halterio offers). Leave it as it is when you edit the code, add a placement or a capability, or fix a \
customization after Halterio updated: additions to an API don't change its number. Raise it only when `api` here is \
higher and you rewrite the code for that API, in the same edit. Never raise it past `api` here, never lower it, and \
never change it alone to make an error go away.";

/// The API a manifest runs under, or why this Halterio can't run it.
pub fn supported(asked: Option<u32>) -> Result<u32, String> {
    match asked.unwrap_or(1) {
        api if api > API_VERSION => Err(format!(
            "It's written for customization API {api}, and this Halterio offers up to {API_VERSION}. \
             Update Halterio to run it (its code uses what API {api} has, so don't lower \"api\")"
        )),
        api if api < OLDEST_API => Err(format!(
            "\"api\" is {OLDEST_API} to {API_VERSION}, not {api}"
        )),
        api => Ok(api),
    }
}

/// The glyphs `ui.icon` draws, by their stable names. These are names of
/// the API, not of Halterio's icon files: the app maps each to whatever
/// it draws that glyph with today (`crates/ui/src/customizations/glyphs.rs`).
pub const ICONS: &[&str] = &[
    "archive", "arrow-down", "arrow-left", "arrow-right", "arrow-up", "bell", "bolt", "bot",
    "branch", "calendar", "chat", "check", "chevron-down", "chevron-left", "chevron-right",
    "chevron-up", "clock", "close", "cloud", "copy", "download", "error", "eye", "file", "folder",
    "github", "globe", "halterio", "home", "info", "key", "laptop", "list", "minus", "moon",
    "paperclip", "pen", "phone", "pin", "play", "plus", "pull-request", "refresh", "search",
    "settings", "star", "stop", "sun", "tag", "target", "terminal", "trash", "warning",
];

/// The functions and tables in a library, sorted, nested ones as
/// `json.encode`. Plain values (`id`, `api`) are part of it too.
pub(crate) fn names_in(table: &Table) -> Vec<String> {
    fn walk(table: &Table, prefix: &str, out: &mut Vec<String>) {
        for pair in table.pairs::<String, Value>() {
            let Ok((name, value)) = pair else { continue };
            match value {
                Value::Table(inner) => walk(&inner, &format!("{prefix}{name}."), out),
                _ => out.push(format!("{prefix}{name}")),
            }
        }
    }
    let mut out = Vec::new();
    walk(table, "", &mut out);
    out.sort();
    out
}

/// The `ui.*` names a customization's code sees.
fn ui_names() -> Vec<String> {
    let mut names = Vec::new();
    let _ = halterio_visual::shared::SharedVm::new(crate::window::MEMORY_LIMIT, |_, globals| {
        names = names_in(&globals.get::<Table>("ui")?);
        Ok(())
    });
    names
}

/// The whole API as data, read off the code that implements it.
pub fn describe() -> Json {
    let manifest = serde_json::to_value(Manifest {
        id: "x".into(),
        name: "x".into(),
        description: "x".into(),
        version: "x".into(),
        api: Some(API_VERSION),
        entry: Some("x".into()),
        service: Some("x".into()),
        capabilities: vec!["x".into()],
        commands: vec!["x".into()],
        network: Some(crate::manifest::Network { hosts: vec!["x".into()] }),
    })
    .unwrap_or_default();
    let mut fields: Vec<String> = manifest
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    fields.push("network.hosts".into());
    fields.sort();
    let slots: Vec<Json> = Slot::ALL
        .into_iter()
        .map(|slot| {
            let mut modes = match slot {
                Slot::Panel => vec!["panel"],
                Slot::Page => vec!["page"],
                _ => vec!["after", "before"],
            };
            if slot.replaceable() {
                modes.push("replace");
            }
            let mut ctx: Vec<String> = sample_ctx(slot)
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            ctx.sort();
            json!({ "selector": slot.selector(), "modes": modes, "ctx": ctx })
        })
        .collect();
    json!({
        "api": API_VERSION,
        "manifest": fields,
        "capabilities": Capability::ALL.map(Capability::name),
        "slots": slots,
        "session": SESSION_FIELDS,
        "row": ROW_FIELDS,
        "hide": Element::ALL.map(Element::selector),
        "window": crate::window::library_names(),
        "service": crate::service::library_names(),
        "ui": ui_names(),
        "icons": ICONS,
        "colors": halterio_visual::TOKEN_NAMES,
    })
}

/// What `frozen` holds that `now` lacks, as paths (`slots[.session-row].modes: replace`).
/// Lists are sets: order and additions don't matter, a missing entry does.
pub fn lost(frozen: &Json, now: &Json) -> Vec<String> {
    fn walk(frozen: &Json, now: &Json, path: &str, out: &mut Vec<String>) {
        match (frozen, now) {
            (Json::Object(frozen), Json::Object(now)) => {
                for (key, value) in frozen {
                    let here = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                    match now.get(key) {
                        Some(found) => walk(value, found, &here, out),
                        None => out.push(here),
                    }
                }
            }
            (Json::Array(frozen), Json::Array(now)) => {
                for item in frozen {
                    match item.get("selector").and_then(Json::as_str) {
                        Some(selector) => {
                            let here = format!("{path}[{selector}]");
                            match now.iter().find(|n| n["selector"] == selector) {
                                Some(found) => walk(item, found, &here, out),
                                None => out.push(here),
                            }
                        }
                        None if now.contains(item) => {}
                        None => out.push(format!("{path}: {}", item.as_str().map_or(item.to_string(), str::to_owned))),
                    }
                }
            }
            // The number itself moves with a new API.
            _ if path == "api" => {}
            (frozen, now) if frozen == now => {}
            _ => out.push(path.to_owned()),
        }
    }
    let mut out = Vec::new();
    walk(frozen, now, "", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::rc::Rc;

    use sha2::{Digest as _, Sha256};

    use super::*;
    use crate::service::{ServiceHost, ServiceVm, Store};
    use crate::window::WindowRuntime;

    fn dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("api")
    }

    fn snapshot() -> Json {
        let text = std::fs::read_to_string(dir().join("v1.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or(Json::Null)
    }

    /// Nothing a customization written for API 1 could use has gone.
    #[test]
    fn everything_in_api_1_is_still_offered() {
        let gone = lost(&snapshot(), &describe());
        assert!(
            gone.is_empty(),
            "API 1 lost {gone:?}. A customization that uses it stops working with this update: \
             put it back, or keep it working under \"api\": 1 and add the change as API 2"
        );
    }

    /// The snapshot is the API as offered: an addition is recorded on purpose.
    #[test]
    fn the_snapshot_lists_everything_offered() {
        let (frozen, now) = (snapshot(), describe());
        if frozen == now {
            return;
        }
        let gone = if frozen.is_null() { Vec::new() } else { lost(&frozen, &now) };
        if std::env::var_os("HALTERIO_UPDATE_API").is_some() {
            assert!(gone.is_empty(), "not written: the API would lose {gone:?}");
            let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
            std::fs::write(dir().join("v1.json"), text).unwrap();
            return;
        }
        let added = lost(&now, &frozen);
        panic!(
            "The customization API changed: added {added:?}, lost {gone:?}. Additions become part of \
             the contract: record them with HALTERIO_UPDATE_API=1 cargo test -p halterio-customize api::"
        );
    }

    #[test]
    fn a_removal_or_a_rename_is_caught_and_an_addition_is_not() {
        let now = describe();
        assert!(lost(&now, &now).is_empty());
        let mut more = now.clone();
        more["window"].as_array_mut().unwrap().push(json!("later"));
        more["slots"].as_array_mut().unwrap().push(json!({ "selector": "#later", "modes": ["after"], "ctx": [] }));
        assert!(lost(&now, &more).is_empty(), "adding is allowed");
        let mut less = now.clone();
        less["window"].as_array_mut().unwrap().retain(|n| n != "place");
        less["session"].as_array_mut().unwrap().retain(|n| n != "branch");
        assert_eq!(less["slots"][2]["selector"], ".session-row");
        less["slots"][2]["modes"].as_array_mut().unwrap().retain(|n| n != "replace");
        less["slots"].as_array_mut().unwrap().remove(0);
        less["hide"].as_array_mut().unwrap().remove(0);
        let gone = lost(&now, &less);
        for path in [
            "window: place",
            "session: branch",
            "slots[.session-row].modes: replace",
            "slots[#chat-composer]",
            "hide: #new-session-mark",
        ] {
            assert!(gone.iter().any(|g| g == path), "{path} not in {gone:?}");
        }
    }

    #[test]
    fn the_sample_session_is_the_documented_one() {
        let sample = sample_ctx(Slot::SessionRow);
        let mut keys: Vec<&str> = sample["session"].as_object().unwrap().keys().map(String::as_str).collect();
        let mut fields = SESSION_FIELDS.to_vec();
        keys.sort_unstable();
        fields.sort_unstable();
        assert_eq!(keys, fields);
        let mut row: Vec<&str> = sample["row"].as_object().unwrap().keys().map(String::as_str).collect();
        row.sort_unstable();
        let mut fields = ROW_FIELDS.to_vec();
        fields.sort_unstable();
        assert_eq!(row, fields);
        assert!(ICONS.iter().all(|name| halterio_visual::valid_icon_name(name)));
        assert!(ICONS.windows(2).all(|pair| pair[0] < pair[1]), "sorted, no doubles");
    }

    struct Offline;

    impl ServiceHost for Offline {
        fn run(&self, asked: Json) -> Result<Json, String> {
            Ok(json!({ "status": 0, "stdout": asked["program"], "stderr": "" }))
        }
        fn fetch(&self, _: Json) -> Result<Json, String> {
            Ok(json!({ "status": 200, "headers": {}, "body": "{\"ok\":true}" }))
        }
    }

    /// The customizations written against API 1, by their SHA-256: they are
    /// what "keeps working" means, so they never change. A new one may be
    /// added; an entry here is never edited.
    const WRITTEN_FOR_1: &[(&str, &str)] = &[
        ("v1/everything.luau", "52c7d98cdd3cb5581609f3abeebb082911789c160eb18dd3ffa1b3b9dda3b719"),
        ("v1/page.luau", "5e643ccb1f45d0d910d28ef36bb9459c4d044bcae45fb5110f19793e8ae38a42"),
        ("v1/service.luau", "31ba8b7f1c2ea11f399d74e2e85914ed6d2705755e5ca5e63e0b80fe19ed6930"),
    ];

    #[test]
    fn customizations_written_for_api_1_still_run() {
        for (file, sha) in WRITTEN_FOR_1 {
            let source = std::fs::read(dir().join(file)).unwrap();
            let now: String = Sha256::digest(&source).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(
                &now, sha,
                "{file} was edited. It stands for the customizations people already have: \
                 put it back, and make Halterio run it as it was"
            );
        }
        let source = std::fs::read_to_string(dir().join("v1/everything.luau")).unwrap();
        let window = WindowRuntime::load("everything", &source).unwrap();
        window.self_check().unwrap();
        let placed: Vec<(String, &str)> = window
            .placements()
            .iter()
            .map(|p| (p.slot.selector().to_owned(), p.side.name()))
            .collect();
        for (selector, side) in [
            ("#chat-composer", "before"),
            ("#chat-composer", "after"),
            ("#session-header", "after"),
            ("#session-header", "replace"),
            (".session-row", "after"),
            (".session-row", "replace"),
            ("#new-session", "after"),
            ("#new-session", "replace"),
            ("#panel", "after"),
        ] {
            assert!(placed.contains(&(selector.to_owned(), side)), "{selector} {side}: {placed:?}");
        }
        assert_eq!(window.hidden().len(), 5);
        assert_eq!(window.timers().len(), 1);
        assert_eq!(window.take_calls().len(), 1);

        let source = std::fs::read_to_string(dir().join("v1/page.luau")).unwrap();
        let page = WindowRuntime::load("page", &source).unwrap();
        page.self_check().unwrap();
        let placed = page.placements();
        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].slot.selector(), "#page");
        assert_eq!(placed[0].title.as_deref(), Some("Dashboard"));
        assert_eq!(placed[0].icon.as_deref(), Some("home"));

        let source = std::fs::read_to_string(dir().join("v1/service.luau")).unwrap();
        let service = ServiceVm::load("everything", &source, Rc::new(Offline), Store::default()).unwrap();
        assert_eq!(service.methods(), vec!["all"]);
        let answer = service.call("all", &json!({ "name": "x" })).unwrap();
        assert_eq!(answer, json!({ "ran": "git", "fetched": 200, "kept": "x", "round": true }));
    }
}
