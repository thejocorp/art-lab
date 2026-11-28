// Art Lab home: the bench. Nine laboratory vessels, one for each area,
// each a Meshy GLB of clear glass with a colourless liquid and a galaxy turning inside. One WebGL canvas draws every
// element with class cw-vessel and data-vessel="<name>": the bench on the home, the area's vessel in a room's header.
// It pauses when hidden, unfocused, held or in game mode; in a room it is calm (a frame only when something changes).
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

// ---------- 3. the vessels ----------
// Profiles are [radius, height] from the foot up, height -1..1; level is the liquid's top.
const sphere = (cy, r, n = 28) => Array.from({ length: n + 1 }, (_, i) => { const a = -Math.PI / 2 + Math.PI * i / n; return [r * Math.cos(a), cy + r * Math.sin(a)]; });
const TINT = '#4a4a4a'; // colourless liquids, the galaxy alone gives the light
const VESSELS = { // each model is a Meshy GLB, the shape is only drawn if it fails to load
  pear: { glb: 'pear', level: -0.15, shape: [[0, -1], [0.3, -0.6], [0.45, -0.3], [0.42, 0], [0.25, 0.25], [0.12, 0.35], [0.12, 0.95], [0.16, 1]] },
  claisen: { glb: 'claisen', turn: Math.PI / 4, level: -0.5, shape: [...sphere(-0.45, 0.55, 24).slice(0, 21), [0.13, 0.12], [0.13, 0.95], [0.17, 1]],
    necks: [[0.3, 0.25, 0.3, 0.85, 0.1], [0.3, 0.6, 0.95, 0.3, 0.05]] },
  mojonnier: { glb: 'mojonnier', level: 0.1, shape: [...sphere(-0.78, 0.22, 12).slice(0, 11), [0.07, -0.5], ...sphere(-0.08, 0.4, 16).slice(2, 15), [0.1, 0.4], [0.1, 0.95], [0.14, 1]] },
  kjeldahl: { glb: 'kjeldahl', level: -0.55, shape: [...sphere(-0.62, 0.38, 16).slice(0, 14), [0.13, -0.2], [0.13, 0.94], [0.2, 1]] },
  schlenk: { glb: 'schlenk', level: -0.3, shape: [...sphere(-0.4, 0.58, 24).slice(0, 21), [0.13, 0.2], [0.13, 0.95], [0.17, 1]], necks: [[0.1, 0.45, 0.5, 0.7, 0.05]] },
  lechatelier: { glb: 'lechatelier', level: 0.45, shape: [[0, -1], [0.45, -1], [0.55, -0.8], [0.52, -0.5], [0.3, -0.3], [0.07, -0.2], [0.07, 0.05], [0.14, 0.15], [0.14, 0.35], [0.07, 0.45], [0.07, 0.85], [0.2, 1]] },
  fernbach: { glb: 'fernbach', level: -0.6, shape: [[0, -1], [0.95, -1], [1, -0.92], [0.25, 0.35], [0.15, 0.45], [0.15, 0.95], [0.19, 1]] },
  testtube: { level: 0.15, shape: [...sphere(-0.8, 0.2, 12).slice(0, 7), [0.2, 0.94], [0.24, 1]] },
  beaker: { glb: 'beaker', level: 0.05, shape: [[0, -0.75], [0.55, -0.75], [0.58, -0.71], [0.58, 0.7], [0.62, 0.75]] },
};
const ENV = `
float env(vec3 r){ // a black studio: a wide softbox above, a tall strip left, a thin one right
  float top = smoothstep(0.78, 0.84, r.y) * smoothstep(0.75, 0.55, abs(r.x));
  float left = smoothstep(0.955, 0.975, -r.x) * smoothstep(0.6, 0.52, abs(r.y - 0.05)) * smoothstep(0.2, 0.12, abs(r.z + 0.05));
  float right = smoothstep(0.975, 0.99, r.x) * smoothstep(0.42, 0.34, abs(r.y)) * smoothstep(0.14, 0.08, abs(r.z)) * 0.6;
  return top + left + right;
}`;
const GLASS_VERT = `varying vec3 vN; varying vec3 vV; varying vec3 vR;
void main(){ vec4 wp = modelMatrix * vec4(position, 1.0); vec3 wn = normalize(mat3(modelMatrix) * normal);
  vR = reflect(normalize(wp.xyz - cameraPosition), wn);
  vec4 mv = viewMatrix * wp; vN = normalize(normalMatrix * normal); vV = normalize(-mv.xyz); gl_Position = projectionMatrix * mv; }`;
const GLASS_FRAG = `uniform float uSide; varying vec3 vN; varying vec3 vV; varying vec3 vR;
${ENV}
void main(){
  float f = pow(1.0 - abs(dot(normalize(vN), normalize(vV))), 2.6);
  float c = (env(normalize(vR)) * (0.18 + 0.82 * f) + f * 0.42) * uSide;
  gl_FragColor = sRGBTransferEOTF(vec4(vec3(c), 0.0));
  #include <colorspace_fragment>
}`;
const LIQ_VERT = `varying vec3 vObj; void main(){ vObj = position; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`;
// the liquid's own radius by height says what is inside; a galaxy turns in the black
const LIQ_FRAG = `
uniform vec3 uCam, uTint; uniform float uTime, uLevel, uY0, uY1, uRmax, uSeed; uniform float uProf[48]; varying vec3 vObj;
${ENV}
float radiusAt(float y){ float u = clamp((y - uY0) / (uY1 - uY0), 0.0, 1.0) * 47.0; int i = int(floor(u));
  return mix(uProf[i], uProf[min(i + 1, 47)], fract(u)); }
float h31(vec3 p){ p = fract(p * 0.3183099 + 0.1); p *= 17.0; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float vn(vec3 p){ vec3 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(mix(h31(i), h31(i + vec3(1,0,0)), f.x), mix(h31(i + vec3(0,1,0)), h31(i + vec3(1,1,0)), f.x), f.y),
             mix(mix(h31(i + vec3(0,0,1)), h31(i + vec3(1,0,1)), f.x), mix(h31(i + vec3(0,1,1)), h31(i + vec3(1,1,1)), f.x), f.y), f.z); }
float galaxy(vec3 p){
  float r = length(p.xz), th = atan(p.z, p.x);
  float arms = pow(0.5 + 0.5 * cos(2.0 * (th - 3.0 * log(r + 0.04))), 5.0);
  float disk = exp(-abs(p.y) / (0.012 + 0.03 * r)) * exp(-r / 0.32) * (0.15 + 3.4 * arms * (0.45 + 0.9 * vn(p * 22.0 + uSeed)));
  return disk * smoothstep(0.75, 0.45, r) + exp(-dot(p, p) / 0.0025) * 5.0 + exp(-dot(p, p) / 0.02) * 0.7;
}
void main(){
  vec3 rd = normalize(vObj - uCam);
  float dt = (2.0 * uRmax + (uY1 - uY0)) / 64.0;
  vec3 mid = vec3(0.0, mix(uY0, uLevel, 0.45), 0.0); float size = max(0.25, (uLevel - uY0) * 0.9);
  float ca = cos(-0.95), sa = sin(-0.95), rot = uTime * 0.045 + uSeed, cr = cos(rot), sr = sin(rot);
  float acc = 0.0, col = -1.0; vec3 prev = vObj;
  for (int i = 0; i < 64; i++){
    vec3 p = vObj + rd * (float(i) * dt);
    if (p.y < uLevel && p.y > uY0 && length(p.xz) < radiusAt(p.y)) {
      if (col < 0.0) { // first touch: the top surface shines, a wall stays black
        col = 0.0;
        if (prev.y >= uLevel - 0.004) {
          vec3 rr = reflect(rd, vec3(0.0, 1.0, 0.0));
          col = env(rr) * 0.85 + smoothstep(-0.1, 0.5, rr.y) * 0.06 + smoothstep(0.035, 0.0, radiusAt(uLevel) - length(p.xz)) * 0.5;
        }
      }
      vec3 g = (p - mid) / size;
      g = vec3(g.x, ca * g.y - sa * g.z, sa * g.y + ca * g.z);
      g = vec3(cr * g.x - sr * g.z, g.y, sr * g.x + cr * g.z);
      acc += galaxy(g * 1.25) * dt / size;
    }
    prev = p;
  }
  if (col < 0.0) discard; // only glass along this ray
  // the liquid glows in its colour, the galaxy inside burns towards white
  gl_FragColor = sRGBTransferEOTF(vec4(vec3(col) + uTint * (0.55 + acc * 2.6) + vec3(min(acc * acc * 0.5, 0.35)), 1.0));
  #include <colorspace_fragment>
}`;
const STAR_VERT = `uniform float uTime, uPx; attribute float aSize; attribute float aSeed; varying float vA;
void main(){ gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  gl_PointSize = aSize * uPx; vA = 0.65 + 0.35 * sin(uTime * 1.7 + aSeed * 60.0); }`;
const STAR_FRAG = `varying float vA; void main(){ float a = smoothstep(0.5, 0.0, length(gl_PointCoord - 0.5)); gl_FragColor = vec4(vec3(a * a * vA), 0.0); }`;
const ADD = { transparent: true, depthWrite: false, depthTest: false, blending: THREE.CustomBlending, blendEquation: THREE.AddEquation,
  blendSrc: THREE.OneFactor, blendDst: THREE.OneFactor, blendSrcAlpha: THREE.ZeroFactor, blendDstAlpha: THREE.OneFactor };

// the radius at 48 heights from y0 to y1, from a mesh (the vessel models) or from a [r, y] outline
function radiiOfMesh(geo, y0, y1) {
  const p = geo.attributes.position, bins = new Float32Array(96);
  for (let i = 0; i < p.count; i++) { const b = Math.min(95, Math.max(0, Math.round((p.getY(i) + 1) / 2 * 95))); bins[b] = Math.max(bins[b], Math.hypot(p.getX(i), p.getZ(i))); }
  return Array.from({ length: 48 }, (_, i) => bins[Math.min(95, Math.max(0, Math.round(((y0 + (y1 - y0) * i / 47) + 1) / 2 * 95)))] * 0.9 - 0.02);
}
function radiiOfShape(pts, y0, y1) {
  return Array.from({ length: 48 }, (_, i) => {
    const y = y0 + (y1 - y0) * i / 47; let r = 0;
    for (let k = 1; k < pts.length; k++) { const [ra, ya] = pts[k - 1], [rb, yb] = pts[k]; if (yb !== ya && y >= Math.min(ya, yb) && y <= Math.max(ya, yb)) r = Math.max(r, ra + (rb - ra) * (y - ya) / (yb - ya)); }
    return r * 0.92 - 0.02;
  });
}

const srgb = hex => { const h = parseInt(hex.slice(1), 16); return new THREE.Vector3((h >> 16 & 255) / 255, (h >> 8 & 255) / 255, (h & 255) / 255); };
function makeVessel(name, mesh) {
  const v = VESSELS[name], group = new THREE.Group(), shell = [];
  const y0 = mesh ? (v.from ?? -1) : Math.min(...v.shape.map(p => p[1])), y1 = v.level + 0.02;
  if (mesh) shell.push(mesh);
  else {
    shell.push(new THREE.LatheGeometry(v.shape.map(([r, y]) => new THREE.Vector2(Math.max(0.001, r), y)), 96));
    if (v.neck) shell.push(new THREE.TubeGeometry(new THREE.CatmullRomCurve3(v.neck.map(([x, y]) => new THREE.Vector3(x, y, 0))), 48, 0.07, 16));
    if (v.necks) for (const [xa, ya, xb, yb, r] of v.necks) shell.push(new THREE.TubeGeometry(new THREE.LineCurve3(new THREE.Vector3(xa, ya, 0), new THREE.Vector3(xb, yb, 0)), 4, r, 20, true));
    if (v.cock) shell.push(new THREE.CylinderGeometry(0.035, 0.035, 0.34, 16).rotateZ(Math.PI / 2).translate(0, -0.55, 0));
  }
  const prof = (mesh ? radiiOfMesh(mesh, y0, y1) : radiiOfShape(v.shape, y0, y1)).map(r => Math.max(0, r));
  const maxR = Math.max(...prof) + 0.02;
  const liqU = { uCam: { value: new THREE.Vector3() }, uTime: { value: 0 }, uLevel: { value: v.level }, uY0: { value: y0 }, uY1: { value: y1 },
    uRmax: { value: maxR }, uSeed: { value: name.length * 1.7 }, uProf: { value: prof }, uTint: { value: srgb(TINT) } };
  const liquid = new THREE.Mesh(new THREE.CylinderGeometry(maxR, maxR, y1 - y0 + 0.02, 48).translate(0, (y0 + y1) / 2, 0),
    new THREE.ShaderMaterial({ uniforms: liqU, vertexShader: LIQ_VERT, fragmentShader: LIQ_FRAG, depthWrite: false, depthTest: false }));
  liquid.renderOrder = 1; group.add(liquid);
  // loose stars in the liquid, crisper than the march draws them
  const pos = [], size = [], seed = [];
  for (let i = 0; i < 4000 && pos.length < 270; i++) {
    const x = (Math.random() * 2 - 1) * maxR, y = y0 + Math.random() * (v.level - 0.05 - y0), z = (Math.random() * 2 - 1) * maxR;
    if (Math.hypot(x, z) < prof[Math.round((y - y0) / (y1 - y0) * 47)] * 0.95) { pos.push(x, y, z); size.push(Math.random() < 0.08 ? 2.6 : 0.9 + Math.random()); seed.push(Math.random()); }
  }
  const sg = new THREE.BufferGeometry();
  sg.setAttribute('position', new THREE.Float32BufferAttribute(pos, 3)); sg.setAttribute('aSize', new THREE.Float32BufferAttribute(size, 1)); sg.setAttribute('aSeed', new THREE.Float32BufferAttribute(seed, 1));
  const starU = { uTime: { value: 0 }, uPx: { value: 1 } };
  const stars = new THREE.Points(sg, new THREE.ShaderMaterial({ uniforms: starU, vertexShader: STAR_VERT, fragmentShader: STAR_FRAG, ...ADD }));
  stars.renderOrder = 2; group.add(stars);
  for (const geo of shell) for (const [side, k, order] of [[THREE.BackSide, 0.45, 3], [THREE.FrontSide, 1, 4]]) {
    const m = new THREE.Mesh(geo, new THREE.ShaderMaterial({ uniforms: { uSide: { value: k } }, vertexShader: GLASS_VERT, fragmentShader: GLASS_FRAG, side, ...ADD }));
    m.renderOrder = order; group.add(m);
  }
  // the widest ring in each of 48 bands of height, with its lowest and highest point: the fit stands the tilted
  // glass on the bench line and keeps its top inside the box (a wide vessel was cut off at the bottom)
  const pa = shell[0].attributes.position, rings = Array.from({ length: 48 }, () => [Infinity, -Infinity, 0]);
  for (let i = 0; i < pa.count; i++) {
    const y = pa.getY(i), q = rings[Math.min(47, Math.max(0, Math.floor((y + 1) * 24)))];
    q[0] = Math.min(q[0], y); q[1] = Math.max(q[1], y); q[2] = Math.max(q[2], Math.hypot(pa.getX(i), pa.getZ(i)));
  }
  let w = v.w || 0.62, cx = v.cx || 0;
  if (mesh) { // a model is as wide as it is: centre what is seen, give it room
    mesh.computeBoundingBox(); const b = mesh.boundingBox;
    cx = -(b.min.x + b.max.x) / 2; w = Math.max(0.62, (b.max.x - b.min.x) / 2 * 1.05);
  }
  group.userData = { liquid, liqU, starU, stars, rings: rings.filter(q => q[0] <= q[1]), w, cx, phase: name.length * 0.9, spin: 0 };
  return group;
}

export function startVessels(canvas, opts = {}) {
  let renderer;
  try { renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'low-power' }); } catch (e) { return null; }
  if (!renderer.getContext()) return null;
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const dpr = Math.min(devicePixelRatio || 1, 1.5);
  renderer.setPixelRatio(dpr); renderer.outputColorSpace = THREE.SRGBColorSpace; renderer.toneMapping = THREE.NoToneMapping;
  renderer.setClearColor(0x000000, 0); renderer.autoClear = false;
  const camera = new THREE.PerspectiveCamera(22, 1, 0.1, 60), cam = new THREE.Vector3();
  const vessels = {}, loader = new GLTFLoader();
  function want(name) {
    if (name in vessels) return vessels[name];
    vessels[name] = null;
    const build = geo => { vessels[name] = makeVessel(name, geo); needs = true; tick(); };
    if (!VESSELS[name].glb) { build(null); return vessels[name]; }
    loader.load(`vessels/${VESSELS[name].glb}.glb`, g => {
      let geo = null; g.scene.traverse(o => { if (!geo && o.isMesh) geo = o.geometry; });
      if (geo) {
        geo.computeBoundingBox(); const b = geo.boundingBox, s = 2 / (b.max.y - b.min.y);
        geo.translate(0, -(b.max.y + b.min.y) / 2, 0); geo.scale(s, s, s);
        if (VESSELS[name].turn) geo.rotateY(VESSELS[name].turn);
        // the bowl's own axis (the lowest tenth of the glass) goes in the middle, so the liquid sits in it
        const p = geo.attributes.position; let sx = 0, sz = 0, n = 0;
        for (let i = 0; i < p.count; i++) if (p.getY(i) < -0.8) { sx += p.getX(i); sz += p.getZ(i); n++; }
        if (n) geo.translate(-sx / n, 0, -sz / n);
        geo.computeVertexNormals();
      }
      build(geo);
    }, undefined, () => build(null)); // no model file: the drawn outline
    return null;
  }
  let needs = true, raf = 0, last = 0, held = false, game = false, calm = false, mx = 0, my = 0, hover = '';
  const K = Math.tan(THREE.MathUtils.degToRad(11)), BASE = 0.94, TOP = 0.96; // half the view's height; the bench line and the top, from the middle
  const t0 = performance.now(), scene = new THREE.Scene();
  function frame(now) {
    raf = 0;
    if (now - last >= 33 || needs) {
      last = now; needs = false;
      const t = reduced || calm ? 20 : (now - t0) / 1000, px = calm ? 0 : mx, py = calm ? 0 : my; // calm: a still pose
      renderer.setScissorTest(false); renderer.clear(); renderer.setScissorTest(true);
      for (const a of document.querySelectorAll('.cw-vessel[data-vessel]')) {
        const r = a.getBoundingClientRect();
        if (r.bottom < 0 || r.top > innerHeight || r.width < 4) continue;
        const g = want(a.dataset.vessel); if (!g) continue;
        const u = g.userData;
        if (a.closest('[data-area]')?.dataset.area === hover && hover) u.spin += 0.03; // the vessel under the pointer turns
        const tilt = 0.22 + py * 0.08, c = Math.cos(tilt), s = Math.sin(tilt);
        // calm: face front, the pose the width was measured in, so an arm never leaves a small box
        g.rotation.set(tilt, calm ? 0 : Math.sin(t * 0.21 + u.phase) * 0.35 + px * 0.5 + u.spin, 0);
        u.liqU.uTime.value = t; u.starU.uTime.value = t; u.starU.uPx.value = dpr * Math.min(2, Math.max(0.6, r.height / 300));
        u.stars.rotation.y = t * 0.045;
        camera.aspect = r.width / r.height;
        // tilted toward the camera, the front of a wide foot comes down and nearer: lift the glass until its lowest
        // point, in perspective, sits on the bench line; then make the view tall enough for its highest point
        let lift = -Infinity, fit = Math.max(1.18, u.w / camera.aspect); // the half height in view; wide vessels need more
        for (const [lo, , r] of u.rings) for (const z of [r, -r]) lift = Math.max(lift, BASE * (lo * s + z * c) * K - (lo * c - z * s));
        for (const [, hi, r] of u.rings) for (const z of [r, -r]) fit = Math.max(fit, (lift + hi * c - z * s + TOP * (hi * s + z * c) * K) / (BASE + TOP));
        camera.position.set(0, 0, fit / K); camera.lookAt(0, 0, 0); camera.updateProjectionMatrix();
        g.position.set(u.cx, lift - BASE * fit, 0); // every vessel stands on the same line
        scene.add(g); g.updateMatrixWorld(true);
        u.liqU.uCam.value.copy(u.liquid.worldToLocal(cam.copy(camera.position)));
        renderer.setViewport(r.left, innerHeight - r.bottom, r.width, r.height);
        renderer.setScissor(r.left, innerHeight - r.bottom, r.width, r.height);
        renderer.render(scene, camera); scene.remove(g);
      }
    }
    if (running()) raf = requestAnimationFrame(frame);
  }
  function running() { return !held && !game && !calm && document.visibilityState === 'visible' && (document.hasFocus() || opts.ignoreFocus) && !reduced; }
  function tick() { if (!raf) raf = requestAnimationFrame(frame); }
  function size() { renderer.setSize(innerWidth, innerHeight, false); needs = true; }
  addEventListener('resize', () => { size(); tick(); });
  addEventListener('scroll', () => { needs = true; tick(); }, { passive: true });
  document.addEventListener('visibilitychange', tick); addEventListener('focus', tick); addEventListener('blur', tick);
  addEventListener('pointermove', e => { mx = e.clientX / innerWidth - 0.5; my = e.clientY / innerHeight - 0.5; hover = e.target.closest?.('[data-area]')?.dataset.area || ''; if (!calm) tick(); }, { passive: true });
  size(); tick();
  // calm: a room's header vessel, drawn again only when the page changes (no frame loop next to the Live room)
  return { hold(v) { held = !!v; if (!held) size(); tick(); }, setGame(v) { game = !!v; tick(); }, calm(v) { calm = !!v; needs = true; tick(); } };
}
