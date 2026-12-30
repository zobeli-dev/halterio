#!/usr/bin/env bash
# Build the iOS app, run it in a simulator on demo data, and capture screens.
#   scripts/ios/capture.sh [out-dir] [screen ...]
# Screens: threads thread changes sideChats sideChat continued continuedOriginal newThread computers computer settings
#          appearance pair cloudThread cloudNewThread cloudMissing cloudAsleep cloudWaking
#          accountComputers accountSettings accountCloudComputer accountComputer accountThread
#          accountComputersNone accountComputersReconnect accountProviders accountProvidersNone accountProvidersReconnect
#          accountProviderConnect accountProviderKey accountProviderServer accountProviderMissing
#          (the cloud provider, docs/design/cloud-providers.md §1; HALTERIO_LAUNCH_ARGS='-demoProvider sandboxes'
#          starts from another state: none reconnect refused several sandboxes unoffered old).
#          accountComputersWarning accountComputersOld accountCloudUse accountCloudUseMax accountCloudUseNever
#          accountCloudUseNumber (how agents use Cloud, §5 there; HALTERIO_LAUNCH_ARGS='-demoUse warning'
#          sets it on any signed-in screen: warning max never old).
#          hiveBug hiveSettingUp hiveOverview (the Hive, H5) hivePaused hiveAway hiveProposal (H6–H17) snoozed snoozeSheet (T21) wslComputers wslNewThread wslThreads (W7c)
#          notifications notificationsDenied liveActivity notificationSample (§4.9).
#          voice dictating dictated (phone voice mode).
#          modelPicker modelPickerAgent composerAttachments slashCommands attachmentMessage (the composer).
#          projectPicker projectPickerCloud projectPickerWsl addProject addProjectBlocked projectFolders
#          projectClone projectGithub (New session's project screen and adding a project).
#          lock lockSettings lockUnavailable (Settings → Security, the app lock).
#          accountLockRequests accountLockWaiting accountLockOffline accountLockCode (account lock, P5).
#          sandboxLine sandboxCreating sandboxStarting sandboxSyncing sandboxReady sandboxStopped sandboxError
#          sandboxHeld sandboxKeyboard sandboxSheet sandboxSheetHeld sandboxSheetAsleep sandboxSheetError
#          sandboxOutput sandboxOutputEnded sandboxTranscript sandboxComputers sandboxComputer sandboxComputerBusy
#          sandboxDeleted sandboxSheetDeleted sandboxSheetSafety sandboxOutputReadOnly (contract additions after HC20)
#          sandboxSeveral sandboxSeveralSheet sandboxSeveralComputer (a session with several sandboxes)
#          (Cloud sandboxes, signed in).
#          HALTERIO_EFFECT=halftone picks a background effect.
# HALTERIO_SIM picks the simulator: 'iPad Pro 13-inch (M5)' captures the split layout
# (docs/design/mobile-app.md §3.1) in the orientation the simulator is in. Its
# Settings → Multitasking & Gestures must be on full-screen apps, or the app opens in a
# window that may be too narrow for two columns.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$root/target/ios-captures}"; shift || true
screens=("$@")
[ ${#screens[@]} -eq 0 ] && screens=(threads thread changes sideChats sideChat newThread computers computer settings appearance pair)
device="${HALTERIO_SIM:-iPhone 17 Pro}"
derived="$root/target/ios-derived"

"$root/scripts/ios/generate.sh" >/dev/null
xcodebuild -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio -configuration Debug \
  -destination "platform=iOS Simulator,name=$device" -derivedDataPath "$derived" \
  -quiet build
app="$derived/Build/Products/Debug-iphonesimulator/Halterio.app"

xcrun simctl boot "$device" 2>/dev/null || true
xcrun simctl bootstatus "$device" -b >/dev/null
xcrun simctl status_bar "$device" override --time 9:41 --batteryState charged --batteryLevel 100 \
  --cellularBars 4 --wifiBars 3 >/dev/null 2>&1 || true
xcrun simctl install "$device" "$app"
mkdir -p "$out"
for screen in "${screens[@]}"; do
  xcrun simctl terminate "$device" com.halterio >/dev/null 2>&1 || true
  # HALTERIO_LAUNCH_ARGS adds launch arguments, e.g. a larger text size:
  # '-UIPreferredContentSizeCategoryName UICTContentSizeCategoryXXL'.
  # shellcheck disable=SC2086
  xcrun simctl launch "$device" com.halterio -screen "$screen" -effect "${HALTERIO_EFFECT:-none}" -demoSpeed 0 ${HALTERIO_LAUNCH_ARGS:-} >/dev/null
  # Screens that open a sheet need longer, and a busy machine longer still:
  # after the delay, wait (up to ~15 s) until two shots a second apart match.
  case "$screen" in
    newThread|cloudNewThread|cloudMissing|sideChats|pair|modelPicker|modelPickerAgent|accountProvider*|projectPicker*|addProject*|projectFolders|projectClone|projectGithub) wait=$(( ${HALTERIO_CAPTURE_DELAY:-3} + 2 )) ;;
    *) wait="${HALTERIO_CAPTURE_DELAY:-3}" ;;
  esac
  sleep "$wait"
  xcrun simctl io "$device" screenshot --type=png "$out/$screen.png" >/dev/null 2>&1
  # A screen with a ticking clock never matches: HALTERIO_CAPTURE_TRIES caps the wait.
  for _ in $(seq "${HALTERIO_CAPTURE_TRIES:-15}"); do
    sleep 1
    xcrun simctl io "$device" screenshot --type=png "$out/.$screen.next.png" >/dev/null 2>&1
    if cmp -s "$out/$screen.png" "$out/.$screen.next.png"; then break; fi
    mv "$out/.$screen.next.png" "$out/$screen.png"
  done
  rm -f "$out/.$screen.next.png"
  echo "$out/$screen.png"
done
