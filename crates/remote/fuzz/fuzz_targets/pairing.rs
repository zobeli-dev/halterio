#![no_main]
//! The JSON a paired-to-be client sends (`PairRequest`) and the JSON a host
//! answers (`PairResult`): decoding never panics, a request the host accepts
//! has clean labels and no opt-in scope pre-checked, and a client holding a
//! QR never keeps a credential for a host other than the one it pinned.

use std::sync::LazyLock;

use halterio_remote::{
    Identity, Offer, PairRequest, PairResult, PairingClient, PairingHost, Scope, Via,
};
use libfuzzer_sys::fuzz_target;

static HOST: LazyLock<Identity> = LazyLock::new(|| Identity::from_private([2; 32]));
const NOW: u64 = 1_800_000_000;

fuzz_target!(|data: &[u8]| {
    if let Ok(request) = serde_json::from_slice::<PairRequest>(data) {
        let mut pairing = PairingHost::new();
        pairing
            .begin(&HOST, "host-1", "Desk", vec!["10.0.0.2:28655".into()], NOW)
            .unwrap();
        let key = pairing.psk(Via::Qr, NOW).unwrap();
        if let Ok(pending) = pairing.submit(key.offer, Via::Qr, [7; 32], request, NOW) {
            for label in [&pending.name, &pending.platform, &pending.app_version] {
                assert!(!label.is_empty() && label.len() <= 64, "{label:?}");
                assert!(!label.chars().any(char::is_control), "{label:?}");
                assert_eq!(label.trim(), label);
            }
            assert!(!pending.suggested_scopes.contains(Scope::Terminal));
            assert!(!pending.suggested_scopes.contains(Scope::Admin));
        }
    }
    if let Ok(result) = serde_json::from_slice::<PairResult>(data) {
        let mut pairing = PairingHost::new();
        let ticket = pairing.begin(&HOST, "host-1", "Desk", vec![], NOW).unwrap();
        let offer = Offer::parse(&ticket.uri).unwrap();
        let client = PairingClient::Offer(offer);
        // An authenticated host key that isn't the pinned one never pairs.
        assert!(
            client
                .clone()
                .finish([3; 32], "10.0.0.2:1", result.clone())
                .is_err()
        );
        if let Ok(paired) = client.finish(*HOST.public_key(), "10.0.0.2:1", result) {
            assert_eq!(paired.device_id, "host-1");
            assert!(!paired.name.is_empty() && paired.name.len() <= 128);
        }
    }
});
