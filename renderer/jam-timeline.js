/* global state, send, el, $, colorOf, urlFor, roomId, amAdmin, ask, setIcon, desktop, phoneLayout, openDrawer, myName, rtc, takePlace, ownerKey, applyMicState */
// ---------- the jam room's timeline (state in jam.js): the song view, track rows, clips, waveforms, dragging, the ruler, zoom

// ---------- drawing
function renderSong() {
  const s = jam.song;
  if (!s) return;
  const ro = !canEdit();
  for (const [id, v] of [['jam-name', s.name], ['jam-bpm', s.bpm], ['jam-beats', s.beats]]) if (document.activeElement !== $(id)) $(id).value = v;
  for (const id of ['jam-name', 'jam-bpm', 'jam-beats']) $(id).readOnly = ro;
  $('jam-add-track').disabled = $('jam-import').disabled = ro;
  $('jam-delete').hidden = !mine(s);
  $('jam-delete').disabled = ro;
  paintLock();
  const box = $('jam-tracks');
  const head = phoneLayout.matches ? 0 : HEAD_W;
  const len = Math.max(30 * RATE, songEnd() + 2 * bar(), ((box.clientWidth - head) / jam.pps) * RATE);
  box.style.setProperty('--lane', `${Math.ceil(px(len))}px`);
  box.style.setProperty('--beat', `${px(beat())}px`);
  box.style.setProperty('--bar', `${px(bar())}px`);
  box.style.setProperty('--view', `${box.clientWidth}px`);
  const every = [1, 2, 4, 8, 16].find((n) => n * px(bar()) >= 36) ?? 32; // bar numbers that fit
  const band = $('jam-loop-band');
  $('jam-ruler').replaceChildren(band, ...Array.from({ length: Math.ceil(len / bar() / every) }, (_, i) => {
    const sp = el('span', { textContent: String(i * every + 1) });
    sp.style.left = `${px(i * every * bar())}px`;
    return sp;
  }));
  paintLoop();
  const rows = s.tracks.map((t, i) => {
    const key = JSON.stringify([t, i, jam.pps, s.bpm, s.beats, jam.solo.has(t.id), jam.armed === t.id, ro, mine(t), t.clips.map(mine)]);
    const had = jam.rows.get(t.id);
    if (had && (had.key === key || had.row.contains(document.activeElement) && document.activeElement.matches('input'))) return had.row; // keep a row being typed in
    const row = trackRow(t, i, ro);
    jam.rows.set(t.id, { key, row });
    return row;
  });
  for (const id of jam.rows.keys()) if (!s.tracks.some((t) => t.id === id)) jam.rows.delete(id);
  if (!rows.length) rows.push(el('p', { className: 'jam-empty', textContent: desktop ? 'No tracks yet: import a file, add a track, or press Record.' : 'Nothing recorded yet.' }));
  if (rows.some((r, i) => $('jam-rows').children[i] !== r) || $('jam-rows').children.length !== rows.length) {
    // a rebuilt row keeps the keyboard where it was: the same clip (data-f), else the control with the same name
    const a = document.activeElement, focus = a?.dataset.f ?? a?.getAttribute('aria-label');
    $('jam-rows').replaceChildren(...rows);
    if (focus && !$('jam-rows').contains(document.activeElement)) [...$('jam-rows').querySelectorAll('[data-f], [aria-label]')].find((x) => (x.dataset.f ?? x.getAttribute('aria-label')) === focus)?.focus();
  }
  paintHead();
  paintMove();
}
function paintLock() {
  const l = lockOf(), song = l && jam.list.find((x) => x.id === l.rec);
  const where = l && l.rec !== jam.openId ? ` in “${song?.name ?? 'another song'}”` : '';
  $('jam-lock').textContent = !l ? '' : l.id === state.me ? `You are recording${state.muted ? ': muted in voice while recording' : ''}. Nothing can change until you stop.`
    : `${l.name} is recording${where}. Nothing can change until they stop; you'll hear the take when it lands.`;
  $('jam-dialog').classList.toggle('locked', !!l);
  if (!l && /is recording: wait/.test($('jam-status').textContent)) jamStatus(''); // a refusal from while it was locked
}
const pct = (g) => `${Math.round(g * 100)}%`;
const panText = (p) => (Math.abs(p) < 0.01 ? 'Centre' : `${Math.round(Math.abs(p) * 100)}% ${p < 0 ? 'left' : 'right'}`);
function toggle(cls, text, title, label, pressed, onclick, disabled) {
  const b = el('button', { type: 'button', className: `jam-tog ${cls}`, textContent: text, title, disabled });
  b.setAttribute('aria-pressed', !!pressed);
  b.setAttribute('aria-label', label);
  b.onclick = onclick;
  return b;
}
function trackRow(t, i, ro) {
  const color = colorOf(t.by), name = t.name;
  const label = el('input', { className: 'jam-label', value: name, maxLength: 40, readOnly: ro, autocomplete: 'off' });
  label.setAttribute('aria-label', `Name of track ${i + 1}`);
  label.onchange = () => editTrack(t, { name: label.value });
  const who = el('span', { className: 'jam-who', textContent: t.by });
  const range = (cls, min, max, value, aria, text, live, done) => {
    const r = el('input', { type: 'range', className: cls, min, max, step: 1, value, disabled: ro });
    r.setAttribute('aria-label', aria);
    r.setAttribute('aria-valuetext', text(Number(value)));
    r.oninput = () => { r.setAttribute('aria-valuetext', text(Number(r.value))); live(Number(r.value)); };
    r.onchange = () => done(Number(r.value));
    return r;
  };
  const vol = range('jam-vol', 0, 200, Math.round(t.gain * 100), `Volume of ${name}`, (v) => pct(v / 100), (v) => { t.gain = v / 100; applyMix(); }, (v) => editTrack(t, { gain: v / 100 }));
  const pan = range('jam-pan', -100, 100, Math.round(t.pan * 100), `Pan of ${name}`, (v) => panText(v / 100), (v) => { t.pan = v / 100; applyMix(); }, (v) => editTrack(t, { pan: v / 100 }));
  vol.title = 'Volume (for everyone)';
  pan.title = 'Pan (for everyone)';
  const ctl = el('div', { className: 'jam-ctl' },
    toggle('st', t.stereo ? 'ST' : 'MO', 'Stereo or mono (for everyone)', `Mono ${name}`, !t.stereo, () => editTrack(t, { stereo: !t.stereo }), ro),
    toggle('m', 'M', 'Mute (for everyone)', `Mute ${name}`, t.mute, () => editTrack(t, { mute: !t.mute }), ro),
    toggle('s', 'S', 'Solo (only for you)', `Solo ${name}`, jam.solo.has(t.id), () => { jam.solo.has(t.id) ? jam.solo.delete(t.id) : jam.solo.add(t.id); applyMix(); renderSong(); }));
  if (desktop) ctl.append(toggle('r', 'R', 'Record your next take onto this track (else a new track)', `Record onto ${name}`, jam.armed === t.id, () => { jam.armed = jam.armed === t.id ? null : t.id; renderSong(); paintHow(); }, ro));
  if (desktop && t.clips.every(mine)) {
    const del = el('button', { type: 'button', className: 'jam-del', textContent: '×', title: 'Delete this track', disabled: ro });
    del.setAttribute('aria-label', `Delete ${name}`);
    del.onclick = () => ask(`Delete “${name}”${t.clips.length ? ' and its takes' : ''} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id }));
    ctl.append(del);
  }
  const cell = el('div', { className: 'jam-head-cell' }, el('div', { className: 'jam-title' }, label, who), el('div', { className: 'jam-faders' }, vol, pan), ctl);
  const lane = el('div', { className: 'jam-lane' });
  lane.onpointerdown = (e) => e.target === lane && seekAt(e, lane);
  for (const c of t.clips) lane.append(clipBox(t, c, color, ro, lane));
  const row = el('div', { className: `jam-row${t.mute ? ' muted' : ''}` }, cell, lane);
  row.dataset.id = t.id;
  row.style.setProperty('--c', color);
  return row;
}
// A clip: a slider (its place, by bar) holding the waveform; beside it, not inside, a loop take's pass buttons and the
// tools (× and ⋯, shown on hover or focus). The wrapper moves as one.
function clipBox(t, c, color, ro, lane) {
  const w = el('div', { className: 'jam-clipw' });
  w.style.width = `${Math.max(2, px(c.length))}px`;
  const box = el('div', { className: 'jam-clip', tabIndex: 0, title: `Take by ${c.by}${ro ? '' : ': drag to move (snaps to beats; Alt or Shift: free)'}` });
  box.setAttribute('role', 'slider');
  box.dataset.f = `clip-${c.id}`;
  box.setAttribute('aria-label', `Take by ${c.by}, ${(c.length / RATE).toFixed(1)} s${c.lanes ? `, pass ${c.lane + 1} of ${c.lanes.length}` : ''}`);
  box.setAttribute('aria-valuemin', 1);
  box.setAttribute('aria-valuemax', Math.ceil((RATE * 3600) / bar()));
  if (ro) box.setAttribute('aria-readonly', 'true');
  else box.setAttribute('aria-description', `Left and right arrows move it a beat (Shift: a bar, Alt: 10 ms)${mine(c) ? '; Delete deletes it' : ''}; the menu key for more.`);
  const place = () => {
    w.style.left = `${px(c.start)}px`;
    box.setAttribute('aria-valuenow', barOf(c.start));
    box.setAttribute('aria-valuetext', `bar ${barOf(c.start)}`);
  };
  place();
  const canvas = el('canvas');
  box.append(canvas);
  w.append(box);
  if (c.lanes) { // a loop take: one button per pass, the playing one lit; pick another (for everyone)
    const lanes = el('div', { className: 'jam-lanes', role: 'group' });
    lanes.setAttribute('aria-label', `Passes of the take at bar ${barOf(c.start)}`);
    c.lanes.forEach((_, k) => {
      const b = toggle('lane', String(k + 1), `Pass ${k + 1}`, `Pass ${k + 1} of the take at bar ${barOf(c.start)}`, k === c.lane,
        () => { if (k !== c.lane) send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, lane: k }); }, ro);
      b.dataset.f = `pass-${c.id}-${k}`;
      lanes.append(b);
    });
    w.append(lanes);
    w.classList.add('has-lanes');
  }
  drawWave(canvas, c, color);
  loadWave(w, box, canvas, c, color);
  if (ro) { box.onpointerdown = (e) => seekAt(e, lane); return w; }
  const del = () => ask(`Delete this take by ${c.by} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t.id, clip: c.id }));
  const items = () => [['Move to the playhead', () => moveClip(t, c, Math.max(0, Math.round(nowPos())))], ...(mine(c) ? [['Delete take', del]] : [])];
  const tools = el('div', { className: 'jam-clip-tools' });
  if (mine(c)) {
    const x = el('button', { type: 'button', className: 'jam-tool', textContent: '×', title: 'Delete this take', onclick: del });
    x.setAttribute('aria-label', `Delete the take by ${c.by} at bar ${barOf(c.start)}`);
    tools.append(x);
  }
  const more = el('button', { type: 'button', className: 'jam-tool', textContent: '⋯', title: 'More' });
  more.setAttribute('aria-label', `More for the take by ${c.by} at bar ${barOf(c.start)}`);
  more.setAttribute('aria-haspopup', 'menu');
  more.onclick = () => openMenu(more, items());
  tools.append(more);
  w.append(tools);
  draggable(box, w, t, c, lane);
  box.oncontextmenu = (e) => { e.preventDefault(); openMenu(box, items()); };
  const arrow = (e) => e.key === 'ArrowLeft' || e.key === 'ArrowRight';
  box.onkeydown = (e) => {
    if (arrow(e)) { // moves here at once; sent once the keys rest
      e.preventDefault();
      if (jam.nudge?.c !== c) { commitNudge(); jam.nudge = { c, t, from: c.start }; }
      const step = e.shiftKey ? bar() : e.altKey ? RATE / 100 : beat();
      c.start = Math.max(0, Math.round(c.start + (e.key === 'ArrowLeft' ? -step : step)));
      place();
      clearTimeout(jam.nudge.timer);
      jam.nudge.timer = setTimeout(commitNudge, 300);
    } else if ((e.key === 'Delete' || e.key === 'Backspace') && mine(c)) {
      e.preventDefault();
      del();
    } else if (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) {
      e.preventDefault();
      openMenu(box, items());
    }
  };
  box.onkeyup = (e) => arrow(e) && commitNudge();
  return w;
}
function commitNudge() {
  const n = jam.nudge;
  if (!n) return;
  clearTimeout(n.timer);
  jam.nudge = null;
  if (n.c.start !== n.from) send({ t: 'jam', do: 'clip', song: jam.song.id, track: n.t.id, clip: n.c.id, start: n.c.start });
}
// a small menu (a popover) under its button: [[text, action]]
const menu = el('div', { className: 'jam-menu', role: 'menu' });
menu.popover = 'auto';
$('jam-dialog').append(menu);
function openMenu(anchor, items) {
  menu.replaceChildren(...items.map(([text, act]) => {
    const b = el('button', { type: 'button', role: 'menuitem', textContent: text });
    b.onclick = () => { menu.hidePopover(); anchor.focus(); act(); };
    return b;
  }));
  menu.showPopover();
  const at = anchor.getBoundingClientRect();
  menu.style.left = `${Math.min(at.left, innerWidth - menu.offsetWidth - 8)}px`;
  menu.style.top = `${at.bottom + 4}px`;
  menu.querySelector('button')?.focus();
}
menu.onkeydown = (e) => { // up and down through the items
  const all = [...menu.querySelectorAll('button')], i = all.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); all[(i + (e.key === 'ArrowDown' ? 1 : all.length - 1)) % all.length]?.focus(); }
};
// The waveform of the clip's part of its file: the loudest sample per pixel column, mirrored around the middle
function drawWave(canvas, c, color) {
  const w = Math.max(2, px(c.length)), h = 52, dpr = devicePixelRatio || 1;
  canvas.width = Math.min(4096, Math.round(w * dpr)); // past that it's stretched (a long take, zoomed in): canvases have a memory cap
  canvas.height = h * dpr;
  canvas.style.width = `${w}px`;
  const peaks = jam.peaks.get(c.blob);
  if (!peaks) return;
  const g = canvas.getContext('2d');
  g.fillStyle = color;
  const from = c.in / 240, per = c.length / 240 / canvas.width, mid = canvas.height / 2; // a peak per 240 samples (5 ms)
  for (let x = 0; x < canvas.width; x++) {
    let a = 0;
    for (let i = Math.floor(from + x * per), end = Math.max(i + 1, Math.floor(from + (x + 1) * per)); i < end && i < peaks.length; i++) a = Math.max(a, peaks[i]);
    const y = Math.max(dpr / 2, Math.min(1, a) * mid * 0.95);
    g.fillRect(x, mid - y, 1, 2 * y);
  }
}
// The clip's waveform. A take that won't download or decode says why on the clip itself (the status line gets
// overwritten), with Retry: it drops the failed download, the cached file and the buffer, and loads it again.
function loadWave(w, box, canvas, c, color) {
  if (jam.peaks.has(c.blob)) return;
  bufferOf(c).then(() => drawWave(canvas, c, color)).catch((e) => {
    const label = box.getAttribute('aria-label'), why = `Couldn't load: ${e.message}`;
    const msg = el('span', { className: 'jam-clip-err', textContent: why });
    const retry = el('button', { type: 'button', className: 'jam-retry', textContent: 'Retry' });
    retry.setAttribute('aria-label', `Retry loading the take by ${c.by} at bar ${barOf(c.start)}`);
    retry.onclick = async () => {
      msg.remove();
      retry.remove();
      box.setAttribute('aria-label', label);
      box.focus();
      jam.downloads.delete(c.blob); // a download that worked but won't decode (a failed one is dropped already)
      if (desktop) await jamFile('forget', { clips: [{ blob: c.blob, ext: c.ext }] }).catch(() => {}); // maybe a broken file
      loadWave(w, box, canvas, c, color);
      if (engHas()) cacheAll().then(() => eng(engineSync)).catch(engError); // pf-host skipped it: load the song again
    };
    box.setAttribute('aria-label', `${label}. ${why}`);
    box.append(msg);
    w.append(retry);
  });
}
function seekAt(e, lane) {
  if (jam.rec) return;
  seek(Math.max(0, Math.round(((e.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE)));
}
$('jam-ruler').onpointerdown = (e) => seekAt(e, $('jam-ruler'));
// Drag a clip sideways: its start for everyone. Snapping moves it by whole beats, so a take keeps its own timing.
function draggable(box, w, t, c, lane) {
  box.onpointerdown = (e) => {
    if (e.button !== 0) return;
    try { box.setPointerCapture(e.pointerId); } catch {}
    const x0 = e.clientX;
    let moved = false, start = c.start;
    box.onpointermove = (ev) => {
      if (!moved && Math.abs(ev.clientX - x0) < 3) return;
      moved = true;
      const dx = ((ev.clientX - x0) / jam.pps) * RATE;
      const free = !jam.snap || ev.altKey || ev.shiftKey;
      start = Math.max(0, Math.round(c.start + (free ? dx : Math.round(dx / beat()) * beat())));
      w.style.left = `${px(start)}px`;
    };
    box.onpointerup = box.onpointercancel = () => {
      box.onpointermove = box.onpointerup = box.onpointercancel = null;
      if (!moved) return seekAt(e, lane);
      moveClip(t, c, start);
    };
  };
}

const zoom = (f) => { jam.pps = Math.min(200, Math.max(8, jam.pps * f)); jam.rows.clear(); renderSong(); };
$('jam-zoom-in').onclick = () => zoom(1.5);
$('jam-zoom-out').onclick = () => zoom(1 / 1.5);
addEventListener('resize', () => $('jam-dialog').open && renderSong());
