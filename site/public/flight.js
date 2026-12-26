// The same gold points as the WebP, uploaded once. Only the clock changes on each frame.
import { drawWings } from "./flight-particles.js";

const wings = `#version 300 es
layout(location = 0) in vec4 point; // x, y, radius, heat
layout(location = 1) in vec4 motion; // opacity, lower wing, kind, progress
uniform float cycle;
uniform float scale;
out vec3 light;
out float radius;

void main() {
  vec2 p = point.xy;
  float side = sign(p.x);
  float lower = motion.y;
  float u = motion.w;
  float brightness = motion.x;
  float span = max(0., abs(p.x) - 36.);
  float reach = min(1., span / 215.);

  // The tips and hindwings follow the leading edge. Alternate a deep wingbeat
  // with a shallower one, opening into a short glide between strokes.
  float beat = 2. * cycle + .38 * sin(cycle) - .42 * reach - .32 * lower;
  float fold = .5 - .5 * cos(beat);
  float angle = fold * fold * (.80 + .095 * sin(cycle) - .065 * lower)
              + .12 * reach * sin(beat) + side * .065 * sin(cycle);
  float phase = fract(float(gl_VertexID) * .618034);

  if (motion.z == 1.) {
    // A wave of light runs along the wake after each stroke.
    float wave = beat - 9. * u;
    angle *= .28 * (1. - u);
    p.y += 24. * u * sin(wave + lower * 1.8);
    p.x += side * 16. * u * sin(wave);
    brightness *= .90 + .6 * cos(wave);
  } else if (motion.z == 2.) {
    // Loose dust leaves the moving edge, rises and fades before recycling.
    float age = fract(phase + cycle / 3.141593);
    angle *= 1. - age * age;
    p += vec2(side * (45. + 55. * u), -32. + 38. * sin(phase * 31.)) * age;
    p.y += 9. * sin(cycle * 3. + phase * 25.) * age;
    brightness *= 1.35 * sin(3.141593 * age);
  } else {
    float glint = max(0., cos(beat - 5. * reach - .012 * p.y));
    brightness *= .94 + .38 * pow(glint, 8.) + .12 * sin(6. * cycle + phase * 30.);
    brightness *= 1. - .20 * reach * fold;
  }

  // Rotate each wing around its own hinge, keeping the crossbar in place.
  float z = -span * sin(angle);
  p.x += side * span * (cos(angle) - 1.);
  p.y += z * .18;
  float perspective = 1100. / (1100. - z);
  float roll = -.16 + .035 * sin(cycle);
  float c = cos(roll), s = sin(roll);
  p = mat2(c, s, -s, c) * p * perspective;
  p += vec2(6. * sin(cycle), 12. - 8. * sin(2. * cycle));
  gl_Position = vec4(p / vec2(460., -310.), 0., 1.);
  radius = point.z * scale * perspective;
  gl_PointSize = 2. * radius + 1.;
  light = vec3(1., .137 + .427 * point.w, .082 * point.w) * brightness;
}`;

const spark = `#version 300 es
precision highp float;
in vec3 light;
in float radius;
out vec4 color;
void main() {
  float d = length(gl_PointCoord - .5) * (radius * 2. + 1.);
  color = vec4(light * smoothstep(-.5, .5, radius - d), 1.);
}`;

// A full-screen triangle samples progressively softer copies of the sparks.
// Drawing the glow from the current frame keeps it attached to the wing tips.
const screen = `#version 300 es
out vec2 uv;
void main() {
  uv = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  gl_Position = vec4(uv * 2. - 1., 0., 1.);
}`;

const glow = `#version 300 es
precision highp float;
uniform sampler2D sparks;
uniform float level;
in vec2 uv;
out vec4 color;
void main() {
  vec3 rgb = textureLod(sparks, uv, 0.).rgb;
  rgb += .51 * textureLod(sparks, uv, level + 1.7).rgb;
  rgb += .48 * textureLod(sparks, uv, level + 3.7).rgb;
  rgb += .48 * textureLod(sparks, uv, level + 5.3).rgb;
  rgb += .46 * textureLod(sparks, uv, level + 6.4).rgb;
  rgb += .55 * textureLod(sparks, uv, level + 7.4).rgb;
  color = vec4(rgb, 1.);
}`;

function program(gl, vertex, fragment) {
  const result = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(result, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(result);
  if (!gl.getProgramParameter(result, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(result));
  return result;
}

function geometry() {
  const data = [];
  function add(x, y, radius, opacity, heat, lower = false, kind = 0, progress = 0) {
    data.push(x, y, radius, heat, Math.min(1, opacity), Number(lower), kind, progress);
  }
  drawWings(add, (path, width, opacity, red, lower) => {
    for (const [x, y] of path) add(x, y, .65, opacity * width * 1.45, red ? .42 : 1.28, lower);
  });
  return new Float32Array(data);
}

function renderer(canvas) {
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, powerPreference: "low-power" });
  if (!gl) return null;
  const particles = program(gl, wings, spark);
  const bloom = program(gl, screen, glow);
  const cycle = gl.getUniformLocation(particles, "cycle");
  const scale = gl.getUniformLocation(particles, "scale");
  const level = gl.getUniformLocation(bloom, "level");

  const data = geometry();
  const count = data.length / 8;
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
  for (const i of [0, 1]) {
    gl.enableVertexAttribArray(i);
    gl.vertexAttribPointer(i, 4, gl.FLOAT, false, 32, i * 16);
  }
  gl.blendFunc(gl.ONE, gl.ONE);
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const frame = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);

  return (time, width) => {
    if (canvas.width !== width) {
      canvas.width = width;
      canvas.height = Math.round(width * 620 / 920);
      gl.viewport(0, 0, width, canvas.height);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, width, canvas.height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.useProgram(bloom);
      gl.uniform1f(level, Math.log2(width / 920));
      gl.useProgram(particles);
      gl.uniform1f(scale, width / 920);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
    gl.enable(gl.BLEND);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(particles);
    gl.uniform1f(cycle, (time % 5600) * 2 * Math.PI / 5600);
    gl.drawArrays(gl.POINTS, 0, count);

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.disable(gl.BLEND);
    gl.useProgram(bloom);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
}

export function animateFlight(host, reduced) {
  const canvas = document.createElement("canvas");
  const draw = renderer(canvas);
  if (!draw) return;
  const toggle = document.querySelector(".flight-toggle");
  let visible = false, paused = false, elapsed = 0, previous = null, frame;
  let width = 0;
  // Cap the draw rate at roughly 30 fps even on high-refresh screens.
  function tick(now) {
    if (previous === null || now - previous >= 32) {
      if (previous !== null) elapsed += now - previous;
      previous = now;
      draw(elapsed, width);
    }
    frame = requestAnimationFrame(tick);
  }
  function update() {
    cancelAnimationFrame(frame);
    previous = null;
    toggle.hidden = canvas.hidden = reduced.matches;
    if (!width || !visible || document.hidden || reduced.matches) return;
    if (paused || !canvas.isConnected) draw(elapsed, width);
    if (!canvas.isConnected) host.append(canvas);
    if (!paused) frame = requestAnimationFrame(tick);
  }
  toggle.addEventListener("click", () => {
    paused = !paused;
    toggle.setAttribute("aria-label", paused ? "Play wing animation" : "Pause wing animation");
    toggle.classList.toggle("is-paused", paused);
    update();
  });
  const resize = new ResizeObserver(([entry]) => {
    const pixels = entry.contentRect.width * Math.max(devicePixelRatio, 1.25);
    width = Math.round(Math.min(1656, Math.max(736, pixels)));
    update();
  });
  const view = new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    update();
  });
  canvas.addEventListener("webglcontextlost", () => {
    cancelAnimationFrame(frame);
    resize.disconnect();
    view.disconnect();
    document.removeEventListener("visibilitychange", update);
    reduced.removeEventListener("change", update);
    toggle.hidden = true;
    canvas.remove();
  });
  reduced.addEventListener("change", update);
  document.addEventListener("visibilitychange", update);
  resize.observe(host);
  view.observe(host);
}
