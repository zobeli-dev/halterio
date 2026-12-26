//! "Allow older Halterio apps", for tests that write into a chat as another
//! device without its signature, or that open a plaintext link.

/// Turn the switch on for the engine that will be assembled on `data_dir`.
pub fn allow(data_dir: &std::path::Path) {
    let dir = data_dir.join("remote");
    std::fs::create_dir_all(&dir).expect("create remote dir");
    std::fs::write(dir.join("settings.json"), r#"{ "olderAppsAllowed": true }"#)
        .expect("allow older apps");
}
