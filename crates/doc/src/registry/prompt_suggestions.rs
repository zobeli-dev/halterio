//! The "suggest the next prompt" switch (docs/design/prompt-suggestions.md)
//! in the `preferences` row `promptSuggestions`. LWW, and any device may
//! write it.

use super::*;
use halterio_proto::prompt_suggestion::{
    PROMPT_SUGGESTION_PREFERENCES_ID, PromptSuggestionPreferences,
};

impl RegistryDoc {
    pub fn prompt_suggestion_preferences(&self) -> PromptSuggestionPreferences {
        let on = self
            .overlay_row(KIND_PREFERENCES, PROMPT_SUGGESTION_PREFERENCES_ID)
            .and_then(|row| row.fields.get("on").and_then(Value::as_bool))
            .unwrap_or(true);
        PromptSuggestionPreferences { on }
    }

    /// "Suggest the next prompt".
    pub fn set_prompt_suggestions(&mut self, on: bool) {
        self.write(
            KIND_PREFERENCES,
            PROMPT_SUGGESTION_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("on", json!(on))]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_defaults_on_and_survives_a_round_trip() {
        let mut doc = RegistryDoc::new("dev-a");
        assert!(doc.prompt_suggestion_preferences().on);
        doc.set_prompt_suggestions(false);
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert!(!again.prompt_suggestion_preferences().on);
    }
}
