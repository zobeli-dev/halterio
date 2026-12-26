//! `halterio-customization.json`: what a customization is and what it may do.
//!
//! ```json
//! {
//!   "id": "checkout-status",
//!   "name": "Checkout status",
//!   "description": "The branch and its changes, beside the message box.",
//!   "api": 1,
//!   "capabilities": ["service", "commands"],
//!   "commands": ["git"],
//!   "service": "service.luau"
//! }
//! ```
//!
//! A customization that only draws (`init.luau`) asks for nothing and turns
//! on as soon as it's saved. Its code runs in a sandbox with no files, no
//! programs and no network. Every capability reaches past that sandbox, so
//! each one waits for the person to allow it in Halterio, and an agent can
//! never allow it ([`Capabilities::needs_approval`]).
//!
//! Drawing in place of Halterio's own, or hiding it, waits for the person
//! too: it could show a session's title or status as something it isn't
//! (security audit 2026-12-05, LO-10). The manifest doesn't have to ask for
//! that one; Halterio finds it in the code ([`Checked::with_code`]).

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::guard;

/// The manifest's file name, in the customization's folder.
pub const MANIFEST_FILE: &str = "halterio-customization.json";
/// The window code, unless the manifest names another file.
pub const DEFAULT_ENTRY: &str = "init.luau";
/// The largest manifest, entry or service file.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// Ids nothing may take.
const RESERVED: &[&str] = &["halterio", "app", "settings", "customizations", "new"];

/// What a customization may ask for. Each reaches past the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Capability {
    /// Run `service.luau` in the engine, with no window open.
    Service,
    /// Run the programs `commands` names (from the service), as you.
    Commands,
    /// Reach the network (from the service).
    Network,
    /// Draw in place of parts of Halterio's own window, or hide them.
    Window,
}

impl Capability {
    pub const ALL: [Capability; 4] = [
        Capability::Service,
        Capability::Commands,
        Capability::Network,
        Capability::Window,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Capability::Service => "service",
            Capability::Commands => "commands",
            Capability::Network => "network",
            Capability::Window => "window",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The words the approval sheet uses.
    pub fn describe(self) -> &'static str {
        match self {
            Capability::Service => "Run code in the background, with no window open",
            Capability::Commands => "Run programs on this computer as you",
            Capability::Network => "Reach the internet",
            Capability::Window => "Replace or hide parts of Halterio's own window",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    #[serde(default)]
    pub hosts: Vec<String>,
}

/// The manifest as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// The customization API it was written for ([`crate::api`]). Without
    /// one, 1: the API every customization from before the field had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
}

/// A manifest that passed [`Manifest::check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub manifest: Manifest,
    pub entry: String,
    /// The API it runs under, one this Halterio offers.
    pub api: u32,
    pub capabilities: Capabilities,
}

impl Checked {
    /// With what its window code asks for by using it: code that replaces or
    /// hides parts of Halterio's window waits for the person like any other
    /// capability. The window refuses both to code this doesn't recognize
    /// ([`crate::window::Options::may_replace`]).
    pub fn with_code(mut self, source: &str) -> Self {
        if replaces_or_hides(source) && !self.capabilities.has(Capability::Window) {
            self.capabilities.granted.push(Capability::Window);
            self.capabilities.granted.sort();
        }
        self
    }
}

/// Whether window code names `replace = …` or `halterio.hide`.
fn replaces_or_hides(source: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named = |name: &str, fits: &dyn Fn(&str, &str) -> bool| {
        source.match_indices(name).any(|(at, _)| {
            let (before, after) = (&source[..at], &source[at + name.len()..]);
            !before.ends_with(word) && !after.starts_with(word) && fits(before, after)
        })
    };
    named("replace", &|before, after| {
        let after = after.trim_start();
        before.ends_with(['"', '\'', '.']) || (after.starts_with('=') && !after.starts_with("=="))
    }) || named("hide", &|before, _| {
        before.trim_end().ends_with(['"', '\'', '.'])
    })
}

/// Everything in a manifest that grants power, in canonical order. An
/// approval is bound to its [`digest`](Capabilities::digest): anything
/// that grows past it asks again. Names, descriptions and code grant
/// nothing (code is held by the sandbox and the guard).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub granted: Vec<Capability>,
    pub commands: Vec<String>,
    pub hosts: Vec<String>,
    pub service: Option<String>,
}

impl Capabilities {
    /// Whether the person has to allow it. True for every capability: none
    /// is ever granted without asking.
    pub fn needs_approval(&self) -> bool {
        !self.granted.is_empty()
    }

    pub fn has(&self, capability: Capability) -> bool {
        self.granted.contains(&capability)
    }

    /// `sha256:` over the canonical record.
    pub fn digest(&self) -> String {
        let canonical = serde_json::to_vec(self).unwrap_or_default();
        format!("sha256:{}", hex(&Sha256::digest(canonical)))
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `id` can name a customization: 2 to 40 lowercase letters, digits
/// and dashes, starting with a letter or digit.
pub fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (2..=40).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && !RESERVED.contains(&id)
}

/// Programs a customization may never run, though they're on the PATH:
/// shells and interpreters (they run whatever they're given) and programs
/// whose job is to start another program. `commands` never reaches a
/// shell.
const LAUNCHERS: &[&str] = &[
    "env", "xargs", "nohup", "nice", "timeout", "time", "sudo", "doas", "su", "script", "exec",
    "open", "start", "watch", "parallel", "ssh", "launchctl", "systemd-run", "at", "batch",
    "crontab", "busybox", "find", "awk", "gawk", "sed", "make", "npx", "npm", "pnpm", "yarn",
    "cargo", "rustc", "go", "java", "dotnet", "docker", "podman", "kubectl", "vim", "nvim",
    "emacs", "less", "more", "man", "tmux", "screen", "expect", "rundll32", "mshta", "regsvr32",
    "wsl", "bash.exe",
];

/// Why `program` can't be in `commands`, if it can't.
pub fn refused_program(program: &str) -> Option<String> {
    if !guard::commands::valid_name(program) {
        return Some(format!(
            "\"{program}\" isn't a program's name: name it as it's found on your PATH (git, gh), never a path"
        ));
    }
    let name = guard::commands::normalized(program);
    if guard::commands::full_control(program) {
        return Some(format!(
            "\"{program}\" is a shell or an interpreter: a customization never runs one"
        ));
    }
    if LAUNCHERS.contains(&name.as_str()) {
        return Some(format!(
            "\"{program}\" starts other programs: a customization never runs it"
        ));
    }
    None
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("{MANIFEST_FILE} isn't valid: {e}"))
    }

    /// Every rule, with the first problem in plain words.
    pub fn check(self) -> Result<Checked, String> {
        if !valid_id(&self.id) {
            return Err(format!(
                "\"{}\" can't be an id: use 2 to 40 lowercase letters, digits and dashes (not {})",
                self.id,
                RESERVED.join(", ")
            ));
        }
        let name_len = self.name.trim().chars().count();
        if !(1..=60).contains(&name_len) {
            return Err("A name is 1 to 60 characters".into());
        }
        if self.description.chars().count() > 300 {
            return Err("A description is 300 characters at most".into());
        }
        let api = crate::api::supported(self.api)?;
        let entry = self.entry.clone().unwrap_or_else(|| DEFAULT_ENTRY.into());
        for file in std::iter::once(&entry).chain(self.service.iter()) {
            if let Some(problem) = guard::path::problem(file) {
                return Err(problem);
            }
            if !file.ends_with(".luau") {
                return Err(format!("\"{file}\" must be a .luau file"));
            }
        }
        let mut granted = Vec::new();
        for name in &self.capabilities {
            let capability = Capability::parse(name).ok_or_else(|| {
                format!(
                    "\"{name}\" isn't a capability (there are: {})",
                    Capability::ALL.map(Capability::name).join(", ")
                )
            })?;
            if !granted.contains(&capability) {
                granted.push(capability);
            }
        }
        granted.sort();
        let has = |c: Capability| granted.contains(&c);
        if self.service.is_some() != has(Capability::Service) {
            return Err(
                "A service needs both \"service\": \"service.luau\" and the \"service\" capability"
                    .into(),
            );
        }
        if has(Capability::Commands) && !has(Capability::Service) {
            return Err("Programs run from the service: \"commands\" needs \"service\" too".into());
        }
        if has(Capability::Network) && !has(Capability::Service) {
            return Err("Requests go out from the service: \"network\" needs \"service\" too".into());
        }
        if !self.commands.is_empty() && !has(Capability::Commands) {
            return Err("Naming \"commands\" needs the \"commands\" capability".into());
        }
        if has(Capability::Commands) && self.commands.is_empty() {
            return Err("The \"commands\" capability needs \"commands\": the programs it runs".into());
        }
        let mut commands = Vec::new();
        for program in &self.commands {
            if let Some(why) = refused_program(program) {
                return Err(why);
            }
            if !commands.contains(program) {
                commands.push(program.clone());
            }
        }
        commands.sort();
        let mut hosts: Vec<String> = self
            .network
            .as_ref()
            .map(|n| n.hosts.clone())
            .unwrap_or_default();
        if !hosts.is_empty() && !has(Capability::Network) {
            return Err("Naming network hosts needs the \"network\" capability".into());
        }
        guard::net::Policy::new(&hosts)?;
        hosts.sort();
        hosts.dedup();
        let capabilities = Capabilities {
            granted,
            commands,
            hosts,
            service: self.service.clone(),
        };
        Ok(Checked {
            manifest: self,
            entry,
            api,
            capabilities,
        })
    }
}

/// The JSON Schema for [`MANIFEST_FILE`] (shipped for editors and agents).
pub const SCHEMA: &str = include_str!("halterio-customization.schema.json");

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(json: serde_json::Value) -> Result<Checked, String> {
        Manifest::parse(json.to_string().as_bytes())?.check()
    }

    #[test]
    fn a_drawing_only_customization_needs_no_approval() {
        let checked = manifest(serde_json::json!({ "id": "focus", "name": "Focus" })).unwrap();
        assert_eq!(checked.entry, "init.luau");
        assert!(!checked.capabilities.needs_approval());
        assert_eq!(checked.api, 1, "a manifest from before the field runs under API 1");
    }

    #[test]
    fn an_api_this_halterio_lacks_says_to_update() {
        let ok = manifest(serde_json::json!({ "id": "x1", "name": "X", "api": crate::api::API_VERSION })).unwrap();
        assert_eq!(ok.api, crate::api::API_VERSION);
        let newer = manifest(serde_json::json!({ "id": "x1", "name": "X", "api": crate::api::API_VERSION + 1 }))
            .unwrap_err();
        assert!(newer.contains("Update Halterio"), "{newer}");
        assert!(manifest(serde_json::json!({ "id": "x1", "name": "X", "api": 0 })).is_err());
        // The API it names grants nothing: an approval outlives the field.
        let with = manifest(serde_json::json!({
            "id": "x1", "name": "X", "api": 1, "capabilities": ["service"], "service": "service.luau"
        }))
        .unwrap();
        let without = manifest(serde_json::json!({
            "id": "x1", "name": "X", "capabilities": ["service"], "service": "service.luau"
        }))
        .unwrap();
        assert_eq!(with.capabilities.digest(), without.capabilities.digest());
    }

    #[test]
    fn code_that_replaces_or_hides_waits_for_the_person() {
        let checked = |source: &str| {
            manifest(serde_json::json!({ "id": "rows", "name": "Rows" }))
                .unwrap()
                .with_code(source)
                .capabilities
        };
        for source in [
            "halterio.place { at = \".session-row\", replace = function(ctx) end }",
            "halterio.place { at = \".session-row\",\n  replace\n  = draw }",
            "spec[\"replace\"] = draw",
            "spec.replace = draw",
            "halterio.hide { \"#new-session-mark\" }",
            "halterio.hide(\"#new-session-mark\")",
            "halterio . hide {}",
            "halterio[\"hide\"] {}",
        ] {
            let capabilities = checked(source);
            assert_eq!(capabilities.granted, [Capability::Window], "{source}");
            assert!(capabilities.needs_approval());
        }
        for source in [
            "halterio.place { at = \".session-row\", after = function(ctx) end }",
            "-- draws after the title, doesn't replace it or hide anything",
            "local replaced = 1 if replace == nil then end",
        ] {
            assert!(!checked(source).needs_approval(), "{source}");
        }
        // One approval however it asks: the manifest may name it too.
        let named = manifest(serde_json::json!({
            "id": "rows", "name": "Rows", "capabilities": ["window"]
        }))
        .unwrap();
        let digest = named.capabilities.digest();
        assert_eq!(named.with_code("halterio.hide {}").capabilities.digest(), digest);
        assert_eq!(checked("halterio.hide {}").digest(), digest);
    }

    #[test]
    fn every_capability_needs_approval() {
        for capabilities in [
            serde_json::json!({ "capabilities": ["service"], "service": "service.luau" }),
            serde_json::json!({ "capabilities": ["service", "commands"], "service": "service.luau", "commands": ["git"] }),
            serde_json::json!({ "capabilities": ["service", "network"], "service": "service.luau" }),
        ] {
            let mut json = serde_json::json!({ "id": "x1", "name": "X" });
            json.as_object_mut().unwrap().extend(capabilities.as_object().unwrap().clone());
            let checked = manifest(json.clone()).unwrap();
            assert!(checked.capabilities.needs_approval(), "{json}");
        }
    }

    #[test]
    fn shells_interpreters_and_launchers_are_refused() {
        for program in ["sh", "bash", "zsh", "python3", "node", "env", "xargs", "/usr/bin/git", "../git", "powershell.exe", "osascript", "find"] {
            let json = serde_json::json!({
                "id": "x1", "name": "X", "capabilities": ["service", "commands"],
                "service": "service.luau", "commands": [program]
            });
            assert!(manifest(json).is_err(), "{program} must be refused");
        }
        let ok = serde_json::json!({
            "id": "x1", "name": "X", "capabilities": ["service", "commands"],
            "service": "service.luau", "commands": ["git", "gh"]
        });
        assert!(manifest(ok).is_ok());
    }

    #[test]
    fn the_digest_follows_power_not_words() {
        let base = serde_json::json!({
            "id": "x1", "name": "X", "capabilities": ["service", "commands"],
            "service": "service.luau", "commands": ["git"]
        });
        let digest = manifest(base.clone()).unwrap().capabilities.digest();
        let mut renamed = base.clone();
        renamed["name"] = "Renamed".into();
        renamed["description"] = "Words".into();
        renamed["capabilities"] = serde_json::json!(["commands", "service", "commands"]);
        assert_eq!(manifest(renamed).unwrap().capabilities.digest(), digest);
        let mut more = base.clone();
        more["commands"] = serde_json::json!(["git", "gh"]);
        assert_ne!(manifest(more).unwrap().capabilities.digest(), digest);
        let mut network = base;
        network["capabilities"] = serde_json::json!(["service", "commands", "network"]);
        assert_ne!(manifest(network).unwrap().capabilities.digest(), digest);
    }

    #[test]
    fn bad_manifests_say_why() {
        for (json, says) in [
            (serde_json::json!({ "id": "Bad Id", "name": "X" }), "can't be an id"),
            (serde_json::json!({ "id": "halterio", "name": "X" }), "can't be an id"),
            (serde_json::json!({ "id": "x1", "name": "" }), "name"),
            (serde_json::json!({ "id": "x1", "name": "X", "capabilities": ["native"] }), "isn't a capability"),
            (serde_json::json!({ "id": "x1", "name": "X", "capabilities": ["commands"], "commands": ["git"] }), "needs \"service\""),
            (serde_json::json!({ "id": "x1", "name": "X", "entry": "../init.luau" }), "path"),
            (serde_json::json!({ "id": "x1", "name": "X", "permissions": ["ui.add"] }), "unknown field"),
            (serde_json::json!({ "id": "x1", "name": "X", "capabilities": ["service", "network"], "service": "s.luau", "network": { "hosts": ["*"] } }), ""),
        ] {
            let error = manifest(json.clone()).unwrap_err();
            assert!(error.contains(says), "{json}: {error}");
        }
    }

    #[test]
    fn the_schema_is_json() {
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        assert_eq!(schema["properties"]["id"]["type"], "string");
    }
}
