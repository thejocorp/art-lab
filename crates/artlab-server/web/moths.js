// Light mode sky: translucent soap bubbles and the nine Moth Council species.
// Every light theme palette uses only that moth's own hex colours on the 60-30-10 rule.

export const MOTHS = [
  { id: 'icarus',     label: 'Icarus',     k: 1.00, bg: '#FAFBFC', surface: '#EDF2F7', raised: '#FFFFFF', border: '#ADC3D9', text: '#1F3450', muted: '#405B7B', accent: '#3E6890', accent2: '#524154', warn: '#6D98C3', onAccent: '#FAFBFC' },
  { id: 'podalirius', label: 'Podalirius', k: 1.12, bg: '#EEE9D3', surface: '#E5DFC4', raised: '#F4F1E3', border: '#C6C0A2', text: '#161412', muted: '#4C463C', accent: '#C2350A', accent2: '#5576AE', warn: '#C6993D', onAccent: '#EEE9D3' },
  { id: 'luna',       label: 'Luna',       k: 1.20, bg: '#EEF2DA', surface: '#DAE4B0', raised: '#F4F6E6', border: '#BDC99A', text: '#3A2A2E', muted: '#5A4A48', accent: '#805161', accent2: '#4F7A3C', warn: '#E7DA5C', onAccent: '#EEF2DA' },
  { id: 'cynthia',    label: 'Cynthia',    k: 1.15, bg: '#EFE6E2', surface: '#E2D3CB', raised: '#F5EFEC', border: '#C6AC98', text: '#3D220E', muted: '#5E4121', accent: '#9A4F66', accent2: '#8A6414', warn: '#B2831A', onAccent: '#EFE6E2' },
  { id: 'monacha',    label: 'Monacha',    k: 0.92, bg: '#F0EAD6', surface: '#E1DAC5', raised: '#F6F2E5', border: '#C9C2AC', text: '#110905', muted: '#4A3B2A', accent: '#342517', accent2: '#7C6E58', warn: '#7C6E58', onAccent: '#F0EAD6' },
  { id: 'atlas',      label: 'Atlas',      k: 1.34, bg: '#E6E2C4', surface: '#C5B286', raised: '#E6E2C4', border: '#705038', text: '#2A150D', muted: '#593927', accent: '#D0502A', accent2: '#DDA83E', warn: '#DDA83E', onAccent: '#E6E2C4' },
  { id: 'buckeye',    label: 'Buckeye',    k: 1.04, bg: '#F2D9B0', surface: '#ECC791', raised: '#F2D9B0', border: '#80522A', text: '#301808', muted: '#532E12', accent: '#E96711', accent2: '#8E8FAD', warn: '#ECC791', onAccent: '#F2D9B0' },
  { id: 'erebus',     label: 'Erebus',     k: 1.26, bg: '#E4D6CB', surface: '#BBA091', raised: '#E4D6CB', border: '#6E4E3E', text: '#100908', muted: '#4C3732', accent: '#BF9748', accent2: '#A87B50', warn: '#BF9748', onAccent: '#E4D6CB' },
  { id: 'mormon',     label: 'Mormon',     k: 1.16, bg: '#D6DFE6', surface: '#BECAD3', raised: '#D6DFE6', border: '#5F6C79', text: '#0F1011', muted: '#2D3440', accent: '#466074', accent2: '#9FB2C2', warn: '#9FB2C2', onAccent: '#D6DFE6' },
];

const TAU = Math.PI * 2;
const STORE = 'artlab.moths';
const byId = id => MOTHS.find(s => s.id === id);

function loadState() {
  try {
    const v = JSON.parse(localStorage.getItem(STORE) || 'null');
    const resident = byId(v?.resident) ? v.resident : 'icarus';
    const flock = Array.isArray(v?.flock) ? v.flock.filter((id, i, a) => byId(id) && a.indexOf(id) === i) : [];
    if (!flock.includes(resident)) flock.unshift(resident);
    return { resident, flock };
  } catch {
    return { resident: 'icarus', flock: ['icarus'] };
  }
}

function saveState(resident, flock) {
  try { localStorage.setItem(STORE, JSON.stringify({ resident, flock })); } catch {}
}

export function activeMothSpec() {
  return byId(loadState().resident) || MOTHS[0];
}

// ---- soap bubbles in the active moth's own hex colours ---------------------
const MIN_COUNT = 34, MAX_COUNT = 92, MIN_R = 3, MAX_R = 20, POP_MS = 300, HIT_PAD = 6, PUSH_REACH = 70, SPRITE = 160, DROPLETS = 7;

function seeded(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = Math.imul(s ^ (s >>> 15), 1 | s);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const rgb = hex => {
  const m = /^#?([0-9a-f]{6})/i.exec(String(hex).trim());
  const n = m ? parseInt(m[1], 16) : 0x808080;
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
};

function makeSprite(color, tint) {
  const c = document.createElement('canvas');
  c.width = c.height = SPRITE;
  const g = c.getContext('2d');
  if (!g) return c;
  const [r, gr, b] = rgb(color), [tr, tg, tb] = rgb(tint);
  const m = SPRITE / 2, R = m - 3;
  const col = a => `rgba(${r},${gr},${b},${a})`;
  const film = g.createRadialGradient(m, m, R * 0.52, m, m, R);
  film.addColorStop(0, col(0.05));
  film.addColorStop(0.74, col(0.14));
  film.addColorStop(0.94, col(0.42));
  film.addColorStop(1, col(0.16));
  g.fillStyle = film;
  g.beginPath(); g.arc(m, m, R, 0, TAU); g.fill();

  const far = g.createRadialGradient(m + R * 0.42, m + R * 0.46, 0, m + R * 0.42, m + R * 0.46, R * 0.88);
  far.addColorStop(0, `rgba(${tr},${tg},${tb},0.38)`);
  far.addColorStop(1, `rgba(${tr},${tg},${tb},0)`);
  g.save(); g.beginPath(); g.arc(m, m, R, 0, TAU); g.clip(); g.fillStyle = far; g.fillRect(0, 0, SPRITE, SPRITE); g.restore();

  g.lineWidth = 2.6;
  g.strokeStyle = col(0.86);
  g.beginPath(); g.arc(m, m, R - 1.5, 0, TAU); g.stroke();

  g.lineCap = 'round';
  g.lineWidth = 3.5;
  g.strokeStyle = 'rgba(255,255,255,0.82)';
  g.beginPath(); g.arc(m, m, R * 0.72, Math.PI * 1.08, Math.PI * 1.4); g.stroke();

  g.fillStyle = 'rgba(255,255,255,0.86)';
  g.beginPath(); g.arc(m - R * 0.38, m - R * 0.52, 3.8, 0, TAU); g.fill();
  return c;
}

const NO_POP = 'button, a, input, textarea, select, [role="button"], [contenteditable], label, summary, header, nav, dialog, .moth, .sizes, .slot';

function mountBubbles(parent, initialMoth) {
  const canvas = document.createElement('canvas');
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  canvas.className = 'sky-bubbles-canvas';
  canvas.setAttribute('aria-hidden', 'true');
  parent.appendChild(canvas);

  const colorsOf = m => [m.accent, m.accent2, m.border, m.muted, m.warn];
  let colors = colorsOf(initialMoth);
  let sprites = colors.map((c, i) => makeSprite(c, colors[(i + 1) % colors.length]));
  let ink = colors[0];
  const rnd = seeded(20261004);
  let w = Math.max(1, parent.clientWidth), h = Math.max(1, parent.clientHeight), dpr = 1;
  let clock = 0, px = NaN, py = NaN, live = true;

  const respawn = (b, anywhere) => {
    const t = rnd();
    b.r = MIN_R + (MAX_R - MIN_R) * t * t * t;
    b.x = rnd() * w;
    b.y = anywhere ? rnd() * h : h + b.r + rnd() * h * 0.15;
    b.ox = b.oy = 0; b.px = b.x; b.py = b.y;
    b.vy = 7 + rnd() * 9 - b.r * 0.06;
    b.sway = 6 + rnd() * 16; b.rate = 0.25 + rnd() * 0.35; b.phase = rnd() * TAU;
    b.sprite = Math.floor(rnd() * sprites.length);
    b.popAge = 0; b.wait = 0;
    return b;
  };
  const targetCount = () => Math.max(MIN_COUNT, Math.min(MAX_COUNT, Math.round((w * h) / 15000)));
  let bubbles = Array.from({ length: targetCount() }, () => respawn({}, true));

  const size = () => {
    dpr = Math.min(window.devicePixelRatio || 1, 1.5);
    const nw = Math.max(1, parent.clientWidth), nh = Math.max(1, parent.clientHeight);
    if (bubbles.length && (nw !== w || nh !== h)) {
      for (const b of bubbles) { b.x *= nw / w; b.y *= nh / h; b.px = b.x; b.py = b.y; b.ox = b.oy = 0; }
    }
    w = nw; h = nh;
    canvas.width = Math.max(1, Math.round(w * dpr));
    canvas.height = Math.max(1, Math.round(h * dpr));
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  };

  const drawPop = b => {
    const t = Math.min(1, (b.popAge * 1000) / POP_MS), ease = 1 - (1 - t) * (1 - t), a = 1 - t;
    ctx.lineWidth = 1.6 * (1 - t) + 0.4; ctx.strokeStyle = ink; ctx.globalAlpha = a * 0.55;
    ctx.beginPath(); ctx.arc(b.px, b.py, b.r * (1 + 0.45 * ease), 0, TAU); ctx.stroke();
    ctx.fillStyle = ink; ctx.globalAlpha = a * 0.6;
    for (let i = 0; i < DROPLETS; i++) {
      const ang = (i / DROPLETS) * TAU + b.phase, dist = b.r * (0.9 + 0.9 * ease) + (i % 3) * 3 * ease;
      ctx.beginPath(); ctx.arc(b.px + Math.cos(ang) * dist, b.py + Math.sin(ang) * dist + 8 * ease * ease, Math.max(0.4, (1.7 + (i % 2)) * (1 - t)), 0, TAU); ctx.fill();
    }
    ctx.globalAlpha = 1;
  };

  const draw = () => {
    ctx.clearRect(0, 0, w, h);
    const band = Math.max(60, h * 0.12);
    for (const b of bubbles) {
      if (b.popAge < 0) continue;
      if (b.popAge > 0) { drawPop(b); continue; }
      const a = Math.max(0, Math.min(1, (h + b.r - b.py) / band, (b.py + b.r) / band));
      if (a <= 0) continue;
      ctx.globalAlpha = a * 0.9;
      ctx.drawImage(sprites[b.sprite % sprites.length], b.px - b.r, b.py - b.r, b.r * 2, b.r * 2);
    }
    ctx.globalAlpha = 1;
  };

  const step = dt => {
    clock += dt;
    const ease = 1 - Math.exp(-dt * 4);
    for (const b of bubbles) {
      if (b.popAge > 0) { b.popAge += dt; if (b.popAge * 1000 >= POP_MS) { b.popAge = -1; b.wait = 0.7 + rnd() * 1.6; } continue; }
      if (b.popAge < 0) { b.wait -= dt; if (b.wait <= 0) respawn(b, false); continue; }
      b.y -= b.vy * dt;
      if (b.y < -b.r - 4) { respawn(b, false); continue; }
      const cx = b.x + Math.sin(clock * b.rate + b.phase) * b.sway;
      let tx = 0, ty = 0;
      if (px === px) {
        const dx = cx - px, dy = b.y - py, d = Math.hypot(dx, dy), reach = b.r + PUSH_REACH;
        if (d < reach) {
          const near = Math.min(1, Math.max(0, (d - b.r * 0.25) / (b.r * 0.75)));
          const push = (1 - d / reach) * (0.9 * b.r + 4) * near * near * (3 - 2 * near);
          const k = d > 0.001 ? push / d : 0;
          tx = dx * k; ty = dy * k;
        }
      }
      b.ox += (tx - b.ox) * ease; b.oy += (ty - b.oy) * ease;
      b.px = cx + b.ox; b.py = b.y + b.oy;
    }
  };

  const onDown = e => {
    if (!live || e.button !== 0 || e.target?.closest?.(NO_POP)) return;
    const pad = e.pointerType === 'touch' ? HIT_PAD * 2.5 : HIT_PAD;
    let best = -1, bestD = Infinity;
    for (let i = 0; i < bubbles.length; i++) {
      const b = bubbles[i]; if (b.popAge !== 0) continue;
      const d = Math.hypot(e.clientX - b.px, e.clientY - b.py);
      if (d <= b.r + pad && d < bestD) { best = i; bestD = d; }
    }
    if (best >= 0) bubbles[best].popAge = 0.0001;
  };
  const onMove = e => { if (live) { px = e.clientX; py = e.clientY; } };
  const clearPtr = () => { px = py = NaN; };

  window.addEventListener('pointermove', onMove, { passive: true });
  window.addEventListener('pointerdown', onDown, { passive: true });
  document.addEventListener('pointerleave', clearPtr, { passive: true });
  window.addEventListener('blur', clearPtr, { passive: true });
  const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(size) : null;
  ro?.observe(parent);
  size();

  return {
    setColors(moth) {
      colors = colorsOf(moth);
      sprites = colors.map((c, i) => makeSprite(c, colors[(i + 1) % colors.length]));
      ink = colors[0];
      draw();
    },
    settle() {
      live = false;
      for (const b of bubbles) {
        if (b.popAge !== 0) respawn(b, true);
        b.ox = b.oy = 0; b.px = b.x + Math.sin(b.phase) * b.sway; b.py = b.y;
      }
      draw();
    },
    tick(dt) { live = true; step(dt); draw(); },
    destroy() {
      ro?.disconnect();
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerdown', onDown);
      document.removeEventListener('pointerleave', clearPtr);
      window.removeEventListener('blur', clearPtr);
      canvas.remove();
    }
  };
}

// ---- mountLightSky: bubbles + 9 interactive moths ---------------------------
export function mountLightSky(host, opts = {}) {
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  const narrow = matchMedia('(max-width: 720px)');
  let W = window.innerWidth, H = window.innerHeight;
  const base = () => (narrow.matches ? 36 : 46);
  const saved = loadState();
  let resident = saved.resident;
  let pendingBurst = saved.flock.length > 1;
  const flock = [];
  let running = false, wanted = false, raf = 0, last = 0, halfTurn = false;
  let px = NaN, py = NaN, seed = 7;
  const rnd = () => { seed = (seed * 16807) % 2147483647; return seed / 2147483647; };
  const topMin = () => 68;

  const bubbles = mountBubbles(host, byId(resident) || MOTHS[0]);

  function notify(spec) {
    bubbles?.setColors(spec);
    opts.onMothChange?.(spec);
  }

  function pickTarget(m, away) {
    const pad = 34;
    let x;
    if (W > 1100 && rnd() < 0.72) {
      const band = Math.max(90, (W - 920) / 2);
      x = rnd() < 0.5 ? pad + rnd() * (band - pad) : W - band + rnd() * (band - pad);
    } else {
      x = pad + rnd() * (W - 2 * pad);
    }
    let y = topMin() + rnd() * Math.max(40, H - topMin() - pad);
    if (away) {
      x = Math.min(W - pad, Math.max(pad, m.x + away.x * 260));
      y = Math.min(H - pad, Math.max(topMin(), m.y + away.y * 260));
    }
    m.tx = x; m.ty = y;
  }

  function remember() {
    saveState(resident, flock.filter(o => o.mode !== 'leave').map(o => o.spec.id));
  }

  function place(m) {
    const s = base() * m.spec.k;
    m.el.style.width = `${s.toFixed(1)}px`;
    m.el.style.height = `${s.toFixed(1)}px`;
    m.el.style.opacity = m.alpha.toFixed(3);
    m.el.style.transform = `translate3d(${(m.x - s / 2).toFixed(2)}px, ${(m.y - s / 2).toFixed(2)}px, 0) rotate(${m.rot.toFixed(4)}rad)`;
    const deg = 8 + m.flap * 68;
    m.left.style.transform = `rotateY(${deg.toFixed(2)}deg)`;
    m.right.style.transform = `rotateY(${(-deg).toFixed(2)}deg)`;
  }

  function makeMoth(spec, x, y, vx = 0, vy = 0) {
    const el = document.createElement('div');
    el.className = 'moth';
    el.dataset.moth = spec.id;
    el.setAttribute('aria-hidden', 'true');
    el.style.setProperty('--moth', `url('moths/${spec.id}.webp')`);
    const left = document.createElement('span'); left.className = 'moth-wing moth-wing--l';
    const right = document.createElement('span'); right.className = 'moth-wing moth-wing--r';
    el.append(left, right);
    host.appendChild(el);
    const m = { spec, el, left, right, x, y, vx, vy, rot: rnd() * TAU, phase: rnd() * TAU, flap: 0.4, tx: x, ty: y, mode: 'fly', until: 0, alpha: 1 };
    pickTarget(m);
    el.addEventListener('pointerdown', e => {
      if (e.button !== 0) return;
      e.stopPropagation();
      caught(m, e);
    });
    flock.push(m);
    place(m);
    remember();
    return m;
  }

  function scatter(cx, cy) {
    const sec = performance.now() / 1000;
    const stay = flock[Math.floor(rnd() * flock.length)];
    resident = stay.spec.id;
    for (const o of flock) {
      const dx = o.x - cx, dy = o.y - cy, d = Math.hypot(dx, dy) || 1;
      if (o === stay) {
        o.mode = 'flee'; o.until = sec + 0.9;
        pickTarget(o, { x: dx / d, y: dy / d });
        continue;
      }
      o.mode = 'leave'; o.until = sec;
      const sp = 520 + rnd() * 260;
      o.vx = (dx / d) * sp; o.vy = (dy / d) * sp - 80;
    }
    remember();
    notify(stay.spec);
  }

  function caught(m, e) {
    if (!wanted || m.mode === 'leave') return;
    const sec = performance.now() / 1000;
    if (flock.length < MOTHS.length) {
      const spec = MOTHS.find(s => !flock.some(o => o.spec === s));
      const a = rnd() * TAU;
      const n = makeMoth(spec, m.x, m.y, Math.cos(a) * 240, Math.sin(a) * 240);
      n.mode = 'flee'; n.until = sec + 0.8; pickTarget(n, { x: Math.cos(a), y: Math.sin(a) });
      m.mode = 'flee'; m.until = sec + 0.7; pickTarget(m, { x: -Math.cos(a), y: -Math.sin(a) });
      resident = spec.id;
      remember();
      notify(spec);
      return;
    }
    scatter(e.clientX, e.clientY);
  }

  function stepMoth(m, sec, dt) {
    if (m.mode === 'leave') {
      m.phase += dt * TAU * 13; m.flap = 0.5 - 0.5 * Math.cos(m.phase);
      m.vx *= 1 + dt * 0.6; m.vy *= 1 + dt * 0.6;
      m.x += m.vx * dt; m.y += m.vy * dt;
      m.alpha = Math.max(0, 1 - (sec - m.until) / 1.3);
      m.rot = Math.atan2(m.vy, m.vx) + Math.PI / 2;
      return;
    }
    if (px === px) {
      const dx = m.x - px, dy = m.y - py, d = Math.hypot(dx, dy);
      if (d < 80 && m.mode !== 'flee') {
        m.mode = 'flee'; m.until = sec + 0.8;
        pickTarget(m, { x: dx / (d || 1), y: dy / (d || 1) });
      }
    }
    if (m.mode === 'rest') {
      m.vx *= Math.exp(-dt * 6); m.vy *= Math.exp(-dt * 6);
      m.phase += dt * TAU * 0.45; m.flap = 0.15 + 0.5 * (0.5 - 0.5 * Math.cos(m.phase));
      if (sec > m.until) { m.mode = 'fly'; pickTarget(m); }
    } else {
      const fleeing = m.mode === 'flee';
      if (fleeing && sec > m.until) m.mode = 'fly';
      const speed = (fleeing ? 200 : 82) * (narrow.matches ? 0.75 : 1);
      const tx = m.tx - m.x, ty = m.ty - m.y, dist = Math.hypot(tx, ty);
      if (dist < 24 && !fleeing) {
        if (rnd() < 0.35) { m.mode = 'rest'; m.until = sec + 2.5 + rnd() * 3.5; }
        else pickTarget(m);
      }
      const ux = tx / (dist || 1), uy = ty / (dist || 1);
      const flutter = Math.sin(sec * 5.3 + m.phase) * 0.55 + Math.sin(sec * 8.9 + m.phase * 2) * 0.25;
      const k = 1 - Math.exp(-dt * (fleeing ? 6 : 2.4));
      m.vx += ((ux - uy * flutter) * speed - m.vx) * k;
      m.vy += ((uy + ux * flutter) * speed - m.vy) * k;
      const glide = !fleeing && Math.sin(sec * 0.7 + m.phase) > 0.82;
      const rate = fleeing ? 11 : glide ? 0 : 7.5;
      if (rate) {
        m.phase += dt * TAU * rate; m.flap = 0.5 - 0.5 * Math.cos(m.phase);
        m.vy -= Math.max(0, Math.sin(m.phase)) * 56 * dt;
      } else {
        m.flap += (0.12 - m.flap) * (1 - Math.exp(-dt * 8));
      }
    }
    m.x = Math.min(W - 10, Math.max(10, m.x + m.vx * dt));
    m.y = Math.min(H - 10, Math.max(topMin() - 20, m.y + m.vy * dt));
    if (Math.hypot(m.vx, m.vy) > 12) {
      const want = Math.atan2(m.vy, m.vx) + Math.PI / 2;
      let d = want - m.rot;
      d = Math.atan2(Math.sin(d), Math.cos(d));
      m.rot += d * (1 - Math.exp(-dt * 5));
    }
  }

  function frame(now) {
    if (!running) return;
    raf = requestAnimationFrame(frame);
    halfTurn = !halfTurn;
    if (halfTurn) return; // calm 30 fps beat
    const dt = Math.min(0.05, (now - (last || now)) / 1000);
    last = now;
    const sec = now / 1000;
    bubbles?.tick(dt);
    for (let i = flock.length - 1; i >= 0; i--) {
      const m = flock[i];
      stepMoth(m, sec, dt);
      if (m.mode === 'leave' && m.alpha <= 0) {
        m.el.remove(); flock.splice(i, 1); remember();
        continue;
      }
      place(m);
    }
  }

  function still() {
    pendingBurst = false;
    const keep = flock.find(o => o.spec.id === resident) || flock[0];
    for (let i = flock.length - 1; i >= 0; i--) {
      if (flock[i] === keep) continue;
      flock[i].el.remove(); flock.splice(i, 1);
    }
    if (keep) {
      keep.x = W - 90; keep.y = H - 90; keep.rot = -0.35; keep.flap = 0.1; keep.alpha = 1; keep.mode = 'rest';
      place(keep);
    }
    bubbles?.settle();
  }

  function stop() { running = false; cancelAnimationFrame(raf); }

  function refresh() {
    host.hidden = !wanted;
    if (!wanted) return stop();
    if (reduce.matches) { stop(); still(); return; }
    if (document.hidden) return stop();
    if (!running) { running = true; last = 0; raf = requestAnimationFrame(frame); }
    if (pendingBurst) {
      pendingBurst = false;
      setTimeout(() => { if (running && flock.length > 1) scatter(W / 2, H * 0.55); }, 1400);
    }
  }

  const onMove = e => { if (e.pointerType === 'mouse') { px = e.clientX; py = e.clientY; } };
  const clearPtr = () => { px = py = NaN; };
  const onResize = () => {
    W = window.innerWidth; H = window.innerHeight;
    for (const m of flock) { m.x = Math.min(W - 10, m.x); m.y = Math.min(H - 10, m.y); }
    if (!running) refresh();
  };
  window.addEventListener('pointermove', onMove, { passive: true });
  document.addEventListener('pointerleave', clearPtr, { passive: true });
  window.addEventListener('blur', clearPtr, { passive: true });
  window.addEventListener('resize', onResize, { passive: true });
  document.addEventListener('visibilitychange', refresh);
  reduce.addEventListener('change', refresh);

  for (const [i, id] of saved.flock.entries()) {
    const spec = byId(id);
    if (i === 0 || id === resident) {
      if (spec && !flock.some(o => o.spec === spec)) makeMoth(spec, W * 0.84, H * 0.28, -20, 10);
    }
  }
  if (!flock.length) makeMoth(byId(resident) || MOTHS[0], W * 0.84, H * 0.28, -20, 10);
  for (const id of saved.flock) {
    const spec = byId(id);
    if (!spec || flock.some(o => o.spec === spec)) continue;
    makeMoth(spec, 60 + rnd() * (W - 120), 100 + rnd() * Math.max(80, H - 200), (rnd() - 0.5) * 120, (rnd() - 0.5) * 120);
  }
  refresh();

  return {
    show() { wanted = true; notify(byId(resident) || MOTHS[0]); refresh(); },
    hide() { wanted = false; refresh(); },
    getMoth() { return byId(resident) || MOTHS[0]; },
    setMoth(id) {
      const spec = byId(id);
      if (!spec) return;
      resident = spec.id;
      for (let i = flock.length - 1; i >= 0; i--) { flock[i].el.remove(); flock.splice(i, 1); }
      makeMoth(spec, W * 0.84, H * 0.28, -20, 10);
      remember();
      notify(spec);
      refresh();
    },
    destroy() {
      stop();
      bubbles?.destroy();
      window.removeEventListener('pointermove', onMove);
      document.removeEventListener('pointerleave', clearPtr);
      window.removeEventListener('blur', clearPtr);
      window.removeEventListener('resize', onResize);
      document.removeEventListener('visibilitychange', refresh);
      reduce.removeEventListener('change', refresh);
      for (const m of flock) m.el.remove();
      flock.length = 0;
    }
  };
}
