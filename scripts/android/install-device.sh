#!/usr/bin/env bash
# Build and install the debug app on a connected phone (USB debugging on) or a
# running emulator, then launch it. ANDROID_SERIAL picks one of several.
#   scripts/android/install-device.sh
# A phone usually needs arm64-v8a only (the default); an Intel emulator needs
# HALTERIO_ANDROID_ABIS="x86_64".
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
adb="${ANDROID_HOME:-$HOME/Library/Android/sdk}/platform-tools/adb"
(cd "$root/apps/android" && ./gradlew -q :app:installDebug)
"$adb" shell am start -n com.halterio.debug/dev.halterio.android.app.MainActivity >/dev/null
echo "Installed and launched com.halterio.debug"
