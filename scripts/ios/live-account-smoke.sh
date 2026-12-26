#!/usr/bin/env bash
# End-to-end check of the Halterio account on the phone
# (docs/design/mobile-app.md §4.10) against the web app's rig: a local edge in
# dev auth and two headless engines signed in to it on the mock agent
# (scripts/web/dev-rig.sh, which this starts when it isn't up). The simulator
# then runs HalterioTests/LiveAccountTests: signed in as the rig's account, no
# pairing, it reaches the engines through the account relay and runs a session.
#
#   scripts/ios/live-account-smoke.sh
#
# Env: HALTERIO_SIM (simulator name, default "iPhone 17 Pro"), and the rig's own
# (HALTERIO_RIG_DIR, HALTERIO_RIG_EDGE_PORT, …). Leaves the rig running:
# `scripts/web/dev-rig.sh stop` ends it.
#
# What it can't cover: the sign-in itself (the dev edge has no WorkOS; try it by
# hand with scripts/mobile/fake-account-edge.py) and Cloud computers (the rig
# has none).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
device="${HALTERIO_SIM:-iPhone 17 Pro}"
"$root/scripts/web/dev-rig.sh" start >/dev/null
eval "$("$root/scripts/web/dev-rig.sh" env)"
echo "PASS: rig up at $HALTERIO_RIG_EDGE_URL as $HALTERIO_RIG_TOKEN"
"$root/scripts/ios/generate.sh" >/dev/null
TEST_RUNNER_HALTERIO_TEST_ACCOUNT_EDGE="$HALTERIO_RIG_EDGE_URL" TEST_RUNNER_HALTERIO_TEST_ACCOUNT="$HALTERIO_RIG_TOKEN" xcodebuild test \
  -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio \
  -destination "platform=iOS Simulator,name=$device" -derivedDataPath "$root/target/ios-derived" \
  -only-testing:HalterioTests/LiveAccountTests 2>&1 \
  | grep -E "✔|✘|recorded an issue|Expectation failed|TEST SUCCEEDED|TEST FAILED" || true
