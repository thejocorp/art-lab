// Art Lab home: the 3D laboratory distillation workbench (bench.js). Nine specialist vessels mounted across
// real 3D depth and elevated brass ring stands, linked by clear borosilicate glass bridges and twin Graham spiral
// condensers, flanked cleanly by the Meshy PBR microscope and Waage balance scale on dedicated bench wings.
// Each vessel holds a glowing jewel-tone elixir strictly inside its 24-sector inner glass wall, with rolling bench
// mist, condenser steam, ascending hover sparks, and zero hard rings. Hovering steps any vessel cleanly forward.
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

// ---------- 1. vessel specs, colours, 3D depth & elevation tiers ----------
const sphere = (cy, r, n = 28) => Array.from({ length: n + 1 }, (_, i) => {
  const a = -Math.PI / 2 + Math.PI * i / n;
  return [r * Math.cos(a), cy + r * Math.sin(a)];
});

export const VESSELS = {
  pear:        { glb: 'pear',        stand: 'pear', level: -0.18, color: '#d9549c', shape: [[0, -1], [0.3, -0.6], [0.45, -0.3], [0.42, 0], [0.25, 0.25], [0.12, 0.35], [0.12, 0.95], [0.16, 1]] },
  claisen:     { glb: 'claisen',     turn: Math.PI / 4, level: -0.52, color: '#4d8eff', shape: [...sphere(-0.45, 0.55, 24).slice(0, 21), [0.13, 0.12], [0.13, 0.95], [0.17, 1]],
    necks: [[0.3, 0.25, 0.3, 0.85, 0.1], [0.3, 0.6, 0.95, 0.3, 0.05]] },
  mojonnier:   { glb: 'mojonnier',   level:  0.08, color: '#9c66ff', shape: [...sphere(-0.78, 0.22, 12).slice(0, 11), [0.07, -0.5], ...sphere(-0.08, 0.4, 16).slice(2, 15), [0.1, 0.4], [0.1, 0.95], [0.14, 1]] },
  beaker:      { glb: 'beaker',      level:  0.05, color: '#2dd4bf', shape: [[0, -0.75], [0.55, -0.75], [0.58, -0.71], [0.58, 0.7], [0.62, 0.75]] },
  fernbach:    { glb: 'fernbach',    level: -0.64, color: '#f2b238', shape: [[0, -1], [0.95, -1], [1, -0.92], [0.25, 0.35], [0.15, 0.45], [0.15, 0.95], [0.19, 1]] },
  lechatelier: { glb: 'lechatelier', level: -0.45, color: '#d884c8', shape: [[0, -1], [0.45, -1], [0.55, -0.8], [0.52, -0.5], [0.3, -0.3], [0.07, -0.2], [0.07, 0.05], [0.14, 0.15], [0.14, 0.35], [0.07, 0.45], [0.07, 0.85], [0.2, 1]] },
  schlenk:     { glb: 'schlenk',     level: -0.34, color: '#2ee68a', shape: [...sphere(-0.4, 0.58, 24).slice(0, 21), [0.13, 0.2], [0.13, 0.95], [0.17, 1]], necks: [[0.1, 0.45, 0.5, 0.7, 0.05]] },
  testtube:    { level:  0.15, stand: 'tube', color: '#5ec8ff', shape: [...sphere(-0.74, 0.19, 14).slice(0, 8), [0.19, 0.90], [0.23, 0.96], [0.195, 0.97]] },
  // The Art Lab icon's round-bottom flask in 3D (bulb r 0.646 round y -0.354, neck 0.146, lip 0.219), a shallow gold pool.
  emblem:      { level: -0.72, color: '#e2ad44', shape: [...Array.from({ length: 23 }, (_, i) => {
    const a = -Math.PI / 2 + (Math.PI / 2 + 1.115) * i / 22;
    return [0.646 * Math.cos(a), -0.354 + 0.646 * Math.sin(a)];
  }), [0.21, 0.29], [0.165, 0.35], [0.146, 0.42], [0.146, 0.86], [0.17, 0.94], [0.219, 1]] },
  kjeldahl:    { glb: 'kjeldahl',    level: -0.56, color: '#e06c88', shape: [...sphere(-0.62, 0.38, 16).slice(0, 14), [0.13, -0.2], [0.13, 0.94], [0.2, 1]] },
};
// the colours picked on the home (app.js), kept for the next visit
const COLORS_KEY = 'artlab.vesselColors';
const SHELF_COLOR_KEY = 'artlab.shelfColor';
export const SHELF_DEFAULT_COLOR = '#66dbc2';
export function getShelfColor() {
  try {
    const hex = localStorage.getItem(SHELF_COLOR_KEY) || '';
    return /^#[0-9a-f]{6}$/i.test(hex) ? hex : SHELF_DEFAULT_COLOR;
  } catch (e) { return SHELF_DEFAULT_COLOR; }
}
const DEFAULT_COLORS = Object.fromEntries(Object.entries(VESSELS).map(([k, v]) => [k, v.color]));
function readColors() {
  try {
    const parsed = JSON.parse(localStorage.getItem(COLORS_KEY) || '{}');
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch (e) { return {}; }
}
function saveColors(saved) {
  try { localStorage.setItem(COLORS_KEY, JSON.stringify(saved)); } catch (e) {}
}
for (const [name, hex] of Object.entries(readColors()))
  if (VESSELS[name] && typeof hex === 'string' && /^#[0-9a-f]{6}$/i.test(hex)) VESSELS[name].color = hex;

// ---------- 2. shaders ----------
const ENV = `
vec3 envLight(vec3 r, float hover){
  float top = smoothstep(0.72, 0.84, r.y) * smoothstep(0.78, 0.48, abs(r.x));
  float left = smoothstep(0.94, 0.975, -r.x) * smoothstep(0.65, 0.46, abs(r.y - 0.05)) * smoothstep(0.26, 0.10, abs(r.z + 0.05));
  float right = smoothstep(0.955, 0.986, r.x) * smoothstep(0.50, 0.30, abs(r.y)) * smoothstep(0.22, 0.07, abs(r.z)) * 0.88;
  vec3 cool = vec3(0.78, 0.88, 1.0) * top + vec3(0.76, 0.88, 1.0) * left * (0.80 + 0.35 * hover);
  vec3 warm = mix(vec3(0.78, 0.90, 1.0), vec3(0.96, 0.90, 0.76), 0.15 + 0.55 * hover) * right * (1.0 + 0.45 * hover);
  return cool + warm;
}`;

const GLASS_VERT = `varying vec3 vN; varying vec3 vV; varying vec3 vR; varying vec3 vW;
void main(){
  vec4 wp = modelMatrix * vec4(position, 1.0);
  vW = wp.xyz;
  vec3 wn = normalize(mat3(modelMatrix) * normal);
  vR = reflect(normalize(wp.xyz - cameraPosition), wn);
  vec4 mv = viewMatrix * wp;
  vN = normalize(normalMatrix * normal);
  vV = normalize(-mv.xyz);
  gl_Position = projectionMatrix * mv;
}`;

const GLASS_FRAG = `uniform float uSide, uHover, uTime, uLightMode; varying vec3 vN; varying vec3 vV; varying vec3 vR; varying vec3 vW;
${ENV}
void main(){
  vec3 n = normalize(vN), v = normalize(vV), r = normalize(vR);
  float ndv = abs(dot(n, v));
  float fres = pow(1.0 - ndv, 2.5);
  vec3 refl = envLight(r, uHover);
  float sharpKey = pow(max(0.0, dot(r, normalize(vec3(-0.32, 0.80, 0.50)))), 125.0) * (1.05 + 0.9 * uHover);
  float satinKey = pow(max(0.0, dot(r, normalize(vec3(0.45, 0.65, 0.60)))), 26.0) * (0.22 + 0.48 * uHover);
  float sweep = 0.0;
  if (uHover > 0.01) {
    float band = exp(-pow((vW.x * 0.35 + vW.y * 0.45) - sin(uTime * 1.15) * 0.65, 2.0) * 14.0);
    sweep = band * fres * uHover * 0.48;
  }
  vec3 rimTint = mix(vec3(0.80, 0.90, 1.0), vec3(1.0, 0.88, 0.60), uHover * 0.65);
  vec3 c = (refl * (0.22 + 0.88 * fres) + rimTint * (fres * (0.44 + 0.44 * uHover) + 0.035) + vec3(sharpKey) + vec3(1.0, 0.90, 0.72) * satinKey + vec3(1.0, 0.90, 0.68) * sweep) * uSide;
  // On light themes, pure additive highlights vanish into white; switch to optical rim tint + specular highlights.
  vec3 lightEdge = mix(vec3(0.10, 0.16, 0.24), vec3(0.32, 0.42, 0.54), (1.0 - fres) * 0.45);
  vec3 lightSpec = refl * 0.36 + vec3(sharpKey) * 0.85 + vec3(1.0, 0.96, 0.90) * satinKey * 0.45 + rimTint * sweep * 0.75;
  vec3 lightCol = clamp(mix(lightEdge, lightSpec, clamp(sharpKey * 0.65 + satinKey * 0.35, 0.0, 0.78)), 0.0, 1.0);
  float lightAlpha = clamp((fres * (0.64 + 0.24 * uHover) + sharpKey * 0.55 + satinKey * 0.14 + 0.05) * uSide, 0.0, 0.88);
  gl_FragColor = sRGBTransferEOTF(mix(vec4(c, 0.0), vec4(lightCol, lightAlpha), uLightMode));
  #include <colorspace_fragment>
}`;

const LIQ_VERT = `varying vec3 vObj;
void main(){
  vObj = position;
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
}`;

const LIQ_FRAG = `
uniform vec3 uCam, uTint;
uniform float uTime, uLevel, uY0, uY1, uRmax, uSeed, uHover;
uniform float uProf[48];
uniform mat4 projectionMatrix, modelViewMatrix;
varying vec3 vObj;
${ENV}
float radiusAt(float y){
  float u = clamp((y - uY0) / (uY1 - uY0), 0.0, 1.0) * 47.0;
  int i = int(floor(u));
  return mix(uProf[i], uProf[min(i + 1, 47)], fract(u));
}
float h31(vec3 p){ p = fract(p * 0.3183099 + 0.1); p *= 17.0; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float vn(vec3 p){ vec3 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(mix(h31(i), h31(i + vec3(1,0,0)), f.x), mix(h31(i + vec3(0,1,0)), h31(i + vec3(1,1,0)), f.x), f.y),
             mix(mix(h31(i + vec3(0,0,1)), h31(i + vec3(1,0,1)), f.x), mix(h31(i + vec3(0,1,1)), h31(i + vec3(1,1,1)), f.x), f.y), f.z); }
float galaxy(vec3 p){
  float r = length(p.xz), th = atan(p.z, p.x);
  float arms = pow(0.5 + 0.5 * cos(2.0 * (th - 3.0 * log(r + 0.04))), 5.0);
  float disk = exp(-abs(p.y) / (0.012 + 0.03 * r)) * exp(-r / 0.32) * (0.20 + 3.8 * arms * (0.45 + 0.9 * vn(p * 22.0 + uSeed)));
  return disk * smoothstep(0.75, 0.45, r) + exp(-dot(p, p) / 0.0025) * 5.2 + exp(-dot(p, p) / 0.02) * 0.85;
}
void main(){
  vec3 ro = vObj;
  vec3 rd = normalize(vObj - uCam);
  float rLim = max(0.001, radiusAt(uLevel));
  float tStart = -1.0;
  float edgeAA = 0.0;
  vec3 surfCol = vec3(0.0);

  if (ro.y >= uLevel - 0.0005 && rd.y < -0.0005) {
    float tTop = (uLevel - ro.y) / rd.y;
    if (tTop >= 0.0) {
      vec3 pTop = ro + rd * tTop;
      float rTop = length(pTop.xz);
      if (rTop < rLim) {
        tStart = tTop;
        float wallDist = max(0.0, rLim - rTop);
        edgeAA = smoothstep(0.0, max(0.006, rLim * 0.032), wallDist);
        float rim = exp(-wallDist / max(0.016, rLim * 0.085));
        vec2 rDir = rTop > 1e-4 ? pTop.xz / rTop : vec2(0.0);
        vec3 mN = normalize(vec3(-rDir.x * rim * 0.55, 1.0, -rDir.y * rim * 0.55));
        vec3 rr = reflect(rd, mN);
        vec3 envC = envLight(rr, uHover);
        float fres = pow(1.0 - max(0.0, dot(-rd, mN)), 3.0);
        vec3 rimC = mix(mix(vec3(0.86), uTint, 0.5), mix(uTint, vec3(1.0), 0.45), uHover);
        surfCol = envC * (0.30 + 0.48 * fres) + rimC * rim * (0.26 + 0.36 * uHover);
      }
    }
  }

  float totalSpan = 2.0 * uRmax + (uLevel - uY0) + 0.04;
  if (tStart < 0.0) {
    float dt0 = totalSpan / 64.0;
    float tA = 0.0, tB = -1.0;
    for (int i = 1; i <= 64; i++) {
      float t = float(i) * dt0;
      vec3 p = ro + rd * t;
      if (p.y < uLevel && p.y > uY0 && length(p.xz) < radiusAt(p.y)) {
        tB = t;
        tA = float(i - 1) * dt0;
        break;
      }
    }
    if (tB < 0.0) discard;
    for (int j = 0; j < 6; j++) {
      float tm = 0.5 * (tA + tB);
      vec3 pm = ro + rd * tm;
      if (pm.y < uLevel && pm.y > uY0 && length(pm.xz) < radiusAt(pm.y)) tB = tm;
      else tA = tm;
    }
    tStart = tB;
    vec3 pHit = ro + rd * tStart;
    float dr = (radiusAt(pHit.y + 0.01) - radiusAt(pHit.y - 0.01)) / 0.02;
    vec2 xzDir = normalize(pHit.xz + vec2(1e-5));
    vec3 wN = normalize(vec3(xzDir.x, -dr, xzDir.y));
    float wFacing = abs(dot(wN, -rd));
    edgeAA = smoothstep(0.015, 0.16, wFacing);
    float wallFres = pow(1.0 - clamp(wFacing, 0.0, 1.0), 2.8);
    surfCol = mix(uTint * 0.28, mix(uTint, vec3(1.0), 0.3), uHover) * wallFres * (0.48 + 0.38 * uHover);
  }

  // Depth of the point the ray enters, not of the bounding cylinder, so a stand ring or letter in front of the glass stays in front.
  vec4 hitClip = projectionMatrix * modelViewMatrix * vec4(ro + rd * tStart, 1.0);
  gl_FragDepth = 0.5 + 0.5 * hitClip.z / hitClip.w;

  vec3 mid = vec3(0.0, mix(uY0, uLevel, 0.45), 0.0);
  float size = max(0.24, (uLevel - uY0) * 0.9);
  float ca = cos(-0.95), sa = sin(-0.95), rot = uTime * 0.055 + uSeed, cr = cos(rot), sr = sin(rot);
  float acc = 0.0;
  float dt = (2.0 * uRmax + (uLevel - uY0)) / 48.0;
  for (int i = 0; i < 48; i++) {
    vec3 p = ro + rd * (tStart + (float(i) + 0.35) * dt);
    if (p.y <= uY0 || p.y > uLevel + 0.002 || length(p.xz) >= radiusAt(p.y)) break;
    vec3 g = (p - mid) / size;
    g = vec3(g.x, ca * g.y - sa * g.z, sa * g.y + ca * g.z);
    g = vec3(cr * g.x - sr * g.z, g.y, sr * g.x + cr * g.z);
    acc += galaxy(g * 1.25) * dt / size;
  }

  // the picked colour itself, darker at rest; a bright spot only ever clips toward the colour's own hue
  vec3 core = uTint * (0.62 + 0.38 * uHover) * (0.42 + acc * (2.3 + 1.15 * uHover)) + mix(uTint, vec3(1.0), 0.45) * min(acc * acc * 0.55, 0.52);
  vec3 rgb = surfCol + core;
  rgb /= max(1.0, max(rgb.r, max(rgb.g, rgb.b)));
  gl_FragColor = sRGBTransferEOTF(vec4(rgb, edgeAA * 0.94));
  #include <colorspace_fragment>
}`;

const STAR_VERT = `uniform float uTime, uPx; attribute float aSize; attribute float aSeed; varying float vA;
void main(){
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  gl_PointSize = aSize * uPx;
  vA = 0.65 + 0.35 * sin(uTime * 1.7 + aSeed * 60.0);
}`;
const STAR_FRAG = `uniform vec3 uColor; varying float vA;
void main(){
  // a bright core in a soft halo, in the picked colour; at most the colour itself, so it never clips to white
  vec2 q = gl_PointCoord - 0.5;
  float d2 = dot(q, q) * 4.0;
  float a = (exp(-d2 * 10.0) + 0.24 * exp(-d2 * 2.6)) * (1.0 - smoothstep(0.6, 1.0, d2)) * vA;
  gl_FragColor = vec4(uColor * min(a, 1.0), 0.0);
}`;

// The glass étagère in world units: three shelves (top surfaces at ys), the camera turns around it.
const UNIT = { w: 14.4, d: 2.2, ys: [2.45, 0, -2.45], clear: 2.3 };
const SHELF_SLOTS = [
  { tier: 0, x: -5.25, w: 3.2 }, // 0: Images
  { tier: 0, x: -1.75, w: 3.2 }, // 1: Video
  { tier: 0, x: 1.75, w: 3.2 }, // 2: Music
  { tier: 0, x: 5.25, w: 3.2 }, // 3: 3D
  { tier: 1, x: 0, w: 4.2 }, // 4: Live (center hero)
  { tier: 2, x: -5.25, w: 3.2 }, // 5: Fashion
  { tier: 2, x: -1.75, w: 3.2 }, // 6: Games
  { tier: 2, x: 1.75, w: 3.2 }, // 7: Web
  { tier: 2, x: 5.25, w: 3.2 }, // 8: Social
];
const SHELF_PROPS = [
  { name: 'microscope', tier: 1, x: -4.9, w: 2.6, yaw: 0.42 },
  { name: 'scale', tier: 1, x: 4.9, w: 2.6, yaw: -0.44 },
];

// Clear float glass: nearly invisible face on, a studio sky and two soft glints in its reflection, green-teal edges.
const TEMPERED_VERT = `uniform mat4 uMirrorMat; varying vec3 vWN; varying vec3 vWP; varying vec3 vLocal; varying vec4 vMirror;
void main(){
  vLocal = position;
  vec4 wp = modelMatrix * vec4(position, 1.0);
  vMirror = uMirrorMat * wp;
  vWP = wp.xyz;
  vWN = normalize(mat3(modelMatrix) * normal);
  gl_Position = projectionMatrix * viewMatrix * wp;
}`;
const TEMPERED_FRAG = `uniform float uHalfW, uHalfD, uLightMode; uniform vec3 uShelfColor; uniform sampler2D uMirror;
varying vec3 vWN; varying vec3 vWP; varying vec3 vLocal; varying vec4 vMirror;
void main(){
  vec3 n = normalize(vWN), v = normalize(cameraPosition - vWP);
  if (dot(n, v) < 0.0) n = -n;
  float ndv = clamp(dot(n, v), 0.0, 1.0);
  float fres = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
  float flatMask = smoothstep(0.70, 0.95, abs(n.y));
  vec3 r = reflect(-v, n);
  vec3 darkSky = mix(vec3(0.03, 0.05, 0.08), vec3(0.62, 0.80, 0.90), smoothstep(-0.15, 0.75, r.y));
  vec3 lightSky = mix(vec3(0.32, 0.39, 0.48), vec3(0.86, 0.91, 0.96), smoothstep(-0.15, 0.75, r.y));
  vec3 sky = mix(darkSky, lightSky, uLightMode);
  float glint = pow(max(dot(r, normalize(vec3(-0.45, 0.80, 0.40))), 0.0), 220.0) * 1.6
              + pow(max(dot(r, normalize(vec3(0.60, 0.70, 0.40))), 0.0), 90.0) * 0.55;
  float bx = smoothstep(uHalfW - 0.07, uHalfW - 0.004, abs(vLocal.x));
  float bz = smoothstep(uHalfD - 0.07, uHalfD - 0.004, abs(vLocal.z));
  float rim = max(bx, bz);
  vec3 edgeTint = uShelfColor;
  vec3 faceCol = edgeTint * mix(0.10, 0.24, uLightMode) + sky * fres + edgeTint * rim * mix(0.55, 0.78, uLightMode) + vec3(1.0) * glint;
  float faceA = clamp(mix(0.06, 0.14, uLightMode) + fres * 0.52 + rim * mix(0.35, 0.52, uLightMode) + glint, 0.0, 0.92);
  vec3 sideCol = edgeTint * (mix(0.62, 0.76, uLightMode) + 0.48 * fres) + sky * 0.22 + vec3(1.0) * glint;
  float sideA = clamp(mix(0.78, 0.88, uLightMode) + glint, 0.0, 0.96);
  vec3 col = mix(sideCol, faceCol, flatMask);
  float a = mix(sideA, faceA, flatMask);
  float topFace = step(0.9, vWN.y) * step(-0.004, vLocal.y) * (1.0 - rim);
  vec3 mirror = topFace > 0.0 ? sRGBTransferOETF(texture2DProj(uMirror, vMirror)).rgb * (0.45 + 0.85 * fres) * topFace : vec3(0.0);
  float a2 = clamp(a + max(mirror.r, max(mirror.g, mirror.b)) * 0.85, 0.0, 0.95);
  gl_FragColor = sRGBTransferEOTF(vec4(min((col * a + mirror) / max(a2, 0.001), vec3(1.2)), a2));
  #include <colorspace_fragment>
}`;

const CONTACT_VERT = `varying vec3 vW;
void main(){
  vec4 wp = modelMatrix * vec4(position, 1.0);
  vW = wp.xyz;
  gl_Position = projectionMatrix * viewMatrix * wp;
}`;
const CONTACT_FRAG = `uniform vec2 uSpots[5]; uniform float uRads[5]; uniform vec3 uColors[5]; uniform float uHover[5]; uniform int uCount;
varying vec3 vW;
void main(){
  float shadow = 0.0;
  vec3 glow = vec3(0.0);
  float glowA = 0.0;
  for (int i = 0; i < 5; i++) {
    if (i >= uCount) break;
    vec2 d = vW.xz - uSpots[i];
    float rad = max(0.16, uRads[i]);
    float dist2 = dot(d, d * vec2(1.0, 1.45));
    float h = uHover[i];
    shadow = max(shadow, exp(-dist2 / (rad * rad * 0.42)) * 0.58 * (1.0 - h * 0.88));
    float caustic = exp(-dist2 / (rad * rad * 1.45));
    vec3 col = mix(uColors[i], vec3(0.95, 0.96, 1.0), 0.25);
    float inten = 0.16 + 0.62 * h;
    glow += col * caustic * inten;
    glowA = max(glowA, caustic * inten);
  }
  float a = clamp(max(shadow, glowA), 0.0, 0.84);
  gl_FragColor = sRGBTransferEOTF(vec4(glow, a));
  #include <colorspace_fragment>
}`;

const ADD = {
  transparent: true, depthWrite: false, depthTest: true,
  blending: THREE.CustomBlending, blendEquation: THREE.AddEquation,
  blendSrc: THREE.OneFactor, blendDst: THREE.OneFactor,
  blendSrcAlpha: THREE.ZeroFactor, blendDstAlpha: THREE.OneFactor
};
const ALL_GLASS_MATS = [];
const glassThemeU = { value: typeof document !== 'undefined' && document.documentElement.classList.contains('light') ? 1 : 0 };
const LIGHT_GLASS_BLEND = { transparent: true, depthWrite: false, depthTest: true, blending: THREE.NormalBlending };

// ---------- 3. inner-wall extractor ----------
function radiiOfMesh(geo, y0, y1) {
  const p = geo.attributes.position;
  const SLICES = 96, SECTORS = 24;
  const sec = Array.from({ length: SLICES }, () => new Float32Array(SECTORS));
  for (let i = 0; i < p.count; i++) {
    const x = p.getX(i), y = p.getY(i), z = p.getZ(i);
    const b = Math.min(SLICES - 1, Math.max(0, Math.round((y + 1) / 2 * (SLICES - 1))));
    const a = Math.floor(((Math.atan2(z, x) + Math.PI) / (2 * Math.PI)) * SECTORS) % SECTORS;
    const r = Math.hypot(x, z);
    if (r > sec[b][a]) sec[b][a] = r;
  }
  const raw = new Float32Array(48);
  for (let i = 0; i < 48; i++) {
    const y = y0 + (y1 - y0) * i / 47;
    const b = Math.min(SLICES - 1, Math.max(0, Math.round((y + 1) / 2 * (SLICES - 1))));
    const vals = [];
    for (let s = 0; s < SECTORS; s++) if (sec[b][s] > 0) vals.push(sec[b][s]);
    if (vals.length < 12) {
      for (const db of [-1, 1]) {
        const nb = b + db;
        if (nb >= 0 && nb < SLICES) for (let s = 0; s < SECTORS; s++) if (sec[nb][s] > 0) vals.push(sec[nb][s]);
      }
    }
    if (!vals.length) { raw[i] = 0; continue; }
    vals.sort((a, b) => a - b);
    const minSec = vals[0];
    const p15 = vals[Math.floor(vals.length * 0.15)];
    raw[i] = Math.max(0, Math.min(minSec, p15) * 0.89 - 0.022);
  }
  const out = new Array(48);
  for (let i = 0; i < 48; i++) {
    const p0 = raw[Math.max(0, i - 1)], c = raw[i], n0 = raw[Math.min(47, i + 1)];
    out[i] = Math.min(c, 0.25 * p0 + 0.5 * c + 0.25 * n0);
  }
  return out;
}

function radiiOfShape(pts, y0, y1) {
  return Array.from({ length: 48 }, (_, i) => {
    const y = y0 + (y1 - y0) * i / 47;
    let r = 0;
    for (let k = 1; k < pts.length; k++) {
      const [ra, ya] = pts[k - 1], [rb, yb] = pts[k];
      if (yb !== ya && y >= Math.min(ya, yb) && y <= Math.max(ya, yb)) {
        r = Math.max(r, ra + (rb - ra) * (y - ya) / (yb - ya));
      }
    }
    return Math.max(0, r * 0.89 - 0.02);
  });
}

const srgb = hex => {
  const h = parseInt(hex.slice(1), 16);
  return new THREE.Vector3((h >> 16 & 255) / 255, (h >> 8 & 255) / 255, (h & 255) / 255);
};

function addTestTubeStand(group) {
  const brass = new THREE.MeshStandardMaterial({ color: '#a49a84', metalness: 0.82, roughness: 0.30 });
  const slate = new THREE.MeshStandardMaterial({ color: '#1b1926', metalness: 0.35, roughness: 0.55 });
  const base = new THREE.Mesh(new THREE.CylinderGeometry(0.40, 0.43, 0.055, 36), slate);
  base.position.set(0, -0.972, -0.05);
  const bezel = new THREE.Mesh(new THREE.TorusGeometry(0.405, 0.014, 10, 40), brass);
  bezel.rotation.x = Math.PI / 2; bezel.position.set(0, -0.945, -0.05);
  const rod = new THREE.Mesh(new THREE.CylinderGeometry(0.024, 0.024, 1.56, 16), brass);
  rod.position.set(0, -0.18, -0.34);
  const arm = new THREE.Mesh(new THREE.CylinderGeometry(0.018, 0.018, 0.14, 12), brass);
  arm.rotation.x = Math.PI / 2; arm.position.set(0, 0.40, -0.27);
  const ring = new THREE.Mesh(new THREE.TorusGeometry(0.215, 0.018, 12, 40), brass);
  ring.rotation.x = Math.PI / 2; ring.position.set(0, 0.40, 0);
  for (const m of [base, bezel, rod, arm, ring]) group.add(m);
  return [base, bezel, rod, arm, ring];
}

function addPearStand(group) {
  const brass = new THREE.MeshStandardMaterial({ color: '#a49a84', metalness: 0.85, roughness: 0.28 });
  const chrome = new THREE.MeshStandardMaterial({ color: '#8e98aa', metalness: 0.88, roughness: 0.24 });
  const slate = new THREE.MeshStandardMaterial({ color: '#1b1926', metalness: 0.35, roughness: 0.55 });
  const base = new THREE.Mesh(new THREE.CylinderGeometry(0.46, 0.50, 0.065, 40), slate);
  base.position.set(0, -1.035, -0.06);
  const bezel = new THREE.Mesh(new THREE.TorusGeometry(0.465, 0.015, 10, 44), brass);
  bezel.rotation.x = Math.PI / 2; bezel.position.set(0, -1.002, -0.06);
  const rod = new THREE.Mesh(new THREE.CylinderGeometry(0.023, 0.023, 1.32, 16), chrome);
  rod.position.set(0, -0.36, -0.54);
  const cap = new THREE.Mesh(new THREE.SphereGeometry(0.032, 12, 10), brass);
  cap.position.set(0, 0.30, -0.54);
  const collar = new THREE.Mesh(new THREE.CylinderGeometry(0.044, 0.044, 0.085, 16), brass);
  collar.position.set(0, -0.45, -0.54);
  const arm = new THREE.Mesh(new THREE.CylinderGeometry(0.018, 0.018, 0.17, 12), brass);
  arm.rotation.x = Math.PI / 2; arm.position.set(0, -0.45, -0.457);
  const ring = new THREE.Mesh(new THREE.TorusGeometry(0.380, 0.022, 14, 56), brass);
  ring.rotation.x = Math.PI / 2; ring.position.set(0, -0.45, 0);
  const meshes = [base, bezel, rod, cap, collar, arm, ring];
  // the rod stands back right, so it is seen beside the flask and not through the middle of it
  const stand = new THREE.Group();
  stand.rotation.y = -0.8;
  for (const m of meshes) stand.add(m);
  group.add(stand);
  return meshes;
}

function makeVessel(name, mesh) {
  const v = VESSELS[name], group = new THREE.Group(), shell = [];
  const y0 = mesh ? (v.from ?? -0.96) : Math.min(...v.shape.map(p => p[1])) + 0.04;
  const y1 = v.level + 0.02;
  if (mesh) shell.push(mesh);
  else {
    shell.push(new THREE.LatheGeometry(v.shape.map(([r, y]) => new THREE.Vector2(Math.max(0.001, r), y)), 96));
    if (v.neck) shell.push(new THREE.TubeGeometry(new THREE.CatmullRomCurve3(v.neck.map(([x, y]) => new THREE.Vector3(x, y, 0))), 48, 0.07, 16));
    if (v.necks) for (const [xa, ya, xb, yb, r] of v.necks) shell.push(new THREE.TubeGeometry(new THREE.LineCurve3(new THREE.Vector3(xa, ya, 0), new THREE.Vector3(xb, yb, 0)), 4, r, 20, true));
  }
  // the holder is its own group, so a carried vessel can leave it standing on the shelf
  const holder = v.stand ? new THREE.Group() : null;
  if (holder) { holder.matrixAutoUpdate = false; group.add(holder); }
  const standMeshes = v.stand === 'pear' ? addPearStand(holder) : v.stand ? addTestTubeStand(holder) : [];
  const prof = (mesh ? radiiOfMesh(mesh, y0, y1) : radiiOfShape(v.shape, y0, y1)).map(r => Math.max(0, r));
  const maxR = Math.max(...prof, 0.08) + 0.028;
  const tintVec = srgb(v.color || '#6a749e');

  const liqU = {
    uCam: { value: new THREE.Vector3() }, uTime: { value: 0 }, uLevel: { value: v.level },
    uY0: { value: y0 }, uY1: { value: y1 }, uRmax: { value: maxR },
    uSeed: { value: name.length * 1.7 }, uProf: { value: prof },
    uTint: { value: tintVec }, uHover: { value: 0 }
  };
  const liquid = new THREE.Mesh(
    new THREE.CylinderGeometry(maxR, maxR, y1 - y0 + 0.02, 48).translate(0, (y0 + y1) / 2, 0),
    new THREE.ShaderMaterial({ uniforms: liqU, vertexShader: LIQ_VERT, fragmentShader: LIQ_FRAG, transparent: true, depthWrite: false, depthTest: true })
  );
  group.add(liquid);

  const pos = [], size = [], seed = [];
  for (let i = 0; i < 4000 && pos.length < 240; i++) {
    const x = (Math.random() * 2 - 1) * maxR;
    const y = y0 + 0.03 + Math.random() * Math.max(0.02, v.level - 0.06 - y0);
    const z = (Math.random() * 2 - 1) * maxR;
    const idx = Math.min(47, Math.max(0, Math.round((y - y0) / (y1 - y0) * 47)));
    if (Math.hypot(x, z) < prof[idx] * 0.88) {
      pos.push(x, y, z);
      size.push(Math.random() < 0.08 ? 2.6 : 0.9 + Math.random() * 0.9);
      seed.push(Math.random());
    }
  }
  const sg = new THREE.BufferGeometry();
  sg.setAttribute('position', new THREE.Float32BufferAttribute(pos, 3));
  sg.setAttribute('aSize', new THREE.Float32BufferAttribute(size, 1));
  sg.setAttribute('aSeed', new THREE.Float32BufferAttribute(seed, 1));
  const starU = { uTime: { value: 0 }, uPx: { value: 1 }, uColor: { value: srgb(v.color || '#ffffff') } };
  const stars = new THREE.Points(sg, new THREE.ShaderMaterial({ uniforms: starU, vertexShader: STAR_VERT, fragmentShader: STAR_FRAG, ...ADD }));
  group.add(stars);

  const glassMats = [];
  const backMeshes = [], frontMeshes = [];
  for (const geo of shell) {
    for (const [side, k, bucket] of [[THREE.BackSide, 0.38, backMeshes], [THREE.FrontSide, 1.0, frontMeshes]]) {
      const mat = new THREE.ShaderMaterial({
        uniforms: { uSide: { value: k }, uHover: { value: 0 }, uTime: { value: 0 }, uLightMode: glassThemeU },
        vertexShader: GLASS_VERT, fragmentShader: GLASS_FRAG, side,
        ...(glassThemeU.value ? LIGHT_GLASS_BLEND : ADD)
      });
      glassMats.push(mat);
      ALL_GLASS_MATS.push(mat);
      const m = new THREE.Mesh(geo, mat);
      bucket.push(m);
      group.add(m);
    }
  }

  const pa = shell[0].attributes.position, rings = Array.from({ length: 48 }, () => [Infinity, -Infinity, 0]);
  for (let i = 0; i < pa.count; i++) {
    const y = pa.getY(i), q = rings[Math.min(47, Math.max(0, Math.floor((y + 1) * 24)))];
    q[0] = Math.min(q[0], y); q[1] = Math.max(q[1], y); q[2] = Math.max(q[2], Math.hypot(pa.getX(i), pa.getZ(i)));
  }
  let w = v.w || 0.62, cx = v.cx || 0;
  let baseMinY = mesh ? -1.0 : Math.min(...v.shape.map(p => p[1]));
  let baseRadius = 0.44;
  if (mesh) {
    mesh.computeBoundingBox(); const b = mesh.boundingBox;
    cx = -(b.min.x + b.max.x) / 2;
    w = Math.max(0.62, (b.max.x - b.min.x) / 2 * 1.05);
    baseMinY = b.min.y;
    const mpos = mesh.attributes.position;
    let br = 0;
    for (let i = 0; i < mpos.count; i++) {
      if (mpos.getY(i) < baseMinY + 0.16) br = Math.max(br, Math.hypot(mpos.getX(i), mpos.getZ(i)));
    }
    if (br > 0.05) baseRadius = Math.min(0.96, Math.max(0.24, br));
  } else if (v.stand) {
    w = 0.56;
  }
  const filteredRings = rings.filter(q => q[0] <= q[1]);
  if (v.stand === 'pear') {
    filteredRings.push([-1.068, -1.00, 0.50]);
    w = Math.max(w, 0.58);
    baseMinY = -1.0675;
    baseRadius = 0.48;
  } else if (v.stand === 'tube') {
    filteredRings.push([-1.00, -0.94, 0.43]);
    baseMinY = -0.9995;
    baseRadius = 0.42;
  }

  const setOrder = base => {
    for (const m of standMeshes) m.renderOrder = base;
    for (const m of backMeshes) m.renderOrder = base + 1;
    liquid.renderOrder = base + 2;
    stars.renderOrder = base + 3;
    for (const m of frontMeshes) m.renderOrder = base + 4;
  };
  setOrder(10);

  group.userData = {
    name, tintVec, liquid, liqU, starU, stars, glassMats, standMeshes, holder, backMeshes, frontMeshes, setOrder,
    rings: filteredRings, w, cx, baseMinY, baseRadius, phase: name.length * 0.9, spin: 0,
    hoverAmt: 0, dimAmt: 0, off: new THREE.Vector3(), offVel: new THREE.Vector3(), lean: 0, touched: -1e9, size: 1
  };
  return group;
}

// The Art Lab flask's bulb centre (VESSELS.emblem), where the letters slosh and the glass breaks from.
const BULB = new THREE.Vector3(0, -0.354, 0);

// The rotation q makes, as its axis times its angle.
function rotationVector(q, out) {
  const sign = q.w < 0 ? -1 : 1, w = Math.min(1, q.w * sign), s = Math.sqrt(Math.max(0, 1 - w * w));
  const k = s < 1e-6 ? 2 : 2 * Math.acos(w) / s;
  return out.set(q.x * sign * k, q.y * sign * k, q.z * sign * k);
}
const turnAxis = new THREE.Vector3(), turnStep = new THREE.Quaternion();
// Turns q by the angular velocity w (world axes) for h seconds.
function turnBy(q, w, h) {
  const angle = w.length() * h;
  if (angle > 1e-7) q.premultiply(turnStep.setFromAxisAngle(turnAxis.copy(w).normalize(), angle)).normalize();
}

// Cuts a glass shell into pieces for the break: each triangle joins the nearest of `count` random seed points.
function shardsOf(geo, count, backMat, frontMat) {
  const flat = geo.toNonIndexed(), pos = flat.attributes.position.array, nor = flat.attributes.normal.array;
  const centres = Array.from({ length: pos.length / 9 }, (_, t) => new THREE.Vector3(
    (pos[t * 9] + pos[t * 9 + 3] + pos[t * 9 + 6]) / 3, (pos[t * 9 + 1] + pos[t * 9 + 4] + pos[t * 9 + 7]) / 3, (pos[t * 9 + 2] + pos[t * 9 + 5] + pos[t * 9 + 8]) / 3));
  const seeds = Array.from({ length: count }, () => centres[Math.floor(Math.random() * centres.length)]);
  const groups = seeds.map(() => []);
  centres.forEach((c, t) => {
    let best = 0;
    seeds.forEach((s, i) => { if (c.distanceToSquared(s) < c.distanceToSquared(seeds[best])) best = i; });
    groups[best].push(t);
  });
  return groups.filter(tris => tris.length).map(tris => {
    const home = tris.reduce((sum, t) => sum.add(centres[t]), new THREE.Vector3()).divideScalar(tris.length);
    const p = new Float32Array(tris.length * 9), n = new Float32Array(tris.length * 9);
    tris.forEach((t, j) => { for (let k = 0; k < 9; k++) { p[j * 9 + k] = pos[t * 9 + k] - home.getComponent(k % 3); n[j * 9 + k] = nor[t * 9 + k]; } });
    const piece = new THREE.BufferGeometry();
    piece.setAttribute('position', new THREE.BufferAttribute(p, 3));
    piece.setAttribute('normal', new THREE.BufferAttribute(n, 3));
    const back = new THREE.Mesh(piece, backMat), front = new THREE.Mesh(piece, frontMat);
    back.renderOrder = 11; front.renderOrder = 14;
    const shard = new THREE.Group();
    shard.add(back, front);
    shard.position.copy(home);
    const random = () => new THREE.Vector3(Math.random() - 0.5, Math.random() - 0.5, Math.random() - 0.5);
    shard.userData = { home, dir: home.clone().sub(BULB).normalize().addScaledVector(random(), 0.5).normalize(), speed: 0.7 + Math.random() * 0.9,
      axis: random().normalize(), spin: (1.5 + Math.random() * 2.5) * (Math.random() < 0.5 ? -1 : 1) };
    return shard;
  });
}

// `count` grains spread evenly over the letters' surfaces: each grain's letter and its point on that letter.
function grainsOn(geos, count) {
  const parts = geos.map(geo => (geo.index ? geo.toNonIndexed() : geo).attributes.position.array);
  const sums = [], owner = [], a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3();
  let total = 0;
  parts.forEach((p, letter) => {
    for (let t = 0; t < p.length; t += 9) {
      a.fromArray(p, t); b.fromArray(p, t + 3).sub(a); c.fromArray(p, t + 6).sub(a);
      total += b.cross(c).length();
      sums.push(total); owner.push(letter, t);
    }
  });
  const letterOf = new Uint8Array(count), at = new Float32Array(count * 3);
  for (let i = 0; i < count; i++) {
    const r = Math.random() * total;
    let lo = 0, hi = sums.length - 1;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (sums[mid] < r) lo = mid + 1; else hi = mid; }
    const p = parts[owner[lo * 2]], t = owner[lo * 2 + 1];
    let u = Math.random(), v = Math.random();
    if (u + v > 1) { u = 1 - u; v = 1 - v; }
    letterOf[i] = owner[lo * 2];
    for (let k = 0; k < 3; k++) at[i * 3 + k] = p[t + k] + u * (p[t + 3 + k] - p[t + k]) + v * (p[t + 6 + k] - p[t + k]);
  }
  return { letterOf, at };
}

// High-resolution 3D fluid-spring particles for ART LAB (16k grains on desktop): driven on the rAF clock by a
// continuous damped 3D sweep segment with C2 quintic falloff, wake advection, curl swirl, and velocity glow.
const GRAIN_VERT = `attribute vec3 seed;
attribute float aSpeed;
uniform float uSize, uTime, uFar;
varying float vTone, vSpeed, vLight;
void main() {
  vec3 p = position + sin(uTime * (0.45 + 0.45 * seed.y) + seed.z * 40.0 + vec3(0.0, 2.1, 4.2)) * 0.0032;
  vec4 mv = modelViewMatrix * vec4(p, 1.0);
  gl_Position = projectionMatrix * mv;
  vTone = seed.y;
  vSpeed = clamp(aSpeed, 0.0, 1.0);
  vLight = 0.78 + 0.52 * clamp(0.5 + (mv.z + uFar) * 1.25, 0.0, 1.0);
  gl_PointSize = uSize * (0.72 + 0.56 * seed.x) * (1.0 + vSpeed * 0.42) * clamp(uFar / -mv.z, 0.65, 1.55);
}`;
const GRAIN_FRAG = `uniform vec3 uGold, uPale;
uniform float uLightMode;
varying float vTone, vSpeed, vLight;
void main() {
  float d = min(length(gl_PointCoord - 0.5) * 2.0, 1.0);
  float core = 1.0 - smoothstep(0.0, 0.48, d);
  float halo = exp(-d * d * 3.8) * (0.44 + 0.42 * vSpeed);
  float a = core + halo;
  if (a <= 0.003) discard;
  vec3 base = mix(uGold, uPale, vTone * 0.65);
  vec3 inkBase = mix(base, base * 0.48, uLightMode);
  vec3 flare = mix(uPale, uGold, uLightMode * 0.45);
  vec3 col = mix(inkBase, flare, vSpeed * 0.78) * mix(vLight, 1.0, uLightMode * 0.45);
  col /= max(1.0, max(col.r, max(col.g, col.b)));
  gl_FragColor = vec4(col, clamp(a * mix(0.96, 0.94, uLightMode), 0.0, 1.0));
  #include <colorspace_fragment>
}`;

// ---------- 4. PBR studio environment + 3D prismatic crystal shelf ----------
function envRoomScene() {
  const s = new THREE.Scene();
  const m = (c, i = 1) => new THREE.MeshBasicMaterial({ color: new THREE.Color(c).multiplyScalar(i), side: THREE.DoubleSide });
  const add = (g, mat, p, r) => { const o = new THREE.Mesh(g, mat); o.position.set(...p); if (r) o.rotation.set(...r); s.add(o); };
  add(new THREE.BoxGeometry(20, 20, 20), m('#182032'), [0, 0, 0]);
  add(new THREE.PlaneGeometry(8, 5), m('#dceeff', 2.4), [0, 7, 1], [Math.PI / 2, 0, 0]);
  add(new THREE.PlaneGeometry(4, 8), m('#bfe4ff', 2.2), [-8, 1.8, 3], [0, Math.PI / 2, 0]);
  add(new THREE.PlaneGeometry(4, 8), m('#cfe8ff', 2.2), [8, 1.8, 3], [0, -Math.PI / 2, 0]);
  add(new THREE.PlaneGeometry(10, 4), m('#88e6ff', 2.0), [0, 4, -7], [0, 0, 0]);
  add(new THREE.PlaneGeometry(18, 18), m('#283448', 1.1), [0, -4, 0], [-Math.PI / 2, 0, 0]);
  return s;
}

function softDiscTexture(stops) {
  const c = document.createElement('canvas'); c.width = c.height = 128;
  const g = c.getContext('2d');
  const rg = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  for (const [o, col] of stops) rg.addColorStop(o, col);
  g.fillStyle = rg; g.fillRect(0, 0, 128, 128);
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  return t;
}

function buildTemperedShelves() {
  const labGroup = new THREE.Group();
  const shelfGroup = new THREE.Group();
  labGroup.add(shelfGroup);

  const slabU = { uHalfW: { value: 5.0 }, uHalfD: { value: 0.74 }, uShelfColor: { value: srgb(getShelfColor()) }, uLightMode: { value: 0 } };
  // Each shelf mirrors only what stands on it: a camera under the glass sees that tier (layer 1 + tier) at half size.
  const mirrors = Array.from({ length: 3 }, () => {
    const target = new THREE.WebGLRenderTarget(2, 2);
    target.texture.colorSpace = THREE.SRGBColorSpace;
    const matrix = new THREE.Matrix4();
    const material = new THREE.ShaderMaterial({
      uniforms: { ...slabU, uMirror: { value: target.texture }, uMirrorMat: { value: matrix } },
      vertexShader: TEMPERED_VERT, fragmentShader: TEMPERED_FRAG,
      transparent: true, depthWrite: false, side: THREE.DoubleSide
    });
    return { target, matrix, material, camera: new THREE.PerspectiveCamera() };
  });
  const clampMat = new THREE.MeshStandardMaterial({
    color: '#c4cdd9', metalness: 0.90, roughness: 0.20, envMapIntensity: 1.9
  });

  const contacts = Array.from({ length: 3 }, () => {
    const uniforms = {
      uSpots: { value: Array.from({ length: 5 }, () => new THREE.Vector2()) },
      uRads: { value: new Float32Array(5) },
      uColors: { value: Array.from({ length: 5 }, () => new THREE.Vector3(0.6, 0.85, 0.95)) },
      uHover: { value: new Float32Array(5) },
      uCount: { value: 0 }
    };
    const mat = new THREE.ShaderMaterial({ uniforms, vertexShader: CONTACT_VERT, fragmentShader: CONTACT_FRAG, transparent: true, depthWrite: false });
    const mesh = new THREE.Mesh(new THREE.PlaneGeometry(1, 1.38).rotateX(-Math.PI / 2), mat);
    mesh.renderOrder = 4;
    labGroup.add(mesh);
    return { mesh, uniforms };
  });

  const slabBody = 0.07, bevelT = 0.015, bevelS = 0.016;
  const slabTotalH = slabBody + 2 * bevelT;

  function makeSlabGeo(width, depth) {
    const hw = Math.max(0.5, width * 0.5 - bevelS), hd = Math.max(0.2, depth * 0.5 - bevelS), r = 0.036;
    const sh = new THREE.Shape();
    sh.moveTo(-hw + r, -hd);
    sh.lineTo(hw - r, -hd);
    sh.quadraticCurveTo(hw, -hd, hw, -hd + r);
    sh.lineTo(hw, hd - r);
    sh.quadraticCurveTo(hw, hd, hw - r, hd);
    sh.lineTo(-hw + r, hd);
    sh.quadraticCurveTo(-hw, hd, -hw, hd - r);
    sh.lineTo(-hw, -hd + r);
    sh.quadraticCurveTo(-hw, -hd, -hw + r, -hd);
    const geo = new THREE.ExtrudeGeometry(sh, {
      depth: slabBody, bevelEnabled: true, bevelThickness: bevelT, bevelSize: bevelS, bevelSegments: 3
    });
    geo.translate(0, 0, -slabBody * 0.5);
    geo.rotateX(-Math.PI / 2);
    geo.translate(0, -(slabBody * 0.5 + bevelT), 0);
    return geo;
  }

  // The étagère: three glass slabs held at the corners by four polished posts with collars and ball ends.
  const { w: shelfW, d: shelfD, ys: shelfYs } = UNIT;
  slabU.uHalfW.value = shelfW * 0.5;
  slabU.uHalfD.value = shelfD * 0.5;
  const slabGeo = makeSlabGeo(shelfW, shelfD);
  const postX = shelfW * 0.5 - 0.16, postZ = shelfD * 0.5 - 0.16;
  const postTop = shelfYs[0] + 0.42, postBot = shelfYs[2] - slabTotalH - 0.42;
  const postGeo = new THREE.CylinderGeometry(0.042, 0.042, postTop - postBot, 24);
  const collarGeo = new THREE.CylinderGeometry(0.085, 0.085, 0.05, 32);
  const ballGeo = new THREE.SphereGeometry(0.085, 24, 16);
  for (let r = 0; r < 3; r++) {
    const slab = new THREE.Mesh(slabGeo, mirrors[r].material);
    slab.position.set(0, shelfYs[r], 0);
    slab.renderOrder = 3;
    shelfGroup.add(slab);
    contacts[r].mesh.position.set(0, shelfYs[r] + 0.0025, 0);
    contacts[r].mesh.scale.set(shelfW - 0.08, 1, shelfD / 1.38);
  }
  for (const sx of [-postX, postX]) for (const sz of [-postZ, postZ]) {
    const post = new THREE.Mesh(postGeo, clampMat);
    post.position.set(sx, (postTop + postBot) / 2, sz);
    shelfGroup.add(post);
    for (const y of [postTop, postBot]) {
      const ball = new THREE.Mesh(ballGeo, clampMat);
      ball.position.set(sx, y, sz);
      shelfGroup.add(ball);
    }
    for (const y of shelfYs) for (const cy of [y + 0.025, y - slabTotalH - 0.025]) {
      const collar = new THREE.Mesh(collarGeo, clampMat);
      collar.position.set(sx, cy, sz);
      shelfGroup.add(collar);
    }
  }

  const haloTex = softDiscTexture([[0, 'rgba(255,244,214,0.95)'], [0.35, 'rgba(130,224,255,0.34)'], [1, 'rgba(130,224,255,0)']]);
  const stations = [];
  for (let i = 0; i < 9; i++) {
    const haloMat = new THREE.SpriteMaterial({ map: haloTex, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, opacity: 0 });
    const halo = new THREE.Sprite(haloMat);
    halo.renderOrder = 6;
    labGroup.add(halo);
    stations.push({ halo, haloMat });
  }

  const HOVER_N = 18;
  const hPos = new Float32Array(HOVER_N * 3), hSeed = new Float32Array(HOVER_N);
  for (let i = 0; i < HOVER_N; i++) hSeed[i] = i / HOVER_N;
  const hg = new THREE.BufferGeometry();
  hg.setAttribute('position', new THREE.BufferAttribute(hPos, 3));
  const hoverSparksMat = new THREE.PointsMaterial({
    map: haloTex, color: '#e6f8ff', size: 0.13, transparent: true, opacity: 0,
    depthWrite: false, blending: THREE.AdditiveBlending
  });
  const hoverSparks = new THREE.Points(hg, hoverSparksMat);
  hoverSparks.renderOrder = 70;
  labGroup.add(hoverSparks);

  return { labGroup, slabTotalH, contacts, stations, hoverSparks, hoverSparksMat, hPos, hSeed, mirrors, slabU };
}

export function startVessels(canvas, opts = {}) {
  let renderer;
  try { renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'low-power' }); } catch (e) { return null; }
  if (!renderer.getContext()) return null;

  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  let dpr = Math.min(devicePixelRatio || 1, 2);
  let emblemDpr = Math.min(devicePixelRatio || 1, 2.5);
  renderer.setPixelRatio(dpr);
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.24;
  renderer.setClearColor(0x000000, 0);
  renderer.autoClear = false;
  // The Art Lab flask draws on a canvas of its own, at the screen's full rate while it moves; the shelf keeps its calm
  // 30 ms beat. Without a second context the flask shares the shelf's canvas and its beat.
  let emblemRenderer = renderer, emblemShown = false;
  const emblemCanvas = document.getElementById('emblem-stage');
  if (emblemCanvas) try {
    emblemRenderer = new THREE.WebGLRenderer({ canvas: emblemCanvas, antialias: true, alpha: true, powerPreference: 'low-power' });
    emblemRenderer.setPixelRatio(emblemDpr);
    emblemRenderer.outputColorSpace = THREE.SRGBColorSpace;
    emblemRenderer.toneMapping = THREE.ACESFilmicToneMapping;
    emblemRenderer.toneMappingExposure = 1.24;
    emblemRenderer.setClearColor(0x000000, 0);
    emblemRenderer.autoClear = false;
  } catch (e) { emblemRenderer = renderer; }
  const fitRenderers = () => {
    renderer.setPixelRatio(dpr); renderer.setSize(innerWidth, innerHeight, false);
    if (emblemRenderer !== renderer) { emblemRenderer.setPixelRatio(emblemDpr); emblemRenderer.setSize(innerWidth, innerHeight, false); }
  };

  const scissorCam = new THREE.PerspectiveCamera(22, 1, 0.1, 60);
  const labCam = new THREE.PerspectiveCamera(26, 1, 0.1, 80);
  const camVec = new THREE.Vector3();
  const raycaster = new THREE.Raycaster();
  const vessels = {}, props = {}, loader = new GLTFLoader();

  function want(name) {
    if (name in vessels) return vessels[name];
    vessels[name] = null;
    const build = geo => { vessels[name] = makeVessel(name, geo); needs = true; tick(); };
    if (!VESSELS[name] || !VESSELS[name].glb) { build(null); return vessels[name]; }
    loader.load(`vessels/${VESSELS[name].glb}.glb`, g => {
      let geo = null;
      g.scene.traverse(o => { if (!geo && o.isMesh) geo = o.geometry; });
      if (geo) {
        geo.computeBoundingBox();
        const b = geo.boundingBox, s = 2 / (b.max.y - b.min.y);
        geo.translate(0, -(b.max.y + b.min.y) / 2, 0);
        geo.scale(s, s, s);
        if (VESSELS[name].turn) geo.rotateY(VESSELS[name].turn);
        const p = geo.attributes.position;
        let minX = Infinity, maxX = -Infinity, minZ = Infinity, maxZ = -Infinity, found = false;
        for (let i = 0; i < p.count; i++) {
          if (p.getY(i) < -0.75) {
            const x = p.getX(i), z = p.getZ(i);
            if (x < minX) minX = x; if (x > maxX) maxX = x;
            if (z < minZ) minZ = z; if (z > maxZ) maxZ = z;
            found = true;
          }
        }
        if (found) geo.translate(-(minX + maxX) / 2, 0, -(minZ + maxZ) / 2);
        geo.computeVertexNormals();
      }
      build(geo);
    }, undefined, () => build(null));
    return null;
  }

  function wantProp(name) {
    if (name in props) return props[name];
    props[name] = null;
    loader.load(`props/${name}.glb`, g => {
      const root = g.scene;
      const box = new THREE.Box3().setFromObject(root);
      const sz = box.getSize(new THREE.Vector3());
      const ctr = box.getCenter(new THREE.Vector3());
      const s = 1.0 / Math.max(0.01, sz.y);
      root.scale.setScalar(s);
      root.position.set(-ctr.x * s, -box.min.y * s, -ctr.z * s);
      root.traverse(o => {
        if (o.isMesh && o.material) {
          o.renderOrder = 10;
          for (const m of [].concat(o.material)) {
            if ('envMapIntensity' in m) m.envMapIntensity = 2.4;
            if ('roughness' in m) m.roughness = Math.min(m.roughness ?? 0.45, 0.42);
            if (m.color) m.color.setRGB(1.38, 1.42, 1.50);
          }
        }
      });
      const holder = new THREE.Group();
      holder.userData.aspect = sz.x / Math.max(0.01, sz.y);
      holder.userData.footRadius = Math.min(0.85, Math.max(0.28, Math.max(sz.x, sz.z) * s * 0.42));
      holder.add(root);
      props[name] = holder;
      needs = true;
      tick();
    });
    return null;
  }

  const scissorScene = new THREE.Scene();
  scissorScene.add(new THREE.AmbientLight('#b8b0d8', 0.9));
  const sDir = new THREE.DirectionalLight('#f4e2bd', 1.6); sDir.position.set(2, 5, 4); scissorScene.add(sDir);

  const labScene = new THREE.Scene();
  const pm = new THREE.PMREMGenerator(renderer);
  labScene.environment = pm.fromScene(envRoomScene(), 0.03).texture;
  pm.dispose();
  labScene.add(new THREE.AmbientLight('#9cb4d8', 1.15));
  // the lights and the room's reflections turn with the camera, so a turn reads as the étagère turning in its light
  const lightRig = new THREE.Group();
  const keyLight = new THREE.DirectionalLight('#eef5ff', 1.9); keyLight.position.set(-2, 6, 8); lightRig.add(keyLight);
  const frontFill = new THREE.DirectionalLight('#cfe4ff', 1.45); frontFill.position.set(0, 2.5, 10); lightRig.add(frontFill);
  const cyanRim = new THREE.DirectionalLight('#7ce4ff', 1.5); cyanRim.position.set(0, 4, -7); lightRig.add(cyanRim);
  const rightFill = new THREE.DirectionalLight('#b8dcff', 1.2); rightFill.position.set(7, 3, 5); lightRig.add(rightFill);
  labScene.add(lightRig);
  const lab = buildTemperedShelves();
  labScene.add(lab.labGroup);
  labScene.traverse(o => { if (o.isLight) o.layers.enableAll(); });
  const mirrorAim = new THREE.Vector3();
  const MIRROR_BIAS = new THREE.Matrix4().set(0.5, 0, 0, 0.5, 0, 0.5, 0, 0.5, 0, 0, 0.5, 0.5, 0, 0, 0, 1);

  // The emblem: the icon flask with ART LAB inside as a few thousand grains spread over the Meshy letters. Carried by
  // the neck the words melt into grains that slosh round the bulb, and hung still they gather back into the words; a
  // click breaks the glass and the grains fly up into the title over the étagère, which a drag turns, and a click on
  // the title mends the flask. The pointer parts the grains wherever they are.
  const emblemScene = new THREE.Scene();
  emblemScene.environment = emblemRenderer === renderer ? labScene.environment : new THREE.PMREMGenerator(emblemRenderer).fromScene(envRoomScene(), 0.03).texture;
  emblemScene.add(new THREE.AmbientLight('#b8c4e0', 0.5));
  const emblemKey = new THREE.DirectionalLight('#fff1d6', 2.4); emblemKey.position.set(-2, 3, 5); emblemScene.add(emblemKey);
  const emblemRim = new THREE.DirectionalLight('#9fd8ff', 1.4); emblemRim.position.set(3, 1, -4); emblemScene.add(emblemRim);
  const emblemCam = new THREE.PerspectiveCamera(22, 1, 0.1, 80);
  const IN_CAP = 0.28, TEXT_CAP = 0.42, TEXT_Y = -0.2, GRAIN_ROOM = 0.6;
  const NECK = new THREE.Vector3(0, 0.92, 0), DOWN = new THREE.Vector3(0, -7, 0), Y_AXIS = new THREE.Vector3(0, 1, 0);
  const grainU = {
    uSize: { value: 4 }, uTime: { value: 0 }, uFar: { value: 6 }, uLightMode: { value: 0 },
    uGold: { value: new THREE.Color(VESSELS.emblem.color) }, uPale: { value: new THREE.Color(VESSELS.emblem.color).lerp(new THREE.Color('#ffffff'), 0.45) }
  };
  const emblemAim = { x: 0, y: 0, active: false };
  const emblemCur = { x: 0, y: 0, px: 0, py: 0, has: false };
  let emblem = null;
  loader.load('props/artlab-letters.glb', g => {
    const flask = makeVessel('emblem', null), ud = flask.userData;
    ud.liquid.visible = false; ud.stars.visible = false;
    const glyphs = [...'ARTLAB'].map(ch => g.scene.getObjectByName(ch).geometry);
    const widths = glyphs.map(geo => { geo.computeBoundingBox(); return geo.boundingBox.max.x - geo.boundingBox.min.x; });
    // glyph widths laid out in a row centred on x 0 (cap height, gap in caps): each glyph's centre
    const row = (ws, cap, gap) => {
      let x = -(ws.reduce((a, b) => a + b, 0) + gap * (ws.length - 1)) * cap / 2;
      return ws.map(w => { const c = x + w * cap / 2; x += (w + gap) * cap; return c; });
    };
    const inside = [...row(widths.slice(0, 3), IN_CAP, 0.08).map(x => [x, -0.09]), ...row(widths.slice(3), IN_CAP, 0.08).map(x => [x, -0.45])];
    const line = row([...widths.slice(0, 3), 0.5, ...widths.slice(3)], TEXT_CAP, 0.1);
    line.splice(3, 1);
    // hyper-high-res 16k particle cloud on desktop, 7.5k on mobile
    const count = innerWidth < 721 ? 7500 : 16000, { letterOf, at } = grainsOn(glyphs, count);
    const rest = new Float32Array(count * 3), text = new Float32Array(count * 3), pool = new Float32Array(count * 3), seed = new Float32Array(count * 3);
    for (let i = 0, i3 = 0; i < count; i++, i3 += 3) {
      const l = letterOf[i];
      rest.set([inside[l][0] + at[i3] * IN_CAP, inside[l][1] + at[i3 + 1] * IN_CAP, at[i3 + 2] * IN_CAP], i3);
      text.set([line[l] + at[i3] * TEXT_CAP, at[i3 + 1] * TEXT_CAP, at[i3 + 2] * TEXT_CAP], i3);
      let x, y, z;
      do { x = Math.random() * 2 - 1; y = Math.random() * 2 - 1; z = Math.random() * 2 - 1; } while (x * x + y * y + z * z > 1 || y > 0.15);
      pool.set([x * GRAIN_ROOM * 0.92, y * GRAIN_ROOM * 0.92, z * GRAIN_ROOM * 0.92], i3);
      seed.set([Math.random(), Math.random(), Math.random()], i3);
    }
    const pos = rest.slice(), speedAttr = new Float32Array(count), geo = new THREE.BufferGeometry();
    geo.setAttribute('position', new THREE.BufferAttribute(pos, 3).setUsage(THREE.DynamicDrawUsage));
    geo.setAttribute('seed', new THREE.BufferAttribute(seed, 3));
    geo.setAttribute('aSpeed', new THREE.BufferAttribute(speedAttr, 1).setUsage(THREE.DynamicDrawUsage));
    const grains = new THREE.Points(geo, new THREE.ShaderMaterial({ uniforms: grainU, vertexShader: GRAIN_VERT, fragmentShader: GRAIN_FRAG, transparent: true, depthWrite: false }));
    grains.renderOrder = 12; grains.frustumCulled = false;
    const pieces = shardsOf(ud.frontMeshes[0].geometry, 30, ud.backMeshes[0].material, ud.frontMeshes[0].material);
    const shards = new THREE.Group();
    shards.visible = false;
    shards.add(...pieces);
    const glow = new THREE.Sprite(new THREE.SpriteMaterial({ map: softDiscTexture([[0, 'rgba(255,255,255,0.42)'], [0.5, 'rgba(255,255,255,0.1)'], [1, 'rgba(255,255,255,0)']]), color: VESSELS.emblem.color, toneMapped: false, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }));
    glow.position.set(0, -0.1, -1.2); glow.scale.set(2.5, 2.5, 1); glow.renderOrder = 1;
    const root = new THREE.Group();
    root.add(glow, flask, shards, grains);
    emblemScene.add(root);
    emblem = { root, flask, shards, pieces, glow, grains, count, rest, text, pool, seed, pos, vel: new Float32Array(count * 3), speedAttr,
      state: 'whole', progress: 0, scale: 1, neck: NECK.clone(), neckVel: new THREE.Vector3(), turn: new THREE.Vector3(),
      settle: 1, stir: 0, stirAmt: 0, eye: new THREE.Vector3(0, -0.1, 0), drag: null, touched: -1e9, last: 0, down: new THREE.Vector3(0, -1, 0), ppu: 0,
      textHalf: line[5] + widths[5] * TEXT_CAP / 2 + 0.12, titleY: TEXT_Y, title: { yaw: 0, pitch: 0, vyaw: 0, vpitch: 0 } };
    if (grainU.uLightMode.value > 0.5) { glow.material.blending = THREE.NormalBlending; glow.material.opacity = 0.20; }
    lastLayoutKey = ''; needs = true; tick();
  });

  const s1 = new THREE.Vector3(), s2 = new THREE.Vector3(), s3 = new THREE.Vector3(), s4 = new THREE.Vector3(), s5 = new THREE.Vector3();
  const centre = new THREE.Vector3(), sq = new THREE.Quaternion(), sway = new THREE.Quaternion(), titleQ = new THREE.Quaternion(), titleTurn = new THREE.Euler();
  const smooth = x => x * x * (3 - 2 * x);

  // The flask hangs from its neck: the neck follows the pointer while carried, glides home after a quiet while and
  // otherwise stays where it was left; gravity and the neck's own pull swing the body round it.
  // Carried, the neck reaches half way to the hand in about 45 ms (it took 105); the stiffer pull's swing is scaled
  // back by the square root of the stiffness ratio so a quick move does not fling it harder.
  const CARRY_K = 1500, CARRY_SWING = 0.3 * Math.sqrt(260 / CARRY_K);
  function stepFlask(dt, t, now) {
    const e = emblem, f = e.flask, carried = !!e.drag;
    const home = !carried && now - e.touched > 3000;
    sway.setFromAxisAngle(Y_AXIS, reduced ? 0 : Math.sin(t * 0.23) * 0.38);
    if (reduced) {
      e.neck.copy(carried ? e.drag.neck : home ? NECK : e.neck);
      f.quaternion.copy(sway);
      f.position.copy(NECK).applyQuaternion(f.quaternion).negate().add(e.neck);
      return false;
    }
    // hung still for a moment, the grains gather back into the two words
    const still = !carried && now - e.touched > 1400 && e.turn.lengthSq() < 0.3;
    e.settle += ((still ? 1 : 0) - e.settle) * (1 - Math.exp(-(still ? 1.6 : 14) * dt));
    const steps = Math.max(1, Math.ceil(dt / 0.006)), h = dt / steps;
    for (let i = 0; i < steps; i++) {
      const target = carried ? e.drag.neck : home ? NECK : null, k = carried ? CARRY_K : 9;
      const acc = s1.copy(e.neckVel).multiplyScalar(target ? -2 * Math.sqrt(k) : -4);
      if (target) acc.addScaledVector(s2.copy(target).sub(e.neck), k);
      e.neckVel.addScaledVector(acc, h);
      e.neck.addScaledVector(e.neckVel, h);
      const arm = s2.copy(BULB).sub(NECK).applyQuaternion(f.quaternion);
      // a fling only half shakes it, so a fast throw swings it hard but never over the top
      const swing = s3.crossVectors(arm, s4.copy(DOWN).addScaledVector(acc, carried ? -CARRY_SWING : -0.3)).divideScalar(arm.lengthSq());
      swing.y -= e.neckVel.x * 1.2; // carried sideways it turns a little and shows its depth
      swing.addScaledVector(rotationVector(sq.copy(f.quaternion).invert().premultiply(sway), s4), carried ? 0.6 : 2.4);
      e.turn.addScaledVector(swing, h).multiplyScalar(Math.exp(-1.6 * h)).clampLength(0, 6);
      turnBy(f.quaternion, e.turn, h);
      f.position.copy(NECK).applyQuaternion(f.quaternion).negate().add(e.neck);
    }
    // the faster the glass moves, the faster the melted grains swirl in it
    e.stirAmt += (Math.min(2, e.neckVel.length() * 0.6 + e.turn.length() * 0.3) - e.stirAmt) * (1 - Math.exp(-3 * dt));
    return carried || e.neckVel.lengthSq() > 1e-6 || e.turn.lengthSq() > 1e-5 || e.settle < 0.995;
  }

  // Each grain springs (critically damped, exact for any step) to where it belongs: its word while the flask hangs
  // still, its place in a level pool turning in the bulb while the flask moves, its letter of the title once broken.
  // Light grains arrive first and heavy ones after, and each leaves on its own beat when the glass breaks or mends.
  const rayOrigin = new THREE.Vector3(), rayDir = new THREE.Vector3(), segA = new THREE.Vector3(), segB = new THREE.Vector3();
  function screenToEmblem(sx, sy, out) {
    if (!emblem) return false;
    const ndcX = (sx / innerWidth) * 2 - 1, ndcY = -(sy / innerHeight) * 2 + 1;
    rayOrigin.setFromMatrixPosition(emblemCam.matrixWorld);
    rayDir.set(ndcX, ndcY, 0.5).unproject(emblemCam).sub(rayOrigin).normalize();
    if (Math.abs(rayDir.z) < 1e-5) return false;
    out.copy(rayOrigin).addScaledVector(rayDir, -rayOrigin.z / rayDir.z);
    emblem.root.worldToLocal(out);
    return true;
  }

  function stepGrains(dt, t) {
    const e = emblem, f = e.flask, { pos, vel, rest, text, pool, seed, speedAttr } = e, inFlask = e.state === 'whole' || e.state === 'mending';
    const flying = e.state === 'breaking' || e.state === 'mending' ? e.progress : 1;
    centre.copy(BULB).applyQuaternion(f.quaternion).add(f.position);
    titleQ.setFromEuler(titleTurn.set(e.title.pitch, e.title.yaw, 0, 'YXZ'));
    e.stir += dt * (0.3 + 2.2 * e.stirAmt);

    let sweepOn = false, ax = 0, ay = 0, bx = 0, by = 0, abx = 0, aby = 0, abLen2 = 0, svx = 0, svy = 0;
    let wakeStrength = 0, moveAmt = 0, minX = 0, maxX = 0, minY = 0, maxY = 0;
    const R = e.state === 'broken' ? 0.56 : 0.36;
    if (!reduced && emblemAim.active && !e.drag && screenToEmblem(emblemCur.px, emblemCur.py, segA) && screenToEmblem(emblemCur.x, emblemCur.y, segB)) {
      ax = segA.x; ay = segA.y; bx = segB.x; by = segB.y;
      abx = bx - ax; aby = by - ay; abLen2 = abx * abx + aby * aby;
      const dtSafe = Math.max(dt, 0.004);
      svx = THREE.MathUtils.clamp(abx / dtSafe, -12, 12);
      svy = THREE.MathUtils.clamp(aby / dtSafe, -12, 12);
      const spd = Math.hypot(svx, svy);
      moveAmt = Math.min(1, spd * 0.22);
      wakeStrength = 0.12 + 0.88 * moveAmt;
      minX = Math.min(ax, bx) - R; maxX = Math.max(ax, bx) + R;
      minY = Math.min(ay, by) - R; maxY = Math.max(ay, by) + R;
      sweepOn = true;
    }

    let moving = 0, cursorHit = false, w = 0, ex = 0;
    const spring = (j, target) => {
      const y = pos[j] - target, m = (vel[j] + w * y) * dt;
      pos[j] = target + (y + m) * ex;
      vel[j] = (vel[j] - w * m) * ex;
    };
    for (let i = 0, i3 = 0; i < e.count; i++, i3 += 3) {
      const form = inFlask ? smooth(THREE.MathUtils.clamp(e.settle * 1.6 - seed[i3 + 2] * 0.6, 0, 1)) : 1;
      if (inFlask) {
        s1.fromArray(rest, i3).applyQuaternion(f.quaternion).add(f.position);
        if (form < 1) {
          const turn = e.stir * (0.6 + 0.8 * seed[i3 + 2]), c = Math.cos(turn), s = Math.sin(turn), px = pool[i3], pz = pool[i3 + 2];
          s2.set(px * c - pz * s, pool[i3 + 1] + Math.sin(turn * 1.7 + seed[i3] * 9) * 0.06 * e.stirAmt, px * s + pz * c).add(centre);
          s1.lerp(s2, 1 - form);
        }
      } else {
        s1.fromArray(text, i3).applyQuaternion(titleQ);
        s1.y += e.titleY;
      }

      const px = pos[i3], py = pos[i3 + 1];
      if (sweepOn && px >= minX && px <= maxX && py >= minY && py <= maxY) {
        const uSeg = abLen2 > 1e-8 ? THREE.MathUtils.clamp(((px - ax) * abx + (py - ay) * aby) / abLen2, 0, 1) : 0;
        const cx = ax + abx * uSeg, cy = ay + aby * uSeg;
        const dx = px - cx, dy = py - cy, d = Math.hypot(dx, dy);
        if (d < R) {
          cursorHit = true;
          const u = 1 - d / R;
          const fall = u * u * u * (u * (u * 6 - 15) + 10);
          const nx = d > 1e-4 ? dx / d : 0, ny = d > 1e-4 ? dy / d : 1;
          const push = fall * wakeStrength * 14.0 * dt;
          const adv = fall * moveAmt * 4.8 * dt;
          const zWave = (seed[i3 + 1] - 0.5) * 1.8 + Math.sin(seed[i3 + 2] * 6.283 + t * 2.2) * 0.45;
          vel[i3]     += nx * push + (-ny) * push * 0.36 + svx * adv;
          vel[i3 + 1] += ny * push +   nx  * push * 0.36 + svy * adv;
          vel[i3 + 2] += zWave * push * 0.65;
        }
      }

      const go = smooth(THREE.MathUtils.clamp((flying - seed[i3 + 2] * 0.35) / 0.4, 0, 1));
      w = (4.8 + 7.2 * (1 - seed[i3])) * (0.14 + 0.86 * go);
      ex = reduced ? 0 : Math.exp(-w * dt);
      spring(i3, s1.x); spring(i3 + 1, s1.y); spring(i3 + 2, s1.z);
      if (form < 1) { // the melted grains stay inside the glass
        const dx = pos[i3] - centre.x, dy = pos[i3 + 1] - centre.y, dz = pos[i3 + 2] - centre.z, r = Math.hypot(dx, dy, dz);
        if (r > GRAIN_ROOM) {
          const out = (vel[i3] * dx + vel[i3 + 1] * dy + vel[i3 + 2] * dz) / r, n = GRAIN_ROOM / r, back = out > 0 ? 1.4 * out / r : 0;
          pos[i3] = centre.x + dx * n; pos[i3 + 1] = centre.y + dy * n; pos[i3 + 2] = centre.z + dz * n;
          vel[i3] -= dx * back; vel[i3 + 1] -= dy * back; vel[i3 + 2] -= dz * back;
        }
      }
      const v2 = vel[i3] * vel[i3] + vel[i3 + 1] * vel[i3 + 1] + vel[i3 + 2] * vel[i3 + 2];
      speedAttr[i] = v2 > 1e-5 ? Math.min(1, Math.sqrt(v2) * 0.38) : 0;
      moving = Math.max(moving, v2);
    }
    const dirty = moving > 1e-6 || cursorHit;
    if (dirty || e.dirtyOnce) {
      e.grains.geometry.attributes.position.needsUpdate = true;
      e.grains.geometry.attributes.aSpeed.needsUpdate = true;
      e.dirtyOnce = dirty;
    }
    return moving > 1e-6;
  }

  // A click breaks the glass into pieces that fly and fade while the grains burst out and gather into the title; a
  // click on the title brings the pieces back into a whole flask at home and the grains into the words inside it.
  function toggleEmblem() {
    const e = emblem, f = e.flask;
    if (e.state === 'whole') {
      e.state = 'breaking';
      e.shards.position.copy(f.position);
      e.shards.quaternion.copy(f.quaternion);
      e.down.set(0, -1, 0).applyQuaternion(sq.copy(f.quaternion).invert());
      f.visible = false;
      centre.copy(BULB).applyQuaternion(f.quaternion).add(f.position);
      for (let i3 = 0; i3 < e.pos.length; i3 += 3) {
        s1.fromArray(e.pos, i3).sub(centre).normalize().multiplyScalar(1 + 1.6 * e.seed[i3 + 1]);
        e.vel[i3] += s1.x; e.vel[i3 + 1] += s1.y + 0.8; e.vel[i3 + 2] += s1.z;
      }
      Object.assign(e.title, { yaw: 0, pitch: 0, vyaw: 0, vpitch: 0 });
    } else if (e.state === 'broken') {
      e.state = 'mending';
      e.neck.copy(NECK); e.neckVel.set(0, 0, 0); e.turn.set(0, 0, 0); e.settle = 1;
      f.quaternion.identity(); f.position.set(0, 0, 0);
      e.shards.position.set(0, 0, 0); e.shards.quaternion.identity(); e.down.set(0, -1, 0);
    } else return;
    e.progress = 0;
    e.shards.visible = true;
    needs = true; tick();
  }

  function stepBreak(dt) {
    const e = emblem, breaking = e.state === 'breaking';
    if (e.state === 'broken') return stepTitle(dt);
    e.progress = reduced ? 1 : Math.min(1, e.progress + dt / (breaking ? 1.25 : 0.9));
    const flown = breaking ? e.progress : 1 - e.progress, out = 1 - (1 - flown) ** 3;
    for (const p of e.pieces) {
      const u = p.userData;
      p.position.copy(u.home).addScaledVector(u.dir, u.speed * out).addScaledVector(e.down, 0.9 * flown * flown);
      p.quaternion.setFromAxisAngle(u.axis, u.spin * out);
      p.scale.setScalar(Math.max(0.001, 1 - smooth(THREE.MathUtils.clamp((flown - 0.45) / 0.55, 0, 1))));
    }
    if (e.progress < 1) return true;
    e.shards.visible = false;
    if (breaking) e.state = 'broken';
    else { e.state = 'whole'; e.flask.visible = true; e.touched = -1e9; } // mended, it hangs still with the words inside
    return true;
  }

  // Let go, the title coasts on the turn it was given, then a spring just under critical brings its nearest face home.
  function stepTitle(dt) {
    const tl = emblem.title;
    if (emblem.drag) return true;
    let busy = false;
    for (const [angle, speed] of [['yaw', 'vyaw'], ['pitch', 'vpitch']]) {
      const home = Math.round(tl[angle] / TURN) * TURN;
      if (Math.abs(tl[speed]) > 2) tl[speed] *= Math.exp(-1.4 * dt);
      else tl[speed] += (-22 * (tl[angle] - home) - 8.4 * tl[speed]) * dt;
      tl[angle] += tl[speed] * dt;
      busy ||= Math.abs(tl[speed]) > 1e-3 || Math.abs(tl[angle] - home) > 1e-3;
    }
    return busy;
  }

  // A drag on the title turns it under the pointer; the speed it had at the release keeps it turning.
  function turnTitle(carry, x, y) {
    const tl = emblem.title, time = performance.now(), dt = Math.max(0.008, (time - carry.t) / 1000);
    const yaw = (x - carry.lx) * 0.012, pitch = (y - carry.ly) * 0.012;
    tl.yaw += yaw; tl.pitch += pitch;
    tl.vyaw = tl.vyaw * 0.6 + 0.4 * yaw / dt; tl.vpitch = tl.vpitch * 0.6 + 0.4 * pitch / dt;
    carry.lx = x; carry.ly = y; carry.t = time;
  }

  // Draws the emblem over the whole canvas, its middle on the hero picture's box; the flat picture stays the fallback.
  function drawEmblem(t, now) {
    const hs = document.querySelector('.hello .hero-svg');
    if (!emblem || !hs) return hideEmblem();
    hs.parentElement.classList.add('is-3d');
    const r = hs.getBoundingClientRect(), e = emblem;
    if (r.width < 8 || r.bottom < -innerHeight || r.top > 2 * innerHeight) return hideEmblem();
    const dt = Math.min(0.05, Math.max(0.001, (now - e.last) / 1000));
    e.last = now;
    const goal = sizeOf('artlab');
    e.scale += (goal - e.scale) * (reduced ? 1 : 1 - Math.exp(-12 * dt));
    e.root.scale.setScalar(e.scale);
    e.root.updateMatrixWorld();
    const E = Math.max(1.12, 0.78 * r.height / r.width), tan = Math.tan(THREE.MathUtils.degToRad(11));
    e.ppu = r.height / (2 * E) * e.scale;
    // the title sits in the free band between the header and the tops of the vessels, measured while the étagère faces front
    if (slotsTop === Infinity) e.titleY = TEXT_Y;
    else if (Math.abs(fwd.z) > 0.95) e.titleY = (r.top + r.height / 2 - (barBottom + slotsTop) / 2) / e.ppu;
    let busy = Math.abs(goal - e.scale) > 0.001;
    busy = (e.state === 'whole' ? stepFlask(dt, t, now) : stepBreak(dt)) || busy;

    // Position the camera before unprojecting the damped cursor onto the text plane
    const glowAt = e.state === 'whole' || e.state === 'mending' ? s5.set(0, -0.1, 0).applyQuaternion(e.flask.quaternion).add(e.flask.position) : s5.set(0, e.titleY, 0);
    e.eye.lerp(s4.set(glowAt.x, glowAt.y, 0), reduced ? 1 : 1 - Math.exp(-(e.state === 'whole' ? 14 : 4) * dt));
    e.glow.position.lerp(glowAt.setZ(-1.2), reduced ? 1 : 1 - Math.exp(-30 * dt));
    const perUnit = r.height / (2 * E), eyeX = e.eye.x * e.scale, eyeY = e.eye.y * e.scale;
    emblemCam.fov = 2 * THREE.MathUtils.radToDeg(Math.atan(tan * innerHeight / r.height));
    emblemCam.aspect = innerWidth / innerHeight;
    emblemCam.setViewOffset(innerWidth, innerHeight, innerWidth / 2 - (r.left + r.width / 2) - eyeX * perUnit, innerHeight / 2 - (r.top + r.height / 2) + eyeY * perUnit, innerWidth, innerHeight);
    emblemCam.position.set(eyeX, eyeY, E / tan);
    emblemCam.lookAt(eyeX, eyeY, 0);
    emblemCam.updateProjectionMatrix();
    emblemCam.updateMatrixWorld();

    if (emblemAim.active) {
      if (!emblemCur.has) { emblemCur.x = emblemAim.x; emblemCur.y = emblemAim.y; emblemCur.px = emblemAim.x; emblemCur.py = emblemAim.y; emblemCur.has = true; }
      else {
        emblemCur.px = emblemCur.x; emblemCur.py = emblemCur.y;
        const follow = reduced ? 1 : 1 - Math.exp(-32 * dt);
        emblemCur.x += (emblemAim.x - emblemCur.x) * follow;
        emblemCur.y += (emblemAim.y - emblemCur.y) * follow;
      }
      if (Math.hypot(emblemCur.x - emblemCur.px, emblemCur.y - emblemCur.py) > 0.25) busy = true;
    } else {
      emblemCur.has = false;
    }

    busy = stepGrains(dt, t) || busy;
    grainU.uTime.value = reduced ? 0 : t;
    grainU.uFar.value = E / tan;
    const dprActive = emblemRenderer === renderer ? dpr : emblemDpr;
    grainU.uSize.value = Math.max(2.6, 0.026 * e.ppu) * dprActive;
    for (const gm of e.flask.userData.glassMats) { gm.uniforms.uHover.value = 0.4; gm.uniforms.uTime.value = t; }
    emblemRenderer.setScissorTest(false);
    emblemRenderer.setViewport(0, 0, innerWidth, innerHeight);
    if (emblemRenderer === renderer) renderer.clearDepth(); else emblemRenderer.clear();
    emblemRenderer.render(emblemScene, emblemCam);
    emblemShown = true;
    return busy;
  }
  // off the home its own canvas would keep the last flask on screen
  function hideEmblem() {
    if (emblemShown && emblemRenderer !== renderer) emblemRenderer.clear();
    emblemShown = false;
    return false;
  }

  // Is this screen point on the flask (or on the words, once broken)?
  const hitPoint = new THREE.Vector3();
  function overEmblem(x, y) {
    const e = emblem;
    if (!e || calm || !e.ppu || !document.querySelector('.hello.is-3d')) return false;
    const whole = e.state === 'whole';
    if (whole) hitPoint.set(0, -0.2, 0).applyQuaternion(e.flask.quaternion).add(e.flask.position);
    else hitPoint.set(0, e.titleY, 0);
    e.root.localToWorld(hitPoint).project(emblemCam);
    const dx = (hitPoint.x + 1) / 2 * innerWidth - x, dy = (1 - hitPoint.y) / 2 * innerHeight - y;
    return whole ? Math.hypot(dx, dy) < 0.95 * e.ppu : Math.abs(dx) < e.textHalf * e.ppu && Math.abs(dy) < 0.4 * e.ppu;
  }

  // Mirrors labCam in each shelf's top face and renders that tier into the shelf's texture.
  function renderShelfMirrors(items) {
    const w = Math.max(2, Math.round(innerWidth * dpr * 0.5)), h = Math.max(2, Math.round(innerHeight * dpr * 0.5));
    lab.mirrors.forEach((m, tier) => {
      const y = UNIT.ys[tier], cam = m.camera;
      if (m.target.width !== w || m.target.height !== h) m.target.setSize(w, h);
      cam.fov = labCam.fov * 1.15; cam.aspect = labCam.aspect; cam.near = labCam.near; cam.far = labCam.far;
      cam.updateProjectionMatrix();
      cam.position.set(labCam.position.x, 2 * y - labCam.position.y, labCam.position.z);
      cam.up.set(0, -1, 0);
      cam.lookAt(mirrorAim.set(lookAt.x, 2 * y - lookAt.y, lookAt.z));
      cam.updateMatrixWorld();
      cam.layers.set(1 + tier);
      m.matrix.multiplyMatrices(MIRROR_BIAS, cam.projectionMatrix).multiply(cam.matrixWorldInverse);
      const onTier = items.filter(it => it.tier === tier);
      for (const it of onTier) it.ud.liqU.uCam.value.copy(it.ud.liquid.worldToLocal(camVec.copy(cam.position)));
      renderer.setRenderTarget(m.target);
      renderer.clear();
      renderer.render(labScene, cam);
      for (const it of onTier) it.ud.liqU.uCam.value.copy(it.ud.liquid.worldToLocal(camVec.copy(labCam.position)));
    });
    renderer.setRenderTarget(null);
  }

  // needs: draw the shelf now; soon: on its next beat (a pointer move only tilts it a little)
  let needs = true, soon = false, raf = 0, last = 0, prevTime = performance.now(), emblemBusy = true, emblemLast = 0, shelfBusy = false, lastActivity = performance.now();
  let held = false, game = false, calm = false, mx = 0, my = 0;
  let domHover = '', rayHover = '', lastLayoutKey = '';
  const K = Math.tan(THREE.MathUtils.degToRad(11)), BASE = 0.94, TOP = 0.96;
  const t0 = performance.now();
  const labActiveVessels = [];
  const standPose = new THREE.Matrix4(), standTurn = new THREE.Euler();
  // each flask's size comes from its slider on the home (app.js keeps them), 1 while the home is not shown
  const sizeOf = key => +(document.getElementById('size-' + key)?.value || 1), ZERO = new THREE.Vector3();
  // one click picks a vessel, a second click opens its area; a drag carries it
  let carried = null, dropOn = '';
  // critically damped spring, exact for any step
  function springTo(p, v, target, w, dt) {
    const ex = Math.exp(-w * dt);
    for (const a of ['x', 'y', 'z']) { const y = p[a] - target[a], m = (v[a] + w * y) * dt; p[a] = target[a] + (y + m) * ex; v[a] = (v[a] - w * m) * ex; }
  }

  // The camera turns around the étagère, all the way round: a drag turns it, a flick lets it coast, and after a quiet
  // while it comes back to the front. The size slider moves the camera nearer or farther.
  const orbit = { yaw: 0, target: 0, pitch: 0.2, dist: 22, drag: null, lastTouch: -1e9, vel: 0, zoom: 1 };
  const TURN = Math.PI * 2;
  const lookAt = new THREE.Vector3(0, 0.55, 0), fwd = new THREE.Vector3(), corner = new THREE.Vector3();
  let slotsTop = Infinity, barBottom = 58; // the highest vessel top and the header's foot on screen, for the title's place

  function toScreen(v) {
    v.project(labCam);
    return [(v.x + 1) * 0.5 * innerWidth, (1 - v.y) * 0.5 * innerHeight];
  }

  function clearInlineLayout() {
    document.documentElement.classList.remove('turned');
    if (!lastLayoutKey) return;
    lastLayoutKey = '';
    for (const s of document.querySelectorAll('.slot[data-area]')) s.style.cssText = '';
    const hel = document.querySelector('.hello'); if (hel) hel.style.cssText = '';
    const hs = document.querySelector('.hero-svg'); if (hs) hs.style.cssText = '';
  }

  // Fits the étagère below the emblem once per window size, then puts the camera on its orbit.
  function placeLabCamera(yaw, pitch) {
    const layoutKey = `${innerWidth}x${innerHeight}`;
    if (layoutKey !== lastLayoutKey) {
      lastLayoutKey = layoutKey;
      const tanHalf = Math.tan(THREE.MathUtils.degToRad(labCam.fov / 2)), aspect = innerWidth / innerHeight;
      orbit.dist = Math.max(7.2 / 2 / tanHalf / 0.69, (UNIT.w + 0.8) / 2 / (tanHalf * aspect) / 0.94);
      labCam.setViewOffset(innerWidth, innerHeight, 0, -0.08 * innerHeight, innerWidth, innerHeight);
      const hel = document.querySelector('.hello');
      const hs = document.querySelector('.hero-svg');
      if (hel && hs) {
        const barH = document.querySelector('.top')?.getBoundingClientRect().height || 58;
        barBottom = barH;
        hel.style.top = `${Math.max(barH + 4, Math.round(innerHeight * 0.062))}px`;
        // the 3D emblem is drawn larger: it reaches down between the top shelf's middle vessels
        hs.style.width = `${Math.round(emblem ? Math.min(innerWidth * 0.18, innerHeight * 0.29) : Math.min(innerWidth * 0.16, innerHeight * 0.165))}px`;
      }
    }
    labCam.position.set(Math.sin(yaw) * Math.cos(pitch), Math.sin(pitch), Math.cos(yaw) * Math.cos(pitch)).multiplyScalar(orbit.dist / orbit.zoom * (1 + 0.32 * Math.abs(Math.sin(yaw)))).add(lookAt); // backs off as the near end swings closer
    labCam.lookAt(lookAt);
    labCam.updateMatrixWorld();
    lightRig.rotation.y = yaw;
    labScene.environmentRotation.y = yaw;
    fwd.set(labCam.position.x - lookAt.x, 0, labCam.position.z - lookAt.z).normalize();
    // seen from the side the links would overlap: they rest and a click picks the vessel under the pointer
    const turned = Math.abs(fwd.z) < 0.8;
    if (turned !== document.documentElement.classList.contains('turned')) document.documentElement.classList.toggle('turned', turned);
  }

  // The link over a vessel covers it at rest and reaches down to the shelf's front edge, where its name sits.
  function placeSlot(slot, x, shelfY, halfW, height) {
    let left = Infinity, right = -Infinity, top = Infinity;
    for (const sx of [-halfW, halfW]) for (const sz of [-halfW, halfW]) for (const sy of [0, height]) {
      const [px, py] = toScreen(corner.set(x + sx, shelfY + sy, sz));
      left = Math.min(left, px); right = Math.max(right, px); top = Math.min(top, py);
    }
    slotsTop = Math.min(slotsTop, top);
    const [, bottom] = toScreen(corner.set(x, shelfY - lab.slabTotalH, (fwd.z < 0 ? -1 : 1) * UNIT.d / 2)); // the edge facing the viewer
    const h = Math.max(40, bottom - top);
    slot.style.cssText = `left:${left.toFixed(1)}px;top:${top.toFixed(1)}px;width:${(right - left).toFixed(1)}px;height:${h.toFixed(1)}px`;
    return h;
  }

  function frame(now) {
    raf = 0;
    const dt = Math.min(0.06, Math.max(0.001, (now - prevTime) / 1000));
    prevTime = now;
    let animatingHover = false;
    const t = reduced || calm ? 20 : (now - t0) / 1000, forced = needs, shared = emblemRenderer === renderer;
    // on its own canvas the flask no longer keeps the shelf drawing: the shelf draws for itself, a pointer move or a change;
    // when idle past 4 s, slow down to 8 Hz (~125 ms) to spare GPU frames for the stream
    const idle = !shelfBusy && !carried && !orbit.drag && !domHover && !rayHover && !dropOn &&
      !(emblem && (emblem.drag || emblem.state !== 'whole' || now - emblem.touched < 6000)) &&
      (now - lastActivity > 4000);
    const pace = idle ? 125 : 30;
    const drew = needs || (now - last >= pace && (shared || running() || soon || shelfBusy));

    if (drew) {
      last = now; needs = false; soon = false;
      const curDpr = Math.min(devicePixelRatio || 1, 2);
      if (curDpr !== dpr || renderer.domElement.width !== Math.round(innerWidth * curDpr) || renderer.domElement.height !== Math.round(innerHeight * curDpr)) {
        dpr = curDpr;
        fitRenderers();
      }
      const px = calm ? 0 : mx, py = calm ? 0 : my;

      const desktopLab = !calm && matchMedia('(min-width: 721px)').matches;
      const benchEl = desktopLab ? document.querySelector('.bench') : null;
      const slots = benchEl ? Array.from(benchEl.querySelectorAll('.slot[data-area]')) : [];

      if (benchEl && slots.length === 9) {
        for (const v of Object.values(vessels)) if (v && v.parent === scissorScene) scissorScene.remove(v);

        if (!orbit.drag && Math.abs(orbit.vel) > 0.02 && !reduced) {
          orbit.target += orbit.vel * dt;
          orbit.vel *= Math.exp(-2.6 * dt);
          orbit.lastTouch = now;
        } else if (!orbit.drag && now - orbit.lastTouch > 8000) {
          const front = Math.round(orbit.target / TURN) * TURN;
          orbit.target += (front - orbit.target) * (reduced ? 1 : Math.min(1, dt * 1.4));
        }
        orbit.yaw += (orbit.target - orbit.yaw) * (reduced ? 1 : 1 - Math.exp(-7 * dt));
        const zoomGoal = +(document.getElementById('shelf-size')?.value || 1);
        orbit.zoom += (zoomGoal - orbit.zoom) * (reduced ? 1 : 1 - Math.exp(-8 * dt));
        if (Math.abs(orbit.target - orbit.yaw) > 0.001 || Math.abs(orbit.vel) > 0.02 || Math.abs(orbit.target - Math.round(orbit.target / TURN) * TURN) > 0.001 ||
          Math.abs(zoomGoal - orbit.zoom) > 0.001) animatingHover = true;
        placeLabCamera(orbit.yaw + (reduced ? 0 : Math.sin(t * 0.11) * 0.05) + px * 0.10, orbit.pitch - py * 0.05);
        const shelfCounts = [0, 0, 0];
        for (const ps of SHELF_PROPS) {
          const p = wantProp(ps.name);
          if (!p) continue;
          if (p.parent !== labScene) { labScene.add(p); p.traverse(o => o.layers.enable(1 + ps.tier)); }
          const aspect = Math.max(0.4, p.userData.aspect || 0.5);
          const pScale = Math.min(UNIT.clear * 0.82, (ps.w * 0.8) / aspect);
          p.scale.setScalar(pScale);
          p.position.set(ps.x, UNIT.ys[ps.tier], 0);
          p.rotation.y = ps.yaw;
          const c = lab.contacts[ps.tier];
          const idx = shelfCounts[ps.tier]++;
          c.uniforms.uSpots.value[idx].set(ps.x, 0);
          c.uniforms.uRads.value[idx] = (p.userData.footRadius || 0.45) * pScale;
          c.uniforms.uColors.value[idx].set(0.55, 0.82, 0.90);
          c.uniforms.uHover.value[idx] = 0;
        }
        const activeHover = domHover || rayHover;
        const anyHover = !!activeHover || !!dropOn;
        labActiveVessels.length = 0;
        slotsTop = Infinity;
        const items = [];
        let hoveredState = null;
        slots.forEach((slot, i) => {
          const vEl = slot.querySelector('.cw-vessel[data-vessel]');
          if (!vEl) return;
          const g = want(vEl.dataset.vessel);
          const sp = SHELF_SLOTS[i];
          const shelfY = UNIT.ys[sp.tier];
          const st = lab.stations[i];
          if (!g) return;
          if (g.parent !== labScene) { labScene.add(g); g.traverse(o => o.layers.enable(1 + sp.tier)); }
          labActiveVessels.push({ area: slot.dataset.area, g });
          const ud = g.userData;
          const isHov = slot.dataset.area === activeHover || slot.dataset.area === dropOn;
          const targetH = isHov ? 1 : 0;
          const targetD = anyHover && !isHov ? 1 : 0;
          const ease = reduced ? 1 : 1 - Math.exp(-9 * dt);
          ud.hoverAmt += (targetH - ud.hoverAmt) * ease;
          ud.dimAmt += (targetD - ud.dimAmt) * ease;
          if (Math.abs(targetH - ud.hoverAmt) > 0.004 || Math.abs(targetD - ud.dimAmt) > 0.004) animatingHover = true;
          if (isHov && !reduced) ud.spin += dt * 0.72;
          const h = ud.hoverAmt, d = ud.dimAmt;
          // carried, it follows the pointer and leans into the move; let go, it stays, then glides home after 3 s
          const carry = carried?.area === slot.dataset.area ? carried : null, goal = carry ? carry.off : now - ud.touched > 3000 ? ZERO : null;
          if (reduced) { if (goal) ud.off.copy(goal); ud.offVel.set(0, 0, 0); }
          else if (goal) springTo(ud.off, ud.offVel, goal, carry ? 16 : 3, dt);
          else ud.off.addScaledVector(ud.offVel.multiplyScalar(Math.exp(-4 * dt)), dt);
          ud.lean += (THREE.MathUtils.clamp(-ud.offVel.x * 0.12, -0.5, 0.5) - ud.lean) * ease;
          const sizeGoal = sizeOf(slot.dataset.area);
          ud.size += (sizeGoal - ud.size) * ease;
          if (carry || ud.offVel.lengthSq() > 1e-6 || ud.off.lengthSq() > 1e-6 || Math.abs(ud.lean) > 1e-3) animatingHover = true;
          if (Math.abs(sizeGoal - ud.size) > 0.002) animatingHover = true;
          const baseScale = Math.min(UNIT.clear * (slot.dataset.area === 'live' ? 0.27 : 0.36), (sp.w * 0.40) / Math.max(0.55, ud.w)) * ud.size;
          const curScale = baseScale * (1.0 + h * 0.10 - d * 0.04);
          g.rotation.set(h * 0.06, (reduced ? 0 : Math.sin(t * 0.24 + ud.phase) * 0.30) + ud.spin, ud.lean, 'ZXY');
          g.scale.setScalar(curScale);
          // hovered: lifted a little and drawn out over the shelf edge on the viewer's side, never off the shelf's end
          g.position.set(sp.x + ud.cx * curScale * 0.35, shelfY - ud.baseMinY * curScale + h * 0.10, fwd.z * (h * 0.7 - d * 0.1)).add(ud.off);
          if (ud.holder) { // the holder keeps the pose the vessel would have at home, without the carry and the lean
            g.updateMatrix();
            standPose.compose(s1.copy(g.position).sub(ud.off), sq.setFromEuler(standTurn.set(g.rotation.x, g.rotation.y, 0, 'ZXY')), g.scale);
            ud.holder.matrix.copy(g.matrix).invert().multiply(standPose);
          }
          const slotH = placeSlot(slot, sp.x + ud.off.x, shelfY + ud.off.y, Math.max(0.55, ud.w) * baseScale * 1.1, (1 - ud.baseMinY) * baseScale);
          const c = lab.contacts[sp.tier];
          const cidx = shelfCounts[sp.tier]++;
          c.uniforms.uSpots.value[cidx].set(sp.x, 0);
          c.uniforms.uRads.value[cidx] = ud.baseRadius * baseScale * Math.max(0, 1 - ud.off.length() * 2); // its glow on the glass fades as it is lifted off
          c.uniforms.uColors.value[cidx].copy(ud.tintVec);
          c.uniforms.uHover.value[cidx] = h;
          st.halo.position.copy(g.position).addScaledVector(fwd, -0.45);
          st.halo.position.y += curScale * 0.35;
          const haloSize = curScale * (2.3 + 0.85 * h);
          st.halo.scale.set(haloSize, haloSize, 1);
          st.haloMat.opacity = h * 0.36;
          st.haloMat.color.setRGB(0.60 + 0.40 * ud.tintVec.x, 0.65 + 0.35 * ud.tintVec.y, 0.70 + 0.30 * ud.tintVec.z);
          if (h > 0.04 && (!hoveredState || h > hoveredState.h)) {
            hoveredState = { x: g.position.x, y: g.position.y, z: g.position.z, scale: curScale, h, tintVec: ud.tintVec };
          }
          ud.liqU.uTime.value = t;
          ud.liqU.uHover.value = h;
          ud.starU.uTime.value = t;
          ud.starU.uPx.value = dpr * Math.min(2.4, Math.max(0.8, (slotH / 210) * (1 + h * 0.45)));
          ud.stars.rotation.y = t * 0.045;
          for (const gm of ud.glassMats) {
            gm.uniforms.uHover.value = h;
            gm.uniforms.uTime.value = t;
          }
          items.push({ g, ud, tier: sp.tier, far: g.position.distanceToSquared(labCam.position) });
        });

        for (let r = 0; r < 3; r++) lab.contacts[r].uniforms.uCount.value = shelfCounts[r];

        if (hoveredState) {
          lab.hoverSparksMat.opacity = hoveredState.h * 0.85;
          lab.hoverSparksMat.color.setRGB(
            0.60 + 0.40 * hoveredState.tintVec.x,
            0.65 + 0.35 * hoveredState.tintVec.y,
            0.70 + 0.30 * hoveredState.tintVec.z
          );
          for (let i = 0; i < lab.hSeed.length; i++) {
            const u = (lab.hSeed[i] + t * 0.34) % 1;
            const ang = lab.hSeed[i] * 24.0 + t * 1.1;
            const rad = (0.14 + 0.28 * u) * hoveredState.scale;
            lab.hPos[i * 3]     = hoveredState.x + Math.cos(ang) * rad;
            lab.hPos[i * 3 + 1] = hoveredState.y + (0.20 + u * 1.25) * hoveredState.scale;
            lab.hPos[i * 3 + 2] = hoveredState.z + Math.sin(ang) * rad;
          }
          lab.hoverSparks.geometry.attributes.position.needsUpdate = true;
        } else {
          lab.hoverSparksMat.opacity = 0;
        }

        items.sort((a, b) => b.far - a.far);
        items.forEach((it, idx) => {
          it.ud.setOrder(12 + idx * 6);
          it.g.updateMatrixWorld(true);
          it.ud.liqU.uCam.value.copy(it.ud.liquid.worldToLocal(camVec.copy(labCam.position)));
        });

        renderer.setScissorTest(false);
        renderShelfMirrors(items);
        renderer.setViewport(0, 0, innerWidth, innerHeight);
        renderer.clear();
        renderer.render(labScene, labCam);
      } else {
        slotsTop = Infinity;
        clearInlineLayout();
        for (const v of Object.values(vessels)) if (v && v.parent === labScene) labScene.remove(v);
        for (const p of Object.values(props)) if (p && p.parent === labScene) labScene.remove(p);
        renderer.setScissorTest(false);
        renderer.setViewport(0, 0, innerWidth, innerHeight);
        renderer.clear();
        renderer.setScissorTest(true);
        // the header has no background in a room, so a vessel scrolled under it is cut at its foot
        const headerFoot = document.querySelector('.top')?.getBoundingClientRect().bottom || 0;
        for (const a of document.querySelectorAll('.cw-vessel[data-vessel]')) {
          const r = a.getBoundingClientRect();
          if (r.bottom < headerFoot || r.top > innerHeight || r.width < 4) continue;
          const g = want(a.dataset.vessel);
          if (!g) continue;
          const u = g.userData;
          u.setOrder(10);
          u.holder?.matrix.identity();
          g.scale.setScalar(1);
          const isHov = a.closest('[data-area]')?.dataset.area === domHover && domHover;
          if (isHov && !calm && !reduced) u.spin += dt * 0.65;
          u.hoverAmt = isHov ? 1 : 0;
          u.liqU.uHover.value = u.hoverAmt;
          for (const gm of u.glassMats) {
            gm.uniforms.uHover.value = u.hoverAmt;
            gm.uniforms.uTime.value = t;
          }

          const tilt = 0.20 + py * 0.08, c = Math.cos(tilt), s = Math.sin(tilt);
          g.rotation.set(tilt, calm ? 0 : Math.sin(t * 0.21 + u.phase) * 0.35 + px * 0.5 + u.spin, 0);
          u.liqU.uTime.value = t;
          u.starU.uTime.value = t;
          u.starU.uPx.value = dpr * Math.min(2, Math.max(0.6, r.height / 300));
          u.stars.rotation.y = t * 0.045;
          scissorCam.aspect = r.width / r.height;
          let lift = -Infinity, fit = Math.max(1.18, u.w / scissorCam.aspect);
          for (const [lo, , rad] of u.rings) for (const z of [rad, -rad]) lift = Math.max(lift, BASE * (lo * s + z * c) * K - (lo * c - z * s));
          for (const [, hi, rad] of u.rings) for (const z of [rad, -rad]) fit = Math.max(fit, (lift + hi * c - z * s + TOP * (hi * s + z * c) * K) / (BASE + TOP));
          scissorCam.position.set(0, 0, fit / K);
          scissorCam.lookAt(0, 0, 0);
          scissorCam.updateProjectionMatrix();
          g.position.set(u.cx, lift - BASE * fit, 0);
          scissorScene.add(g);
          g.updateMatrixWorld(true);
          u.liqU.uCam.value.copy(u.liquid.worldToLocal(camVec.copy(scissorCam.position)));
          renderer.setViewport(r.left, innerHeight - r.bottom, r.width, r.height);
          renderer.setScissor(r.left, innerHeight - r.bottom, r.width, r.bottom - Math.max(r.top, headerFoot));
          renderer.render(scissorScene, scissorCam);
          scissorScene.remove(g);
        }
      }
    }
    if (drew) shelfBusy = animatingHover;
    // every frame while a hand is on it or it still swings from one; its slow idle sway keeps the shelf's beat
    const lively = emblem && (emblem.drag || emblem.state === 'breaking' || emblem.state === 'mending' || emblemBusy || now - emblem.touched < 6000 || (emblemAim.active && overEmblem(emblemAim.x, emblemAim.y)));
    if (shared ? drew : forced || lively || (emblemBusy && (drew || (!running() && now - emblemLast >= pace)))) { emblemLast = now; emblemBusy = drawEmblem(t, now); }
    if (running() || shelfBusy || emblemBusy || soon) raf = requestAnimationFrame(frame);
  }

  function running() {
    return !held && !game && !calm && document.visibilityState === 'visible' && (document.hasFocus() || opts.ignoreFocus) && !reduced;
  }
  function touchActivity() { lastActivity = performance.now(); }
  function tick() { if (!raf) raf = requestAnimationFrame(frame); }
  function size() {
    dpr = Math.min(devicePixelRatio || 1, 2);
    emblemDpr = Math.min(devicePixelRatio || 1, 2.5);
    fitRenderers();
    needs = true;
  }

  function updateHoverFromPointer(clientX, clientY, target) {
    const over = !!emblem?.drag || overEmblem(clientX, clientY);
    if (over !== document.documentElement.classList.contains('over-emblem')) document.documentElement.classList.toggle('over-emblem', over);
    if (over) { domHover = ''; rayHover = ''; return; }
    const slot = target?.closest?.('[data-area]');
    domHover = slot ? slot.dataset.area : '';
    rayHover = '';
    if (!domHover && !calm && matchMedia('(min-width: 721px)').matches && labActiveVessels.length) {
      const ndcX = (clientX / innerWidth) * 2 - 1;
      const ndcY = -(clientY / innerHeight) * 2 + 1;
      raycaster.setFromCamera(new THREE.Vector2(ndcX, ndcY), labCam);
      const hits = raycaster.intersectObjects(labActiveVessels.map(x => x.g), true);
      if (hits.length) {
        let obj = hits[0].object;
        while (obj && !obj.userData?.name) obj = obj.parent;
        const found = labActiveVessels.find(x => x.g === obj);
        if (found) rayHover = found.area;
      }
    }
  }

  for (const c of new Set([canvas, emblemCanvas].filter(Boolean))) {
    c.addEventListener('webglcontextlost', e => { e.preventDefault(); if (raf) { cancelAnimationFrame(raf); raf = 0; } });
    c.addEventListener('webglcontextrestored', () => { touchActivity(); size(); tick(); });
  }
  addEventListener('resize', () => { touchActivity(); size(); tick(); });
  addEventListener('scroll', () => { touchActivity(); needs = true; tick(); }, { passive: true, capture: true }); // a room scrolls its .shell, not the page
  document.addEventListener('visibilitychange', () => { touchActivity(); tick(); });
  addEventListener('focus', () => { touchActivity(); tick(); });
  addEventListener('blur', tick);
  addEventListener('pointermove', e => {
    touchActivity();
    mx = e.clientX / innerWidth - 0.5;
    my = e.clientY / innerHeight - 0.5;
    emblemAim.x = e.clientX; emblemAim.y = e.clientY; emblemAim.active = true;
    updateHoverFromPointer(e.clientX, e.clientY, e.target);
    if (!calm) { soon = true; tick(); }
  }, { passive: true });
  // A press on the emblem carries it (a click without moving breaks or mends it); anywhere else on the home a drag
  // turns the étagère. Neither opens the area the pointer is let go on.
  addEventListener('pointerdown', e => {
    touchActivity();
    if (e.button !== 0 || calm || e.target.closest?.('.sizes')) return;
    if (overEmblem(e.clientX, e.clientY)) {
      emblem.drag = { x: e.clientX, y: e.clientY, lx: e.clientX, ly: e.clientY, t: performance.now(), moved: false, from: emblem.neck.clone(), neck: emblem.neck.clone() };
      emblem.touched = performance.now();
      e.target.setPointerCapture?.(e.pointerId);
      e.preventDefault();
      return;
    }
    if (!labActiveVessels.length || !e.target.closest?.('.home')) return;
    const area = e.target.closest('.slot[data-area]')?.dataset.area || rayHover, g = labActiveVessels.find(x => x.area === area)?.g;
    if (g) {
      const ud = g.userData, perPx = 2 * g.position.distanceTo(labCam.position) * Math.tan(THREE.MathUtils.degToRad(labCam.fov / 2)) / innerHeight;
      carried = { area, ud, x: e.clientX, y: e.clientY, moved: false, from: ud.off.clone(), off: ud.off.clone(), perPx,
        right: new THREE.Vector3().setFromMatrixColumn(labCam.matrixWorld, 0), up: new THREE.Vector3().setFromMatrixColumn(labCam.matrixWorld, 1) };
      return;
    }
    orbit.drag = { x: e.clientX, t: performance.now(), vel: 0, moved: false };
  });
  addEventListener('pointermove', e => {
    const carry = emblem?.drag;
    if (carry) {
      if (!carry.moved && Math.hypot(e.clientX - carry.x, e.clientY - carry.y) < 6) return;
      carry.moved = true;
      document.documentElement.classList.add('turning');
      if (emblem.state === 'whole') carry.neck.copy(carry.from).add(corner.set((e.clientX - carry.x) / emblem.ppu, -(e.clientY - carry.y) / emblem.ppu, 0));
      else if (emblem.state === 'broken') turnTitle(carry, e.clientX, e.clientY);
      emblem.touched = performance.now();
      if (emblemRenderer === renderer) needs = true;
      tick();
      return;
    }
    if (carried) {
      if (!carried.moved && Math.hypot(e.clientX - carried.x, e.clientY - carried.y) < 6) return;
      carried.moved = true;
      document.documentElement.classList.add('turning');
      carried.off.copy(carried.from).addScaledVector(carried.right, (e.clientX - carried.x) * carried.perPx).addScaledVector(carried.up, -(e.clientY - carried.y) * carried.perPx);
      carried.ud.touched = performance.now();
      dropOn = slotAt(e.clientX, e.clientY, carried.area);
      needs = true; tick();
      return;
    }
    const drag = orbit.drag;
    if (!drag || (!drag.moved && Math.abs(e.clientX - drag.x) < 6)) return;
    drag.moved = true;
    document.documentElement.classList.add('turning');
    const time = performance.now(), step = -(e.clientX - drag.x) * 0.006;
    drag.vel = drag.vel * 0.6 + 0.4 * step / Math.max(0.008, (time - drag.t) / 1000);
    orbit.target += step;
    drag.x = e.clientX; drag.t = time;
    orbit.lastTouch = time;
    tick();
  }, { passive: true });
  function swallowClick() {
    const swallow = e => { e.preventDefault(); e.stopPropagation(); };
    addEventListener('click', swallow, { capture: true, once: true });
    setTimeout(() => removeEventListener('click', swallow, { capture: true }), 0);
  }
  function endDrag(e) {
    document.documentElement.classList.remove('turning');
    const carry = emblem?.drag;
    if (carry) {
      emblem.drag = null;
      emblem.touched = performance.now();
      const title = emblem.title, flung = !reduced && performance.now() - carry.t < 90;
      title.vyaw = flung ? THREE.MathUtils.clamp(title.vyaw, -12, 12) : 0;
      title.vpitch = flung ? THREE.MathUtils.clamp(title.vpitch, -12, 12) : 0;
      if (!carry.moved && e.type === 'pointerup') toggleEmblem();
      swallowClick();
      return;
    }
    if (carried) {
      const was = carried;
      carried = null;
      was.ud.touched = performance.now() - 3001; // let go, it glides straight to its place
      if (was.moved) swallowClick();
      if (was.moved && dropOn) swapPlaces(was.area, dropOn);
      dropOn = '';
      return;
    }
    const drag = orbit.drag;
    orbit.drag = null;
    if (!drag?.moved) return;
    orbit.vel = !reduced && performance.now() - drag.t < 90 ? THREE.MathUtils.clamp(drag.vel, -6, 6) : 0;
    swallowClick();
  }
  document.documentElement.addEventListener('pointerleave', () => { emblemAim.active = false; emblemCur.has = false; });
  addEventListener('blur', () => { emblemAim.active = false; emblemCur.has = false; });
  addEventListener('pointerup', endDrag);
  addEventListener('pointercancel', endDrag);
  // 28 Nov: a click on a vessel opens its area at once (through its link, so a key works the same; the pointer
  // may be on a vessel its link misses), and a vessel dropped on another trades places with it, kept for the next visit.
  addEventListener('click', e => {
    if (calm || !labActiveVessels.length || !e.target.closest?.('.home') || e.target.closest('.sizes') || e.target.closest('.slot[data-area]')) return;
    if (rayHover) document.querySelector(`.slot[data-area="${rayHover}"]`)?.click();
  });
  const areaSlots = () => [...document.querySelectorAll('.bench .slot[data-area]')];
  const slotAt = (x, y, except) => areaSlots().find(s => {
    const r = s.getBoundingClientRect();
    return s.dataset.area !== except && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  })?.dataset.area || '';
  function swapPlaces(a, b) {
    const slots = areaSlots(), slotA = slots.find(s => s.dataset.area === a), slotB = slots.find(s => s.dataset.area === b);
    const spotA = SHELF_SLOTS[slots.indexOf(slotA)], spotB = SHELF_SLOTS[slots.indexOf(slotB)];
    const udA = labActiveVessels.find(v => v.area === a)?.g.userData, udB = labActiveVessels.find(v => v.area === b)?.g.userData;
    if (!udA || !udB) return;
    // both start from where they are now and glide to their new places
    const gap = new THREE.Vector3(spotA.x - spotB.x, UNIT.ys[spotA.tier] - UNIT.ys[spotB.tier], 0);
    udA.off.add(gap); udB.off.sub(gap);
    udB.touched = performance.now() - 3001;
    const mark = document.createComment('');
    slotA.replaceWith(mark); slotB.replaceWith(slotA); mark.replaceWith(slotB);
    opts.onReorder?.(areaSlots().map(s => s.dataset.area));
    needs = true; tick();
  }
  addEventListener('input', e => { if (e.target.closest?.('.sizes')) { touchActivity(); needs = true; tick(); } });
  document.addEventListener('keydown', () => { touchActivity(); });
  document.addEventListener('focusin', e => {
    const slot = e.target?.closest?.('.slot[data-area]');
    if (slot) { touchActivity(); domHover = slot.dataset.area; needs = true; tick(); }
  });
  document.addEventListener('focusout', e => {
    const slot = e.target?.closest?.('.slot[data-area]');
    if (slot && domHover === slot.dataset.area) { domHover = ''; needs = true; tick(); }
  });

  function applyColor(name, hex) {
    if (!VESSELS[name]) return;
    VESSELS[name].color = hex;
    const ud = vessels[name]?.userData;
    if (ud) { ud.tintVec.copy(srgb(hex)); ud.starU.uColor.value.copy(srgb(hex)); }
    if (name === 'emblem') { grainU.uGold.value.set(hex); grainU.uPale.value.set(hex).lerp(new THREE.Color('#ffffff'), 0.4); emblem?.glow.material.color.set(hex); }
  }

  size();
  tick();
  return {
    hold(v) { held = !!v; if (!held) size(); touchActivity(); tick(); },
    setGame(v) { game = !!v; tick(); },
    calm(v) { calm = !!v; touchActivity(); needs = true; tick(); },
    swap(a, b) { touchActivity(); swapPlaces(a, b); },
    shelfColor(hex) {
      if (typeof hex !== 'string' || !/^#[0-9a-f]{6}$/i.test(hex)) return;
      lab.slabU.uShelfColor.value.copy(srgb(hex));
      try { localStorage.setItem(SHELF_COLOR_KEY, hex); } catch (e) {}
      touchActivity();
      needs = true; tick();
    },
    setTheme(isLight) {
      const lm = isLight ? 1 : 0;
      lab.slabU.uLightMode.value = lm;
      grainU.uLightMode.value = lm;
      glassThemeU.value = lm;
      for (const gm of ALL_GLASS_MATS) {
        if (isLight) {
          gm.blending = THREE.NormalBlending;
        } else {
          gm.blending = ADD.blending;
          gm.blendEquation = ADD.blendEquation;
          gm.blendSrc = ADD.blendSrc;
          gm.blendDst = ADD.blendDst;
          gm.blendSrcAlpha = ADD.blendSrcAlpha;
          gm.blendDstAlpha = ADD.blendDstAlpha;
        }
        gm.needsUpdate = true;
      }
      if (emblem) {
        emblem.glow.material.blending = isLight ? THREE.NormalBlending : THREE.AdditiveBlending;
        emblem.glow.material.opacity = isLight ? 0.20 : 1.0;
        emblem.glow.material.needsUpdate = true;
      }
      touchActivity();
      needs = true; tick();
    },
    // a new liquid colour for one vessel, kept for the next visit; the Art Lab flask's is the colour of its letters
    color(name, hex) {
      if (!VESSELS[name] || typeof hex !== 'string' || !/^#[0-9a-f]{6}$/i.test(hex)) return;
      applyColor(name, hex);
      const saved = readColors();
      saved[name] = hex;
      saveColors(saved);
      touchActivity();
      needs = true; tick();
    },
    reset() {
      for (const [name, hex] of Object.entries(DEFAULT_COLORS)) applyColor(name, hex);
      lab.slabU.uShelfColor.value.copy(srgb(SHELF_DEFAULT_COLOR));
      try { localStorage.removeItem(COLORS_KEY); localStorage.removeItem(SHELF_COLOR_KEY); } catch (e) {}
      touchActivity();
      needs = true; tick();
    }
  };
}
