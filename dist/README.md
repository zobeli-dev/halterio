# Packaging

## Linux (implemented)

```sh
scripts/package-linux.sh            # release build (thin LTO, stripped)
PROFILE=debug scripts/package-linux.sh   # fast smoke package
```

Produces `target/package/halterio-<version>-linux-<arch>.tar.gz` containing:

- `halterio` — the binary (headed by default; `halterio headless` runs the engine alone)
- `halterio.desktop` — XDG desktop entry template (`Exec=halterio` for packagers;
  the installers rewrite `Exec`, `TryExec`, and `Icon` to absolute paths under
  `~/.halterio/app/current`, since `~/.local/bin` is often not on a desktop
  session's `PATH`)
- `halterio.png` — 1024×1024 Halterio app icon
- `install.sh` — installs into `~/.halterio/app/<version>` behind a `current`
  symlink (the curl installer's layout, which the in-app updater manages),
  links `~/.local/bin/halterio` to it, and writes the desktop entry and icon under
  `$XDG_DATA_HOME` (default `~/.local/share`). The curl installer does the same
  from the extracted tarball; `scripts/test-linux-desktop-entry.sh` checks both

The release profile in the root `Cargo.toml` sets `lto = "thin"` and
`strip = "symbols"` for distribution builds.

## macOS

```sh
scripts/package-macos.sh    # → target/package/halterio-<version>-macos-<arch>.dmg
```

Builds the release binary, assembles `Halterio.app` (Info.plist + icns), ad-hoc
signs it (set `CODESIGN_IDENTITY` for a real Developer ID), and wraps it in a
dmg. The auto-update tarball retains an internal `Halterio.app` path so older
installed builds can update into Halterio. CI runs this on tags
(`.github/workflows/release.yml`). The manual steps it automates, for reference
(run on a macOS host — gpui needs Metal; no cross-build from Linux):

1. Build the universal (or per-arch) binary:
   ```sh
   cargo build --release -p halterio --target aarch64-apple-darwin
   cargo build --release -p halterio --target x86_64-apple-darwin
   lipo -create -output halterio \
     target/aarch64-apple-darwin/release/halterio \
     target/x86_64-apple-darwin/release/halterio
   ```
2. Assemble the bundle:
   ```sh
   mkdir -p Halterio.app/Contents/{MacOS,Resources}
   cp halterio Halterio.app/Contents/MacOS/halterio
   sed "s/__VERSION__/$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')/" \
     dist/macos/Info.plist > Halterio.app/Contents/Info.plist
   ```
3. Icon: generate `halterio.icns` from `dist/macos/icon-1024.png` (the macOS-shaped
   variant of the artwork — squircle mask, margins, and shadow pre-baked, since
   `sips` can't apply an alpha mask) and place it at
   `Halterio.app/Contents/Resources/halterio.icns`:
   ```sh
   mkdir halterio.iconset && sips -z 256 256 dist/macos/icon-1024.png --out halterio.iconset/icon_256x256.png
   iconutil -c icns halterio.iconset -o Halterio.app/Contents/Resources/halterio.icns
   ```
4. Sign + notarize (required for distribution):
   ```sh
   codesign --deep --force --options runtime --sign "Developer ID Application: …" Halterio.app
   xcrun notarytool submit Halterio.zip --keychain-profile … --wait
   xcrun stapler staple Halterio.app
   ```
5. Ship as a `.dmg` (`hdiutil create -volname Halterio -srcfolder Halterio.app -ov -format UDZO Halterio.dmg`).

## Windows

```powershell
./scripts/package-windows.ps1 -ReleasesUrl https://github.com/zobeli-dev/halterio/releases/latest/download
```

Produces, under `target/package/`:

- `halterio-<version>-windows-<arch>-setup.exe` — the per-user installer built
  from `dist/windows/halterio.iss` with Inno Setup 6
- `halterio-<version>-windows-<arch>.zip` — the portable package
- `halterio-<version>-windows-<arch>.exe` — the bare executable the in-app
  updater downloads

The installer and the zip both carry `halterio-update.json`, the marker that lets
the app update itself in place. CI runs `scripts/test-windows-installer.ps1`
against the setup on every Windows build.
