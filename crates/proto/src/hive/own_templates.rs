//! Templates of the person's own (H18, docs/design/hive.md §4): a bug saved
//! as something new bugs can start from. Its name, what it is for and the
//! rules it had then; no timer, no face and no memory.
//!
//! Synced, in `preferences` rows `hive-template:<id>`, so every device
//! offers them. A host reads the row the first time it makes the new bug's
//! home, as it does a built-in template. One with a registry of its own
//! (paired over Direct Link) never sees the row: the first message carries
//! the rules, and the lead saves them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{PURPOSE_CHARS, clean_purpose, rule_lines};

/// Prefix of the `preferences` rows.
pub const OWN_TEMPLATE_PREFIX: &str = "hive-template:";
/// How an own template's id starts, so it is never a built-in one's.
pub const OWN_ID_PREFIX: &str = "my-";

pub const OWN_NAME_CHARS: usize = 60;
pub const OWN_DESCRIPTION_CHARS: usize = 120;
/// Rules and crew rules, together: how many, how long, how much. A row is
/// an index entry (16 KiB an op at the edge).
pub const OWN_RULE_LINES: usize = 40;
pub const OWN_RULE_CHARS: usize = 400;
pub const OWN_RULE_BYTES: usize = 10 * 1024;
/// How many one account may keep.
pub const MAX_OWN_TEMPLATES: usize = 30;

pub const OWN_TOO_LONG: &str =
    "These rules are too long for a template: at most 40 lines and 10 KB. Shorten them first.";

/// One of the person's templates, as its row holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnTemplate {
    /// `my-` and lowercase letters, digits and `-`: a bug's row keeps it as
    /// its `template` ([`super::templates::valid_id`]).
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub crew: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// Whether `id` can be an own template's.
pub fn valid_own_id(id: &str) -> bool {
    id.strip_prefix(OWN_ID_PREFIX).is_some_and(|rest| !rest.is_empty())
        && super::templates::valid_id(id)
}

fn one_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(max).collect::<String>().trim_end().to_owned()
}

/// The rules of a `RULES.md` or `CREW.md`, a line each without its list
/// mark: what a template saved from a bug keeps of the file.
pub fn rules_of(file: &str) -> Vec<String> {
    rule_lines(file)
        .map(|line| {
            line.trim_start()
                .trim_start_matches(['-', '*', '+', '•'])
                .trim()
                .to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn clean_rules(rules: &[String]) -> Result<Vec<String>, String> {
    let mut clean: Vec<String> = Vec::new();
    for rule in rules {
        let rule = rule.split_whitespace().collect::<Vec<_>>().join(" ");
        if rule.is_empty() || clean.contains(&rule) {
            continue;
        }
        if rule.chars().count() > OWN_RULE_CHARS {
            return Err(OWN_TOO_LONG.into());
        }
        clean.push(rule);
    }
    Ok(clean)
}

impl OwnTemplate {
    /// Tidied as a row keeps it, or why it can't be kept. Rules are never
    /// cut: half a rule is another rule.
    pub fn validate(&self) -> Result<Self, String> {
        if !valid_own_id(&self.id) {
            return Err("Invalid template".into());
        }
        let name = one_line(&self.name, OWN_NAME_CHARS);
        if name.is_empty() {
            return Err("Give the template a name.".into());
        }
        let rules = clean_rules(&self.rules)?;
        let crew = clean_rules(&self.crew)?;
        if rules.len() + crew.len() > OWN_RULE_LINES
            || rules.iter().chain(&crew).map(String::len).sum::<usize>() > OWN_RULE_BYTES
        {
            return Err(OWN_TOO_LONG.into());
        }
        Ok(Self {
            id: self.id.clone(),
            name,
            description: one_line(&self.description, OWN_DESCRIPTION_CHARS),
            purpose: clean_purpose(&self.purpose).unwrap_or_default(),
            rules,
            crew,
            created_at: self.created_at,
        })
    }

    /// What the bug made from it is for, when it says.
    pub fn purpose(&self) -> Option<&str> {
        (!self.purpose.is_empty()).then_some(self.purpose.as_str())
    }
}

const _: () = assert!(PURPOSE_CHARS <= 200);

#[cfg(test)]
mod tests {
    use super::super::templates::{own_crew_file, own_kickoff_prompt, own_rules_file};
    use super::*;

    fn own() -> OwnTemplate {
        OwnTemplate {
            id: "my-0a1b".into(),
            name: " Shop\nkeeper ".into(),
            description: "Keeps the shop green".into(),
            purpose: "“Keep the shop green”".into(),
            rules: vec!["Never push.".into(), " ".into(), "Never push.".into(), "Ask  first.".into()],
            crew: vec!["Run the tests.".into()],
            created_at: DateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_template_is_tidied_and_its_rules_are_never_cut() {
        let clean = own().validate().unwrap();
        assert_eq!(clean.name, "Shop keeper");
        assert_eq!(clean.purpose(), Some("Keep the shop green"));
        assert_eq!(clean.rules, ["Never push.", "Ask first."]);
        assert_eq!(clean.validate().unwrap(), clean);
        let bad = |change: fn(&mut OwnTemplate)| {
            let mut t = own();
            change(&mut t);
            t.validate().unwrap_err()
        };
        assert_eq!(bad(|t| t.rules = vec!["x".repeat(401)]), OWN_TOO_LONG);
        assert_eq!(bad(|t| t.crew = (0..41).map(|n| format!("Rule {n}")).collect()), OWN_TOO_LONG);
        assert_eq!(
            bad(|t| t.rules = (0..39).map(|n| format!("{n} {}", "é".repeat(150))).collect()),
            OWN_TOO_LONG
        );
        assert!(!bad(|t| t.name = "  ".into()).is_empty());
        for id in ["qa-tester", "my-", "my-A", "", "my-x/y"] {
            assert!(!valid_own_id(id), "{id:?}");
        }
        assert!(super::super::templates::TEMPLATES.iter().all(|t| !valid_own_id(t.id)));
    }

    #[test]
    fn a_file_gives_its_rules_and_a_new_bug_gets_them_back() {
        let file = "# Rules for Shop\n\n- Never push.\n* Ask first.\nPlain line\n- \n";
        assert_eq!(rules_of(file), ["Never push.", "Ask first.", "Plain line"]);
        let t = own().validate().unwrap();
        assert_eq!(
            own_rules_file("Till", &t),
            "# Rules for Till\n- Never push.\n- Ask first.\n"
        );
        assert_eq!(rules_of(&own_rules_file("Till", &t)), t.rules);
        assert_eq!(rules_of(&own_crew_file("Till", &t)), t.crew);
        let kickoff = own_kickoff_prompt("Till", &t, None);
        assert!(super::super::is_kickoff(&kickoff));
        assert!(kickoff.contains("from the person’s “Shop keeper” template"));
        assert!(kickoff.contains("You are for this: Keep the shop green\n"));
        assert!(kickoff.contains("- Never push.\n- Ask first.\n"));
        assert!(!kickoff.contains("timer"));
        let bare = OwnTemplate { purpose: String::new(), rules: vec![], ..t };
        let kickoff = own_kickoff_prompt("Till", &bare, None);
        assert!(!kickoff.contains("You are for this"));
        assert!(kickoff.contains("what you are for"));
    }
}
