/* Halterio landing: the wings in 3D (three.js).
   Each agent is a pair of wings: the mark's 5 × 5 dot matrix, here with real depth. The wings fold about
   the centre line and dim from the tips inward, with the same numbers and on the same clock as the app's
   working wings (crates/ui/src/motion/wings.rs), so they beat in step with every flat pair on the page.

   The ten pairs above Download rise and brighten in sequence on hover or focus, or as the
   row scrolls into view on touch screens. The hero has its own particle renderer in flight.js. */

const THREE_URL = "/vendor/three-0.187.0.min.js";

/* ---------- The matrix and the beat (the app's constants) ---------- */
const CELLS = ["X...X", "XX.XX", "XXXXX", "XX.XX", ".X.X."].flatMap((dots, row) =>
  [...dots].flatMap((dot, col) => (dot === "X" ? [{ x: col - 2, y: 2 - row, row, reach: Math.abs(col - 2) / 2 }] : [])),
);
const BEAT_MS = 1400;
const REACH_OPEN = 1.2;
const REACH_FOLDED = 0.5;
const REACH_EDGE = 0.4;
const DOT_DIM = 0.16;
const DOT_FILL = 0.75;
/* How far the wings swing back at the deepest point of the fold, in radians. */
const FOLD_ANGLE = 0.8;
/* The camera's distance. One unit is one CSS pixel on the plane z = 0. */
const DISTANCE = 1000;

const clamp01 = (v) => Math.min(1, Math.max(0, v));
const beatFold = (ms) => (1 - Math.cos((2 * Math.PI * (ms % BEAT_MS)) / BEAT_MS)) / 2;
const dotOpacity = (reach, fold) => DOT_DIM + (1 - DOT_DIM) * clamp01((REACH_OPEN + (REACH_FOLDED - REACH_OPEN) * fold - reach) / REACH_EDGE + 0.5);

/* ---------- Tones: a colour per row, light at the top to deep at the bottom ---------- */
const hex = (h) => [(h >> 16) / 255, ((h >> 8) & 255) / 255, (h & 255) / 255];
const mix = (a, b) => a.map((v, i) => (v + b[i]) / 2);
const tones = (light, mid, deep) => [light, mix(light, mid), mid, mix(mid, deep), deep].flat();
const tone = tones(hex(0xbec9fd), hex(0xa5b4fc), hex(0x8794cf));

const PERCH_DEPTHS = [-80, 40, -30, 90, 0, 60, -50, 100, -20, -90];

function layout(width) {
  const step = Math.min(64, (width - 24) / 10);
  return PERCH_DEPTHS.map((z, i) => {
    const t = (i - 4.5) / 4.5;
    return { x: (i - 4.5) * step, y: 10 - 24 * t * t, z, pitch: Math.min(7.5, step / 8.2), face: -t * 0.34 };
  });
}

const VERTEX = `
  attribute vec4 aTint;
  attribute float aSize;
  attribute float aSoft;
  uniform float uScale;
  varying vec4 vTint;
  varying float vSoft;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    gl_PointSize = aSize * uScale / -mv.z;
    vTint = aTint;
    vSoft = aSoft;
  }`;
/* A round dot with an edge that softens with distance: the far wings sit a little out of focus. */
const FRAGMENT = `
  uniform float uOpacity;
  varying vec4 vTint;
  varying float vSoft;
  void main() {
    float d = length(gl_PointCoord - 0.5) * 2.0;
    float a = 1.0 - smoothstep(1.0 - vSoft, 1.0, d);
    if (a <= 0.0) discard;
    gl_FragColor = vec4(vTint.rgb, vTint.a * a * uOpacity);
  }`;

function createFlock(T, host) {
  const canvas = document.createElement("canvas");
  const renderer = new T.WebGLRenderer({ canvas, alpha: true, antialias: false, powerPreference: "low-power" });
  renderer.setClearColor(0x000000, 0);
  host.append(canvas);

  const count = PERCH_DEPTHS.length;
  const per = CELLS.length;
  const position = new Float32Array(count * per * 3);
  const tint = new Float32Array(count * per * 4);
  const size = new Float32Array(count * per);
  const soft = new Float32Array(count * per);
  const geometry = new T.BufferGeometry();
  const attribute = (array, items) => new T.BufferAttribute(array, items).setUsage(T.DynamicDrawUsage);
  geometry.setAttribute("position", attribute(position, 3));
  geometry.setAttribute("aTint", attribute(tint, 4));
  geometry.setAttribute("aSize", attribute(size, 1));
  geometry.setAttribute("aSoft", attribute(soft, 1));
  const material = new T.ShaderMaterial({
    uniforms: { uScale: { value: DISTANCE }, uOpacity: { value: 0 } },
    vertexShader: VERTEX,
    fragmentShader: FRAGMENT,
    transparent: true,
    depthTest: false,
    depthWrite: false,
    blending: T.NormalBlending,
  });
  const points = new T.Points(geometry, material);
  points.frustumCulled = false;
  const scene = new T.Scene();
  scene.add(points);
  const camera = new T.PerspectiveCamera(40, 1, 10, 4000);
  camera.position.set(0, 0, DISTANCE);

  const wings = Array.from({ length: count }, (_, i) => ({
    i, slot: null, target: 0, lift: 0, wakeAt: 0,
  }));
  const resize = () => {
    const width = host.clientWidth;
    const height = host.clientHeight;
    if (!width || !height) return;
    const slots = layout(width);
    const dpr = Math.min(devicePixelRatio || 1, 2);
    renderer.setPixelRatio(dpr);
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    camera.fov = (2 * Math.atan(height / 2 / DISTANCE) * 180) / Math.PI;
    camera.updateProjectionMatrix();
    material.uniforms.uScale.value = DISTANCE * dpr;
    wings.forEach((w, i) => { w.slot = slots[i]; });
  };
  new ResizeObserver(resize).observe(host);
  resize();

  let awake = false;
  const section = host.closest("section") ?? document;
  const touch = matchMedia("(hover: none)").matches;
  const wake = (on) => {
    if (on === awake) return;
    awake = on;
    const now = performance.now();
    wings.forEach((w, i) => { w.wakeAt = now + i * 45; });
  };
  if (touch) {
    new IntersectionObserver(([entry]) => wake(entry.intersectionRatio > 0.6), { threshold: [0, 0.6, 1] }).observe(host);
  } else {
    for (const el of section.querySelectorAll(".hero-actions .pill")) {
      el.addEventListener("pointerenter", () => wake(true));
      el.addEventListener("pointerleave", () => wake(false));
      el.addEventListener("focus", () => wake(true));
      el.addEventListener("blur", () => wake(false));
    }
  }

  let last = 0;
  let nextFrame = 0;
  const frame = (now) => {
    nextFrame = requestAnimationFrame(frame);
    const dt = Math.min(0.05, last ? (now - last) / 1000 : 0.016);
    last = now;
    const ease = 1 - Math.exp(-dt * 4.5);
    const t = now / 1000;
    /* The document's clock, the one the CSS wings are on. */
    const clock = document.timeline?.currentTime ?? now;
    const beat = beatFold(clock);
    material.uniforms.uOpacity.value += (1 - material.uniforms.uOpacity.value) * (1 - Math.exp(-dt * 2.2));

    let p = 0;
    for (const w of wings) {
      if (now >= w.wakeAt) w.target = awake ? 1 : 0;
      w.lift += (w.target - w.lift) * ease;

      const s = w.slot;
      const i = w.i;
      const z = s.z + 60 * w.lift;
      const perspective = (DISTANCE - z) / DISTANCE;
      const near = clamp01((z + 500) / 750);
      const cx = (s.x + Math.sin(t * 0.5 + i * 1.7) * 5.5) * perspective;
      const cy = (s.y + 9 * w.lift + Math.cos(t * 0.37 + i * 2.3) * 4) * perspective;
      const angle = beat * FOLD_ANGLE;
      const yaw = s.face + Math.sin(t * 0.4 + i) * 0.15;
      const roll = Math.sin(t * 0.3 + i * 0.7) * 0.05;
      const cosYaw = Math.cos(yaw), sinYaw = Math.sin(yaw), cosRoll = Math.cos(roll), sinRoll = Math.sin(roll);
      const pitch = s.pitch * (1 + w.lift * 0.1);
      const fog = 0.58 + 0.42 * near;
      const blur = 0.07 + 0.22 * (1 - near);

      for (const cell of CELLS) {
        /* The fold: a wing dot swings back about the centre line. */
        const r = Math.abs(cell.x) * pitch;
        let x = Math.sign(cell.x) * r * Math.cos(angle);
        let y = cell.y * pitch;
        let zz = -r * Math.sin(angle);
        /* Then the pair's own turn (yaw) and tilt (roll). */
        const xr = x * cosYaw + zz * sinYaw;
        zz = -x * sinYaw + zz * cosYaw;
        x = xr * cosRoll - y * sinRoll;
        y = xr * sinRoll + y * cosRoll;
        position[p * 3] = cx + x;
        position[p * 3 + 1] = cy + y;
        position[p * 3 + 2] = z + zz;
        const c = cell.row * 3;
        tint[p * 4] = tone[c];
        tint[p * 4 + 1] = tone[c + 1];
        tint[p * 4 + 2] = tone[c + 2];
        tint[p * 4 + 3] = (0.82 + 0.18 * w.lift) * fog * dotOpacity(cell.reach, beat);
        size[p] = pitch * DOT_FILL;
        soft[p] = blur;
        p++;
      }
    }
    geometry.attributes.position.needsUpdate = true;
    geometry.attributes.aTint.needsUpdate = true;
    geometry.attributes.aSize.needsUpdate = true;
    geometry.attributes.aSoft.needsUpdate = true;
    renderer.render(scene, camera);
  };

  host.classList.add("is-live");
  new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting && !nextFrame) nextFrame = requestAnimationFrame(frame);
    if (!entry.isIntersecting) {
      cancelAnimationFrame(nextFrame);
      nextFrame = 0;
    }
  }, { rootMargin: "80px" }).observe(host);
}

const waiting = new IntersectionObserver(async ([entry]) => {
  if (!entry.isIntersecting) return;
  waiting.disconnect();
  const host = entry.target;
  try {
    createFlock(await import(THREE_URL), host);
  } catch (err) {
    // Without WebGL, the CSS wings remain visible.
    host.querySelector("canvas")?.remove();
    console.info("Halterio: the 3D wings are off.", err?.message ?? err);
  }
}, { rootMargin: "400px" });
waiting.observe(document.querySelector("[data-flock]"));
