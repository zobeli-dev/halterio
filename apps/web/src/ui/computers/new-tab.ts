/**
 * A tab for a page whose address arrives later. Browsers only allow a new tab from the
 * click itself, so it is opened empty at once and sent to the address when it is known.
 * It never gets a handle on this page (`opener` is cleared before it leaves).
 */
export function reserveTab(): { go: (url: string) => boolean; close: () => void } {
  let tab: Window | null = null;
  try {
    tab = window.open("about:blank", "_blank");
  } catch {
    tab = null;
  }
  return {
    go(url) {
      if (!tab || tab.closed) return false;
      try {
        tab.opener = null;
        tab.location.replace(url);
        return true;
      } catch {
        return false;
      }
    },
    close() {
      try {
        tab?.close();
      } catch {
        // Already gone.
      }
    },
  };
}
