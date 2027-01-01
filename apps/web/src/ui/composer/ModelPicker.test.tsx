import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { createDemoBackend } from "../../lib/backend/demo";
import { CLAUDE, MAC } from "../../lib/backend/demo/data";
import { stubIcons } from "../test/icon-stub";

stubIcons();
const { BackendProvider } = await import("../../app/backend-context");
const { ModelPicker } = await import("./ModelPicker");

test("the model button's accessible name includes the visible model and effort together", async () => {
  const backend = createDemoBackend({ speed: 0 });
  try {
    const models = backend.catalog(MAC).models(CLAUDE.harness);
    await new Promise<void>((resolve) => {
      const stop = models.subscribe(() => {
        stop();
        resolve();
      });
    });
    const markup = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ModelPicker deviceId={MAC} config={CLAUDE} onChange={() => {}} />
      </BackendProvider>,
    );
    const visible = markup.replace(/<[^>]+>/g, "").trim();
    expect(visible).toBe("Opus 4.5 High");
    expect(markup.match(/aria-label="([^"]+)"/)?.[1]).toContain(visible);
  } finally {
    backend.dispose();
  }
});
