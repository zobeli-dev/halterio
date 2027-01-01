//! A signed-in phone reaching a Cloud computer by itself (MC2), without a
//! phone: ask the edge for the account's Cloud computers, pair with the
//! running one through the offer the edge has it make, resume over Direct
//! Link at the address the edge gave, and run a session there.
//!
//! `scripts/mobile/live-account-cloud.sh` builds what this needs: a local
//! engine as the "Cloud computer" and a fake edge that lists it and runs its
//! `remote pair --approve`.
//!
//! ```sh
//! cargo run -p halterio-mobile-link --example account-cloud-live -- http://127.0.0.1:<port> rig-user rig-org
//! ```
//!
//! Exits non-zero when a step fails.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_mobile_link::{
    Account, AccountRoute, PairedRoute, PairingDevice, StreamListener, connect_computer, public_key,
};

struct Collect(Mutex<Vec<String>>);

impl StreamListener for Collect {
    fn on_item(&self, json: String) {
        self.0.lock().unwrap().push(json);
    }
    fn on_end(&self, _error: Option<String>) {}
}

fn random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the OS random source");
}

fn id() -> String {
    let mut bytes = [0u8; 16];
    random(&mut bytes);
    format!("{:032x}", u128::from_le_bytes(bytes))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let edge = args
        .next()
        .ok_or("usage: account-cloud-live <edge> <user> <org>")?;
    let user = args.next().unwrap_or_else(|| "rig-user".into());
    let org = args.next().unwrap_or_else(|| "rig-org".into());
    let account = Account::dev(edge, user, org);

    let list: serde_json::Value = serde_json::from_str(&account.cloud_computers().await?)?;
    println!("cloud: {list}");
    assert_eq!(list["available"], true);
    let computer = list["computers"]
        .as_array()
        .and_then(|all| all.iter().find(|c| c["state"] == "ready"))
        .ok_or("no Cloud computer is running")?
        .clone();
    let computer_id = computer["id"]
        .as_str()
        .ok_or("a computer without an id")?
        .to_string();

    // The phone's own key, as the Keychain or Keystore would hold it.
    let mut key = vec![0u8; 32];
    random(&mut key);
    let device = PairingDevice {
        // The edge takes letters, digits, space and `._-`: the rest goes.
        name: "Dani’s phone 📱".into(),
        platform: "ios".into(),
        app_version: "0.0.0".into(),
    };
    let paired = account
        .pair_cloud_computer(computer_id.clone(), key.clone(), device)
        .await?;
    println!(
        "paired with {} ({}) at {:?}, scopes {:?}",
        paired.name, paired.host_id, paired.addresses, paired.scopes
    );
    // The edge learns a new computer's device id at its first pairing.
    let updated: serde_json::Value = serde_json::from_str(&account.cloud_computers().await?)?;
    let registered = updated["computers"]
        .as_array()
        .and_then(|all| all.iter().find(|c| c["id"] == computer_id))
        .ok_or("the computer disappeared after pairing")?;
    assert_eq!(registered["deviceId"], paired.host_id);
    assert_eq!(
        account.listed_key(paired.host_id.clone()).await?,
        Some(paired.host_key.clone())
    );
    if let Some(previous_id) = computer["deviceId"].as_str() {
        assert_eq!(previous_id, paired.host_id);
    }
    for scope in [
        "observe",
        "drive",
        "review",
        "workspace",
        "terminal",
        "admin",
    ] {
        assert!(paired.scopes.iter().any(|s| s == scope), "missing {scope}");
    }
    assert_eq!(public_key(key.clone())?.len(), 32);

    // From here on the phone reaches it by itself: no edge, no other computer.
    let link = connect_computer(
        paired.host_id.clone(),
        key,
        Some(PairedRoute {
            addresses: paired.addresses.clone(),
            host_key: paired.host_key.clone(),
        }),
        None,
        AccountRoute::new(),
    )
    .await?;
    assert!(!link.is_relay());
    println!(
        "EngineInfo {}",
        link.call("EngineInfo".into(), "{}".into()).await?
    );

    // Who its agents are signed in as: the call behind the Agents group.
    let accounts = link.call("ListAgentAccounts".into(), "{}".into()).await?;
    println!("agent accounts: {accounts}");

    // A project-less session on the mock agent, as New session → No project.
    let chat = id();
    let config =
        serde_json::json!({ "harness": "mock", "sandbox": "workspace-write", "modelOptions": {} });
    link.call(
        "Mutate".into(),
        serde_json::json!({ "op": "createChat", "chatId": chat, "deviceId": paired.host_id, "config": config }).to_string(),
    )
    .await?;
    let transcript = Arc::new(Collect(Mutex::new(Vec::new())));
    let follow = link
        .clone()
        .subscribe(
            "WatchDocMessages".into(),
            serde_json::json!({ "chatId": chat }).to_string(),
            transcript.clone(),
        )
        .await?;
    link.call(
        "QueueCommand".into(),
        serde_json::json!({
            "chatId": chat,
            "command": { "kind": "run", "messageId": id(), "request": {
                "prompt": "Say hello from the phone.", "harness": "mock", "modelOptions": {},
                "cwd": "~", "sandbox": "workspace-write", "autoApprove": false,
            } },
        })
        .to_string(),
    )
    .await?;
    let mut frames = 0;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        frames = transcript.0.lock().unwrap().len();
        if frames >= 3 {
            break;
        }
    }
    println!("the session streamed {frames} transcript frames");
    if frames < 2 {
        return Err("the session's transcript never moved".into());
    }
    follow.cancel();

    // Stop goes through the edge; a stopped computer makes no offer.
    let stopped: serde_json::Value =
        serde_json::from_str(&account.stop_cloud_computer(computer_id.clone()).await?)?;
    assert_eq!(stopped["state"], "stopped");
    let mut other = vec![0u8; 32];
    random(&mut other);
    let refused = account
        .pair_cloud_computer(
            computer_id.clone(),
            other,
            PairingDevice {
                name: "Second phone".into(),
                platform: "android".into(),
                app_version: "0.0.0".into(),
            },
        )
        .await;
    match refused {
        Err(err) => println!("pairing with a stopped computer: {err}"),
        Ok(_) => return Err("paired with a stopped computer".into()),
    }
    account.start_cloud_computer(computer_id).await?;
    println!("ok");
    Ok(())
}
