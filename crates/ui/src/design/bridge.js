// Halterio Design helper: the PRIVATE "halterio-design" content world,
// injected at document start in the main frame.
//
// Trust boundary
// - This script and the `halterioDesign` message handler exist only in the
//   isolated world. Page scripts share the DOM but not this world's
//   JavaScript objects, so they can't call the handler, read or replace
//   `__halterioDesign`, or post messages as this script.
// - Console/error entries reach us from relay.js (page world) as strings on
//   a DOM event. The page can forge those; that's harmless, and they're
//   re-validated, size-limited and rate-limited here, then validated again
//   in Rust. Relay events can never become `pick`, `textEdit` or `loaded`.
// - `pick`, `textEdit` and `gesture` come only from this world's listeners,
//   and only for trusted (user-generated) events: `event.isTrusted` is
//   checked before anything is posted. `gesture` (a key or pointer press)
//   is what lets a link the page activates open in the system browser; a
//   script's `a.click()` alone doesn't. A page can still change the text of an element while
//   the user edits it; edits are applied to the user's own design file, whose
//   scripts are the page, so that grants nothing new.
//
// The handler is WebKit's `halterioDesign` message handler (macOS, Linux) or,
// on Windows, the `__halterioDesignPost` DevTools binding, which exists only
// in this world too. WebView2 injects this script into every frame, so it
// does nothing outside the main frame.
(() => {
  "use strict";
  if (window.__halterioDesign || window.top !== window) return;
  const handler =
    (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.halterioDesign) ||
    (typeof window.__halterioDesignPost === "function" ? { postMessage: window.__halterioDesignPost } : null);
  const RELAY = "halterio-design:relay";
  const LEVELS = ["log", "info", "warn", "error", "debug"];
  const MODES = ["browse", "comment", "edit"];
  const ACCENT = "#6d5efc";
  const EDIT_MAX = 8000;

  const clip = (value, max) => {
    const text = String(value == null ? "" : value);
    return text.length > max ? `${text.slice(0, max)}…` : text;
  };
  const post = (message) => {
    if (!handler) return;
    try {
      const raw = JSON.stringify(message);
      if (raw.length <= 60 * 1024) handler.postMessage(raw);
    } catch (_) {}
  };

  // ---- console / errors relayed from the page world -------------------------
  // The app clears a design's console when `loaded` arrives (window load),
  // but inline scripts, their errors and failed subresources run before it.
  // Hold those entries until `loaded` has been posted, then send them, so
  // the agent sees them (at most as many as the app keeps).
  const EARLY_MAX = 200;
  let early = [];
  const report = (message) => {
    if (!early) {
      post(message);
    } else if (early.length < EARLY_MAX) {
      early.push(message);
    }
  };
  const RATE = 100;
  let windowStart = 0;
  let admitted = 0;
  let dropped = 0;
  const admit = () => {
    const now = Date.now();
    if (now - windowStart >= 1000) {
      if (dropped) {
        report({
          type: "console",
          level: "warn",
          message: `${dropped} console messages were dropped (more than ${RATE} per second).`,
        });
      }
      windowStart = now;
      admitted = 0;
      dropped = 0;
    }
    if (admitted >= RATE) {
      dropped += 1;
      return false;
    }
    admitted += 1;
    return true;
  };
  document.addEventListener(
    RELAY,
    (event) => {
      const detail = event.detail;
      if (typeof detail !== "string" || detail.length > 16 * 1024) return;
      let entry;
      try {
        entry = JSON.parse(detail);
      } catch (_) {
        return;
      }
      if (!entry || typeof entry !== "object" || !admit()) return;
      const text = (value, max) => (typeof value === "string" ? clip(value, max) : undefined);
      const line =
        Number.isInteger(entry.line) && entry.line >= 0 && entry.line < 2 ** 31 ? entry.line : undefined;
      if (entry.type === "console") {
        report({
          type: "console",
          level: LEVELS.includes(entry.level) ? entry.level : "log",
          message: text(entry.message, 4000) || "",
          source: text(entry.source, 1000),
          line,
        });
      } else if (entry.type === "error") {
        report({
          type: "error",
          message: text(entry.message, 4000) || "Error",
          source: text(entry.source, 1000),
          line,
          stack: text(entry.stack, 4000),
        });
      }
    },
    true,
  );

  // ---- loaded ----------------------------------------------------------------
  const designPath = () => {
    try {
      return decodeURIComponent(location.pathname.replace(/^\/+/, ""));
    } catch (_) {
      return "";
    }
  };
  const documentSize = () => {
    const root = document.documentElement;
    const body = document.body;
    return [
      Math.max(root ? root.scrollWidth : 0, body ? body.scrollWidth : 0),
      Math.max(root ? root.scrollHeight : 0, body ? body.scrollHeight : 0),
    ];
  };
  window.addEventListener("load", () => {
    const [width, height] = documentSize();
    post({ type: "loaded", path: designPath(), title: clip(document.title, 500), width, height });
    const held = early || [];
    early = null;
    held.forEach(post);
  });

  // ---- selectors ---------------------------------------------------------------
  const escape = (text) => (window.CSS && CSS.escape ? CSS.escape(text) : text.replace(/[^\w-]/g, "\\$&"));
  const uniqueId = (el) => {
    if (!el.id) return null;
    const selector = `#${escape(el.id)}`;
    try {
      return document.querySelectorAll(selector).length === 1 ? selector : null;
    } catch (_) {
      return null;
    }
  };
  const isUnique = (selector, el) => {
    try {
      const matches = document.querySelectorAll(selector);
      return matches.length === 1 && matches[0] === el;
    } catch (_) {
      return false;
    }
  };
  // The id if it's unique, else the shortest `tag:nth-of-type` chain (from
  // the element up, stopping at a unique id) that matches only this element.
  const selectorFor = (el) => {
    const id = uniqueId(el);
    if (id) return id;
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1) {
      const anchor = node !== el && uniqueId(node);
      if (anchor) {
        parts.unshift(anchor);
        break;
      }
      let part = escape(node.localName);
      const parent = node.parentElement;
      if (parent) {
        const same = Array.prototype.filter.call(parent.children, (child) => child.localName === node.localName);
        if (same.length > 1) part += `:nth-of-type(${same.indexOf(node) + 1})`;
      }
      parts.unshift(part);
      if (isUnique(parts.join(" > "), el)) return parts.join(" > ");
      node = parent;
    }
    return parts.join(" > ");
  };

  // ---- overlay -------------------------------------------------------------------
  let mode = "browse";
  let overlay = null;
  let badge = null;
  let cursorStyle = null;
  let hovered = null;
  // Held by the app (`highlight`) while its comment box is open: hovering
  // doesn't move the outline off it.
  let pinned = null;
  let editing = null;
  let editBefore = "";
  let editHtml = "";
  let editSelector = "";
  let editAttribute = null;

  const ensureOverlay = () => {
    if (overlay && overlay.isConnected) return overlay;
    overlay = document.createElement("div");
    overlay.setAttribute("data-halterio-design", "overlay");
    overlay.style.cssText =
      "all:initial;position:fixed;z-index:2147483647;pointer-events:none;box-sizing:border-box;" +
      `display:none;border:1.5px solid ${ACCENT};border-radius:3px;background:rgba(109,94,252,.08);`;
    badge = document.createElement("div");
    badge.style.cssText =
      "all:initial;position:absolute;left:-1.5px;white-space:nowrap;pointer-events:none;" +
      `font:500 11px/16px -apple-system,system-ui,sans-serif;color:#fff;background:${ACCENT};` +
      "padding:1px 6px;border-radius:4px;";
    overlay.appendChild(badge);
    document.documentElement.appendChild(overlay);
    return overlay;
  };
  const outline = (el) => {
    hovered = el;
    if (!el && !overlay) return;
    const box = ensureOverlay();
    if (!el) {
      box.style.display = "none";
      return;
    }
    const rect = el.getBoundingClientRect();
    box.style.display = "block";
    box.style.left = `${rect.left}px`;
    box.style.top = `${rect.top}px`;
    box.style.width = `${Math.max(rect.width, 1)}px`;
    box.style.height = `${Math.max(rect.height, 1)}px`;
    box.style.borderStyle = mode === "edit" ? "dashed" : "solid";
    badge.textContent = `${el.localName}  ${Math.round(rect.width)}×${Math.round(rect.height)}`;
    badge.style.top = rect.top < 22 ? "calc(100% + 3px)" : "-21px";
  };
  const pickable = (target) => {
    const el = target instanceof Element ? target : target && target.parentElement;
    if (!el || el === document.documentElement || el === document.body) return null;
    if (overlay && (el === overlay || overlay.contains(el))) return null;
    return el;
  };
  const SKIP = new Set(["script", "style", "img", "input", "textarea", "select", "video", "canvas", "iframe", "svg"]);
  const textBearing = (el) =>
    !!el &&
    !SKIP.has(el.localName) &&
    Array.prototype.some.call(el.childNodes, (node) => node.nodeType === 3 && node.textContent.trim());
  const editableTarget = (target) => {
    let el = pickable(target);
    while (el && el !== document.body) {
      if (textBearing(el)) return el;
      el = el.parentElement;
    }
    return null;
  };
  const block = (event) => {
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
  };

  // ---- edit text -------------------------------------------------------------------
  const beginEdit = (el) => {
    editing = el;
    editBefore = el.textContent;
    editHtml = el.innerHTML;
    editSelector = selectorFor(el);
    editAttribute = el.getAttribute("contenteditable");
    el.setAttribute("contenteditable", "plaintext-only");
    if (el.contentEditable !== "plaintext-only") el.setAttribute("contenteditable", "true");
    el.focus();
    const range = document.createRange();
    range.selectNodeContents(el);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    outline(el);
  };
  const endEdit = (commit) => {
    const el = editing;
    if (!el) return;
    editing = null;
    const after = el.textContent;
    if (!commit) el.innerHTML = editHtml;
    if (editAttribute === null) el.removeAttribute("contenteditable");
    else el.setAttribute("contenteditable", editAttribute);
    const selection = window.getSelection();
    if (selection) selection.removeAllRanges();
    if (commit && after !== editBefore) {
      // Text too long to send whole goes as a comment, never into the file.
      const truncated = editBefore.length > EDIT_MAX || after.length > EDIT_MAX;
      post({
        type: "textEdit",
        selector: editSelector,
        before: clip(editBefore, EDIT_MAX),
        after: clip(after, EDIT_MAX),
        truncated,
      });
    }
    outline(null);
  };

  // ---- gestures ----------------------------------------------------------------------
  // A trusted key or pointer press, at most a few times a second: the app
  // opens an activated http(s) link in the system browser only right after
  // one. Registered first, so it runs ahead of the mode listeners below.
  let lastGesture = 0;
  const gesture = (event) => {
    if (!event.isTrusted) return;
    const now = Date.now();
    if (now - lastGesture < 250) return;
    lastGesture = now;
    post({ type: "gesture" });
  };
  for (const type of ["pointerdown", "keydown"]) {
    window.addEventListener(type, gesture, true);
  }

  // ---- listeners (window, capture: ahead of every page listener) -----------------
  window.addEventListener(
    "mousemove",
    (event) => {
      if (mode === "browse" || editing || pinned || !event.isTrusted) return;
      const el = mode === "edit" ? editableTarget(event.target) : pickable(event.target);
      if (el !== hovered) outline(el);
    },
    true,
  );
  document.addEventListener(
    "mouseout",
    (event) => {
      if (mode !== "browse" && !editing && !pinned && !event.relatedTarget) outline(null);
    },
    true,
  );
  window.addEventListener(
    "scroll",
    () => {
      if (hovered) outline(hovered);
    },
    { capture: true, passive: true },
  );
  for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "auxclick", "submit"]) {
    window.addEventListener(
      type,
      (event) => {
        if (mode === "comment") block(event);
        else if (mode === "edit" && !(editing && editing.contains(event.target))) {
          if (editing && event.isTrusted && type === "mousedown") endEdit(true);
          block(event);
        }
      },
      true,
    );
  }
  window.addEventListener(
    "click",
    (event) => {
      if (mode === "comment") {
        block(event);
        if (!event.isTrusted) return;
        const el = pickable(event.target);
        if (!el) return;
        const rect = el.getBoundingClientRect();
        const text = (el.innerText != null ? el.innerText : el.textContent || "").trim().replace(/\s+/g, " ");
        post({
          type: "pick",
          selector: selectorFor(el),
          tag: el.localName,
          text: clip(text, 1000),
          html: clip(el.outerHTML, 2048),
          rect: { x: Math.round(rect.left), y: Math.round(rect.top), width: Math.round(rect.width), height: Math.round(rect.height) },
        });
        outline(el);
      } else if (mode === "edit" && !(editing && editing.contains(event.target))) {
        block(event);
      }
    },
    true,
  );
  window.addEventListener(
    "dblclick",
    (event) => {
      if (mode !== "edit" || (editing && editing.contains(event.target))) return;
      block(event);
      if (!event.isTrusted || editing) return;
      const el = editableTarget(event.target);
      if (el) beginEdit(el);
    },
    true,
  );
  window.addEventListener(
    "keydown",
    (event) => {
      if (!editing || !event.isTrusted) return;
      if (event.key === "Escape") {
        block(event);
        endEdit(false);
      } else if (event.key === "Enter" && !event.shiftKey) {
        block(event);
        endEdit(true);
      }
    },
    true,
  );
  window.addEventListener(
    "focusout",
    (event) => {
      if (editing && event.isTrusted && event.target === editing) endEdit(true);
    },
    true,
  );

  // ---- app API (evaluateJavaScript in this world only) -----------------------------
  const setMode = (next) => {
    if (!MODES.includes(next)) return false;
    if (editing) endEdit(true);
    mode = next;
    pinned = null;
    outline(null);
    if (!cursorStyle) {
      cursorStyle = document.createElement("style");
      cursorStyle.setAttribute("data-halterio-design", "cursor");
    }
    cursorStyle.textContent = mode === "comment" ? "*{cursor:crosshair!important}" : "";
    if (mode === "comment" && !cursorStyle.isConnected) document.documentElement.appendChild(cursorStyle);
    if (mode !== "comment") cursorStyle.remove();
    return true;
  };
  const setVar = (name, value) => {
    if (typeof name !== "string" || !/^--[A-Za-z0-9_-]{1,100}$/.test(name)) return false;
    document.documentElement.style.setProperty(name, String(value).slice(0, 200));
    return true;
  };
  // Outline the element `selector` names and hold it there; null releases.
  const highlight = (selector) => {
    if (selector == null) {
      pinned = null;
      outline(null);
      return true;
    }
    if (typeof selector !== "string" || selector.length > 4000) return false;
    let el = null;
    try {
      el = document.querySelector(selector);
    } catch (_) {
      return false;
    }
    pinned = el && pickable(el);
    outline(pinned);
    return !!pinned;
  };
  const metrics = () => {
    const [width, height] = documentSize();
    return JSON.stringify({ width, height, scrollX: window.scrollX, scrollY: window.scrollY, innerHeight: window.innerHeight });
  };
  const restoreScroll = (x, y) => {
    const apply = () => window.scrollTo(Number(x) || 0, Number(y) || 0);
    apply();
    requestAnimationFrame(apply);
    return true;
  };
  Object.defineProperty(window, "__halterioDesign", {
    value: Object.freeze({ setMode, setVar, highlight, metrics, restoreScroll, selectorFor, post }),
    configurable: false,
    writable: false,
  });
})();
