// Grand Lab hero: one glass Erlenmeyer flask with cosmic liquid, drawn by Three.js (vendored, no CDN).
// The canvas is the page backdrop (gradient + flask + its bench reflection); HTML sits on top.
// Pauses on hidden/blur/game flag; renders once under prefers-reduced-motion.
import * as THREE from 'three';

const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
const col = (name) => new THREE.Color(css(name));

// ---- geometry: outer wall up, inner wall down (one closed lathe profile) ----
const OUTER_N = 96, INNER_N = 48, WALL = 0.018;
function radiusAt(y) { // Erlenmeyer, height 1
  if (y < 0.03) return 0.40 + (0.03 - y) * -2.0;          // bottom fillet start
  if (y < 0.66) return 0.42 - (y - 0.03) * (0.31 / 0.63);  // cone to the neck
  if (y < 0.95) return 0.11;                                // neck
  return 0.11 + (y - 0.95) * 0.5;                           // lip flare
}
function profile() {
  const pts = [];
  for (let i = 0; i < OUTER_N; i++) { const y = i / (OUTER_N - 1); pts.push(new THREE.Vector2(Math.max(0.001, radiusAt(y)), y)); }
  for (let i = 0; i < INNER_N; i++) { const y = 1 - i / (INNER_N - 1) * 0.975; pts.push(new THREE.Vector2(Math.max(0.001, radiusAt(y) - WALL), y)); }
  pts.push(new THREE.Vector2(0.001, 0.025));
  return pts;
}
const vOfOuterY = (y) => (y * (OUTER_N - 1)) / (OUTER_N + INNER_N); // lathe v for an outer point at height y

function liquidGeometry(h) {
  const pts = [new THREE.Vector2(0.001, 0.026)];
  for (let i = 0; i <= 40; i++) { const y = 0.026 + (h - 0.026) * i / 40; pts.push(new THREE.Vector2(radiusAt(y) - WALL - 0.004, y)); }
  pts.push(new THREE.Vector2(0.001, h));
  return new THREE.LatheGeometry(pts, 96);
}

// ---- etched measurement marks (canvas texture mapped on a copy of the glass) ----
function marksTexture(theme) {
  const c = document.createElement('canvas'); c.width = 1024; c.height = 1024;
  const g = c.getContext('2d');
  g.clearRect(0, 0, 1024, 1024);
  const ink = theme === 'light' ? 'rgba(20,30,50,0.85)' : 'rgba(255,255,255,0.85)';
  g.strokeStyle = ink; g.fillStyle = ink; g.lineWidth = 2; g.shadowColor = theme === 'light' ? 'rgba(255,255,255,0.9)' : 'rgba(170,220,255,0.9)'; g.shadowBlur = 6;
  const x0 = 512; // front centre once the marks mesh is turned by PI
  const levels = [[100, 0.17], [150, 0.26], [200, 0.35], [250, 0.44]];
  g.font = '500 17px "Geist Mono", monospace'; g.textBaseline = 'middle';
  for (const [ml, y] of levels) {
    const py = 1024 - vOfOuterY(y) * 1024;
    g.beginPath(); g.moveTo(x0 - 28, py); g.lineTo(x0 + 4, py); g.stroke();
    g.fillText(String(ml), x0 + 14, py);
    for (let k = 1; k < 5; k++) { const yy = py + (k * (vOfOuterY(0.09) * 1024) / 5); g.beginPath(); g.moveTo(x0 - 18, yy); g.lineTo(x0 - 6, yy); g.stroke(); }
  }
  g.font = '600 16px "Geist", sans-serif'; g.fillText('ART LAB', x0 - 130, 1024 - vOfOuterY(0.36) * 1024);
  g.font = '500 12px "Geist Mono", monospace'; g.fillText('250 ml', x0 - 130, 1024 - vOfOuterY(0.32) * 1024);
  g.fillText('APPROX. VOL.', x0 - 130, 1024 - vOfOuterY(0.29) * 1024);
  const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; t.anisotropy = 4; return t;
}

// ---- shaders ----
const BG_VERT = `varying vec2 vUv; void main(){ vUv = position.xy * 0.5 + 0.5; gl_Position = vec4(position.xy, 0.9999, 1.0); }`;
const BG_FRAG = `
uniform vec3 uTop, uBot; uniform vec2 uRes; uniform float uAmber; uniform vec2 uPool; uniform float uPoolAmt; varying vec2 vUv;
float disc(vec2 p, vec2 c, float r){ return smoothstep(r, 0.0, distance(p, c)); }
#include <common>
void main(){
  vec2 uv = vUv;
  float t = clamp((1.0 - uv.y) / 0.78, 0.0, 1.0);
  vec3 c = mix(uTop, uBot, t);
  vec2 p = vec2(uv.x * uRes.x / uRes.y, uv.y);
  float a = uRes.x / uRes.y;
  float b = disc(p, vec2(0.07*a, 0.84), 0.035) + 0.7*disc(p, vec2(0.17*a, 0.93), 0.022) + 0.6*disc(p, vec2(0.12*a, 0.66), 0.018);
  c += vec3(1.0, 0.66, 0.34) * b * uAmber * 0.09;
  float d = distance(p, vec2(uPool.x * a, uPool.y));
  c += vec3(0.30, 0.42, 0.70) * exp(-d*d/0.09) * uPoolAmt; // a soft lamp pool behind the flask, so clear glass has light to bend
  gl_FragColor = vec4(c, 1.0);
  #include <colorspace_fragment>
}`;
const LIQ_VERT = `varying vec3 vPos; varying vec3 vN; varying vec3 vV;
void main(){ vPos = position; vec4 mv = modelViewMatrix * vec4(position,1.0); vN = normalize(normalMatrix * normal); vV = normalize(-mv.xyz); gl_Position = projectionMatrix * mv; }`;
const LIQ_FRAG = `
uniform vec3 uA, uB, uSpark, uCore; uniform float uTime, uSparkAmt, uH;
varying vec3 vPos; varying vec3 vN; varying vec3 vV;
float hash(vec3 p){ p = fract(p*0.3183099 + vec3(0.1,0.2,0.3)); p *= 17.0; return fract(p.x*p.y*p.z*(p.x+p.y+p.z)); }
float vnoise(vec3 p){ vec3 i = floor(p), f = fract(p); f = f*f*(3.0-2.0*f);
  return mix(mix(mix(hash(i), hash(i+vec3(1,0,0)), f.x), mix(hash(i+vec3(0,1,0)), hash(i+vec3(1,1,0)), f.x), f.y),
             mix(mix(hash(i+vec3(0,0,1)), hash(i+vec3(1,0,1)), f.x), mix(hash(i+vec3(0,1,1)), hash(i+vec3(1,1,1)), f.x), f.y), f.z); }
float fbm(vec3 p){ float a = 0.5, s = 0.0; for (int i = 0; i < 4; i++) { s += a*vnoise(p); p = p*2.1 + vec3(1.7, 9.2, 3.1); a *= 0.5; } return s; }
#include <common>
void main(){
  vec3 n = normalize(vN), v = normalize(vV);
  float facing = max(dot(n, v), 0.0);
  float fres = pow(1.0 - facing, 2.0);
  vec3 p = vPos * vec3(1.0, 1.6, 1.0);
  float t = uTime * 0.04;
  float n1 = fbm(p*3.0 + vec3(t, -t*0.6, t*0.3));
  float n2 = fbm(p*6.5 - vec3(t*0.7, t*0.2, -t));
  vec3 violet = uA*0.9, blue = uB, magenta = mix(uA, vec3(1.0, 0.45, 0.95), 0.55);
  vec3 neb = uCore;
  neb = mix(neb, violet, smoothstep(0.38, 0.75, n1));
  neb = mix(neb, blue, smoothstep(0.55, 0.90, n2) * 0.8);
  neb = mix(neb, magenta, smoothstep(0.62, 0.85, n1*0.5 + n2*0.5) * 0.7);
  vec3 c = mix(neb, neb*1.6 + blue*0.25, fres);          // light scattered at the glass edge
  c = mix(c*0.5, c, 0.3 + 0.7*(1.0 - facing));            // the core stays dark where we look straight in
  float s1 = hash(floor(vPos*170.0 + vec3(0.0, uTime*0.5, 0.0)));
  float s2 = hash(floor(vPos*75.0 + vec3(0.0, uTime*0.3, 0.0)) + 3.0);
  vec3 c3 = vPos*30.0 + vec3(0.0, uTime*0.15, 0.0); float s3 = hash(floor(c3) + 7.0); float d3 = length(fract(c3) - 0.5);
  float tw = 0.6 + 0.4*sin(uTime*2.0 + s1*40.0);
  float sp = step(1.0 - 0.012*uSparkAmt, s1)*0.9*tw + step(1.0 - 0.03*uSparkAmt, s2)*1.4
           + step(1.0 - 0.08*uSparkAmt, s3) * (smoothstep(0.5, 0.0, d3)*1.6 + step(d3, 0.12)*2.5);
  c += uSpark * sp;
  gl_FragColor = vec4(c, 1.0);
  #include <colorspace_fragment>
}`;

function sparkTexture() {
  const c = document.createElement('canvas'); c.width = c.height = 64; const g = c.getContext('2d');
  const r = g.createRadialGradient(32, 32, 0, 32, 32, 32); r.addColorStop(0, 'rgba(255,255,255,1)'); r.addColorStop(0.35, 'rgba(255,255,255,.55)'); r.addColorStop(1, 'rgba(255,255,255,0)');
  g.fillStyle = r; g.fillRect(0, 0, 64, 64); const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t;
}

function envScene() { // a small lit room so the glass has something to reflect: one soft top light, cold left, warm right
  const s = new THREE.Scene();
  const m = (c, i = 1) => new THREE.MeshBasicMaterial({ color: new THREE.Color(c).multiplyScalar(i), side: THREE.DoubleSide });
  const add = (geo, mat, p, r) => { const o = new THREE.Mesh(geo, mat); o.position.set(...p); if (r) o.rotation.set(...r); s.add(o); return o; };
  add(new THREE.BoxGeometry(20, 20, 20), m('#3a4664'), [0, 0, 0]);
  add(new THREE.PlaneGeometry(6, 3), m('#ffffff', 2.6), [0, 7, 0], [Math.PI / 2, 0, 0]);
  add(new THREE.PlaneGeometry(2.5, 9), m('#9fc3ff', 1.4), [-8, 1, 1], [0, Math.PI / 2, 0]);
  add(new THREE.PlaneGeometry(1.2, 6), m('#ffffff', 3.0), [-5, 2, 6], [0, Math.PI / 4, 0]);
  add(new THREE.SphereGeometry(0.9, 16, 12), m('#ffb257', 2.2), [7, 1.5, 3]);
  add(new THREE.PlaneGeometry(20, 20), m('#1c2437', 0.8), [0, -3.2, 0], [-Math.PI / 2, 0, 0]);
  return s;
}

export function startFlask(canvas, opts) {
  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: false, powerPreference: 'low-power' });
  } catch (e) { document.documentElement.classList.add('no-webgl'); return null; }
  if (!renderer.getContext()) { document.documentElement.classList.add('no-webgl'); return null; }
  renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 1.5));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.NoToneMapping; // keeps the canvas gradient equal to the CSS tokens

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(26, 1, 0.1, 60); camera.position.set(0, 0, 11);
  const pm = new THREE.PMREMGenerator(renderer); scene.environment = pm.fromScene(envScene(), 0.02).texture; pm.dispose();

  const res = new THREE.Vector2();
  const bgU = { uTop: { value: col('--bg-1') }, uBot: { value: col('--bg-0') }, uRes: { value: res }, uAmber: { value: 1 }, uPool: { value: new THREE.Vector2(0.3, 0.45) }, uPoolAmt: { value: 0.16 } };
  const bg = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), new THREE.ShaderMaterial({ uniforms: bgU, vertexShader: BG_VERT, fragmentShader: BG_FRAG, depthWrite: false, depthTest: false, toneMapped: false }));
  bg.frustumCulled = false; bg.renderOrder = -10; scene.add(bg);

  const key = new THREE.DirectionalLight('#dfe9ff', 2.2); key.position.set(-4, 6, 5); scene.add(key);
  const rim = new THREE.DirectionalLight('#ffffff', 1.4); rim.position.set(3, 4, -4); scene.add(rim);
  const warm = new THREE.PointLight('#ffb257', 18, 20, 2); warm.position.set(4.5, 1.2, 2.5); scene.add(warm);
  scene.add(new THREE.AmbientLight('#8fa3c8', 0.25));

  const glassMat = new THREE.MeshPhysicalMaterial({
    color: '#ffffff', metalness: 0, roughness: 0.04, transmission: 1, thickness: 0.35, ior: 1.5,
    attenuationColor: '#dfeeff', attenuationDistance: 4, envMapIntensity: 1.0, specularIntensity: 1, clearcoat: 0.3, clearcoatRoughness: 0.05,
    side: THREE.FrontSide
  });
  const geo = new THREE.LatheGeometry(profile(), 128);
  const flask = new THREE.Group();
  const glass = new THREE.Mesh(geo, glassMat); flask.add(glass);
  const marks = new THREE.Mesh(geo, new THREE.MeshBasicMaterial({ map: marksTexture(opts.theme()), transparent: true, opacity: 0.9, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -2 }));
  marks.rotation.y = Math.PI; marks.scale.setScalar(1.002); flask.add(marks);

  const H = 0.30;
  const liqU = { uA: { value: col('--liquid-a') }, uB: { value: col('--liquid-b') }, uSpark: { value: col('--spark') }, uCore: { value: new THREE.Color('#020208') }, uTime: { value: 0 }, uSparkAmt: { value: 1 }, uH: { value: H } };
  const liquid = new THREE.Mesh(liquidGeometry(H), new THREE.ShaderMaterial({ uniforms: liqU, vertexShader: LIQ_VERT, fragmentShader: LIQ_FRAG }));
  flask.add(liquid);

  const lineMat = new THREE.LineBasicMaterial({ color: '#ffffff', transparent: true, opacity: 0.55, blending: THREE.AdditiveBlending, depthWrite: false });
  const specLine = (ang, op) => { const pts = []; for (let i = 0; i <= 60; i++) { const y = 0.05 + 0.93 * i / 60; const r = radiusAt(y) + 0.003; pts.push(new THREE.Vector3(r * Math.sin(ang), y, r * Math.cos(ang))); }
    const m = lineMat.clone(); m.opacity = op; return new THREE.Line(new THREE.BufferGeometry().setFromPoints(pts), m); };
  flask.add(specLine(0.55, 0.6)); flask.add(specLine(-0.62, 0.3));
  const lip = new THREE.Mesh(new THREE.TorusGeometry(radiusAt(1.0) - 0.002, 0.0035, 8, 96), new THREE.MeshBasicMaterial({ color: '#ffffff', transparent: true, opacity: 0.75, blending: THREE.AdditiveBlending, depthWrite: false }));
  lip.rotation.x = Math.PI / 2; lip.position.y = 1.0; flask.add(lip);
  const edge = new THREE.Mesh(geo, new THREE.MeshBasicMaterial({ color: '#dfe9ff', side: THREE.BackSide, transparent: true, opacity: 0.38, blending: THREE.AdditiveBlending, depthWrite: false }));
  edge.scale.setScalar(1.006); flask.add(edge);

  const N = 220, pos = new Float32Array(N * 3), seeds = new Float32Array(N);
  for (let i = 0; i < N; i++) { const y = 0.04 + Math.random() * (H - 0.06); const rr = (radiusAt(y) - WALL - 0.02) * Math.sqrt(Math.random()); const a = Math.random() * Math.PI * 2; pos.set([Math.cos(a) * rr, y, Math.sin(a) * rr], i * 3); seeds[i] = Math.random(); }
  const pg = new THREE.BufferGeometry(); pg.setAttribute('position', new THREE.BufferAttribute(pos, 3));
  const sparks = new THREE.Points(pg, new THREE.PointsMaterial({ map: sparkTexture(), color: col('--spark'), size: 0.016, transparent: true, opacity: 0.9, depthWrite: false, blending: THREE.AdditiveBlending, sizeAttenuation: true }));
  flask.add(sparks);
  const NB = 16, posB = new Float32Array(NB * 3);
  for (let i = 0; i < NB; i++) { const y = 0.05 + Math.random() * (H - 0.08); const rr = (radiusAt(y) - WALL - 0.03) * Math.sqrt(Math.random()); const a = Math.random() * Math.PI * 2; posB.set([Math.cos(a) * rr, y, Math.sin(a) * rr], i * 3); }
  const pgB = new THREE.BufferGeometry(); pgB.setAttribute('position', new THREE.BufferAttribute(posB, 3));
  const sparksBig = new THREE.Points(pgB, new THREE.PointsMaterial({ map: sparks.material.map, color: col('--spark'), size: 0.055, transparent: true, opacity: 0.85, depthWrite: false, blending: THREE.AdditiveBlending }));
  flask.add(sparksBig);
  scene.add(flask);
  const pc = document.createElement('canvas'); pc.width = 256; pc.height = 128; const poolTex = new THREE.CanvasTexture(pc); poolTex.colorSpace = THREE.SRGBColorSpace;
  const paintPool = (hex, k) => { const g2 = pc.getContext('2d'); g2.setTransform(1, 0, 0, 0.5, 0, 32); g2.fillStyle = '#000'; g2.fillRect(-10, -80, 300, 300); const r = g2.createRadialGradient(128, 64, 0, 128, 64, 126); const c = new THREE.Color(hex);
    const rgb = (m) => `rgb(${Math.round(c.r * 255 * m)},${Math.round(c.g * 255 * m)},${Math.round(c.b * 255 * m)})`;
    r.addColorStop(0, rgb(k)); r.addColorStop(0.45, rgb(k * 0.35)); r.addColorStop(1, 'rgb(0,0,0)'); g2.fillStyle = r; g2.fillRect(0, 0, 256, 128); poolTex.needsUpdate = true; };
  paintPool(css('--liquid-a'), 0.6);
  const pool = new THREE.Mesh(new THREE.PlaneGeometry(1.5, 0.42), new THREE.MeshBasicMaterial({ map: poolTex, blending: THREE.AdditiveBlending, transparent: true, depthWrite: false, toneMapped: false }));
  pool.renderOrder = 4; scene.add(pool); // liquid light spilling onto the bench (additive, black adds nothing)

  const mirror = flask.clone(); mirror.scale.y = -1; scene.add(mirror);
  const fc = document.createElement('canvas'); fc.width = 4; fc.height = 256; const fg = fc.getContext('2d'); const fgr = fg.createLinearGradient(0, 0, 0, 256);
  fgr.addColorStop(0, '#8c8c8c'); fgr.addColorStop(0.045, '#fff'); fgr.addColorStop(1, '#fff'); fg.fillStyle = fgr; fg.fillRect(0, 0, 4, 256); // the mirror is gone 40 % down its own height
  const fadeAlpha = new THREE.CanvasTexture(fc);
  const fade = new THREE.Mesh(new THREE.PlaneGeometry(4, 2.2), new THREE.MeshBasicMaterial({ color: col('--bg-0'), alphaMap: fadeAlpha, transparent: true, depthWrite: false, toneMapped: false }));
  fade.renderOrder = 5; scene.add(fade);

  // ---- placement: the flask base sits on the page's bench line, under the hero box ----
  let halfH = 1, aspect = 1, scaleW = 1;
  function layout() {
    const w = innerWidth, h = innerHeight;
    renderer.setSize(w, h, false); res.set(renderer.domElement.width, renderer.domElement.height);
    aspect = w / h; camera.aspect = aspect; camera.updateProjectionMatrix();
    halfH = camera.position.z * Math.tan(THREE.MathUtils.degToRad(camera.fov / 2));
    place();
  }
  function place() {
    const b = opts.base(); // {x, y, px} in viewport pixels: base centre and the flask height in px
    const ndcX = (b.x / innerWidth) * 2 - 1, ndcY = 1 - (b.y / innerHeight) * 2;
    bgU.uPool.value.set(b.x / innerWidth, 1 - (b.y - b.px * 0.45) / innerHeight);
    const s = (b.px / innerHeight) * 2 * halfH; scaleW = s;
    flask.position.set(ndcX * halfH * aspect, ndcY * halfH, 0); flask.scale.setScalar(s);
    mirror.position.copy(flask.position); mirror.scale.set(s, -0.25 * s, s); // a short, squashed bench reflection
    fade.position.set(flask.position.x, flask.position.y - 1.1 * s, 0.5 * s); fade.scale.set(s, s, 1);
    pool.position.set(flask.position.x, flask.position.y - 0.02 * s, 0.46 * s); pool.scale.set(0.9 * s, 0.75 * s, 1);
    needs = true;
  }

  // ---- theme ----
  function applyTheme() {
    const light = opts.theme() === 'light';
    bgU.uTop.value = col('--bg-1'); bgU.uBot.value = col('--bg-0'); bgU.uAmber.value = light ? 0 : 1; bgU.uPoolAmt.value = light ? 0.0 : 0.16; fade.material.color = col('--bg-0');
    liqU.uA.value = col('--liquid-a'); liqU.uB.value = col('--liquid-b'); liqU.uSpark.value = col('--spark'); liqU.uSparkAmt.value = light ? 0.35 : 1;
    sparks.material.color = col('--spark'); sparks.material.opacity = light ? 0.5 : 0.9; sparksBig.material.color = col('--spark'); sparksBig.material.opacity = light ? 0.35 : 0.85;
    liqU.uCore.value = light ? col('--liquid-b').multiplyScalar(0.85) : new THREE.Color('#020208');
    paintPool(css('--liquid-a'), light ? 0.3 : 0.6);
    warm.intensity = light ? 0 : 18; key.intensity = light ? 2.4 : 1.6; scene.environmentIntensity = light ? 1.5 : 1.0;
    glassMat.attenuationColor.set(light ? '#ffffff' : '#dfeeff');
    marks.material.map.dispose(); marks.material.map = marksTexture(opts.theme());
    needs = true;
  }

  // ---- loop: 30 fps cap, pauses when hidden, unfocused, paused by the game flag, or under reduced motion ----
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  let needs = true, raf = 0, last = 0, t0 = performance.now(), mx = 0, my = 0, game = false, frames = 0, held = false;
  const state = { get paused() { return !running(); }, get frames() { return frames; }, setGame(v) { game = !!v; tick(); },
    // the app holds the flask while another screen is open: no frames at all, then one fresh layout on return
    hold(v) { held = !!v; if (!held) layout(); tick(); } };
  function running() { return !held && !game && document.visibilityState === 'visible' && (document.hasFocus() || opts.ignoreFocus) && !reduced; }
  function frame(now) {
    raf = 0;
    if (held || (!running() && !needs)) return;
    if (now - last < 33 && !needs) { raf = requestAnimationFrame(frame); return; }
    last = now; needs = false;
    const t = (now - t0) / 1000; liqU.uTime.value = t;
    const sway = reduced ? 0 : Math.sin(t * 0.7) * 0.2 + mx * 0.25;
    flask.rotation.y = sway; mirror.rotation.y = sway;
    flask.rotation.x = my * 0.04; mirror.rotation.x = -my * 0.04;
    const p = sparks.geometry.attributes.position; for (let i = 0; i < N; i++) { let y = p.getY(i) + 0.0006 * (0.5 + seeds[i]); if (y > H - 0.03) y = 0.05; p.setY(i, y); } p.needsUpdate = true;
    renderer.render(scene, camera); frames++;
    if (running()) raf = requestAnimationFrame(frame);
  }
  function tick() { if (!raf) raf = requestAnimationFrame(frame); }
  const resume = () => { needs = true; tick(); };
  addEventListener('resize', () => { layout(); tick(); });
  addEventListener('scroll', () => { place(); tick(); }, { passive: true });
  document.addEventListener('visibilitychange', resume); addEventListener('focus', resume); addEventListener('blur', resume);
  if (!reduced) addEventListener('pointermove', (e) => { mx = (e.clientX / innerWidth - 0.5); my = (e.clientY / innerHeight - 0.5); tick(); }, { passive: true });
  new MutationObserver(() => { applyTheme(); tick(); }).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  if (opts.statusUrl && location.protocol.startsWith('http')) { // game flag from the app: pause while the user games
    const poll = async () => { try { const s = await (await fetch(opts.statusUrl)).json(); state.setGame(!!(s.game || s.game_mode)); } catch (e) { /* mock or offline */ } };
    poll(); setInterval(poll, 15000);
  }

  layout(); applyTheme(); tick();
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(() => { marks.material.map.dispose(); marks.material.map = marksTexture(opts.theme()); needs = true; tick(); });
  return state;
}
