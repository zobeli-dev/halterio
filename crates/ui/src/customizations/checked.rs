//! Which Halterio each customization last worked under, so a customization
//! an update broke is told apart from one an agent is still writing.
//!
//! Every load checks a customization before it draws (it loads, and each
//! placement builds with a sample `ctx`). A pass is recorded here with this
//! Halterio's version, in `customizations-checked.json` in the data folder.
//! The next failure then has one of two meanings:
//!
//! - the code is new or edited (no record for this hash): it's simply
//!   broken, and the agent editing it reads why in `customization_status`;
//! - the same code passed under another Halterio: **the update broke it.**
//!   That one is turned off at once and the person is told, with an agent
//!   one click away to fix it ([`Broke`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// This Halterio's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const FILE: &str = "customizations-checked.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    /// The code that passed.
    hash: String,
    /// The Halterio it passed under.
    version: String,
}

/// What a load's outcome means, given what passed before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Works,
    /// New or edited code that doesn't work (yet).
    Broken,
    /// The same code worked under `worked_with` and fails under this one.
    BrokeOnUpdate { worked_with: String },
}

/// What's kept between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// By id: the code that last passed, and the Halterio it passed under.
    #[serde(default)]
    passed: BTreeMap<String, Record>,
    /// By id: those an update broke, until they're edited or removed.
    #[serde(default)]
    broke: BTreeMap<String, Broke>,
}

#[derive(Debug, Default)]
pub struct Records {
    path: Option<PathBuf>,
    version: String,
    kept: Kept,
}

impl Records {
    /// The records in `data_dir` (none without a data folder: nothing is
    /// then kept between runs).
    pub fn open(data_dir: Option<PathBuf>) -> Self {
        let path = data_dir.map(|dir| dir.join(FILE));
        let kept = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            version: VERSION.to_owned(),
            kept,
        }
    }

    /// As if `id`'s code `hash` had passed under Halterio `version`
    /// (fixtures and tests: nothing is written).
    pub fn remembering(mut self, id: &str, hash: &str, version: &str) -> Self {
        self.kept.passed.insert(
            id.to_owned(),
            Record {
                hash: hash.to_owned(),
                version: version.to_owned(),
            },
        );
        self
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.kept) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    /// The customization an update broke, if `id` is one.
    pub fn broke(&self, id: &str) -> Option<&Broke> {
        self.kept.broke.get(id)
    }

    /// `id` broke on this update.
    pub fn set_broke(&mut self, id: &str, broke: Broke) {
        if self.kept.broke.get(id) != Some(&broke) {
            self.kept.broke.insert(id.to_owned(), broke);
            self.save();
        }
    }

    /// Keep only those still there with the code that broke: an edit is a
    /// new try, and a removed one is gone. `current` is each id's hash.
    pub fn keep_broke(&mut self, current: &BTreeMap<&str, &str>) {
        let before = self.kept.broke.len();
        self.kept
            .broke
            .retain(|id, broke| current.get(id.as_str()) == Some(&broke.hash.as_str()));
        if self.kept.broke.len() != before {
            self.save();
        }
    }

    /// Records as some Halterio `version` would keep them (tests).
    pub fn at_version(data_dir: Option<&Path>, version: &str) -> Self {
        let mut records = Self::open(data_dir.map(Path::to_path_buf));
        records.version = version.to_owned();
        records
    }

    fn version(&self) -> &str {
        if self.version.is_empty() { VERSION } else { &self.version }
    }

    pub fn verdict(&self, id: &str, hash: &str, outcome: &Result<(), String>) -> Verdict {
        if outcome.is_ok() {
            return Verdict::Works;
        }
        match self.kept.passed.get(id) {
            Some(record) if record.hash == hash && record.version != self.version() => {
                Verdict::BrokeOnUpdate {
                    worked_with: record.version.clone(),
                }
            }
            _ => Verdict::Broken,
        }
    }

    /// `id`'s code `hash` passed under this Halterio.
    pub fn passed(&mut self, id: &str, hash: &str) {
        let record = Record {
            hash: hash.to_owned(),
            version: self.version().to_owned(),
        };
        let fixed = self.kept.broke.remove(id).is_some();
        if self.kept.passed.get(id) == Some(&record) && !fixed {
            return;
        }
        self.kept.passed.insert(id.to_owned(), record);
        self.save();
    }
}

/// A customization an update broke: what the person reads, and what an
/// agent is asked to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Broke {
    /// The code that broke: an edit is a new try.
    pub hash: String,
    /// Why it's off, as Settings and `customization_status` say it.
    pub reason: String,
    /// The message box's text for the agent that fixes it.
    pub prompt: String,
}

impl Broke {
    pub fn new(id: &str, name: &str, dir: Option<&Path>, hash: &str, worked_with: &str, error: &str) -> Self {
        let reason = format!(
            "It worked with Halterio {worked_with} and stopped working with {VERSION}: {error}. \
             Editing its files turns it back on."
        );
        let folder = dir.map_or_else(
            || format!("the customization \"{id}\""),
            |dir| format!("the customization in {}", dir.display()),
        );
        let prompt = format!(
            "My Halterio customization “{name}” stopped working when Halterio updated from \
             {worked_with} to {VERSION}.\n\nWhat failed: {error}\n\nFix {folder} so it works with \
             this Halterio and does what it did before. Check what Halterio offers with \
             describe_elements, and confirm it runs with customization_status {{ id = \"{id}\" }}. \
             Fix its code and leave \"api\" in its manifest as it is."
        );
        Self {
            hash: hash.to_owned(),
            reason,
            prompt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_code_that_passed_under_another_halterio_broke_on_update() {
        let dir = tempfile::tempdir().unwrap();
        let failed = Err("ui.nope".to_owned());

        // Halterio 0.6.0: new code that fails is just broken; then it passes.
        let mut old = Records::at_version(Some(dir.path()), "0.6.0");
        assert_eq!(old.verdict("clock", "h1", &failed), Verdict::Broken);
        assert_eq!(old.verdict("clock", "h1", &Ok(())), Verdict::Works);
        old.passed("clock", "h1");
        // The same Halterio, the same code, failing: not an update's doing.
        assert_eq!(old.verdict("clock", "h1", &failed), Verdict::Broken);

        // Halterio 0.7.0 reads the record: the same code failing now broke
        // on the update; edited code that fails did not.
        let mut new = Records::at_version(Some(dir.path()), "0.7.0");
        assert_eq!(
            new.verdict("clock", "h1", &failed),
            Verdict::BrokeOnUpdate { worked_with: "0.6.0".into() }
        );
        assert_eq!(new.verdict("clock", "h2", &failed), Verdict::Broken);
        assert_eq!(new.verdict("other", "h1", &failed), Verdict::Broken);
        // Fixed: it passes, and the record moves to this Halterio.
        let broke = Broke::new("clock", "Clock", None, "h1", "0.6.0", "ui.nope");
        new.set_broke("clock", broke.clone());
        // Kept across a restart while the code that broke is still there.
        let mut restarted = Records::at_version(Some(dir.path()), "0.7.0");
        assert_eq!(restarted.broke("clock"), Some(&broke));
        restarted.keep_broke(&BTreeMap::from([("clock", "h1")]));
        assert!(restarted.broke("clock").is_some());
        // Fixed: it passes, the record moves to this Halterio, and it's
        // no longer one an update broke.
        restarted.passed("clock", "h2");
        let again = Records::at_version(Some(dir.path()), "0.7.0");
        assert_eq!(again.verdict("clock", "h2", &failed), Verdict::Broken);
        assert!(again.broke("clock").is_none());

        // An edit that still fails, or a removal, also ends it.
        let mut edited = Records::default().remembering("a", "h1", "0.6.0");
        edited.set_broke("a", Broke::new("a", "A", None, "h1", "0.6.0", "x"));
        edited.set_broke("b", Broke::new("b", "B", None, "h1", "0.6.0", "x"));
        edited.keep_broke(&BTreeMap::from([("a", "h2")]));
        assert!(edited.broke("a").is_none() && edited.broke("b").is_none());
    }

    #[test]
    fn the_agent_is_told_what_failed_and_where() {
        let broke = Broke::new(
            "gmt-clock",
            "GMT clock",
            Some(Path::new("/home/me/.halterio/customizations/gmt-clock")),
            "h1",
            "0.6.0",
            "#new-session: ui.nope is not a node",
        );
        assert!(broke.reason.contains("worked with Halterio 0.6.0"));
        assert!(broke.reason.contains("ui.nope"));
        for part in [
            "“GMT clock”",
            "0.6.0",
            "ui.nope",
            "customizations/gmt-clock",
            "customization_status",
            "leave \"api\" in its manifest as it is",
        ] {
            assert!(broke.prompt.contains(part), "{part}: {}", broke.prompt);
        }
    }
}
