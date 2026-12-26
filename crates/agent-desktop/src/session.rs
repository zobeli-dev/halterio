//! What the holding agent has seen: which app each ref and window belongs to.
//!
//! An agent can only act on what it was shown. A ref or window id that isn't
//! here (made up, or left from before the lease changed hands) is refused, and
//! because nothing from a protected app is ever recorded, a ref can't reach one.

use std::collections::{HashMap, VecDeque};

use serde_json::Value;

/// Snapshots kept per agent; older refs read as unknown and the agent looks again.
const MAX_SNAPSHOTS: usize = 64;

/// A running app as `list-apps` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// The macOS bundle id or Linux desktop id; none on Windows.
    pub bundle_id: Option<String>,
    pub pid: i64,
}

impl App {
    fn from_json(value: &Value) -> Option<App> {
        Some(App {
            name: value.get("name")?.as_str()?.to_string(),
            bundle_id: value
                .get("bundle_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            pid: value.get("pid")?.as_i64()?,
        })
    }

    fn answers_to(&self, query: &str) -> bool {
        self.name.eq_ignore_ascii_case(query)
            || self
                .bundle_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(query))
    }
}

/// The apps in a `list-apps` result.
pub fn apps_in(data: &Value) -> Vec<App> {
    data.get("apps")
        .and_then(Value::as_array)
        .map(|apps| apps.iter().filter_map(App::from_json).collect())
        .unwrap_or_default()
}

/// Every app `query` could mean, by the CLI's own rule: exact name or bundle
/// id, ignoring case. A name can match several processes, and each is checked.
pub fn matching<'a>(apps: &'a [App], query: &str) -> Vec<&'a App> {
    apps.iter().filter(|app| app.answers_to(query)).collect()
}

/// The windows of a `list-windows` result: each window's id and its owner.
pub fn windows_in(data: &Value, apps: &[App]) -> Vec<(String, App)> {
    data.as_array()
        .map(|windows| {
            windows
                .iter()
                .filter_map(|window| {
                    let id = window.get("id")?.as_str()?.to_string();
                    let pid = window.get("pid")?.as_i64()?;
                    let name = window.get("app_name").and_then(Value::as_str);
                    let owner = apps
                        .iter()
                        .find(|app| app.pid == pid)
                        .cloned()
                        .or_else(|| {
                            Some(App {
                                name: name?.to_string(),
                                bundle_id: None,
                                pid,
                            })
                        })?;
                    Some((id, owner))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn collect_refs(value: &Value, refs: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| collect_refs(item, refs)),
        Value::Object(object) => {
            for key in ["ref_id", "ref"] {
                if let Some(element) = object.get(key).and_then(Value::as_str) {
                    refs.push(element.to_string());
                }
            }
            object.values().for_each(|item| collect_refs(item, refs));
        }
        _ => {}
    }
}

fn snapshot_of(element: &str) -> Option<&str> {
    element.strip_prefix('@')?.split_once(':').map(|(id, _)| id)
}

#[derive(Default)]
pub struct Session {
    /// Oldest first: snapshot id, its app, its refs.
    snapshots: VecDeque<(String, App, Vec<String>)>,
    windows: HashMap<String, App>,
}

impl Session {
    pub fn clear(&mut self) {
        self.snapshots.clear();
        self.windows.clear();
    }

    /// The app a ref the agent was shown belongs to.
    pub fn element(&self, element: &str) -> Option<&App> {
        let id = snapshot_of(element)?;
        self.snapshots
            .iter()
            .find(|(snapshot, _, refs)| snapshot == id && refs.iter().any(|r| r == element))
            .map(|(_, app, _)| app)
    }

    /// The owner of a window the agent was shown.
    pub fn window(&self, id: &str) -> Option<&App> {
        self.windows.get(id)
    }

    pub fn record_window(&mut self, id: String, app: App) {
        self.windows.insert(id, app);
    }

    /// Note every ref in a result as belonging to `app`.
    pub fn record_refs(&mut self, app: &App, data: &Value) {
        let mut found = Vec::new();
        collect_refs(data, &mut found);
        for element in found {
            let Some(id) = snapshot_of(&element).map(str::to_string) else {
                continue;
            };
            match self.snapshots.iter_mut().find(|(s, _, _)| *s == id) {
                Some((_, _, refs)) => refs.push(element),
                None => {
                    if self.snapshots.len() == MAX_SNAPSHOTS {
                        self.snapshots.pop_front();
                    }
                    self.snapshots.push_back((id, app.clone(), vec![element]));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn app(name: &str, bundle_id: Option<&str>, pid: i64) -> App {
        App {
            name: name.into(),
            bundle_id: bundle_id.map(str::to_string),
            pid,
        }
    }

    #[test]
    fn apps_are_read_from_the_inventory_and_matched_like_the_cli() {
        let apps = apps_in(&json!({ "apps": [
            { "name": "1Password", "bundle_id": "com.1password.1password", "pid": 1 },
            { "name": "1Password", "pid": 2 },
            { "name": "Notes", "bundle_id": "com.apple.Notes", "pid": 3 },
        ]}));
        assert_eq!(apps.len(), 3);
        assert_eq!(matching(&apps, "1PASSWORD").len(), 2);
        assert_eq!(matching(&apps, "com.apple.notes")[0].pid, 3);
        assert!(matching(&apps, "Note").is_empty());
    }

    #[test]
    fn windows_are_tied_to_their_owner() {
        let apps = [app("Notes", Some("com.apple.Notes"), 3)];
        let windows = windows_in(
            &json!([
                { "id": "w-1", "pid": 3, "app_name": "Notes", "title": "a" },
                { "id": "w-2", "pid": 9, "app_name": "Other", "title": "b" },
                { "id": "w-3", "title": "no owner" },
            ]),
            &apps,
        );
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].1, apps[0]);
        assert_eq!(windows[1].1.name, "Other");
    }

    #[test]
    fn only_refs_the_agent_was_shown_resolve() {
        let notes = app("Notes", None, 3);
        let mut session = Session::default();
        session.record_refs(
            &notes,
            &json!({ "tree": { "ref_id": "@s1:e1", "children": [{ "ref_id": "@s1:e2" }] } }),
        );
        assert_eq!(session.element("@s1:e2"), Some(&notes));
        assert_eq!(session.element("@s1:e3"), None);
        assert_eq!(session.element("@s2:e1"), None);
        session.clear();
        assert_eq!(session.element("@s1:e1"), None);
    }

    #[test]
    fn refs_found_later_join_their_snapshot() {
        let notes = app("Notes", None, 3);
        let mut session = Session::default();
        session.record_refs(&notes, &json!({ "tree": { "ref_id": "@s1:e1" } }));
        session.record_refs(&notes, &json!({ "matches": [{ "ref_id": "@s1:e9" }] }));
        assert_eq!(session.element("@s1:e1"), Some(&notes));
        assert_eq!(session.element("@s1:e9"), Some(&notes));
    }

    #[test]
    fn old_snapshots_are_forgotten() {
        let notes = app("Notes", None, 3);
        let mut session = Session::default();
        for n in 0..=MAX_SNAPSHOTS {
            session.record_refs(&notes, &json!({ "ref_id": format!("@s{n}:e1") }));
        }
        assert_eq!(session.element("@s0:e1"), None);
        assert_eq!(session.element("@s1:e1"), Some(&notes));
    }
}
