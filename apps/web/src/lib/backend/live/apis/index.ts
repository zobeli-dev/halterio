// The LiveBackend's surface APIs: one line per API, `export { <name> } from "./<name>";`,
// where ./<name>.ts exports `function <name>(deps: LiveApiDeps): <Name>Api`. Kept in the
// same order as demo/apis/index.ts. backend.ts `SurfaceApis` lists what must be here.
// Replace your API's slot line with its export; keep the blank lines around it.

export { terminal } from "./terminal";

export { files } from "./files";

export { screen } from "./screen";

export { sideChat } from "./sideChat";

export { commit } from "./commit";

export { pullRequestComments } from "./pullRequestComments";

export { pullRequestHandoff } from "./pullRequestHandoff";

export { servers } from "./servers";

export { hive } from "./hive";

export { updates } from "./updates";

export { sandbox } from "./sandbox";

export { bot } from "./bot";

// Keeps this file a module while no API is here; leave it.
export {};
