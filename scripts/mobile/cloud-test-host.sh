#!/usr/bin/env bash
# Shared by the phone smoke tests. The desktop must connect to its Cloud
# computer through Settings' normal route. An ordinary Direct Link pairing
# does not make a machine a Cloud computer, even if the edge lists its id.

# The calling rig owns the two engines, their temporary paths and cleanup.
: "${root:?}" "${rig:?}" "${bin:?}" "${org:?}" "${cloud_id:?}"

start_test_cloud_edge() {
  local edge="$1" ipc="$2" link="$3" cloud="$rig/cloud"
  HOME="$cloud/home" HALTERIO_DATA_DIR="$cloud/data" HALTERIO_IPC_PORT="$ipc" \
    FAKE_EDGE_BIN="$bin" FAKE_EDGE_ADDRESS="127.0.0.1:$link" \
    python3 -I "$root/scripts/ios/fake-cloud-edge.py" "$edge" "$org" "$cloud_id" >"$rig/edge.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 1 50); do
    (exec 3<>"/dev/tcp/127.0.0.1/$edge") 2>/dev/null && return
    sleep 0.1
  done
  echo "FAIL: the test edge didn't start" >&2
  return 1
}

connect_test_cloud_host() {
  local desktop_port="$1" seed_port="${2:-}"
  node --input-type=module - "$root" "$rig" "$desktop_port" "$cloud_id" "$seed_port" <<'JS'
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
const [root, rig, port, device, seedPort] = process.argv.slice(2);
const { ipcClient } = await import(pathToFileURL(root + '/scripts/web/rig-lib.mjs'));
const host = await ipcClient({ dataDir: rig + '/desktop/data', ipcPort: Number(port) });
try {
  const list = await host.call('CloudComputers');
  const computer = list.computers.find(row => row.deviceId === device);
  assert(computer, 'The fixture computer is missing from the account');
  const { hostId } = await host.call('CloudComputerConnect', { id: computer.id });
  assert.equal(hostId, device);
} finally {
  host.close();
}
// The Android walkthrough starts with an empty session on the Cloud computer.
if (seedPort) {
  const cloud = await ipcClient({ dataDir: rig + '/cloud/data', ipcPort: Number(seedPort) });
  try {
    assert.equal((await cloud.call('EngineInfo')).deviceId, device);
    await cloud.call('Mutate', {
      op: 'createChat', chatId: crypto.randomUUID(), deviceId: device,
      config: { harness: 'mock', sandbox: 'workspace-write', modelOptions: {} },
    });
  } finally {
    cloud.close();
  }
}
JS
}
