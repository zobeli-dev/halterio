#!/usr/bin/env bash
# Build the Play Store bundle (.aab), signed with the upload key.
#
#   scripts/android/bundle-release.sh <version-code> [version-name]
#
# Every upload to Play needs a higher version code. The upload key lives
# outside the repo (HALTERIO_UPLOAD_KEYSTORE, default ~/.android/halterio-upload.jks)
# and its password in the macOS Keychain (service halterio-android-upload,
# account upload). Play App Signing re-signs the app for devices, so a lost
# upload key can be reset from Play Console.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
code="${1:?version code (higher than the last upload)}"
name="${2:-0.1.0}"
export HALTERIO_UPLOAD_KEYSTORE="${HALTERIO_UPLOAD_KEYSTORE:-$HOME/.android/halterio-upload.jks}"
[ -f "$HALTERIO_UPLOAD_KEYSTORE" ] || { echo "No upload key at $HALTERIO_UPLOAD_KEYSTORE" >&2; exit 1; }
if [ -z "${HALTERIO_UPLOAD_PASSWORD:-}" ]; then
  HALTERIO_UPLOAD_PASSWORD="$(security find-generic-password -s halterio-android-upload -a upload -w)"
  export HALTERIO_UPLOAD_PASSWORD
fi
cd "$root/apps/android"
./gradlew -q :app:bundleRelease -PversionCode="$code" -PversionName="$name"
bundle="$root/apps/android/app/build/outputs/bundle/release/app-release.aab"
jarsigner -verify "$bundle" >/dev/null && echo "$bundle"
