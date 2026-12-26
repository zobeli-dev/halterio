use super::*;

fn hub_device(id: &str, name: &str, platform: SimulatorPlatform, booted: bool) -> HubDevice {
    HubDevice {
        id: id.into(),
        name: name.into(),
        version: match platform {
            SimulatorPlatform::Ios => "iOS 18.5".into(),
            SimulatorPlatform::Android => "Android 15".into(),
        },
        platform,
        booted,
        physical: false,
    }
}

#[test]
fn the_startup_link_carries_the_token() {
    assert_eq!(
        hub::token_from_line("  Local:   http://localhost:3400/?token=nYZ447v7BO-l0W_DB"),
        Some("nYZ447v7BO-l0W_DB".into())
    );
    assert_eq!(
        hub::token_from_line("  Network: pass --host 0.0.0.0 to expose"),
        None
    );
    assert_eq!(hub::token_from_line("http://localhost:1/?token="), None);
}

#[test]
fn stopped_avds_join_the_list_and_running_ones_are_not_doubled() {
    let parts = HubDeviceListParts {
        devices: vec![
            hub_device("emulator-5554", "Pixel_9", SimulatorPlatform::Android, true),
            hub_device("B0CD", "iPhone 16 Pro", SimulatorPlatform::Ios, false),
            hub_device("A1", "iPhone 16", SimulatorPlatform::Ios, true),
        ],
    };
    let devices = merge_devices(parts, &["Pixel_9".into(), "Pixel_Tablet".into()]);
    let names: Vec<(&str, bool)> = devices
        .iter()
        .map(|d| (d.name.as_str(), d.booted))
        .collect();
    assert_eq!(
        names,
        [
            ("iPhone 16", true),
            ("iPhone 16 Pro", false),
            ("Pixel_9", true),
            ("Pixel_Tablet", false),
        ]
    );
    let tablet = devices.last().unwrap();
    assert_eq!(tablet.id, "Pixel_Tablet");
    assert_eq!(tablet.platform, SimulatorPlatform::Android);
}

#[test]
fn deleted_simulators_are_not_discovery_warnings() {
    let stale = HubError {
        message: "[apple-utils] Failed to read CoreSimulator plist at /Users/x/Library/Developer/CoreSimulator/Simulators/ABC/device.plist:".into(),
        error: Some("Error: ENOENT: no such file or directory".into()),
    };
    assert!(is_stale_simulator_error(&stale));
    let real = HubError {
        message: "adb devices failed".into(),
        error: None,
    };
    assert!(!is_stale_simulator_error(&real));
}

#[test]
fn hub_failures_keep_their_nested_diagnostics() {
    let result: HubActionResult = serde_json::from_value(serde_json::json!({
        "ok": false,
        "error": "Emulator exited",
        "errors": [{ "message": "launch failed", "error": "No space left on device" }],
    }))
    .unwrap();
    assert_eq!(
        result.diagnostics(),
        "Emulator exited\n\nlaunch failed\n\nNo space left on device"
    );
}

#[test]
fn query_values_are_percent_encoded() {
    assert_eq!(url_encode("B0CD5C35-A589"), "B0CD5C35-A589");
    assert_eq!(url_encode("Pixel 9 (API 35)"), "Pixel%209%20%28API%2035%29");
}

#[test]
fn truncation_respects_char_boundaries() {
    let text = "é".repeat(10);
    let cut = truncate(&text, 5);
    assert!(cut.ends_with('…'));
    assert!(cut.len() <= 5 + '…'.len_utf8());
}

fn sdk_tree(root: &Path, files: &[&str]) {
    for file in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[test]
fn a_complete_sdk_under_android_home_is_available() {
    let dir = tempfile::tempdir().unwrap();
    let avdmanager = if cfg!(windows) {
        "cmdline-tools/latest/bin/avdmanager.bat"
    } else {
        "cmdline-tools/latest/bin/avdmanager"
    };
    sdk_tree(
        dir.path(),
        &[
            &format!("platform-tools/{}", exe("adb")),
            &format!("emulator/{}", exe("emulator")),
            avdmanager,
        ],
    );
    let root = dir.path().display().to_string();
    let sdk = sdk::android_sdk(&|key| (key == "ANDROID_HOME").then(|| root.clone()));
    assert_eq!(sdk.root.as_deref(), Some(dir.path()));
    assert!(sdk.adb && sdk.emulator && sdk.avdmanager);
    assert_eq!(sdk::android_reason(&sdk), None);
    assert_eq!(
        sdk.emulator_path(),
        Some(dir.path().join("emulator").join(exe("emulator")))
    );
}

#[test]
fn missing_sdk_pieces_say_what_to_install() {
    let dir = tempfile::tempdir().unwrap();
    sdk_tree(dir.path(), &[&format!("platform-tools/{}", exe("adb"))]);
    let root = dir.path().display().to_string();
    let sdk = sdk::android_sdk(&|key| (key == "ANDROID_SDK_ROOT").then(|| root.clone()));
    let reason = sdk::android_reason(&sdk).unwrap();
    assert!(
        reason.starts_with("Android Emulator is missing"),
        "{reason}"
    );

    let none = sdk::android_sdk(&|key| (key == "HOME").then(|| "/nonexistent-home".to_string()));
    assert_eq!(none, sdk::AndroidSdk::default());
    assert!(
        sdk::android_reason(&none)
            .unwrap()
            .starts_with("Android SDK was not found")
    );
}

#[test]
fn legacy_command_line_tools_are_called_out() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = if cfg!(windows) {
        "tools/bin/avdmanager.bat"
    } else {
        "tools/bin/avdmanager"
    };
    sdk_tree(
        dir.path(),
        &[
            &format!("platform-tools/{}", exe("adb")),
            &format!("emulator/{}", exe("emulator")),
            legacy,
        ],
    );
    let root = dir.path().display().to_string();
    let sdk = sdk::android_sdk(&|key| (key == "ANDROID_HOME").then(|| root.clone()));
    assert!(sdk.legacy_avdmanager);
    assert!(
        sdk::android_reason(&sdk)
            .unwrap()
            .contains("older, unsupported")
    );
}

#[test]
fn settings_round_trip_and_tolerate_missing_fields() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_settings(dir.path()), SimulatorSettings::default());
    let settings = SimulatorSettings {
        enabled: true,
        agent_access: true,
        onboarding_completed: false,
    };
    save_settings(&dir.path().join("simulators.json"), &settings).unwrap();
    assert_eq!(load_settings(dir.path()), settings);
    std::fs::write(dir.path().join("simulators.json"), r#"{"enabled":true}"#).unwrap();
    assert_eq!(
        load_settings(dir.path()),
        SimulatorSettings {
            enabled: true,
            ..SimulatorSettings::default()
        }
    );
}

#[tokio::test]
async fn turning_the_hub_off_withdraws_agent_access() {
    let dir = tempfile::tempdir().unwrap();
    let service = Arc::new(Simulators::new(dir.path().to_path_buf()));
    // Agent access cannot be granted while the hub is off.
    service
        .configure(SettingsPatch {
            agent_access: Some(true),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
    assert!(!service.settings().agent_access);
    assert!(matches!(
        service.check_agent_access(),
        Err(SimulatorsError::Disabled)
    ));

    service
        .configure(SettingsPatch {
            enabled: Some(false),
            onboarding_completed: Some(true),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
    let view = service.view();
    assert!(view.settings.onboarding_completed);
    assert_eq!(view.hub, HubStatus::Stopped);
    assert!(view.endpoint.is_none());
    assert_eq!(load_settings(dir.path()), view.settings);
    assert!(matches!(
        service.ensure_ready().await,
        Err(SimulatorsError::Disabled)
    ));
}

#[test]
fn views_serialize_in_camel_case_without_secrets_when_stopped() {
    let view = SimulatorsView {
        hub_version: "0.19.0-canary-20261023-1357114".into(),
        ..SimulatorsView::default()
    };
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["hub"], "stopped");
    assert_eq!(json["hubVersion"], "0.19.0-canary-20261023-1357114");
    assert!(json.get("endpoint").is_none());
    let round: SimulatorsView = serde_json::from_value(json).unwrap();
    assert_eq!(round, view);
}

/// The whole path against a real hub: install, start, list, open, look,
/// shut down. Opt in with `HALTERIO_LIVE_SIMULATORS=<simulator name>` on a
/// machine with that simulator; set `HALTERIO_ADAPTERS_DIR` to keep the
/// install out of `~/.halterio`.
#[tokio::test]
#[ignore = "starts Expo Device Hub and boots a simulator"]
async fn live_hub_opens_and_shows_a_simulator() {
    let Ok(name) = std::env::var("HALTERIO_LIVE_SIMULATORS") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let service = Arc::new(Simulators::new(dir.path().to_path_buf()));
    service
        .configure(SettingsPatch {
            enabled: Some(true),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
    let listed = service.refresh().await.unwrap();
    assert!(listed.iter().any(|s| s.name == name), "{listed:?}");
    let view = service.view();
    assert_eq!(view.hub, HubStatus::Ready);
    assert!(view.hub_installed);
    let endpoint = view.endpoint.clone().unwrap();
    assert!(endpoint.origin.starts_with("http://127.0.0.1:"));

    // The token gates the hub.
    let refused = reqwest::get(format!("{}/api/devices", endpoint.origin))
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::UNAUTHORIZED);

    let opened = service
        .open(SimulatorPlatform::Ios, &name, Some(Some("chat-1".into())))
        .await
        .unwrap();
    assert!(opened.booted);
    assert_eq!(
        service.view().agent_opened.map(|a| a.device_id),
        Some(opened.id.clone())
    );
    let png = service
        .screenshot(SimulatorPlatform::Ios, &opened.id)
        .await
        .unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    service
        .shutdown(SimulatorPlatform::Ios, &opened.id)
        .await
        .unwrap();
    assert!(
        !service
            .view()
            .simulators
            .iter()
            .any(|s| s.id == opened.id && s.booted)
    );
    service
        .configure(SettingsPatch {
            enabled: Some(false),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
}
