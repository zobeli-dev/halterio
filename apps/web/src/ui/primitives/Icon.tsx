// The desktop's icons, inlined at build time so they paint with `currentColor`.
// Add an SVG to src/assets/icons and run `bun run icons` to refresh the name list.

import type { CSSProperties } from "react";
import type { HarnessId } from "../../lib/model/types";
import type { IconName } from "./icon-names";

const raw = import.meta.glob<string>("../../assets/icons/*.svg", { query: "?raw", import: "default", eager: true });

/** name → SVG markup, normalised: no fixed size, black paints become currentColor. */
const ICONS = new Map<string, string>();
for (const [path, source] of Object.entries(raw)) {
  const name = path.slice(path.lastIndexOf("/") + 1, -4);
  ICONS.set(
    name,
    source
      .replace(/<svg([^>]*)>/, (_m, attrs: string) => `<svg${attrs.replace(/\s(width|height)="[^"]*"/g, "")} aria-hidden="true" focusable="false">`)
      .replace(/(fill|stroke)="(#000|#000000|black)"/g, '$1="currentColor"'),
  );
}

export type { IconName };

export interface IconProps {
  name: IconName;
  /** Pixel size of the square box. Default 16. */
  size?: number;
  className?: string;
  style?: CSSProperties;
  /** Accessible name; omit for decorative icons. */
  label?: string;
}

export function Icon({ name, size = 16, className, style, label }: IconProps) {
  const svg = ICONS.get(name) ?? "";
  return (
    <span
      className={className ? `icon ${className}` : "icon"}
      style={{ width: size, height: size, ...style }}
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      // The markup is our own build-time asset, never user or agent content.
      dangerouslySetInnerHTML={{ __html: svg }}
    />
  );
}

/** Whether an icon name exists (tool icons arrive as strings from view rules). */
export const isIconName = (name: string): name is IconName => ICONS.has(name);

const MARKS: Record<HarnessId, IconName> = {
  "claude-code": "claude-mark",
  codex: "openai-mark",
  cursor: "cursor-mark",
  devin: "devin-mark",
  grok: "grok-mark",
  hermes: "hermes-mark",
  pi: "pi-mark",
  opencode: "opencode-mark",
  antigravity: "antigravity-mark",
  copilot: "copilot-mark",
  "oh-my-pi": "oh-my-pi-mark",
  mock: "claude-mark",
};

export interface AgentMarkProps {
  /** A harness id; unknown ids get the neutral bot glyph. */
  agent: HarnessId | string | undefined;
  size?: number;
  className?: string;
  label?: string;
}

/** An agent's mark. Monochrome in the surrounding text colour, except Claude's fixed orange. */
export function AgentMark({ agent, size = 14, className, label }: AgentMarkProps) {
  const name = (agent !== undefined ? MARKS[agent as HarnessId] : undefined) ?? "bot";
  const claude = name === "claude-mark";
  return (
    <Icon
      name={name}
      size={size}
      label={label}
      className={`agent-mark${claude ? " agent-mark-claude" : ""}${className ? ` ${className}` : ""}`}
    />
  );
}
