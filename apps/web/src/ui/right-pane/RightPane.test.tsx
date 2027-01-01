import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { contextKey } from "../surfaces/context";
import { openInPane, paneActions, resetSurfaceStore } from "../surfaces/store";
import { stubIcons } from "../test/icon-stub";

stubIcons();
const { BackendProvider } = await import("../../app/backend-context");
const { RightPane } = await import("./RightPane");

test("the tablist owns just the current tabs, with their Close buttons separately available", () => {
  const backend = createDemoBackend({ speed: 0 });
  const context = { chatId: S.relay };
  const key = contextKey(context);
  const render = () => renderToStaticMarkup(<BackendProvider backend={backend}><RightPane context={context} /></BackendProvider>);
  try {
    openInPane(key, "changes");
    openInPane(key, "history");
    paneActions.launcher(key);
    const both = render();
    expect(both).toContain('role="tablist" aria-label="Open surfaces" aria-owns="rp-tab-changes rp-tab-history"></div>');
    expect(both).toContain('aria-label="Close Changes"');
    expect(both).toContain('aria-label="Close History"');
    expect(both.match(/aria-keyshortcuts="Delete Backspace"/g)).toHaveLength(2);
    paneActions.close(key, "changes");
    expect(render()).toContain('aria-owns="rp-tab-history"');
    paneActions.close(key, "history");
    expect(render()).not.toContain('role="tablist"');
  } finally {
    resetSurfaceStore();
    backend.dispose();
  }
});
