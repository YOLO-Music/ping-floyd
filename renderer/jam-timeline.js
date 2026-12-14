/* global state, send, el, $, colorOf, urlFor, roomId, amAdmin, ask, setIcon, desktop, phoneLayout, openDrawer, myName, rtc, takePlace, ownerKey, applyMicState */
// ---------- the jam room's timeline (state in jam.js): the song view, track headers, regions (clips), waveforms, dragging,
// selection, the ruler and its cycle brace, zoom and scrolling

// Track colors: a track's own `color` (0–11) when it has one, else its maker's name color
const JAM_COLORS = ['#ff7b7b', '#ff9f43', '#f5c542', '#a3e635', '#4ade80', '#2dd4bf', '#38bdf8', '#7fa7ff', '#b69bff', '#d68cff', '#ff7eb6', '#c7ccd4'];
const trackColor = (t) => JAM_COLORS[t.color] ?? colorOf(t.by);
const rgbOf = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const lumOf = (hex) => rgbOf(hex).map((v) => v / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
const inkOn = (hex) => (1.05 / (lumOf(hex) + 0.05) >= (lumOf(hex) + 0.05) / 0.0563 ? '#fff' : '#111214'); // text on a color: whichever contrasts more
const darker = (hex, t) => `rgb(${rgbOf(hex).map((v) => Math.round(v * (1 - t))).join()})`; // the waveform: the region's hue, darker
const headW = () => (phoneLayout.matches ? 0 : HEAD_W); // phones: each head sits above its lane

// ---------- drawing
function renderSong() {
  const s = jam.song;
  if (!s) return;
  const ro = !canEdit(), focused = jview().document.activeElement;
  for (const [id, v] of [['jam-name', s.name], ['jam-bpm', s.bpm], ['jam-beats', s.beats]]) if (focused !== $(id)) $(id).value = v;
  for (const id of ['jam-name', 'jam-bpm', 'jam-beats']) $(id).readOnly = ro;
  $('jam-add-track').disabled = $('jam-import').disabled = ro;
  $('jam-delete').hidden = !mine(s);
  $('jam-delete').disabled = ro;
  paintLock();
  layout();
  paintLoop();
  const rows = s.tracks.map((t, i) => {
    const key = JSON.stringify([t, i, s.bpm, s.beats, jam.solo.has(t.id), jam.armed === t.id, ro, mine(t), t.clips.map(mine)]);
    const had = jam.rows.get(t.id);
    if (had && (had.key === key || had.row.contains(focused) && focused.matches('input'))) return had.row; // keep a row being typed in
    const row = trackRow(t, i, ro);
    jam.rows.set(t.id, { key, row });
    return row;
  });
  for (const id of jam.rows.keys()) if (!s.tracks.some((t) => t.id === id)) jam.rows.delete(id);
  if (!rows.length) rows.push(jam.emptyCard ??= emptyCard());
  if (rows.some((r, i) => $('jam-rows').children[i] !== r) || $('jam-rows').children.length !== rows.length) {
    // a rebuilt row keeps the keyboard where it was: the same clip (data-f), else the control with the same name
    const focus = focused?.dataset?.f ?? focused?.getAttribute?.('aria-label');
    $('jam-rows').replaceChildren(...rows);
    if (jam.emptyCard?.contains(focused) && rows[0] !== jam.emptyCard) $('jam-rows').querySelector('.jam-label')?.focus(); // the card's + Track or Import: on to the new track
    else if (focus && !$('jam-rows').contains(jview().document.activeElement)) [...$('jam-rows').querySelectorAll('[data-f], [aria-label]')].find((x) => (x.dataset.f ?? x.getAttribute('aria-label')) === focus)?.focus();
    waveSeen.disconnect(); // only the regions on the page now
    $('jam-rows').querySelectorAll('.jam-clip').forEach((b) => waveSeen.observe(b));
  }
  paintSel();
  paintView();
  paintHead();
  paintMove();
}
// The lanes' length, the zoom and the grid, as CSS variables: regions sit at calc(--x × --pps), so zooming moves no node
function layout() {
  const box = $('jam-tracks'), view = box.clientWidth - headW();
  const len = Math.max(30 * RATE, songEnd() + 2 * bar(), loopRange().end + bar(), (view / jam.pps) * RATE);
  box.style.setProperty('--pps', jam.pps);
  box.style.setProperty('--lane', `${Math.ceil(px(len))}px`);
  box.style.setProperty('--bar', `${px(bar())}px`);
  box.style.setProperty('--beat', `${px(beat()) >= 6 ? px(beat()) : px(bar())}px`); // beat lines only where they don't blur
  box.style.setProperty('--view', `${box.clientWidth}px`);
}
const paintView = () => { paintRuler(); paintWaves(); };
// The ruler: one canvas as wide as the view (sticky over the lanes), redrawn on scroll, zoom and tempo: bar lines, numbers
// where they fit, beat ticks. The cycle brace is a node over it.
function paintRuler() {
  const box = $('jam-tracks'), cv = $('jam-ruler-canvas'), dpr = jview().devicePixelRatio || 1;
  const w = Math.max(1, box.clientWidth - headW()), h = cv.offsetHeight || 36;
  cv.style.left = `${headW()}px`;
  cv.style.width = `${w}px`;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) Object.assign(cv, { width: Math.round(w * dpr), height: Math.round(h * dpr) });
  const g = cv.getContext('2d'), x0 = box.scrollLeft, b = px(bar()), bt = px(beat()), beats = jam.song?.beats ?? 4;
  const every = [1, 2, 4, 8, 16, 32, 64].find((n) => n * b >= 44) ?? 128; // bar numbers that fit
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  g.font = '600 11px ui-monospace, "SF Mono", Consolas, monospace';
  for (let i = Math.max(0, Math.floor(x0 / b)); i * b < x0 + w; i++) {
    const x = Math.round(i * b - x0), big = i % every === 0;
    g.fillStyle = big ? 'rgba(255,255,255,.4)' : 'rgba(255,255,255,.18)';
    g.fillRect(x, big ? 17 : 25, 1, h);
    if (big) { g.fillStyle = '#b5bac1'; g.fillText(String(i + 1), x + 4, 29); }
    if (bt >= 8) for (let k = 1; k < beats; k++) { g.fillStyle = 'rgba(255,255,255,.14)'; g.fillRect(Math.round(i * b + k * bt - x0), h - 5, 1, 5); }
  }
}
function paintLock() {
  const l = lockOf(), song = l && jam.list.find((x) => x.id === l.rec);
  const where = l && l.rec !== jam.openId ? ` in “${song?.name ?? 'another song'}”` : '';
  $('jam-lock').textContent = !l ? '' : l.id === state.me ? `You are recording${state.muted ? ': muted in voice while recording' : ''}. Nothing can change until you stop.`
    : `${l.name} is recording${where}. Nothing can change until they stop; you'll hear the take when it lands.`;
  $('jam-dialog').classList.toggle('locked', !!l);
  if (!l && /is recording: wait/.test($('jam-status').textContent)) jamStatus(''); // a refusal from while it was locked
}
// An empty song: what to do first, in plain words
function emptyCard() {
  if (!desktop) return el('div', { className: 'jam-empty-card' }, el('p', { textContent: 'Nothing recorded yet. Record in the desktop app.' }));
  const b = (text, cls, act) => el('button', { type: 'button', className: cls, textContent: text, onclick: act });
  return el('div', { className: 'jam-empty-card' },
    el('h3', { textContent: 'An empty song' }),
    el('p', { textContent: 'Record a part with your Low latency input, or import a file to play along with.' }),
    el('div', { className: 'jam-empty-acts' },
      b('Record a part', 'jam-rec', () => ($('jam-rec').disabled ? jamStatus($('jam-rec-why').textContent || "Recording can't start right now.") : $('jam-rec').click())),
      b('Import a file', 'jam-pill', () => $('jam-import').click()),
      b('+ Track', 'jam-pill', () => $('jam-add-track').click())));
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
// A track's header: color chip, name (× on hover), M S R lamps and volume; who made it, or pan and mono on hover/focus
function trackRow(t, i, ro) {
  const color = trackColor(t), name = t.name;
  const label = el('input', { className: 'jam-label', value: name, maxLength: 40, readOnly: ro, autocomplete: 'off' });
  label.setAttribute('aria-label', `Name of track ${i + 1}`);
  label.onchange = () => editTrack(t, { name: label.value });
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
    toggle('m', 'M', 'Mute (for everyone)', `Mute ${name}`, t.mute, () => editTrack(t, { mute: !t.mute }), ro),
    toggle('s', 'S', 'Solo (only for you)', `Solo ${name}`, jam.solo.has(t.id), () => { jam.solo.has(t.id) ? jam.solo.delete(t.id) : jam.solo.add(t.id); applyMix(); renderSong(); }));
  if (desktop) ctl.append(toggle('r', 'R', 'Record your next take onto this track (else a new track)', `Record onto ${name}`, jam.armed === t.id, () => { jam.armed = jam.armed === t.id ? null : t.id; renderSong(); paintHow(); }, ro));
  const title = el('div', { className: 'jam-title' }, ro ? el('span', { className: 'jam-chip' }) : chipButton(t, name), label);
  if (desktop && t.clips.every(mine)) {
    const del = el('button', { type: 'button', className: 'jam-del', textContent: '×', title: 'Delete this track', disabled: ro });
    del.setAttribute('aria-label', `Delete ${name}`);
    del.onclick = () => ask(`Delete “${name}”${t.clips.length ? ' and its takes' : ''} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id }));
    title.append(del);
  }
  const more = el('div', { className: 'jam-more' }, pan,
    toggle('st', t.stereo ? 'ST' : 'MO', 'Stereo or mono (for everyone)', `Mono ${name}`, !t.stereo, () => editTrack(t, { stereo: !t.stereo }), ro));
  const cell = el('div', { className: 'jam-head-cell' }, title, ctl, vol, el('div', { className: 'jam-sub' }, el('span', { className: 'jam-who', textContent: t.by }), more));
  const lane = el('div', { className: 'jam-lane' });
  lane.onpointerdown = (e) => { if (e.target !== lane) return; jam.sel.clear(); paintSel(); seekAt(e, lane); }; // empty lane: deselect, move the playhead
  for (const c of t.clips) lane.append(clipBox(t, c, color, ro, lane));
  const row = el('div', { className: `jam-row${t.mute ? ' muted' : ''}` }, cell, lane);
  row.dataset.id = t.id;
  row.style.setProperty('--c', color);
  row.style.setProperty('--ink', inkOn(color));
  return row;
}
// The chip picks the track's color, for everyone: 12 swatches in the menu
const COLOR_NAMES = ['Red', 'Orange', 'Yellow', 'Lime', 'Green', 'Teal', 'Sky', 'Blue', 'Violet', 'Purple', 'Pink', 'Silver'];
function chipButton(t, name) {
  const b = el('button', { type: 'button', className: 'jam-chip', title: 'Track color (for everyone)' });
  b.setAttribute('aria-label', `Color of ${name}`);
  b.setAttribute('aria-haspopup', 'menu');
  b.onclick = () => openMenu(b, JAM_COLORS.map((hex, k) => [COLOR_NAMES[k], () => editTrack(t, { color: k }), hex, k === t.color]));
  return b;
}
// A region (a clip): a slider (its place, by bar) holding its name strip and waveform; beside it, not inside, a loop take's
// pass buttons and the tools (× and ⋯, shown on hover or focus). The wrapper moves as one, placed by CSS (--x, --w in s).
function clipBox(t, c, color, ro, lane) {
  const w = el('div', { className: 'jam-clipw' });
  w.style.setProperty('--w', c.length / RATE);
  const box = el('div', { className: 'jam-clip', tabIndex: 0, title: `Take by ${c.by}${ro ? '' : ': drag to move (snaps to beats; Alt or Shift: free)'}` });
  box.setAttribute('role', 'slider');
  box.dataset.f = `clip-${c.id}`;
  box.setAttribute('aria-label', `Take by ${c.by}, ${(c.length / RATE).toFixed(1)} s${c.lanes ? `, pass ${c.lane + 1} of ${c.lanes.length}` : ''}`);
  box.setAttribute('aria-valuemin', 1);
  box.setAttribute('aria-valuemax', Math.ceil((RATE * 3600) / bar()));
  if (ro) box.setAttribute('aria-readonly', 'true');
  else box.setAttribute('aria-description', `Left and right arrows move it a beat (Shift: a bar, Alt: 10 ms)${mine(c) ? '; Delete deletes it' : ''}; the menu key for more.`);
  const place = (start = c.start) => {
    w.style.setProperty('--x', start / RATE);
    box.setAttribute('aria-valuenow', barOf(start));
    box.setAttribute('aria-valuetext', `bar ${barOf(start)}`);
  };
  place();
  const canvas = el('canvas');
  box.append(el('span', { className: 'jam-clip-name', textContent: `${t.name}${c.lanes ? ` · pass ${c.lane + 1}/${c.lanes.length}` : ''}` }), canvas);
  box.wave = { c, canvas, color: darker(color, 0.62) };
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
  loadWave(w, box, c);
  draggable(box, w, t, c, ro, lane);
  if (ro) return w;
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
  box.oncontextmenu = (e) => { e.preventDefault(); openMenu(box, items()); };
  const arrow = (e) => (e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !e.ctrlKey && !e.metaKey; // Ctrl/⌘ + arrows zoom
  box.onkeydown = (e) => {
    if (arrow(e)) { // moves here at once; sent once the keys rest
      e.preventDefault();
      if (jam.nudge?.c !== c) { commitNudge(); jam.nudge = { c, t, from: c.start }; }
      const step = e.shiftKey ? bar() : e.altKey ? RATE / 100 : beat();
      c.start = Math.max(0, Math.round(c.start + (e.key === 'ArrowLeft' ? -step : step)));
      place();
      paintWave(box);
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
const moveClip = (t, c, start) => start !== c.start && send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, start });
function commitNudge() {
  const n = jam.nudge;
  if (!n) return;
  clearTimeout(n.timer);
  jam.nudge = null;
  if (n.c.start !== n.from) send({ t: 'jam', do: 'clip', song: jam.song.id, track: n.t.id, clip: n.c.id, start: n.c.start });
}
// Selection (yours only, not sent): a click selects a region, Shift, Ctrl or ⌘ adds or removes one; an empty lane or Escape clears it
function select(c, add) {
  if (!add) jam.sel.clear();
  if (add && jam.sel.has(c.id)) jam.sel.delete(c.id); else jam.sel.add(c.id);
  paintSel();
}
const paintSel = () => $('jam-rows').querySelectorAll('.jam-clip').forEach((b) => b.classList.toggle('sel', jam.sel.has(b.wave.c.id)));
// a small menu (a popover) under its button: [[text, action]]
const menu = el('div', { className: 'jam-menu', role: 'menu' });
menu.popover = 'auto';
$('jam-dialog').append(menu);
function openMenu(anchor, items) { // [text, action, swatch?, checked?]: swatches are a grid of colors, named by their label
  menu.classList.toggle('swatches', !!items[0]?.[2]);
  menu.replaceChildren(...items.map(([text, act, swatch, on]) => {
    const b = el('button', { type: 'button', role: swatch ? 'menuitemradio' : 'menuitem', textContent: swatch ? '' : text });
    if (swatch) { Object.assign(b, { className: 'jam-swatch', title: text }); b.style.background = swatch; b.setAttribute('aria-label', text); b.setAttribute('aria-checked', !!on); }
    b.onclick = () => { menu.hidePopover(); anchor.focus(); act(); };
    return b;
  }));
  menu.showPopover();
  const at = anchor.getBoundingClientRect();
  menu.style.left = `${Math.min(at.left, jview().innerWidth - menu.offsetWidth - 8)}px`;
  menu.style.top = `${at.bottom + 4}px`;
  menu.querySelector('button')?.focus();
}
menu.onkeydown = (e) => { // up and down through the items
  const all = [...menu.querySelectorAll('button')], i = all.indexOf(jview().document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); all[(i + (e.key === 'ArrowDown' ? 1 : all.length - 1)) % all.length]?.focus(); }
};
// Waveforms are drawn only for regions in or near view (waveSeen), and a wide region only around the view: a canvas past
// ~4096 px gets stretched or dropped. A region's waveform is redrawn on zoom, or when a scroll leaves the slice it has.
const waveSeen = new IntersectionObserver((all) => all.forEach((e) => { e.target.seen = e.isIntersecting; if (e.isIntersecting) paintWave(e.target); }),
  { root: $('jam-tracks'), rootMargin: '100px 50%' });
const paintWaves = () => $('jam-rows').querySelectorAll('.jam-clip').forEach((b) => b.seen && paintWave(b));
// the loudest sample per pixel column, mirrored around the middle
function paintWave(box) {
  const { c, canvas, color } = box.wave, peaks = jam.peaks.get(c.blob), view = $('jam-tracks');
  if (!peaks || !box.isConnected) return;
  const vw = view.clientWidth - headW(), W = Math.max(2, px(c.length)), L = Number(box.parentNode.style.getPropertyValue('--x')) * jam.pps;
  const lo = Math.max(0, view.scrollLeft - L), hi = Math.min(W, view.scrollLeft + vw - L), d = box.drawn;
  const dpr = jview().devicePixelRatio || 1;
  if (d?.peaks === peaks && d.pps === jam.pps && d.dpr === dpr && d.a <= lo && d.b >= hi) return; // still covers what shows
  const [a, b] = W <= vw * 1.5 ? [0, W] : [Math.max(0, lo - vw / 4), Math.min(W, hi + vw / 4)];
  const h = canvas.offsetHeight;
  if (b <= a || !h) return;
  canvas.style.left = `${a}px`;
  canvas.style.width = `${b - a}px`;
  canvas.width = Math.round((b - a) * dpr);
  canvas.height = Math.round(h * dpr);
  const g = canvas.getContext('2d'), per = c.length / 240 / W / dpr, from = c.in / 240 + a * dpr * per, mid = canvas.height / 2; // a peak per 240 samples (5 ms)
  g.fillStyle = color;
  for (let x = 0; x < canvas.width; x++) {
    let p = 0;
    for (let i = Math.floor(from + x * per), end = Math.max(i + 1, Math.floor(from + (x + 1) * per)); i < end && i < peaks.length; i++) p = Math.max(p, peaks[i]);
    const y = Math.max(dpr / 2, Math.min(1, p) * mid * 0.9);
    g.fillRect(x, mid - y, 1, 2 * y);
  }
  box.drawn = { peaks, pps: jam.pps, dpr, a, b };
}
// The clip's waveform. A take that won't download or decode says why on the clip itself (the status line gets
// overwritten), with Retry: it drops the failed download, the cached file and the buffer, and loads it again.
function loadWave(w, box, c) {
  if (jam.peaks.has(c.blob)) return;
  bufferOf(c).then(() => paintWave(box)).catch((e) => {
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
      if (desktop) await jamFile('forget', { clips: [{ blob: c.blob, ext: c.ext }] }).catch(() => {});
      loadWave(w, box, c);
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
// A region: a click selects it (read-only: moves the playhead), a drag moves its start for everyone. Snapping moves it by whole beats, so a take keeps its own timing.
function draggable(box, w, t, c, ro, lane) {
  box.onpointerdown = (e) => {
    if (e.button !== 0) return;
    const add = e.shiftKey || e.ctrlKey || e.metaKey;
    if (!ro && !add && !jam.sel.has(c.id)) select(c, false);
    try { box.setPointerCapture(e.pointerId); } catch {}
    const x0 = e.clientX;
    let moved = false, start = c.start;
    box.onpointermove = (ev) => {
      if (ro || (!moved && Math.abs(ev.clientX - x0) < 3)) return;
      moved = true;
      const dx = ((ev.clientX - x0) / jam.pps) * RATE;
      const free = !jam.snap || ev.altKey || ev.shiftKey;
      start = Math.max(0, Math.round(c.start + (free ? dx : Math.round(dx / beat()) * beat())));
      w.style.setProperty('--x', start / RATE);
      paintWave(box); // a wide region's slice follows it into view
    };
    box.onpointerup = box.onpointercancel = () => {
      box.onpointermove = box.onpointerup = box.onpointercancel = null;
      if (!moved) return ro ? seekAt(e, lane) : select(c, add); // the web app (read-only): a tap moves the playhead
      paintWave(box);
      moveClip(t, c, start);
    };
  };
}
// The cycle brace on the ruler's top: drag its body to move it, an end to resize it, or along the empty top to draw a new
// one (whole bars; the same loop as Loop bars in ⚙). A click on it turns Loop on or off; lower down a click moves the playhead.
$('jam-ruler').onpointerdown = (e) => {
  const ruler = $('jam-ruler'), band = $('jam-loop-band'), r = band.getBoundingClientRect(), left = ruler.getBoundingClientRect().left;
  if (e.button !== 0 || jam.rec) return;
  const onBand = e.target === band;
  if (!onBand && e.clientY - ruler.getBoundingClientRect().top > 16) return seekAt(e, ruler);
  const { from: from0, to: to0 } = jam.loop, x0 = e.clientX, b = px(bar()), at = (x) => Math.max(0, Math.floor((x - left) / b));
  const mode = !onBand ? 'new' : x0 - r.left < 8 ? 'start' : r.right - x0 < 8 ? 'end' : 'move';
  let moved = false;
  try { ruler.setPointerCapture(e.pointerId); } catch {}
  ruler.onpointermove = (ev) => {
    if (!moved && Math.abs(ev.clientX - x0) < 3) return;
    moved = true;
    const n = Math.max(0, Math.round((ev.clientX - left) / b)), d = Math.round((ev.clientX - x0) / b); // the nearest bar line; bars dragged
    let from = from0, to = to0; // bar numbers from 1; to: the bar after the last
    if (mode === 'move') { from = Math.max(1, from0 + d); to = from + to0 - from0; }
    else if (mode === 'start') from = Math.max(1, Math.min(to0 - 1, n + 1));
    else if (mode === 'end') to = Math.max(from0 + 1, n + 1);
    else { from = Math.min(at(x0), at(ev.clientX)) + 1; to = Math.max(at(x0), at(ev.clientX)) + 2; }
    jam.loop = { ...jam.loop, from: Math.min(from, 999), to: Math.min(to, 1000) };
    paintLoop();
  };
  ruler.onpointercancel = () => { // a touch pan: no click, and the cycle stays as it was
    ruler.onpointermove = ruler.onpointerup = ruler.onpointercancel = null;
    jam.loop = { ...jam.loop, from: from0, to: to0 };
    loopChanged();
  };
  ruler.onpointerup = () => {
    ruler.onpointermove = ruler.onpointerup = ruler.onpointercancel = null;
    if (!moved && !onBand) return seekAt(e, ruler);
    if (!moved || mode === 'new') jam.loop.on = mode === 'new' || !jam.loop.on;
    loopChanged();
  };
};

// ---------- zoom and scrolling. Zoom keeps the time under the pointer (or the middle of the view) in place.
function zoomTo(pps, ax) {
  const box = $('jam-tracks');
  ax = Math.max(0, ax ?? (box.clientWidth - headW()) / 2);
  const at = (box.scrollLeft + ax) / jam.pps;
  jam.pps = Math.min(400, Math.max(4, pps));
  layout();
  box.scrollLeft = at * jam.pps - ax;
  paintView();
  paintLoop();
  paintHead();
}
$('jam-zoom-in').onclick = () => zoomTo(jam.pps * 1.5);
$('jam-zoom-out').onclick = () => zoomTo(jam.pps / 1.5);
// Ctrl/⌘ + wheel (a trackpad pinch comes as Ctrl + wheel) zooms around the pointer; Shift + wheel scrolls sideways
$('jam-tracks').addEventListener('wheel', (e) => {
  const box = $('jam-tracks');
  if (e.ctrlKey || e.metaKey) { e.preventDefault(); zoomTo(jam.pps * Math.exp(-e.deltaY * 0.002), e.clientX - box.getBoundingClientRect().left - headW()); }
  else if (e.shiftKey && !e.deltaX) { e.preventDefault(); box.scrollLeft += e.deltaY; }
}, { passive: false });
$('jam-dialog').addEventListener('keydown', (e) => { // Ctrl/⌘ + ← → zoom (outside text fields)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !/^Arrow(Left|Right)$/.test(e.key) || e.target.closest('input, select, textarea')) return;
  e.preventDefault();
  zoomTo(jam.pps * (e.key === 'ArrowRight' ? 1.5 : 1 / 1.5));
});
$('jam-tracks').addEventListener('scroll', paintView, { passive: true });
new ResizeObserver(() => { if (!jam.song || !$('jam-dialog').open) return; layout(); paintView(); paintLoop(); paintHead(); }).observe($('jam-tracks'));
// While playing, the view turns the page when the playhead leaves it (also back to the loop's start)
// only if it was in view the frame before (jam.headAt, a position; reset when playing starts): you can scroll or zoom elsewhere meanwhile
function followHead(pos) {
  const box = $('jam-tracks'), was = jam.headAt, shown = (p) => px(p) >= box.scrollLeft && px(p) <= box.scrollLeft + box.clientWidth - headW() - 24;
  jam.headAt = pos;
  if ((was === undefined || shown(was)) && !shown(pos)) box.scrollLeft = px(pos) - 24;
}
