//! Agent catalog helpers for the new-session composer: an agent's display
//! name for the placeholder, and a ready fixture catalog for captures and
//! tests. Choosing an agent happens in the model picker's rail
//! (pickers/panel.rs).

use gpui::Context;
use halterio_engine::registry::HarnessDescriptor;
use halterio_proto::HarnessId;

use super::Pickers;
use crate::popover;

impl Pickers {
    /// An agent's display name: the catalog's, else the provider table's.
    pub(crate) fn agent_name(&self, harness: HarnessId) -> Option<String> {
        if let Some(descriptor) = self
            .harnesses
            .ready()
            .and_then(|list| list.iter().find(|d| d.id == harness))
        {
            return Some(descriptor.name.clone());
        }
        halterio_proto::providers::PROVIDERS
            .iter()
            .find(|(provider, _, _)| *provider == harness)
            .map(|(_, name, _)| (*name).to_string())
    }

    /// Fixtures and tests: a ready catalog of `agents` (id, name) on the
    /// target computer, each with one model. Claude's model carries its real
    /// ladder and switches (Fast Mode, Ultracode).
    #[doc(hidden)]
    pub fn fixture_agent_catalog(
        &mut self,
        agents: &[(HarnessId, &str, &str)],
        cx: &mut Context<Self>,
    ) {
        let descriptors: Vec<HarnessDescriptor> = agents
            .iter()
            .map(|(id, name, _)| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": name, "installed": true, "enabled": true,
                    "supportsSteering": false, "steeringMode": "step-boundary",
                    "reasoningLevels": [],
                }))
                .unwrap()
            })
            .collect();
        self.harnesses = popover::Loadable::Ready(descriptors);
        self.harnesses_stale = false;
        self.stale_models.clear();
        for (id, _, model) in agents {
            let row = if *id == HarnessId::ClaudeCode {
                let switch = |id: &str, label: &str| {
                    serde_json::json!({
                        "id": id, "label": label, "defaultChoice": "off",
                        "choices": [{"id": "off", "label": "Off"}, {"id": "on", "label": "On"}],
                    })
                };
                serde_json::json!({
                    "id": model, "label": model,
                    "reasoningLevels": ["low", "medium", "high", "xhigh", "max", "ultrathink"],
                    "options": [switch("fastMode", "Fast Mode"), switch("ultracode", "Ultracode")],
                })
            } else {
                serde_json::json!({"id": model, "label": model, "reasoningLevels": ["low", "medium", "high"]})
            };
            self.models.insert(
                *id,
                popover::Loadable::Ready(serde_json::from_value(serde_json::json!([row])).unwrap()),
            );
        }
        self.catalog_rev += 1;
        cx.notify();
    }
}
