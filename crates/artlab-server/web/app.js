/* Art Lab page: plain JS, hash routes, SSE for live jobs. */
(function () {
  'use strict';

  const main = document.getElementById('room'); // every screen draws here, under the room's header
  const mainEl = document.getElementById('main');
  const tools = document.getElementById('tools');
  const roomtop = document.getElementById('roomtop');
  const subnav = document.getElementById('subnav');
  const drawer = document.getElementById('drawer');
  const root = document.documentElement;
  let loggedIn = false;
  let events = null;
  let current = { name: '', onJob: null, studio: '' };
  let viewer3d = null;

  // ---- helpers -------------------------------------------------------------
  function el(tag, attrs, children) {
    const e = document.createElement(tag);
    if (attrs) for (const k in attrs) {
      if (k === 'class') e.className = attrs[k];
      else if (k === 'text') e.textContent = attrs[k];
      else if (k.startsWith('on')) e.addEventListener(k.slice(2), attrs[k]);
      else if (attrs[k] !== null && attrs[k] !== undefined && attrs[k] !== false) e.setAttribute(k, attrs[k] === true ? '' : attrs[k]);
    }
    (children || []).forEach(c => { if (c !== null && c !== undefined && c !== false) e.append(c); });
    return e;
  }
  function toast(msg, warn) {
    const t = el('div', { class: 'toast' + (warn ? ' warn' : ''), role: 'status', text: msg });
    document.getElementById('toasts').append(t);
    setTimeout(() => t.remove(), warn ? 9000 : 4000);
  }
  async function api(method, path, body) {
    const r = await fetch(path, {
      method, headers: body ? { 'content-type': 'application/json' } : {},
      body: body ? JSON.stringify(body) : undefined, credentials: 'same-origin'
    });
    let data = null;
    try { data = await r.json(); } catch (e) { data = null; }
    if (r.status === 401 && !path.endsWith('/login')) { loggedIn = false; route('#/login'); }
    if (!r.ok) throw new Error((data && data.error) || ('The server answered ' + r.status + '.'));
    return data;
  }
  const get = p => api('GET', p);
  const post = (p, b) => api('POST', p, b || {});
  async function uploadFiles(files, slug) {
    const fd = new FormData();
    if (slug) fd.append('character', slug);
    for (const f of files) fd.append('file', f, f.name);
    const r = await fetch('/api/upload', { method: 'POST', body: fd, credentials: 'same-origin' });
    let data = null; try { data = await r.json(); } catch (e) { data = null; }
    if (!r.ok) throw new Error((data && data.error) || ('The upload failed (' + r.status + ').'));
    return data;
  }
  // a reel of the reels tool has a number and a language; a Reel Builder reel only its title
  const reelName = r => (r.reel ? r.reel + ' ' + r.lang + ' · ' : '') + r.title;
  // the reels tool's reels are client work, hidden unless the box in the Reels room is ticked
  const toolReels = () => { try { return localStorage.getItem('artlab-tool-reels') === '1'; } catch (e) { return false; } };
  function when(ts) {
    if (!ts) return '';
    const d = new Date(ts * 1000);
    const today = new Date();
    const sameDay = d.toDateString() === today.toDateString();
    return sameDay ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
      : d.toLocaleDateString([], { day: 'numeric', month: 'short' }) + ' ' + d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  }
  const KINDS = { face_closeup: 'Face close-up', text2img: 'Picture from words', body_view: 'Body sheet', pose: 'Pose', upscale: 'Make bigger', remove_bg: 'Remove background' };
  function kindName(k) { return KINDS[k] || k; }
  const LABELS = { front: 'Front', side: 'Side', back: 'Back', standing: 'Standing', walking: 'Walking', action: 'Action', sitting: 'Sitting',
    game_item: 'Game item', plant: 'Plant', decoration: 'Decoration', print3d: '3D-print object', 'print3d-side': '3D-print object, side view' };
  function labelName(l) { return LABELS[l] || l || ''; }
  function params(job) { try { return JSON.parse(job.params_json); } catch (e) { return {}; } }
  // cut at a word boundary and end with an ellipsis, never mid-word
  function ellipsize(s, max) {
    s = (s || '').trim();
    if (s.length <= max) return s;
    const keep = Math.max(1, max - 1);
    let head = s.slice(0, keep);
    const nextIsSpace = /\s/.test(s.charAt(keep));
    const i = head.search(/\s\S*$/);
    if (!nextIsSpace && i >= keep / 2) head = head.slice(0, i);
    return head.replace(/[\s,;:]+$/, '') + '…';
  }
  function busy(btn, on, label) {
    btn.disabled = on;
    if (label) { if (on) { btn.dataset.label = btn.textContent; btn.textContent = label; } else if (btn.dataset.label) btn.textContent = btn.dataset.label; }
  }
  function pickFiles(multiple, cb) {
    const inp = el('input', { type: 'file', accept: 'image/png,image/jpeg,image/webp,image/gif', multiple: multiple });
    inp.addEventListener('change', () => { if (inp.files.length) cb(Array.from(inp.files)); });
    inp.click();
  }

  // ---- picture viewer with the edit tools ----------------------------------
  function view(id, caption, opts) {
    opts = opts || {};
    const dlg = document.getElementById('viewer');
    const img = document.getElementById('viewer-img');
    img.src = '/files/' + id;
    img.alt = caption || 'Picture';
    document.getElementById('viewer-caption').textContent = caption || '';
    const actions = document.getElementById('viewer-actions');
    actions.replaceChildren();
    const after = () => { dlg.close(); if (opts.refresh) opts.refresh(); };
    if (!opts.archived) {
      actions.append(
        el('button', { class: 'btn', type: 'button', text: 'Make bigger (4x)', onclick: async ev => {
          busy(ev.target, true, 'Sending');
          try { const j = await post('/api/assets/' + id + '/bigger', {}); toast('Make bigger started: ' + j.status_line + '. Follow it under Jobs.'); after(); }
          catch (err) { toast(err.message, true); busy(ev.target, false, true); }
        } }),
        el('button', { class: 'btn', type: 'button', text: 'Remove background', onclick: async ev => {
          busy(ev.target, true, 'Sending');
          try { const j = await post('/api/assets/' + id + '/remove-bg', {}); toast('Remove background started: ' + j.status_line + '.'); after(); }
          catch (err) { toast(err.message, true); busy(ev.target, false, true); }
        } }),
        el('button', { class: 'btn', type: 'button', text: 'Remove', onclick: async ev => {
          busy(ev.target, true);
          try { await post('/api/assets/' + id + '/archive', {}); toast('Moved to the archive. Gallery, then Archive brings it back.'); after(); }
          catch (err) { toast(err.message, true); busy(ev.target, false); }
        } })
      );
    } else {
      actions.append(el('button', { class: 'btn primary', type: 'button', text: 'Bring back', onclick: async ev => {
        busy(ev.target, true);
        try { await post('/api/assets/' + id + '/restore', {}); toast('Back in the gallery.'); after(); }
        catch (err) { toast(err.message, true); busy(ev.target, false); }
      } }));
    }
    actions.append(el('a', { class: 'btn', href: '/files/' + id, download: '', text: 'Download' }));
    dlg.showModal();
  }

  async function show3d(assetId, label, previewId, src, kind) { // src + kind: a file off a shelf (3D parts)
    const dlg = document.getElementById('viewer3d');
    const stage = document.getElementById('stage3d');
    const caption = document.getElementById('viewer3d-caption');
    caption.textContent = 'Loading the viewer';
    stage.replaceChildren(previewId ? el('img', { src: '/thumbs/' + previewId, alt: label + ' preview', class: 'stage-fallback' }) : null);
    dlg.showModal();
    try {
      const mod = await import('./viewer3d.js');
      viewer3d = mod.open(stage, src || '/files/' + assetId, { label: label, kind: kind, onStatus: s => { caption.textContent = s || 'Drag to turn, pinch or scroll to zoom.'; } });
    } catch (err) {
      caption.textContent = 'The 3D viewer could not start (' + err.message + '). The preview picture is shown instead.';
    }
  }
  document.getElementById('viewer3d').addEventListener('close', () => { if (viewer3d) { viewer3d.close(); viewer3d = null; } });

  // ---- the top bar: the card, the jobs, the clock --------------------------
  function refreshStatus() { if (loggedIn && drawer.open) refreshEngines(); }
  const clockEl = document.getElementById('clock');
  function tickClock() {
    const d = new Date();
    clockEl.textContent = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
    clockEl.dateTime = d.toISOString();
  }
  tickClock(); setInterval(tickClock, 10000);
  function connectEvents() {
    if (events) events.close();
    events = new EventSource('/api/events');
    events.addEventListener('job', ev => {
      const job = JSON.parse(ev.data);
      if (current.onJob) current.onJob(job);
      if (['done', 'failed', 'waiting_ok', 'running'].includes(job.status)) refreshStatus();
    });
    events.addEventListener('engines', () => refreshStatus());
    // the server went away and came back: a deploy, so every room loads the new page in place, so no room
    // keeps an old card
    let lost = false;
    events.onerror = () => { lost = true; /* EventSource reconnects on its own */ };
    events.onopen = () => { if (lost) location.reload(); };
  }

  // ---- screens -------------------------------------------------------------
  function screenLogin() {
    const pw = el('input', { type: 'password', name: 'password', autocomplete: 'current-password', required: '' });
    const btn = el('button', { class: 'btn primary', type: 'submit', text: 'Log in' });
    const form = el('form', {
      class: 'login', onsubmit: async e => {
        e.preventDefault(); busy(btn, true, 'Checking');
        try {
          await post('/api/login', { password: pw.value });
          loggedIn = true; connectEvents(); refreshStatus(); route('#/');
        } catch (err) { toast(err.message, true); busy(btn, false, true); pw.focus(); }
      }
    }, [
      el('label', {}, [el('span', { text: 'Password' }), pw]),
      el('div', { class: 'actions' }, [btn])
    ]);
    main.replaceChildren(el('div', { class: 'screen login-screen' }, [
      el('h1', { text: 'Log in' }),
      el('p', { class: 'sub', text: 'The password is in PASSWORD.txt in the Art Lab folder on the server.' }),
      form
    ]));
    pw.focus();
  }

  async function screenCharacters() {
    const list = el('ul', { class: 'list' });
    const path = el('input', { type: 'text', name: 'path', placeholder: '/path/to/pictures', required: '' });
    const name = el('input', { type: 'text', name: 'name', placeholder: 'Taken from the folder when empty' });
    const btn = el('button', { class: 'btn primary', type: 'submit', text: 'Import folder' });
    const form = el('form', {
      onsubmit: async e => {
        e.preventDefault(); busy(btn, true, 'Importing');
        try {
          const r = await post('/api/characters/import', { path: path.value.trim(), name: name.value.trim() || null });
          toast(r.character.name + ': ' + r.added + ' pictures added' + (r.already_there ? ', ' + r.already_there + ' were there already' : '') + '.');
          path.value = ''; name.value = ''; await load();
        } catch (err) { toast(err.message, true); }
        busy(btn, false, true);
      }
    }, [
      el('label', {}, [el('span', { text: 'Folder on the server with the pictures' }), path]),
      el('label', {}, [el('span', { text: 'Name' }), name]),
      el('div', { class: 'actions' }, [btn])
    ]);
    function stepsLine(c) {
      const body = Object.values(c.steps.body).filter(Boolean).length;
      const pose = Object.values(c.steps.pose).filter(Boolean).length;
      const parts = [c.canon_face ? 'main face set' : 'no main face yet'];
      if (body) parts.push('body sheet ' + body + ' of 3');
      if (pose) parts.push('poses ' + pose + ' of 4');
      if (c.model3d) parts.push('3D model');
      return parts.join(', ');
    }
    async function load() {
      const chars = await get('/api/characters');
      list.replaceChildren(...chars.map(c => el('li', {}, [
        c.cover ? el('img', { class: 'thumb', src: '/thumbs/' + c.cover, alt: '', loading: 'lazy' }) : el('div', { class: 'thumb empty', text: 'none' }),
        el('div', { class: 'body' }, [
          el('a', { href: '#/c/' + c.slug, text: c.name }),
          el('div', { class: 'meta', text: c.references + ' references, ' + c.generated + ' made; ' + stepsLine(c) })
        ])
      ])));
      if (!chars.length) list.replaceChildren(el('li', {}, [el('p', { class: 'sub', text: 'No characters yet. Type the folder with the pictures below and press Import folder.' })]));
    }
    room('Characters', 'The people and beings you make pictures of, each with its reference pictures and its steps.', [
      list,
      el('section', {}, [el('h2', { text: 'Add a character' }), form])
    ]);
    await load();
  }

  // one picture tile for a step's results
  function resultTile(a, c, opts) {
    const cap = c.name + (a.label ? ', ' + labelName(a.label).toLowerCase() : '') + ', made ' + when(a.created_at);
    return el('li', {}, [
      el('button', { class: 'view', type: 'button', onclick: () => view(a.id, cap, { refresh: opts.refresh }) }, [el('img', { src: '/thumbs/' + a.id, alt: cap, loading: 'lazy', decoding: 'async' })]),
      a.chosen ? el('span', { class: 'tag', text: opts.chosenText || 'Chosen' }) : null,
      el('div', { class: 'under' }, [
        el('span', { text: when(a.created_at) }),
        a.chosen ? null : el('button', {
          class: 'btn', type: 'button', text: opts.chooseText || 'Choose', onclick: async ev => {
            busy(ev.target, true);
            try { await post('/api/characters/' + encodeURIComponent(c.slug) + '/choose', { asset_id: a.id }); toast((opts.chosenText || 'Chosen') + '.'); opts.refresh(); }
            catch (err) { toast(err.message, true); busy(ev.target, false); }
          }
        })
      ])
    ]);
  }

  async function screenCharacter(slug) {
    let c;
    try { c = await get('/api/characters/' + encodeURIComponent(slug)); }
    catch (err) { room('Character', '', el('p', { class: 'note warn', text: err.message + ' Go back to Characters and pick one from the list.' })); return; }
    const picked = [];
    const refresh = () => screenCharacter(slug).catch(err => toast(err.message, true));
    const isPicture = a => a.role !== 'reference' && a.role !== 'model3d';
    const byStep = s => c.assets.filter(a => isPicture(a) && a.step === s);
    const refs = c.assets.filter(a => a.role === 'reference');
    const faces = byStep('face');
    const bodies = byStep('body');
    const poses = byStep('pose');
    const other = c.assets.filter(a => isPicture(a) && !a.step);
    const modelPreview = c.assets.find(a => a.role === 'model3d' && a.mime.startsWith('image/'));

    // look notes
    const look = el('textarea', { name: 'look', rows: '4', placeholder: 'What ' + c.name + ' looks like, in plain words: body, face or mask, colours, clothes, materials.' });
    look.value = c.look || '';
    const lookBtn = el('button', { class: 'btn primary', type: 'submit', text: 'Save look notes' });
    const lookForm = el('form', {
      onsubmit: async e => {
        e.preventDefault(); busy(lookBtn, true, 'Saving');
        try { await api('PUT', '/api/characters/' + encodeURIComponent(slug) + '/look', { look: look.value }); toast('Look notes saved. New prompts use them.'); refresh(); }
        catch (err) { toast(err.message, true); busy(lookBtn, false, true); }
      }
    }, [
      el('label', {}, [el('span', { text: 'Look notes (the prompts of every step are built from this)' }), look]),
      el('div', { class: 'actions' }, [lookBtn])
    ]);

    // references
    const countLine = el('p', { class: 'sub' });
    const faceBtn = el('button', { class: 'btn primary', type: 'submit', text: 'Make face close-up' });
    function updateCount() {
      countLine.textContent = picked.length ? picked.length + ' of 4 picked, in this order. The first one leads.' : 'Tap 1 to 4 pictures to use them as references for the next step.';
      faceBtn.disabled = picked.length === 0;
      grid.querySelectorAll('.pick').forEach(b => {
        const i = picked.indexOf(b.dataset.id);
        b.setAttribute('aria-pressed', i >= 0 ? 'true' : 'false');
        b.querySelector('.n').textContent = i >= 0 ? String(i + 1) : '';
      });
    }
    const grid = el('ul', { class: 'grid' }, refs.map(a => el('li', {}, [
      el('button', {
        class: 'pick', type: 'button', 'aria-pressed': 'false', 'data-id': a.id, 'aria-label': 'Pick as reference',
        onclick: () => { const i = picked.indexOf(a.id); if (i >= 0) picked.splice(i, 1); else if (picked.length < 4) picked.push(a.id); else toast('Four is the most. Unpick one first.'); updateCount(); }
      }, [el('img', { src: '/thumbs/' + a.id, alt: '', loading: 'lazy', decoding: 'async' }), el('span', { class: 'n', 'aria-hidden': 'true' })]),
      el('div', { class: 'under' }, [el('span', { text: a.width ? a.width + 'x' + a.height : '' }), el('button', { class: 'btn', type: 'button', text: 'View', onclick: () => view(a.id, c.name + ' reference', { refresh }) })])
    ])));
    if (!refs.length) grid.append(el('li', {}, [el('p', { class: 'sub', text: 'No reference pictures yet. Press "Upload pictures" to add some from this phone.' })]));
    const uploadBtn = el('button', { class: 'btn', type: 'button', text: 'Upload pictures', onclick: () => pickFiles(true, async files => {
      toast('Uploading ' + files.length + ' picture' + (files.length > 1 ? 's' : ''));
      try { const r = await uploadFiles(files, c.slug); toast(r.added.length + ' added as references of ' + c.name + '.'); refresh(); }
      catch (err) { toast(err.message, true); }
    }) });

    // step 1: faces
    const prompt = el('textarea', { name: 'prompt', rows: '4' }); prompt.value = c.prompts.face;
    const seed = el('input', { type: 'number', name: 'seed', min: '0', placeholder: 'random' });
    const steps = el('input', { type: 'number', name: 'steps', min: '1', max: '50', value: '4' });
    const faceForm = el('form', {
      onsubmit: async e => {
        e.preventDefault(); busy(faceBtn, true, 'Sending');
        try {
          const job = await post('/api/characters/' + encodeURIComponent(slug) + '/face', {
            refs: picked.slice(), prompt: prompt.value, seed: seed.value ? Number(seed.value) : null, steps: steps.value ? Number(steps.value) : null
          });
          toast('Face close-up started: ' + job.status_line + '.');
          await loadJobs();
        } catch (err) { toast(err.message, true); }
        busy(faceBtn, false, true); faceBtn.disabled = picked.length === 0;
      }
    }, [
      el('label', {}, [el('span', { text: 'What to make (from the look notes; you can change it)' }), prompt]),
      el('div', { class: 'row' }, [el('label', {}, [el('span', { text: 'Seed' }), seed]), el('label', {}, [el('span', { text: 'Steps' }), steps])]),
      el('div', { class: 'actions' }, [faceBtn])
    ]);
    const faceGrid = el('ul', { class: 'grid' }, faces.map(a => resultTile(a, c, { refresh, chooseText: 'Use as main face', chosenText: 'Main face' })));
    if (!faces.length) faceGrid.append(el('li', {}, [el('p', { class: 'sub', text: 'No face close-ups yet. Pick references above and press "Make face close-up".' })]));

    // step 2: main face
    const canon = c.assets.find(a => a.role === 'canon_face');
    const mainFace = canon
      ? el('div', { class: 'main-face' }, [
        el('button', { class: 'view', type: 'button', onclick: () => view(canon.id, c.name + ', main face', { refresh }) }, [el('img', { src: '/thumbs/' + canon.id, alt: c.name + ' main face' })]),
        el('p', { class: 'sub', text: 'This face leads every next step. Press "Use as main face" on another close-up to change it.' })])
      : el('p', { class: 'sub', text: 'Not chosen yet. Make a face close-up in step 1 and press "Use as main face" under the best one.' });

    // step 3: body sheet
    const bodyBtn = el('button', { class: 'btn primary', type: 'button', text: 'Make body sheet (front, side, back)', disabled: !canon, onclick: async ev => {
      busy(ev.target, true, 'Sending');
      try {
        const jobs = await post('/api/characters/' + encodeURIComponent(slug) + '/body', { refs: picked.slice() });
        toast(jobs.length + ' body-sheet jobs started. Each takes about half a minute.');
        await loadJobs();
      } catch (err) { toast(err.message, true); }
      busy(ev.target, false, true);
    } });
    const bodyHelp = el('p', { class: 'sub', text: canon
      ? 'Uses the main face plus the full-body references (picked ones above, or the "full" pictures by name). Then choose the best picture per view.'
      : 'Needs a main face first (step 2).' });
    const bodySections = ['front', 'side', 'back'].map(v => {
      const items = bodies.filter(a => a.label === v);
      return el('div', { class: 'substep' }, [
        el('h3', { text: labelName(v) + (c.steps.body[v] ? ' (chosen)' : '') }),
        items.length ? el('ul', { class: 'grid' }, items.map(a => resultTile(a, c, { refresh }))) : el('p', { class: 'sub', text: 'Nothing yet.' })
      ]);
    });

    // step 4: poses
    const bodyChosen = Object.values(c.steps.body).some(Boolean);
    const poseBtn = el('button', { class: 'btn primary', type: 'button', text: 'Make poses (standing, walking, action, sitting)', disabled: !bodyChosen, onclick: async ev => {
      busy(ev.target, true, 'Sending');
      try {
        const jobs = await post('/api/characters/' + encodeURIComponent(slug) + '/poses', {});
        toast(jobs.length + ' pose jobs started.');
        await loadJobs();
      } catch (err) { toast(err.message, true); }
      busy(ev.target, false, true);
    } });
    const poseHelp = el('p', { class: 'sub', text: bodyChosen ? 'Uses the main face and the chosen body views. Choose the best picture per pose.' : 'Needs at least the chosen front view of the body sheet (step 3).' });
    const poseSections = ['standing', 'walking', 'action', 'sitting'].map(v => {
      const items = poses.filter(a => a.label === v);
      return el('div', { class: 'substep' }, [
        el('h3', { text: labelName(v) + (c.steps.pose[v] ? ' (chosen)' : '') }),
        items.length ? el('ul', { class: 'grid' }, items.map(a => resultTile(a, c, { refresh }))) : el('p', { class: 'sub', text: 'Nothing yet.' })
      ]);
    });

    // 3D
    const threeD = c.model3d
      ? el('div', { class: 'model-row' }, [
        modelPreview ? el('img', { class: 'model-preview', src: '/thumbs/' + modelPreview.id, alt: c.name + ' 3D preview' }) : null,
        el('div', {}, [
          el('p', { class: 'sub', text: 'Light copy of the Meshy model (about 50-70k triangles, 2048 px textures). Loads only when you press the button.' }),
          el('div', { class: 'actions' }, [
            el('button', { class: 'btn primary', type: 'button', text: 'Show in 3D', onclick: () => show3d(c.model3d, c.name, modelPreview && modelPreview.id) }),
            el('a', { class: 'btn', href: '/files/' + c.model3d, download: c.slug + '.glb', text: 'Download GLB' })
          ])
        ])
      ])
      : el('p', { class: 'sub', text: 'No 3D model yet.' });

    const otherGrid = other.length ? el('section', {}, [el('h2', { text: 'Other pictures' }), el('ul', { class: 'grid' }, other.map(a => el('li', {}, [
      el('button', { class: 'view', type: 'button', onclick: () => view(a.id, c.name + ', made ' + when(a.created_at), { refresh }) }, [el('img', { src: '/thumbs/' + a.id, alt: c.name + ' picture', loading: 'lazy' })]),
      el('div', { class: 'under' }, [el('span', { text: when(a.created_at) })])
    ])))]) : null;

    const jobsList = el('ul', { class: 'list' });
    const assetCount = c.assets.length;
    async function loadJobs() {
      const fresh = await get('/api/characters/' + encodeURIComponent(slug));
      renderJobs(jobsList, fresh.jobs, true);
      if (fresh.assets.length !== assetCount) refresh();
    }
    renderJobs(jobsList, c.jobs, true);
    current.onJob = job => { const p = params(job); if (p.character_id === c.id) loadJobs().catch(() => {}); };

    room(c.name, '', [
      el('p', {}, [el('a', { class: 'link inline', href: '#/characters', text: 'All characters' })]),
      el('section', {}, [el('h2', { text: 'Look' }), lookForm]),
      el('section', {}, [el('div', { class: 'head' }, [el('h2', { text: 'Reference pictures' }), uploadBtn]), countLine, grid]),
      el('section', { class: 'step' }, [el('h2', { text: 'Step 1: Face close-ups' }), faceForm, faceGrid]),
      el('section', { class: 'step' }, [el('h2', { text: 'Step 2: Main face' }), mainFace]),
      el('section', { class: 'step' }, [el('h2', { text: 'Step 3: Body sheet' }), bodyHelp, el('div', { class: 'actions' }, [bodyBtn]), ...bodySections]),
      el('section', { class: 'step' }, [el('h2', { text: 'Step 4: Poses' }), poseHelp, el('div', { class: 'actions' }, [poseBtn]), ...poseSections]),
      el('section', {}, [el('h2', { text: '3D model' }), threeD]),
      otherGrid,
      el('section', {}, [el('h2', { text: 'Jobs of ' + c.name }), jobsList])
    ]);
    updateCount();
  }

  function renderJobs(list, jobs, withKind) {
    list.replaceChildren(...jobs.map(j => {
      const p = params(j);
      const actions = el('div', { class: 'actions' });
      if (j.status === 'waiting_ok') actions.append(el('button', {
        class: 'btn primary', type: 'button', text: 'Pause the local model for this job',
        onclick: async ev => { busy(ev.target, true, 'Sending'); try { await post('/api/jobs/' + j.id + '/ok'); toast('OK given. The local model pauses now.'); } catch (err) { toast(err.message, true); busy(ev.target, false, true); } }
      }));
      if (j.status === 'queued' || j.status === 'waiting_ok' || j.status === 'running') actions.append(el('button', {
        class: 'btn', type: 'button', text: 'Cancel',
        onclick: async ev => { busy(ev.target, true); try { await post('/api/jobs/' + j.id + '/cancel'); } catch (err) { toast(err.message, true); busy(ev.target, false); } }
      }));
      const first = j.result_asset_ids && j.result_asset_ids[0];
      const title = (withKind ? kindName(j.kind) + (p.label ? ' (' + labelName(p.label).toLowerCase() + ')' : '') + (p.prompt ? ': ' : '') : '') + ellipsize(p.prompt, 90);
      return el('li', { 'data-job': j.id }, [
        first ? el('button', { class: 'view', type: 'button', style: 'width:64px;flex:none', onclick: () => view(first, p.prompt || kindName(j.kind)) }, [el('img', { class: 'thumb', src: '/thumbs/' + first, alt: 'Result', loading: 'lazy' })])
          : el('div', { class: 'thumb empty', text: j.status === 'running' ? '…' : '' }),
        el('div', { class: 'body' }, [
          el('div', { text: title }),
          el('div', { class: 'status ' + j.status, text: j.status_line }),
          el('div', { class: 'meta', text: when(j.created_at) + (p.seed !== undefined && p.seed !== null ? ', seed ' + p.seed : '') })
        ]),
        actions
      ]);
    }));
    if (!jobs.length) list.replaceChildren(el('li', {}, [el('p', { class: 'sub', text: 'No jobs yet. Make a face close-up on a character page, or a picture under Make.' })]));
  }

  async function screenJobs() {
    const list = el('ul', { class: 'list' });
    async function load() { renderJobs(list, await get('/api/jobs'), true); }
    current.onJob = () => load().catch(() => {});
    room('Jobs', 'Every job on the card, newest first. A job that needs your OK waits here.', [
      list,
      el('p', { class: 'sub' }, ['Whether jobs may pause the local model without asking is under ', el('button', { type: 'button', class: 'link inline', text: 'System, Settings', onclick: () => openDrawer() }), '.'])
    ]);
    await load();
  }

  // ---- Social: every platform, what the user does, what Art Lab does ----------------
  // shortcut: the facts live here and only Twitch has a live status; the next slice moves them to /api/social with
  // the + Add form and the key files
  const PLATFORMS = [
    { name: 'Twitch', live: 'twitch', art: 'Sets title, game and tags when you go live. Shows the chat, and you write back from the Live room. Counts viewers.',
      you: 'Connect Twitch in the Live room, under Setup.', later: 'Your own Twitch app (dev.twitch.tv/console) for clips and longer logins.' },
    { name: 'Discord', key: 'discord', art: 'Posts "Live now" with the link when you start a stream.',
      you: 'In your server: channel settings, Integrations, Webhooks, New Webhook, Copy URL. About a minute.',
      later: 'Nothing more. Reading your Discord chat in the Live room comes later.' },
    { name: 'YouTube', key: 'youtube', art: 'Uploads your reels as Shorts and sets the live title. Uploads stay private until Google checks the app; you switch them to public in one click.',
      you: 'console.cloud.google.com: a new project, turn on "YouTube Data API v3", Google Auth Platform: Get started (External), Audience: add yourself under Test users, then Clients, Create client, type Desktop app. Paste its ID and secret here. About 10 minutes.',
      later: 'Pick a finished reel below and upload it as a private Short. In test mode Google ends the login after 7 days; then click Connect again.' },
    // X bills every post since Feb 2026 (docs.x.com pricing): the user decides
    { name: 'X', keys: 'x', art: 'Posts what you write here, and "Live now" when you start a stream if you switch it on.',
      you: 'An app with Read and Write on the X developer console, then its four keys here. X charges per post from credits you buy there: about 1.5 cents a post, 20 cents when it has a link.' },
    { name: 'Instagram', keys: 'meta', art: 'Posts your reels and photos.',
      you: 'Switch to a Professional account and link it to your Facebook Page. One Meta app covers Instagram and Facebook: the same keys on both cards.' },
    { name: 'Facebook Page', keys: 'meta', art: 'Posts text, videos and reels to your Page (never your private profile).',
      you: 'A Meta app for your Page and Instagram, then its keys here.' },
    { name: 'Matrix', keys: 'matrix', art: 'Your own room for the team: tests and news land here first, before anywhere else.',
      you: 'A bot user for Art Lab, a room it is in, then the room, the homeserver and the bot\'s token here.' },
    { name: 'WhatsApp Channel', art: 'Gets the text and the reel ready to copy. WhatsApp has no official way to post to a Channel.',
      you: 'Post it yourself in WhatsApp on the desktop (web.whatsapp.com works too).' },
    // only if it works from the desktop without the phone. Until TikTok reviews the app, posts stay private.
    { name: 'TikTok', wait: true, keys: 'tiktok', art: 'Posts your reels from the desktop, without the phone.',
      you: 'A TikTok developer app, sent for review (days to weeks); until then every post stays private. Its client key and secret go here.' }
  ];
  // what each card asks for: [field, label, secret]; a secret box is a password box and shows only "saved"
  const KEY_FIELDS = {
    x: [['api_key', 'API Key', true], ['api_secret', 'API Key Secret', true], ['access_token', 'Access Token', true], ['access_secret', 'Access Token Secret', true]],
    meta: [['app_id', 'App ID', false], ['app_secret', 'App Secret', true], ['user_token', 'User access token', true]],
    matrix: [['homeserver', 'Homeserver (https://…)', false], ['room', 'Room ID (!…:…)', false], ['token', 'Bot access token', true]],
    tiktok: [['client_key', 'Client key', false], ['client_secret', 'Client secret', true]],
    unsplash: [['access_key', 'Access Key', true]], pexels: [['api_key', 'API key', true]], pixabay: [['api_key', 'API key', true]]
  };
  function keysBox(platform, have, after) { // after: the room to draw again once saved (Social Media by default)
    const boxes = KEY_FIELDS[platform].map(([f, label, secret]) => {
      const saved = have[f];
      return el('label', { class: 'key' }, [el('span', { text: label + (saved ? ' (saved)' : '') }),
        el('input', { type: secret ? 'password' : 'text', autocomplete: 'off', name: f, value: !secret && saved ? saved : '',
          placeholder: saved ? 'Saved. Paste to replace' : 'Paste here', 'aria-label': label })]);
    });
    const send = async (body, ok) => {
      try { await api('POST', '/api/live/keys/' + platform, body); toast(ok); (after || screenSocial)(); } catch (e) { toast(e.message, true); }
    };
    const any = KEY_FIELDS[platform].some(([f]) => have[f]);
    const one = KEY_FIELDS[platform].length === 1;
    return el('form', { class: 'plat-form keys', onsubmit: e => {
      e.preventDefault();
      send(Object.fromEntries(boxes.map(b => { const i = b.querySelector('input'); return [i.name, i.value]; })), one ? 'The key is saved.' : 'Keys saved.');
    } }, [...boxes, el('div', { class: 'actions' }, [el('button', { type: 'submit', class: 'btn primary', text: one ? 'Save the key' : 'Save keys' }),
      any ? el('button', { type: 'button', class: 'link inline', text: 'Remove', onclick: () => send({ remove: true }, one ? 'The key is removed.' : 'Keys removed.') }) : null])]);
  }
  // the webhook link is a secret: typed as a password, never shown again (the server does not send it back)
  function discordBox(dc) {
    const send = async (body, ok) => {
      try { await api('POST', '/api/live/discord', body); if (ok) toast(ok); screenSocial(); } catch (e) { toast(e.message, true); }
    };
    if (!dc.connected) {
      const link = el('input', { type: 'password', autocomplete: 'off', placeholder: 'Paste the webhook link', 'aria-label': 'Discord webhook link' });
      return el('form', { class: 'plat-form', onsubmit: e => { e.preventDefault(); send({ webhook: link.value }, 'Discord connected.'); } },
        [link, el('button', { type: 'submit', class: 'btn primary', text: 'Connect' })]);
    }
    const tick = el('input', { type: 'checkbox', checked: dc.on_live, onchange: () => send({ on_live: tick.checked }) });
    return el('div', { class: 'plat-form' }, [
      el('label', { class: 'check' }, [tick, el('span', { text: 'Post "Live now" when I start a stream' })]),
      el('div', { class: 'actions' }, [
        el('button', { type: 'button', class: 'btn', text: 'Send a test', onclick: async () => {
          try { toast((await api('POST', '/api/live/discord/test', {})).text); } catch (e) { toast(e.message, true); }
        } }),
        el('button', { type: 'button', class: 'link inline', text: 'Remove', onclick: () => send({ remove: true }, 'Discord removed.') })
      ])
    ]);
  }
  // X bills each call from credits the user buys: every post is their click, "Live now" only when the user switched it on
  function xBox(xs) {
    const send = async (path, body, show) => {
      try { const r = await api('POST', path, body); if (show) toast(r.text); screenSocial(); return r; } catch (e) { toast(e.message, true); }
    };
    const tick = el('input', { type: 'checkbox', checked: xs.on_live, onchange: () => send('/api/live/x', { on_live: tick.checked }) });
    const words = el('textarea', { rows: '3', maxlength: '280', placeholder: 'What should X say?', 'aria-label': 'Post on X' });
    return el('div', { class: 'plat-form' }, [
      xs.user ? el('p', { class: 'sub', text: 'Posting as @' + xs.user + '.' }) : null,
      el('label', { class: 'check' }, [tick, el('span', { text: 'Post "Live now" when I start a stream (about 20 cents each, it has a link)' })]),
      words,
      el('div', { class: 'actions' }, [
        el('button', { type: 'button', class: 'btn primary', text: 'Post on X', onclick: () => send('/api/live/x/post', { text: words.value }, true) }),
        el('button', { type: 'button', class: 'btn', text: 'Check the keys', onclick: () => send('/api/live/x/check', {}, true) })
      ])
    ]);
  }
  // Google refuses sign-in inside app windows: Connect leaves for the browser (the Art Lab window hands it over)
  function youtubeBox(yt) {
    const send = async (body, ok) => {
      try { await api('POST', '/api/live/youtube', body); if (ok) toast(ok); screenSocial(); } catch (e) { toast(e.message, true); }
    };
    const connect = el('button', { type: 'button', class: 'btn primary', text: yt.connected ? 'Connect again' : 'Connect', onclick: async () => {
      try { location.href = (await api('POST', '/api/live/youtube/connect', {})).url; } catch (e) { toast(e.message, true); }
    } });
    const remove = el('button', { type: 'button', class: 'link inline', text: 'Remove', onclick: () => send({ remove: true }, 'YouTube removed.') });
    if (!yt.client) {
      const id = el('input', { type: 'text', autocomplete: 'off', placeholder: 'Client ID', 'aria-label': 'Google client ID' });
      const secret = el('input', { type: 'password', autocomplete: 'off', placeholder: 'Client secret', 'aria-label': 'Google client secret' });
      return el('form', { class: 'plat-form', onsubmit: e => { e.preventDefault(); send({ client_id: id.value, client_secret: secret.value }, 'Saved. Now click Connect.'); } },
        [id, secret, el('button', { type: 'submit', class: 'btn primary', text: 'Save' })]);
    }
    return el('div', { class: 'plat-form' }, [
      el('p', { class: 'sub', text: yt.connected ? 'Signed in' + (yt.channel ? ' as ' + yt.channel : '') + '.' : 'Client saved. Connect opens Google in your browser; allow it there.' }),
      el('div', { class: 'actions' }, [connect, remove]),
      yt.connected ? shortBox() : null
    ]);
  }
  // a finished reel from the reel builder goes up as a private Short; the user makes it public in YouTube Studio
  function shortBox() {
    const box = el('div', { class: 'shorts' }, [el('p', { class: 'sub', text: 'Looking for finished reels…' })]);
    get('/api/live/youtube/reels').then(({ reels: all }) => {
      const reels = toolReels() ? all : all.filter(r => !r.reel); // a Reel Builder reel has no number
      if (!reels.length) { box.replaceChildren(el('p', { class: 'sub', text: 'No finished reels yet (Desktop, ART LAB, Finished_Reels).' })); return; }
      const name = r => reelName(r) + (r.uploaded ? ' (on YouTube)' : '');
      const pick = el('select', { 'aria-label': 'Reel' }, reels.map((r, i) => el('option', { value: i, text: name(r) })));
      const title = el('input', { type: 'text', maxlength: 100, 'aria-label': 'Title on YouTube' });
      const desc = el('textarea', { rows: '3', 'aria-label': 'Description on YouTube' });
      const done = el('p', { class: 'sub', role: 'status' });
      const go = el('button', { type: 'submit', class: 'btn primary', text: 'Upload as private Short' });
      const fill = () => {
        const r = reels[+pick.value];
        title.value = r.title || ''; desc.value = r.summary || '';
        go.disabled = !!r.uploaded;
        done.replaceChildren(...(r.uploaded ? ['Already uploaded. ', el('a', { href: 'https://studio.youtube.com/video/' + r.uploaded + '/edit', target: '_blank', rel: 'noopener', text: 'Open in YouTube Studio' })] : []));
      };
      pick.addEventListener('change', fill);
      fill();
      box.replaceChildren(el('form', { class: 'plat-form', onsubmit: async e => {
        e.preventDefault();
        const r = reels[+pick.value];
        busy(go, true, 'Uploading');
        try {
          const v = await api('POST', '/api/live/youtube/upload', { file: r.file, title: title.value, description: desc.value });
          r.uploaded = v.id; pick.selectedOptions[0].textContent = name(r);
          done.replaceChildren('Uploaded as private. ', el('a', { href: v.studio, target: '_blank', rel: 'noopener', text: 'Open in YouTube Studio' }), ' to make it public.');
          busy(go, false, true); go.disabled = true;
        } catch (err) { toast(err.message, true); busy(go, false, true); if (/Connect/.test(err.message)) screenSocial(); }
      } }, [pick, title, desc, el('div', { class: 'actions' }, [go]), done]));
    }, () => box.replaceChildren(el('p', { class: 'sub', text: 'The reel list did not load.' })));
    return box;
  }
  // Google sends the browser back to http://127.0.0.1:8642/?code=…&state=…: hand the code over, then show Social
  async function googleCameBack() {
    const q = new URLSearchParams(location.search);
    if (!q.get('state')) return;
    history.replaceState(null, '', '/#/social');
    try {
      const v = await api('POST', '/api/live/youtube/callback', { code: q.get('code'), state: q.get('state'), error: q.get('error') });
      toast('YouTube connected' + (v.channel ? ': ' + v.channel : '') + '. You can close this tab.');
    } catch (e) { toast(e.message, true); }
  }
  async function screenSocial() {
    let st = {}, dc = null, yt = null, keys = null, xs = null;
    try { st = await get('/api/live/status'); dc = await get('/api/live/discord'); yt = await get('/api/live/youtube'); keys = await get('/api/live/keys'); xs = await get('/api/live/x'); } catch (e) { /* Live room off: every card shows its setup step */ }
    const card = p => {
      const on = (p.live && st[p.live] && st[p.live].connected) || (p.key === 'discord' && dc && dc.connected) || (p.key === 'youtube' && yt && yt.connected)
        || (p.keys === 'x' && xs && xs.keys && !!xs.user); // X: connected once the keys passed a check
      const saved = p.keys && keys && KEY_FIELDS[p.keys].every(([f]) => keys[p.keys][f]);
      const state = on ? ['on', 'Connected'] : saved ? ['wait', 'Keys saved'] : p.wait ? ['wait', 'Later'] : ['todo', 'Your step first'];
      return el('article', { class: 'plat glass' }, [
        el('div', { class: 'plat-head' }, [el('h2', { text: p.name }), el('span', { class: 'plat-state ' + state[0] }, [el('i', { 'aria-hidden': 'true' }), state[1]])]),
        el('dl', {}, [
          el('dt', { text: 'Art Lab does' }), el('dd', { text: p.art }),
          el('dt', { text: on ? 'Next' : 'You do' }), el('dd', { text: on ? (p.later || p.you) : p.you })
        ]),
        p.key === 'discord' && dc ? discordBox(dc) : null,
        p.key === 'youtube' && yt ? youtubeBox(yt) : null,
        p.keys === 'x' && xs && xs.keys ? xBox(xs) : null,
        p.keys && keys ? keysBox(p.keys, keys[p.keys]) : null
      ]);
    };
    room('Social Media', 'Every platform in one place. Nothing is posted without you.', el('div', { class: 'plats' }, PLATFORMS.map(card)), 'social');
  }

  // ---- the studios' first rooms ------
  const shelfUrl = (studio, f) => '/api/shelf/' + studio + '/file?path=' + encodeURIComponent(f.path);
  const kb = n => n > 1048576 ? (n / 1048576).toFixed(1) + ' MB' : Math.max(1, Math.round(n / 1024)) + ' KB';
  // A room: the large title and the first sentence of `sub` in the header, the rest of `sub` and `body` (an element,
  // a list of them or null) under the tabs. The header carries one sentence.
  function room(title, sub, body, cls) {
    const i = (sub || '').search(/[.!?]\s+(?=[A-Z0-9"“])/);
    const line = i < 0 ? sub || '' : sub.slice(0, i + 1), rest = i < 0 ? '' : sub.slice(i + 1).trim();
    document.getElementById('rtitle').textContent = title;
    document.getElementById('rline').textContent = line;
    main.replaceChildren(el('div', { class: 'screen' + (cls ? ' ' + cls : '') }, [rest ? el('p', { class: 'sub lead', text: rest }) : null].concat(body)));
  }
  async function screenSongs() {
    const s = await get('/api/shelf/music');
    room('Songs', s.files.length ? 'Your ' + s.files.length + ' songs from the stream music and the song folders in ' + s.folder + '. Play one here.'
      : 'No songs in ' + s.folder + ' yet. Songs in the stream music folder and in the song_dirs of the config show up here.',
      s.files.length ? el('ul', { class: 'plain shelf' }, s.files.map(f => el('li', {}, [
        el('span', { class: 'name', text: f.path.replace(/\.[^.]+$/, '') }), el('span', { class: 'meta', text: kb(f.size) }),
        el('button', { type: 'button', class: 'btn', text: 'Play', 'aria-label': 'Play ' + f.path, onclick: () => playSong(f.path.replace(/\.[^.]+$/, ''), shelfUrl('music', f)) })]))) : null);
  }
  // One player for the whole app, outside the pages, so a song keeps playing when the user leaves Songs.
  let songBar = null;
  function playSong(name, url) {
    if (!songBar) {
      const audio = el('audio', { controls: true, preload: 'auto', 'aria-label': 'Song player' });
      const title = el('span', { class: 'name' });
      const close = el('button', { type: 'button', class: 'btn', text: 'Close', onclick: () => { audio.pause(); songBar.hidden = true; } });
      songBar = el('div', { class: 'songbar', role: 'region', 'aria-label': 'Now playing' }, [title, audio, close]);
      songBar.audio = audio; songBar.title_ = title;
      document.body.append(songBar);
    }
    songBar.hidden = false; songBar.title_.textContent = name;
    songBar.audio.src = url; songBar.audio.play().catch(() => toast('The song did not start.', true));
  }
  // reels and their making in Video, apart from Live. The finished reels, newest first.
  async function screenReels() {
    const s = await get('/api/shelf/reels');
    const all = s.files.sort((a, b) => b.mtime - a.mtime || a.path.localeCompare(b.path));
    const tool = el('input', { type: 'checkbox' });
    tool.checked = toolReels();
    tool.addEventListener('change', () => { try { localStorage.setItem('artlab-tool-reels', tool.checked ? '1' : '0'); } catch (e) { /* not saved: fine */ } screenReels(); });
    const reels = tool.checked ? all : all.filter(f => /^Reel_\d{8}_/.test(f.path)); // the Reel Builder's names
    room('Reels', reels.length ? 'Your ' + reels.length + ' finished reels in ' + s.folder + ', newest first.'
      : all.length ? 'The reels in ' + s.folder + ' are all from the reels tool. Tick the box to show them.'
      : 'No finished reels in ' + s.folder + ' yet. The reels you build show up here.',
      el('div', {}, [el('label', { class: 'check' }, [tool, el('span', { text: 'Show the reels from the reels tool' })]),
        reels.length ? el('ul', { class: 'plain reels' }, reels.map(f => el('li', {}, [
          el('video', { controls: true, preload: 'metadata', playsinline: true, src: shelfUrl('reels', f) + '#t=0.5', 'aria-label': 'Play ' + f.path }),
          el('span', { class: 'name', text: f.path.replace(/\.mp4$/i, '') }),
          el('span', { class: 'meta', text: when(f.mtime) + ', ' + kb(f.size) })]))) : null]));
  }
  // ---- Search: a free picture before making one (stock.rs) -------------------------------------
  // The thumbnails load straight from each site (Unsplash requires it); saving downloads the full picture to the server.
  const KEY_SITES = [['unsplash', 'Unsplash', 'https://unsplash.com/developers'], ['pexels', 'Pexels', 'https://www.pexels.com/api/'], ['pixabay', 'Pixabay', 'https://pixabay.com/api/docs/']];
  const SEARCH_SITES = {
    images: [['Openverse', 'https://openverse.org'], ['The Met', 'https://www.metmuseum.org'], ['Wikimedia Commons', 'https://commons.wikimedia.org'],
      ['Unsplash', 'https://unsplash.com/?utm_source=art_lab&utm_medium=referral'], ['Pexels', 'https://www.pexels.com'], ['Pixabay', 'https://pixabay.com']],
    '3d': [['Poly Haven', 'https://polyhaven.com']]
  };
  const names = l => l.length > 1 ? l.slice(0, -1).join(', ') + ' and ' + l[l.length - 1] : l.join('');
  const outLink = (href, text) => el('a', { href, target: '_blank', rel: 'noopener noreferrer', text });
  async function screenSearch(area) {
    const here = current.name;
    const words = el('input', { type: 'search', required: true, maxlength: '100', placeholder: area === '3d' ? 'An old brick wall' : 'A lantern in the rain', 'aria-label': 'What to search for' });
    const go = el('button', { type: 'submit', class: 'btn primary', text: 'Search' });
    const said = el('p', { class: 'sub', role: 'status' });
    const grid = el('ul', { class: 'grid stock' });
    const more = el('button', { type: 'button', class: 'btn', text: area === '3d' ? 'Show more' : 'Show more pictures', hidden: true, onclick: () => ask(true) });
    let q = '', page = 1;
    const save = h => async ev => {
      busy(ev.target, true, 'Saving');
      try {
        const r = await post('/api/stock/save', { service: h.service, id: h.id });
        toast(r.existed ? 'This picture is already in the gallery.' : 'Saved to the gallery with its credit.');
        ev.target.textContent = 'In the gallery';
      } catch (err) { toast(err.message, true); busy(ev.target, false, true); }
    };
    const tile = h => el('li', {}, [
      el('img', { src: h.thumb, alt: h.title || 'A picture from ' + h.site, loading: 'lazy', decoding: 'async', referrerpolicy: 'no-referrer' }),
      el('p', { class: 'meta' }, [h.title ? ellipsize(h.title, 70) : 'Untitled', el('br'),
        h.author ? 'By ' : 'On ', h.author ? (h.author_url ? outLink(h.author_url, h.author) : h.author) : '', (h.author ? ' on ' : '') + h.site + '.', el('br'),
        h.licence + '.']),
      el('div', { class: 'under' }, [el('a', { class: 'btn', href: h.page, target: '_blank', rel: 'noopener noreferrer', text: 'Open the page' }),
        h.full ? el('button', { type: 'button', class: 'btn', text: 'Save to the gallery', onclick: save(h) }) : null])
    ]);
    async function ask(next) {
      page = next ? page + 1 : 1;
      busy(go, true, 'Searching'); more.disabled = true;
      try {
        const r = await get('/api/stock/search?area=' + area + '&page=' + page + '&q=' + encodeURIComponent(q));
        if (current.name !== here) return;
        if (!next) grid.replaceChildren();
        grid.append(...r.results.map(tile));
        const failed = r.services.filter(x => x.state === 'failed').map(x => x.name);
        said.textContent = [r.results.length ? '' : next ? 'There is nothing more for these words.' : 'Nothing was found for these words. Try other words.',
          failed.length ? names(failed) + ' did not answer this time.' : ''].filter(Boolean).join(' ');
        more.hidden = !r.results.length;
      } catch (err) { toast(err.message, true); }
      busy(go, false, true); more.disabled = false;
    }
    const form = el('form', { class: 'builder', onsubmit: e => { e.preventDefault(); q = words.value.trim(); if (q) ask(false); } },
      [words, el('div', { class: 'actions' }, [go])]);
    const sites = SEARCH_SITES[area];
    const credits = el('p', { class: 'sub' }, [area === '3d' ? 'The textures, skies and models come from ' : 'The pictures come from ',
      ...sites.flatMap(([n, href], i) => [i ? (i === sites.length - 1 ? ' and ' : ', ') : '', outLink(href, n)]),
      area === '3d' ? '. Art Lab is not made or endorsed by Poly Haven.' : '. Each picture has its own licence, and Art Lab is not made or endorsed by any of these sites.']);
    let keyCard = null, off = '';
    if (area === 'images') {
      const keys = await get('/api/live/keys').catch(() => null);
      const missing = KEY_SITES.filter(([k]) => !(keys && Object.values(keys[k] || {}).some(Boolean))).map(([, n]) => n);
      off = !missing.length ? '' : missing.length === 1 ? missing[0] + ' is off until you save its free key below, which you get on the ' + missing[0] + ' developer page.'
        : names(missing) + ' are off until you save a free key for each below, which you get on the developer page of each site.';
      keyCard = el('section', { class: 'social' }, [el('h2', { text: 'Keys for more pictures' }),
        keys ? el('div', { class: 'plats' }, KEY_SITES.map(([k, n, href]) => el('article', { class: 'plat glass' }, [
          el('div', { class: 'plat-head' }, [el('h2', { text: n })]),
          el('p', { class: 'sub' }, [outLink(href, 'Get a free key on the ' + n + ' developer page'), '.']),
          keysBox(k, keys[k], () => screenSearch(area))])))
          : el('p', { class: 'sub', text: 'Saving keys works only on the Art Lab computer itself, with the Live room on.' })]);
    }
    if (current.name !== here) return;
    room('Search', (area === '3d' ? 'Find free textures, skies and 3D models on Poly Haven. Open the page of one to download its files.'
      : 'Find a free picture to use before you make one. Art Lab asks Openverse, The Met, Wikimedia Commons, Unsplash, Pexels and Pixabay at the same time. Save to the gallery downloads the picture with its credit.') + (off ? ' ' + off : ''),
      el('div', {}, [form, said, grid, more, credits, keyCard]));
    words.focus();
  }

  // their list of free and human made sources, kept where the work happens. `where` picks the area.
  const SOURCES = [
    { where: 'images', group: 'Free stock photos', items: [
      ['Unsplash', 'https://unsplash.com', 'Moody editorial, architecture and lifestyle photos. Use the free library, not Unsplash+.'],
      ['Pexels', 'https://www.pexels.com', 'Modern commercial, tech and portrait photos.'],
      ['Kaboompics', 'https://kaboompics.com', 'Whole matching photo sessions with a colour palette for each.'],
      ['Burst', 'https://burst.shopify.com', 'Product and shop backgrounds.'],
      ['Pixabay', 'https://pixabay.com', 'Cut out objects, vector graphics and illustrations.']] },
    { where: 'video', group: 'Free stock video', items: [
      ['Pexels Video', 'https://www.pexels.com/videos/', '4K clips, also upright ones for reels.'],
      ['Coverr', 'https://coverr.co', 'Cinematic aerials and background clips. No credit needed.'],
      ['Mixkit', 'https://mixkit.co', 'Video clips, sound effects, music and transitions.'],
      ['Videvo', 'https://www.videvo.net', 'Overlays such as fire, dust and screen elements. Filter by royalty free.']] },
    { where: 'images', group: 'Public domain art and archives', items: [
      ['Public Work', 'https://public.work', 'More than 100,000 copyright free pictures from museums and libraries.'],
      ['Smithsonian Open Access', 'https://www.si.edu/openaccess', 'Museum pictures and scans you may remix and print.'],
      ['Rijksstudio', 'https://www.rijksmuseum.nl/en/rijksstudio', 'Master paintings and drawings in very high resolution.'],
      ['Internet Archive', 'https://archive.org', 'Old films, sound and print, much of it public domain.'],
      ['Prelinger Archives', 'https://archive.org/details/prelinger', 'Industrial and educational films from the 1920s to the 1980s.']] },
    { where: 'images', group: 'Visual research', items: [
      ['Are.na', 'https://www.are.na', 'Collections by designers. No ads and no feed.'],
      ['CARI', 'https://cari.institute/aesthetics', 'An archive of visual styles from the 1960s until today.'],
      ['Cosmos', 'https://www.cosmos.so', 'A quiet board for creative directors and designers.'],
      ['Same Energy', 'https://same.energy', 'Finds pictures by composition, light and mood.']] },
    { where: 'video', group: 'Film stills', items: [
      ['ShotDeck', 'https://shotdeck.com', 'Film stills you can search by lens, light and colour.'],
      ['Film-Grab', 'https://film-grab.com', 'Film stills for storyboards.']] },
    { where: 'images', group: 'Human made art and design', items: [
      ['Cara', 'https://cara.app', 'Illustrators and concept artists. No generated pictures.'],
      ['ArtStation', 'https://www.artstation.com', 'Game art and 3D. Switch on the filter that hides generated work.'],
      ['Behance', 'https://www.behance.net', 'Full case studies for brands, packaging and type.'],
      ['Designspiration', 'https://www.designspiration.com', 'Search by up to five colours.'],
      ['Fubiz', 'https://www.fubiz.net', 'New installations, sculpture and craft.'],
      ['Booooooom', 'https://www.booooooom.com', 'New painters and photographers.'],
      ['Colossal', 'https://www.thisiscolossal.com', 'Sculpture, craft and installations.']] },
    { where: 'fashion', group: 'Fashion and garments', items: [
      ['Tagwalk', 'https://www.tagwalk.com', 'Every runway show, searchable by fabric, shape and colour.'],
      ['Vogue Runway', 'https://www.vogue.com/fashion-shows', 'Runway collections by season.'],
      ['Sabukaru', 'https://sabukaru.online', 'Japanese streetwear and techwear, in depth.'],
      ['ArchivePDF', 'https://archivepdf.net', 'Scanned fashion magazines.'],
      ['Grailed', 'https://www.grailed.com', 'Close photos of stitching, washes and hardware in the listings.'],
      ['V&A Collections', 'https://www.vam.ac.uk/collections', 'Historic clothing, armour and tailoring in high resolution.'],
      ['The Met Costume Institute', 'https://www.metmuseum.org/departments/the-costume-institute', 'Seven centuries of fashionable dress from the museum\'s collection.']] },
    { where: '3d', group: 'Free 3D models, textures and light', items: [
      ['Poly Haven', 'https://polyhaven.com', 'Models, textures and sky lights. Free for any use, no credit needed.'],
      ['ambientCG', 'https://ambientcg.com', 'More than 2,000 seamless materials. Free for any use.'],
      ['Sketchfab', 'https://sketchfab.com/features/free-3d-models', 'Scans, characters and props. Filter by downloadable and by licence.'],
      ['Smithsonian 3D', 'https://3d.si.edu', 'Scans of artefacts, skeletons and spacecraft. Public domain.'],
      ['NASA 3D Resources', 'https://github.com/nasa/NASA-3D-Resources', 'Spacecraft and space models. A copy is on the big disk.']] },
    { where: '3d', group: 'Large 3D libraries', items: [
      ['NVIDIA SimReady', 'https://huggingface.co/datasets/nvidia/simready-assets', 'Objects with mass, friction and collision shapes. A copy is downloading to the big disk.'],
      ['Objaverse-XL', 'https://github.com/allenai/objaverse-xl', 'More than 10 million 3D objects.'],
      ['Objaverse on Hugging Face', 'https://huggingface.co/datasets/allenai/objaverse', 'The first Objaverse set with more than 800,000 objects, ready to download.'],
      ['PartNet-Mobility', 'https://huggingface.co/datasets/sapien-sim/PartNetMobility', 'More than 2,000 objects with working joints, such as doors and drawers.'],
      ['SAPIEN', 'https://github.com/haosulab/SAPIEN', 'The simulator that loads the PartNet-Mobility objects.'],
      ['Thingi10K', 'https://github.com/Thingi10K/Thingi10K', '10,000 printable models.'],
      ['ABC Dataset', 'https://github.com/deep-geometry/abc-dataset', 'A million CAD models.']] },
    { where: '3d', group: 'Robots and simulation', items: [
      ['MuJoCo Menagerie', 'https://github.com/google-deepmind/mujoco_menagerie', 'Tuned robot models: arms, hands, walkers. A copy is on the big disk.'],
      ['MuJoCo scanned objects', 'https://github.com/kevinzakka/mujoco_scanned_objects', '1,030 scanned household items a robot arm can grasp. A copy is on the big disk.'],
      ['Robot Descriptions', 'https://github.com/robot-descriptions/robot_descriptions.py', 'More than 200 robot models through one Python package.'],
      ['RoboCasa', 'https://github.com/robocasa/robocasa', 'Kitchens and household scenes for training robots.'],
      ['Genesis', 'https://github.com/Genesis-Embodied-AI/genesis-world', 'A physics engine for rigid bodies, liquids and soft robots.']] }
  ];
  const SOURCE_INTROS = {
    images: 'Free photos, public domain art and places to look for ideas.',
    video: 'Free video clips and film stills for storyboards.',
    fashion: 'Runway shows, magazine scans and historic clothing to study garments up close.',
    '3d': 'Free 3D models, large libraries and robot models.'
  };
  function screenSources(where) {
    const groups = SOURCES.filter(s => s.where === where);
    room('Sources', SOURCE_INTROS[where] + ' Each link opens in a new tab. Read the licence on the page before you publish something made with it.',
      el('div', {}, groups.map(g => el('section', {}, [el('h2', { text: g.group }),
        el('ul', { class: 'plain shelf sources' }, g.items.map(([name, url, what]) => el('li', {}, [
          el('a', { class: 'name', href: url, target: '_blank', rel: 'noopener noreferrer', text: name }),
          el('span', { class: 'meta', text: what })])))]))));
  }

  // posts planned for later (live/schedule.rs). Without a reel the text goes to X; with one, the reel goes
  // to YouTube as a private Short with the text as its title, through the same calls as the buttons on Social Media.
  async function screenSchedule() {
    const here = current.name;
    let s;
    try { s = await get('/api/live/schedule'); } catch (e) { room('Schedule', 'Planning posts works only on the Art Lab computer itself, with the Live room on.', null); return; }
    const reels = (await get('/api/live/youtube/reels').catch(() => ({ reels: [] }))).reels.filter(r => !r.uploaded && (toolReels() || !r.reel));
    const again = () => { if (current.name === here) screenSchedule(); };
    const text = el('textarea', { rows: '3', maxlength: '280', required: true, placeholder: 'What should the post say?', 'aria-label': 'Text of the post' });
    const reel = el('select', { 'aria-label': 'Reel' }, [el('option', { value: '', text: 'No reel, post the text on X' })]
      .concat(reels.map(r => el('option', { value: r.file, text: reelName(r) }))));
    const at = el('input', { type: 'datetime-local', required: true, 'aria-label': 'Date and time of the post' });
    const go = el('button', { type: 'submit', class: 'btn primary', text: 'Add to the schedule' });
    const need = el('p', { class: 'sub', role: 'status' });
    const check = () => {
      const yt = !!reel.value, ready = yt ? s.youtube : s.x;
      text.maxLength = yt ? 100 : 280; // a YouTube title holds 100 letters, a post on X 280
      need.textContent = ready ? '' : yt ? 'Connect YouTube on its card in Social Media before you plan a reel.'
        : 'Save the four X keys on the X card in Social Media before you plan a post for X.';
      go.disabled = !ready;
    };
    reel.addEventListener('change', check);
    check();
    const form = el('form', { class: 'builder', onsubmit: async e => {
      e.preventDefault();
      const t = new Date(at.value).getTime(); // datetime-local is the browser's local time; the server keeps UTC seconds
      if (!(t > 0)) { toast('Pick a date and a time.', true); return; }
      busy(go, true, 'Adding');
      try { await post('/api/live/schedule', { text: text.value, file: reel.value, at: Math.floor(t / 1000) }); toast('Added to the schedule.'); again(); }
      catch (err) { toast(err.message, true); busy(go, false, true); check(); }
    } }, [text, el('label', { class: 'time' }, ['Reel', reel]), el('label', { class: 'time' }, ['When', at]), need, el('div', { class: 'actions' }, [go])]);
    const day = ts => new Date(ts * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
    const where = p => p.target === 'x' ? 'X' : 'YouTube as a private Short';
    const say = p => ({
      waiting: 'This goes to ' + where(p) + ' on ' + day(p.at) + '.',
      sending: 'Art Lab is sending this to ' + where(p) + ' now.',
      posted: 'This went to ' + where(p) + ' on ' + day(p.at) + '.'
    })[p.state] || p.note;
    const end = p => p.state === 'waiting'
      ? el('button', { type: 'button', class: 'btn', text: 'Remove', 'aria-label': 'Remove the post planned for ' + day(p.at), onclick: async ev => {
        busy(ev.target, true, 'Removing');
        try { await api('DELETE', '/api/live/schedule/' + p.id); again(); } catch (err) { toast(err.message, true); busy(ev.target, false, true); }
      } })
      : p.state === 'posted' && /^https:\/\//.test(p.note) ? el('a', { href: p.note, target: '_blank', rel: 'noopener', text: p.target === 'x' ? 'Open the post' : 'Open it in YouTube Studio' }) : null;
    const posts = s.posts.sort((a, b) => b.at - a.at);
    room('Schedule', 'Plan a post for later. Without a reel, the text goes to X. With a reel, Art Lab uploads the reel to YouTube as a private Short and the text becomes its title. Art Lab must be running at that time, and it does not send a post that is more than an hour late.',
      el('div', {}, [form,
        el('h2', { text: 'Planned posts' }),
        posts.length ? el('ul', { class: 'plain shelf' }, posts.map(p => el('li', {}, [
          el('span', { class: 'name', text: p.file ? p.file.replace(/\.mp4$/i, '') + ' · ' + p.text : p.text }),
          el('span', { class: 'meta', text: say(p) }), end(p)]))) : el('p', { class: 'sub', text: 'Nothing is planned yet.' })]));
  }
  // One reel from a part of a recording, made in the background on the server (live/reel.rs, reel_quick.py).
  const secs = v => { const p = String(v).trim().split(':'); return p.some(x => x.trim() === '' || !(Number(x) >= 0)) ? NaN : p.reduce((a, x) => a * 60 + Number(x), 0); };
  const clock = t => { t = Math.max(0, Math.floor(t)); const h = Math.floor(t / 3600), m = Math.floor(t / 60) % 60, s = String(t % 60).padStart(2, '0'); return h ? h + ':' + String(m).padStart(2, '0') + ':' + s : m + ':' + s; };
  async function screenReelBuilder() {
    const here = current.name;
    const [recs, st, list] = await Promise.all([get('/api/shelf/recordings'), get('/api/live/reel').catch(() => null), get('/api/live/moments').catch(() => [])]);
    const files = recs.files.sort((a, b) => b.mtime - a.mtime);
    if (!files.length) { room('Reel Builder', 'No recordings yet. Videos in ' + recs.folder + ' show up here.', null); return; }
    if (!st) { room('Reel Builder', 'The Reel Builder works only on the Art Lab computer itself, with the Live room on.', null); return; }
    // good moments found in the transcripts of the user's lives (only for recordings saved on this PC), the newest live first
    const have = list.map(mo => ({ mo, file: files.find(f => f.path.includes(mo.id)) })).filter(x => x.file)
      .sort((a, b) => (+b.mo.id - +a.mo.id) || a.mo.start - b.mo.start);
    const pick = el('select', { 'aria-label': 'Recording' }, files.map(f => el('option', { value: f.path, text: f.path.replace('/', ': ') + ' (' + kb(f.size) + ')' })));
    const video = el('video', { controls: true, preload: 'metadata', playsinline: true, 'aria-label': 'The picked recording, as the reel will frame it' });
    const runs = el('small');
    video.addEventListener('loadedmetadata', () => { const d = video.duration; runs.textContent = !isFinite(d) ? '' : d >= 3600 ? Math.floor(d / 3600) + ' h ' + Math.floor(d / 60) % 60 + ' min' : d >= 60 ? Math.floor(d / 60) + ' min' : Math.round(d) + ' s'; });
    pick.addEventListener('change', () => { video.src = shelfUrl('recordings', { path: pick.value }); });
    const start = el('input', { type: 'text', inputmode: 'numeric', value: '0:00', 'aria-label': 'Start, minutes and seconds' });
    const end = el('input', { type: 'text', inputmode: 'numeric', value: '0:30', 'aria-label': 'End, minutes and seconds' });
    const length = el('small'), timeMsg = el('p', { class: 'sub', role: 'status' });
    const timeHint = 'Write the start and the end in minutes and seconds, for example 1:30.';
    const sayLength = () => {
      const d = secs(end.value) - secs(start.value);
      length.textContent = d > 0 ? (d < 60 ? d + ' s' : clock(d)) : '';
      timeMsg.textContent = isNaN(d) ? timeHint : d > 0 ? '' : 'The end must come after the start.';
    };
    [start, end].forEach(i => i.addEventListener('input', sayLength));
    const mark = (input, text) => el('button', { type: 'button', class: 'btn', text, onclick: () => { input.value = clock(video.currentTime); sayLength(); } });
    const title = el('input', { type: 'text', maxlength: 80, required: true, placeholder: 'The title on the reel', 'aria-label': 'Title on the reel' });
    const shown = el('em', { class: 'ttl', 'aria-hidden': 'true' });
    title.addEventListener('input', () => { shown.textContent = title.value; });
    const picture = el('select', { 'aria-label': 'Picture' }, [['whole', 'Whole picture'], ['left', 'Left half'], ['right', 'Right half'], ['middle', 'Middle']]
      .map(([value, text]) => el('option', { value, text })));
    // the preview frames the recording as the reel will (reel_quick.py: the title on top, the picture or a half of it)
    const prev = el('div', { class: 'prev', 'data-picture': 'whole' }, [video, shown]);
    picture.addEventListener('change', () => { prev.dataset.picture = picture.value; });
    const goText = el('span', { text: 'Build the reel' });
    const go = el('button', { type: 'submit', class: 'btn primary build', 'aria-keyshortcuts': 'Control+Enter' }, [goText, el('kbd', { text: 'Ctrl' }), el('kbd', { text: 'Enter' })]);
    const state = el('div', { class: 'reel-state', role: 'status' });
    function show(s) {
      const b = s && s.build;
      go.disabled = !!(s && s.running);
      if (!b) state.replaceChildren();
      else if (s.running) state.replaceChildren(el('p', { class: 'sub', text: b.title + ': ' + b.step + (b.pct ? ' (' + b.pct + ' %)' : '') + '…' }));
      else if (b.done) state.replaceChildren(el('p', { class: 'sub' }, ['“' + b.title + '” is ready' + (b.words ? '' : ', without captions because Art Lab heard no speech') + '. It is in ', el('a', { href: '#/reels', text: 'Reels' }), '.']),
        el('video', { controls: true, preload: 'metadata', playsinline: true, src: shelfUrl('reels', { path: b.file }) + '#t=0.5', 'aria-label': 'Play ' + b.file }));
      else state.replaceChildren(el('p', { class: 'note warn', text: b.title + ': ' + (b.error || 'The build stopped before the end.') }));
    }
    async function poll() {
      while (current.name === here) {
        let s;
        try { s = await get('/api/live/reel'); } catch (e) { return; }
        if (current.name !== here) return;
        show(s);
        if (!s.running) return;
        await new Promise(r => setTimeout(r, 2000));
      }
    }
    const field = (name, ctl, small) => [el('span', { class: 'lab', 'aria-hidden': 'true', text: name }), el('div', { class: 'v' }, [ctl, small || null])];
    const form = el('form', { class: 'builder', 'aria-label': 'The reel', onsubmit: async e => {
      e.preventDefault();
      const a = secs(start.value), b = secs(end.value);
      if (isNaN(b - a)) { toast(timeHint, true); return; }
      if (!(b > a)) { toast('The end must come after the start.', true); return; }
      if (!title.value.trim()) { toast('Give the reel a title first.', true); title.focus(); return; }
      go.disabled = true; goText.textContent = 'Starting';
      try { await api('POST', '/api/live/reel', { path: pick.value, start: a, end: b, title: title.value, picture: picture.value }); poll(); }
      catch (err) { toast(err.message, true); go.disabled = false; }
      goText.textContent = 'Build the reel';
    } }, [
      el('p', { class: 'lab', text: 'Preview' }), prev,
      el('div', { class: 'ikv' }, [
        ...field('Recording', pick, runs),
        ...field('Start, end', el('span', { class: 'span' }, [start, el('span', { class: 'to', text: 'to' }), end]), length),
        el('span'), el('div', { class: 'actions' }, [mark(start, 'Start at the video time'), mark(end, 'End at the video time')]),
        ...field('Title', title),
        ...field('Picture', picture),
        ...field('Loudness', el('span', { text: '-14 LUFS' }), el('small', { text: 'every reel' }))]),
      timeMsg, go, state,
      el('p', { class: 'sub', text: 'Art Lab puts the title on top and captions of what is said below. When the text on screen is too small, pick a half under Picture. A reel of 30 seconds takes about half a minute. It never builds while OBS streams or records.' })]);
    // one click fills the form; the recording's own title stays out (the stream is public and it may name products)
    const day = p => { const m = p.match(/\/(\d{4})(\d\d)(\d\d) /); return m ? new Date(+m[1], m[2] - 1, +m[3]).toLocaleDateString('en-GB', { day: 'numeric', month: 'short' }) : ''; };
    let chosen = null;
    const use = (row, { mo, file }) => {
      if (chosen) { chosen.row.classList.remove('on'); chosen.btn.classList.remove('primary'); chosen.btn.textContent = 'Use this'; }
      const btn = row.querySelector('.btn'); chosen = { row, btn };
      row.classList.add('on'); btn.classList.add('primary'); btn.textContent = 'In the builder';
      pick.value = file.path; video.src = shelfUrl('recordings', { path: file.path }) + '#t=' + mo.start;
      start.value = clock(mo.start); end.value = clock(mo.end); title.value = mo.title.slice(0, 80); shown.textContent = title.value; sayLength();
    };
    const rows = have.slice(0, 60).map(x => {
      const row = el('li', { class: 'mom', title: x.mo.why || '' }, [
        el('span', { class: 't', text: (day(x.file.path) + ' ' + clock(x.mo.start)).trim() }),
        el('span', { class: 'n', text: x.mo.title }),
        el('span', { class: 'd', text: Math.round(x.mo.end - x.mo.start) + ' s' }),
        el('button', { type: 'button', class: 'btn', text: 'Use this', onclick: () => {
          use(row, x);
          if (matchMedia('(max-width: 1200px)').matches) form.scrollIntoView({ behavior: 'smooth', block: 'start' });
        } })]);
      return { row, x };
    });
    room('Reel Builder', 'Cut one moment out of a recording and turn it into an upright reel with captions.', [
      rows.length ? el('ul', { class: 'momlist', 'aria-label': 'Good moments from your lives' }, rows.map(r => r.row))
        : el('p', { class: 'sub', text: 'No good moments found yet. They come from the transcripts of your lives. You can still pick any recording and mark the times yourself.' }),
      el('aside', { class: 'inspector', 'aria-label': 'The reel' }, [form])]);
    mainEl.classList.add('insp');
    if (rows.length) use(rows[0].row, rows[0].x); // the newest live's first moment, ready to build
    else video.src = shelfUrl('recordings', { path: pick.value });
    sayLength();
    show(st);
    if (st.running) poll();
  }
  // proper tools to work on pictures. miniPaint (MIT), served as it is from its folder (shelf.rs paint).
  function screenPaint() {
    room('Image Editor', 'miniPaint, an open source image editor: layers, crop, brushes, filters and text. Open a picture with File, Open, and save it with File, Save as.',
      el('iframe', { class: 'paint', src: '/paint/', title: 'Image editor', onload: e => {
        // Bench colours over miniPaint's own variables: its page is same origin, so it can be styled from here
        const d = e.target.contentDocument;
        d.head.append(Object.assign(d.createElement('style'), { textContent: PAINT_LOOK }));
      } }));
  }
  const PAINT_LOOK = 'body{--background:#0d0c14;--text-color:#ece6d6;--text-color-muted:#8f8a7d;--link-color:#e2ad44;'
    + '--section-background-color:#0a0912;--area-background-color:#13121c;--block-background-color:#13121c;--header-background-color:#0a0912;'
    + '--button-background-color:#16151f;--button-background-color-hover:#e2ad44;--button-background-color-active:#1d1c28;--button-text-color-active:#e2ad44;'
    + '--button-toggle-background-color:#1d1c28;--button-toggle-background-color-hover:#2a2836;--input-background-color:#0a0912;--input-background-color-hover:#13121c;'
    + '--input-text-color:#ece6d6;--input-border-color:#2a2836;--input-border-color-active:#e2ad44;--input-group-border-color:#1d1c28;'
    + '--menu-background-color:#07060d;--menu-text-color:#b9b4a6;--background-color-active:#e2ad44;--background-color-hover:#1d1c28;--text-color-active:#07060d;'
    + '--border-color:#2a2836;--scrollbar-track-color:#0d0c14;--scrollbar-thumb-color:#2a2836}';
  async function screenParts() {
    const s = await get('/api/shelf/cad');
    room('Parts', s.files.length ? 'The parts under ' + s.folder + ' (made with build123d). STL and GLB open in 3D; STEP downloads for a CAD program.'
      : 'No parts under ' + s.folder + ' yet. Parts made with build123d show up here.',
      s.files.length ? el('ul', { class: 'plain shelf' }, s.files.map(f => el('li', {}, [
        el('span', { class: 'name', text: f.path }), el('span', { class: 'meta', text: f.ext.toUpperCase() + ', ' + kb(f.size) }),
        f.ext === 'stl' || f.ext === 'glb'
          ? el('button', { type: 'button', class: 'btn', text: 'View in 3D', onclick: () => show3d(null, f.path, null, shelfUrl('cad', f), f.ext) })
          : el('a', { class: 'btn', href: shelfUrl('cad', f), download: '', text: 'Download' })]))) : null);
  }
  async function screenBeings() {
    const cast = await get('/api/characters');
    room('Beings', 'Your characters as game beings. With a 3D model a being is ready for a game: turn it here, or pose it on the Stage.',
      el('ul', { class: 'plain shelf' }, cast.map(c => el('li', {}, [
        el('span', { class: 'name' }, [c.cover ? el('img', { class: 'thumb', src: '/thumbs/' + c.cover, alt: '', loading: 'lazy' }) : null, c.name]),
        el('span', { class: 'meta', text: c.model3d ? '3D model ready' : 'No 3D model yet' }),
        c.model3d ? el('button', { type: 'button', class: 'btn', text: 'View in 3D', onclick: () => show3d(c.model3d, c.name, c.cover) })
          : el('a', { class: 'btn', href: '#/c/' + encodeURIComponent(c.slug), text: 'Open' })]))));
  }
  function screenSites() {
    const sites = [['Art Lab code', 'https://github.com/thejocorp/art-lab', 'This app.']];
    room('Sites', 'Your sites and their code. Components and site building come next here.',
      el('ul', { class: 'plain shelf' }, sites.map(([n, href, what]) => el('li', {}, [el('span', { class: 'name', text: n }), el('span', { class: 'meta', text: what }),
        el('a', { class: 'btn', href, target: '_blank', rel: 'noopener', text: 'Open' })]))));
  }

  // ---- Video: the stage ------------------------------
  let stage = null;
  async function screenStage() {
    const here = current.name;
    const cast = (await get('/api/characters')).filter(c => c.model3d);
    if (!cast.length) { room('Stage', 'No being has a 3D model yet. Make one under Characters, then come back.', null); return; }
    const view = el('div', { class: 'stage-view universe' });
    const onStage = el('ul', { class: 'plain stage-list' });
    const radios = (name, opts, pick) => el('div', { class: 'chips', role: 'radiogroup', 'aria-label': name }, opts.map(([v, label, on]) =>
      el('label', { class: 'chip' }, [el('input', { type: 'radio', name: 'st-' + name, value: v, checked: !!on, onchange: () => pick(v) }), label])));
    const range = (label, min, max, val, set) => el('label', { class: 'key' }, [el('span', { text: label }),
      el('input', { type: 'range', min: String(min), max: String(max), value: String(val), oninput: e => set(+e.target.value) })]);
    const tools = radios('tool', [['translate', 'Move (W)', true], ['rotate', 'Turn (E)'], ['scale', 'Size (R)']], m => stage && stage.mode(m));
    const save = el('button', { type: 'button', class: 'btn primary', text: 'Save shot', disabled: true, onclick: async () => {
      busy(save, true);
      try {
        const blob = await stage.shot();
        const slugs = [...new Set(stage.beings.map(b => b.slug))];
        const name = 'stage-' + new Date().toISOString().slice(0, 16).replace(/[:T]/g, '-') + '.png';
        await uploadFiles([new File([blob], name, { type: 'image/png' })], slugs.length === 1 ? slugs[0] : null);
        toast('Saved to the Gallery.');
      } catch (e) { toast(e.message, true); }
      busy(save, false);
    } });
    const list = () => {
      const sel = stage.selected;
      onStage.replaceChildren(...stage.beings.map(b => el('li', {}, [
        el('button', { type: 'button', class: 'tbtn' + (sel && sel.id === b.id ? ' on' : ''), text: b.name, onclick: () => stage.select(stage.find(b.id)) }),
        el('button', { type: 'button', class: 'link inline', text: 'Remove', 'aria-label': 'Remove ' + b.name, onclick: () => stage.remove(stage.find(b.id)) })
      ])));
      if (!stage.beings.length) onStage.append(el('li', { class: 'sub', text: 'Nobody yet. Add a being above.' }));
      save.disabled = !stage.beings.length;
    };
    room('Stage', 'Put your beings on a stage, set the light and the lens, and save the shot to the Gallery. Drag the picture to look around. Click a being to pick it, then drag its arrows: red and blue move it on the floor, green moves it up and down. The arrow keys and Page Up, Page Down do the same in small steps.', [
      el('div', { class: 'stage-grid' }, [view, el('aside', { class: 'stage-side' }, [
        el('section', {}, [el('h2', { text: 'Add a being' }), el('div', { class: 'cast' }, cast.map(c => el('button', { type: 'button', class: 'btn', text: c.name, onclick: async ev => {
          const b = ev.currentTarget; // gone from the event once the model has loaded
          busy(b, true); try { await stage.add(c); } catch (e) { toast('The 3D model did not load.', true); } busy(b, false);
        } })))]),
        el('section', {}, [el('h2', { text: 'On the stage' }), onStage, tools]),
        el('section', {}, [el('h2', { text: 'Light' }),
          range('Direction', 0, 360, 35, v => stage.setLight({ turn: v })), range('Height', 5, 85, 50, v => stage.setLight({ height: v })),
          range('Brightness', 20, 200, 100, v => stage.setLight({ power: v / 100 }))]),
        el('section', {}, [el('h2', { text: 'Lens' }), radios('lens', [['24', '24 mm'], ['35', '35 mm', true], ['50', '50 mm'], ['85', '85 mm']], v => stage.lens(+v))]),
        el('section', {}, [el('h2', { text: 'Background' }), radios('bg', [['universe', 'Universe', true], ['black', 'Black'], ['white', 'White'], ['clear', 'Clear']], v => {
          stage.setBackground(v); view.className = 'stage-view ' + v; })]),
        save
      ])])
    ], 'film-stage');
    const m = await import('./stage.js');
    if (current.name !== here) return; // left while loading
    stage = m.open(view, { onChange: list, onPick: list, onMode: v => { const r = tools.querySelector('input[value="' + v + '"]'); if (r) r.checked = true; } });
    list();
  }

  async function screenMake() {
    const info = await get('/api/make');
    const words = el('textarea', { name: 'words', rows: '4', placeholder: 'A small glass healing potion with a cork' });
    let preset = '';
    const sideWrap = el('label', { class: 'check', hidden: true });
    const side = el('input', { type: 'checkbox', name: 'side' });
    sideWrap.append(side, el('span', { text: 'Also make a side view (for turning it into 3D later)' }));
    const chips = el('div', { class: 'chips', role: 'radiogroup', 'aria-label': 'Preset' }, [{ id: '', name: 'None' }].concat(info.presets).map(p => {
      const inp = el('input', { type: 'radio', name: 'preset', value: p.id, checked: p.id === '' });
      inp.addEventListener('change', () => { preset = p.id; sideWrap.hidden = preset !== 'print3d'; });
      return el('label', { class: 'chip' }, [inp, el('span', { text: p.name })]);
    }));
    const model = el('select', { name: 'model' }, info.models.map(m => el('option', { value: m.template, text: m.label })));
    const size = el('select', { name: 'size' }, info.sizes.map(s => el('option', { value: s, text: s.charAt(0).toUpperCase() + s.slice(1) })));
    const seed = el('input', { type: 'number', name: 'seed', min: '0', placeholder: 'random' });
    const btn = el('button', { class: 'btn primary', type: 'submit', text: 'Make picture' });
    const form = el('form', {
      onsubmit: async e => {
        e.preventDefault(); busy(btn, true, 'Sending');
        try {
          const jobs = await post('/api/make', { words: words.value, preset: preset, model: model.value, size: size.value, seed: seed.value ? Number(seed.value) : null, side_view: side.checked });
          toast(jobs.length > 1 ? 'Two pictures started (front and side).' : 'Picture started: ' + jobs[0].status_line + '.');
          await load();
        } catch (err) { toast(err.message, true); }
        busy(btn, false, true);
      }
    }, [
      el('label', {}, [el('span', { text: 'What the picture should show' }), words]),
      el('fieldset', { class: 'fieldset' }, [el('legend', { text: 'Preset (adds to your words)' }), chips, sideWrap]),
      el('div', { class: 'row' }, [
        el('label', {}, [el('span', { text: 'Model' }), model]),
        el('label', {}, [el('span', { text: 'Size' }), size]),
        el('label', {}, [el('span', { text: 'Seed' }), seed])
      ]),
      el('div', { class: 'actions' }, [btn])
    ]);
    const list = el('ul', { class: 'list' });
    async function load() { const jobs = await get('/api/jobs'); renderJobs(list, jobs.filter(j => j.kind === 'text2img'), true); }
    current.onJob = () => load().catch(() => {});
    room('Make', 'A picture from any idea. Results land in the gallery with their model, prompt and seed.', [
      form,
      el('section', {}, [el('h2', { text: 'Made here' }), list])
    ]);
    await load();
  }

  async function screenGallery(archived) {
    const grid = el('ul', { class: 'grid' });
    const detail = el('div', { class: 'note' }, [el('p', { class: 'sub', text: 'Tap a picture to see where it came from.' })]);
    const refresh = () => screenGallery(archived).catch(err => toast(err.message, true));
    const assets = await get('/api/assets?limit=300' + (archived ? '&archived=1' : ''));
    const pictures = assets.filter(a => a.mime.startsWith('image/'));
    grid.replaceChildren(...pictures.map(a => el('li', {}, [
      el('button', {
        class: 'view', type: 'button', onclick: async () => {
          try { showDetail(await get('/api/assets/' + a.id)); } catch (err) { toast(err.message, true); }
        }
      }, [el('img', { src: '/thumbs/' + a.id, alt: (a.source_kind === 'generated' ? 'Made: ' : a.source_kind === 'derived' ? 'Edited: ' : 'Reference: ') + ellipsize(a.prompt, 60), loading: 'lazy', decoding: 'async' })]),
      a.source_kind === 'generated' ? el('span', { class: 'tag', text: 'Made' }) : a.source_kind === 'derived' ? el('span', { class: 'tag', text: 'Edited' }) : null
    ])));
    if (!pictures.length) grid.replaceChildren(el('li', {}, [el('p', { class: 'sub', text: archived ? 'The archive is empty. "Remove" on a picture puts it here.' : 'No pictures yet. Import a character under Characters, or make a picture under Make.' })]));
    function showDetail(d) {
      const p = d.provenance || {}; const a = d.asset; const l = d.licence || {};
      let got = {}; try { got = JSON.parse(p.params_json || '{}') || {}; } catch (e) { /* older pictures: no details */ }
      const stock = got.from === 'stock search'; // saved from Search, with its credit (stock.rs)
      const rows = [
        stock ? ['Source', 'Saved from ' + got.site] : null,
        stock && got.title ? ['Title', got.title] : null,
        stock && got.author ? ['By', got.author] : null,
        stock ? null : ['Source', p.source_kind === 'generated' ? 'Made by ' + (p.engine || '') : p.source_kind === 'derived' ? 'Edited with ' + (p.engine || '') : 'Uploaded'],
        p.model ? ['Model', p.model] : null,
        p.prompt ? ['Prompt', p.prompt] : null,
        p.seed !== null && p.seed !== undefined ? ['Seed', String(p.seed)] : null,
        p.parent_asset_ids && p.parent_asset_ids.length ? ['From', p.parent_asset_ids.length + ' picture' + (p.parent_asset_ids.length > 1 ? 's' : '')] : null,
        ['Size', (a.width || '?') + 'x' + (a.height || '?') + ', ' + a.mime],
        ['Licence', (l.text || '') + (l.commercial_ok ? '' : ' (not for sale)')],
        d.characters && d.characters.length ? ['Character', d.characters.map(c => c.name + (c.role === 'canon_face' ? ' (main face)' : c.label ? ' (' + labelName(c.label).toLowerCase() + (c.chosen ? ', chosen' : '') + ')' : '')).join(', ')] : null,
        [stock ? 'Saved' : 'Made', when(a.created_at)],
        a.archived_at ? ['Removed', when(a.archived_at)] : null,
        ['Hash', a.blake3.slice(0, 16)]
      ].filter(Boolean);
      detail.replaceChildren(
        el('div', { class: 'head' }, [el('h2', { text: 'This picture' }), el('button', { class: 'btn', type: 'button', text: 'View large', onclick: () => view(a.id, p.prompt || '', { refresh, archived: !!a.archived_at }) })]),
        el('dl', { class: 'kv' }, rows.flatMap(([k, v]) => [el('dt', { text: k }), el('dd', { text: v })]))
      );
      if (d.characters && d.characters.length) detail.append(el('p', {}, [el('a', { href: '#/c/' + d.characters[0].slug, text: 'Open ' + d.characters[0].name })]));
      if (stock && /^https?:\/\//.test(got.page || '')) detail.append(el('p', {}, [outLink(got.page, 'Open the page on ' + got.site)]));
      detail.scrollIntoView({ block: 'nearest' });
    }
    const head = el('div', { class: 'head' }, [
      el('div', { class: 'actions' }, [
        archived ? el('a', { class: 'btn', href: '#/gallery', text: 'Back to the gallery' }) : el('a', { class: 'btn', href: '#/archive', text: 'Archive' }),
        archived ? null : el('button', { class: 'btn', type: 'button', text: 'Upload pictures', onclick: () => pickFiles(true, async files => {
          toast('Uploading ' + files.length + ' picture' + (files.length > 1 ? 's' : ''));
          try { const r = await uploadFiles(files, null); toast(r.added.length + ' added to the library.'); refresh(); }
          catch (err) { toast(err.message, true); }
        }) })
      ])
    ]);
    room(archived ? 'Archive' : 'Gallery', pictures.length + ' pictures' + (archived ? ' in the archive. Nothing is ever deleted; "Bring back" returns a picture to the gallery.' : '.'), [head, detail, grid]);
  }

  // ---- the Live room: its own script and style, loaded on first visit --------
  async function screenLive() {
    if (!window.LiveRoom) {
      document.head.append(el('link', { rel: 'stylesheet', href: 'live.css' }));
      await new Promise((ok, no) => document.head.append(el('script', { src: 'live.js', onload: ok, onerror: () => no(new Error('The Live room page did not load.')) })));
    }
    document.getElementById('rline').textContent = 'Run the stream from here: OBS, the scenes, your voice, the music and the chat.';
    window.LiveRoom.open(main, { el, toast });
  }

  // ---- home: the bench (bench.js) ------------------------------------------
  // Nine vessels in a row under soft light, one for each area, with one line each.
  const AREAS = [ // left to right: route key, name on the bench, address, vessel (Live centered)
    ['images', 'Images', '#/images', 'pear'], ['video', 'Video', '#/video', 'claisen'], ['music', 'Music', '#/music', 'mojonnier'],
    ['3d', '3D', '#/3d', 'beaker'], ['live', 'Live', '#/live', 'fernbach'], ['fashion', 'Fashion', '#/fashion', 'lechatelier'],
    ['games', 'Games', '#/games', 'schlenk'], ['web', 'Web', '#/web', 'testtube'], ['social', 'Social', '#/social', 'kjeldahl']];
  function heroEmblem() {
    const NS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('class', 'hero-svg');
    svg.setAttribute('viewBox', '46 22 288 258');
    svg.setAttribute('aria-hidden', 'true');
    svg.innerHTML =
      '<defs>' +
        '<radialGradient id="hero-aura" cx="50%" cy="54%" r="48%">' +
          '<stop offset="0%" stop-color="#e2ad44" stop-opacity="0.22"/>' +
          '<stop offset="55%" stop-color="#7c96d6" stop-opacity="0.08"/>' +
          '<stop offset="100%" stop-color="#07060d" stop-opacity="0"/>' +
        '</radialGradient>' +
        '<linearGradient id="hero-liq" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1c1932"/><stop offset="1" stop-color="#040408"/></linearGradient>' +
        '<linearGradient id="hero-rim" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ffffff" stop-opacity=".98"/><stop offset="1" stop-color="#d8dde8" stop-opacity=".82"/></linearGradient>' +
        '<linearGradient id="hero-gold" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fffdf8"/><stop offset="52%" stop-color="#f2e2bf"/><stop offset="100%" stop-color="#c99642"/></linearGradient>' +
        '<filter id="hero-glow" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="4" stdDeviation="6" flood-color="#000000" flood-opacity="0.92"/></filter>' +
        '<clipPath id="hero-in"><path d="M107 40 C112 44 114 47 114 54 V98 C114 108 110.7 109.5 100.8 114.3 A62 62 0 1 0 155.2 114.3 C145.3 109.5 142 108 142 98 V54 C142 47 144 44 149 40 Z"/></clipPath>' +
        '<path id="hero-arc" d="M 98.7,195.7 A 96,96 0 0,0 281.3,195.7"/>' +
      '</defs>' +
      '<circle cx="190" cy="166" r="145" fill="url(#hero-aura)"/>' +
      '<g transform="translate(62 -4)" filter="url(#hero-glow)">' +
        '<path d="M107 40 C112 44 114 47 114 54 V98 C114 108 110.7 109.5 100.8 114.3 A62 62 0 1 0 155.2 114.3 C145.3 109.5 142 108 142 98 V54 C142 47 144 44 149 40 Z" fill="#ffffff" fill-opacity=".08"/>' +
        '<g clip-path="url(#hero-in)">' +
          '<g class="hero-lv">' +
            '<path class="hero-w2" d="M-96 162 q24 -7 48 0 t48 0 t48 0 t48 0 t48 0 t48 0 t48 0 t48 0 V262 H-96 Z" fill="#e2ad44" fill-opacity=".32"/>' +
            '<path class="hero-w1" d="M-96 168 q24 -8 48 0 t48 0 t48 0 t48 0 t48 0 t48 0 t48 0 t48 0 V262 H-96 Z" fill="url(#hero-liq)"/>' +
          '</g>' +
          '<circle class="hero-b" cx="112" cy="216" r="4.5" fill="#fff4d6"/>' +
          '<circle class="hero-b hero-b2" cx="141" cy="208" r="3.3" fill="#ffffff"/>' +
          '<circle class="hero-b hero-b3" cx="126" cy="224" r="2.7" fill="#fff4d6"/>' +
        '</g>' +
        '<path d="M107 40 C112 44 114 47 114 54 V98 C114 108 110.7 109.5 100.8 114.3 A62 62 0 1 0 155.2 114.3 C145.3 109.5 142 108 142 98 V54 C142 47 144 44 149 40" fill="none" stroke="#000000" stroke-opacity=".42" stroke-width="12" stroke-linejoin="round" stroke-linecap="round"/>' +
        '<path d="M107 40 C112 44 114 47 114 54 V98 C114 108 110.7 109.5 100.8 114.3 A62 62 0 1 0 155.2 114.3 C145.3 109.5 142 108 142 98 V54 C142 47 144 44 149 40" fill="none" stroke="url(#hero-rim)" stroke-width="7.5" stroke-linejoin="round" stroke-linecap="round"/>' +
        '<ellipse cx="128" cy="40" rx="21" ry="5" fill="none" stroke="url(#hero-rim)" stroke-width="5.5"/>' +
        '<path d="M121 58 V96" stroke="#ffffff" stroke-opacity=".50" stroke-width="5" stroke-linecap="round"/>' +
        '<path d="M81 184 A49 49 0 0 1 102 126" fill="none" stroke="#ffffff" stroke-opacity=".42" stroke-width="6" stroke-linecap="round"/>' +
      '</g>' +
      '<text class="hero-arc-text" fill="url(#hero-gold)" filter="url(#hero-glow)"><textPath href="#hero-arc" startOffset="50%" text-anchor="middle">ART LAB</textPath></text>';
    return svg;
  }

  function readJson(key, fallback) {
    try {
      const raw = localStorage.getItem(key);
      if (!raw) return fallback;
      const parsed = JSON.parse(raw);
      return parsed ?? fallback;
    } catch (e) { return fallback; }
  }
  function writeJson(key, value) {
    try { localStorage.setItem(key, JSON.stringify(value)); } catch (e) {}
  }
  function clampNum(val, min, max, fallback) {
    const n = Number(val);
    return Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : fallback;
  }

  // the areas in the order they were last dropped into on the shelf (bench.js swapPlaces); new areas go at the end
  const ORDER_KEY = 'artlab.areaOrder';
  function shelfOrder() {
    const raw = readJson(ORDER_KEY, []);
    const validKeys = new Set(AREAS.map(a => a[0]));
    const saved = [];
    if (Array.isArray(raw)) {
      for (const k of raw) if (typeof k === 'string' && validKeys.has(k) && !saved.includes(k)) saved.push(k);
    }
    const place = ([key]) => { const i = saved.indexOf(key); return i < 0 ? saved.length + AREAS.findIndex(a => a[0] === key) : i; };
    return [...AREAS].sort((a, b) => place(a) - place(b));
  }

  let bench = null;
  function screenHome() {
    if (!bench || !main.contains(bench.box)) {
      const row = el('nav', { class: 'bench', 'aria-label': 'Areas' }, shelfOrder().map(([key, name, href, vessel]) =>
        el('a', { class: 'slot', href, 'data-area': key, 'aria-label': name, draggable: 'false' }, [
          el('span', { class: 'cw-vessel', 'data-vessel': vessel, 'aria-hidden': 'true' }),
          el('span', { class: 'nm', text: name })
        ])
      ));
      bench = {
        box: el('div', { class: 'home' }, [
          el('section', { class: 'hello', 'aria-label': 'Art Lab' }, [
            el('h1', { class: 'sr-only', text: 'Art Lab' }),
            heroEmblem()
          ]),
          row
        ])
      };
      main.replaceChildren(bench.box);
      const box = bench.box;
      labLoading?.then(m => { if (m && lab) box.append(sizePanel(m)); });
    }
  }

  // A slider for each flask's size, stacked: the Art Lab flask on top, the nine areas, the shelf at the
  // bottom; and a square of each flask's colour that opens the colour picker. Kept for the next visit; bench.js reads
  // the sliders and the wheel no longer sizes anything.
  const SIZES_KEY = 'artlab.vesselSizes';
  // The panel is dragged by its icon and folds down to it; where it sits and whether it is folded are kept
  // too. It is pinned by its top left corner, so folding leaves the title under the pointer.
  const PANEL_KEY = 'artlab.sizesPanel';
  function panelState() {
    const raw = readJson(PANEL_KEY, {});
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
    const out = { min: Boolean(raw.min) };
    if (typeof raw.left === 'number' && Number.isFinite(raw.left) && typeof raw.top === 'number' && Number.isFinite(raw.top)) {
      out.left = raw.left;
      out.top = raw.top;
    }
    return out;
  }
  function placePanel(panel, { left, top }) {
    if (typeof left !== 'number' || !Number.isFinite(left) || typeof top !== 'number' || !Number.isFinite(top)) return;
    const r = panel.getBoundingClientRect();
    Object.assign(panel.style, { right: 'auto', bottom: 'auto',
      left: Math.round(Math.max(0, Math.min(left, innerWidth - r.width))) + 'px', top: Math.round(Math.max(0, Math.min(top, innerHeight - r.height))) + 'px' });
  }
  addEventListener('resize', () => { const panel = document.querySelector('.sizes'); if (panel) placePanel(panel, panelState()); });
  function sizePanel(m) {
    const rawSizes = readJson(SIZES_KEY, {});
    const sizes = rawSizes && typeof rawSizes === 'object' && !Array.isArray(rawSizes) ? { ...rawSizes } : {};
    const picker = colourPicker((vessel, hex) => vessel === 'shelf' ? lab.shelfColor(hex) : lab.color(vessel, hex));
    const state = panelState(), keep = () => writeJson(PANEL_KEY, state);
    const moveTo = (left, top) => { placePanel(panel, { left, top }); state.left = parseFloat(panel.style.left); state.top = parseFloat(panel.style.top); keep(); };
    // The size & colour medallion is the only control in the head; a click folds the panel down to it or opens it again
    let dragged = false;
    const fold = el('button', { type: 'button', class: 'fold', title: 'Flask size and colour: click to toggle, drag to move', 'aria-label': 'Sizes and colours', 'aria-expanded': String(!state.min), onclick: () => {
      if (dragged) return;
      if (state.left === undefined) { const r = panel.getBoundingClientRect(); moveTo(r.left, r.top); }
      state.min = !state.min; keep();
      panel.classList.toggle('min', state.min);
      fold.setAttribute('aria-expanded', String(!state.min));
      if (state.min && picker.box.matches(':popover-open')) picker.box.hidePopover();
    } });
    // Chromatic jewel palette arc (colour) + precision diagonal scale arrows (size)
    fold.innerHTML = '<svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22" fill="none">'
      + '<circle cx="8.5" cy="9.2" r="5.6" stroke="rgba(255,255,255,0.16)" stroke-width="1"/>'
      + '<circle cx="5.2" cy="6.4" r="2.1" fill="#f2b238"/>'
      + '<circle cx="10.8" cy="4.8" r="2.1" fill="#2ee68a"/>'
      + '<circle cx="4.8" cy="11.8" r="2.0" fill="#d9549c"/>'
      + '<circle cx="10.4" cy="13.0" r="1.9" fill="#4d8eff"/>'
      + '<path class="fold-arrow" d="M13.5 19.5L19.5 13.5M16.1 13.5H19.5V16.9M16.9 19.5H13.5V16.1" stroke="#f3efe7" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"/>'
      + '</svg>';
    const head = el('div', { class: 'sizes-head' }, [fold]);
    // dragged by the icon or the panel's rim, never by another control; the icon only counts as a drag once it travels
    // a few pixels, and it holds the pointer itself so its click still lands on it
    const drag = e => {
      if (e.button !== 0 || (e.target !== panel && !e.target.closest('.sizes-head')) || e.target.closest('button:not(.fold)')) return;
      const grip = e.target.closest('.fold') || panel, r = panel.getBoundingClientRect(), dx = e.clientX - r.left, dy = e.clientY - r.top;
      dragged = false;
      grip.setPointerCapture(e.pointerId);
      grip.onpointermove = move => {
        if (!dragged && Math.hypot(move.clientX - e.clientX, move.clientY - e.clientY) < 4) return;
        dragged = true; moveTo(move.clientX - dx, move.clientY - dy);
      };
      grip.onlostpointercapture = () => { grip.onpointermove = null; };
      e.preventDefault();
    };
    const slider = (id, label, min, max, value, keepVal) => el('input', { type: 'range', id, min, max, step: '0.01', value: String(clampNum(value, +min, +max, 1)), 'aria-label': label + ' size',
      oninput: e => keepVal(e.target.value) });
    const swatches = [];
    const flask = (key, name, vessel, max) => {
      const sq = picker.square(vessel, name, m.VESSELS[vessel].color);
      swatches.push({ vessel, sq });
      sizes[key] = clampNum(sizes[key], 0.6, +max, 1);
      return el('div', { class: 'size-row' }, [
        el('span', { class: 'lab', text: name, 'aria-hidden': 'true' }),
        sq,
        slider('size-' + key, name, '0.6', max, sizes[key], value => { sizes[key] = +value; writeJson(SIZES_KEY, sizes); })
      ]);
    };
    let shelfInit = '1';
    try { shelfInit = String(clampNum(localStorage.getItem('artlab-shelf-size') || '1', 0.75, 1.15, 1)); } catch (e) {}
    const shelfSq = picker.square('shelf', 'Shelf', m.getShelfColor());
    const resetBtn = el('button', { type: 'button', class: 'reset-btn', text: 'Reset defaults', onclick: () => {
      if (picker.box.matches(':popover-open')) picker.box.hidePopover();
      for (const k of Object.keys(sizes)) delete sizes[k];
      try { localStorage.removeItem(SIZES_KEY); localStorage.removeItem('artlab-shelf-size'); localStorage.removeItem(ORDER_KEY); } catch (e) {}
      for (const inp of panel.querySelectorAll('input[type="range"]')) inp.value = '1';
      lab?.reset?.();
      for (const { vessel, sq } of swatches) {
        const def = m.VESSELS[vessel]?.color;
        if (def) { sq.style.setProperty('--swatch', def); sq.dataset.colour = def; }
      }
      shelfSq.style.setProperty('--swatch', m.SHELF_DEFAULT_COLOR);
      shelfSq.dataset.colour = m.SHELF_DEFAULT_COLOR;
      const row = document.querySelector('.bench');
      if (row) {
        const byArea = Object.fromEntries([...row.querySelectorAll('.slot[data-area]')].map(s => [s.dataset.area, s]));
        for (const [k] of AREAS) if (byArea[k]) row.append(byArea[k]);
      }
      panel.dispatchEvent(new Event('input', { bubbles: true }));
    } });
    const mothStrip = el('div', { class: 'moth-strip', 'aria-label': 'Moth theme' });
    const panel = el('div', { class: 'sizes' + (state.min ? ' min' : ''), role: 'group', 'aria-label': 'Flask sizes and colours', onpointerdown: drag }, [
      head,
      flask('artlab', 'Art Lab', 'emblem', '2.2'),
      ...AREAS.map(([key, name, , vessel]) => flask(key, name, vessel, '1.8')),
      el('div', { class: 'size-row' }, [
        el('span', { class: 'lab', text: 'Shelf', 'aria-hidden': 'true' }), shelfSq,
        slider('shelf-size', 'Shelf', '0.75', '1.15', shelfInit, value => { try { localStorage.setItem('artlab-shelf-size', value); } catch (e) {} })
      ]),
      mothStrip,
      el('div', { class: 'sizes-foot' }, [resetBtn]),
      picker.box
    ]);
    populateMothStrip(mothStrip);
    new ResizeObserver(() => placePanel(panel, state)).observe(panel); // on screen when it opens, unfolds or the window shrinks
    return panel;
  }

  // A colour picker in a popover: drag through saturation and brightness in the square and through the hues on the
  // bar, or type a hex code. Every change reaches onPick at once.
  const hsvToHex = (h, s, v) => '#' + [5, 3, 1].map(n => {
    const k = (n + h / 60) % 6;
    return Math.round(255 * (v - v * s * Math.max(0, Math.min(k, 4 - k, 1)))).toString(16).padStart(2, '0');
  }).join('');
  function hexToHsv(hex) {
    const [r, g, b] = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255), v = Math.max(r, g, b), c = v - Math.min(r, g, b);
    const h = c && (v === r ? (g - b) / c : v === g ? 2 + (b - r) / c : 4 + (r - g) / c);
    return [(h * 60 + 360) % 360, v && c / v, v];
  }
  // '#abc', 'abc', '#aabbcc' or 'aabbcc' to '#aabbcc'; anything else to ''
  const readHex = text => {
    const t = text.trim().replace(/^#/, '').toLowerCase();
    return /^[0-9a-f]{6}$/.test(t) ? '#' + t : /^[0-9a-f]{3}$/.test(t) ? '#' + [...t].map(d => d + d).join('') : '';
  };
  function colourPicker(onPick) {
    let target = null, hsv = [0, 0, 1];
    const title = el('p', { class: 'lab picker-name' });
    const dot = el('span', { class: 'sv-dot' });
    const field = el('div', { class: 'sv', tabindex: '0', role: 'slider', 'aria-label': 'Saturation and brightness', 'aria-valuemin': '0', 'aria-valuemax': '100' }, [dot]);
    const hue = el('input', { type: 'range', class: 'hue', min: '0', max: '360', step: '1', 'aria-label': 'Hue' });
    const now = el('span', { class: 'now', 'aria-hidden': 'true' });
    const hex = el('input', { type: 'text', class: 'hex', maxlength: '7', spellcheck: 'false', autocomplete: 'off', 'aria-label': 'Hex colour' });
    const box = el('div', { class: 'picker', id: 'hue-picker', popover: 'auto', role: 'dialog', 'aria-label': 'Colour' },
      [title, field, hue, el('div', { class: 'hex-row' }, [now, hex])]);
    function show(fromHex) {
      const colour = hsvToHex(...hsv);
      box.style.setProperty('--hue', hsv[0]);
      box.style.setProperty('--s', hsv[1]);
      box.style.setProperty('--v', hsv[2]);
      box.style.setProperty('--colour', colour);
      hue.value = Math.round(hsv[0]);
      field.setAttribute('aria-valuenow', Math.round(hsv[1] * 100));
      field.setAttribute('aria-valuetext', `saturation ${Math.round(hsv[1] * 100)} %, brightness ${Math.round(hsv[2] * 100)} %`);
      if (!fromHex) { hex.value = colour; hex.removeAttribute('aria-invalid'); }
      return colour;
    }
    function pick(fromHex) {
      const colour = show(fromHex);
      target.square.style.setProperty('--swatch', colour);
      target.square.dataset.colour = colour;
      onPick(target.vessel, colour);
    }
    const fromPointer = e => {
      const r = field.getBoundingClientRect();
      hsv[1] = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
      hsv[2] = Math.min(1, Math.max(0, 1 - (e.clientY - r.top) / r.height));
      pick();
    };
    field.addEventListener('pointerdown', e => { field.setPointerCapture(e.pointerId); field.focus(); fromPointer(e); });
    field.addEventListener('pointermove', e => { if (field.hasPointerCapture(e.pointerId)) fromPointer(e); });
    field.addEventListener('keydown', e => {
      const step = e.shiftKey ? 0.1 : 0.01, move = { ArrowLeft: [1, -step], ArrowRight: [1, step], ArrowDown: [2, -step], ArrowUp: [2, step] }[e.key];
      if (!move) return;
      e.preventDefault();
      hsv[move[0]] = Math.min(1, Math.max(0, hsv[move[0]] + move[1]));
      pick();
    });
    hue.addEventListener('input', () => { hsv[0] = +hue.value; pick(); });
    hex.addEventListener('input', () => {
      const colour = readHex(hex.value);
      if (colour) { hex.removeAttribute('aria-invalid'); hsv = hexToHsv(colour); pick(true); }
      else hex.setAttribute('aria-invalid', 'true');
    });
    hex.addEventListener('change', () => show());
    box.addEventListener('toggle', e => target?.square.classList.toggle('open', e.newState === 'open'));
    // no single area keys while the picker has the focus (app keydown); Escape still closes it
    box.addEventListener('keydown', e => { if (e.key !== 'Escape') e.stopPropagation(); });
    function square(vessel, name, colour) {
      const button = el('button', { type: 'button', class: 'swatch', popovertarget: 'hue-picker', 'aria-label': name + ' colour', title: name + ' colour',
        'data-colour': colour, style: '--swatch:' + colour });
      // a click on another square while the picker is open moves it there instead of closing it
      button.addEventListener('click', e => {
        if (box.matches(':popover-open') && target?.square !== button) { e.preventDefault(); target.square.classList.remove('open'); button.classList.add('open'); }
        else if (box.matches(':popover-open')) return;
        target = { vessel, square: button };
        title.textContent = name;
        hsv = hexToHsv(button.dataset.colour);
        show();
        const r = button.getBoundingClientRect();
        box.style.right = `${Math.round(innerWidth - r.left + 14)}px`;
        box.style.bottom = `${Math.max(8, Math.round(innerHeight - r.bottom - 10))}px`;
      });
      return button;
    }
    return { box, square };
  }

  // the keys, when no text field has the focus: 1 to 9 the areas, J Jobs, S System, / Search
  document.addEventListener('keydown', e => {
    if (!loggedIn || e.defaultPrevented || document.querySelector('dialog[open]')) return;
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { // Ctrl Enter builds the reel in the Reel Builder
      const f = main.querySelector('form.builder');
      if (f) { e.preventDefault(); f.requestSubmit(); }
      return;
    }
    const t = e.target;
    if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      const slot = t?.closest?.('.bench .slot[data-area]');
      if (slot && lab?.swap) {
        e.preventDefault();
        const slots = [...document.querySelectorAll('.bench .slot[data-area]')];
        const idx = slots.indexOf(slot);
        const neighbor = slots[e.key === 'ArrowLeft' ? idx - 1 : idx + 1];
        if (neighbor) { lab.swap(slot.dataset.area, neighbor.dataset.area); slot.focus(); }
      }
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || e.repeat || t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)) return;
    if (/^#\/live\b/.test(location.hash)) return; // no single keys in the Live room: a stray key must not leave the stream page
    const n = '123456789'.indexOf(e.key);
    const to = n >= 0 ? AREAS[n][2] : { j: '#/jobs', J: '#/jobs', '/': '#/search' }[e.key];
    if (to) { e.preventDefault(); location.hash = to; }
    else if (e.key === 's' || e.key === 'S') { e.preventDefault(); openDrawer(); }
  });

  // the vessels: animated on the home, calm in a room (the header's vessel, drawn when the page changes), off at login
  // ---- theme: dark (matte black + starfield) or light (Moth Council 60-30-10 moth hexes) ----
  const THEME_KEY = 'artlab.theme';
  let themeMode = 'dark';
  try { if (localStorage.getItem(THEME_KEY) === 'light') themeMode = 'light'; } catch (e) {}
  let mothsMod = null, mothsLoading = null, mothsCtrl = null;
  function applyMothPalette(moth) {
    if (!moth) return;
    root.dataset.moth = moth.id;
    const s = root.style;
    s.setProperty('--moth-bg', moth.bg);
    s.setProperty('--moth-surface', moth.surface);
    s.setProperty('--moth-raised', moth.raised);
    s.setProperty('--moth-border', moth.border);
    s.setProperty('--moth-text', moth.text);
    s.setProperty('--moth-muted', moth.muted);
    s.setProperty('--moth-accent', moth.accent);
    s.setProperty('--moth-accent2', moth.accent2);
    s.setProperty('--moth-warn', moth.warn);
    s.setProperty('--moth-on-accent', moth.onAccent);
    document.querySelectorAll('.moth-chip').forEach(btn => {
      btn.classList.toggle('on', btn.dataset.moth === moth.id);
      btn.setAttribute('aria-pressed', String(btn.dataset.moth === moth.id));
    });
    const nameEl = document.querySelector('.moth-strip-name');
    if (nameEl) nameEl.textContent = moth.label;
  }
  function populateMothStrip(strip) {
    if (!strip) return;
    const render = m => {
      const cur = mothsCtrl?.getMoth?.() || m.activeMothSpec();
      strip.replaceChildren(
        el('div', { class: 'moth-strip-head' }, [
          el('span', { class: 'lab', text: 'Moth' }),
          el('span', { class: 'moth-strip-name', text: cur.label })
        ]),
        el('div', { class: 'moth-dots' }, m.MOTHS.map(spec =>
          el('button', { type: 'button', class: 'moth-chip' + (spec.id === cur.id ? ' on' : ''), 'data-moth': spec.id,
            title: spec.label, 'aria-label': spec.label + ' moth colours', 'aria-pressed': String(spec.id === cur.id),
            style: `--mc-bg:${spec.bg};--mc-ac:${spec.accent};--mc-tx:${spec.text}`,
            onclick: () => { if (mothsCtrl) mothsCtrl.setMoth(spec.id); else applyMothPalette(spec); } })
        ))
      );
    };
    if (mothsMod) render(mothsMod);
    else {
      mothsLoading ||= import('./moths.js').then(m => { mothsMod = m; return m; });
      mothsLoading.then(render).catch(() => {});
    }
  }
  const SUN_SVG = '<svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><circle cx="10" cy="10" r="3.6"/><path d="M10 2.2v1.6M10 16.2v1.6M2.2 10h1.6M16.2 10h1.6M4.5 4.5l1.1 1.1M14.4 14.4l1.1 1.1M15.5 4.5l-1.1 1.1M5.6 14.4l-1.1 1.1"/></svg>';
  const MOON_SVG = '<svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16.4 11.9A6.6 6.6 0 0 1 8.1 3.6a6.6 6.6 0 1 0 8.3 8.3Z"/></svg>';
  function syncThemeButton(light) {
    const btn = document.getElementById('theme-toggle');
    if (!btn) return;
    btn.innerHTML = light ? MOON_SVG : SUN_SVG;
    const label = light ? 'Switch to dark mode' : 'Switch to light mode';
    btn.setAttribute('aria-label', label);
    btn.title = label;
    const meta = document.querySelector('meta[name="color-scheme"]');
    if (meta) meta.content = light ? 'light' : 'dark';
  }
  function applyTheme(mode) {
    themeMode = mode === 'light' ? 'light' : 'dark';
    const light = themeMode === 'light';
    try { localStorage.setItem(THEME_KEY, themeMode); } catch (e) {}
    root.classList.toggle('light', light);
    syncThemeButton(light);
    if (light) {
      sky('');
      mothsLoading ||= import('./moths.js').then(m => { mothsMod = m; return m; });
      mothsLoading.then(m => {
        if (themeMode !== 'light') return;
        const host = document.getElementById('sky-light');
        if (!mothsCtrl && host) mothsCtrl = m.mountLightSky(host, { onMothChange: spec => applyMothPalette(spec) });
        const cur = mothsCtrl?.getMoth?.() || m.activeMothSpec();
        applyMothPalette(cur);
        mothsCtrl?.show();
        lab?.setTheme?.(true);
      }).catch(() => {});
    } else {
      delete root.dataset.moth;
      mothsCtrl?.hide();
      lab?.setTheme?.(false);
      if (loggedIn && current.studio && current.studio !== 'home') {
        labLoading?.then(m => {
          const colour = m?.VESSELS[AREA_VESSELS[current.studio]]?.color || '#eef2ff';
          sky(colour);
        });
      }
    }
  }
  document.getElementById('theme-toggle')?.addEventListener('click', () => applyTheme(themeMode === 'light' ? 'dark' : 'light'));

  let lab = null, labLoading = null;
  function vessels(mode) {
    const canvas = document.getElementById('stage');
    canvas.hidden = !mode || root.classList.contains('no-webgl');
    if (lab) { lab.calm(mode === 'room'); lab.hold(!mode); return; }
    if (!mode || labLoading) return;
    labLoading = import('./bench.js').then(m => {
      lab = m.startVessels(canvas, { onReorder: keys => writeJson(ORDER_KEY, keys) });
      if (!lab) canvas.hidden = true; // no WebGL: the bench still works, without vessels
      else { lab.calm(current.studio !== 'home'); lab.hold(!loggedIn); lab.setTheme?.(themeMode === 'light'); }
      return m;
    }).catch(() => { root.classList.add('no-webgl'); canvas.hidden = true; });
  }

  // the rooms' sky (sky.js): a starfield, all in one colour; '' hides it. Without WebGL 2 a room
  // keeps the painted star tiles.
  let skyLoading = null;
  function sky(colour) {
    if (themeMode === 'light') colour = '';
    if (!colour && !skyLoading) return;
    skyLoading ||= import('./sky.js').then(m => m.startSky(document.getElementById('sky'))).catch(() => null);
    skyLoading.then(s => {
      root.classList.toggle('sky', !!s && !!colour && themeMode !== 'light');
      if (!s) return;
      if (colour) s.tint(colour);
      s.show(!!colour);
    });
  }

  // ---- routing: the areas, their rooms, and the old routes ----------------
  const ROOM_TITLES = { characters: 'Characters', make: 'Make', stage: 'Stage', gallery: 'Gallery', songs: 'Songs', beings: 'Beings', parts: 'Parts', sites: 'Sites', live: 'Live', social: 'Social Media', reels: 'Reels', builder: 'Reel Builder', paint: 'Image Editor', schedule: 'Schedule', sources: 'Sources', jobs: 'Jobs', designs: 'Designs', plan: 'Game plan', search: 'Search' };
  // the crumb's first word and the vessel in a room's header; Jobs and System sit on the bench, without a vessel
  const AREA_NAMES = { live: 'Live', video: 'Video', images: 'Images', music: 'Music', '3d': '3D', fashion: 'Fashion', games: 'Games', web: 'Web', social: 'Social Media', jobs: 'Bench' };
  const AREA_VESSELS = Object.fromEntries(AREAS.map(a => [a[0], a[3]]));
  // nine areas, each focused on its own topic, from capture to make to publish; their rooms are the tabs
  const SUBNAV = {
    images: [['characters', '#/characters', 'Characters'], ['make', '#/make', 'Make'], ['paint', '#/image-editor', 'Image Editor'], ['gallery', '#/gallery', 'Gallery'], ['search', '#/search', 'Search'], ['sources', '#/image-sources', 'Sources']],
    video: [['stage', '#/stage', 'Stage'], ['builder', '#/reel-builder', 'Reel Builder'], ['reels', '#/reels', 'Reels'], ['sources', '#/video-sources', 'Sources']],
    music: [['songs', '#/music', 'Songs']],
    '3d': [['parts', '#/3d', 'Parts'], ['beings', '#/beings', 'Beings'], ['search', '#/3d-search', 'Search'], ['sources', '#/3d-sources', 'Sources']],
    fashion: [['designs', '#/fashion', 'Designs'], ['sources', '#/fashion-sources', 'Sources']],
    games: [['plan', '#/games', 'Game plan']],
    web: [['sites', '#/web', 'Sites']],
    social: [['social', '#/social', 'Social Media'], ['schedule', '#/schedule', 'Schedule']],
    live: [['live', '#/live', 'Live']]
  };
  // first match wins: the longer addresses stand before the short ones they start with
  const ROUTES = [
    [/^#\/(c\/|images\b|film\b|characters\b)/, 'images', 'characters'],
    [/^#\/make\b/, 'images', 'make'],
    [/^#\/image-editor\b/, 'images', 'paint'],
    [/^#\/(gallery|archive)\b/, 'images', 'gallery'],
    [/^#\/search\b/, 'images', 'search'],
    [/^#\/(image-)?sources\b/, 'images', 'sources'], // #/sources: the old list in Social Media, mostly pictures
    [/^#\/video-sources\b/, 'video', 'sources'],
    [/^#\/(video|stage)\b/, 'video', 'stage'],
    [/^#\/reel-builder\b/, 'video', 'builder'],
    [/^#\/reels\b/, 'video', 'reels'],
    [/^#\/music\b/, 'music', 'songs'],
    [/^#\/(3d|game)-sources\b/, '3d', 'sources'],
    [/^#\/3d-search\b/, '3d', 'search'],
    [/^#\/(3d|cad)\b/, '3d', 'parts'],
    [/^#\/beings\b/, '3d', 'beings'],
    [/^#\/fashion-sources\b/, 'fashion', 'sources'],
    [/^#\/fashion\b/, 'fashion', 'designs'],
    [/^#\/games?\b/, 'games', 'plan'],
    [/^#\/web\b/, 'web', 'sites'],
    [/^#\/live\b/, 'live', 'live'],
    [/^#\/social\b/, 'social', 'social'],
    [/^#\/schedule\b/, 'social', 'schedule'],
    [/^#\/jobs\b/, 'jobs', 'jobs']
  ];
  function roomOf(h) {
    for (const [re, studio, room] of ROUTES) if (re.test(h)) return { studio, room };
    return { studio: 'home', room: '' }; // #/ and unknown routes
  }
  // the room's shell: the area marked in the left column, the crumb, the header with the area's vessel, the tabs
  function showStudio(studio, room) {
    const home = studio === 'home';
    root.classList.toggle('on-home', home);
    root.classList.toggle('in-room', !home);
    roomtop.hidden = home;
    document.title = home ? 'Art Lab' : ROOM_TITLES[room] + ' - Art Lab';
    if (home) return;
    document.getElementById('crumb').replaceChildren(AREA_NAMES[studio], el('span', { class: 'sep', 'aria-hidden': 'true', text: '/' }), el('span', { class: 'here', text: ROOM_TITLES[room] }));
    document.getElementById('rtitle').textContent = ROOM_TITLES[room]; // the screen may put its own title once it loaded
    document.getElementById('rline').textContent = '';
    const v = document.getElementById('rvessel');
    if (AREA_VESSELS[studio]) v.dataset.vessel = AREA_VESSELS[studio]; else delete v.dataset.vessel;
    v.hidden = !AREA_VESSELS[studio];
    const links = SUBNAV[studio];
    subnav.hidden = !links;
    if (links && subnav.dataset.studio !== studio) {
      subnav.replaceChildren(...links.map(([key, href, text]) => el('a', { href: href, 'data-sub': key, text: text })));
      subnav.dataset.studio = studio;
    }
    subnav.querySelectorAll('a').forEach(a => { if (a.dataset.sub === room) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current'); });
  }

  async function route(hash) {
    if (hash) location.hash = hash;
    const h = location.hash || '#/';
    const where = roomOf(h);
    current = { name: h, onJob: null, studio: where.studio };
    if (window.LiveRoom) window.LiveRoom.close();
    if (stage) { stage.close(); stage = null; } // the stage frees its GPU memory when the user leaves
    mainEl.classList.remove('insp'); // the Reel Builder's inspector column
    if (!loggedIn) {
      tools.hidden = true; roomtop.hidden = true; root.classList.remove('in-room', 'on-home');
      if (drawer.open) drawer.close();
      vessels('');
      sky('');
      document.title = 'Log in - Art Lab';
      screenLogin(); return;
    }
    tools.hidden = false;
    showStudio(where.studio, where.room);
    vessels(where.studio === 'home' ? 'home' : 'room');
    // the area takes the colour of the liquid in its vessel, and its sky the same colour for every star
    labLoading?.then(m => {
      const colour = m?.VESSELS[AREA_VESSELS[where.studio]]?.color || '';
      root.style.setProperty('--area', colour);
      sky(where.studio === 'home' ? '' : colour || '#eef2ff');
    });
    try {
      if (where.studio === 'home') await screenHome();
      else if (h.startsWith('#/c/')) await screenCharacter(decodeURIComponent(h.slice(4)));
      else if (where.room === 'live') await screenLive();
      else if (where.room === 'jobs') await screenJobs();
      else if (where.room === 'social') await screenSocial();
      else if (where.room === 'reels') await screenReels();
      else if (where.room === 'builder') await screenReelBuilder();
      else if (where.room === 'paint') screenPaint();
      else if (where.room === 'schedule') await screenSchedule();
      else if (where.room === 'sources') screenSources(where.studio);
      else if (where.room === 'search') await screenSearch(where.studio);
      else if (where.room === 'make') await screenMake();
      else if (where.room === 'stage') await screenStage();
      else if (where.room === 'songs') await screenSongs();
      else if (where.room === 'beings') await screenBeings();
      else if (where.room === 'parts') await screenParts();
      else if (where.room === 'sites') screenSites();
      else if (where.room === 'designs') room('Designs', 'Nothing is here yet. This room will hold your garment designs, the products you sell through a print service and the tech packs you send to a manufacturer.', null);
      else if (where.room === 'plan') room('Game plan', 'The plan for your games will come here; the beings and their 3D models are now in the 3D area.', null);
      else if (where.room === 'gallery') await screenGallery(h.startsWith('#/archive'));
      else await screenCharacters();
    } catch (err) {
      if (loggedIn) main.replaceChildren(el('div', { class: 'screen' }, [el('p', { class: 'note warn', text: err.message + ' Reload the page; if it stays, check that the Art Lab server runs.' })]));
    }
    if (lab && current.studio !== 'home') lab.calm(true); // the room is drawn: put its vessel where the header ended up
    if (!mainEl.contains(document.activeElement)) mainEl.focus({ preventScroll: true });
  }
  window.addEventListener('hashchange', () => route());
  document.getElementById('logout').addEventListener('click', async () => {
    try { await post('/api/logout'); } catch (e) { /* the session is gone either way */ }
    loggedIn = false; if (events) { events.close(); events = null; } route('#/login');
  });

  // ---- System drawer: Engines, Models, Connectors, Settings -----------------
  const drawerParts = { engines: el('div'), models: el('div'), settings: el('div') };
  let drawerBuilt = false;
  function drawerSection(title, id, children) {
    return el('section', { class: 'drawer-section', 'aria-labelledby': 'drawer-h-' + id }, [el('h3', { id: 'drawer-h-' + id, text: title })].concat(children));
  }
  function buildDrawer() {
    if (drawerBuilt) return;
    drawerBuilt = true;
    const coming = el('p', { class: 'sub', text: 'Coming in M4: one place for the keys of each service. The price in euros is shown before every paid call, and each service has a monthly limit.' });
    document.getElementById('drawer-body').replaceChildren(
      drawerSection('Engines', 'engines', [drawerParts.engines]),
      drawerSection('Models', 'models', [drawerParts.models]),
      drawerSection('Connectors', 'connectors', [coming]),
      drawerSection('Settings', 'settings', [drawerParts.settings])
    );
  }
  function kvList(rows) {
    return el('dl', { class: 'kv' }, rows.flatMap(([k, v]) => [el('dt', {}, [].concat(k)), el('dd', { text: v })]));
  }
  async function refreshEngines() {
    const [st, workers] = await Promise.all([get('/api/status').catch(() => null), get('/api/workers').catch(() => null)]);
    const box = drawerParts.engines;
    if (!st) { box.replaceChildren(el('p', { class: 'sub', text: 'The server did not answer. Reload the page; if it stays, check that the Art Lab server runs.' })); return; }
    const lease = st.lease;
    const parts = [
      el('p', { class: 'sub', text: st.sentence }),
      kvList([
        ['Image engine', st.comfy_up ? 'Awake, sleeps after ' + Math.round(st.idle_secs / 60) + ' minutes idle' : 'Asleep, starts with the next job'],
        // the real model name with a quiet "local" mark (the gate's description, else its id)
        [[st.heretic_name || 'Local model', ' ', el('span', { class: 'num', text: 'local' })], st.heretic_text || st.heretic_state],
        ['The card', lease ? 'Held for ' + (ENGINE_NAMES[lease.engine] || lease.engine) : 'Free'],
        ['Jobs', st.running + ' running, ' + st.queued + ' waiting' + (st.waiting_ok ? ', ' + st.waiting_ok + ' need your OK' : '')]
      ])
    ];
    if (workers && workers.length) {
      parts.push(el('h4', { text: 'Workers' }), el('ul', { class: 'list compact' }, workers.map(w => el('li', {}, [el('div', { class: 'body' }, [
        el('div', { text: w.name || w.id }),
        el('div', { class: 'meta', text: (w.disabled ? 'Switched off' : w.running ? w.running + ' running' : 'Idle') + ', does: ' + w.classes.join(', ') })
      ])]))));
    }
    box.replaceChildren(...parts);
  }
  async function refreshModels() {
    const info = await get('/api/make').catch(() => null);
    const box = drawerParts.models;
    if (!info) { box.replaceChildren(el('p', { class: 'sub', text: 'The model list is not available right now.' })); return; }
    const parts = [el('h4', { text: 'Pictures' }), el('ul', { class: 'plain' }, info.models.map(m => el('li', { text: m.label })))];
    if (info.upscale_models && info.upscale_models.length) {
      parts.push(el('h4', { text: 'Make bigger' }), el('ul', { class: 'plain' }, info.upscale_models.map(n => el('li', { text: n.replace(/\.safetensors$/, '') }))));
    }
    parts.push(el('p', { class: 'sub', text: 'Pick the picture model on the Make screen.' }));
    box.replaceChildren(...parts);
  }
  async function refreshSettings() {
    const s = await get('/api/settings').catch(() => null);
    const box = drawerParts.settings;
    if (!s) { box.replaceChildren(el('p', { class: 'sub', text: 'The settings are not available right now.' })); return; }
    const always = el('input', { type: 'checkbox', name: 'always', checked: !!s.always_allow_pause });
    const said = el('p', { class: 'sub', role: 'status' });
    always.addEventListener('change', async () => {
      try {
        await api('PUT', '/api/settings', { always_allow_pause: always.checked });
        said.textContent = always.checked ? 'Jobs may now pause the local model without asking.' : 'Jobs ask before pausing the local model again.';
      } catch (err) { said.textContent = err.message; always.checked = !always.checked; }
    });
    box.replaceChildren(
      el('label', { class: 'check' }, [always, el('span', { text: 'Always allow pausing the local model for picture jobs (off: every job asks first)' })]),
      said
    );
  }
  function openDrawer() {
    if (!loggedIn || drawer.open) return;
    buildDrawer();
    drawer.showModal();
    refreshEngines(); refreshModels(); refreshSettings();
  }
  // a click on the dimmed page (outside the pane) closes it; Esc is built into the dialog
  drawer.addEventListener('click', ev => {
    const r = drawer.getBoundingClientRect();
    if (ev.clientX < r.left || ev.clientX > r.right || ev.clientY < r.top || ev.clientY > r.bottom) drawer.close();
  });

  // ---- desktop window (desktop/artlab-app.py adds the "shell" class): the top bar moves the window ----
  if (window.artlabShell) {
    const rail = document.querySelector('.top');
    const bare = (t) => t === rail || t.classList.contains('spacer');
    rail.addEventListener('mousedown', (e) => { if (e.button === 0 && bare(e.target)) { e.preventDefault(); artlabShell.cmd('move'); } });
    rail.addEventListener('dblclick', (e) => { if (bare(e.target)) artlabShell.cmd('max'); });
    rail.querySelectorAll('[data-win]').forEach((b) => b.addEventListener('click', () => artlabShell.cmd(b.dataset.win)));
  }

  applyTheme(themeMode);
  (async function start() {
    try {
      const me = await get('/api/me'); loggedIn = !!me.logged_in;
      document.getElementById('logout').hidden = !!me.open; // no password set: nothing to log out of
    } catch (e) { loggedIn = false; }
    if (loggedIn) { connectEvents(); refreshStatus(); }
    if (location.hash === '#/login' && loggedIn) location.hash = '#/';
    if (loggedIn) await googleCameBack();
    route();
  })();
})();
