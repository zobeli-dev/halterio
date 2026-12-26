// For component tests under bun: Icon.tsx reads its SVGs with Vite's `import.meta.glob`,
// which bun doesn't have. Call `stubIcons()` before importing a component that draws icons;
// each icon renders as an empty <i> with its name.

import { mock } from "bun:test";
import { createElement } from "react";

export function stubIcons(): void {
  mock.module("../primitives/Icon", () => ({
    Icon: ({ name, label }: { name: string; label?: string }) => createElement("i", { "data-icon": name, "aria-label": label }),
    AgentMark: ({ agent }: { agent?: string }) => createElement("i", { "data-agent": agent ?? "" }),
    isIconName: () => true,
  }));
}
