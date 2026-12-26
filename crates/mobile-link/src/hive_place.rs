//! Where a bug lives, and a bug whose computer is away, on the phones
//! (docs/design/hive.md §4 and §6), in the desktop's words
//! (`shell/hive/host_line.rs`, `away.rs`):
//!
//! - [`hive_host_line`]: "Lives on Studio · offline · crew on Studio and
//!   the Cloud computer", under the bug's name in its Overview.
//! - [`hive_away_line`]: a row's line while its computer is asleep or
//!   offline: "Asleep on the Cloud computer · 2 reports wait".
//! - [`hive_reach_text`]: what happens to a message meanwhile.
//!
//! The app names the places: a phone is never "this computer", so a place
//! is a computer's name, "the Cloud computer" while the account has only
//! one, or "another computer".

/// The crew's places named before " and N more".
const PLACES_NAMED: usize = 2;

/// Why a bug's computer can't be reached now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HiveAway {
    /// A Cloud computer that stopped: a send wakes it.
    Asleep,
    /// A Cloud computer starting or being woken.
    Waking,
    /// Any other computer: asleep or switched off, the phone can't tell.
    Offline,
}

/// What happens to what the person sends a bug whose computer is away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HiveReach {
    /// A Cloud computer: the send (or a timer that is due) wakes it.
    WakesOnSend,
    /// A computer of the person's Halterio account: a queued message runs
    /// when it's back.
    RunsWhenBack,
    /// Paired over Direct Link only: nothing reaches it until it's back.
    Unreachable,
}

/// A bug row's line, what needs the person first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveLine {
    pub attention: Option<String>,
    pub quiet: Option<String>,
}

/// "a", "a and b", "a, b and c", "a, b and 2 more".
fn join(places: &[String]) -> String {
    match places {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] if places.len() <= PLACES_NAMED + 1 => {
            format!("{} and {last}", head.join(", "))
        }
        _ => format!(
            "{} and {} more",
            places[..PLACES_NAMED].join(", "),
            places.len() - PLACES_NAMED
        ),
    }
}

/// The word after where the bug lives while its computer is away.
fn away_word(away: HiveAway) -> &'static str {
    match away {
        HiveAway::Asleep => "asleep",
        HiveAway::Waking => "waking",
        HiveAway::Offline => "offline",
    }
}

/// Where a bug lives (`home`, a place) and where its live crew run (`crew`,
/// a place each, repeats allowed): "Lives on Studio", "Lives on Studio ·
/// crew there too", "Lives on Studio · crew on Studio and Attic". With
/// `away`, its computer's state follows its place: "Lives on Studio ·
/// offline · …".
#[uniffi::export]
pub fn hive_host_line(home: String, crew: Vec<String>, away: Option<HiveAway>) -> String {
    let mut line = format!("Lives on {home}");
    if let Some(away) = away {
        line.push_str(" · ");
        line.push_str(away_word(away));
    }
    if crew.is_empty() {
        return line;
    }
    let mut others: Vec<String> = Vec::new();
    let mut home_too = false;
    for at in crew {
        if at == home {
            home_too = true;
        } else if !others.contains(&at) {
            others.push(at);
        }
    }
    if others.is_empty() {
        line.push_str(" · crew there too");
        return line;
    }
    others.sort();
    let places: Vec<String> = home_too
        .then(|| home.clone())
        .into_iter()
        .chain(others)
        .collect();
    line.push_str(" · crew on ");
    line.push_str(&join(&places));
    line
}

/// A bug row's line while its computer (`computer`, a place) is `away`
/// (desktop `away::away_line`): what needs the person stays; the rest,
/// stale while the computer is away, becomes where it is and what waits.
/// `message_waits`: the person's message is queued for it; `reports`: crew
/// that finished elsewhere since its last message. A paused bug (H11) says
/// "Paused · " first, without its held count (only its computer counts it).
#[uniffi::export]
pub fn hive_away_line(
    line: HiveLine,
    away: HiveAway,
    computer: String,
    message_waits: bool,
    reports: u32,
    paused: bool,
) -> HiveLine {
    let mut quiet = match away {
        HiveAway::Asleep => format!("Asleep on {computer}"),
        HiveAway::Waking => format!("Waking {computer}…"),
        HiveAway::Offline => {
            let mut chars = computer.chars();
            let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
            format!("{}{} is offline", first.unwrap_or_default(), chars.as_str())
        }
    };
    let reports_words = match reports {
        0 => None,
        1 => Some("1 report".to_owned()),
        n => Some(format!("{n} reports")),
    };
    match (message_waits, reports_words) {
        (true, Some(words)) => quiet.push_str(&format!(" · your message and {words} wait")),
        (true, None) => quiet.push_str(" · your message waits"),
        (false, Some(words)) if reports == 1 => quiet.push_str(&format!(" · {words} waits")),
        (false, Some(words)) => quiet.push_str(&format!(" · {words} wait")),
        (false, None) => {}
    }
    // When the bug asks a question, the crew's needs ("2 more need you")
    // sit in the quiet part: they still need the person. A paused bug's
    // line has them before "Paused" (`hive_rows`).
    let quiet = match line.quiet.as_deref().and_then(needs_part) {
        Some(needs) => format!("{needs} · {quiet}"),
        None => quiet,
    };
    let quiet = if paused {
        format!("Paused · {quiet}")
    } else {
        quiet
    };
    HiveLine {
        attention: line.attention,
        quiet: Some(quiet),
    }
}

/// The needs a row's quiet part leads with when the bug asks a question
/// itself: "2 more need you", also in front of "· Paused" (desktop
/// `paused::needs_part`).
pub(crate) fn needs_part(quiet: &str) -> Option<&str> {
    let first = quiet.split(" · ").next()?;
    (first.ends_with("need you") || first.ends_with("needs you")).then_some(first)
}

/// What happens to a message sent to a bug whose computer is away.
#[uniffi::export]
pub fn hive_reach_text(reach: HiveReach) -> String {
    match reach {
        HiveReach::WakesOnSend => "It wakes when you send it a message or a timer is due.",
        HiveReach::RunsWhenBack => "What you send runs when it’s back, within a day.",
        HiveReach::Unreachable => "Messages can’t reach it until it’s back.",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_host_line_names_where_the_bug_and_its_crew_are() {
        let line = |home: &str, crew: &[&str]| hive_host_line(home.into(), places(crew), None);
        assert_eq!(line("Studio", &[]), "Lives on Studio");
        assert_eq!(line("Studio", &["Studio", "Studio"]), "Lives on Studio · crew there too");
        assert_eq!(
            line("Studio", &["Studio", "Attic"]),
            "Lives on Studio · crew on Studio and Attic"
        );
        // The bug's place first, the others sorted.
        assert_eq!(
            line("Studio", &["Loft", "Attic", "Studio"]),
            "Lives on Studio · crew on Studio, Attic and Loft"
        );
        assert_eq!(
            line("Studio", &["Loft", "Den", "Attic", "Studio"]),
            "Lives on Studio · crew on Studio, Attic and 2 more"
        );
        assert_eq!(
            line("the Cloud computer", &["Den"]),
            "Lives on the Cloud computer · crew on Den"
        );
        assert_eq!(
            hive_host_line("Studio".into(), places(&["Studio"]), Some(HiveAway::Offline)),
            "Lives on Studio · offline · crew there too"
        );
        assert_eq!(
            hive_host_line("the Cloud computer".into(), Vec::new(), Some(HiveAway::Asleep)),
            "Lives on the Cloud computer · asleep"
        );
    }

    fn line(attention: Option<&str>, quiet: Option<&str>) -> HiveLine {
        HiveLine {
            attention: attention.map(str::to_owned),
            quiet: quiet.map(str::to_owned),
        }
    }

    #[test]
    fn an_away_row_says_where_it_is_and_what_waits() {
        let away = |l: HiveLine, away, computer: &str, message, reports, paused| {
            hive_away_line(l, away, computer.into(), message, reports, paused)
        };
        assert_eq!(
            away(line(None, Some("3 running")), HiveAway::Offline, "studio", false, 0, false),
            line(None, Some("Studio is offline"))
        );
        assert_eq!(
            away(line(Some("1 needs you"), Some("3 running")), HiveAway::Asleep, "the Cloud computer", false, 2, false),
            line(Some("1 needs you"), Some("Asleep on the Cloud computer · 2 reports wait"))
        );
        assert_eq!(
            away(line(None, None), HiveAway::Waking, "Box", true, 0, false),
            line(None, Some("Waking Box… · your message waits"))
        );
        assert_eq!(
            away(line(None, None), HiveAway::Offline, "Studio", true, 1, false),
            line(None, Some("Studio is offline · your message and 1 report wait"))
        );
        assert_eq!(
            away(line(None, None), HiveAway::Offline, "Studio", false, 1, false),
            line(None, Some("Studio is offline · 1 report waits"))
        );
        // A question's crew count stays first.
        assert_eq!(
            away(line(Some("Answer its question"), Some("2 more need you")), HiveAway::Offline, "Studio", false, 0, false),
            line(Some("Answer its question"), Some("2 more need you · Studio is offline"))
        );
        // Paused: "Paused" first, the held count left out.
        assert_eq!(
            away(line(None, Some("Paused · 3 waiting")), HiveAway::Offline, "Studio", false, 0, true),
            line(None, Some("Paused · Studio is offline"))
        );
        // Paused while it asks and a crew session waits: the need stays.
        assert_eq!(
            away(
                line(Some("Answer its question"), Some("2 more need you · Paused · 1 waiting")),
                HiveAway::Offline,
                "Studio",
                false,
                0,
                true
            ),
            line(Some("Answer its question"), Some("Paused · 2 more need you · Studio is offline"))
        );
    }

    #[test]
    fn each_reach_says_what_a_send_does() {
        assert_eq!(
            hive_reach_text(HiveReach::WakesOnSend),
            "It wakes when you send it a message or a timer is due."
        );
        assert_eq!(
            hive_reach_text(HiveReach::RunsWhenBack),
            "What you send runs when it’s back, within a day."
        );
        assert_eq!(
            hive_reach_text(HiveReach::Unreachable),
            "Messages can’t reach it until it’s back."
        );
    }
}
