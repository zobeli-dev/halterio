#!/usr/bin/env node
// Run by `dev-rig.sh start` once the engines listen: waits until every rig
// engine is assembled (EngineReady) and hosts its device room on the edge,
// registers its scratch git project as a space (idempotent: a space with the
// same path is reused), and writes deviceId / spaceId into the manifest.
// Usage: node scripts/web/rig-seed.mjs <rig.json>
import { writeFileSync } from 'node:fs';
import { edgeJson, ipcClient, loadManifest, manifestPath, sleep } from './rig-lib.mjs';

const path = manifestPath();
const manifest = loadManifest(path);

for (const engine of manifest.engines) {
  const ipc = await ipcClient(engine);
  await ipc.call('EngineReady', {}, 60000);
  const info = await ipc.call('EngineInfo');
  engine.deviceId = info.deviceId;
  engine.workspaceScope = info.workspaceScope;
  const spaces = (await ipc.call('WatchSpaces')) ?? [];
  let space = spaces.find(s => s.deviceId === info.deviceId && s.path === engine.project);
  if (!space) {
    const spaceId = crypto.randomUUID();
    await ipc.call('Mutate', {
      op: 'createSpace', spaceId, deviceId: info.deviceId, path: engine.project,
      name: engine.name, gitDetected: true,
    });
    space = { id: spaceId };
  }
  engine.spaceId = space.id;
  ipc.close();

  // The relay is usable once the engine's host socket joined its device room.
  let status;
  for (let waited = 0; waited < 30000; waited += 250) {
    status = await edgeJson(manifest, `/device/${info.deviceId}/status`);
    if (status.body?.hostConnected) break;
    await sleep(250);
  }
  if (!status.body?.hostConnected) {
    throw Error(`${engine.name}: no host socket on the edge after 30 s (${JSON.stringify(status)})`);
  }
  console.log(`engine ${engine.name}: device ${info.deviceId} scope ${info.workspaceScope} space ${engine.spaceId} relay host connected`);
}
writeFileSync(path, `${JSON.stringify(manifest, null, 2)}\n`);
