fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../dist/macos/Info-unbundled.plist");
        println!("cargo:rerun-if-changed={}", plist.display());
        // `cargo run` has no .app Info.plist. NSBundle also reads privacy
        // declarations from this Mach-O section, so source builds can request
        // microphone access without requiring a separate packaging step.
        println!(
            "cargo:rustc-link-arg-bin=halterio=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
        // The menu bar helper's own identity (see `halterio_tray::macos`).
        let menubar = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../dist/macos/Info-menubar.plist");
        println!("cargo:rerun-if-changed={}", menubar.display());
        println!(
            "cargo:rustc-link-arg-bin=halterio-menubar=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            menubar.display()
        );
    }
    println!("cargo:rerun-if-changed=../../dist/windows/halterio.rc");
    println!("cargo:rerun-if-changed=../../dist/windows/halterio.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for(
            "../../dist/windows/halterio.rc",
            // Also the tray icon: Windows runs the engine as `halterio engine`.
            &["halterio"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("Windows app icon resource compilation failed");
    }
}
