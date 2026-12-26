//! The "retry turns that fail on provider errors" switch (IM20, turn
//! reliability) in the `preferences` row `turnRetry`. LWW, and any device may
//! write it.

use super::*;
use halterio_proto::turn_retry::{TURN_RETRY_PREFERENCES_ID, TurnRetryPreferences};

impl RegistryDoc {
    pub fn turn_retry_preferences(&self) -> TurnRetryPreferences {
        let on = self
            .overlay_row(KIND_PREFERENCES, TURN_RETRY_PREFERENCES_ID)
            .and_then(|row| row.fields.get("on").and_then(Value::as_bool))
            .unwrap_or(true);
        TurnRetryPreferences { on }
    }

    /// "Retry turns that fail on provider errors".
    pub fn set_turn_retry(&mut self, on: bool) {
        self.write(
            KIND_PREFERENCES,
            TURN_RETRY_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("on", json!(on))]),
        );
    }
}
