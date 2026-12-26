// Development only: `?sbStress=300` pads the list with copies of the real sessions, to
// check that a long list scrolls and re-sorts smoothly. Never active in a production build.

import type { SessionView, WorkspaceSnapshot } from "../../lib/model/view";

export function stressCount(): number {
  if (!import.meta.env.DEV || typeof window === "undefined") return 0;
  const n = Number(new URLSearchParams(window.location.search).get("sbStress"));
  return Number.isFinite(n) && n > 0 ? Math.min(Math.floor(n), 5000) : 0;
}

export function stressWorkspace(ws: WorkspaceSnapshot, count: number): WorkspaceSnapshot {
  const base = ws.sessions.filter((s) => s.topLevel && s.active);
  if (count <= 0 || base.length === 0) return ws;
  const sessions = [...ws.sessions];
  const byId = new Map(ws.byId);
  for (let i = 0; sessions.length < count; i++) {
    const from = base[i % base.length] as SessionView;
    const id = `${from.id}~${i}`;
    const shift = (i + 1) * 7 * 60_000;
    const copy: SessionView = {
      ...from,
      id,
      title: `${from.title} (${i + 2})`,
      pinned: false,
      sortAt: from.sortAt - shift,
      chat: { ...from.chat, id, createdAt: from.chat.createdAt - shift, lastMessageAt: from.chat.lastMessageAt !== undefined ? from.chat.lastMessageAt - shift : undefined },
      sideChats: { total: 0, needsYou: 0, running: 0, childIds: [] },
    };
    sessions.push(copy);
    byId.set(id, copy);
  }
  return { ...ws, sessions, byId };
}
