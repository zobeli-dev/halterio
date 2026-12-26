// The app's box on screen: the visual viewport, so the composer stays above an on-screen
// keyboard, and inside the safe area (index.html asks for `viewport-fit=cover`).
//
// Android Chrome resizes the page for its keyboard (`interactive-widget=resizes-content`
// in index.html), so there this is the window. iPadOS and iOS Safari don't: the keyboard
// covers the bottom of the page, and Safari scrolls the visual viewport down to show the
// focused field. #root is fixed to the visual viewport instead (base.css: `--app-top`,
// `--app-height`), so the titlebar stays on top and the composer sits on the keyboard.

/** What `window.visualViewport` reports, as far as this needs. */
export interface VisualViewportLike {
  height: number;
  offsetTop: number;
  scale: number;
}

export interface AppViewport {
  /** #root's top, in layout viewport px. */
  top: number;
  height: number;
  /** An on-screen keyboard covers the bottom of the window: no bottom safe-area inset. */
  keyboard: boolean;
}

/** The keyboard counts as open once it takes this much of the window's height. */
const KEYBOARD_MIN = 120;

/**
 * Where #root goes for a window `innerHeight` tall. Pinch-zoomed (scale ≠ 1), the visual
 * viewport is a magnifier over the page, not the room the page has: the window decides.
 */
export function appViewport(innerHeight: number, vv: VisualViewportLike | null | undefined): AppViewport {
  if (!vv || !(vv.height > 0) || Math.abs(vv.scale - 1) > 0.01) return { top: 0, height: innerHeight, keyboard: false };
  const height = Math.round(Math.min(vv.height, innerHeight));
  return { top: Math.max(0, Math.round(vv.offsetTop)), height, keyboard: innerHeight - height >= KEYBOARD_MIN };
}

/** Keep #root on the visual viewport. Call once, before the first render. */
export function initViewport(): void {
  const vv = window.visualViewport;
  if (!vv) return;
  const root = document.documentElement;
  let last = "";
  const apply = () => {
    const box = appViewport(window.innerHeight, vv);
    const key = `${box.top}/${box.height}/${box.keyboard}`;
    if (key === last) return;
    last = key;
    root.style.setProperty("--app-top", `${box.top}px`);
    root.style.setProperty("--app-height", `${box.height}px`);
    root.toggleAttribute("data-keyboard", box.keyboard);
  };
  apply();
  vv.addEventListener("resize", apply);
  vv.addEventListener("scroll", apply);
  window.addEventListener("resize", apply);
}
