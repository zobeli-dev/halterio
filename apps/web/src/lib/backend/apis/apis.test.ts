import { describe, expect, test } from "bun:test";
import * as DEMO_APIS from "../demo/apis";
import * as LIVE_APIS from "../live/apis";
import { buildApis } from "./build";

describe("surface APIs", () => {
  test("the demo and live backends offer the same APIs", () => {
    expect(Object.keys(DEMO_APIS).sort()).toEqual(Object.keys(LIVE_APIS).sort());
  });

  test("each factory is built once with the deps, under its export name", () => {
    const seen: string[] = [];
    const apis = buildApis(
      {
        echo: (d: { prefix: string }) => {
          seen.push("echo");
          return { say: (x: string) => `${d.prefix}${x}` };
        },
        count: (d: { prefix: string }) => {
          seen.push("count");
          return { length: d.prefix.length };
        },
      },
      { prefix: "> " },
    );
    expect(apis.echo.say("hi")).toBe("> hi");
    expect(apis.count.length).toBe(2);
    expect(seen).toEqual(["echo", "count"]);
  });
});
