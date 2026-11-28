/* 3D viewer for a character's light GLB. Loaded only when "Show in 3D" is pressed.
   Renders only when something changes; stops and disposes everything on close. */
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { STLLoader } from 'three/addons/loaders/STLLoader.js';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';

export function open(stage, url, opts) {
  opts = opts || {};
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, powerPreference: 'low-power' });
  renderer.setPixelRatio(Math.min(Math.max(window.devicePixelRatio || 1, 1), 2));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.1;
  renderer.domElement.setAttribute('role', 'img');
  renderer.domElement.setAttribute('aria-label', opts.label || '3D model');
  renderer.domElement.tabIndex = 0;
  stage.replaceChildren(renderer.domElement);

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(35, 1, 0.05, 50);
  camera.position.set(0, 1.0, 4.2);
  const key = new THREE.DirectionalLight(0xffffff, 2.6); key.position.set(2, 4, 3);
  const fill = new THREE.DirectionalLight(0xbfd0ff, 1.0); fill.position.set(-3, 1, -2);
  const amb = new THREE.HemisphereLight(0xffffff, 0x404048, 1.2);
  scene.add(key, fill, amb);

  const controls = new OrbitControls(camera, renderer.domElement);
  controls.enableDamping = true;
  controls.dampingFactor = 0.08;
  controls.target.set(0, 0.95, 0);
  controls.minDistance = 1.2;
  controls.maxDistance = 9;
  controls.autoRotate = !reduced;
  controls.autoRotateSpeed = 1.2;
  controls.touches = { ONE: THREE.TOUCH.ROTATE, TWO: THREE.TOUCH.DOLLY_PAN };

  let alive = true, raf = 0, needs = true, model = null;
  function size() {
    const w = stage.clientWidth || 300, h = stage.clientHeight || 300;
    renderer.setSize(w, h, false);
    camera.aspect = w / h; camera.updateProjectionMatrix();
    needs = true;
  }
  function render() { renderer.render(scene, camera); }
  function loop() {
    if (!alive) return;
    raf = 0;
    const moving = controls.update();
    if (needs || moving || controls.autoRotate) { render(); needs = false; }
    if (controls.autoRotate || moving) raf = requestAnimationFrame(loop);
  }
  function wake() { if (alive && !raf) raf = requestAnimationFrame(loop); }
  controls.addEventListener('change', () => { needs = true; wake(); });
  controls.addEventListener('start', () => { controls.autoRotate = false; wake(); });
  const ro = new ResizeObserver(() => { size(); wake(); });
  ro.observe(stage);
  const onVis = () => { if (document.hidden) { if (raf) cancelAnimationFrame(raf); raf = 0; } else wake(); };
  document.addEventListener('visibilitychange', onVis);
  size();

  const stl = opts.kind === 'stl'; // CAD parts: mm, Z up, no material of their own
  const loader = stl ? new STLLoader() : new GLTFLoader();
  const status = opts.onStatus || (() => {});
  status('Loading the model');
  loader.load(url, res => {
    if (!alive) return;
    if (stl) { model = new THREE.Mesh(res, new THREE.MeshStandardMaterial({ color: 0xd9dee4, metalness: 0.15, roughness: 0.5 })); model.rotation.x = -Math.PI / 2; }
    else model = res.scene;
    const box = new THREE.Box3().setFromObject(model);
    const c = box.getCenter(new THREE.Vector3());
    const h = box.max.y - box.min.y || 1;
    model.position.sub(c);
    model.position.y += h / 2;
    const s = 1.9 / h; model.scale.setScalar(s); model.position.multiplyScalar(s);
    scene.add(model);
    controls.target.set(0, 0.95, 0);
    camera.position.set(0, 1.0, 4.2);
    status('');
    needs = true; wake();
  }, xhr => {
    if (xhr.total) status('Loading the model: ' + Math.round(100 * xhr.loaded / xhr.total) + '%');
  }, err => { status('The model could not be loaded. ' + (err && err.message ? err.message : '')); });

  return {
    close() {
      alive = false;
      if (raf) cancelAnimationFrame(raf);
      ro.disconnect();
      document.removeEventListener('visibilitychange', onVis);
      controls.dispose();
      scene.traverse(o => {
        if (o.geometry) o.geometry.dispose();
        const mats = Array.isArray(o.material) ? o.material : (o.material ? [o.material] : []);
        mats.forEach(m => { Object.values(m).forEach(v => { if (v && v.isTexture) v.dispose(); }); m.dispose(); });
      });
      renderer.dispose();
      renderer.forceContextLoss();
      stage.replaceChildren();
    }
  };
}
