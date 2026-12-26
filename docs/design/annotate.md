# Annotate (experimental)

Show an agent a problem instead of describing it: record the screen while talking and
drawing on it, then hand a session numbered keyframes with the ink and what you said.

The idea and its rules come from [Scrawl](https://github.com/kitlangton/scrawl) and its
host in [Hex](https://github.com/anomalyco/hex) (both MIT). Neither is vendored: Scrawl's
capture engine is about 90k lines (video encoding, iPhone mirroring, OpenCode routing,
Linux portals). This is a smaller Halterio-native take that keeps what an agent reads
and drops the rest. The transcription is Hex's advantage over Scrawl, and Halterio
already ships the same kind of model: narration is transcribed on the dictation model
(Parakeet TDT 0.6B v3, [desktop-parakeet-v3.md](desktop-parakeet-v3.md)), with word
times.

Runs on macOS 14+ and on Windows 10 (version 2004) and later. The Windows port follows
Scrawl's (`src/capture/windows.rs`, `src/ui/windows.rs`, `src/win/` and `docs/windows.md`
there) and Hex's (`crates/capture/src/capture/windows.rs`, `docs/windows.md`); again
nothing is vendored, only what Annotate needs is ported ([Windows details](#windows-details)).
It runs on Linux too: the Linux layer follows Hex's Linux capture
(`crates/capture/src/linux/`, its X11 shortcut grabs and its [Linux notes](https://github.com/anomalyco/hex/blob/dev/docs/linux.md)),
for X11 window managers such as i3 and openbox, and wlroots Wayland compositors such as
Sway and Hyprland ([Linux](#linux)).

Not to be confused with [browser annotations](browser-annotations.md) (comments on a
page in a browser tab).

## Flow

```text
Settings → Annotate (Experimental, off by default)
├── Shortcut: ⌥⇧S (or ⌃⌥S, F9, F8), a system-wide hot key (Carbon on macOS,
│   RegisterHotKey on Windows, where it reads Alt+Shift+S, Ctrl+Alt+S; no permission;
│   Linux: an X11 grab or the GlobalShortcuts portal, see Linux)
├── Tap → records the display under the pointer; the capsule appears at its top
├── Hold while recording → the pointer draws, no click (Shift held alone too)
│   └── Ink holds 650 ms, fades over 650 ms on a click-through overlay;
│       every stroke stays in the annotation. As in Hex and Scrawl, the
│       pointer is smoothed (a streamline filter, then curves through
│       midpoints) into one red line with round joins (`ink::smooth`)
├── Tap again (or Stop in the capsule) → built off the UI thread:
│   transcribe → keyframes → frames, contact sheet, summary.md, annotate.json
│   └── summary.md is copied to the clipboard
├── Capsule: Copied · N frames · Add to chat · Show · × (the window is as wide as
│   what it shows and keeps its top centred)
│   └── Add to chat → the selected session (else the new-session canvas): the
│       narration text after the draft, then the keyframes as image attachments
└── × while recording discards it; recordings stop by themselves at 5 minutes
```

Screen Recording is asked for at the first recording on macOS (the capsule then offers
Open Settings); Windows asks for nothing. When Narration is on but Dictation isn't ready (the model isn't
downloaded, or Dictation is off in Voice), the Narration row says so in the warning
colour with **Open Voice**; turning Annotate or Narration on shows a toast with the same
button, and a recording shows **Not transcribing** in the capsule instead of the
microphone meter (a click opens Voice). Narration needs the Microphone, asked for at the first narrated recording,
and the dictation model (Settings → Voice); without the model the annotation still has
its keyframes and says why there are no words.

## What the agent gets

Keyframes are cut only on real events, after Scrawl's rules
(`crates/annotate/src/keyframes.rs`):

- **Marks** (ink strokes) are never dropped. Strokes on one screen share a keyframe; a
  click, a screen change, 20 s or 12 strokes start a new one.
- **Clicks** take the screen just before the press.
- **Screen changes** count when a tenth of the screen changed and then held still.
- The **opening screen** unless an early event already shows it.
- Budget: 6 keyframes up to 40 s, one more per 20 s, at most 12 (marks may raise it to
  16). Leftover clicks and changes are spread over time, clicks first. Neighbours on
  the same screen merge.
- Each keyframe owns the words said from its moment (moved back to the start of a
  clause in progress) until the next one's.

Images stay visual: the screenshot (pointer included), the same smoothed red ink as on screen, a thin
ring where a click landed, and the keyframe's number on a small white chip (top-left,
top-right when ink is under it). The text pairs numbers with words:

```text
Here’s a narrated recording of my screen (0:42). The 4 attached images are its
keyframes, in order, numbered on each image; red lines are what I drew and red rings are
where I clicked.

[#1 · 0:00] So this is the settings page.
[#2 · 0:07 · drew a mark] This toggle should say on, but
[#3 · 0:11 · clicked] when I click it nothing happens.
[#4 · 0:15 · screen changed]
```

## Storage

`<data dir>/annotations/annotation-YYYYMMDD-HHMMSS/`: `frames/frame-NN.png` (at most
1920 px on the long side), `contact-sheet.png` (1600 px), `summary.md` (the lines plus
absolute paths, for agents that read local files), `annotate.json` (keyframes, words,
every stroke and click). Screen samples and audio live only in a `.recording-…` scratch
folder and are deleted when the bundle is built. Bundles older than the Keep setting (7
days by default, 30 days, forever) are deleted at launch and after each recording;
scratch folders left by a crash after 6 hours.

## Modules

- `crates/annotate` (no GPUI, unit-tested): `recorder` (three threads: input polled at
  125 Hz, the screen sampled every 500 ms and right after each click or stroke, kept only
  when it changed; the microphone), `ink` (strokes, clicks, the live ink the overlay
  reads), `keyframes`, `render` (tiny-skia), `summary`, `bundle`, `platform` (`macos.rs`,
  `windows.rs` with the pure `windows_geometry.rs`, `other.rs`).
  `examples/annotate.rs` records headlessly (`record OUT SECONDS [MODEL]`), prints a
  WAV's word times (`words MODEL WAV`) and downloads the dictation model (`fetch MODEL`).
- `crates/voice`: `transcribe_words` runs on the dictation worker and shares its cached
  model and its busy guard; recordings longer than 50 s are cut at their quietest moment
  (`words.rs`). `Capture::start_limited` records past a minute.
- `crates/ui/src/annotate`: the controller (shortcut state machine, windows, building,
  delivery), `hotkey.rs` (press and release), `overlay.rs`, `capsule.rs`, `page.rs`, and
  for Windows `windows_hotkey.rs`, `windows_native.rs` (the pop-ups' Win32 side) and the
  pure `windows_keys.rs`, and for Linux `hotkey_linux.rs` and `linux.rs` (Linux windows and
  `halterio annotate` commands).
  `shell/annotation.rs` and `composer/annotation.rs` deliver to the draft.
  `examples/annotate-fixture.rs` shows the page and every capsule state.
- `keycodes.rs` maps keys to macOS key codes (through the active layout) and reads a
  hot-key event's signature; the handler passes on hot keys that aren't its own, since
  the application's Carbon event target is shared.

## macOS details

- Input needs no Accessibility or Input Monitoring: the pointer comes from a null
  `CGEvent`, buttons and modifiers from the combined session state.
- Screenshots are `SCScreenshotManager` (macOS 14+) with a content filter that leaves out
  the overlay and capsule windows; the filter is kept between samples and rebuilt when
  an excluded window wasn't listed yet.
- The overlay is a GPUI pop-up made click-through natively (`setIgnoresMouseEvents`).
  GPUI windows are titled, so macOS keeps them below the menu bar: the overlay asks for
  the whole screen and draws with whatever offset it got.

## Windows details

- Coordinates: Halterio is per-monitor DPI aware, so Windows speaks physical pixels and
  each monitor has its own scale. With mixed scales there's no one global point space (a
  150% monitor right of a 100% one would overlap it), so a display's `origin` is its
  top-left in pixels and its size is in its own points, and the pointer is its monitor's
  pixel origin plus its distance from there in that monitor's points. On the recorded
  display that's exactly its points, and displays never overlap
  (`platform/windows_geometry.rs`, tested on every OS). `Display::id` is the `HMONITOR`,
  which is also GPUI's display id.
- Input needs no permission and no hook: `GetCursorPos`, and `GetAsyncKeyState` for the
  primary button (the physical right one when the buttons are swapped) and Shift alone.
- Screenshots are a GDI `BitBlt` (with `CAPTUREBLT`) of the monitor from the screen DC,
  with the pointer drawn in (`DrawIconEx`), scaled down with `HALFTONE`. Annotate's own
  windows are marked `WDA_EXCLUDEFROMCAPTURE`, which every capture path honours, so the
  recorder's exclusion list goes unused; that attribute needs Windows 10 2004 (build
  19041), older builds report `OsVersion`.
- The shortcut is `RegisterHotKey` (`MOD_NOREPEAT`) on a thread of its own: hot keys
  belong to the thread that registers them, and a registered one never reaches the app in
  front. Windows sends nothing when a hot key is let go, so after `WM_HOTKEY` the thread
  polls the key until it's up. While Alt or Win is held it taps an unassigned key (0xE8)
  so their release doesn't open the menu bar of the app in front (or Start), as Scrawl
  does. Annotate needs no low-level hooks (Scrawl's are for its clicks, scrolls and key
  chords; Annotate polls).
- The pop-ups (`windows_native.rs`): on top, never activated, no taskbar button, excluded
  from capture, and without Windows 11's border, corners and shadow or GPUI's
  transparent-gradient accent. The overlay is made layered and transparent in its build
  callback, before GPUI's first frame (later, DirectComposition stops showing it), which
  makes it click-through. GPUI places windows with the scale of the monitor it creates
  them on, so both open hidden and are placed in pixels a turn later, from a foreground
  task: inside a GPUI update the `WM_SIZE`/`WM_DPICHANGED` of a move can't reach GPUI. Scrawl
  keeps a hidden window so GPUI doesn't quit with its last one; Halterio's main window
  does that.
- Narration: `cpal` records through WASAPI and Parakeet runs on ONNX Runtime's CPU
  provider, linked statically, so nothing differs from macOS. Windows asks for no
  microphone permission, though Settings → Privacy → Microphone can block desktop apps
  (the annotation then says it has no narration).

Verified for Windows: `cargo xwin check --target x86_64-pc-windows-msvc` from a Mac, the
unit tests of the pure parts on every OS, and one run of `windows.yml` with
`annotate: true` on GitHub's windows-2022 runner, which also exercises the shortcut,
capture and exclusion on the runner's desktop, a headless recording through the example
and Parakeet transcribing synthesized speech. By hand, on a Windows 11 desktop (one
2560×1440-point monitor at 150%): the app with Alt+Shift+S; ink from the held shortcut
and from Shift alone, drawn live and click-through; the capsule centred 40 points below
the top in each state, without border, corners or shadow, never taking focus; Stop by the
shortcut, × discarding, and Add to chat filling the composer; keyframes with strokes and
click rings where they were made, the pointer drawn in, and neither pop-up in them (the
ink and capsule were looked at in a build with the exclusion turned off). Not verified:
mixed-DPI and multi-monitor setups, a real microphone, and Windows on ARM.

## Linux

The session is Wayland when `WAYLAND_DISPLAY` is set, else X11 when `DISPLAY` is (as
GPUI and Hex decide; a Wayland session with XWayland is Wayland). Code:
`crates/annotate/src/platform/linux/` and `crates/ui/src/annotate/{linux,hotkey_linux}.rs`.

```text
X11 (i3, openbox, Xfce, GNOME or KDE on Xorg)
├── Input: QueryPointer polled (pointer, button 1, Shift alone), no permission
├── Displays: RandR monitors (id: the monitor's name atom), in points: pixels
│   divided by GPUI's X11 scale (GPUI_X11_SCALE_FACTOR, Xft.dpi, then RandR)
├── Shortcut: a passive key grab on the root window (with Caps/Num Lock
│   variants) and XKB detectable auto-repeat, so the release is physical; where
│   the server refuses that, a release counts after 50 ms with no new press
├── Overlay and capsule: override-redirect pop-ups moved onto the monitor and
│   shaped (SHAPE): the overlay to its live strokes, with an empty input shape
│   (clicks go through), the capsule to its pill. Shaping also keeps the ink
│   right without a compositing manager, where a transparent window is black.
│   There the capsule is a square, opaque bar instead of a pill: Xorg didn't
│   always repaint what was under its cut-away round ends (they went black
│   when a recording stopped)
└── Screenshots leave Annotate's windows out: the root window's pixels, then
    the 32 px tiles under Annotate's shapes redrawn from the desktop
    background and the windows below them, bottom to top, skipping a tile's
    lower windows when an opaque one covers it whole. Those windows' own
    pixels stay readable under Annotate's because they're redirected
    (Composite): by the compositing manager, else automatically by the
    sampler while it records (other apps' opaque windows only, one by one).
    The pointer is drawn in from XFixes, as in Hex.
    Without Composite or SHAPE, samples show Annotate's windows (logged once).

Wayland (wlroots: Sway, Hyprland)
├── No global pointer or keys: the ink overlay takes the pointer while
│   drawing (its input region is everything but a gap round the capsule) and
│   feeds it to the recorder; Shift can't draw; clicks aren't noted
├── Displays: GPUI's outputs; screenshots from the screenshot portal (the whole
│   desktop, cut to the display; the portal's file is deleted once read). Like
│   Hex's, Wayland samples show Annotate's ink and capsule
├── Overlay and capsule: layer-shell surfaces on the overlay layer; GNOME has
│   no layer-shell, so they can't show there (Settings says so after a try)
├── Shortcut: the GlobalShortcuts portal (Activated = press, Deactivated =
│   release). A second press with no release between means the desktop drops
│   releases (Hyprland 0.56 when the modifier comes up first): Settings says
│   so, and as in Hex the capsule's Draw button is the way to draw
└── No portal (Sway, GNOME 46 and older): Settings says to bind
    `halterio annotate down` to a key's press and `halterio annotate up` to its
    release in the desktop's keyboard settings (`toggle` taps it), e.g.
    `bindsym F9 exec halterio annotate down` and
    `bindsym --release F9 exec halterio annotate up`. The commands reach the
    running app over `annotate.sock` in its data folder.
```

On every OS, a window left out within 3 s of the start (the capsule, which opens while the
recording starts) has the opening sample taken again without it; the first keyframe used
to show the capsule's "Starting…".

Settings → Annotate lists what the desktop lacks (no screenshot portal, no shortcuts
portal, no releases, no layer-shell) in the warning colour, and on Wayland notes that the
ink shows in the keyframes and that Draw replaces Shift.

Verified on a Boat sandbox (Ubuntu 24.04, Xorg, openbox, no compositing manager, 1920×1080):
`examples/x11-exclusion.rs` in `crates/annotate` opens a red shaped window over an xterm
and captures it (12,585 red pixels) and leaves it out (0, the xterm's text under it put
back). The app recorded with F8 and `halterio annotate down|up|toggle` driven by
`xdotool`: the ink drew on screen, a sample taken while the ink and the capsule were up
showed neither (and the xterm text under the ink), the capsule's Stop took a click, and
Settings showed Linux supported (`HALTERIO_ANNOTATE_WAYLAND=1` on the fixture shows the
Wayland warnings). Not verified: Wayland at all (no Wayland compositor on the sandbox),
X11 with a compositing manager, HiDPI X11 scaling, multiple monitors, narration on Linux,
i3, and the GlobalShortcuts portal.

## Not yet

- Linux: GNOME on Wayland (Hex opens its overlays on XWayland there), leaving Annotate's
  windows out on Wayland (a ScreenCast stream of the windows below, as no portal can),
  PipeWire screen-cast frames in place of portal screenshots.
- A pen button (click-drag drawing), Esc to stop drawing, recording a window or an area,
  following the pointer to another display, video export.
- A "Send to…" picker for another session; Add to chat goes to the selected one.
- Live captions while recording.
- Not verified: narration in the packaged app (the live test ran an unbundled build with
  narration off, so no Microphone prompt), and the shortcut while another app holds
  ⌥⇧S.
