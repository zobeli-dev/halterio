#!/usr/bin/env bash
# Build the Android app, run it in an emulator (or on a phone) on demo data,
# and capture screens, like scripts/ios/capture.sh.
#   scripts/android/capture.sh [out-dir] [screen ...]
# Screens: threads thread changes pullRequest pullRequestReview pullRequestBlocked
#          newThread computers computer settings appearance pair
#          parentThread sideChats sideChat (Phase 7 O4) continued continuedOriginal (DAN-130)
#          cloudNewThread cloudMissing cloudThread cloudAsleep cloudWaking (MC1)
#          accountComputers accountSettings accountCloudComputer accountComputer
#          accountThread (signed in to the demo's Halterio account, MC2)
#          accountComputersNone accountComputersReconnect accountProviders accountProvidersNone accountProvidersReconnect
#          accountProviderConnect accountProviderKey accountProviderServer accountProviderMissing
#          (the cloud provider, docs/design/cloud-providers.md §1; HALTERIO_DEMO_PROVIDER=sandboxes starts
#          from another state: none reconnect refused several sandboxes unoffered old)
#          accountComputersWarning accountComputersOld accountCloudUse accountCloudUseMax accountCloudUseNever
#          accountCloudUseNumber (how agents use Cloud, §5 there; HALTERIO_DEMO_USE=warning sets it on any
#          signed-in screen: warning max never old)
#          voice dictating dictated (phone voice mode)
#          hiveBug hiveSettingUp hiveOverview (the Hive, H5) hivePaused hiveAway hiveProposal (H6–H17) snoozed snoozeSheet (T21) wslComputers wslNewThread wslThreads (W7c)
#          notifications notificationsDenied (Settings → Notifications, §4.9)
#          lock lockSettings lockUnavailable (Settings → Security, the app lock)
#          accountLockRequests accountLockWaiting accountLockOffline accountLockCode (account lock, P5)
#          modelPicker newModelPicker codexPicker attachments newAttachments slashCommands (the phone composer)
#          sandboxLine sandboxCreating sandboxStarting sandboxSyncing sandboxReady sandboxStopped sandboxError
#          sandboxHeld sandboxKeyboard sandboxSheet sandboxSheetHeld sandboxSheetAsleep sandboxSheetError
#          sandboxOutput sandboxOutputEnded sandboxTranscript sandboxComputers sandboxComputer sandboxComputerBusy
#          sandboxDeleted sandboxSheetDeleted sandboxSheetSafety sandboxOutputReadOnly (contract additions after HC20)
#          sandboxSeveral sandboxSeveralSheet sandboxSeveralComputer (a session with several sandboxes)
#          (Cloud sandboxes, signed in)
#          projectPicker projectPickerCloud projectPickerWsl addProject addProjectBlocked
#          projectFolders projectClone projectGithub (New session's project screen and adding a project)
# HALTERIO_EFFECT=halftone picks a background effect; ANDROID_SERIAL picks a device.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$root/target/android-captures}"; shift || true
screens=("$@")
[ ${#screens[@]} -eq 0 ] && screens=(threads thread changes pullRequest newThread computers computer settings appearance pair)
sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
adb="$sdk/platform-tools/adb"

(cd "$root/apps/android" && ./gradlew -q :app:installDebug)
mkdir -p "$out"
# The first launch after an install also loads and rasterizes the wallpaper.
first=3
for screen in "${screens[@]}"; do
  # Quoted for the device's shell, which would split the link at `&`.
  "$adb" shell am start -W -a android.intent.action.VIEW -n com.halterio.debug/dev.halterio.android.app.MainActivity \
    -d "'halterio://demo?screen=$screen&effect=${HALTERIO_EFFECT:-none}&speed=0${HALTERIO_DEMO_PROVIDER:+&provider=$HALTERIO_DEMO_PROVIDER}${HALTERIO_DEMO_USE:+&use=$HALTERIO_DEMO_USE}'" >/dev/null
  sleep $(( ${HALTERIO_CAPTURE_DELAY:-3} + first ))
  first=0
  "$adb" exec-out screencap -p > "$out/$screen.png"
  echo "$out/$screen.png"
done
