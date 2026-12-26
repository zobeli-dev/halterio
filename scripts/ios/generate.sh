#!/usr/bin/env bash
# Generate apps/ios/Halterio.xcodeproj from apps/ios/project.yml (XcodeGen).
set -euo pipefail
cd "$(dirname "$0")/../../apps/ios"
command -v xcodegen >/dev/null || { echo "xcodegen not found: brew install xcodegen" >&2; exit 1; }
# The project links the Rust Direct Link framework; build it once if missing.
[ -d Frameworks/HalterioLink.xcframework ] || ../../scripts/ios/build-link.sh iphonesimulator
xcodegen generate --quiet
echo "apps/ios/Halterio.xcodeproj"
