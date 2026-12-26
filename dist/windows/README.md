# Windows icon

`halterio.ico` contains 16, 24, 32, 48, 64, 128, and 256 pixel PNG frames, each
rendered from `../halterio.svg` at its own size by
`scripts/make-logo.ps1`. It preserves the artwork's transparency.

`apps/halterio/build.rs` compiles `halterio.rc` into the Windows executable for
both debug and release builds. Resource ID 1 is required by GPUI's Windows
icon loader. No adjacent image file is needed at runtime; the installer
(`halterio.iss`) uses the same `halterio.ico` for its own window and the uninstall
entry.
