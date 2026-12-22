import { el } from './ui.js';

// Wavy sheets of points inside a dotted ball, drawn with WebGL. The still image shows
// until the first frame, without a GPU, and when the system asks for less motion.
const SHEETS = 3; // The next two layers are the ball's upper and lower half.
const vertex = `
attribute vec3 grid;
uniform float time, size, spin;
uniform mat3 view;
varying float light, reach;
// The shape turns while the rows of points keep facing the viewer.
float wave(vec2 at, float k) {
  float t = time + k * 2.1;
  vec2 p = mat2(cos(spin), sin(spin), -sin(spin), cos(spin)) * at;
  return (k - 1.0) * 0.5
    + 0.32 * sin(p.x * 2.6 + t * 0.55 + k * 1.7) * cos(p.y * 2.1 - t * 0.35)
    + 0.13 * sin(p.y * 4.2 + p.x * 1.8 - t * 0.7)
    + 0.05 * sin(p.x * 7.0 - p.y * 3.0 + t * 0.9);
}
// Sheets that reach the ball follow it just under the surface, unlit.
vec3 place(vec2 p, float radius) {
  float edge = sqrt(max(0.0, radius * radius - dot(p, p)));
  if (grid.z > 2.5) return vec3(p.x, grid.z < 3.5 ? edge : -edge, p.y);
  return vec3(p.x, clamp(wave(p, grid.z), -edge, edge), p.y);
}
void main() {
  float width = sqrt(1.0 - grid.y * grid.y);
  float ball = step(2.5, grid.z);
  float radius = mix(0.965, 1.0, ball);
  vec2 p = vec2(grid.x * width, grid.y) * radius * 0.999;
  vec3 at = place(p, radius);
  vec3 normal = ball > 0.5 ? at
    : normalize(cross(place(p + vec2(0.0, 0.01), radius) - at, place(p + vec2(0.01, 0.0), radius) - at));
  vec3 eye = view * at;
  reach = length(at) / radius;
  float lit = mix(1.0 - smoothstep(0.9, 0.99, reach), 0.24, ball);
  float facing = abs((view * normal).z);
  // Edges seen side-on glow. Rows get crowded near the two ends, so they fade.
  light = (0.22 + 1.1 * pow(1.0 - facing, 2.0)) * min(1.0, width * width * 1.4) * lit * (0.5 + 0.5 * smoothstep(-1.0, 0.8, eye.z));
  float depth = 3.6 - eye.z;
  gl_Position = vec4(eye.xy * 3.32, (eye.z * -0.5) * depth, depth);
  gl_PointSize = size * 3.6 / depth;
}`;
const fragment = `
precision mediump float;
uniform float strength;
varying float light, reach;
void main() {
  // In the depth pass, parts resting on the ball stay open so the inside is visible.
  if (strength == 0.0 && reach > 0.985) discard;
  float dot = 1.0 - smoothstep(0.0, 0.5, length(gl_PointCoord - 0.5));
  // Zero alpha adds the light to whatever is behind the canvas.
  gl_FragColor = vec4(vec3(1.0, 0.11, 0.07) * light * dot * strength, 0.0);
}`;

function points(layers, rows, columns) {
  const data = new Float32Array(layers * rows * columns * 3);
  let i = 0;
  for (let k = 0; k < layers; k++)
    for (let r = 0; r < rows; r++)
      for (let c = 0; c < columns; c++) {
        data[i++] = (c / (columns - 1)) * 2 - 1;
        data[i++] = Math.sin((((r + 0.5) / rows) * 2 - 1) * Math.PI / 2);
        data[i++] = k;
      }
  return data;
}
function triangles(rows, columns) {
  const data = [];
  for (let k = 0; k < SHEETS; k++)
    for (let r = 0; r < rows - 1; r++)
      for (let c = 0; c < columns - 1; c++) {
        const a = (k * rows + r) * columns + c;
        data.push(a, a + 1, a + columns, a + 1, a + columns + 1, a + columns);
      }
  return new Uint16Array(data);
}

function start(host, canvas) {
  const gl = canvas.getContext('webgl', {
    antialias: false, powerPreference: 'low-power', failIfMajorPerformanceCaveat: true
  });
  if (!gl) return;
  const program = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.bindAttribLocation(program, 0, 'grid');
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;
  gl.useProgram(program);
  const uniform = Object.fromEntries(['time', 'size', 'spin', 'view', 'strength'].map((name) => [name, gl.getUniformLocation(program, name)]));
  const load = (target, data) => {
    const buffer = gl.createBuffer();
    gl.bindBuffer(target, buffer);
    gl.bufferData(target, data, gl.STATIC_DRAW);
    return buffer;
  };
  const use = (buffer) => {
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  };
  const small = host.clientWidth < 300;
  const dots = points(SHEETS + 2, small ? 40 : 64, small ? 200 : 340);
  const dotBuffer = load(gl.ARRAY_BUFFER, dots);
  const meshBuffer = load(gl.ARRAY_BUFFER, points(SHEETS, 100, 120));
  const faces = triangles(100, 120);
  load(gl.ELEMENT_ARRAY_BUFFER, faces);
  gl.enableVertexAttribArray(0);
  gl.enable(gl.POLYGON_OFFSET_FILL);
  gl.polygonOffset(1.5, 6);
  gl.blendFunc(gl.ONE, gl.ONE);

  let frame, last, clock = 0, slow = 0, tiltX = 0, tiltY = 0, aimX = 0, aimY = 0;
  function draw(now) {
    frame = undefined;
    if (!canvas.isConnected) return stop();
    const step = Math.min(50, now - (last ?? now)) / 1000;
    last = now;
    clock += step;
    // Too slow to look smooth, likely drawn by the CPU: go back to the still image.
    slow = step === 0.05 ? slow + 1 : 0;
    if (slow > 40) return lost();
    tiltX += (aimX - tiltX) * Math.min(1, step * 4);
    tiltY += (aimY - tiltY) * Math.min(1, step * 4);
    const side = Math.round(host.clientWidth * Math.min(devicePixelRatio || 1, 2));
    if (canvas.width !== side) canvas.width = canvas.height = side;
    gl.viewport(0, 0, side, side);
    const turn = 0.35 + tiltX, lean = 0.42 + tiltY, roll = -0.32;
    const [a, b, c, d, e, f] = [Math.cos(turn), Math.sin(turn), Math.cos(lean), Math.sin(lean), Math.cos(roll), Math.sin(roll)];
    // Columns of roll * lean * turn.
    gl.uniformMatrix3fv(uniform.view, false, [
      e * a - f * d * b, f * a + e * d * b, -c * b,
      -f * c, e * c, d,
      e * b + f * d * a, f * b - e * d * a, c * a
    ]);
    gl.uniform1f(uniform.time, clock);
    gl.uniform1f(uniform.spin, clock * 0.25);
    gl.uniform1f(uniform.size, Math.max(1.6, side / (small ? 130 : 210)));
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    // Depth only first, so near waves hide the ones behind them.
    gl.disable(gl.BLEND);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.colorMask(false, false, false, false);
    use(meshBuffer);
    gl.uniform1f(uniform.strength, 0);
    gl.drawElements(gl.TRIANGLES, faces.length, gl.UNSIGNED_SHORT, 0);
    gl.colorMask(true, true, true, true);
    gl.depthMask(false);
    gl.enable(gl.BLEND);
    use(dotBuffer);
    gl.uniform1f(uniform.strength, 2.7);
    gl.drawArrays(gl.POINTS, 0, dots.length / 3);
    gl.disable(gl.DEPTH_TEST);
    gl.uniform1f(uniform.strength, 0.22);
    gl.drawArrays(gl.POINTS, 0, dots.length / 3);
    host.classList.add('live');
    frame = requestAnimationFrame(draw);
  }
  const aim = (event) => {
    aimX = (event.clientX / innerWidth - 0.5) * 0.9;
    aimY = (event.clientY / innerHeight - 0.5) * 0.6;
  };
  const lost = () => {
    host.classList.remove('live');
    canvas.remove();
    stop();
  };
  function stop() {
    cancelAnimationFrame(frame);
    removeEventListener('pointermove', aim);
    canvas.removeEventListener('webglcontextlost', lost);
    gl.getExtension('WEBGL_lose_context')?.loseContext();
  }
  addEventListener('pointermove', aim, { passive: true });
  canvas.addEventListener('webglcontextlost', lost);
  frame = requestAnimationFrame(draw);
}

export function orb(kind) {
  const canvas = el('canvas', {});
  const host = el('div', { class: 'orb ' + kind, 'aria-hidden': 'true' },
    el('img', { src: '/img/orbit.webp', alt: '', width: 640, height: 640, draggable: 'false' }), canvas);
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches)
    requestAnimationFrame(() => { if (host.clientWidth) start(host, canvas); });
  return host;
}
