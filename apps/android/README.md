# Halterio for Android

The Android twin of the iOS app (`apps/ios`): Jetpack Compose, controlling agents on
your computers over Direct Link, or through your Halterio account. Design: [docs/design/mobile-app.md](../../docs/design/mobile-app.md).
Every screen, word and rule follows the iOS app; where Android differs, it says so below.

The Noise pairing and connection code is the desktop's (`crates/remote`), built for
Android as `crates/mobile-link` and called through UniFFI's Kotlin bindings (JNA).
Everything above it is Kotlin: `link/LiveBackend.kt` turns the engine's watch streams
into the screens' models and the screens' actions into RPCs.

You reach a computer by pairing with it, by signing in to the Halterio account it uses,
or both. Neither needs the other.

## Pair with a computer

On the computer: Settings → Remote access → turn on **Allow remote control**, then
**Start pairing**. On the phone: Computers → **Pair a computer**, then scan the QR code,
paste the pairing link, or type the 12-character code plus the computer's address (shown
under "Listening on"). Approve the phone on the computer. A `halterio://pair?…` link
opened anywhere on the phone also starts pairing.

## Halterio account

Settings → **Sign in to Halterio** (also on Computers, the empty Sessions list and New
session with no computer) opens Halterio's sign-in page in a browser tab; the sign-in
comes back to the app as `halterio://auth/callback?…`. Signed in, the phone:

- lists every computer of the account and reaches each through the account relay
  ("Connected · Halterio account"). A computer that is also paired keeps one connection,
  which tries Direct Link first and the account after;
- lists the account's Cloud computers straight from Halterio: add one, start and stop
  them. It pairs with each running one by itself, so it talks to the Cloud computer
  directly with no other computer online;
- says how agents use Cloud, and changes it: as many machines as they need or a maximum, when to
  warn, when idle machines stop (`screens/CloudUseScreen.kt`);
- signs agents (Claude Code, Codex) in on a Cloud computer, from its page;
- shows the account’s workspace and cloud provider in Settings.

Sign out keeps the computers you paired and drops the account's other computers and its
Cloud computers from the phone. The code is `account/` (sign-in, the stored account),
`link/LiveBackendAccount.kt` (the account in the live backend) and `model/Account.kt`.

Debug builds take two overrides as intent extras; a release build ignores both, because
any app on the phone can send extras:

- `edgeURL`: another edge than Halterio's own (local or staging);
- `devAccount` takes `user@org` on a local edge without saving sign-in credentials.
  The app still saves session summaries for offline use.

Against the dev rig (`scripts/web/dev-rig.sh`, its edge on port 27840):

```sh
adb reverse tcp:27840 tcp:27840
adb shell am start -n com.halterio.debug/dev.halterio.android.app.MainActivity \
  --es edgeURL http://127.0.0.1:27840 --es devAccount rig-user@rig-org
```

Computers then lists the rig's engines as "Connected · Halterio account", and a session
started on one from New session is answered by its mock agent.
Open an engine and scroll to **Access for this phone**. Check that the name stays
in the header and that Refresh shows the computer's reported permissions. A new
phone starts with Observe, Drive, Review and Cloud on these computers.
`cargo run -p halterio-mobile-link --example account-live -- http://127.0.0.1:27840 rig-user rig-org`
shows what the Rust layer returns for the same account.

## Composer

The session composer and New session share the desktop's composer rules, over the same RPCs as
the web app (no engine changes):

- **Model picker.** The model chip (provider mark, model, effort, ⚡ when fast mode is on) opens a
  sheet laid out like the desktop panel: a rail of ★ Favorites and the computer's agents, a
  searchable model list with stars (kept on this phone under `halterio.model.favorites`, the
  web's shape), Reasoning with the model's full ladder, option rows such as Context window, and a
  `Standard | ⚡ Fast` footer with `ultracode` as its switch. A model of another agent starts from
  that agent's defaults. Every `createChat` and `run` carries the chosen `modelOptions`; a
  session the phone didn't change passes its own `config.modelOptions` through.
- **Files and images.** **+** → Photos (the system Photo Picker), Camera, Files. Up to 12 files
  of 32 MB each; HEIC/HEIF become JPEG. On send each goes up to the computer the session runs on
  (`UploadChunk` in 510 000-byte chunks, three in flight, then `UploadCommit`), and the message
  carries the desktop's attachment trailer plus `request.attachments`. While a turn runs they are
  queued (`QueueMessage {attachments}`, needs `message-queue-attachments-v1`). A failed send keeps
  the draft and the files. Sent images show as thumbnails (`ReadAttachmentChunk`).
- **Slash commands.** A draft that is a lone `/token` lists `ListCommands` plus skills with a
  slash command (`ListSkills`); a row completes the token, and the text is sent as typed.

The rules are `model/ModelCatalog.kt` and `model/ComposerLogic.kt` (tested in `ComposerTests.kt`);
demo screens `modelPicker`, `newModelPicker`, `codexPicker`, `attachments`, `newAttachments`,
`slashCommands`.

## Projects

New session's **Project** opens a screen of its own, not a menu: the computer's projects with
their folders under the names (a WSL distro's under its name), search, a Cloud computer's
GitHub repositories, and **Add a project**. The computer's page (Computers → a computer) has
the same **Add project** row. A project is added three ways, on the computer or on a distro
it relays:

- **Folder**: browse the computer's own folders (`ListFolders`, `ListDrives`) and add one
  (`Mutate createSpace`). A folder that is already a project is picked, not added twice.
- **Git address**: `owner/name`, a github.com link or any address git takes (`CloneRepo`),
  into Halterio's folder for clones or one you pick.
- **GitHub**: one of the account's repositories, when signed in.

Adding needs the computer connected and the pairing's **Workspace** access; otherwise the
page says which one is missing. Paths are the computer's text (`D:\Git\app` on Windows),
never files of this phone: `model/ProjectAdding.kt` (`RemotePath`, `CloneSource`,
`ProjectPicking`), `link/LiveBackendProjects.kt`, `screens/ProjectPickerScreen.kt`, tested in
`ProjectAddingTests.kt`.

A choice that needs room (the project, adding one, the model) is a full-screen page on a
phone and a centred dialog (560 × 680 dp at most, inside the window's margins) on a window
at least 600 dp wide: `Adaptive.picker` and `design/PickerScreen.kt`. Back, the system's and
the header's, leaves a pushed page first and then closes. Where Android differs from iOS: the
picker is a dialog window of its own (so it also covers a sheet it was opened from) with its
own slide, not a system sheet.

## Voice

The mic beside Send (session composer and New session) dictates
(docs/design/mobile-app.md §4.11): tap to record hands-free, or hold to talk and let go to
send, sliding up to lock or left to cancel. Stop puts the words in the draft, Send sends
them. Settings → **Voice** picks where speech becomes text:

- **This phone**: `SpeechRecognizer.createOnDeviceSpeechRecognizer` (Android 12 and
  later, when the phone has on-device recognition). Never a cloud recognizer: without
  on-device recognition it says so and points to a computer.
- **Another computer**: the phone records 16 kHz mono PCM16 into memory (`AudioRecord`)
  and the chosen computer transcribes it with its speech model (mobile-link's
  `transcribeAudio`), a minute at most. The audio is never written to disk.

The microphone permission is asked for at the first recording. The code is `voice/`;
`voice/live/` is adapted from OpenCode's mobile app (`THIRD_PARTY_NOTICES.md`).
`DictationController` holds the rules for a press and where the words go, the same as the iOS
app's. A hands-free recording goes on while the app is away (`DictationRecordingService`).

Emulators have no usable microphone, so debug builds take a WAV file instead
(`voiceInputFile` intent extra, or `&voiceInput=` on a demo link; a release build ignores
both). The mic then "records" the file in real time from the touch, and stop ends it. A bare
name is a file in the app's own files, where the app can read it:

```sh
say -o speech.wav --data-format=LEI16@16000 "Run the auth tests again."   # or any WAV
adb push speech.wav /data/local/tmp/voice.wav
adb shell run-as com.halterio.debug cp /data/local/tmp/voice.wav files/voice.wav
adb shell am start -n com.halterio.debug/dev.halterio.android.app.MainActivity --es voiceInputFile voice.wav
# On the demo (its dictation then uses the phone's recognizer, or the demo's computers):
adb shell am start -d "'halterio://demo?screen=thread&speed=0&voiceInput=voice.wav'"
```

Any PCM or float WAV works; it is converted to 16 kHz mono. For "Another computer" it
replaces the microphone (no permission asked). For "This phone" it reaches the on-device
recognizer through `EXTRA_AUDIO_SOURCE`, Android 13 and later only.

## Build and run

Needs JDK 17+, the Android SDK with platform 35 and an NDK (Android Studio installs
both), and Rust with `cargo-ndk` and the Android target:

```sh
cargo install cargo-ndk
rustup target add aarch64-linux-android          # x86_64-linux-android for an Intel emulator
echo "sdk.dir=$HOME/Library/Android/sdk" > apps/android/local.properties   # or set ANDROID_HOME
```

Gradle builds the Rust library before every build (`scripts/android/build-link.sh`:
`libhalterio_mobile_link.so` and the Kotlin bindings, both under `app/build/rust`, not
committed); cargo makes repeat builds cheap. `-PskipRust` skips it when only Kotlin changed.

```sh
cd apps/android
./gradlew :app:installDebug                      # on the running emulator or a USB phone
./gradlew :app:testDebugUnitTest                 # JVM unit tests
```

In the debug app, `halterio://demo?screen=thread&speed=0&requestFixture=plan`
shows a two-question review. Replace `plan` with `binary`, `long`, `editor`,
`offline` or `failed` for a two-choice permission, clipping, prefilled text,
disconnection or a failed answer. Use `screen=threads` for the session list.

Or open `apps/android` in Android Studio. `scripts/android/install-device.sh` builds,
installs and launches. Builds are arm64-v8a, which covers phones and the emulator on Apple
silicon; `HALTERIO_ANDROID_ABIS="arm64-v8a x86_64"` adds more.

## Google Play

The Play listing's package is `com.halterio` (release builds); debug builds are
`com.halterio.debug`, so both install side by side. The Kotlin code stays in
`dev.halterio.android`.

`scripts/android/bundle-release.sh <version-code>` builds the signed `.aab` for Play
(every upload needs a higher version code). It's signed with the upload key at
`~/.android/halterio-upload.jks` (`HALTERIO_UPLOAD_KEYSTORE` overrides), whose password
is in the macOS Keychain (service `halterio-android-upload`, account `upload`); neither
is in the repo. Play App Signing re-signs the app for devices, so a lost upload key can be
reset from Play Console. Without `HALTERIO_UPLOAD_KEYSTORE`, release builds are unsigned.

## Tests

`app/src/test` runs on the JVM: side chats (through a host build of `crates/mobile-link`,
loaded by JNA from `target/debug`, so the Kotlin side runs the same Rust rules), grouping, formatting, workspace actions on the demo,
effects and framing, offer and code parsing, wire decoding, transcript deltas, live
mapping, change-request assessment and handoff prompts, and the Halterio account (its wire
shapes, the stored account, the demo signed in), and voice mode (where dictated words go,
the stored choice, the WAV feed). Recorded engine replies are read
straight from `apps/ios/HalterioTests/Fixtures`, so both apps pin the same wire contract.

## End-to-end test

`scripts/android/live-smoke.sh <data-dir> <ipc-port>` drives a running engine (start it with
`HALTERIO_HARNESS=mock`): it turns on loopback remote access, opens a pairing offer,
forwards the device's port with `adb reverse`, opens the offer in the app and approves it.
Then start a session from the app; the mock harness answers.

`scripts/android/live-cloud-smoke.sh [rig-dir]` does the same for Cloud (MC1) with nothing
real behind it: two isolated headless engines and a fake edge (`scripts/ios/fake-cloud-edge.py`),
the "desktop" signed in to it and paired with the "Cloud computer" over loopback, one empty
session made on the Cloud computer, and the app paired with the desktop holding `cloud`
and signed in to the fake edge as the rig's account (Cloud comes with the account: launched
again without the `edgeURL` and `devAccount` extras, the app shows the computer and no
Cloud). The rig stays up (`HALTERIO_RIG_HOLD`, 600 s) for the checks on screen: Cloud computers on
Computers (Stop / Start show up as `COMPUTER stop|start` in `<rig>/edge.log`), the session
on the Cloud computer answering, and New session → Cloud reaching the Cloud computer, which
refuses the mock agent in its own words. The rig uses Node 22 or newer and the web
rig's IPC client to reach both engines.

## Captures

The app uses your paired computers. Debug builds also open the scripted demo from a link,
the counterpart of the iOS `-screen` argument:
`halterio://demo?screen=<name>&effect=<effect>&speed=0&prTab=Activity`, with
`screen` one of
`threads|thread|changes|pullRequest|pullRequestReview|pullRequestBlocked|newThread|review|computers|computer|settings|appearance|pair|parentThread|sideChats|sideChat|continued|continuedOriginal`,
voice mode `voice|dictating|dictated` (Settings → Voice with a computer chosen, a recording,
words added to a draft; scripted, no microphone),
or for Cloud through a computer that relays it (MC1)
`cloudNewThread|cloudMissing|cloudThread|cloudAsleep|cloudWaking` (these sign the demo in:
Cloud comes with the account, and signed out the demo has none),
or New session's project screen `projectPicker|projectPickerCloud|projectPickerWsl|addProject|addProjectBlocked|projectFolders|projectClone|projectGithub`
(a computer's projects, a Cloud computer's with GitHub, a Windows computer's with a distro, Add project,
the same on a computer this phone may not change, the folder browser, a clone, the account's repositories),
or signed in to the demo's Halterio account
`accountComputers|accountSettings|accountCloudComputer|accountComputer|accountThread`
(a screen whose name starts with `account` signs the demo in; `&account=1`, or the extra
`--ez demoAccount true`, does it for any other screen),
or the app lock `lock|lockSettings|lockUnavailable` (the lock screen over the demo, Settings → Security with
the lock on, the switch on a phone without a screen lock; the demo's lock unlocks without a prompt),
or Settings → Notifications `notifications|notificationsDenied` (the demo's own switches, reset at
each launch: Needs you and Finished on, `build-box` off; Android's answer fixed to allowed, or
denied) and `notificationSample` (asks Android for real, then posts sample notifications about
4 s after launch for the demo sessions that wait on you or finished),
or Cloud sandboxes (docs/design/cloud-sandboxes.md §10; these sign the demo in), the same names as
iOS: `sandboxLine|sandboxCreating|sandboxStarting|sandboxSyncing|sandboxReady|sandboxStopped|sandboxError|sandboxHeld|sandboxKeyboard`,
`sandboxSheet|sandboxSheetHeld|sandboxSheetAsleep|sandboxSheetError`, `sandboxOutput|sandboxOutputEnded`,
`sandboxTranscript`, `sandboxComputers|sandboxComputer|sandboxComputerBusy`.
Intent extras work too (`am start … --es screen thread --es demoSpeed 0`, `--es tab`,
`--es openChat <id>`, `--es pairOffer 'halterio://pair?…'` in live mode).

```sh
scripts/android/capture.sh target/android-captures            # every screen
HALTERIO_EFFECT=halftone scripts/android/capture.sh target/android-captures newThread
```

`HALTERIO_CAPTURE_DELAY=10` waits longer before each capture (default 3 s): a tablet emulator
on a busy machine needs it, or a capture shows the screen before its picker opened.

## Tablets and unfolded phones

Phones stay portrait; tablets and unfolded phones turn, resize and run in split screen.
From a window 680 dp wide the app is a split view: the tab's list (with its tab bar) as a
sidebar, the open session or page beside it. Ctrl+N opens New session, Ctrl+Enter sends.
Rules and numbers: [docs/design/mobile-app.md](../../docs/design/mobile-app.md) §3.2 and
`app/Adaptive.kt`. Every demo link works on a tablet too; `screen=threads` shows the empty
pane, `screen=thread` a session in it. An emulator for it:

```sh
avdmanager create avd -n Halterio_Tablet -k "system-images;android-35;google_apis;arm64-v8a" -d "10.1in WXGA (Tablet)"
# then in ~/.android/avd/Halterio_Tablet.avd/config.ini: hw.lcd.width = 2560, hw.lcd.height = 1600,
# hw.lcd.density = 320 (the Pixel Tablet's 1280 × 800 dp), hw.keyboard = yes
```

## Layout

| Folder (`app/src/main/java/dev/halterio/android`) | What |
| --- | --- |
| `app` | `MainActivity`, `AppModel` (navigation stacks per tab, launch options), `Adaptive` (phone, tablet and split view rules) |
| `account` | `AccountModel` (sign in, workspace, sign out), the stored account, which edge |
| `design` | Halterio Dark tokens (the iOS table, docs/design/halterio-identity.md §2), Hanken Grotesk and JetBrains Mono, `matteGlass`, components, markdown, `ScreenHeader` |
| `wallpaper` | background store, effect rasterizers (port of `new_thread_background_effects.rs`), hero with fade and composer cutout |
| `model` | entities, attention grouping, side chats (`SideChats`, over mobile-link's `chat_families`), `Workspace` store, Cloud and the account's models, change requests, handoff prompts, `DemoBackend` |
| `link` | `LiveBackend` (one connection per computer, streams, commands), the account in it (`LiveBackendAccount.kt`), wire types, live mapping, Keystore identity, paired-host store |
| `lock` | the optional app lock (docs/design/mobile-app.md §4.4a): `AppLockState` (pure rules), `AppLock` (BiometricPrompt, the enrollment key, settings), the lock screen and Settings → Security |
| `pairing` | `halterio://pair` offer and 12-character code parsers (ports of `crates/remote/src/offer.rs`) |
| `notifications` | `NotificationRules` (which session changes notify; pure, tested), the switches (`NotificationSettings`), `Notifier` (one per process, in `HalterioApplication`), the Allow / Deny receiver |
| `screens` | Sessions, Session, Changes, Review, Pull request, New session, Computers, Settings, Pair, the account's group and sheets, agent sign-in |

Fonts come straight from `crates/ui/assets/fonts` and the demo pull requests from
`apps/ios/Halterio/Resources/Demo` (copied into the build, not the tree). Provider marks are
vector drawables converted from `crates/ui/assets/icons/*-mark.svg`.

## Where Android differs

- **Identity.** The 32-byte X25519 key is wrapped by an AES key that never leaves the
  Android Keystore and stored in `noBackupFilesDir`; backups are off for the whole app, so
  pairings never move to another phone (the iOS Keychain item is "this device only").
- **Sign-in.** The sign-in page opens in a Chrome Custom Tab (any browser when there is
  none), and its answer arrives as a link any app could send. The app only takes one that
  carries the sign-in it started; coming back without one ends the attempt quietly.
- **The account's tokens** are one file in `noBackupFilesDir`, sealed with an AES key that
  never leaves the Android Keystore (the iOS app keeps them in a "this device only"
  Keychain item).
- **Glass.** Compose can't blur what's behind a view, so the matte tints are a little denser
  than on iOS, which draws them over a live blur. Opaque glass is identical.
- **QR codes** are read with CameraX and ZXing, without Google Play services.
- **Navigation.** System back pops the current tab's stack, closes New session and Pair, and
  steps back from the code entry to the scanner.
- **Bindings.** UniFFI's Kotlin exceptions can't have a field named `message`, so
  `crates/mobile-link/uniffi.toml` renames `LinkError`'s fields to `reason` for Kotlin only.
- **Which size?** for a new Cloud computer is a dialog (an action sheet on iOS).
- **Notifications.** One channel per category (Needs you is high importance, so it pops up).
  Android 13+ asks for the permission when the first switch is turned on; once it said no,
  Settings → Notifications sends you to Android settings. The notifier lives in the
  process (`HalterioApplication`), not the activity, so Allow and Deny answer without opening
  the app; a process Android stopped starts the link for the answer, and says "Couldn’t
  reach …" when it can't. There's no Live Activity.
- **App lock.** `MainActivity` is a `FragmentActivity` because androidx.biometric's prompt
  needs one. While locked the app isn't composed at all (dialogs are their own windows).
  With the lock on, the app is covered while paused (recent apps shows the live app) and the
  recents screenshot is off (Android 13+); not `FLAG_SECURE`, so screenshots and
  `capture.sh` keep working.
  Before Android 12 a notification action can't require an unlocked phone, so with the
  lock on a permission request offers Open instead of Allow / Deny. On an emulator: set a
  PIN (`adb shell locksettings set-pin 1111`), enroll a finger in Settings, and touch it
  with `adb -e emu finger touch 1`.
