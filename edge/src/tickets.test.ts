import { describe, expect, it } from "vitest";
import { MAX_OPEN_TICKETS, TICKET_TTL_MS, TicketStore, ticketPathAllowed, type TicketSql } from "./tickets";

/** The four statements TicketStore runs, over a Map. */
class FakeSql implements TicketSql {
  readonly rows = new Map<string, { claims: string; expires_at: number }>();
  exec<T>(query: string, ...b: unknown[]): Iterable<T> {
    if (query.startsWith("CREATE TABLE")) return [];
    if (query.startsWith("DELETE FROM tickets WHERE expires_at <=")) {
      for (const [k, v] of this.rows) if (v.expires_at <= (b[0] as number)) this.rows.delete(k);
      return [];
    }
    if (query.startsWith("INSERT INTO tickets")) {
      this.rows.set(b[0] as string, { claims: b[1] as string, expires_at: b[2] as number });
      return [];
    }
    if (query.startsWith("DELETE FROM tickets WHERE hash NOT IN")) {
      const keep = new Set([...this.rows].sort((x, y) => y[1].expires_at - x[1].expires_at).slice(0, b[0] as number).map(([k]) => k));
      for (const k of [...this.rows.keys()]) if (!keep.has(k)) this.rows.delete(k);
      return [];
    }
    if (query.startsWith("DELETE FROM tickets WHERE hash = ?")) {
      const row = this.rows.get(b[0] as string);
      this.rows.delete(b[0] as string);
      return (row ? [row] : []) as T[];
    }
    throw new Error(`unexpected query ${query}`);
  }
}

const claims = { userId: "u1", orgId: "org1", path: "/device/mac/ws" };

describe("TicketStore", () => {
  it("hands a ticket out once", () => {
    const store = new TicketStore(new FakeSql());
    store.issue("h1", claims, 1_000);
    expect(store.consume("h1", 1_001)).toEqual(claims);
    expect(store.consume("h1", 1_002)).toBeUndefined();
    expect(store.consume("h2", 1_002)).toBeUndefined();
  });

  it("refuses an expired ticket, and drops it", () => {
    const sql = new FakeSql();
    const store = new TicketStore(sql);
    expect(store.issue("h1", claims, 1_000)).toBe(1_000 + TICKET_TTL_MS);
    expect(store.consume("h1", 1_000 + TICKET_TTL_MS)).toBeUndefined();
    store.issue("h2", claims, 0);
    store.issue("h3", claims, TICKET_TTL_MS + 1);
    expect(sql.rows.has("h2")).toBe(false);
  });

  it(`keeps at most ${MAX_OPEN_TICKETS} unused tickets, the newest`, () => {
    const sql = new FakeSql();
    const store = new TicketStore(sql);
    for (let i = 0; i < MAX_OPEN_TICKETS + 5; i++) store.issue(`h${i}`, claims, 1_000 + i);
    expect(sql.rows.size).toBe(MAX_OPEN_TICKETS);
    expect(store.consume("h0", 1_100)).toBeUndefined();
    expect(store.consume(`h${MAX_OPEN_TICKETS + 4}`, 1_100)).toEqual(claims);
  });
});

describe("ticketPathAllowed", () => {
  const auth = { userId: "u1", orgId: "org1", kind: "user" as const };
  it("allows a device socket and the token's own registry socket", () => {
    expect(ticketPathAllowed("/device/mac-1/ws", auth)).toBe(true);
    expect(ticketPathAllowed("/registry/org1/ws", auth)).toBe(true);
  });
  it("refuses everything else", () => {
    for (const path of ["/registry/org2/ws", "/device/mac-1/status", "/device/mac 1/ws", "/device/../ws", "/session/c/ws", "device/mac/ws", "/device/mac/ws/", ""]) {
      expect(ticketPathAllowed(path, auth), path).toBe(false);
    }
    expect(ticketPathAllowed("/registry/org1/ws", { userId: "u1", kind: "user" })).toBe(false);
  });
});
