# GPUI in Halterio

GPUI is the GPU-accelerated UI framework of the [Zed](https://github.com/zed-industries/zed)
editor. Halterio's desktop app draws every window with it. This folder is Halterio's copy,
built from source as part of the app.

It is licensed under the Apache License 2.0 (`LICENSE-APACHE`), not under Halterio's MIT
license. `NOTICE` must stay with it.

## What's different from Zed's

- Edge fades, frosted panels (`BackdropBlur`), rounded clipping (`Window::with_rounded_clip`)
  and rounded image masks.
- Bounded GPU memory, and `ImageSource::evict` to free an image's atlas tiles.
- Content above native macOS and Windows views (the embedded browser).
- A window that is open but not worked in animates in slow steps and draws at most ten times a
  second (`window/background_motion.rs`). GPUI kept such a window at 30 frames a second or more
  for as long as anything in it moved, and only the frame loop can hold back every source.
- Fixes for transparent windows, line wrapping around closing punctuation, macOS 26 window
  blur, and drags that start only after 4 px.

Left out, because Halterio doesn't use them: Zed's GPL crates (`path`, tracing), `util`,
the web platform, the HTTP clients and the example programs.

## Working on it

- It's a workspace of its own: run its tests from this folder, for example
  `cargo test --locked -p gpui_macos --test frame_source_recovery`.
- Crate names and folders match Zed's, so a Zed patch applies with
  `git apply --directory=vendor/gpui --3way`.
- The formatter skips this folder (`vendor/rustfmt.toml`).
- Adding a crate or a dependency from Zed? Check its license first: only Apache-2.0 or more
  permissive code goes in here.
