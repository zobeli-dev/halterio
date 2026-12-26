// Halterio Design relay: PAGE world, injected at document start.
//
// Console calls and uncaught errors happen in the page's own JavaScript
// world, which the isolated helper (bridge.js) can't patch. This script
// patches them and relays each one as a string-detail CustomEvent on
// `document`, which the helper listens to and re-validates.
//
// Trust: everything here is visible to, and forgeable by, the page. That is
// fine for console/error entries (the design's own code produces them
// anyway). Nothing this script sends can become a pick or a text edit; those
// originate only in the isolated world from trusted user events.
(() => {
  "use strict";
  const EVENT = "halterio-design:relay";
  const MAX = 4000;
  const show = (value) => {
    try {
      if (typeof value === "string") return value;
      if (value instanceof Error) return value.stack || String(value);
      if (typeof value === "function") return String(value);
      const json = JSON.stringify(value);
      return json === undefined ? String(value) : json;
    } catch (_) {
      try {
        return String(value);
      } catch (_) {
        return "[unprintable]";
      }
    }
  };
  const send = (payload) => {
    try {
      document.dispatchEvent(new CustomEvent(EVENT, { detail: JSON.stringify(payload) }));
    } catch (_) {}
  };
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    const original = console[level];
    if (typeof original !== "function") continue;
    console[level] = function (...args) {
      send({ type: "console", level, message: args.map(show).join(" ").slice(0, MAX) });
      return original.apply(this, args);
    };
  }
  window.addEventListener(
    "error",
    (event) => {
      const target = event.target;
      if (target && target !== window && target.tagName) {
        const url = target.currentSrc || target.src || target.href || "";
        send({ type: "error", message: `Failed to load <${target.tagName.toLowerCase()}> ${url}`.slice(0, MAX) });
        return;
      }
      send({
        type: "error",
        message: String(event.message || "Script error").slice(0, MAX),
        source: event.filename || undefined,
        line: event.lineno || undefined,
        stack: event.error && event.error.stack ? String(event.error.stack).slice(0, MAX) : undefined,
      });
    },
    true,
  );
  window.addEventListener("unhandledrejection", (event) => {
    const reason = event.reason;
    send({
      type: "error",
      message: `Unhandled promise rejection: ${show(reason && reason.message ? reason.message : reason)}`.slice(0, MAX),
      stack: reason && reason.stack ? String(reason.stack).slice(0, MAX) : undefined,
    });
  });
})();
