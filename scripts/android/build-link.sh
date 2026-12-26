#!/usr/bin/env bash
# Build crates/mobile-link (Direct Link over UniFFI) for Android: the shared
# library goes to apps/android/app/build/rust/jniLibs/<abi>/ and the Kotlin
# bindings to apps/android/app/build/rust/kotlin. Neither is committed.
#
#   scripts/android/build-link.sh [abi ...]     # default: arm64-v8a
#
# Gradle runs it before every build (`HALTERIO_ANDROID_ABIS` picks the ABIs);
# cargo makes repeat builds cheap. arm64-v8a covers phones and the emulator on
# Apple silicon; add x86_64 for an Intel emulator. Uses the `mobile` profile.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
cd "$root"

if [ $# -gt 0 ]; then
  abis=("$@")
else
  read -r -a abis <<< "${HALTERIO_ANDROID_ABIS:-arm64-v8a}"
fi

sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
if [ -z "${ANDROID_NDK_HOME:-}" ]; then
  ndk="$(command ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1 || true)"
  [ -n "$ndk" ] || { echo "No Android NDK under $sdk/ndk. Install one with the SDK manager." >&2; exit 1; }
  export ANDROID_NDK_HOME="$ndk"
fi

triple() {
  case "$1" in
    arm64-v8a) echo aarch64-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
    armeabi-v7a) echo armv7-linux-androideabi ;;
    *) echo "unknown ABI $1" >&2; exit 2 ;;
  esac
}

out="$root/apps/android/app/build/rust"
targets=()
for abi in "${abis[@]}"; do targets+=(-t "$abi"); done
# minSdk of the app; cargo-ndk picks the matching clang.
cargo ndk --platform 26 "${targets[@]}" -o "$out/jniLibs" \
  build -q -p halterio-mobile-link --lib --profile mobile

library="$root/target/$(triple "${abis[0]}")/mobile/libhalterio_mobile_link.so"
staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
cargo run -q -p halterio-mobile-link --bin uniffi-bindgen --profile mobile -- \
  generate --library "$library" --language kotlin --no-format --out-dir "$staging"
generated="$(find "$staging" -name 'halterio_mobile_link.kt')"
dest="$out/kotlin/dev/halterio/android/link/ffi"
mkdir -p "$dest"
# Only touch the bindings when they changed (keeps Gradle incremental).
cmp -s "$generated" "$dest/halterio_mobile_link.kt" || cp "$generated" "$dest/halterio_mobile_link.kt"
