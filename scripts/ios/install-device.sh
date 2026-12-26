#!/usr/bin/env bash
# Build Halterio for a connected iPhone, sign it with your team, install it.
#
#   HALTERIO_TEAM=<team id> scripts/ios/install-device.sh [device id]
#
# The team isn't committed (it's whoever builds). Find yours in Xcode →
# Settings → Accounts, or `defaults read com.apple.dt.Xcode IDEProvisioningTeams`.
# The phone needs Developer Mode on (Settings → Privacy & Security).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
team="${HALTERIO_TEAM:?set HALTERIO_TEAM to your Apple Developer team id}"
device="${1:-$(xcrun devicectl list devices 2>/dev/null | awk '/physical/ && /connected/ {for (i=1;i<=NF;i++) if ($i ~ /^[0-9A-F]{8}-[0-9A-F]{16}$/) print $i}' | head -1)}"
[ -n "$device" ] || { echo "no connected iPhone found" >&2; exit 1; }
"$root/scripts/ios/generate.sh" >/dev/null
xcodebuild -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio -configuration Debug \
  -destination "platform=iOS,id=$device" -derivedDataPath "$root/target/ios-derived-device" \
  -allowProvisioningUpdates DEVELOPMENT_TEAM="$team" -quiet build
xcrun devicectl device install app --device "$device" \
  "$root/target/ios-derived-device/Build/Products/Debug-iphoneos/Halterio.app" >/dev/null
echo "Installed on $device"
xcrun devicectl device process launch --device "$device" com.halterio >/dev/null 2>&1 \
  || echo "Unlock the phone and open Halterio."
