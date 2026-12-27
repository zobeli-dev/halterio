// The image copies the server's files by name. One that is missing stops the whole site.
//   cd site && bun test

import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import path from "node:path";

const read = (file: string) => readFileSync(path.resolve(import.meta.dir, "..", file), "utf8");

test("the image has every file the server is made of", () => {
  const copied = [...read("Dockerfile").matchAll(/^COPY (.+) \.\/$/gm)].flatMap((m) => m[1]!.split(" "));
  const needed = new Set(["server.ts"]);
  for (const file of needed) {
    for (const [, from] of read(file).matchAll(/from "\.\/([\w-]+)"/g)) needed.add(`${from}.ts`);
  }
  expect(needed).toContain("delete-account.ts");
  expect([...needed].filter((file) => !copied.includes(file))).toEqual([]);
});
