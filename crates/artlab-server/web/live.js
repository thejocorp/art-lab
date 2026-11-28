/* The Live room page. Loaded by app.js on #/live. Look: live.css (Grand Lab).
   Shows only what the live API does today. */
(function () {
  'use strict';
  let es = null, room = null, ui = null, toast = null, el = null;
  let seenBuild = null; // the server build the page came with: a new one (a deploy) reloads the page in place

  const LOCAL = ['127.0.0.1', 'localhost'];
  const TEXT = { closed: 'OBS is closed', starting: 'OBS is starting', running: 'OBS is running' };
  // under the board only Stream and Window (one picked window), plus Screen setup
  const WINDOW = 'Show window';
  const SCENES = [['Stream', 'Stream'], [WINDOW, 'Window']];

  async function call(method, path, body) {
    const r = await fetch(path, { method, headers: body ? { 'content-type': 'application/json' } : {}, body: body ? JSON.stringify(body) : undefined });
    let data = null;
    try { data = await r.json(); } catch (e) { /* not JSON: the Live room is switched off */ }
    if (!r.ok) throw new Error((data && data.error) || (r.status === 404 ? 'The Live room is switched off. Set enabled = true under [live] in artlab.toml.' : 'The server answered ' + r.status + '.'));
    return data;
  }
  const post = (path, body) => call('POST', path, body || {});
  // run an action; its sentence (or its error) comes up as a toast
  async function act(path, body, method) {
    try { const r = await call(method || 'POST', path, body || {}); if (r && r.text) toast(r.text); return r; }
    catch (e) { toast(e.message, true); }
  }
  const dbText = db => db <= -99 ? 'off' : Math.round(db) + ' dB';
  const btn = (label, cls, onclick) => el('button', { class: cls, type: 'button', text: label, onclick });
  const sep = cls => el('span', { class: 'sep' + (cls ? ' ' + cls : ''), 'aria-hidden': 'true', text: '·' });
  // a dot that fills: on or off
  const dotc = (label, onclick) => el('button', { class: 'dotc', type: 'button', role: 'checkbox', 'aria-checked': 'false', onclick }, [el('i'), label]);
  const setDot = (b, on) => b.setAttribute('aria-checked', on ? 'true' : 'false');
  // plain text choices, the chosen one underlined; rebuilt only when the options change, so keyboard focus stays
  function syncChoices(box, options, value, onpick, disabled) {
    const key = options.map(o => String(o[0])).join('\n');
    if (box.dataset.key !== key) {
      box.dataset.key = key;
      box.replaceChildren(...options.map(([, l]) => el('button', { type: 'button', text: l })));
    }
    Array.from(box.children).forEach((b, i) => {
      const v = options[i][0];
      b.setAttribute('aria-pressed', v === value ? 'true' : 'false');
      b.disabled = !!disabled;
      b.onclick = () => onpick(v);
    });
  }
  const choiceBox = (label, cls) => el('div', { class: 'choices' + (cls ? ' ' + cls : ''), role: 'group', 'aria-label': label });

  function show(status) {
    ui.last = status;
    const s = status.obs, up = s === 'running';
    if (s !== 'closed') ui.waiting = false;
    const state = ui.waiting && s === 'closed' ? 'starting' : s;
    const live = up && status.live;
    const t = status.twitch || {};

    // the on-air line: LIVE time · REC time · watching · where it goes
    const line = [];
    if (!up) line.push(el('span', { class: 'muted', text: TEXT[state] }));
    else {
      line.push(el('span', { class: 'dot' + (live ? ' live' : ''), 'aria-hidden': 'true' }), el('span', { class: 'time', text: live ? 'LIVE ' + status.live_time : 'Offline' }));
      if (status.rec) line.push(sep(), el('span', { class: 'time', text: 'REC ' + (status.rec_time || '') }));
      if (live && t.live) line.push(sep(), el('span', { text: t.viewers + ' watching' }));
      if (t.connected && t.followers) line.push(sep(), el('span', { class: 'muted', text: t.followers + (t.followers === 1 ? ' follower' : ' followers') }));
      if (status.profile) line.push(sep('dest'), el('span', { class: 'muted dest', text: 'to ' + status.profile }));
    }
    ui.onair.replaceChildren(...line);

    ui.start.hidden = state !== 'closed';
    ui.record.hidden = !up;
    ui.ban.ai.hidden = !up; ui.ban.break.hidden = !up; ui.cards.hidden = !up; ui.pieceBoxes.hidden = !up; ui.frames.hidden = !up; ui.layoutBar.hidden = !up;
    if (up !== ui.wasUp) { ui.wasUp = up; if (up) { ui.loadBanners(); ui.loadLayout(); ui.loadVoice(); } }
    ui.record.textContent = status.rec ? 'Stop recording' : 'Record';
    ui.record.onclick = () => act('/api/live/stream', { action: status.rec ? 'rec_off' : 'rec_on' });
    ui.golive.hidden = !up || ui.confirming;
    if (!ui.confirming) { ui.golive.textContent = live ? 'End live' : 'Go live'; ui.golive.className = 'btn ' + (live ? 'live' : 'primary'); }
    ui.golive.onclick = () => confirmLive(live);

    // the board: the one glass object
    ui.onAirTag.hidden = !live;
    ui.boardClosed.hidden = up;
    ui.boardMsg.textContent = TEXT[state];
    ui.boardSub.textContent = state === 'closed' ? 'Start OBS and the voice chain starts with it.' : state === 'starting' ? 'It opens in the tray.' : '';
    ui.boardScene.hidden = !up;
    ui.sceneBar.hidden = !up;
    ui.shot.hidden = !up || !ui.shot.src;
    ui.amb.hidden = ui.shot.hidden;
    ui.led.classList.toggle('on', up); ui.led.classList.toggle('live', live);
    // the chat belongs to one live: going live or ending it empties the box (the server drops its lines too)
    if (ui.liveWas !== undefined && ui.liveWas !== live) { ui.chat.querySelectorAll('p:not(.meta)').forEach(p => p.remove()); ui.chatEmpty.hidden = false; }
    ui.liveWas = live;
    ui.chatWho.textContent = live && t.live ? t.viewers + ' watching' : '';
    ui.chatEmpty.textContent = up && t.connected ? 'No messages yet.' : 'Chat shows here while OBS is open and Twitch is connected.';
    if (up && !ui.shooting) shoot();
    const h = status.health;
    ui.health.hidden = !up || !h;
    if (up && h) ui.health.textContent = (live ? [(h.kbps / 1000).toFixed(1) + ' Mbps', h.drop_pct.toFixed(1) + ' % dropped'] : [])
      .concat([Math.round(h.fps) + ' fps', h.lag_pct.toFixed(1) + ' % late frames']).join(' · ');
    ui.health.classList.toggle('warn', !!(up && h && (h.lag_pct >= 5 || h.drop_pct >= 1)));
    if (up) syncChoices(ui.scenes, SCENES.filter(([n]) => (status.scenes || []).includes(n)), status.scene, n => act('/api/live/scene', { name: n }));
    const inWindow = up && status.scene === WINDOW;
    if (inWindow && ui.winBox.hidden) loadWindows(); // the list is fresh each time Window goes on air
    ui.winBox.hidden = !inWindow;
    if (!up) ui.screens = null;
    else if (!ui.screens) { ui.screens = { screens: [] }; loadScreens(); }
    paintBoard();

    // the big mic button: on brings back the last voice, Normal or Effect; off mutes both
    const micOn = up && (status.mic === 'normal' || status.mic === 'effect');
    if (micOn) ui.micOnMode = status.mic;
    ui.micBig.disabled = !up;
    ui.micBig.classList.toggle('on', micOn);
    ui.micLabel.textContent = !up ? 'Mic' : micOn ? 'Mic on' : 'Mic off';
    ui.micBig.title = !up ? 'The mic comes up with OBS' : micOn ? 'Mute the mic on the stream' : 'Turn the mic on';
    ui.micBig.onclick = () => act('/api/live/mic', { mode: micOn ? 'mute' : ui.micOnMode || 'normal' });

    // voice: needs OBS (the mic modes are OBS filters)
    ui.voiceOn.hidden = !up; ui.voiceOff.hidden = up;
    if (up) {
      const c = status.calls || {};
      syncChoices(ui.mic, [['normal', 'Normal'], ['effect', 'Effect'], ['mute', 'Muted']], status.mic === 'muted' ? 'mute' : status.mic, m => act('/api/live/mic', { mode: m }));
      const air = { normal: 'Mic', effect: 'Mic FX' }[status.mic];
      if (ui.paintVoice && status.mic !== ui.micWas) { ui.micWas = status.mic; setTimeout(ui.paintVoice); }
      for (const n in ui.meters) { ui.meters[n].row.classList.toggle('air', n === air); ui.meters[n].tag.textContent = n === air ? 'On air' : 'Off'; }
      syncChoices(ui.share, [[false, 'Off stream'], [true, 'On stream']], !!c.on_stream, on => act('/api/live/calls', { on_stream: on }));
      ui.priv.setAttribute('aria-pressed', c.private ? 'true' : 'false');
      ui.priv.onclick = () => act('/api/live/calls/private', { on: !c.private });
      ui.inCall.textContent = c.apps && c.apps.length ? 'In a call: ' + c.apps.join(', ') : 'Nobody in a call';
    }

    // music popover
    const m = status.music || {};
    setDot(ui.musicOn, m.on); setDot(ui.musicPc, m.pc);
    ui.musicBtn.classList.toggle('on', !!m.on);
    if (document.activeElement !== ui.musicVol && typeof m.stream_db === 'number') ui.musicVol.value = m.stream_db;
    ui.musicVolText.textContent = dbText(Number(ui.musicVol.value));
    ui.musicNow.textContent = m.on ? (m.now ? 'Now: ' + m.now : 'Starting') : 'Music is off';
    ui.musicNext.disabled = !m.on;
    if (ui.libArea === 'Music' && ui.paintPlayer) ui.paintPlayer();

    // setup
    ui.twitchState.textContent = t.connected ? (t.live ? 'Connected, live, ' + t.viewers + ' watching' : 'Connected') : 'Not connected';
    ui.profiles.hidden = !up;
    if (up) syncChoices(ui.profiles, profiles.filter(p => p !== cbProfile).map(p => [p, p]), status.profile, p => act('/api/live/profile', { name: p }), live);
    ui.profilesNote.textContent = !up ? 'OBS is closed.' : live ? 'Locked while live.' : '';
    ui.keyState.textContent = up ? 'Key set in OBS: ' + (status.key_set ? 'yes (' + status.service + ')' : 'no') : 'Key in OBS: OBS is closed';
    ui.keySave.disabled = !up;
    ui.close.disabled = live || s === 'closed';
    ui.close.title = live ? 'End the live first' : '';
  }

  // "Sure? Yes / Keep going" for five seconds before a live starts or ends
  // "On air: Stream · Main screen" or "On air: Window · okular"
  function paintBoard() {
    const scene = ui.last.scene || '';
    let what = scene === WINDOW ? 'Window' : scene;
    if (scene === 'Stream' && ui.screens) {
      const m = (ui.screens.screens || []).find(x => x.connector === ui.screens.streamed);
      if (m) what += ' · ' + m.name + ' screen';
    }
    if (scene === WINDOW && ui.wins) {
      const w = ui.wins.windows.find(x => x.id === ui.wins.shown);
      if (w) what += ' · ' + w.app;
    }
    ui.boardScene.textContent = 'On air: ' + what;
  }

  // Screen setup: the monitors drawn to scale; the streamed one is lit
  async function loadScreens() {
    let d;
    try { d = await call('GET', '/api/live/screens'); }
    catch (e) { if (ui) ui.screenMap.replaceChildren(el('p', { class: 'meta', text: e.message })); return; }
    if (!ui) return;
    ui.screens = d;
    const list = d.screens;
    if (!list.length) { ui.screenMap.replaceChildren(el('p', { class: 'meta', text: 'OBS lists no screens.' })); return; }
    const had = ui.screenMap.contains(document.activeElement);
    const x0 = Math.min(...list.map(m => m.x)), y0 = Math.min(...list.map(m => m.y));
    const W = Math.max(...list.map(m => m.x + m.w)) - x0, H = Math.max(...list.map(m => m.y + m.h)) - y0;
    ui.screenMap.style.aspectRatio = W + ' / ' + H;
    ui.screenMap.replaceChildren(...list.map(m => {
      const b = el('button', { type: 'button', 'aria-pressed': m.connector === d.streamed ? 'true' : 'false',
        onclick: async () => { if (await act('/api/live/screen', { connector: m.connector })) loadScreens(); } },
        [el('b', { text: m.name }), el('span', { text: m.w + ' × ' + m.h })]);
      Object.assign(b.style, { left: (m.x - x0) / W * 100 + '%', top: (m.y - y0) / H * 100 + '%', width: m.w / W * 100 + '%', height: m.h / H * 100 + '%' });
      return b;
    }));
    if (had) ui.screenMap.querySelector('[aria-pressed="true"]')?.focus();
    paintBoard();
  }

  // Window: the open windows, the one on the stream is filled
  async function loadWindows() {
    let d;
    try { d = await call('GET', '/api/live/windows'); }
    catch (e) { if (ui) ui.winList.replaceChildren(el('p', { class: 'meta', text: e.message })); return; }
    if (!ui) return;
    ui.wins = d;
    const had = ui.winList.contains(document.activeElement);
    ui.winList.replaceChildren(...(d.windows.length ? d.windows.map(w => el('button', { class: 'dotc', type: 'button', role: 'radio', 'aria-checked': w.id === d.shown ? 'true' : 'false',
      onclick: async () => { if (await act('/api/live/window', { id: w.id })) loadWindows(); } },
      [el('i'), el('span', { class: 'wname' }, [el('b', { text: w.app }), el('span', { class: 'muted', text: w.title })])]))
      : [el('p', { class: 'meta', text: 'No open windows.' })]));
    if (had) ui.winList.querySelector('[aria-checked="true"]')?.focus();
    paintBoard();
  }

  // the board shows what the stream shows: a small picture from OBS every 2 s while this page is in view
  async function shoot() {
    if (!ui || ui.shooting) return;
    ui.shooting = true;
    while (ui && ui.last.obs === 'running') {
      if (document.visibilityState === 'visible') {
        try { const r = await call('GET', '/api/live/preview'); if (ui && r.img) { ui.shot.src = r.img; ui.amb.src = r.img; ui.shot.hidden = ui.amb.hidden = false; } }
        catch (e) { /* OBS between scenes or closing: the next round tries again */ }
      }
      await new Promise(r => setTimeout(r, 2000));
    }
    if (ui) ui.shooting = false;
  }

  // chat: newest at the bottom; it stays at the bottom unless the user scrolled up to read
  async function sayChatNow() {
    const text = ui.chatIn.value.trim();
    if (!text) return;
    ui.chatGo.disabled = true;
    const r = await act('/api/live/chat', { text });
    ui.chatGo.disabled = false;
    if (r) { ui.chatIn.value = ''; ui.chatIn.focus(); }
  }
  // Twitch emotes as their pictures; the server gives where each sits, in chars
  function withEmotes(l) {
    const chars = Array.from(l.text), out = [];
    let at = 0;
    for (const [id, a, b] of l.emotes || []) {
      if (a < at || b >= chars.length || !/^[\w-]+$/.test(id)) continue;
      if (a > at) out.push(chars.slice(at, a).join(''));
      const name = chars.slice(a, b + 1).join('');
      out.push(el('img', { class: 'emote', alt: name, title: name, loading: 'lazy', src: 'https://static-cdn.jtvnw.net/emoticons/v2/' + id + '/default/dark/2.0' }));
      at = b + 1;
    }
    if (at < chars.length) out.push(chars.slice(at).join(''));
    return out;
  }
  function addChat(lines) {
    const box = ui.chat, stick = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
    ui.chatEmpty.hidden = true;
    for (const l of lines) {
      const name = el('b', { text: l.name });
      if (l.color) name.style.color = l.color;
      const plain = l.kind !== 'msg'; // notes
      box.append(el('p', { class: plain ? 'cnote' : '' }, plain ? [l.text] : [name, ' ', ...withEmotes(l)]));
    }
    while (box.children.length > 100) box.firstChild.remove();
    if (stick) box.scrollTop = box.scrollHeight;
  }

  function confirmLive(live) {
    if (ui.confirming) return;
    ui.confirming = true;
    const back = () => { ui.confirming = false; ui.sure.hidden = true; ui.golive.hidden = false; show(ui.last); };
    ui.sure.hidden = false; ui.golive.hidden = true;
    ui.sure.replaceChildren(
      el('span', { class: 'muted', text: 'Sure?' }),
      btn('Yes', 'btn ' + (live ? 'live' : 'primary'), async () => { back(); await act('/api/live/stream', { action: live ? 'end_live' : 'go_live' }); }),
      btn('Keep going', 'tbtn', back));
    ui.sure.querySelector('.btn').focus();
    setTimeout(() => { if (ui && ui.confirming) back(); }, 5000);
  }

  function open(main, h) {
    close();
    el = h.el; toast = h.toast;
    room = el('div', { class: 'live-room' });
    main.replaceChildren(room);
    if (!LOCAL.includes(location.hostname)) {
      room.append(el('section', { class: 'sec' }, [el('div', { class: 'head' }, [el('h2', { text: 'Open the Live room on the Art Lab computer' })]), el('p', { class: 'meta', text: 'It controls OBS on that PC and answers only there (http://127.0.0.1:8642/#/live).' })]));
      return;
    }
    const ac = new AbortController(); // document listeners end with the room
    const start = async () => {
      ui.waiting = true; show(ui.last);
      setTimeout(() => { if (ui) { ui.waiting = false; show(ui.last); } }, 20000);
      try { await post('/api/live/obs', { action: 'start' }); }
      catch (e) { if (ui) ui.waiting = false; toast(e.message, true); }
    };
    const patchMusic = async body => {
      try { await call('PATCH', '/api/live/music', body); } catch (e) { toast(e.message, true); }
      call('GET', '/api/live/status').then(s => { if (ui) show(s); }, () => {});
    };
    const key = el('input', { type: 'password', 'aria-label': 'Stream key', placeholder: 'New key', autocomplete: 'off' });
    ui = {
      ac, waiting: false, confirming: false, last: { obs: 'closed' },
      onair: el('div', { class: 'onair', role: 'status' }),
      start: btn('Start OBS', 'btn primary', start),
      record: btn('Record', 'tbtn', null), golive: btn('Go live', 'btn primary', null),
      sure: el('span', { class: 'sure', hidden: true }),
      onAirTag: el('small', { text: 'on air', hidden: true }),
      boardMsg: el('strong'), boardSub: el('span', { class: 'meta' }),
      boardScene: el('div', { class: 'game' }),
      shot: el('img', { class: 'shot', alt: '', hidden: true }), shooting: false,
      cards: el('div', { class: 'cards' }),
      amb: el('img', { class: 'amb', alt: '', hidden: true }), // the same picture, blurred behind the monitor: its light
      led: el('i', { class: 'led', 'aria-hidden': 'true' }),
      chatWho: el('span', { class: 'meta num' }),
      health: el('p', { class: 'health num', role: 'status', hidden: true }),
      chat: el('div', { class: 'chat', 'aria-live': 'polite', 'aria-label': 'Twitch chat' }),
      chatEmpty: el('p', { class: 'meta', text: 'Chat shows here while OBS is open and Twitch is connected.' }),
      scenes: el('nav', { class: 'choices scenes', 'aria-label': 'Scenes' }),
      mic: choiceBox('Mic'), share: choiceBox('People in calls'),
      micBig: el('button', { class: 'micbig', type: 'button' }), micLabel: el('span'),
      priv: el('button', { type: 'button', 'aria-pressed': 'false', text: 'Private talk' }),
      inCall: el('div', { class: 'meta' }),
      voiceOff: el('p', { class: 'meta', text: 'The mic and call controls come up with OBS.' }),
      meters: {},
      profiles: choiceBox('Stream to'), profilesNote: el('div', { class: 'meta' }),
      keyState: el('div', { class: 'meta' }),
      keySave: btn('Save in OBS', 'tbtn', async () => {
        const r = await act('/api/live/key', { key: key.value });
        if (r) { key.value = ''; toast(r.service + ' stream key saved in OBS.'); }
      }),
      close: btn('Close OBS', '', () => act('/api/live/obs', { action: 'close' })),
    };
    ui.boardClosed = el('div', { class: 'closed' }, [ui.boardMsg, ui.boardSub]); // Start OBS sits in the top line
    ui.micBig.append(el('i', { 'aria-hidden': 'true' }), ui.micLabel);

    // mic levels: broadcast meters, -60 to 0 dBFS; green to -18, amber to -6, red above; peak held 1.5 s
    const mpos = db => Math.max(0, Math.min(100, (db + 60) / 60 * 100));
    const meter = name => {
      const cover = el('i', { class: 'cover' }), hold = el('b', { class: 'hold', hidden: true });
      const val = el('span', { class: 'mval num', text: '−∞' }), tag = el('small');
      ui.meters[name] = { row: null, cover, hold, val, tag, peak: -100, at: 0, clipAt: 0 };
      // the target zone: loud words should land between -12 and -3 (the mic session's numbers)
      const zone = el('u', { class: 'zone', title: 'Target: loud words land here', style: 'left:' + mpos(-12) + '%;width:' + (mpos(-3) - mpos(-12)) + '%' });
      return ui.meters[name].row = el('div', { class: 'mrow' }, [el('span', { class: 'mname' }, [name, tag]), el('div', { class: 'mbar' }, [cover, zone, hold]), val]);
    };
    ui.voiceOn = el('div', {}, [
      el('div', { class: 'meters', role: 'group', 'aria-label': 'Levels' }, [meter('Mic'), meter('Mic FX'),
        el('div', { class: 'mrow mscale', 'aria-hidden': 'true' }, [el('span'),
          el('div', {}, [-60, -48, -36, -24, -18, -12, -6, 0].map(d => el('span', { style: 'left:' + mpos(d) + '%', text: String(d) }))), el('span')]),
        el('p', { class: 'meta', text: 'Say a few loud words. The bar should reach the blue zone and stay out of the red. The white line marks the loudest moment of the last 2 seconds.' })]),
      el('div', { class: 'rowline' }, [
        el('span', {}, ['Voice on stream', el('span', { class: 'meta', text: 'Normal is your clean voice. Effect is the voice effect picked below.' })]),
        ui.mic
      ]),
      ui.fxBox = el('div', { class: 'fxlist', role: 'group', 'aria-label': 'Voice effects' }),
      el('div', { class: 'rowline' }, [
        el('span', {}, ['Voice sound', ui.soundNote = el('span', { class: 'meta' })]),
        ui.soundBox = choiceBox('Voice sound')
      ]),
      el('div', { class: 'rowline' }, [
        el('span', {}, ['Noise filter', el('span', { class: 'meta', text: 'Removes background sound from your microphone. A stronger step removes more.' })]),
        el('span', { class: 'choices' }, [ui.noiseBox = choiceBox('Noise filter'), el('span', { class: 'gap' }), ui.kbDot = dotc('Keyboard cut', () => setVoice({ keyboard: ui.kbDot.getAttribute('aria-checked') !== 'true' }))])
      ]),
      ui.chainNote = el('p', { class: 'meta', hidden: true, text: 'The voice chain starts with OBS; your pick is kept for then.' }),
      el('div', { class: 'rowline' }, [
        el('span', {}, ['Mic check', ui.checkNote = el('span', { class: 'meta', text: 'Six recordings of 8 seconds each. They show whether your microphone is set up right. Start with Silence, then Talk.' })]),
        ui.checkBtns = el('span', { class: 'choices' })
      ]),
      ui.checkOut = el('div', { class: 'ntest', hidden: true }),
      el('div', { class: 'rowline' }, [
        el('span', {}, ['People in calls', ui.inCall]),
        el('span', { class: 'choices' }, [ui.share, el('span', { class: 'gap' }), ui.priv])
      ])
    ]);

    // voice effects and the noise filter: the presets on the chain OBS hears
    const paintVoice = v => {
      if (!ui || !v) return;
      ui.voiceFx = v;
      const onFx = (ui.last || {}).mic === 'effect';
      ui.fxBox.replaceChildren(...v.presets.map(n => el('button', { type: 'button', class: 'fx', text: n,
        'aria-pressed': String(onFx && v.preset === n), onclick: () => setVoice({ preset: n }) })));
      syncChoices(ui.noiseBox, v.noise_steps.map(st => [st.db, st.name]), v.noise_steps.reduce((a, st) => Math.abs(st.db - v.noise) < Math.abs(a - v.noise) ? st.db : a, 0), db => setVoice({ noise: db }));
      ui.kbDot.hidden = v.keyboard === null; setDot(ui.kbDot, v.keyboard);
      syncChoices(ui.soundBox, v.sounds.map(n => [n, n]), v.sound, n => setVoice({ sound: n }));
      ui.soundNote.textContent = v.sound === 'Custom' ? 'Your own tune is on. A pick here replaces it.'
        : 'Clear is the default, with softer S sounds. Radio is brighter, Warm is fuller.';
      ui.chainNote.hidden = v.chain;
    };
    const setVoice = async body => paintVoice(await act('/api/live/voice', body));
    ui.loadVoice = () => call('GET', '/api/live/voice').then(paintVoice, () => {});
    // Mic check: guided recordings, a table of what was measured, and advice in plain words
    const CHECK_NAMES = { silence: 'Silence', typing: 'Typing', noise: 'Noise', talk: 'Talk', talk_typing: 'Talk + typing', talk_noise: 'Talk + noise' };
    const paintCheck = c => {
      ui.checkBtns.replaceChildren(...c.steps.map(s => {
        const b = btn((c.results[s.key] ? '\u2713 ' : '') + (CHECK_NAMES[s.key] || s.key), 'fx', async () => {
          ui.checkBtns.querySelectorAll('button').forEach(x => { x.disabled = true; });
          ui.checkNote.textContent = 'Recording ' + c.seconds + ' seconds now. ' + s.do + '.';
          const r = await act('/api/live/voice/check', { label: s.key });
          ui.checkNote.textContent = r ? (CHECK_NAMES[s.key] || s.key) + ' is saved. Pick the next one.' : 'That did not work. The voice chain runs while OBS is open.';
          if (r) paintCheck(r); else ui.checkBtns.querySelectorAll('button').forEach(x => { x.disabled = false; });
        });
        b.title = s.do + ' (' + c.seconds + ' s)';
        return b;
      }));
      const done = c.steps.filter(s => c.results[s.key]);
      if (!done.length) { ui.checkOut.hidden = true; return; }
      const cell = (v, warn) => el('td', { class: 'num' + (warn ? ' warn' : ''), text: v == null ? '' : Math.round(v) });
      const rows = done.map(s => { const r = c.results[s.key];
        return el('tr', {}, [el('th', { scope: 'row', text: CHECK_NAMES[s.key] || s.key }),
          cell(r.raw.loud), cell(r.raw.peak, r.raw.peak > -3), cell(r.clean.floor), cell(r.clean.loud), cell(r.clean.peak, r.clean.peak > -1), cell(r.effect.loud)]); });
      ui.checkOut.replaceChildren(
        el('table', { class: 'checktable' }, [
          el('thead', {}, [el('tr', {}, ['Check', 'Mic loud', 'Mic peak', 'Voice quiet', 'Voice loud', 'Voice peak', 'Effect loud'].map(h => el('th', { scope: 'col', text: h })))]),
          el('tbody', {}, rows)]),
        el('p', { class: 'meta', text: 'The numbers are in dB. 0 is the loudest a signal can get, -12 is a healthy loud word, and -60 or lower is quiet. "Mic" is the signal at the audio interface. "Voice" is what the stream hears.' }),
        ...c.advice.map(a => el('p', { class: 'nverdict', text: a })),
        el('div', { class: 'piece-row' }, [el('span', { class: 'meta', text: 'Listen to the last check. It plays on your speaker and not on the stream.' }),
          ...[['raw', 'The mic'], ['clean', 'The voice'], ['effect', 'The effect']].map(([k, t]) => btn(t, 'fx', () => act('/api/live/voice/check/play', { src: k })))]));
      ui.checkOut.hidden = false;
    };
    call('GET', '/api/live/voice/check').then(c => { if (ui) paintCheck(c); }, () => {});
    ui.paintVoice = () => { if (ui.voiceFx) paintVoice(ui.voiceFx); };

    // music popover in the room's top line
    ui.musicOn = dotc('Music on', () => patchMusic({ on: !(ui.last.music || {}).on }));
    ui.musicPc = dotc('Also on my PC', () => patchMusic({ pc: !(ui.last.music || {}).pc }));
    ui.musicVolText = el('span', { class: 'num' });
    ui.musicVol = el('input', { type: 'range', min: -30, max: 0, step: 1, 'aria-label': 'Music volume on the stream',
      oninput: e => { ui.musicVolText.textContent = dbText(Number(e.target.value)); },
      onchange: e => patchMusic({ stream_db: Number(e.target.value) }) });
    ui.musicNow = el('span', { class: 'muted' });
    ui.musicNext = btn('Next', 'tbtn', () => act('/api/live/music/next'));
    ui.musicMenu = el('div', { class: 'lmenu', id: 'music-menu', hidden: true }, [
      ui.musicOn,
      el('div', { class: 'slider' }, [el('div', { class: 'lab' }, [el('span', { text: 'Volume on stream' }), ui.musicVolText]), ui.musicVol, el('div', { class: 'ticks', 'aria-hidden': 'true' })]),
      ui.musicPc,
      el('div', { class: 'between' }, [ui.musicNow, ui.musicNext])
    ]);
    // a text button with a small panel under it; a click outside or Esc closes it
    const popover = (label, menu, onopen) => {
      const b = el('button', { class: 'tbtn', type: 'button', 'aria-haspopup': 'true', 'aria-expanded': 'false', 'aria-controls': menu.id, text: label });
      const shut = () => { menu.hidden = true; b.setAttribute('aria-expanded', 'false'); };
      b.onclick = () => { const opening = menu.hidden; menu.hidden = !opening; b.setAttribute('aria-expanded', String(opening)); if (opening) onopen(); };
      const wrap = el('div', { class: 'lpop' }, [b, menu]);
      document.addEventListener('click', ev => { if (ui && !menu.hidden && !wrap.contains(ev.target)) shut(); }, { signal: ac.signal });
      // on the document: a pick rebuilds the panel's buttons, so focus may be on the page
      document.addEventListener('keydown', ev => { if (ev.key === 'Escape' && !menu.hidden) { shut(); b.focus(); } }, { signal: ac.signal });
      return wrap;
    };
    const pop = popover('Music', ui.musicMenu, () => ui.musicOn.focus());
    ui.musicBtn = pop.firstChild;

    // just AI and just BREAK in the top line; their words are in Setup
    const paintBanners = b => {
      if (!ui || !b) return;
      ui.banners = b;
      for (const k of ['ai', 'break']) {
        ui.ban[k].setAttribute('aria-pressed', b[k] ? 'true' : 'false');
        ui.ban[k].classList.toggle('on', !!b[k]);
        if (document.activeElement !== ui.banWords[k]) ui.banWords[k].value = b.words[k];
      }
      paintCards();
    };
    // drag a card on the stream picture to move it, its corner resizes it; arrow keys
    // move it too, Shift with arrows resizes. The new place goes to OBS on release.
    const CARD = { ai: 'AI', break: 'BREAK' };
    const put = (n, r) => Object.assign(n.style, { left: r.x * 100 + '%', top: r.y * 100 + '%', width: r.w * 100 + '%', height: r.h * 100 + '%' });
    const moveCard = (k, area) => banner(k, { area });
    // drag moves a box, its corner resizes it, the arrow keys move it, Shift with them resizes; send(area) on release
    function dragBox(box, host, r0, send, repaint) {
      box.onpointerdown = e => {
        if (e.button !== 0) return;
        e.preventDefault(); box.setPointerCapture(e.pointerId); ui.dragging = true; box.focus();
        const R = host.getBoundingClientRect(), resize = e.target.tagName === 'I', x0 = e.clientX, y0 = e.clientY, cur = { ...r0 };
        box.onpointermove = m => {
          const dx = (m.clientX - x0) / R.width, dy = (m.clientY - y0) / R.height;
          if (resize) { cur.w = Math.min(Math.max(r0.w + dx, .05), 1 - r0.x); cur.h = Math.min(Math.max(r0.h + dy, .05), 1 - r0.y); }
          else { cur.x = Math.min(Math.max(r0.x + dx, 0), 1 - r0.w); cur.y = Math.min(Math.max(r0.y + dy, 0), 1 - r0.h); }
          put(box, cur);
        };
        box.onpointerup = box.onpointercancel = () => {
          box.onpointermove = box.onpointerup = box.onpointercancel = null; ui.dragging = false;
          if (cur.x !== r0.x || cur.y !== r0.y || cur.w !== r0.w || cur.h !== r0.h) send(cur); else repaint();
        };
      };
      box.onkeydown = e => {
        const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
        if (!d) return;
        e.preventDefault();
        const s = .01, c = { ...r0 };
        if (e.shiftKey) { c.w += d[0] * s; c.h += d[1] * s; } else { c.x += d[0] * s; c.y += d[1] * s; }
        send(c); // the server keeps it on the canvas
      };
    }
    function paintCards() {
      if (ui.dragging) return;
      const b = ui.banners, had = document.activeElement && document.activeElement.dataset.card;
      ui.cards.textContent = '';
      for (const k of ['ai', 'break']) {
        const r0 = b[k] && b.areas && b.areas[k];
        if (!r0) continue;
        const box = el('div', { class: 'card-box', tabindex: '0', 'data-card': k, role: 'group',
          'aria-label': CARD[k] + ' card on the stream. Drag or use the arrow keys to move it; the corner or Shift with the arrows resizes it.' },
          [el('span', { text: CARD[k] }), el('i', { title: 'Resize' })]);
        put(box, r0);
        dragBox(box, ui.cards, r0, a => moveCard(k, a), paintCards);
        ui.cards.append(box);
        if (had === k) box.focus();
      }
    }

    // Layout: the game fitted in its frame; Right/Left/Top/Bottom attach strips with the windows the user adds
    const MODES = [['float', 'On top'], ['right', 'Right'], ['left', 'Left'], ['top', 'Top'], ['bottom', 'Bottom']];
    const layoutSet = async body => { const r = await act('/api/live/layout', body); if (r) paintLayout(r); };
    const pieceSet = async body => { const r = await act('/api/live/piece', body); if (r) paintLayout(r); return r; };
    function paintLayout(d) {
      if (!ui || !d || ui.dragging) return;
      ui.layout = d;
      syncChoices(ui.modeBox, MODES, d.mode, m => layoutSet({ mode: m }));
      syncChoices(ui.screenBox, [[true, 'Show it'], [false, 'No screen']], d.screen, v => layoutSet({ screen: v }));
      const split = d.mode !== 'float';
      ui.sizeBox.hidden = !split;
      if (document.activeElement !== ui.size) ui.size.value = Math.round(d.size * 100);
      ui.sizeText.textContent = Math.round(d.size * 100) + ' %';
      ui.sizeFit.hidden = d.auto;
      // one slider per strip on screen: its own size, or "Follow layout" to go back to the shared one
      const strips = d.strips || [];
      ui.stripSizes.hidden = strips.length < 2;
      ui.stripSizes.replaceChildren(...strips.map(st => {
        const name = st.side[0].toUpperCase() + st.side.slice(1) + ' strip';
        const out = el('output', { text: Math.round(st.size * 100) + ' %' });
        const r = el('input', { type: 'range', min: 10, max: 50, step: 1, value: Math.round(st.size * 100), 'aria-label': 'Size of the ' + st.side + ' strip',
          oninput: () => { out.textContent = r.value + ' %'; }, onchange: () => layoutSet({ side: st.side, size: r.value / 100 }) });
        return el('label', { class: 'fade' }, [el('span', { text: name }), r, out,
          st.own ? btn('Follow layout', 'tbtn muted', () => layoutSet({ side: st.side, auto: true })) : null]);
      }));
      // sharp black frames: the game and every piece look like monitors attached to each other
      ui.frames.textContent = '';
      const rects = d.pieces.filter(p => p.rect);
      const tint = k => ((d.styles || []).find(x => x.key === k) || {}).color;
      for (const r of [d.game, ...(split ? rects.map(p => p.rect) : [])]) { const f = el('div', { class: 'frame' }); put(f, r); ui.frames.append(f); }
      const had = document.activeElement && document.activeElement.dataset.piece;
      ui.pieceBoxes.textContent = '';
      for (const p of rects) {
        const box = el('div', { class: 'card-box piece', tabindex: '0', 'data-piece': p.id, role: 'group',
          'aria-label': p.name + ' on the stream. Drag or use the arrow keys to move it; the corner or Shift with the arrows resizes it.' },
          [el('span', { text: p.name }), el('i', { title: 'Resize' })]);
        put(box, p.rect);
        if (p.color || tint(p.style)) box.style.borderColor = p.color || tint(p.style);
        dragBox(box, ui.pieceBoxes, p.rect, a => pieceSet({ id: p.id, box: a }), () => paintLayout(ui.layout));
        ui.pieceBoxes.append(box);
        if (had === p.id) box.focus();
      }
      ui.pieceList.replaceChildren(...d.pieces.map(p => {
        const on = dotc(p.name, () => pieceSet({ id: p.id, visible: !p.visible }));
        setDot(on, p.visible);
        const row = [on];
        const pick = el('select', { class: 'style-pick', 'aria-label': 'Frame for ' + p.name,
          onchange: () => pieceSet({ id: p.id, style: pick.value }) },
          [['none', 'No frame'], ...(d.styles || []).map(x => [x.key, x.label])].map(([k, t]) => el('option', { value: k, text: t })));
        pick.value = p.style || 'none';
        const c = p.color || tint(p.style);
        if (c) pick.style.borderColor = c;
        if (p.kind !== 'input') row.push(pick); // an OBS source like the VM screen has no frame
        const st = (d.styles || []).find(x => x.key === p.style);
        if (st && p.kind !== 'input') {
          // The user's own words and colour on the frame; an empty title brings the style's back
          const title = el('input', { type: 'text', class: 'title-edit', maxlength: 32, value: p.title || '', placeholder: st.label,
            'aria-label': 'Title on the frame of ' + p.name, onchange: () => pieceSet({ id: p.id, title: title.value }) });
          const color = el('input', { type: 'color', class: 'color-edit', value: (p.color || st.color).toLowerCase(),
            'aria-label': 'Frame colour of ' + p.name, onchange: () => pieceSet({ id: p.id, color: color.value }) });
          row.push(title, color);
          if (p.color) row.push(btn('Reset colour', 'tbtn muted', () => pieceSet({ id: p.id, color: '' })));
        }
        // how solid it shows on the stream; sent when let go, so OBS gets one change, not fifty
        const shown = el('output', { text: (p.opacity || 100) + ' %' });
        const fade = el('input', { type: 'range', min: 20, max: 100, step: 5, value: p.opacity || 100, 'aria-label': 'How solid ' + p.name + ' shows on the stream',
          oninput: () => { shown.textContent = fade.value + ' %'; }, onchange: () => pieceSet({ id: p.id, opacity: +fade.value }) });
        row.push(el('label', { class: 'fade' }, [el('span', { text: 'Solid' }), fade, shown]));
        if (split) {
          // which side this window sits on; "Same as layout" follows the strip buttons above
          const side = el('select', { class: 'side-pick', 'aria-label': 'Side of the stream for ' + p.name, onchange: () => pieceSet({ id: p.id, side: side.value }) },
            [['', 'Same as layout'], ['left', 'Left'], ['right', 'Right'], ['top', 'Top'], ['bottom', 'Bottom']].map(([v, t]) => el('option', { value: v, text: t })));
          side.value = p.side || '';
          row.push(el('label', { class: 'fade' }, [el('span', { text: 'Side' }), side]));
        }
        if (split && p.visible && !p.slot) row.push(btn('In strip', 'tbtn muted', () => pieceSet({ id: p.id, slot: true })));
        row.push(btn('Remove', 'tbtn muted', () => pieceSet({ id: p.id, remove: true })));
        return el('div', { class: 'piece-row' }, row);
      }));
    }
    ui.loadLayout = () => call('GET', '/api/live/layout').then(paintLayout, () => {});
    async function loadAddList() {
      let d;
      try { d = await call('GET', '/api/live/windows'); }
      catch (e) { ui.addList.replaceChildren(el('p', { class: 'meta', text: e.message })); return; }
      const obsRows = ((ui.layout || {}).inputs || []).map(n => el('button', { class: 'dotc', type: 'button',
        onclick: async () => { if (await pieceSet({ add_input: n })) ui.addWins.hidden = true; } },
        [el('i'), el('span', { class: 'wname' }, [el('b', { text: n }), el('span', { class: 'muted', text: 'OBS source' })])]));
      ui.addList.replaceChildren(...obsRows, ...(d.windows.length ? d.windows.map(w => el('button', { class: 'dotc', type: 'button',
        onclick: async () => { if (await pieceSet({ add: w.id })) ui.addWins.hidden = true; } },
        [el('i'), el('span', { class: 'wname' }, [el('b', { text: w.app }), el('span', { class: 'muted', text: w.title })])]))
        : [el('p', { class: 'meta', text: 'No open windows.' })]));
    }
    ui.layout = null;
    ui.frames = el('div', { class: 'frames', 'aria-hidden': 'true' });
    ui.pieceBoxes = el('div', { class: 'cards' });
    ui.modeBox = choiceBox('Layout');
    ui.screenBox = choiceBox('Game screen');
    ui.size = el('input', { type: 'range', id: 'strip-size', min: 20, max: 50, step: 1,
      onchange: () => layoutSet({ size: ui.size.value / 100 }), oninput: () => { ui.sizeText.textContent = ui.size.value + ' %'; } });
    ui.sizeText = el('span', { class: 'num muted' });
    ui.sizeFit = btn('Fit to game', 'tbtn muted', () => layoutSet({ auto: true }));
    ui.stripSizes = el('div', { class: 'piece-row strip-sizes', hidden: true });
    ui.sizeBox = el('div', { class: 'sizebox' }, [el('label', { class: 'meta', for: 'strip-size', text: 'Strip size' }), ui.size, ui.sizeText, ui.sizeFit]);
    ui.pieceList = el('div', { class: 'pieces' });
    ui.addList = el('div', { class: 'winlist', 'aria-label': 'Windows you can add' });
    ui.addWins = el('div', { class: 'wins', hidden: true }, [ui.addList]);
    ui.layoutBar = el('div', { class: 'layoutbar' }, [
      el('p', { class: 'meta', text: 'Choose where the windows sit. "On top" floats them over the game. Left, Right, Top and Bottom put them in a strip beside it.' }),
      ui.modeBox, ui.sizeBox, ui.stripSizes,
      el('p', { class: 'meta', text: '"No screen" keeps the game screen off the stream. Only the windows and cards show. It can take 5 seconds.' }),
      ui.screenBox,
      el('p', { class: 'meta', text: 'These windows are on the stream. Click the dot to show or hide one. Side moves it to another strip. Drag it on the picture above to place it freely.' }),
      ui.pieceList,
      btn('Add a window or screen', 'btn', () => { ui.addWins.hidden = !ui.addWins.hidden; if (!ui.addWins.hidden) loadAddList(); }),
      ui.addWins
    ]);
    ui.loadBanners = () => call('GET', '/api/live/banners').then(paintBanners, () => {});
    const banner = async (which, body) => { const r = await act('/api/live/banner', Object.assign({ which }, body)); if (r) paintBanners(r); return r; };
    ui.banners = {};
    ui.ban = {
      ai: btn('AI', 'tbtn ban', () => banner('ai', { on: !ui.banners.ai })),
      break: btn('BREAK', 'tbtn ban', () => banner('break', { on: !ui.banners.break }))
    };
    ui.ban.ai.title = 'The AI card on the stream';
    ui.ban.break.title = 'Black screen, the break card and music';
    const saveWords = async k => { const r = await banner(k, { text: ui.banWords[k].value }); if (r) toast('Card updated.'); };
    const words = k => el('input', { type: 'text', id: 'ban-' + k, maxlength: 24, autocomplete: 'off',
      onkeydown: e => { if (e.key === 'Enter') saveWords(k); } });
    ui.banWords = { ai: words('ai'), break: words('break') };

    // under the board: Stream | Window, Screen setup; the window list while Window is on air
    ui.screenMap = el('div', { class: 'mons', role: 'group', 'aria-label': 'Screens' });
    ui.screenMenu = el('div', { class: 'lmenu wide', id: 'screen-menu', hidden: true }, [el('div', { class: 'meta', text: 'Which screen goes on the stream' }), ui.screenMap]);
    ui.sceneBar = el('div', { class: 'scenebar' }, [ui.scenes, popover('Screen setup', ui.screenMenu, loadScreens)]);
    ui.winList = el('div', { class: 'winlist', role: 'radiogroup', 'aria-label': 'Window on the stream' });
    ui.winBox = el('div', { class: 'wins', hidden: true }, [
      el('div', { class: 'between' }, [el('span', { class: 'meta', text: 'Window on the stream' }), btn('Refresh', 'tbtn', loadWindows)]),
      ui.winList
    ]);

    // Twitch: stream setups, send to Twitch, token
    ui.twitchState = el('div', { class: 'meta' });
    ui.twitchGame = null; ui.twitchDrafts = {};
    ui.setupList = el('div', { class: 'setups', role: 'radiogroup', 'aria-label': 'Stream setups' });
    const count = () => {
      ui.titleCount.textContent = ui.twitchTitle.value.length + ' / 140';
      ui.tagsCount.textContent = ui.twitchTags.value.split(',').filter(t => t.trim()).length + ' / 10 tags';
    };
    ui.setupName = el('input', { type: 'text', id: 'setup-name', maxlength: 40, autocomplete: 'off' });
    ui.twitchTitle = el('input', { type: 'text', id: 'setup-title', maxlength: 140, autocomplete: 'off', oninput: count });
    ui.twitchTags = el('input', { type: 'text', id: 'setup-tags', autocomplete: 'off', placeholder: 'Comma separated', oninput: count });
    ui.titleCount = el('span', { class: 'num muted' });
    ui.tagsCount = el('span', { class: 'num muted' });
    const field = (id, label, input, extra) => el('div', { class: 'field' }, [el('div', { class: 'between' }, [el('label', { class: 'meta', for: id, text: label }), extra || null]), input]);
    // the list sorted by name; rebuilt only when names change, so keyboard focus stays
    const paintSetups = () => {
      const keys = Object.keys(ui.twitchDrafts).sort((a, b) => ui.twitchDrafts[a].name.localeCompare(ui.twitchDrafts[b].name));
      const sig = keys.map(k => k + '\t' + ui.twitchDrafts[k].name + '\t' + ui.twitchDrafts[k].game_name).join('\n');
      if (ui.setupList.dataset.key !== sig) {
        ui.setupList.dataset.key = sig;
        // just the name (with its emoji), no game line
        ui.setupList.replaceChildren(...keys.map(k => el('button', { type: 'button', role: 'radio', 'data-k': k, title: ui.twitchDrafts[k].game_name, onclick: () => pickGame(k) }, [
          el('span', { class: 'sn', text: ui.twitchDrafts[k].name })
        ])));
      }
      Array.from(ui.setupList.children).forEach(b => b.setAttribute('aria-checked', b.dataset.k === ui.twitchGame ? 'true' : 'false'));
    };
    const pickGame = g => {
      ui.twitchGame = g;
      const d = ui.twitchDrafts[g] || {};
      ui.setupName.value = d.name || ''; ui.twitchTitle.value = d.title || ''; ui.twitchTags.value = d.tags || '';
      twitchReset.textContent = d.added ? 'Delete' : 'Back to preset';
      twitchReset.hidden = !d.added && !d.edited;
      ui.addFrom.textContent = d.name ? 'Starts as a copy of ' + d.name + '.' : '';
      count(); paintSetups(); keepInSetup();
    };
    const loadTwitch = async () => {
      try {
        const c = await call('GET', '/api/live/twitch'); if (!ui) return;
        ui.twitchDrafts = c.drafts || {};
        pickGame(ui.twitchDrafts[ui.twitchGame] ? ui.twitchGame : Object.keys(ui.twitchDrafts).sort((a, b) => ui.twitchDrafts[a].name.localeCompare(ui.twitchDrafts[b].name))[0]);
      } catch (e) { toast(e.message, true); }
    };
    const keepDraft = r => { ui.twitchDrafts[ui.twitchGame] = Object.assign({}, ui.twitchDrafts[ui.twitchGame], r); };
    const twitchSync = btn('Send to Twitch', 'btn', async () => {
      const r = await act('/api/live/twitch/sync', { game: ui.twitchGame, title: ui.twitchTitle.value, tags: ui.twitchTags.value });
      if (r && r.rate_limited) toast('Twitch needs a short break, ' + r.wait_s + ' s.', true);
      else if (r) toast('Twitch now shows ' + ui.twitchDrafts[ui.twitchGame].name + '.');
    });
    const twitchSave = btn('Save', 'tbtn', async () => {
      const r = await act('/api/live/twitch/drafts/' + encodeURIComponent(ui.twitchGame), { name: ui.setupName.value, title: ui.twitchTitle.value, tags: ui.twitchTags.value }, 'PUT');
      if (r) { keepDraft(r); pickGame(ui.twitchGame); toast('Setup saved.'); }
    });
    const twitchReset = btn('Back to preset', 'tbtn muted', async () => {
      const d = ui.twitchDrafts[ui.twitchGame] || {};
      const r = await act('/api/live/twitch/drafts/' + encodeURIComponent(ui.twitchGame), { reset: true }, 'PUT');
      if (r === undefined) return;
      if (d.added) { delete ui.twitchDrafts[ui.twitchGame]; ui.twitchGame = null; toast(d.name + ' deleted.'); loadTwitch(); }
      else { keepDraft(r); pickGame(ui.twitchGame); }
    });
    // Add: a new setup that starts as a copy of the chosen one (same game), with its own name
    ui.addName = el('input', { type: 'text', id: 'setup-add', maxlength: 40, autocomplete: 'off', placeholder: 'Name, like 🎨 Portraits',
      onkeydown: e => { if (e.key === 'Enter') addSetup(); if (e.key === 'Escape') ui.addBox.hidden = true; } });
    ui.addFrom = el('div', { class: 'meta' });
    const addSetup = async () => {
      const r = await act('/api/live/twitch/drafts', { name: ui.addName.value, from: ui.twitchGame });
      if (!r) return;
      ui.twitchDrafts[r.key] = r; ui.addName.value = ''; ui.addBox.hidden = true;
      pickGame(r.key); ui.twitchTitle.focus(); toast(r.name + ' added.');
    };
    ui.addBox = el('div', { class: 'addbox', hidden: true }, [
      el('label', { class: 'meta', for: 'setup-add', text: 'New setup' }), ui.addName, ui.addFrom,
      el('div', { class: 'between' }, [btn('Add', 'tbtn', addSetup), btn('Cancel', 'tbtn muted', () => { ui.addBox.hidden = true; })])
    ]);
    const addOpen = btn('+ Add setup', 'tbtn', () => { ui.addBox.hidden = false; ui.addName.focus(); });
    const twitchConnect = btn('Connect', 'tbtn', async () => { const r = await act('/api/live/twitch/token', { token: ui.twitchToken.value }); if (r) { ui.twitchToken.value = ''; toast('Connected as ' + r.login + '.'); loadTwitch(); } });
    const twitchDisconnect = btn('Disconnect', 'tbtn muted', async () => { try { await call('DELETE', '/api/live/twitch/token'); toast('Twitch disconnected.'); } catch (e) { toast(e.message, true); } });

    // speech maker: write or improve with the text model; "Back to my words" brings the first text back
    ui.lang = 'en';
    ui.langBox = choiceBox('Language');
    ui.langOpts = [['en', 'English']];
    const pickLang = l => { ui.lang = l; syncChoices(ui.langBox, ui.langOpts, l, pickLang); };
    pickLang('en');
    call('GET', '/api/live/speech/languages').then(ls => {
      if (!ls.length) return;
      ui.langOpts = ls;
      pickLang(ls.some(l => l[0] === ui.lang) ? ui.lang : ls[0][0]);
    }, () => {});
    ui.speechText = el('textarea', { id: 'speech-text', class: 'speech', rows: 6, placeholder: 'What should it say? A few words are enough.' });
    ui.speechOriginal = null;
    ui.speechCost = el('span', { class: 'num muted' });
    const speechAsk = async mode => {
      const mine = ui.speechText.value;
      if (ui.speechOriginal === null) ui.speechOriginal = mine;
      const r = await act('/api/live/speech/text', { mode, text: mine, lang: ui.lang });
      if (r) { ui.speechText.value = r.text; ui.speechBack.hidden = false; ui.speechCost.textContent = '$' + r.usd.toFixed(5); }
    };
    ui.speechBack = btn('Back to my words', 'tbtn muted', () => { ui.speechText.value = ui.speechOriginal; ui.speechOriginal = null; ui.speechBack.hidden = true; ui.speechCost.textContent = ''; });
    ui.speechBack.hidden = true;

    // "Say it" in their own local voice clone (Voice Lab), one speech job. The card gate starts
    // Voice Lab: the first line takes about a minute, the next ones a few seconds. The line plays on this PC, which
    // OBS hears as desktop sound; the mic is muted while it plays so the stream hears one voice.
    ui.sayLine = el('p', { class: 'meta', role: 'status' });
    // the line must be stoppable and playable again: a visible player plus Stop while it plays
    ui.sayAudio = el('audio', { preload: 'auto', controls: '', class: 'sayplayer', hidden: true });
    ui.sayStop = btn('Stop', 'tbtn', () => { ui.sayAudio.pause(); ui.sayAudio.currentTime = 0; });
    ui.sayStop.hidden = true;
    ui.sayAudio.addEventListener('play', () => { ui.sayStop.hidden = false; });
    ui.sayAudio.addEventListener('pause', () => { ui.sayStop.hidden = true; });
    const wait = ms => new Promise(r => setTimeout(r, ms));
    const playLine = async url => {
      const before = ui.last && ui.last.obs === 'running' ? ui.last.mic : null;
      const hush = before === 'normal' || before === 'effect';
      if (hush) await call('POST', '/api/live/mic', { mode: 'mute' }).catch(() => {});
      try {
        ui.sayAudio.src = url; ui.sayAudio.hidden = false;
        await ui.sayAudio.play();
        // ends, fails or Stop/pause: the mic comes back
        await new Promise(r => { ui.sayAudio.onended = ui.sayAudio.onerror = ui.sayAudio.onpause = r; });
        ui.sayAudio.onended = ui.sayAudio.onerror = ui.sayAudio.onpause = null;
      } finally { if (hush) await call('POST', '/api/live/mic', { mode: before }).catch(() => {}); }
    };
    const sayIt = async () => {
      const text = ui.speechText.value.trim();
      if (!text) { toast('Write what it should say first.'); return; }
      if (ui.saying) return;
      ui.sayAudio.play().catch(() => {}); // this click unlocks the player for the line that comes later
      ui.saying = true; ui.sayBtn.disabled = true; ui.sayLine.textContent = 'Making your voice…';
      try {
        if (ui.voice !== 'local') {
          const t1 = Date.now();
          ui.sayLine.textContent = 'ElevenLabs is speaking…';
          const r = await act('/api/live/speech/eleven', { text, voice: ui.voice, folder: ui.keepIn.value });
          if (!r) { ui.sayLine.textContent = ''; return; }
          ui.sayLine.textContent = 'Playing.';
          await playLine(libUrl(r.path));
          ui.sayLine.textContent = 'Said in ' + Math.round((Date.now() - t1) / 1000) + ' s.';
          return;
        }
        let job = await act('/api/jobs', { kind: 'speech', params: { text, lang: ui.lang, voice: 'owner' } });
        const t0 = Date.now();
        while (job && !['done', 'failed', 'cancelled'].includes(job.status)) {
          if (job.status === 'waiting_ok') await call('POST', '/api/jobs/' + job.id + '/ok', {}).catch(() => {}); // Say it is the OK
          // nobody took the job: the voice worker or Voice Lab is off
          const idle = job.status === 'queued' && Date.now() - t0 > 30000;
          ui.sayLine.textContent = (idle ? 'Still waiting. Voice Lab or its helper may be off.' : job.status_line || 'Making your voice…') + ' · ' + Math.round((Date.now() - t0) / 1000) + ' s';
          if (Date.now() - t0 > 600000) {
            // a line nobody makes must not wait in the queue for days
            await call('POST', '/api/jobs/' + job.id + '/cancel', {}).catch(() => {});
            throw new Error('Your voice took more than 10 minutes and was stopped. Voice Lab may be off.');
          }
          await wait(1200);
          job = await call('GET', '/api/jobs/' + job.id);
        }
        if (!job) { ui.sayLine.textContent = ''; return; }
        if (job.status !== 'done' || !job.result_asset_ids.length) { ui.sayLine.textContent = job.error || 'The voice could not be made.'; return; }
        // a copy goes into the library folder, next to the ElevenLabs lines
        call('POST', '/api/live/library/keep', { asset: job.result_asset_ids[0], folder: ui.keepIn.value, text }).then(ui.loadLibrary, e => toast(e.message, true));
        ui.sayLine.textContent = 'Playing.';
        await playLine('/files/' + job.result_asset_ids[0]);
        ui.sayLine.textContent = 'Said in ' + Math.round((Date.now() - t0) / 1000) + ' s.';
      } catch (e) { ui.sayLine.textContent = e.message || String(e); }
      finally { ui.saying = false; ui.sayBtn.disabled = false; if (ui) ui.loadLibrary(); }
    };
    // Dictate: speak instead of typing; the words land in the box above (Hex, on this PC, nothing leaves it)
    ui.dictating = false;
    ui.dictBtn = btn('Dictate', 'tbtn', async () => {
      if (!ui.dictating) {
        const r = await act('/api/live/dictate', { action: 'start' });
        if (!r) return;
        ui.dictating = true; ui.dictBtn.textContent = 'Stop and write'; ui.dictBtn.classList.add('on'); ui.sayLine.textContent = 'Listening. Speak, then press Stop and write.';
      } else {
        ui.dictBtn.disabled = true; ui.sayLine.textContent = 'Writing down what you said…';
        const r = await act('/api/live/dictate', { action: 'stop' });
        ui.dictating = false; ui.dictBtn.disabled = false; ui.dictBtn.textContent = 'Dictate'; ui.dictBtn.classList.remove('on');
        if (r && r.text) { ui.speechText.value = (ui.speechText.value.trim() + ' ' + r.text).trim(); ui.sayLine.textContent = ''; ui.speechText.focus(); }
        else ui.sayLine.textContent = 'No speech was heard.';
      }
    });
    ui.dictBtn.title = 'Speak instead of typing. Your words are written into the box.';
    ui.sayBtn = btn('Say it', 'btn primary', sayIt);
    // the Live library: a Desktop folder the user feeds; Voice per stream setup, Music, SFX
    const libUrl = path => '/api/live/library/file?path=' + encodeURIComponent(path);
    ui.keepIn = el('select', { id: 'keep-in', class: 'style-pick' });
    function keepInSetup() {
      const f = ui.lib && ui.lib.setups[ui.twitchGame];
      if (f && Array.from(ui.keepIn.options).some(o => o.value === f)) ui.keepIn.value = f;
    }
    const sounds = new Set(); // SFX play over each other and over the voice; Stop ends them all
    // the pad lights while its sound plays
    const playSfx = (path, pad) => {
      const a = new Audio(libUrl(path));
      a.pad = pad; sounds.add(a); pad.classList.add('on');
      const done = () => { sounds.delete(a); if (![...sounds].some(o => o.pad === pad)) pad.classList.remove('on'); };
      a.onended = a.onerror = a.onpause = done;
      a.play().catch(e => { done(); toast(e.message, true); });
    };
    const stopSfx = btn('Stop sounds', 'tbtn', () => { sounds.forEach(a => a.pause()); sounds.clear(); });
    // "just give me the areas nice big images that I can click": a wall of areas, one open at a time
    const GENERAL = 'General', RANDOM = 'Voice/Random';
    ui.libArea = null;
    ui.libBody = el('div', { class: 'libbody' });
    ui.libDir = el('span', { class: 'meta' });
    const LIB_EMPTY = {
      voice: 'Lines you make with Say it land here, in the folder of the stream setup. Your own voice files can go into Voice too.',
      music: 'Drop your songs into the Music folder. They show up here within a few seconds.',
      sfx: 'Drop short sounds into the SFX folder. They play on the stream, over everything else.'
    };
    const plural = (n, word) => n + ' ' + word + (n === 1 ? '' : 's');
    const generalFirst = (a, b) => ((b === '' || b === GENERAL) - (a === '' || a === GENERAL)) || a.localeCompare(b);
    const areasOf = lib => [
      { key: 'Music', name: 'Music', kind: 'music', unit: 'song', files: lib.music },
      { key: 'SFX', name: 'Sounds', kind: 'sfx', unit: 'sound', files: lib.sfx },
      ...lib.folders.map(f => ({ key: 'Voice/' + f, name: f, kind: 'voice', unit: 'line', files: lib.voice.filter(v => (v.group || GENERAL) === f) }))
    ];
    const cover = key => ui.lib.covers[key] ? el('img', { src: libUrl(ui.lib.covers[key]), alt: '' }) : el('span', { class: 'nocover', 'aria-hidden': 'true' });
    const openArea = key => {
      const from = ui.libArea;
      ui.libArea = key; paintLibrary();
      const next = key ? ui.libBody.querySelector('.libback') : ui.libBody.querySelector('[data-area="' + CSS.escape(from || '') + '"]');
      if (next) next.focus({ preventScroll: true });
      ui.libSec.scrollIntoView({ block: 'nearest' });
    };
    const tile = a => el('button', { class: 'libtile', type: 'button', 'data-area': a.key, onclick: () => openArea(a.key) }, [
      cover(a.key), el('b', { text: a.name }),
      el('span', { class: 'meta', text: !a.files.length ? 'Empty' : a.key === RANDOM ? a.files.length + ' to sort' : plural(a.files.length, a.unit) })]);
    // a voice line: what it is called, then its words; the click plays it
    const lineCard = f => {
      const m = f.name.match(/^(.*) \((ElevenLabs|my voice)\)( \d+)?$/);
      const card = el('button', { class: 'linecard', type: 'button' }, [
        el('b', { text: (m ? m[1] : f.name).replace(/^\d+ /, '').replace(' - ', ': ') }),
        f.text ? el('span', { class: 'words', text: f.text }) : null,
        m && m[2] === 'my voice' ? el('span', { class: 'meta', text: 'My voice' }) : null]);
      card.onclick = async () => {
        ui.libBody.querySelectorAll('.linecard.on').forEach(c => c.classList.remove('on'));
        card.classList.add('on');
        try { await playLine(libUrl(f.path)); } finally { card.classList.remove('on'); }
      };
      return card;
    };
    // "a new area called random for this to be sorted, then nice tools to sort it": one line at a time,
    // a click on an area (or its number key) moves it there with its words, a new name makes a new area
    ui.sorting = null; // { key, at } while a Voice area is sorted
    const sortStart = key => { ui.sorting = { key, at: 0 }; paintLibrary(); };
    const sortEnd = () => { ui.sorting = null; paintLibrary(); };
    const sortMove = async (f, folder) => {
      const r = await act('/api/live/library/move', { path: f.path, folder });
      if (r) { toast('Moved to ' + r.path.split('/')[1] + '.'); await ui.loadLibrary(); }
    };
    const sortView = (a, bar) => {
      const s = ui.sorting;
      if (s.at >= a.files.length) {
        return [bar, el('div', { class: 'sortdone' }, [
          el('p', { text: a.files.length ? 'That was the last one. ' + plural(a.files.length, 'line') + (a.files.length === 1 ? ' stays' : ' stay') + ' in ' + a.name + '.' : 'All sorted. ' + a.name + ' is empty.' }),
          el('span', { class: 'sortacts' }, [a.files.length ? btn('Start again', 'tbtn', () => sortStart(a.key)) : null, btn('Done', 'btn primary', sortEnd)])])];
      }
      const f = a.files[s.at];
      const m = f.name.match(/^(.*) \((ElevenLabs|my voice)\)( \d+)?$/);
      const targets = ui.lib.folders.filter(name => 'Voice/' + name !== a.key);
      const newName = el('input', { type: 'text', class: 'sortnew', maxlength: 40, autocomplete: 'off', placeholder: 'New area', 'aria-label': 'Name of a new area',
        onkeydown: e => { if (e.key === 'Enter' && newName.value.trim()) sortMove(f, newName.value); } });
      return [bar, el('div', { class: 'sortbox' }, [
        el('div', { class: 'sortcard' }, [
          el('span', { class: 'meta', text: 'Line ' + (s.at + 1) + ' of ' + a.files.length + (m ? ' · ' + (m[2] === 'my voice' ? 'My voice' : m[2]) : '') }),
          el('b', { text: (m ? m[1] : f.name).replace(/^\d+ /, '').replace(' - ', ': ') }),
          f.text ? el('p', { class: 'words', text: f.text }) : null,
          el('span', { class: 'sortacts' }, [
            btn('Listen', 'btn', () => playLine(libUrl(f.path))),
            btn('Skip', 'tbtn', () => { s.at += 1; paintLibrary(); }),
            btn('Stop sorting', 'tbtn', sortEnd)])]),
        el('h4', { text: 'Move it to' }),
        el('div', { class: 'sorttargets' }, targets.map((name, i) => el('button', { class: 'sorttarget', type: 'button', title: i < 9 ? 'Key ' + (i + 1) : '', onclick: () => sortMove(f, name) }, [
          cover('Voice/' + name), el('span', { text: name }), i < 9 ? el('kbd', { text: String(i + 1) }) : null]))),
        el('div', { class: 'sortnewrow' }, [newName, btn('Make area and move', 'tbtn', () => { if (newName.value.trim()) sortMove(f, newName.value); })])])];
    };
    document.addEventListener('keydown', e => {
      const a = ui && ui.sorting && ui.lib && areasOf(ui.lib).find(x => x.key === ui.sorting.key);
      if (!a || e.target.closest('input, textarea, select') || e.ctrlKey || e.altKey || e.metaKey) return;
      const f = a.files[ui.sorting.at], n = Number(e.key);
      const targets = ui.lib.folders.filter(name => 'Voice/' + name !== a.key);
      if (f && n >= 1 && n <= 9 && targets[n - 1]) { e.preventDefault(); sortMove(f, targets[n - 1]); }
      else if (e.key === 'Escape') sortEnd();
    }, { signal: ac.signal });
    // "easier to navigate and faster, not this endless scroll": one group of pads at a time
    ui.sfxGroup = null;
    const soundPads = files => {
      const groups = [...new Set(files.map(f => f.group))].sort(generalFirst);
      if (!groups.includes(ui.sfxGroup)) ui.sfxGroup = groups[0];
      const options = groups.map(g => [g, (g || GENERAL) + ' · ' + files.filter(f => f.group === g).length]);
      const chips = choiceBox('Sound groups', 'chips');
      const pads = el('div', { class: 'pads' });
      const pick = g => {
        ui.sfxGroup = g;
        syncChoices(chips, options, g, pick);
        pads.replaceChildren(...files.filter(f => f.group === g).map(f => {
          const pad = el('button', { class: 'pad', type: 'button', text: f.name.replace(/^\d+ /, '') });
          pad.onclick = () => playSfx(f.path, pad);
          return pad;
        }));
      };
      pick(ui.sfxGroup);
      return [chips, pads];
    };
    // "the player also nice and sleek with proper settings"; it plays on the stream music, not in the page
    const clock = sec => Math.floor(sec / 60) + ':' + String(Math.floor(sec % 60)).padStart(2, '0');
    const mine = m => !!ui.lib && (m.playing_from || '').startsWith(ui.lib.dir + '/Music');
    ui.musicSource = 'mine';
    const refresh = () => call('GET', '/api/live/status').then(s => { if (ui) show(s); }, () => {});
    const playSong = f => act('/api/live/library/music', { path: f.path }).then(refresh);
    const playMine = () => {
      const list = ui.lib ? ui.lib.music : [];
      if (!list.length) { toast('Put your songs into the Music folder first.', true); return; }
      const inOrder = (ui.last.music || {}).shuffle === false;
      playSong(inOrder ? [...list].sort((a, b) => a.path.localeCompare(b.path))[0] : list[Math.floor(Math.random() * list.length)]);
    };
    const P = {
      title: el('b', { class: 'ptitle' }), from: el('span', { class: 'meta' }),
      fill: el('i'), time: el('span', { class: 'num' }), source: choiceBox('Plays'), volText: el('span', { class: 'num' }),
      shuffle: dotc('Shuffle', () => patchMusic({ shuffle: !(ui.last.music || {}).shuffle })),
      pc: dotc('Also on my PC', () => patchMusic({ pc: !(ui.last.music || {}).pc }))
    };
    P.play = btn('Play', 'btn primary pplay', () => (ui.last.music || {}).on ? patchMusic({ on: false }) : ui.musicSource === 'mine' ? playMine() : patchMusic({ on: true }));
    P.next = btn('Next', 'btn', () => act('/api/live/music/next').then(refresh));
    P.vol = el('input', { type: 'range', min: -30, max: 0, step: 1, 'aria-label': 'Music volume on the stream',
      oninput: e => { P.volText.textContent = dbText(Number(e.target.value)); },
      onchange: e => patchMusic({ stream_db: Number(e.target.value) }) });
    P.cover = el('div', { class: 'pcover' });
    P.box = el('div', { class: 'player' }, [P.cover,
      el('div', { class: 'pmain' }, [P.title, P.from, el('div', { class: 'ptime' }, [el('div', { class: 'pbar', 'aria-hidden': 'true' }, [P.fill]), P.time]), el('div', { class: 'pacts' }, [P.play, P.next])]),
      el('div', { class: 'pset' }, [el('span', { class: 'meta', text: 'Plays' }), P.source,
        el('div', { class: 'slider' }, [el('div', { class: 'lab' }, [el('span', { text: 'Volume on stream' }), P.volText]), P.vol]), P.pc, P.shuffle])]);
    const pickSource = src => {
      ui.musicSource = src;
      if (!(ui.last.music || {}).on) { ui.paintPlayer(); return; }
      if (src === 'mine') playMine(); else patchMusic({ on: false }).then(() => patchMusic({ on: true }));
    };
    const tickPlayer = () => {
      const m = ui.last.music || {}, len = m.song_length_s || 0;
      const at = m.song_started_ms ? Math.max(0, (Date.now() - m.song_started_ms) / 1000) : 0;
      P.fill.style.transform = 'scaleX(' + (len ? Math.min(1, at / len) : 0) + ')';
      P.time.textContent = m.song_started_ms ? clock(len ? Math.min(at, len) : at) + (len ? ' / ' + clock(len) : '') : '';
    };
    ui.paintPlayer = () => {
      const m = ui.last.music || {};
      if (m.on) ui.musicSource = mine(m) ? 'mine' : 'break';
      const what = ui.musicSource === 'mine' ? 'My songs' : 'Break music';
      P.title.textContent = m.on ? (m.now || 'Starting') : 'Music is off';
      P.from.textContent = m.on ? what : 'Play starts ' + what.toLowerCase();
      P.play.textContent = m.on ? 'Stop' : 'Play';
      P.next.disabled = !m.on;
      syncChoices(P.source, [['mine', 'My songs'], ['break', 'Break music']], ui.musicSource, pickSource);
      setDot(P.shuffle, m.shuffle); setDot(P.pc, m.pc);
      if (document.activeElement !== P.vol && typeof m.stream_db === 'number') P.vol.value = m.stream_db;
      P.volText.textContent = dbText(Number(P.vol.value));
      ui.libBody.querySelectorAll('.songrow').forEach(r => r.classList.toggle('on', !!m.on && ui.musicSource === 'mine' && r.dataset.name === m.now));
      tickPlayer();
    };
    const playerTimer = setInterval(() => { if (ui && ui.libArea === 'Music') tickPlayer(); }, 1000);
    ac.signal.addEventListener('abort', () => clearInterval(playerTimer));
    const songList = files => {
      const groups = [...new Set(files.map(f => f.group))].sort(generalFirst);
      return groups.map(g => el('div', { class: 'songs' }, [groups.length > 1 ? el('h4', { text: g || GENERAL }) : null,
        ...files.filter(f => f.group === g).map(f => el('button', { class: 'songrow', type: 'button', 'data-name': f.name, title: 'Play on the stream', onclick: () => playSong(f) }, [el('span', { text: f.name })]))]));
    };
    const areaView = a => {
      const sorting = ui.sorting && ui.sorting.key === a.key;
      const bar = el('div', { class: 'libbar' }, [btn('← All areas', 'tbtn libback', () => { ui.sorting = null; openArea(null); }), el('h3', { text: sorting ? 'Sorting ' + a.name : a.name }),
        el('span', { class: 'meta', text: plural(a.files.length, a.unit) }),
        a.kind === 'voice' && a.files.length && !sorting ? btn(a.key === RANDOM ? 'Sort them' : 'Sort lines', a.key === RANDOM ? 'btn primary' : 'tbtn', () => sortStart(a.key)) : null]);
      if (sorting) return sortView(a, bar);
      if (a.key === RANDOM && !a.files.length) return [bar, el('p', { class: 'meta', text: 'Nothing to sort. Lines you are not sure about can go here: pick Random under Keep in.' })];
      if (a.kind === 'music') { P.cover.replaceChildren(cover('Music')); return [bar, P.box, ...(a.files.length ? songList(a.files) : [el('p', { class: 'meta', text: LIB_EMPTY.music })])]; }
      if (!a.files.length) return [bar, el('p', { class: 'meta', text: LIB_EMPTY[a.kind] })];
      return a.kind === 'sfx' ? [bar, ...soundPads(a.files)] : [bar, el('div', { class: 'lines' }, a.files.map(lineCard))];
    };
    const paintLibrary = () => {
      const lib = ui.lib, areas = areasOf(lib);
      ui.libDir.textContent = lib.dir.replace(/^\/home\/[^/]+/, '~');
      const a = areas.find(x => x.key === ui.libArea);
      if (!a) ui.libArea = null;
      if (ui.sorting && (!a || ui.sorting.key !== a.key)) ui.sorting = null;
      stopSfx.hidden = !a || a.kind !== 'sfx';
      ui.libBody.replaceChildren(...(a ? areaView(a) : [el('div', { class: 'libtiles' }, areas.map(tile))]));
      if (a && a.kind === 'music') ui.paintPlayer();
      const folders = lib.folders.join('\n');
      if (ui.keepIn.dataset.key !== folders) {
        const was = ui.keepIn.value;
        ui.keepIn.dataset.key = folders;
        ui.keepIn.replaceChildren(...lib.folders.map(f => el('option', { value: f, text: f })));
        ui.keepIn.value = lib.folders.includes(was) ? was : lib.folders[0];
        if (!was) keepInSetup();
      }
    };
    // a song dragged into the folder shows up at the next look; the list is painted again only when it changed
    ui.loadLibrary = async () => {
      if (document.hidden) return;
      try {
        const lib = await call('GET', '/api/live/library');
        const sig = JSON.stringify(lib);
        if (!ui || sig === ui.libSig) return;
        ui.libSig = sig; ui.lib = lib; paintLibrary();
      } catch (e) { /* the next look tries again */ }
    };
    const libTimer = setInterval(ui.loadLibrary, 3000);
    ac.signal.addEventListener('abort', () => clearInterval(libTimer));
    ui.loadLibrary();
    // their ElevenLabs voice clone next to the local one (a Pro line costs ElevenLabs credits)
    ui.voice = 'local';
    ui.voiceBox = choiceBox('Voice');
    ui.voiceOpts = [['local', 'My voice (local)']];
    const pickVoice = v => { ui.voice = v; syncChoices(ui.voiceBox, ui.voiceOpts, v, pickVoice); };
    pickVoice('local');
    call('GET', '/api/live/speech/voices').then(vs => {
      ui.voiceOpts = [['local', 'My voice (local)']].concat(vs.map(v => [v.id, v.name + ' · ElevenLabs']));
      pickVoice(ui.voice);
    }, () => {});
    ui.sayBtn.title = 'Your own voice, made on this PC; plays on the stream with your mic muted meanwhile';

    room.append(
      el('div', { class: 'lbar' }, [ui.onair, el('span', { class: 'spacer' }), el('div', { class: 'lacts' }, [ui.micBig, ui.ban.ai, ui.ban.break, ui.record, ui.golive, ui.sure, ui.start, pop])]),
      // the stream like a high-end monitor with ambient light, the chat in its own space beside it
      el('div', { class: 'lstage' }, [
        el('section', { class: 'mon-wrap', 'aria-labelledby': 'h-stream' }, [
          el('h2', { id: 'h-stream', class: 'sr', text: 'Stream' }),
          el('div', { class: 'monitor' }, [
            el('div', { class: 'ambient', 'aria-hidden': 'true' }, [ui.amb]),
            el('div', { class: 'bezel' }, [
              el('div', { class: 'board', 'aria-label': 'What the stream shows' }, [ui.shot, ui.boardScene, ui.frames, ui.pieceBoxes, ui.cards, ui.boardClosed]),
              el('div', { class: 'chin' }, [ui.onAirTag, ui.led])
            ])
          ]),
          ui.health, ui.sceneBar, ui.layoutBar, ui.winBox
        ]),
        el('section', { class: 'chatbox glass', 'aria-labelledby': 'h-chat' }, [
          el('div', { class: 'head' }, [ui.chatHead = el('h2', { id: 'h-chat', text: 'Chat' }), ui.chatWho]),
          el('div', { class: 'chatbody' }, [ui.chatEmpty, ui.chat]),
          // The user writes back in their chat: Enter sends; the line comes back through the chat like everyone's
          ui.chatForm = el('form', { class: 'chatsay', onsubmit: e => { e.preventDefault(); ui.sayChat(); } }, [
            ui.chatIn = el('input', { type: 'text', maxlength: '500', placeholder: 'Write in chat', 'aria-label': 'Write in chat', autocomplete: 'off' }),
            ui.chatGo = el('button', { type: 'submit', class: 'btn primary', text: 'Send' })
          ])
        ])
      ]),
      el('section', { class: 'sec setupsec', 'aria-labelledby': 'h-setups' }, [
        el('div', { class: 'head' }, [el('h2', { id: 'h-setups', text: 'Stream setups' }), addOpen]),
        ui.addBox,
        el('div', { class: 'setupgrid' }, [
          ui.setupList,
          el('div', { class: 'setupedit' }, [
            field('setup-name', 'Name', ui.setupName),
            field('setup-title', 'Title on Twitch', ui.twitchTitle, ui.titleCount),
            field('setup-tags', 'Tags', ui.twitchTags, ui.tagsCount),
            el('div', { class: 'between' }, [twitchSync, twitchSave, twitchReset])
          ])
        ])
      ]),
      el('section', { class: 'sec', 'aria-labelledby': 'h-speech' }, [
        el('div', { class: 'head' }, [el('h2', { id: 'h-speech', text: 'Speech' }), ui.langBox]),
        el('label', { class: 'sr', for: 'speech-text', text: 'What should it say?' }),
        ui.voiceBox,
        ui.speechText,
        el('div', { class: 'acts' }, [ui.sayBtn, ui.sayStop, ui.dictBtn, btn('Write it', 'tbtn', () => speechAsk('write')), btn('Improve it', 'tbtn', () => speechAsk('improve')), ui.speechBack, ui.speechCost,
          el('span', { class: 'keepin' }, [el('label', { class: 'meta', for: 'keep-in', text: 'Keep in' }), ui.keepIn])]),
        ui.sayLine, ui.sayAudio
      ]),
      ui.libSec = el('section', { class: 'sec', 'aria-labelledby': 'h-library' }, [
        el('div', { class: 'head' }, [el('h2', { id: 'h-library', text: 'Library' }),
          el('span', { class: 'libacts' }, [stopSfx, ui.libDir, btn('Open folder', 'tbtn', () => act('/api/live/library/open'))])]),
        ui.libBody
      ]),
      el('details', { class: 'fold voicefold' }, [
        el('summary', { text: 'Voice settings: mic, effects, voice sound, noise filter, mic check, calls' }),
        el('div', { class: 'vbody' }, [ui.voiceOn, ui.voiceOff])
      ]),
      el('details', { class: 'fold' }, [
        el('summary', { text: 'Setup: Twitch, stream to, stream key, OBS, AI and BREAK words' }),
        el('div', { class: 'body' }, [
          el('div', { id: 'twitch-card' }, [
            el('h4', { text: 'Twitch' }),
            ui.twitchState, ui.twitchToken,
            el('div', { class: 'between' }, [twitchConnect, twitchDisconnect])
          ]),
          el('div', {}, [
            el('h4', { text: 'Stream to' }),
            ui.profiles, ui.profilesNote,
            el('h4', { class: 'later', text: 'Stream key' }),
            ui.keyState, key, ui.keySave
          ]),
          el('div', {}, [
            el('h4', { text: 'OBS' }),
            el('div', { class: 'choices' }, [btn('Start OBS', '', start), btn('OBS window', '', () => act('/api/live/obs', { action: 'window' })), ui.close]),
            el('div', { class: 'meta', text: 'Close is refused while live.' }),
            el('h4', { class: 'later', text: 'AI and BREAK words' }),
            el('label', { class: 'meta', for: 'ban-ai', text: 'AI card' }), ui.banWords.ai, btn('Save', 'tbtn', () => saveWords('ai')),
            el('label', { class: 'meta', for: 'ban-break', text: 'Break card' }), ui.banWords.break, btn('Save', 'tbtn', () => saveWords('break'))
          ])
        ])
      ])
    );
    show(ui.last);
    loadTwitch();
    // the chat exactly as tall as the monitor frame beside it (the controls under the monitor made it long)
    const bezel = room.querySelector('.bezel'), chatBox = room.querySelector('.chatbox');
    if (bezel && chatBox && window.ResizeObserver) new ResizeObserver(() => { chatBox.style.height = bezel.offsetHeight + 'px'; }).observe(bezel);
    ui.loadBanners();
    ui.sayChat = sayChatNow;
    es = new EventSource('/api/live/events');
    es.addEventListener('hello', e => { if (seenBuild && seenBuild !== e.data) location.reload(); seenBuild = e.data; });
    es.addEventListener('status', e => { if (ui) show(JSON.parse(e.data)); });
    es.addEventListener('chat', e => { if (ui) addChat([JSON.parse(e.data)]); });
    call('GET', '/api/live/chat').then(c => { if (ui && c.length) addChat(c); }, () => {});
    es.addEventListener('levels', e => {
      if (!ui) return;
      const lv = JSON.parse(e.data);
      const now = Date.now();
      for (const n in ui.meters) {
        const m = ui.meters[n], db = lv[n] === undefined ? -100 : lv[n];
        m.cover.style.left = mpos(db) + '%';
        if (db >= m.peak || now - m.at > 2000) { m.peak = db; m.at = now; }
        m.hold.hidden = m.peak <= -60; m.hold.style.left = mpos(m.peak) + '%';
        if (db > -1) m.clipAt = now;
        m.val.classList.toggle('clip', now - m.clipAt < 2000);
        m.val.textContent = db <= -60 ? '−∞' : db.toFixed(1);
      }
    });
    // the first message comes by itself; this call shows a plain sentence when the room is off
    call('GET', '/api/live/status').then(s => { if (ui) show(s); }, err => { if (es) { es.close(); es = null; } if (room) room.replaceChildren(el('p', { class: 'meta', text: err.message })); });
  }

  function close() {
    if (es) { es.close(); es = null; }
    if (ui) ui.ac.abort();
    ui = null; room = null;
  }

  window.LiveRoom = { open, close };
})();
