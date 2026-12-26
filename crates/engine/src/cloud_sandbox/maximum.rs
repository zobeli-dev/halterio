//! No limits, a setting and a warning (docs/design/cloud-providers.md §5):
//! what a run says when agents already run as many machines as the person
//! lets them, and when many run. The agent and the person read different
//! words for the first: the agent what it can do instead, the person that
//! the number is their own.

use halterio_proto::cloud_sandbox::SandboxView;

use super::edge::{self, EdgeError};

/// Why a run didn't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refusal {
    /// The tool's answer.
    pub agent: String,
    /// The session's record, which every device shows.
    pub person: String,
}

impl From<String> for Refusal {
    fn from(text: String) -> Self {
        Self {
            person: text.clone(),
            agent: text,
        }
    }
}

impl From<&str> for Refusal {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl From<&EdgeError> for Refusal {
    fn from(error: &EdgeError) -> Self {
        let agent = super::edge_message(error);
        let person = if error.at_agent_maximum() {
            person_message(error)
        } else {
            agent.clone()
        };
        Self { agent, person }
    }
}

/// An edge refusal of what a person asked for themselves (a Start in an
/// app): nothing in it is meant for an agent.
pub(super) fn person_message(error: &EdgeError) -> String {
    if !error.at_agent_maximum() {
        return if error.is("sandbox_limit") {
            edge::limit_message(error)
        } else {
            error.message.clone()
        };
    }
    // The edge's own sentence says all of this.
    let said = error.body["message"].as_str().map_or("", str::trim);
    if !said.is_empty() {
        return said.to_string();
    }
    let most = match error.body["maximum"].as_u64() {
        Some(1) => "Agents may run 1 machine at once, and it is busy.".to_string(),
        Some(most) => format!("Agents may run {most} machines at once, and all of them are busy."),
        None => "Agents already run as many machines as you let them.".into(),
    };
    format!("{most} That is your own setting: How agents use Cloud, on the Cloud page of Settings.")
}

/// The same for the agent: whose number it is, what is busy, and what to do
/// instead.
pub(super) fn agent_message(error: &EdgeError) -> String {
    let most = match error.body["maximum"].as_u64() {
        Some(1) => "The user lets agents run 1 Cloud machine at once, and it is busy".to_string(),
        Some(most) => format!(
            "The user lets agents run at most {most} Cloud machines at once, and all of them are busy"
        ),
        None => "Agents already run as many Cloud machines as the user lets them".into(),
    };
    let running = edge::running_sessions(error);
    let list = if running.is_empty() {
        String::new()
    } else {
        format!(": {}", running.join(", "))
    };
    format!(
        "{most}{list}. This is the user’s own setting, not a fault. Stop the sandboxes of this \
         session you are done with (sandbox_release), wait for one to finish and try again, or \
         run the command on this computer instead. If the work really needs more, ask the user \
         to raise the number in Settings → Cloud, under How agents use Cloud."
    )
}

/// What getting a sandbox ready has to say in the run's result.
#[derive(Debug, Default)]
pub(super) struct Notes {
    pub steps: Vec<String>,
    /// Many machines run since this run made or woke one: the edge's words.
    pub warning: Option<String>,
}

impl Notes {
    /// Take the warning off an edge answer, so it isn't kept with the
    /// sandbox after it stopped being true.
    pub fn heed(&mut self, view: &mut SandboxView) {
        if let Some(warning) = view.warning.take().filter(|w| !w.trim().is_empty()) {
            self.warning = Some(warning);
        }
    }

    /// `next`, and what to do about the warning.
    pub fn with_warning(&self, next: String) -> String {
        const MANY: &str = "Many machines are running, and the user asked to be warned \
            (`warning`; it speaks to them). Release the sandboxes you are done with \
            (sandbox_release), and tell the user if the work needs this many.";
        match (&self.warning, next.is_empty()) {
            (None, _) => next,
            (Some(_), true) => MANY.into(),
            (Some(_), false) => format!("{next} {MANY}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = "Agents may run 2 machines at once, and both are busy. That is your own setting, on the Cloud page of Settings.";

    fn refused(body: serde_json::Value) -> EdgeError {
        edge::refusal(409, body.to_string().as_bytes())
    }

    #[test]
    fn at_the_maximum_the_agent_and_the_person_read_their_own_words() {
        let error = refused(serde_json::json!({
            "error": "sandbox_limit", "code": "agent_maximum", "message": SAID,
            "maximum": 2, "running": 2,
        }));
        let refusal = Refusal::from(&error);
        assert_eq!(refusal.person, SAID);
        for part in [
            "at most 2 Cloud machines",
            "the user’s own setting",
            "sandbox_release",
            "on this computer instead",
            "How agents use Cloud",
        ] {
            assert!(refusal.agent.contains(part), "{part}: {}", refusal.agent);
        }

        // The sessions that hold them, where the edge names them.
        let named = Refusal::from(&refused(serde_json::json!({
            "error": "sandbox_limit", "code": "agent_maximum", "maximum": 1,
            "running": [{"id": "sb-1", "sessionTitle": "Fix CI", "hostName": "MacBook"}],
        })));
        assert!(
            named.agent.contains("busy: “Fix CI” on MacBook."),
            "{}",
            named.agent
        );
        assert!(!named.agent.contains("sb-1"));
        // Without a sentence of the edge's: whose setting it is, all the same.
        assert!(
            named.person.contains("your own setting"),
            "{}",
            named.person
        );
        assert!(!named.person.contains("sandbox_release"));
    }

    #[test]
    fn an_older_edges_limit_reads_as_it_did() {
        let error = refused(serde_json::json!({
            "error": "sandbox_limit", "limit": 16, "running": [],
        }));
        let refusal = Refusal::from(&error);
        assert!(
            refusal
                .agent
                .starts_with("The 16 sandboxes that may run at once")
        );
        assert_eq!(refusal.agent, refusal.person);
    }

    #[test]
    fn a_warning_is_said_once_and_not_kept_with_the_sandbox() {
        let mut notes = Notes::default();
        assert_eq!(notes.with_warning("Done.".into()), "Done.");
        let mut view = SandboxView {
            warning: Some("9 machines are running in your Boat account.".into()),
            ..Default::default()
        };
        notes.heed(&mut view);
        assert_eq!(view.warning, None);
        notes.heed(&mut view);
        assert!(notes.warning.is_some());
        assert!(
            notes
                .with_warning(String::new())
                .contains("sandbox_release")
        );
        assert!(notes.with_warning("Done.".into()).starts_with("Done. Many"));
    }
}
