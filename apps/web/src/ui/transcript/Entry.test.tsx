import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { createDemoBackend } from "../../lib/backend/demo";
import { MAC, S } from "../../lib/backend/demo/data";
import { stubIcons } from "../test/icon-stub";
import { buildRows } from "./rows";

stubIcons();
const { BackendProvider } = await import("../../app/backend-context");
const { RowView } = await import("./Entry");
const { TrContext } = await import("./shared");

test("the subagent button includes its visible progress in the accessible name", () => {
  const backend = createDemoBackend({ speed: 0 });
  try {
    const chatId = S.relay;
    const rows = buildRows(backend.session(chatId).transcript.get().entries);
    const row = rows.find((r) => r.blocks.some((block) => block.kind === "subagent"));
    if (!row) throw new Error("Missing demo subagent");
    const markup = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <TrContext.Provider value={{ backend, chatId, hostDeviceId: MAC, hostName: "Mac" }}>
          <RowView row={row} />
        </TrContext.Provider>
      </BackendProvider>,
    );
    const button = markup.match(/<button[^>]*class="tr-subagent-card"[^>]*>.*?<\/button>/s)?.[0];
    expect(button).toContain("Open subagent");
    expect(button).toContain("Reading tests/relay_reconnect.rs");
    expect(button?.split(">")[0]).not.toContain("aria-label=");
  } finally {
    backend.dispose();
  }
});
