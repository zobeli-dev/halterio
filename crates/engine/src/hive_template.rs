//! A bug made from a template (H7, docs/design/hive.md §4), on its host:
//! the first time the engine makes the bug's home it writes the template's
//! lines into `RULES.md` and `CREW.md` and proposes the template's timer,
//! paused, for the person to approve on the Automations page like any
//! agent's proposal. Mechanical, so the engine does it: no tokens, and the
//! same on any host that reads the row, a Cloud computer included.
//!
//! Once per bug: a marker in the home ([`SEEDED_FILE`], made with
//! `create_new`) says it was done, so a restart, a second run or a
//! `HiveFiles` read never proposes again. A home made before the row's
//! template arrived (the kickoff ran on a host the row hadn't reached yet)
//! is still seeded on the next run, without touching a file that has rules
//! in it already.
//!
//! One of the person's own templates (H18, an id starting `my-`) is read
//! from its row here the same way: its rules, and no timer. Its row may
//! reach this host after the bug does; the next run seeds the home then.

use std::io::Write;
use std::path::Path;

use halterio_proto::HarnessId;
use halterio_proto::hive::own_templates::valid_own_id;
use halterio_proto::hive::templates::{
    BugTemplate, crew_file, own_crew_file, own_rules_file, rules_file, timer_automation,
};

use crate::automations::Automations;
use crate::hive::{CREW_FILE, RULES_FILE};

/// Says a bug's home was seeded from its template: its id.
pub const SEEDED_FILE: &str = ".template-seeded";

/// A bug just seeded from its template: what its timers need.
#[derive(Debug, Clone)]
pub struct HiveSeed {
    pub chat_id: String,
    pub name: String,
    pub template: &'static BugTemplate,
    /// The time zone the bug was made in, `UTC` when none was given.
    pub tz: String,
    /// The project its session is in.
    pub project_id: Option<String>,
    /// Its session's agent.
    pub harness: Option<HarnessId>,
}

/// Whether `path` holds no rule yet: missing, or only headings and blanks
/// (the plain file `ensure_home` writes). A file that is there but can't be
/// read as text is taken to hold rules, so it is never overwritten.
fn has_no_rules(path: &Path) -> bool {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .lines()
            .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#')),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Seed `home` from `t`, once: write `RULES.md` and `CREW.md` from the
/// template where they hold no rule yet (a file with rules in it is left as
/// it is), and mark the home. True when this call did it; false when the
/// home was seeded before. When a write fails the marker is taken back, so
/// the next `prepare` tries again rather than leave the bug half seeded.
pub fn seed_home(home: &Path, name: &str, t: &BugTemplate) -> std::io::Result<bool> {
    seed_files(home, t.id, &rules_file(name, t), &crew_file(name, t))
}

/// [`seed_home`] with the template `id`'s two files as they go in.
fn seed_files(home: &Path, id: &str, rules: &str, crew: &str) -> std::io::Result<bool> {
    std::fs::create_dir_all(home)?;
    let marker_path = home.join(SEEDED_FILE);
    let marker = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker_path);
    let mut marker = match marker {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error),
    };
    let written = (|| -> std::io::Result<()> {
        marker.write_all(id.as_bytes())?;
        for (file, text) in [(RULES_FILE, rules), (CREW_FILE, crew)] {
            let path = home.join(file);
            if has_no_rules(&path) {
                std::fs::write(path, text)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = written {
        drop(marker);
        let _ = std::fs::remove_file(&marker_path);
        return Err(error);
    }
    Ok(true)
}

/// The note on a template's proposed timer.
pub fn note(t: &BugTemplate) -> String {
    format!(
        "From the \u{201c}{}\u{201d} template. It starts paused: turn it on when you want it.",
        t.name
    )
}

/// Propose `seed`'s timers on this host, each paused, asked for by the bug.
/// None without the bug's project or agent; a refused one (too many waiting
/// for approval) is logged and skipped. How many were proposed.
pub fn propose_timers(automations: &Automations, seed: &HiveSeed) -> usize {
    let (Some(project_id), Some(harness)) = (seed.project_id.as_deref(), seed.harness) else {
        tracing::info!(
            chat = %seed.chat_id,
            template = seed.template.id,
            "no project or agent on the bug's session: its template's timers aren't proposed"
        );
        return 0;
    };
    let tz = match seed.tz.trim().parse::<chrono_tz::Tz>() {
        Ok(_) => seed.tz.trim(),
        Err(_) => "UTC",
    };
    let mut proposed = 0;
    for timer in seed.template.timers {
        let automation =
            timer_automation(timer, &seed.name, &seed.chat_id, project_id, harness, tz);
        match automations.propose(
            None,
            automation,
            Some(seed.chat_id.clone()),
            Some(note(seed.template)),
        ) {
            Ok(_) => proposed += 1,
            Err(error) => tracing::warn!(
                %error,
                chat = %seed.chat_id,
                template = seed.template.id,
                "couldn't propose the template's timer"
            ),
        }
    }
    proposed
}

/// `chat_id`'s seed, when its row names a template this build knows and its
/// home hasn't been seeded yet: the files are written now. `None` for one of
/// the person's own templates, which has no timers to propose. One registry
/// read for a bug without a template, as `prepare` runs before every bug run.
pub(crate) fn seed(
    workspace: &crate::workspace_host::WorkspaceHost,
    chat_id: &str,
    name: &str,
    home: &Path,
) -> Option<HiveSeed> {
    let (id, tz) = workspace.hive_template(chat_id)?;
    let own = valid_own_id(&id)
        .then(|| workspace.hive_own_template(&id))
        .flatten();
    let template = halterio_proto::hive::templates::find(&id);
    let seeded = match (&own, template) {
        (Some(own), _) => {
            seed_files(home, &id, &own_rules_file(name, own), &own_crew_file(name, own))
        }
        (None, Some(template)) => seed_home(home, name, template),
        (None, None) => return None,
    };
    match seeded {
        Ok(true) => {}
        Ok(false) => return None,
        Err(error) => {
            tracing::warn!(%error, chat = %chat_id, "couldn't seed the bug's home from its template");
            return None;
        }
    }
    let template = template.filter(|_| own.is_none())?;
    let chat = workspace.chat(chat_id).ok().flatten();
    let chat = chat.as_ref();
    Some(HiveSeed {
        chat_id: chat_id.to_owned(),
        name: name.to_owned(),
        template,
        tz: tz.unwrap_or_else(|| "UTC".into()),
        project_id: chat.and_then(|chat| chat.space_id.clone()),
        harness: chat
            .and_then(|chat| chat.config.as_ref())
            .map(|config| config.harness),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::templates::{REPORT_FIRST, find};

    #[test]
    fn a_home_is_seeded_once_under_the_plain_headings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hive").join("c1");
        let t = find("ci-failures").unwrap();
        assert!(seed_home(&home, "Green", t).unwrap());
        let rules = std::fs::read_to_string(home.join(RULES_FILE)).unwrap();
        assert!(
            rules.starts_with(&format!("# Rules for Green\n- {REPORT_FIRST}\n")),
            "{rules}"
        );
        let crew = std::fs::read_to_string(home.join(CREW_FILE)).unwrap();
        assert!(crew.starts_with("# Rules for Green’s crew\n- Reproduce the failure"));
        // `ensure_home` then leaves them, and adds the rest.
        crate::hive::ensure_home(&home, "Green").unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join(RULES_FILE)).unwrap(),
            rules
        );
        assert!(home.join(crate::hive::NOTES_FILE).exists());

        // Seeded once: a second call changes nothing, even after an edit.
        std::fs::write(home.join(RULES_FILE), "# Rules for Green\n").unwrap();
        assert!(!seed_home(&home, "Green", t).unwrap());
        assert_eq!(
            std::fs::read_to_string(home.join(RULES_FILE)).unwrap(),
            "# Rules for Green\n"
        );
    }

    /// H18: one of the person's own templates seeds the same two files, and
    /// proposes no timer. Its row may come after the bug's.
    #[tokio::test]
    async fn a_template_of_the_person_s_own_seeds_its_rules_and_no_timer() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::workspace_host::WorkspaceHost::open(
            std::sync::Arc::new(halterio_sync::DocsStore::open(&dir.path().join("docs")).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "d".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("b", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace
            .set_hive_bug("b", halterio_proto::hive::Species::Ant, &[], &[])
            .unwrap();
        workspace.set_hive_template("b", "my-0a1b", None).unwrap();
        let home = dir.path().join("home");
        assert!(seed(&workspace, "b", "Shop", &home).is_none());
        assert!(!home.join(SEEDED_FILE).exists(), "its row isn't here yet");

        let own: halterio_proto::hive::own_templates::OwnTemplate =
            serde_json::from_value(serde_json::json!({
                "id": "my-0a1b", "name": "Shop keeper", "createdAt": "2026-12-28T10:00:00Z",
                "rules": ["Never push."], "crew": ["Run the tests."],
            }))
            .unwrap();
        workspace.save_hive_template(&own).unwrap();
        assert!(seed(&workspace, "b", "Shop", &home).is_none(), "no timers to propose");
        assert_eq!(
            std::fs::read_to_string(home.join(RULES_FILE)).unwrap(),
            own_rules_file("Shop", &own)
        );
        assert!(own_rules_file("Shop", &own).contains("- Never push."));
        assert_eq!(
            std::fs::read_to_string(home.join(CREW_FILE)).unwrap(),
            own_crew_file("Shop", &own)
        );
        // Changed or deleted later: a bug keeps what it was made with.
        std::fs::write(home.join(RULES_FILE), "# Rules\n").unwrap();
        assert!(seed(&workspace, "b", "Shop", &home).is_none());
        assert_eq!(std::fs::read_to_string(home.join(RULES_FILE)).unwrap(), "# Rules\n");
    }

    /// A write that fails takes the marker back, so the next `prepare`
    /// seeds the home (and proposes its timer) after all.
    #[cfg(unix)]
    #[test]
    fn a_failed_write_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("c1");
        std::fs::create_dir_all(&home).unwrap();
        // RULES.md points nowhere: it reads as missing, and writing it fails.
        std::os::unix::fs::symlink(
            dir.path().join("gone").join("RULES.md"),
            home.join(RULES_FILE),
        )
        .unwrap();
        let t = find("ci-failures").unwrap();
        assert!(seed_home(&home, "Green", t).is_err());
        assert!(!home.join(SEEDED_FILE).exists(), "the marker is taken back");
        std::fs::remove_file(home.join(RULES_FILE)).unwrap();
        assert!(
            seed_home(&home, "Green", t).unwrap(),
            "seeded on the next try"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(RULES_FILE)).unwrap(),
            rules_file("Green", t)
        );
    }

    /// A file that is there but isn't text is left alone, never taken for empty.
    #[test]
    fn a_file_that_cant_be_read_as_text_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("c1");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(RULES_FILE), b"# Rules\n- \xff\xfe\n").unwrap();
        let t = find("ci-failures").unwrap();
        assert!(seed_home(&home, "Green", t).unwrap());
        assert_eq!(
            std::fs::read(home.join(RULES_FILE)).unwrap(),
            b"# Rules\n- \xff\xfe\n"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(CREW_FILE)).unwrap(),
            crew_file("Green", t)
        );
    }

    #[test]
    fn a_home_made_before_its_template_keeps_the_rules_written_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("c1");
        // The plain home, and a rule the lead saved from its kickoff.
        crate::hive::ensure_home(&home, "Green").unwrap();
        std::fs::write(home.join(RULES_FILE), "# Rules for Green\n- Only main.\n").unwrap();
        let t = find("ci-failures").unwrap();
        assert!(seed_home(&home, "Green", t).unwrap(), "its timers are next");
        assert_eq!(
            std::fs::read_to_string(home.join(RULES_FILE)).unwrap(),
            "# Rules for Green\n- Only main.\n",
            "a file with rules is left alone"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(CREW_FILE)).unwrap(),
            crew_file("Green", t),
            "the plain one is seeded"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(SEEDED_FILE)).unwrap(),
            "ci-failures"
        );
    }
}
