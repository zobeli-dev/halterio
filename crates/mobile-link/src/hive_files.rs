//! A bug's home on the phones: what a file's card says beside its name
//! ("report · 30m", "playbook", H17) and a tidied `NOTES.md` (H14, "Tidied
//! today · 18 KB → 7 KB"), in the desktop's words (`shell/hive/overview.rs`
//! `card_note`, `shell/hive/tidy.rs`). The phone passes its clock and its
//! offset from UTC, so "today" is the person's today.

use chrono::{DateTime, FixedOffset, TimeZone, Utc};

use crate::hive::{HiveFileKind, HiveHomeFile, HiveTidy};

/// A size as a person reads it: "18 KB", "under 1 KB".
fn kb(bytes: u64) -> String {
    if bytes < 1024 {
        "under 1 KB".into()
    } else {
        format!("{} KB", (bytes + 512) / 1024)
    }
}

/// The phone's zone, from its offset in minutes (east of UTC positive).
fn zone(utc_offset_minutes: i32) -> FixedOffset {
    FixedOffset::east_opt(utc_offset_minutes.saturating_mul(60))
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"))
}

/// `now_ms` in the phone's zone.
fn local_now(now_ms: i64, utc_offset_minutes: i32) -> DateTime<FixedOffset> {
    DateTime::<Utc>::from_timestamp_millis(now_ms)
        .unwrap_or_default()
        .with_timezone(&zone(utc_offset_minutes))
}

/// "today", "yesterday" or "3d ago", by the person's dates.
fn when(tidied: &HiveTidy, now: DateTime<FixedOffset>) -> String {
    let Some(at) = now.timezone().timestamp_millis_opt(tidied.at_ms).single() else {
        return "today".into();
    };
    match (now.date_naive() - at.date_naive()).num_days() {
        ..=0 => "today".into(),
        1 => "yesterday".into(),
        n => format!("{n}d ago"),
    }
}

/// A tidied `NOTES.md` card's first line: "Tidied today · 18 KB → 7 KB".
/// `None` for any other file.
#[uniffi::export]
pub fn hive_tidy_line(file: HiveHomeFile, now_ms: i64, utc_offset_minutes: i32) -> Option<String> {
    let tidied = file.tidied?;
    Some(format!(
        "Tidied {} · {} → {}",
        when(&tidied, local_now(now_ms, utc_offset_minutes)),
        kb(tidied.before),
        kb(tidied.after)
    ))
}

/// What a file's card says beside its name: "report · 30m", "playbook ·
/// 2d", "4h" for one of the bug's own, with the tidy-up after it ("4h ·
/// tidied today"). Empty when there's nothing to say.
#[uniffi::export]
pub fn hive_card_note(file: HiveHomeFile, now_ms: i64, utc_offset_minutes: i32) -> String {
    let age = (file.modified_ms > 0).then(|| crate::hive::age(file.modified_ms, now_ms));
    let word = match file.kind {
        HiveFileKind::Own => None,
        HiveFileKind::Report => Some("report"),
        HiveFileKind::Playbook => Some("playbook"),
    };
    let note = match (word, age) {
        (Some(word), Some(age)) => format!("{word} · {age}"),
        (Some(word), None) => word.to_owned(),
        (None, Some(age)) => age,
        (None, None) => String::new(),
    };
    let Some(tidied) = file.tidied else {
        return note;
    };
    let tidy = format!(
        "tidied {}",
        when(&tidied, local_now(now_ms, utc_offset_minutes))
    );
    if note.is_empty() {
        tidy
    } else {
        format!("{note} · {tidy}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::parse_hive_home;

    /// 2026-11-24 10:00 UTC.
    const NOW: i64 = 1_795_514_400_000;
    const HOUR: i64 = 3_600_000;

    fn home() -> Vec<HiveHomeFile> {
        parse_hive_home(
            serde_json::json!({
                "home": "/h",
                "files": [
                    {"name": "NOTES.md", "bytes": 7000, "modifiedMs": NOW - 4 * HOUR, "preview": "# Notes",
                     "tidied": {"atMs": NOW - 2 * HOUR, "before": 18 * 1024 + 100, "after": 7 * 1024}},
                    {"name": "RULES.md", "bytes": 10, "modifiedMs": NOW - 4 * HOUR},
                    {"name": "reports/fix-login-abcd1234.md", "bytes": 10, "modifiedMs": NOW - 30 * 60_000},
                    {"name": "playbooks/release/SKILL.md", "bytes": 10, "modifiedMs": 0},
                ],
            })
            .to_string(),
        )
        .unwrap()
        .files
    }

    fn named(name: &str) -> HiveHomeFile {
        home().into_iter().find(|file| file.name == name).unwrap()
    }

    #[test]
    fn cards_say_what_kind_and_how_old() {
        assert_eq!(hive_card_note(named("RULES.md"), NOW, 0), "4h");
        assert_eq!(
            hive_card_note(named("reports/fix-login-abcd1234.md"), NOW, 0),
            "report · 30m"
        );
        let playbook = named("playbooks/release/SKILL.md");
        assert_eq!(playbook.title, "release");
        assert_eq!(playbook.kind, HiveFileKind::Playbook);
        assert_eq!(hive_card_note(playbook, NOW, 0), "playbook");
        assert_eq!(hive_tidy_line(named("RULES.md"), NOW, 0), None);
    }

    #[test]
    fn a_tidied_notes_card_says_when_and_how_much() {
        let notes = named("NOTES.md");
        assert_eq!(
            hive_tidy_line(notes.clone(), NOW, 0).as_deref(),
            Some("Tidied today · 18 KB → 7 KB")
        );
        assert_eq!(hive_card_note(notes.clone(), NOW, 0), "4h · tidied today");
        // Fourteen hours east it is midnight of the 25th, and 08:00 UTC
        // was 22:00 on the 24th.
        assert_eq!(
            hive_card_note(notes.clone(), NOW, 14 * 60),
            "4h · tidied yesterday"
        );
        let mut older = notes;
        older.tidied = Some(HiveTidy {
            at_ms: NOW - 3 * 24 * HOUR,
            before: 900,
            after: 1024,
        });
        assert_eq!(
            hive_tidy_line(older.clone(), NOW, 0).as_deref(),
            Some("Tidied 3d ago · under 1 KB → 1 KB")
        );
        older.modified_ms = 0;
        assert_eq!(hive_card_note(older, NOW, 0), "tidied 3d ago");
    }
}
