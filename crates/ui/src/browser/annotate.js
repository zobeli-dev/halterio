// Halterio browser annotations: the PRIVATE "halterio-browser" content world,
// injected at document start in the main frame of every browser tab.
//
// Trust boundary
// - Browser tabs show any website. This script and the `halterioBrowser`
//   message handler exist only in the isolated world: page scripts share the
//   DOM but not this world's JavaScript objects, so they can't call the
//   handler, read or replace `__halterioBrowser`, or post as this script.
// - `pick` and `escape` are posted only for trusted (user-generated) events
//   (`event.isTrusted`), and only while the app has turned Comment mode on.
//   `ready` carries nothing; it tells the app a new document started so it
//   can turn the mode back on there. Rust re-validates every message.
// - What a pick reports (selector, the start of the element's text, its
//   box, and on local addresses a redacted HTML outline, computed styles and
//   a dev-tool source attribute) comes from the page's DOM, so it's
//   untrusted text: it's clipped here and again in Rust, and only ever
//   quoted in the user's comment.
//
// Comment mode works like the design view's (crates/ui/src/design/bridge.js):
// hovering outlines elements, a click picks one, and the page's own pointer
// handlers don't see those presses.
(() => {
  "use strict";
  if (window.__halterioBrowser || window.top !== window) return;
  const handler =
    window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.halterioBrowser;
  const ACCENT = "#6d5efc";
  const TEXT_MAX = 200;
  const SELECTOR_MAX = 600;

  // The element's context (IM47), on local addresses only.
  const HTML_MAX = 2048;
  const STYLES_MAX = 1024;
  const SOURCE_MAX = 300;
  // What the app accepts (MAX_MESSAGE_BYTES), in UTF-8 bytes.
  const MESSAGE_MAX = 16 * 1024;

  const bytes = (text) => {
    try {
      return new TextEncoder().encode(text).length;
    } catch (_) {
      return text.length * 3;
    }
  };
  // A pick too big with its context goes without it.
  const post = (message) => {
    if (!handler) return;
    try {
      let raw = JSON.stringify(message);
      if (bytes(raw) > MESSAGE_MAX && message.html !== undefined) {
        const bare = Object.assign({}, message);
        delete bare.html;
        delete bare.styles;
        delete bare.source;
        delete bare.sourceAncestor;
        raw = JSON.stringify(bare);
      }
      if (bytes(raw) <= MESSAGE_MAX) handler.postMessage(raw);
    } catch (_) {}
  };
  const clip = (value, max) => {
    const text = String(value == null ? "" : value);
    if (text.length <= max) return text;
    // Never end on half of a surrogate pair: JSON.stringify would write it as
    // a lone `\ud83d`, which the app's JSON parser refuses (the pick is lost).
    const cut = text.slice(0, max);
    return /[\uD800-\uDBFF]$/.test(cut) ? cut.slice(0, -1) : cut;
  };

  // ---- selectors (as the design helper's) -------------------------------------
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

  // The start of what the element says: its first text, else its label.
  // Walks text nodes instead of reading `innerText`, which lays out (and
  // copies) a whole container's text. Form values are never read.
  const textStart = (el) => {
    let text = "";
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, {
      acceptNode: (node) => {
        const parent = node.parentElement;
        // A textarea's text is its (default) value: never read.
        return parent && /^(script|style|noscript|template|textarea)$/.test(parent.localName)
          ? NodeFilter.FILTER_REJECT
          : NodeFilter.FILTER_ACCEPT;
      },
    });
    while (text.length < TEXT_MAX && walker.nextNode()) {
      const value = walker.currentNode.nodeValue;
      if (value && value.trim()) text += ` ${value}`;
    }
    text = text.replace(/\s+/g, " ").trim();
    if (text) return clip(text, TEXT_MAX);
    for (const name of ["aria-label", "alt", "title", "placeholder"]) {
      const label = el.getAttribute(name);
      if (label && label.trim()) return clip(label.trim(), TEXT_MAX);
    }
    return "";
  };

  // ---- the element's context (local addresses only) -----------------------------
  // The page's own dev server, a loopback address or a preview route
  // (`*.localhost`): the agent is building it. Elsewhere a comment cites the
  // address, selector and text only. Rust checks the address again.
  const isLocal = () => {
    if (location.protocol !== "http:" && location.protocol !== "https:") return false;
    const host = location.hostname.toLowerCase();
    return (
      host === "localhost" ||
      host.endsWith(".localhost") ||
      /^127\.\d+\.\d+\.\d+$/.test(host) ||
      host === "0.0.0.0" ||
      host === "[::1]" ||
      host === "::1"
    );
  };

  // HTML: the opening tag and a shallow outline. Never copied: form values
  // (`value`, a textarea's text), inline event handlers, nonces, the
  // contents of script, style and other opaque elements, and query strings
  // or fragments of URLs (they can carry tokens).
  const URL_ATTRS = /^(href|src|srcset|action|formaction|poster|cite|data|ping|background|xlink:href|to|data-(href|url|src)|hx-(get|post|put|patch|delete))$/;
  // A relative URL in any other attribute (`data-api="/items?key=…"`).
  const RELATIVE_URL = /^\s*\.{0,2}\//;
  const DROPPED_ATTRS = /^(on.*|value|nonce|integrity)$/;
  const OPAQUE = /^(script|style|noscript|template|textarea|select|svg|math|iframe|object|canvas|video|audio)$/;
  const VOID = /^(area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/;
  const ATTR_MAX = 120;
  const ATTRS_MAX = 16;
  const LINE_TEXT_MAX = 80;
  const CHILDREN_MAX = 8;
  const DEPTH_MAX = 2;
  const stripQueries = (value) => value.replace(/[?#][^\s,]*/g, "");
  const stripUrlQueries = (value) => value.replace(/(\b[a-z][a-z0-9+.-]*:\/\/[^\s"'?#]*)[?#][^\s"')]*/gi, "$1");
  const escapeText = (text) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const escapeAttr = (text) => escapeText(text).replace(/"/g, "&quot;");
  const oneLine = (text, max) => clip(String(text || "").replace(/\s+/g, " ").trim(), max);
  const textLine = (text) => escapeText(oneLine(stripUrlQueries(text), LINE_TEXT_MAX));
  const openTag = (el) => {
    let out = `<${el.localName}`;
    let shown = 0;
    for (const attr of Array.prototype.slice.call(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (DROPPED_ATTRS.test(name)) continue;
      if (shown >= ATTRS_MAX) {
        out += " …";
        break;
      }
      let value =
        URL_ATTRS.test(name) || RELATIVE_URL.test(attr.value)
          ? stripQueries(attr.value)
          : stripUrlQueries(attr.value);
      value = oneLine(value, ATTR_MAX);
      out += value ? ` ${name}="${escapeAttr(value)}"` : ` ${name}`;
      shown += 1;
    }
    return `${out}>`;
  };
  const outlineHtml = (root) => {
    const lines = [];
    let used = 0;
    const push = (depth, text) => {
      if (used >= HTML_MAX) return;
      const line = "  ".repeat(depth) + text;
      lines.push(line);
      used += line.length + 1;
    };
    const walk = (el, depth) => {
      const tag = el.localName;
      if (VOID.test(tag)) return push(depth, openTag(el));
      if (OPAQUE.test(tag)) return push(depth, `${openTag(el)}…</${tag}>`);
      const kids = Array.prototype.filter.call(
        el.childNodes,
        (kid) => kid.nodeType === 1 || (kid.nodeType === 3 && kid.nodeValue.trim()),
      );
      if (kids.every((kid) => kid.nodeType === 3)) {
        const text = kids.map((kid) => kid.nodeValue.slice(0, 4 * LINE_TEXT_MAX)).join(" ");
        return push(depth, `${openTag(el)}${textLine(text)}</${tag}>`);
      }
      if (depth >= DEPTH_MAX) return push(depth, `${openTag(el)}…</${tag}>`);
      push(depth, openTag(el));
      kids.slice(0, CHILDREN_MAX).forEach((kid) => {
        if (kid.nodeType === 1) walk(kid, depth + 1);
        else push(depth + 1, textLine(kid.nodeValue.slice(0, 4 * LINE_TEXT_MAX)));
      });
      if (kids.length > CHILDREN_MAX) push(depth + 1, `… ${kids.length - CHILDREN_MAX} more`);
      push(depth, `</${tag}>`);
    };
    walk(root, 0);
    return clip(lines.join("\n"), HTML_MAX);
  };

  // Computed styles: a fixed list, without the values that say nothing.
  const STYLE_PROPS = [
    "display", "position", "box-sizing", "width", "height", "margin", "padding",
    "border", "border-radius", "color", "background-color", "font-family", "font-size",
    "font-weight", "line-height", "text-align", "opacity", "z-index", "overflow",
    "flex-direction", "justify-content", "align-items", "gap", "grid-template-columns",
  ];
  const DULL = /^(|none|normal|auto|static|visible|0px|rgba\(0, 0, 0, 0\)|0px none.*)$/;
  const stylesOf = (el) => {
    let style = null;
    try {
      style = getComputedStyle(el);
    } catch (_) {
      return "";
    }
    const parts = [];
    for (const name of STYLE_PROPS) {
      const value = oneLine(stripUrlQueries(style.getPropertyValue(name) || ""), 160);
      if (DULL.test(value) || (name === "opacity" && value === "1")) continue;
      parts.push(`${name}: ${value}`);
    }
    return clip(parts.join("; "), STYLES_MAX);
  };

  // Source line: only what dev tooling writes into the DOM. A framework's
  // own data (React fibres, Svelte meta) lives in the page's JavaScript
  // world, which this private world can't and shouldn't reach.
  const SOURCE_ATTRS = [
    ["data-source-file", "data-source-line"],
    ["data-inspector-relative-path", "data-inspector-line"],
    ["data-astro-source-file", "data-astro-source-loc"],
    ["data-v-inspector", null],
    ["data-sentry-source-file", null],
  ];
  const SOURCE_DEPTH_MAX = 6;
  const sourceOf = (el) => {
    let node = el;
    for (let depth = 0; node && node.nodeType === 1 && depth <= SOURCE_DEPTH_MAX; depth += 1) {
      for (const [file, line] of SOURCE_ATTRS) {
        const path = node.getAttribute(file);
        if (!path || !path.trim()) continue;
        const at = line && node.getAttribute(line);
        const where = at && at.trim() ? `${path.trim()}:${at.trim()}` : path.trim();
        return { source: oneLine(stripQueries(where), SOURCE_MAX), ancestor: depth > 0 };
      }
      node = node.parentElement;
    }
    return null;
  };

  // What a click on `el` posts.
  const pickMessage = (el) => {
    const rect = el.getBoundingClientRect();
    const message = {
      type: "pick",
      href: clip(location.href, 4096),
      selector: clip(selectorFor(el), SELECTOR_MAX),
      tag: el.localName,
      text: textStart(el),
      rect: { x: Math.round(rect.left), y: Math.round(rect.top), width: Math.round(rect.width), height: Math.round(rect.height) },
    };
    if (!isLocal()) return message;
    try {
      message.html = outlineHtml(el);
      message.styles = stylesOf(el);
      const source = sourceOf(el);
      if (source && source.source) {
        message.source = source.source;
        message.sourceAncestor = source.ancestor;
      }
    } catch (_) {}
    return message;
  };

  // ---- overlay -------------------------------------------------------------------
  let commenting = false;
  let overlay = null;
  let badge = null;
  let cursorSheet = null;
  let cursorStyle = null;
  let hovered = null;
  // Held by the app (`highlight`) while its comment box is open: hovering
  // doesn't move the outline off it.
  let pinned = null;

  const ensureOverlay = () => {
    if (overlay && overlay.isConnected) return overlay;
    overlay = document.createElement("div");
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
    badge.textContent = `${el.localName}  ${Math.round(rect.width)}×${Math.round(rect.height)}`;
    badge.style.top = rect.top < 22 ? "calc(100% + 3px)" : "-21px";
  };
  const pickable = (target) => {
    const el = target instanceof Element ? target : target && target.parentElement;
    if (!el || el === document.documentElement || el === document.body) return null;
    if (overlay && (el === overlay || overlay.contains(el))) return null;
    return el;
  };
  const block = (event) => {
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
  };
  // A crosshair over the whole page. A constructed sheet isn't subject to the
  // page's style-src policy, unlike a <style> element.
  const setCursor = (on) => {
    const rule = "*{cursor:crosshair!important}";
    try {
      if (!cursorSheet) {
        cursorSheet = new CSSStyleSheet();
        cursorSheet.replaceSync(rule);
      }
      const sheets = Array.prototype.filter.call(document.adoptedStyleSheets, (sheet) => sheet !== cursorSheet);
      document.adoptedStyleSheets = on ? [...sheets, cursorSheet] : sheets;
      return;
    } catch (_) {}
    if (!cursorStyle) {
      cursorStyle = document.createElement("style");
      cursorStyle.textContent = rule;
    }
    if (on && !cursorStyle.isConnected) document.documentElement.appendChild(cursorStyle);
    if (!on) cursorStyle.remove();
  };

  // ---- listeners (window, capture: ahead of every page listener) -----------------
  window.addEventListener(
    "mousemove",
    (event) => {
      if (!commenting || pinned || !event.isTrusted) return;
      const el = pickable(event.target);
      if (el !== hovered) outline(el);
    },
    true,
  );
  document.addEventListener(
    "mouseout",
    (event) => {
      if (commenting && !pinned && !event.relatedTarget) outline(null);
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
  for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "auxclick", "dblclick", "contextmenu", "submit"]) {
    window.addEventListener(
      type,
      (event) => {
        if (commenting) block(event);
      },
      true,
    );
  }
  window.addEventListener(
    "click",
    (event) => {
      if (!commenting) return;
      block(event);
      if (!event.isTrusted) return;
      const el = pickable(event.target);
      if (!el) return;
      post(pickMessage(el));
      outline(el);
    },
    true,
  );
  window.addEventListener(
    "keydown",
    (event) => {
      if (commenting && event.isTrusted && event.key === "Escape") {
        block(event);
        post({ type: "escape" });
      }
    },
    true,
  );

  // ---- app API (evaluateJavaScript in this world only) -----------------------------
  const setCommenting = (on) => {
    commenting = !!on;
    pinned = null;
    outline(null);
    setCursor(commenting);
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
  // Fixtures only: what a click on `selector`'s element would post.
  const pickFor = (selector) => {
    const el = document.querySelector(selector);
    if (!el) return null;
    return JSON.stringify(pickMessage(el));
  };
  Object.defineProperty(window, "__halterioBrowser", {
    value: Object.freeze({ setCommenting, highlight, pickFor }),
    configurable: false,
    writable: false,
  });
  post({ type: "ready" });
})();
