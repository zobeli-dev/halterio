#!/usr/bin/env bash
# Archive the iOS app for the App Store and upload it to TestFlight.
#
#   HALTERIO_TEAM=<team id> ASC_KEY_ID=<key id> ASC_ISSUER_ID=<issuer id> \
#     scripts/ios/testflight.sh
#
# ASC_KEY_PATH defaults to ~/.appstoreconnect/private_keys/AuthKey_<key id>.p8
# (an App Store Connect API key, Admin or App Manager). Xcode uses it to create
# the distribution certificate and App Store profiles, and to upload.
#
# The version and build come from apps/ios/project.yml (MARKETING_VERSION,
# CURRENT_PROJECT_VERSION). Every upload needs a new build number: bump it there,
# or pass HALTERIO_BUILD=<n> for a one-off.
#
# HALTERIO_UPLOAD=0 stops after writing the .ipa to target/ios-release/export.
# The app record (bundle id com.halterio) must exist in App Store Connect first;
# Apple's API can't create it.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
team="${HALTERIO_TEAM:?set HALTERIO_TEAM to the Apple Developer team id}"
key_id="${ASC_KEY_ID:?set ASC_KEY_ID to the App Store Connect API key id}"
issuer="${ASC_ISSUER_ID:?set ASC_ISSUER_ID to the App Store Connect issuer id}"
key_path="${ASC_KEY_PATH:-$HOME/.appstoreconnect/private_keys/AuthKey_$key_id.p8}"
[ -f "$key_path" ] || { echo "no API key at $key_path" >&2; exit 1; }

version="$(awk -F'"' '/MARKETING_VERSION:/ {print $2; exit}' "$root/apps/ios/project.yml")"
build="${HALTERIO_BUILD:-$(awk -F'"' '/CURRENT_PROJECT_VERSION:/ {print $2; exit}' "$root/apps/ios/project.yml")}"
out="$root/target/ios-release"
archive="$out/Halterio-$version-$build.xcarchive"
auth=(-allowProvisioningUpdates -authenticationKeyPath "$key_path"
  -authenticationKeyID "$key_id" -authenticationKeyIssuerID "$issuer")

# Both slices, so the generated headers match the device library (a stale
# framework fails the build with missing uniffi checksum symbols).
"$root/scripts/ios/build-link.sh" all
"$root/scripts/ios/generate.sh" >/dev/null

echo "Archiving Halterio $version ($build)…"
rm -rf "$archive"
xcodebuild -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio \
  -configuration Release -destination generic/platform=iOS \
  -derivedDataPath "$out/derived" -archivePath "$archive" "${auth[@]}" \
  DEVELOPMENT_TEAM="$team" CURRENT_PROJECT_VERSION="$build" -quiet archive

destination=upload
[ "${HALTERIO_UPLOAD:-1}" = 0 ] && destination=export
options="$out/ExportOptions.plist"
cat > "$options" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>$destination</string>
  <key>teamID</key><string>$team</string>
  <key>signingStyle</key><string>automatic</string>
  <key>uploadSymbols</key><true/>
  <key>manageAppVersionAndBuildNumber</key><false/>
  <key>testFlightInternalTestingOnly</key><false/>
</dict>
</plist>
EOF

echo "Exporting ($destination)…"
rm -rf "$out/export"
xcodebuild -exportArchive -archivePath "$archive" -exportOptionsPlist "$options" \
  -exportPath "$out/export" "${auth[@]}"

if [ "$destination" = upload ]; then
  echo "Uploaded Halterio $version ($build). App Store Connect processes it in a few"
  echo "minutes, then it shows under TestFlight."
else
  echo "Wrote $out/export/Halterio.ipa"
fi
