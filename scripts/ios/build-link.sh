#!/usr/bin/env bash
# Build crates/mobile-link (Direct Link over UniFFI) for iOS and package it as
# apps/ios/Frameworks/HalterioLink.xcframework, regenerating the Swift
# bindings in apps/ios/Halterio/Link/Generated.
#
#   scripts/ios/build-link.sh [iphonesimulator|iphoneos|all]
#
# Xcode runs it before every build with $PLATFORM_NAME; cargo makes repeat
# builds cheap. Uses the `mobile` profile (always optimized).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
# Xcode's environment points cc at the app's SDK; cargo picks its own per target.
unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET 2>/dev/null || true
export IPHONEOS_DEPLOYMENT_TARGET=18.0
cd "$root"

case "${1:-${PLATFORM_NAME:-iphonesimulator}}" in
  iphonesimulator) targets=(aarch64-apple-ios-sim) ;;
  iphoneos) targets=(aarch64-apple-ios) ;;
  all) targets=(aarch64-apple-ios-sim aarch64-apple-ios) ;;
  *) echo "usage: $0 [iphonesimulator|iphoneos|all]" >&2; exit 2 ;;
esac

for target in "${targets[@]}"; do
  cargo build -q -p halterio-mobile-link --lib --target "$target" --profile mobile
done

lib() { echo "$root/target/$1/mobile/libhalterio_mobile_link.a"; }
generated="$root/apps/ios/Halterio/Link/Generated"
headers="$root/target/mobile-link-headers"
mkdir -p "$generated" "$headers"
staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
cargo run -q -p halterio-mobile-link --bin uniffi-bindgen --profile mobile -- \
  generate --library "$(lib "${targets[0]}")" --language swift --out-dir "$staging"
# Only touch the committed bindings when they changed (keeps Xcode incremental).
cmp -s "$staging/halterio_mobile_link.swift" "$generated/halterio_mobile_link.swift" \
  || cp "$staging/halterio_mobile_link.swift" "$generated/halterio_mobile_link.swift"
cp "$staging/halterio_mobile_linkFFI.h" "$headers/"
cp "$staging/halterio_mobile_linkFFI.modulemap" "$headers/module.modulemap"

# Package every slice that has been built, so switching between simulator and
# device keeps both.
args=()
for target in aarch64-apple-ios-sim aarch64-apple-ios; do
  [ -f "$(lib "$target")" ] && args+=(-library "$(lib "$target")" -headers "$headers")
done
framework="$root/apps/ios/Frameworks/HalterioLink.xcframework"
xcodebuild -create-xcframework "${args[@]}" -output "$staging/HalterioLink.xcframework" >/dev/null
mkdir -p "$(dirname "$framework")"
rm -rf "$framework"
mv "$staging/HalterioLink.xcframework" "$framework"
