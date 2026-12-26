// The hero and its still artwork share the same points in a 920 × 620 frame.
// spark(x, y, radius, alpha, heat, lowerWing, kind, progress) uses kind 0 for
// the wing itself, 1 for the wake and 2 for the dust lifting off its edges.
export function drawWings(spark, thread) {
  // Seed the particle positions so both resolutions use the same trails.
  let seed = 25;
  const rand = () => (seed = Math.imul(seed, 16807) >>> 0) / 4294967296;
  const noise = () => (rand() + rand() + rand() - 1.5) * 2;
  const { sin, cos, PI, exp } = Math;
  const clip = (t) => Math.max(0, Math.min(1, t));
  const cubic = (t, a, b, c, d) => a * (1 - t) ** 3 + 3 * b * t * (1 - t) ** 2 + 3 * c * t * t * (1 - t) + d * t ** 3;
  // Each lobe is a family of Bézier curves. The parameter u runs from the
  // centre of the mark to the wing tip. The parameter v crosses the fold.
  function wing(side, lower, u, v) {
    let x, y;
    const p = sin(v * PI),
      q = sin(u * PI);
    if (!lower) {
      x =
        cubic(u, 40 - 6 * v, 61 + v * 55, 215 + v * 30, 222 + 26 * p - 7 * v + 9 * (1 - exp(-v * 60)) - 5 * exp((v - 1) * 65)) +
        q * p * 12;
      y = cubic(u, 4 + 69 * v, -140 + v * 180, -207 + v * 175, -183 + v * 157 - 8 * exp(-v * 30)) + 17 * p * q * sin(u * 6 - 1.6 * v);
    } else {
      x = cubic(u, 37 + 3 * v, 78 - 36 * v, 159 - 76 * v, 192 + 18 * p - 141 * v ** 1.95) + 14 * p * q;
      y =
        cubic(u, 85 + v * 78, 43 + v * 136, 24 + v * 162, -7 + v * 182 + 40 * p + 5 * sin(v * PI * 2)) - 24 * p * q * sin(u * 4 - 2 * v);
    }
    const scale = side > 0 ? 1.06 : 0.93;
    return [side * x * scale, y * (side > 0 ? 1 : 0.92) + x * (side > 0 ? 0.02 : -0.05)];
  }
  function mesh(side, lower) {
    const rows = lower ? 48 : 62,
      cols = lower ? 64 : 85;
    for (let j = 0; j <= rows; j++) {
      const v = j / rows;
      const factor = rand() * 0.45 + 0.67;
      for (let i = 0; i <= cols; i++) {
        const u = i / cols;
        const [x, y] = wing(side, lower, u, v);
        const shimmer = (0.5 + 0.5 * cos((v * 3 + u * 0.88 + sin(u * 7 + v * 4) * 0.26) * PI)) ** 3;
        const hot = exp(-v * 15) + 0.85 * exp(-(1 - v) * 10) + 0.9 * exp((u - 1) * 35) + 0.6 * exp(-u * 16);
        const bright = (0.22 + shimmer * 0.76 + hot * 0.92) * factor * (0.22 + rand() * 0.99);
        const r = 0.42 + rand() * 0.6 + shimmer * 0.4 + 0.26 * hot;
        spark(x, y, r, bright, (lower ? 0.28 + 0.68 * v : 1.04 - 0.62 * v) + shimmer * 0.3 - v * 0.27 + rand() * 0.28, lower);
        if (rand() > 0.16) {
          const s = rand() ** 3 * 10 + 0.4;
          spark(x + noise() * s, y + noise() * s * 0.8, 0.18 + rand() * 0.48, rand() * 0.8 * bright, rand(), lower);
        }
      }
    }
  }
  for (const side of [-1, 1]) {
    // Fine trails behind the wings.
    for (const bottom of [true, false]) {
      for (let k = 0; k < 45; k++) {
        const v = (k / 45) ** 1.4;
        const opacity = rand() ** 1.4;
        const length = rand() * 0.45 + 0.67;
        for (let i = 0; i < 136; i++) {
          const u = i / 136;
          let x, y;
          if (!bottom) {
            x = cubic(u, 40, 186, 184 + v * 106, 495);
            y = cubic(u, 40 + v * 24, -122 - v * 47, -196 + v * 436, -24 - v * 157);
          } else {
            x = cubic(u, 31, 188, 292, 508);
            y = cubic(u, 74 + v * 106, -9 - v * 28, 294 - 172 * v, 18 - 124 * v);
          }
          const a = clip(sin(u * PI) * 1.5) * opacity * rand() ** 0.5 * clip((length - u) * 3);
          const s = rand() ** 6 * 9 + 0.15;
          spark(side * x + noise() * s, y + noise() * s, 0.48 + rand() ** 4 * 0.65, a, 0.35 + rand() * 0.4, bottom, 1, u);
        }
      }
    }

    // Trace the folds before lighting the grid of particles.
    for (const lower of [false, true])
      for (let i = 0; i < 78; i++) {
        const v = rand(),
          from = rand() * 0.39,
          intensity = rand() ** 2;
        const width = 0.25 + rand() * 0.55;
        const path = [];
        for (let j = 0; j <= 120; j++) {
          const u = (j / 120) * (1 - from) + from;
          const [x, y] = wing(side, lower, u, v);
          const offset = u ** 3 * ((v - 0.5) * 36 + 4);
          path.push([x + side * offset, y - offset]);
        }
        thread(path, width, intensity * 0.32, v > 0.62, lower);
      }
    mesh(side, false);
    mesh(side, true);
    // The crossbar of the H and the particles peeling off the edges.
    for (let i = 0; i <= 18; i++)
      for (let j = 0; j < 10; j++) {
        const u = i / 18,
          v = j / 9;
        spark(side * (u * 42), 19 - 29 * u ** 3 + (13 + 48 * u ** 3) * v, 0.8 + rand() * 0.38, 0.63 + rand() * 0.5, 1.1 - v);
      }
    for (let i = 0; i < 6300; i++) {
      const lower = rand() < 0.4;
      const [x, y] = wing(side, lower, 1, rand());
      const d = rand() ** 1.4;
      const q = d * noise();
      spark(
        x + q * 132 + side * 35 * d,
        y + d * noise() * 63,
        rand() ** 5 * 1.03 + 0.23,
        (1 - d * 0.45) * rand() ** 1.8,
        rand() * 0.7 + 0.4,
        lower, 2, d,
      );
    }
  }
}
