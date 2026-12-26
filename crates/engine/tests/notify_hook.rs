//! IM38 in a real engine: this computer's app sets and tests the
//! notification hook, the account relay can't, and a banner fires it.
//! The runner itself is tested in `notify_hook_tests.rs`.

use std::sync::Arc;
use std::time::Duration;

use halterio_engine::notify_hook::{self, Kind};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_rpc::methods;
use serde_json::json;

#[cfg(unix)]
#[tokio::test]
async fn only_this_computers_app_sets_the_hook_and_a_banner_fires_it() {
    // A desktop engine (the app's background engine calls this), with no
    // real banners on the test machine.
    halterio_engine::desktop_notify::enable();
    // SAFETY: set before anything else in this test binary reads it.
    unsafe { std::env::set_var("HALTERIO_DISABLE_NOTIFICATIONS", "1") };
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("engine");
    let core = EngineCore::assemble(
        &data_dir,
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let local = halterio_rpc::memory_client(core.rpc_service());
    let relay = halterio_rpc::memory_client(core.relay_service());

    let status = local
        .call(methods::GET_NOTIFY_HOOK, json!({}))
        .await
        .unwrap();
    assert_eq!(
        status,
        json!({ "command": "", "url": "", "supported": true })
    );

    // The account relay (web app, phones, other computers) can't read, set
    // or test it.
    let out = dir.path().join("fired");
    let command = format!(
        "/bin/sh -c 'printf \"%s|%s\\n\" \"$HALTERIO_NOTIFY_KIND\" \"$HALTERIO_NOTIFY_TITLE\" >> \"$0\"' '{}'",
        out.display()
    );
    for (method, params) in [
        (methods::GET_NOTIFY_HOOK, json!({})),
        (
            methods::SET_NOTIFY_HOOK,
            json!({ "command": command, "url": "" }),
        ),
        (methods::TEST_NOTIFY_HOOK, json!({})),
    ] {
        let error = relay.call(method, params).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("only managed on the computer itself"),
            "{method}: {error}"
        );
    }
    assert!(!data_dir.join(notify_hook::FILE).exists());

    // A URL to another computer over plain http is refused.
    assert!(
        local
            .call(
                methods::SET_NOTIFY_HOOK,
                json!({ "command": "", "url": "http://192.168.1.20/hook" }),
            )
            .await
            .is_err()
    );

    // This computer's app can.
    let status = local
        .call(
            methods::SET_NOTIFY_HOOK,
            json!({ "command": command, "url": "" }),
        )
        .await
        .unwrap();
    assert_eq!(status["command"], command);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data_dir.join(notify_hook::FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let reply = local
        .call(methods::TEST_NOTIFY_HOOK, json!({}))
        .await
        .unwrap();
    assert_eq!(reply["command"]["ok"], true, "{reply}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "notice|Halterio\n");

    // A banner fires it, as data.
    notify_hook::post(
        &data_dir,
        Kind::Done,
        "Fix the build $(touch /tmp/halterio-im38-pwned)",
        "Run finished",
        Some("chat-1"),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(&out).unwrap().lines().count() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the hook didn't run"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "notice|Halterio\ndone|Fix the build $(touch /tmp/halterio-im38-pwned)\n"
    );
    assert!(!std::path::Path::new("/tmp/halterio-im38-pwned").exists());
}
