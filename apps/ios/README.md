# Halterio for iOS

A SwiftUI app that controls agents running on your computers over Direct Link.
Design: [docs/design/mobile-app.md](../../docs/design/mobile-app.md).

The Noise pairing and connection code is the desktop's (`crates/remote`), built for
iOS as `crates/mobile-link` and called through UniFFI. Everything above it is Swift:
`Halterio/Link/LiveBackend.swift` turns the engine's watch streams into the screens'
models and the screens' actions into RPCs.

## Pair with a computer

On the computer: Settings → Remote access → turn on **Allow remote control**, then
**Start pairing**. On the phone: Computers → **Pair a computer**, then scan the QR
code, paste the pairing link, or type the 12-character code plus the computer's
address (shown under "Listening on"). Approve the phone on the computer.

In the simulator (no camera), use the code, or launch with
`-pairOffer 'halterio://pair?…'`.

## Build and run

Needs Xcode 26+, XcodeGen (`brew install xcodegen`), and Rust with the iOS targets
(`rustup target add aarch64-apple-ios aarch64-apple-ios-sim`). The `.xcodeproj` and
the Rust framework are generated, not committed:

```sh
scripts/ios/generate.sh                 # writes apps/ios/Halterio.xcodeproj
open apps/ios/Halterio.xcodeproj        # run the Halterio scheme on a simulator
```

From the command line:

```sh
xcodebuild -project apps/ios/Halterio.xcodeproj -scheme Halterio \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' \
  -derivedDataPath target/ios-derived test
```

Simulator builds sign locally (the Keychain needs it). On an iPhone (Developer Mode
on, connected by cable or on the same network):

```sh
HALTERIO_TEAM=<team id> scripts/ios/install-device.sh   # build, sign, install, launch
```

The team isn't committed; Xcode creates the development profile with
`-allowProvisioningUpdates`.

## TestFlight

The App Store app is `com.halterio` (the widget `com.halterio.widgets`) on team
57CBXS5P39. `scripts/ios/testflight.sh` builds the Rust library, archives a Release
build, and uploads it with an App Store Connect API key (Xcode creates the
distribution certificate and profiles itself):

```sh
HALTERIO_TEAM=57CBXS5P39 ASC_KEY_ID=<key id> ASC_ISSUER_ID=<issuer id> scripts/ios/testflight.sh
```

Bump `CURRENT_PROJECT_VERSION` in `project.yml` before every upload (or pass
`HALTERIO_BUILD=<n>`); `MARKETING_VERSION` follows the desktop release.
`HALTERIO_UPLOAD=0` stops at the `.ipa` in `target/ios-release/export`.
`Halterio/PrivacyInfo.xcprivacy` declares the required-reason APIs the app and the
Rust library use.

## UI tests

`HalterioUITests` taps what unit tests can't: menus and swipes, on demo data,
with screenshots attached to the result bundle
(`xcrun xcresulttool export attachments --path <bundle> --output-path <dir>`).

## End-to-end test

`scripts/ios/live-smoke.sh <data-dir> <ipc-port>` drives a running engine (start it
with `HALTERIO_HARNESS=mock`): it turns on loopback remote access, opens a pairing
offer and approves it, while `LiveHostTests` in the simulator pairs, starts a thread,
streams the reply, sends a follow-up, archives and forgets the host.
Each live test uses its own temporary directory for both pairing records and
saved sessions. A previous local run can have the same workspace ID.

To check a real multi-question round trip, start a scratch host with
`HALTERIO_HARNESS=mock HALTERIO_MOCK_QUESTION=1` and run
`HALTERIO_LIVE_TEST=LiveRequestTests scripts/ios/live-smoke.sh <data-dir> <ipc-port>`.
The test checks that the agent echoes all three selected labels across two questions.

`scripts/ios/live-cloud-smoke.sh [rig-dir]` checks Cloud through a paired computer (MC1).
It starts two local engines and a fake edge (`scripts/ios/fake-cloud-edge.py`).
The desktop connects to its Cloud computer over loopback and grants the phone
the `cloud` scope. `LiveCloudTests` first confirms that Cloud stays hidden until
sign-in. It then checks the computer list, Stop and Start, the mock agent's
refusal to start a new Cloud session and a conversation on the Cloud computer.
Build with `cargo build -p halterio` first. The web rig's IPC client needs Node 22 or newer.

## Halterio account

Signed in to Halterio (Settings → Halterio account), the app also lists the account's
computers and reaches them through the account relay, and manages its Cloud computers
with no computer in between (docs/design/mobile-app.md §4.10). Pairing needs no account.

A release build signs in to Halterio's own edge only. A debug build takes two launch
arguments for testing:

- `-edgeURL <url>`: another edge (local or staging).
- `-devAccount <user>@<org>` uses an account on a local edge without saving sign-in
  credentials. The app still saves session summaries for offline use. The web rig
  (`scripts/web/dev-rig.sh start`) uses `-edgeURL http://127.0.0.1:27740 -devAccount rig-user@rig-org`.

`scripts/ios/live-account-smoke.sh` starts that rig and runs `LiveAccountTests`: signed
in, no pairing, the phone reaches a rig computer through the relay, checks the
permissions it reports, runs a session on the mock agent and loses it all on
sign-out. Open a computer and scroll to **Access for this phone** to see those
permissions. Pull down to refresh them.

`scripts/mobile/live-account-cloud.sh --ios` checks a Cloud computer reached by the
phone itself (MC2). The Rust example and `LiveAccountCloudTests` each get a fresh
local computer. The test service lists the computer's public identity when the
creator pairs, so the app can check the pairing against the account directory.
The signed-in app checks the creator's permissions, runs a session there, stops
the computer and forgets the pairing on sign-out.

The dev edge has no WorkOS, so it can't play a sign-in.
`scripts/mobile/fake-account-edge.py` does, for trying the flow by hand: run it, launch
with `-edgeURL http://127.0.0.1:27940`, and tap Sign in to Halterio. It checks PKCE as
WorkOS does and makes refresh tokens single use; `--workspaces 0` shows Create your
workspace, `--workspaces 2` the chooser, and `--token-seconds 75` rotates the tokens on
nearly every read, which shows whether the app keeps each new pair across a relaunch.

## Voice

The mic beside Send dictates (docs/design/mobile-app.md §4.11): tap to record hands-free, or
hold to talk and let go to send, sliding up to lock or left to cancel. Stop puts the words
in the draft, Send sends them. Settings → Voice picks where the words are made:
**This phone** (on-device only: `SpeechAnalyzer` on iOS 26, else `SFSpeechRecognizer` with
`requiresOnDeviceRecognition`) or **Another computer** (16 kHz mono PCM16, kept in memory, sent
with `Link.transcribeAudio`).

The code is `Halterio/Voice/`; `Live/` is adapted from OpenCode's mobile app
(`THIRD_PARTY_NOTICES.md`). `DictationController` holds the rules for a press and where the
words go, the same as Android's; `LiveDictation` is one recording; `DictationAudio` owns the
audio session. The scope is drawn with Metal (`DotScopeShaders.metal`): if Xcode says the Metal
toolchain is missing, run `xcodebuild -downloadComponent MetalToolchain`.

Simulators have no microphone that works. A debug build takes `-voiceInputFile <absolute
path to a .wav>`: pressing the mic "plays" that file from the start, converted as the
microphone's audio would be. With `-demo YES` too, the
demo's composers use this phone's real recognizer (no computer needed):

```sh
say -o /tmp/dictation.wav --data-format=LEI16@16000 "Also check the token refresh"
xcrun simctl launch booted com.halterio -demo YES -voiceInputFile /tmp/dictation.wav
```

## App lock

Settings → Security → **Require Face ID** (docs/design/mobile-app.md §4.4a). In a simulator,
enroll Face ID (Features → Face ID → Enrolled, or
`xcrun simctl spawn <udid> notifyutil -s com.apple.BiometricKit.enrollmentChanged 1` then
`… notifyutil -p com.apple.BiometricKit.enrollmentChanged`) and answer the prompt with
`… notifyutil -p com.apple.BiometricKit_Sim.pearl.match` (or `.nomatch`).

## Captures

For a request in a debug build, use `-screen thread -demoSpeed 0 -requestFixture plan`.
Replace `plan` with `binary`, `long`, `editor`, `offline` or `failed` to check two-choice
permissions, clipping, prefilled text, disconnection or a failed answer. Use
`-screen threads` for the same request in the session list.

The app uses your paired computers. Like the desktop's fixtures, `-screen` switches to
the scripted demo and opens a screen (`-demo YES` for the demo without one):
`-screen threads|snoozed|snoozeSheet|wslComputers|wslNewThread|wslThreads|thread|changes|sideChats|sideChat|continued|continuedOriginal|pullRequest|pullRequestReview|pullRequestBlocked|newThread|review|computers|computer|settings|appearance|pair|voice|dictating|dictated`,
the composer `modelPicker|modelPickerAgent|composerAttachments|slashCommands|attachmentMessage`
(the model picker on the favorites tab and on an agent's, files picked, the "/" list, a sent message with files),
New session's project screen `projectPicker|projectPickerCloud|projectPickerWsl|addProject|addProjectBlocked|projectFolders|projectClone|projectGithub`
(a computer's projects, a Cloud computer's with GitHub, a Windows computer's with a distro, Add project,
the same on a computer this phone may not change, the folder browser, a clone, the account's repositories),
the app lock `lock|lockSettings|lockUnavailable` (the lock screen over the demo, Settings → Security
with the lock on, and the switch on a phone without a passcode; the demo's lock unlocks without a prompt),
signed in to the demo's Halterio account `accountComputers|accountSettings|accountCloudComputer|accountComputer|accountThread`
(any screen with `-demoAccount YES`), and, also signed in, since Cloud comes with the
account, Cloud through a computer that relays it (MC1) `cloudNewThread|cloudMissing|cloudThread|cloudAsleep|cloudWaking`.
How agents use Cloud (docs/design/cloud-providers.md §5, signed in): the warning and an older edge's limits on Computers
`accountComputersWarning|accountComputersOld`, the page `accountCloudUse|accountCloudUseMax|accountCloudUseNever|accountCloudUseNumber`;
`-demoUse warning|max|never|old` sets it on any of these screens.
Cloud sandboxes (docs/design/cloud-sandboxes.md §10, signed in): the dock's line
`sandboxLine|sandboxCreating|sandboxStarting|sandboxSyncing|sandboxReady|sandboxStopped|sandboxError|sandboxHeld|sandboxKeyboard`,
the Sandbox sheet `sandboxSheet|sandboxSheetHeld|sandboxSheetAsleep|sandboxSheetError`, a run's output
`sandboxOutput|sandboxOutputEnded`, the transcript `sandboxTranscript`, and the Computers tab
`sandboxComputers|sandboxComputer|sandboxComputerBusy`. A running sandbox's timer ticks, so
`HALTERIO_CAPTURE_TRIES=0` keeps `capture.sh` from waiting for two equal shots.
Signed out the demo has no Cloud
(`-prTab Activity` for the PR's second tab),
`-effect none|dither|ascii|halftone|scanlines`, and `-demoSpeed 0` for no delays.
Live mode takes `-tab threads|review|computers` and `-openChat <chat id>`.

```sh
scripts/ios/capture.sh target/ios-captures            # every screen
HALTERIO_EFFECT=halftone scripts/ios/capture.sh target/ios-captures newThread
HALTERIO_SIM='iPad Pro 13-inch (M5)' scripts/ios/capture.sh target/ios-ipad thread changes
```

## iPad

At a regular width of 700 points or more the app is two columns: the tab's root as a
sidebar and what it opened beside it (docs/design/mobile-app.md §3.1, `SplitLayout`).
Narrower it is the iPhone's layout. Both read `AppModel.paths`, so resizing keeps the
open session. `SplitLayoutTests` in `HalterioUITests` run on an iPad simulator (they
skip on a phone or a narrow window) and type the hardware-keyboard shortcuts. An iPad
simulator in iPadOS 26's windowed mode opens apps in a window, which is the way to try
resizing: drag its corner, or tap its green control to fill the screen.

## Layout

| Folder | What |
| --- | --- |
| `Halterio/App` | entry point, `AppModel` (navigation, launch arguments) |
| `Halterio/Design` | Halterio Dark tokens (docs/design/halterio-identity.md §2), Hanken Grotesk and JetBrains Mono, `matteGlass`, components, `ScreenHeader` |
| `Halterio/Wallpaper` | background store, effect rasterizers (port of `new_thread_background_effects.rs`), hero with fade and composer cutout |
| `Halterio/Model` | entities, attention grouping (port of `halterio_proto::view`), `Workspace` store, `DemoBackend` |
| `Halterio/Link` | `LiveBackend` (one connection per computer: Direct Link, then the account relay; streams, commands), its account side (`LiveBackend+Account`), wire types, Keychain identity, paired-host store; `Generated/` is UniFFI output |
| `Halterio/Account` | the Halterio account: sign-in in the browser sheet, workspace (`AccountModel`); the token pair in the Keychain (`AccountStore`) |
| `Halterio/Lock` | the optional app lock (docs/design/mobile-app.md §4.4a): `AppLockState` (pure rules), `AppLock` (Face ID, settings), the lock screen and its window |
| `Halterio/Pairing` | `halterio://pair` offer and 12-character code parsers (ports of `crates/remote/src/offer.rs`) |
| `Halterio/Screens` | Threads, Thread, Changes, Review, New thread, Computers, Settings, Pair |
| `HalterioTests` | Swift Testing: grouping, formatting, workspace actions, effects, framing, offers, live mapping, the account, and stream items recorded from a real engine (`Fixtures/`); `LiveHostTests` runs against a host, `LiveAccountTests` against the rig |

Fonts come straight from `crates/ui/assets/fonts`; provider marks are copies of
`crates/ui/assets/icons/*-mark.svg`.
