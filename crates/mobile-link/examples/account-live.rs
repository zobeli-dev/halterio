//! The phone's signed-in path against a local edge in dev auth, without a
//! phone: list the account's computers, reach each online one through the
//! relay, read its sessions, start one on the mock agent and follow it, and
//! ask the edge about Cloud and the cloud providers.
//!
//! ```sh
//! scripts/web/dev-rig.sh start
//! cargo run -p halterio-mobile-link --example account-live -- \
//!   http://127.0.0.1:27740 rig-user rig-org
//! ```
//!
//! Exits non-zero when a step fails.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_mobile_link::{Account, StreamListener};

struct Collect(Mutex<Vec<String>>);

impl StreamListener for Collect {
    fn on_item(&self, json: String) {
        self.0.lock().unwrap().push(json);
    }
    fn on_end(&self, _error: Option<String>) {}
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let edge = args
        .next()
        .unwrap_or_else(|| "http://127.0.0.1:27740".into());
    let user = args.next().unwrap_or_else(|| "rig-user".into());
    let org = args.next().unwrap_or_else(|| "rig-org".into());

    let account = Account::dev(edge.clone(), user, org);
    account.check().await?;

    let computers = account.computers().await?;
    println!("computers: {}", computers.len());
    for computer in &computers {
        println!(
            "  {} · {} · {} · {}",
            computer.name,
            computer.platform,
            if computer.online { "online" } else { "offline" },
            computer.id
        );
    }
    // A second read asks only for what changed and must agree.
    let again = account.computers().await?;
    assert_eq!(
        again.iter().map(|c| &c.id).collect::<Vec<_>>(),
        computers.iter().map(|c| &c.id).collect::<Vec<_>>(),
        "the delta read lists the same computers"
    );

    let online: Vec<_> = computers.iter().filter(|c| c.online).collect();
    if online.is_empty() {
        return Err("no computer is online".into());
    }
    for computer in &online {
        let link = account.connect(computer.id.clone()).await?;
        assert!(link.is_relay());
        let info = link.call("EngineInfo".into(), "{}".into()).await?;
        println!("{}: EngineInfo {info}", computer.name);

        let chats = Arc::new(Collect(Mutex::new(Vec::new())));
        let watch = link
            .clone()
            .subscribe("WatchChats".into(), "{}".into(), chats.clone())
            .await?;
        let spaces = Arc::new(Collect(Mutex::new(Vec::new())));
        let watch_spaces = link
            .clone()
            .subscribe("WatchSpaces".into(), "{}".into(), spaces.clone())
            .await?;
        tokio::time::sleep(Duration::from_millis(800)).await;
        let listed: serde_json::Value =
            serde_json::from_str(chats.0.lock().unwrap().last().ok_or("no chat snapshot")?)?;
        println!(
            "{}: {} sessions on the account",
            computer.name,
            listed.as_array().map_or(0, Vec::len)
        );
        let spaces: serde_json::Value = serde_json::from_str(
            spaces
                .0
                .lock()
                .unwrap()
                .last()
                .ok_or("no project snapshot")?,
        )?;
        let space = spaces
            .as_array()
            .and_then(|all| all.iter().find(|s| s["deviceId"] == computer.id.as_str()))
            .ok_or("the computer has no project")?
            .clone();

        // A session on the mock agent, started the way the apps do.
        let chat_id = format!("{:032x}", rand_u128());
        let config = serde_json::json!({ "harness": "mock", "sandbox": "workspace-write", "modelOptions": {} });
        link.call(
            "Mutate".into(),
            serde_json::json!({ "op": "createChat", "chatId": chat_id, "spaceId": space["id"], "config": config, "branch": "main" }).to_string(),
        )
        .await?;
        let transcript = Arc::new(Collect(Mutex::new(Vec::new())));
        let follow = link
            .clone()
            .subscribe(
                "WatchDocMessages".into(),
                serde_json::json!({ "chatId": chat_id }).to_string(),
                transcript.clone(),
            )
            .await?;
        link.call(
            "QueueCommand".into(),
            serde_json::json!({
                "chatId": chat_id,
                "command": { "kind": "run", "messageId": format!("{:032x}", rand_u128()), "request": {
                    "prompt": "Say hello from the phone.", "harness": "mock", "modelOptions": {},
                    "cwd": space["path"], "sandbox": "workspace-write", "autoApprove": false,
                } },
            })
            .to_string(),
        )
        .await?;
        let mut frames = 0;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            frames = transcript.0.lock().unwrap().len();
            if frames >= 3 {
                break;
            }
        }
        println!(
            "{}: the new session streamed {frames} transcript frames",
            computer.name
        );
        if frames < 2 {
            return Err("the session's transcript never moved".into());
        }
        link.call(
            "Mutate".into(),
            serde_json::json!({ "op": "setChatArchived", "chatId": chat_id, "archived": true })
                .to_string(),
        )
        .await?;
        follow.cancel();
        watch.cancel();
        watch_spaces.cancel();

        // Ending the link ends it for a caller still waiting on it too (a
        // platform that can't cancel that wait would keep the socket open).
        let waiting = tokio::spawn({
            let link = link.clone();
            async move { link.closed().await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        link.disconnect();
        let reason = tokio::time::timeout(Duration::from_secs(5), waiting).await??;
        assert_eq!(reason, "closed", "a link the app ended closes cleanly");
        assert!(link.call("EngineInfo".into(), "{}".into()).await.is_err());
    }

    println!("cloud: {}", account.cloud_computers().await?);
    println!("cloud providers: {:?}", account.cloud_providers().await?);

    match account.connect("no-such-device".into()).await {
        Err(err) => println!("an unknown computer: {err}"),
        Ok(_) => return Err("connected to a computer that doesn't exist".into()),
    }
    println!("ok");
    Ok(())
}

fn rand_u128() -> u128 {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source");
    u128::from_le_bytes(bytes)
}
