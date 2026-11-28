/* The stage in Video. Beings' 3D models on one
   stage: move, turn and size each, set the light, the lens and the background, save the shot to the Gallery.
   Renders only while something changes; everything is disposed when the room closes. */
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { TransformControls } from 'three/addons/controls/TransformControls.js';

const rad = d => d * Math.PI / 180;
const fovOf = mm => 2 * Math.atan(12 / mm) * 180 / Math.PI; // vertical view of a full-frame lens

export function open(box, hooks = {}) {
  const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
  renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.1;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  const canvas = renderer.domElement;
  canvas.setAttribute('role', 'img'); canvas.setAttribute('aria-label', 'Stage. W move, E turn, R size, Delete removes, Escape lets go.'); canvas.tabIndex = 0;
  box.replaceChildren(canvas);

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(fovOf(35), 1, 0.05, 100);
  camera.position.set(0, 1.5, 6.5);
  const key = new THREE.DirectionalLight(0xffffff, 2.8);
  key.castShadow = true; key.shadow.mapSize.set(2048, 2048); key.shadow.bias = -0.0004;
  Object.assign(key.shadow.camera, { left: -6, right: 6, top: 6, bottom: -6, near: 0.5, far: 30 });
  const fill = new THREE.DirectionalLight(0xdfe6ff, 0.7);
  scene.add(key, fill, new THREE.HemisphereLight(0xffffff, 0x202024, 0.9));
  const floor = new THREE.Mesh(new THREE.PlaneGeometry(40, 40).rotateX(-Math.PI / 2), new THREE.ShadowMaterial({ opacity: 0.4 }));
  floor.receiveShadow = true; scene.add(floor);
  const glow = document.createElement('canvas'); glow.width = glow.height = 256; // a faint round stage under the beings
  const gg = glow.getContext('2d'), grad = gg.createRadialGradient(128, 128, 0, 128, 128, 128);
  grad.addColorStop(0, 'rgba(255,255,255,.09)'); grad.addColorStop(0.8, 'rgba(255,255,255,.03)'); grad.addColorStop(1, 'rgba(255,255,255,0)');
  gg.fillStyle = grad; gg.fillRect(0, 0, 256, 256);
  const disc = new THREE.Mesh(new THREE.CircleGeometry(3.4, 96).rotateX(-Math.PI / 2),
    new THREE.MeshBasicMaterial({ map: new THREE.CanvasTexture(glow), transparent: true, depthWrite: false }));
  disc.position.y = 0.002; scene.add(disc);

  const orbit = new OrbitControls(camera, canvas);
  orbit.target.set(0, 0.9, 0); orbit.enableDamping = true; orbit.maxPolarAngle = Math.PI * 0.49; orbit.minDistance = 1.2; orbit.maxDistance = 25;
  const gizmo = new TransformControls(camera, canvas);
  gizmo.setSize(0.85);
  scene.add(gizmo.getHelper());
  gizmo.addEventListener('dragging-changed', e => { orbit.enabled = !e.value; });
  gizmo.addEventListener('change', wake);
  gizmo.addEventListener('objectChange', () => { // sizes stay in proportion: only the middle handle is shown
    const o = gizmo.object;
    if (o && gizmo.mode === 'scale') { const s = Math.max(0.1, o.scale.y); o.scale.set(s, s, s); }
  });

  const beings = [], loader = new GLTFLoader();
  let selected = null, bg = 'universe', raf = 0, alive = true;
  const light = { turn: 35, height: 50, power: 1 };

  function placeLight() {
    const t = rad(light.turn), h = rad(light.height);
    key.position.set(Math.sin(t) * Math.cos(h) * 9, Math.sin(h) * 9, Math.cos(t) * Math.cos(h) * 9);
    key.intensity = 2.8 * light.power;
    fill.position.set(-key.position.x, 2, -key.position.z);
    wake();
  }
  function setBackground(b) {
    bg = b;
    renderer.setClearColor(b === 'white' ? 0xffffff : 0x000000, b === 'white' || b === 'black' ? 1 : 0);
    floor.material.opacity = b === 'white' ? 0.22 : 0.45;
    disc.visible = b !== 'white';
    wake();
  }
  function select(h) {
    selected = h || null;
    if (selected) gizmo.attach(selected); else gizmo.detach();
    if (hooks.onPick) hooks.onPick(selected ? selected.userData : null);
    wake();
  }
  function mode(m) {
    gizmo.setMode(m);
    gizmo.showX = gizmo.showZ = m !== 'scale';
    if (hooks.onMode) hooks.onMode(m);
    wake();
  }
  async function add(being) {
    const gltf = await loader.loadAsync('/files/' + encodeURIComponent(being.model3d));
    if (!alive) return;
    const root = gltf.scene;
    root.traverse(o => { if (o.isMesh) { o.castShadow = true; o.receiveShadow = true; } });
    let b = new THREE.Box3().setFromObject(root);
    root.scale.setScalar(1.8 / Math.max(0.01, b.max.y - b.min.y)); // every being about 1.8 m tall to start
    b = new THREE.Box3().setFromObject(root);
    const c = b.getCenter(new THREE.Vector3());
    root.position.set(-c.x, -b.min.y, -c.z); // the holder's origin is the being's feet
    const holder = new THREE.Group();
    holder.add(root);
    const n = beings.length;
    holder.position.x = n === 0 ? 0 : (n % 2 ? 1 : -1) * Math.ceil(n / 2) * 1.2;
    holder.userData = { slug: being.slug, name: being.name, id: String(Date.now()) + n };
    scene.add(holder);
    beings.push(holder);
    select(holder);
    if (hooks.onChange) hooks.onChange();
  }
  function dispose(o) {
    o.traverse(x => {
      if (x.geometry) x.geometry.dispose();
      for (const m of [].concat(x.material || [])) { for (const v of Object.values(m)) if (v && v.isTexture) v.dispose(); m.dispose(); }
    });
  }
  function remove(h) {
    if (!h) return;
    if (selected === h) select(null);
    scene.remove(h); dispose(h);
    beings.splice(beings.indexOf(h), 1);
    if (hooks.onChange) hooks.onChange();
    wake();
  }
  function lens(mm) { // the same framing: move the camera as the view narrows or widens
    const was = camera.fov;
    camera.fov = fovOf(mm); camera.updateProjectionMatrix();
    const d = camera.position.clone().sub(orbit.target);
    d.multiplyScalar(Math.tan(rad(was) / 2) / Math.tan(rad(camera.fov) / 2));
    camera.position.copy(orbit.target).add(d);
    wake();
  }

  // a click (not a drag) picks the being under it, or lets go
  let down = null;
  canvas.addEventListener('pointerdown', e => { down = [e.clientX, e.clientY]; });
  canvas.addEventListener('pointerup', e => {
    if (!down || gizmo.dragging || Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 4) { down = null; return; }
    down = null;
    const r = canvas.getBoundingClientRect(), ray = new THREE.Raycaster();
    ray.setFromCamera(new THREE.Vector2((e.clientX - r.left) / r.width * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1), camera);
    const hit = ray.intersectObjects(beings, true)[0];
    let h = hit && hit.object;
    while (h && !beings.includes(h)) h = h.parent;
    select(h);
  });
  canvas.addEventListener('keydown', e => {
    const m = { w: 'translate', e: 'rotate', r: 'scale' }[e.key.toLowerCase()];
    if (m) { mode(m); e.preventDefault(); }
    else if ((e.key === 'Delete' || e.key === 'Backspace') && selected) { remove(selected); e.preventDefault(); }
    // arrow keys nudge the picked being on the floor, Page Up and Page Down lift and lower it ("how do I
    // move it up and down"); Shift makes the step ten times bigger
    else if (selected && ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(e.key)) {
      const d = e.shiftKey ? 0.5 : 0.05;
      if (e.key === 'ArrowLeft') selected.position.x -= d; else if (e.key === 'ArrowRight') selected.position.x += d;
      else if (e.key === 'ArrowUp') selected.position.z -= d; else if (e.key === 'ArrowDown') selected.position.z += d;
      else if (e.key === 'PageUp') selected.position.y += d; else selected.position.y = Math.max(0, selected.position.y - d);
      wake(); e.preventDefault();
    }
    else if (e.key === 'Escape') select(null);
  });
  orbit.addEventListener('change', wake);

  function size() {
    const w = box.clientWidth, h = box.clientHeight;
    if (!w || !h) return;
    renderer.setSize(w, h, false); camera.aspect = w / h; camera.updateProjectionMatrix(); wake();
  }
  const ro = new ResizeObserver(size); ro.observe(box);
  function frame() { raf = 0; const moving = orbit.update(); renderer.render(scene, camera); if (moving) wake(); }
  function wake() { if (alive && !raf) raf = requestAnimationFrame(frame); }

  // the shot: twice the view (at least 1600 px wide), without the gizmo; the universe is drawn in, Clear stays see-through
  async function shot() {
    const w = box.clientWidth, h = box.clientHeight, k = Math.max(2, 1600 / w), W = Math.round(w * k), H = Math.round(h * k);
    const helper = gizmo.getHelper(), pr = renderer.getPixelRatio();
    helper.visible = false;
    renderer.setPixelRatio(1); renderer.setSize(W, H, false); camera.aspect = W / H; camera.updateProjectionMatrix();
    renderer.render(scene, camera);
    const out = document.createElement('canvas'); out.width = W; out.height = H;
    const g = out.getContext('2d');
    if (bg === 'universe') {
      g.fillStyle = '#000'; g.fillRect(0, 0, W, H);
      let s = 7; const rnd = () => ((s = (s * 16807) % 2147483647) / 2147483647); // the same sky every time
      for (let i = 0, n = Math.round(W * H / 30000); i < n; i++) {
        const big = rnd() < 0.08;
        g.globalAlpha = big ? 0.8 + rnd() * 0.2 : 0.25 + rnd() * 0.45;
        g.fillStyle = '#fff'; g.beginPath(); g.arc(rnd() * W, rnd() * H, (big ? 1.1 + rnd() * 0.7 : 0.5 + rnd() * 0.5) * k / 2, 0, 7); g.fill();
      }
      g.globalAlpha = 1;
    }
    g.drawImage(canvas, 0, 0); // read in the same task as the render: no preserveDrawingBuffer needed
    helper.visible = true; renderer.setPixelRatio(pr); size();
    return new Promise(ok => out.toBlob(ok, 'image/png'));
  }

  placeLight(); setBackground('universe'); mode('translate'); size();
  return {
    add, remove, select, mode, lens, shot, setBackground,
    setLight(o) { Object.assign(light, o); placeLight(); },
    find(id) { return beings.find(h => h.userData.id === id); },
    get beings() { return beings.map(h => h.userData); },
    get selected() { return selected ? selected.userData : null; },
    close() {
      alive = false; if (raf) cancelAnimationFrame(raf); ro.disconnect();
      gizmo.detach(); gizmo.dispose(); orbit.dispose(); dispose(scene); renderer.dispose();
    }
  };
}
