// The sky behind every area: the starfield of starfield (starfield), ported, with every star and meteor
// in one colour, the area's; the haze keeps the cloud's blue (28 Nov: "the coloring should just change the color
// of the stars").
// About twice the cloud's stars. Still frame when the window is not in front, hidden or asks for less motion.

const MAX_STARS = 5200, STRIDE = 5, HAZE_GAIN = 10.0;

export function hexToRgb(hex) {
  const n = parseInt(String(hex).replace('#', ''), 16);
  return [(n >> 16 & 255) / 255, (n >> 8 & 255) / 255, (n & 255) / 255];
}

export function startSky(canvas) {
  const gl = canvas.getContext('webgl2', { alpha: true, antialias: false, depth: false, stencil: false, premultipliedAlpha: true, powerPreference: 'low-power' });
  if (!gl) return null;

  // x, y in clip space (a little past the edges, so drift and the lens never show a border), magnitude, seed, twinkle
  // rate. Random order, so any prefix is an even sample: a small window draws fewer.
  const stars = new Float32Array(MAX_STARS * STRIDE);
  for (let i = 0; i < MAX_STARS; i++) {
    const o = i * STRIDE;
    stars[o] = Math.random() * 2.1 - 1.05;
    stars[o + 1] = Math.random() * 2.1 - 1.05;
    let mag = Math.pow(Math.random(), 3.2); // many faint stars, few bright ones
    if (Math.random() < 0.012) mag = 0.80 + Math.random() * 0.20; // the anchors, with halo and spikes
    stars[o + 2] = 0.06 + mag * 0.94;
    stars[o + 3] = Math.random();
    stars[o + 4] = Math.random();
  }

  const STAR_VERT = `#version 300 es
    precision highp float;
    in vec2 a_pos; in vec3 a_meta;
    uniform float u_time, u_dpr, u_aspect; uniform vec3 u_lens, u_tint;
    out vec3 v_col; out float v_sig, v_half, v_halo, v_spike;
    void main() {
      float mag = a_meta.x, phase = a_meta.y * 6.2831853;
      vec2 p = a_pos;
      float depth = 0.25 + mag; // slow parallax drift, more for the nearer stars
      p.x += sin(u_time * 0.05 + phase) * 0.006 * depth;
      p.y += cos(u_time * 0.041 + phase * 1.3) * 0.005 * depth;
      // the lens: zero pull at the pointer, strongest a little way out, gone by about 0.6
      vec2 q = vec2(p.x * u_aspect, p.y), d = q - vec2(u_lens.x * u_aspect, u_lens.y);
      float f = exp(-dot(d, d) * 9.0) * u_lens.z;
      q -= d * f * (0.42 + 0.30 * mag);
      p = vec2(q.x / u_aspect, q.y);
      // core width in device pixels with a floor: the faintest star is a dim dot, never a sub-pixel speck
      float want = (0.40 + mag * mag * 0.95) * u_dpr, sig = max(want, 0.62) * (1.0 + f * 0.30);
      float bright = smoothstep(0.55, 1.0, mag), rate = 0.45 + a_meta.z * 1.4;
      float tw = sin(u_time * rate + phase) * 0.62 + sin(u_time * rate * 2.37 + phase * 3.1) * 0.38;
      float energy = (0.20 + mag * 0.95) * clamp(want / sig, 0.45, 1.0) * (1.0 + mix(0.34, 0.06, bright) * tw) * (1.0 + f * 0.55);
      v_col = u_tint * energy;
      v_sig = sig; v_halo = bright; v_spike = smoothstep(0.90, 1.0, mag);
      v_half = sig * 3.2 + bright * u_dpr * (3.0 + mag * 6.0) + 1.0;
      gl_Position = vec4(p, 0.0, 1.0);
      gl_PointSize = v_half * 2.0;
    }`;
  const STAR_FRAG = `#version 300 es
    precision highp float;
    in vec3 v_col; in float v_sig, v_half, v_halo, v_spike; out vec4 outColor;
    void main() {
      vec2 px = (gl_PointCoord - 0.5) * (v_half * 2.0);
      float r2 = dot(px, px), edge = 1.0 - smoothstep(v_half * 0.55, v_half, sqrt(r2));
      float core = exp(-r2 / (2.0 * v_sig * v_sig)), h2 = v_sig * v_sig * 5.0;
      float halo = v_halo * 0.24 * h2 / (r2 + h2) * edge;
      float w = max(v_sig * 0.42, 0.48), fall = v_half * 0.22; // hairline diffraction spikes
      float spike = (exp(-px.y * px.y / (2.0 * w * w)) * exp(-abs(px.x) / fall) + exp(-px.x * px.x / (2.0 * w * w)) * exp(-abs(px.y) / fall)) * v_spike * 0.38 * edge;
      vec3 c = v_col * (core + halo + spike);
      c /= max(1.0, max(c.r, max(c.g, c.b))); // a bright star is the area's colour at full strength, never clipped to white
      float a = max(c.r, max(c.g, c.b));
      if (a < 0.0015) discard;
      outColor = vec4(c, min(a, 1.0));
    }`;
  const TRI_VERT = `#version 300 es
    in vec2 a_pos; out vec2 v_uv;
    void main() { v_uv = a_pos * 0.5 + 0.5; gl_Position = vec4(a_pos, 0.0, 1.0); }`;
  // a faint band of haze, made at a quarter of the size a few times a second, stored at 10x so 8 bits keep its steps
  const HAZE_FRAG = `#version 300 es
    precision highp float;
    in vec2 v_uv; uniform float u_time, u_aspect; out vec4 outColor;
    float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
    float noise(vec2 p) {
      vec2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
      return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
    }
    void main() {
      vec2 uv = v_uv; uv.x *= u_aspect;
      float d = (uv.y - 0.62) - (uv.x - 0.5) * 0.42 + sin(uv.x * 2.1 + 0.6) * 0.06, t = u_time * 0.012;
      float n = noise(uv * 3.0 + vec2(t, -t * 0.6)) * 0.62 + noise(uv * 7.0 - vec2(t * 0.4, t)) * 0.38;
      float a = exp(-d * d * 22.0) * (0.35 + 0.65 * n) * 0.085 * ${HAZE_GAIN.toFixed(1)};
      outColor = vec4(vec3(0.55, 0.70, 0.95) * a, a);
    }`;
  const BLIT_FRAG = `#version 300 es
    precision highp float;
    in vec2 v_uv; uniform sampler2D u_tex; out vec4 outColor;
    void main() {
      vec4 h = texture(u_tex, v_uv) * ${(1 / HAZE_GAIN).toFixed(3)};
      float n = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715)))); // one level of dither
      outColor = h.a > 0.001 ? max(h + vec4((n - 0.5) / 255.0), 0.0) : vec4(0.0);
    }`;
  const METEOR_VERT = `#version 300 es
    in vec4 a_v; out vec2 v_a;
    void main() { v_a = a_v.zw; gl_Position = vec4(a_v.xy, 0.0, 1.0); }`;
  const METEOR_FRAG = `#version 300 es
    precision highp float; in vec2 v_a; uniform vec3 u_tint; out vec4 outColor;
    void main() { float a = v_a.x * (1.0 - smoothstep(0.2, 1.0, abs(v_a.y))); outColor = vec4(u_tint * a, a); }`;

  function compile(type, src) {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (gl.getShaderParameter(s, gl.COMPILE_STATUS)) return s;
    console.error('sky: shader failed', gl.getShaderInfoLog(s));
    return null;
  }
  function link(vs, fs) { // null on failure: the stars are needed, the haze and meteors drop out
    const v = compile(gl.VERTEX_SHADER, vs), f = compile(gl.FRAGMENT_SHADER, fs);
    if (!v || !f) return null;
    const p = gl.createProgram();
    gl.attachShader(p, v); gl.attachShader(p, f); gl.linkProgram(p);
    gl.deleteShader(v); gl.deleteShader(f);
    if (gl.getProgramParameter(p, gl.LINK_STATUS)) return p;
    console.error('sky: program failed', gl.getProgramInfoLog(p));
    return null;
  }
  const where = (p, names) => Object.fromEntries(names.map(n => [n, p && gl.getUniformLocation(p, n)]));

  const starProg = link(STAR_VERT, STAR_FRAG);
  if (!starProg) return null;
  const starU = where(starProg, ['u_time', 'u_dpr', 'u_aspect', 'u_lens', 'u_tint']);
  const starVao = gl.createVertexArray();
  gl.bindVertexArray(starVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, stars, gl.STATIC_DRAW);
  const aPos = gl.getAttribLocation(starProg, 'a_pos'), aMeta = gl.getAttribLocation(starProg, 'a_meta');
  gl.enableVertexAttribArray(aPos); gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, STRIDE * 4, 0);
  gl.enableVertexAttribArray(aMeta); gl.vertexAttribPointer(aMeta, 3, gl.FLOAT, false, STRIDE * 4, 8);
  gl.bindVertexArray(null);
  gl.enable(gl.BLEND);
  gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ONE, gl.ONE_MINUS_SRC_ALPHA); // premultiplied: light adds up

  const triBuf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, triBuf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  function triVao(p) {
    const v = gl.createVertexArray();
    gl.bindVertexArray(v);
    gl.bindBuffer(gl.ARRAY_BUFFER, triBuf);
    const loc = gl.getAttribLocation(p, 'a_pos');
    gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    gl.bindVertexArray(null);
    return v;
  }

  const hazeGen = link(TRI_VERT, HAZE_FRAG), hazeBlit = link(TRI_VERT, BLIT_FRAG);
  const haze = hazeGen && hazeBlit ? { genVao: triVao(hazeGen), blitVao: triVao(hazeBlit), u: where(hazeGen, ['u_time', 'u_aspect']), tex: gl.createTexture(), fbo: gl.createFramebuffer(), w: 0, h: 0, at: -1 } : null;
  function sizeHaze() {
    if (!haze) return;
    haze.w = Math.max(16, Math.ceil(canvas.width / 4));
    haze.h = Math.max(16, Math.ceil(canvas.height / 4));
    gl.bindTexture(gl.TEXTURE_2D, haze.tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, haze.w, haze.h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, haze.fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, haze.tex, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    haze.at = -1;
  }
  function drawHaze(t) {
    if (!haze) return;
    if (haze.at < 0 || t - haze.at > 0.25 || t < haze.at) {
      haze.at = t;
      gl.bindFramebuffer(gl.FRAMEBUFFER, haze.fbo);
      gl.viewport(0, 0, haze.w, haze.h);
      gl.disable(gl.BLEND);
      gl.useProgram(hazeGen);
      gl.bindVertexArray(haze.genVao);
      gl.uniform1f(haze.u.u_time, t);
      gl.uniform1f(haze.u.u_aspect, canvas.width / Math.max(canvas.height, 1));
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      gl.enable(gl.BLEND);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, canvas.width, canvas.height);
    }
    gl.useProgram(hazeBlit);
    gl.bindVertexArray(haze.blitVao);
    gl.bindTexture(gl.TEXTURE_2D, haze.tex);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  // a meteor every 7 to 16 s: a tapered streak about half a second long, drawn as an anti-aliased quad
  const meteorProg = link(METEOR_VERT, METEOR_FRAG), meteorTint = meteorProg && gl.getUniformLocation(meteorProg, 'u_tint');
  const meteorBuf = gl.createBuffer(), meteorVao = gl.createVertexArray(), MAX_METEORS = 3, meteorData = new Float32Array(MAX_METEORS * 6 * 4);
  gl.bindVertexArray(meteorVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, meteorBuf);
  gl.bufferData(gl.ARRAY_BUFFER, meteorData.byteLength, gl.DYNAMIC_DRAW);
  if (meteorProg) { const loc = gl.getAttribLocation(meteorProg, 'a_v'); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 4, gl.FLOAT, false, 16, 0); }
  gl.bindVertexArray(null);
  const meteors = [];
  let nextMeteor = 4 + Math.random() * 6;
  function drawMeteors(dt) {
    if (!meteorProg) return;
    nextMeteor -= dt;
    if (nextMeteor <= 0 && meteors.length < MAX_METEORS) {
      const angle = -0.35 - Math.random() * 0.5, speed = 1.1 + Math.random() * 0.7;
      meteors.push({ x: -0.9 + Math.random() * 1.6, y: 0.35 + Math.random() * 0.6, dx: Math.cos(angle) * speed, dy: Math.sin(angle) * speed,
        age: 0, life: 0.45 + Math.random() * 0.25, len: 0.10 + Math.random() * 0.08 });
      nextMeteor = 7 + Math.random() * 9;
    }
    const w = canvas.width, h = canvas.height, put = (x, y, a, s) => { meteorData.set([x, y, a, s], o); o += 4; };
    let o = 0;
    for (let i = meteors.length - 1; i >= 0; i--) {
      const m = meteors[i];
      m.age += dt;
      if (m.age > m.life) { meteors.splice(i, 1); continue; }
      const fade = Math.sin((m.age / m.life) * Math.PI) * 0.9, hx = m.x + m.dx * m.age, hy = m.y + m.dy * m.age, nl = Math.hypot(m.dx, m.dy) || 1;
      const tx = hx - (m.dx / nl) * m.len, ty = hy - (m.dy / nl) * m.len;
      const pxX = (hx - tx) * w, pxY = (hy - ty) * h, pl = Math.hypot(pxX, pxY) || 1, half = 0.8 * dpr; // 1.6 px at the head
      const nx = (-pxY / pl) * half * 2 / w, ny = (pxX / pl) * half * 2 / h, tnx = nx * 0.35, tny = ny * 0.35;
      put(tx - tnx, ty - tny, 0, -1); put(tx + tnx, ty + tny, 0, 1); put(hx + nx, hy + ny, fade, 1);
      put(tx - tnx, ty - tny, 0, -1); put(hx + nx, hy + ny, fade, 1); put(hx - nx, hy - ny, fade, -1);
    }
    if (!o) return;
    gl.useProgram(meteorProg);
    gl.uniform3fv(meteorTint, tint);
    gl.bindVertexArray(meteorVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, meteorBuf);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, meteorData, 0, o);
    gl.drawArrays(gl.TRIANGLES, 0, o / 4);
  }

  let dpr = 1, cssW = 1, cssH = 1, count = MAX_STARS, tint = [0.96, 0.97, 1.0];
  function resize() {
    const r = canvas.getBoundingClientRect(), w = Math.max(1, r.width || innerWidth), h = Math.max(1, r.height || innerHeight);
    dpr = Math.min(devicePixelRatio || 1, 2); cssW = w; cssH = h;
    count = Math.max(1400, Math.min(MAX_STARS, Math.round((w * h) / 360)));
    const bw = Math.round(w * dpr), bh = Math.round(h * dpr);
    if (canvas.width === bw && canvas.height === bh) return false;
    canvas.width = bw; canvas.height = bh;
    gl.viewport(0, 0, bw, bh);
    sizeHaze();
    return true;
  }

  // the lens: a critically damped spring, exact for any step, so it feels the same at 60 and 120 Hz
  const lens = { x: 0, y: 0, s: 0, vx: 0, vy: 0, vs: 0 }, aim = { x: 0, y: 0, s: 0 };
  function spring(pos, vel, target, omega, dt) {
    const x0 = lens[pos] - target, v0 = lens[vel], e = Math.exp(-omega * dt), tmp = (v0 + omega * x0) * dt;
    lens[pos] = target + (x0 + tmp) * e;
    lens[vel] = (v0 - omega * tmp) * e;
  }
  let pointerIn = false, lastMove = -1e9;
  addEventListener('pointermove', e => {
    aim.x = (e.clientX / cssW) * 2 - 1;
    aim.y = 1 - (e.clientY / cssH) * 2;
    if (lens.s < 0.04) { lens.x = aim.x; lens.y = aim.y; lens.vx = 0; lens.vy = 0; } // starts where the pointer is
    lastMove = performance.now();
    pointerIn = true;
  }, { passive: true });
  document.addEventListener('pointerout', e => { if (!e.relatedTarget) pointerIn = false; }, { passive: true });

  function render(t, dt, moving) {
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    drawHaze(t);
    gl.useProgram(starProg);
    gl.bindVertexArray(starVao);
    gl.uniform1f(starU.u_time, t);
    gl.uniform1f(starU.u_dpr, dpr);
    gl.uniform1f(starU.u_aspect, canvas.width / Math.max(canvas.height, 1));
    gl.uniform3f(starU.u_lens, lens.x, lens.y, Math.max(0, lens.s));
    gl.uniform3fv(starU.u_tint, tint);
    gl.drawArrays(gl.POINTS, 0, count);
    if (moving) drawMeteors(dt);
    gl.bindVertexArray(null);
  }

  const reduce = matchMedia('(prefers-reduced-motion: reduce)'), startTime = performance.now();
  let shown = false, raf = 0, last = startTime;
  const live = () => shown && document.visibilityState === 'visible' && document.hasFocus() && !reduce.matches;
  function frame(now) {
    raf = 0;
    const dt = Math.min(Math.max((now - last) / 1000, 0), 0.05);
    last = now;
    aim.s = !pointerIn ? 0 : now - lastMove < 700 ? 1 : 0.3;
    spring('x', 'vx', aim.x, 11, dt); spring('y', 'vy', aim.y, 11, dt); spring('s', 'vs', aim.s, 5.5, dt);
    render((now - startTime) / 1000, dt, true);
    if (live()) raf = requestAnimationFrame(frame);
  }
  function refresh() {
    if (!shown) return;
    if (live()) { if (!raf) { last = performance.now(); raf = requestAnimationFrame(frame); } return; }
    if (raf) { cancelAnimationFrame(raf); raf = 0; }
    lens.s = 0; lens.vs = 0; meteors.length = 0;
    render((performance.now() - startTime) / 1000, 0, false); // a still frame costs nothing after it is drawn
  }
  canvas.addEventListener('webglcontextlost', e => {
    e.preventDefault();
    if (raf) { cancelAnimationFrame(raf); raf = 0; }
  });
  canvas.addEventListener('webglcontextrestored', () => { resize(); refresh(); });
  addEventListener('resize', () => { if (resize()) refresh(); });
  for (const [target, type] of [[document, 'visibilitychange'], [window, 'focus'], [window, 'blur'], [reduce, 'change']]) target.addEventListener(type, refresh);
  resize();

  return {
    tint(hex) { tint = hexToRgb(hex); refresh(); },
    show(on) { shown = !!on; canvas.hidden = !shown; if (shown) { resize(); refresh(); } else if (raf) { cancelAnimationFrame(raf); raf = 0; } }
  };
}
