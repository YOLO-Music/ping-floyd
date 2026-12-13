/* global state, send, el, $, colorOf, urlFor, roomId, amAdmin, ask, setIcon, desktop, phoneLayout, openDrawer, myName, rtc */
// ---------- jam room: a shared, stripped-down DAW timeline per song (rules.js jamChange). Anyone adds tracks, imports
// files and records takes; everyone in the room sees each change live. Metadata goes over the socket (welcome.jams,
// {t:'jams'}, {t:'jamSong'}, {t:'jamTicket'}, the roster's `rec`: the record lock), audio over HTTP (an upload ticket,
// then POST …/jam/<ticket>; GET …/jam/blob/<id>?key=<welcome.jamKey>).
// Two players: pf-host (desktop, while a Guitar strip has the interface open: rtc.nativeUsers) plays the timeline on its
// track bus, so you hear it on your interface and the call carries it like the backing track (listen-along), and it
// records takes from the strip's rack; otherwise Web Audio plays it (the web app, or the desktop app outside voice).
// Positions are 48 kHz samples, as in pf-host. main.js keeps the files (jamFile: by blob or take id, never a path).
const RATE = 48000;
const JAM_FILE_MAX = 50 * 2 ** 20; // rules.js JAM.FILE_MAX
const JAM_EXTS = ['flac', 'wav', 'mp3', 'ogg', 'aif', 'aiff']; // rules.js JAM.EXTS
const HEAD_W = 300; // the track heads column (computers), as in style.css
const jam = {
  list: [], key: null, openId: null, song: null,
  ctx: null, master: null, clickGain: null, clicks: null, chains: new Map(),
  buffers: new Map(), // blob id -> Promise<AudioBuffer>, decoded once
  peaks: new Map(), // blob id -> loudest sample per 5 ms (the waveform)
  downloads: new Map(), // blob id -> Promise<Uint8Array>
  fetches: 0, // downloads from the room server (tests: a reopened song comes from the local cache)
  pps: phoneLayout.matches ? 24 : 40, pos: 0, playing: null, timer: 0,
  click: localStorage.jamClick === 'on', countIn: Number(localStorage.jamCountIn ?? 1), snap: true, solo: new Set(), armed: null,
  loop: { on: false, from: 1, to: 5 },
  eng: null, // pf-host's player: { key (the clips it has), pos, playing, recording, at (when pos was true) }
  queue: Promise.resolve(), // pf-host commands, one at a time
  rec: null, // { state: 'locking' | 'recording' | 'stopping', song, track, take }
  reqs: new Map(), nextReq: 1, rows: new Map(),
};
const ncall = (cmd, args) => window.pingFloyd.native.call(cmd, args);
const jamFile = (cmd, args) => window.pingFloyd.jamFile(cmd, args);
const engineOn = () => desktop && rtc.nativeOk && rtc.nativeUsers > 0; // a Guitar strip has the interface open
const beat = () => (RATE * 60) / (jam.song?.bpm ?? 120); // samples
const bar = () => beat() * (jam.song?.beats ?? 4);
const clips = () => jam.song?.tracks.flatMap((t) => t.clips) ?? [];
const songEnd = () => Math.max(0, ...clips().map((c) => c.start + c.length));
const loopRange = () => ({ start: Math.round((jam.loop.from - 1) * bar()), end: Math.round((jam.loop.to - 1) * bar()) });
const httpBase = () => urlFor(state.address).replace(/^ws/, 'http'); // wss://…/room/x -> https://…/room/x; ws://ip:7777 -> http://ip:7777
const jamStatus = (text) => { $('jam-status').textContent = text; };
const lockOf = () => state.members.find((m) => m.rec); // the record lock: who records, and in which song
const lockedOut = () => { const l = lockOf(); return !!l && l.id !== state.me; };
const canEdit = () => desktop && !lockedOut();
const px = (samples) => (samples / RATE) * jam.pps;

// ---------- the list (sidebar; phones: in the drawer), with a dot on songs changed since you last opened them
const jamSeenKey = () => `jamSeen:${roomId(state.address)}`;
function seenAll() { try { return JSON.parse(localStorage[jamSeenKey()] ?? '{}'); } catch { return {}; } }
function markSeen(song) {
  const all = seenAll();
  if ((all[song.id] ?? 0) >= song.changed) return;
  for (const id of Object.keys(all)) if (!jam.list.some((s) => s.id === id)) delete all[id];
  all[song.id] = song.changed;
  localStorage[jamSeenKey()] = JSON.stringify(all);
  renderJams();
}
function gotJams(list, key) {
  jam.list = list;
  if (key !== undefined) jam.key = key;
  renderJams();
}
function renderJams() {
  const seen = seenAll(), rec = lockOf();
  $('jams').replaceChildren(...jam.list.map((s) => {
    const b = el('button', { type: 'button', className: 'channel jam-song', title: `${s.bpm} BPM · ${s.trackCount} track${s.trackCount === 1 ? '' : 's'} · by ${s.by}` },
      el('span', { className: 'jam-song-name', textContent: `♫ ${s.name}` }));
    if (rec?.rec === s.id) b.append(el('span', { className: 'jam-rec-dot', textContent: 'REC', title: `${rec.name} is recording` }));
    b.append(el('span', { className: 'jam-count', textContent: String(s.trackCount) }));
    b.classList.toggle('unread', (seen[s.id] ?? 0) < s.changed);
    b.setAttribute('aria-current', s.id === jam.openId);
    b.onclick = () => openSong(s.id);
    return el('li', {}, b);
  }));
  if (!jam.list.length) $('jams').append(el('li', { className: 'jam-empty', textContent: desktop ? 'No songs yet: + starts one.' : 'No songs yet.' }));
}
$('add-jam').onclick = () => send({ t: 'jam', do: 'new', name: 'New song', bpm: 120 });

// ---------- the song view (a dialog filling the window)
function openSong(id, song = null) {
  if (jam.openId !== id) { stopPlayback(); resetChains(); jam.solo.clear(); jam.armed = null; jam.pos = 0; jam.rows.clear(); $('jam-rows').replaceChildren(); }
  // decoded audio is ~23 MB a stereo minute: keep only the open song's (every song's could run a phone tab out of memory)
  if (jam.decodedFor !== id) { jam.buffers.clear(); jam.decodedFor = id; }
  jam.openId = id;
  jam.song = song;
  openDrawer(false); // phones: the list was in the drawer
  if (!$('jam-dialog').open) { $('jam-dialog').showModal(); $('jam-play').focus(); } // not the name: it would stop updating
  jamStatus('');
  if (song) { markSeen(song); renderSong(); } else {
    $('jam-name').value = jam.list.find((s) => s.id === id)?.name ?? '';
    send({ t: 'jam', do: 'open', song: id });
  }
  paintTransport();
  renderJams();
}
function closeSong() {
  if (jam.rec) return ask('Stop recording? The take so far is kept.', 'Stop', () => { stopRecording(); $('jam-dialog').close(); });
  $('jam-dialog').close();
}
$('jam-close').onclick = closeSong;
$('jam-dialog').addEventListener('cancel', (e) => { e.preventDefault(); closeSong(); }); // Escape
$('jam-dialog').addEventListener('close', () => {
  if ($('jam-dialog').open) return; // the close event comes later: the song was opened again meanwhile
  stopPlayback();
  jam.openId = jam.song = null;
  renderJams();
});
// Space plays and stops (outside text fields)
$('jam-dialog').addEventListener('keydown', (e) => {
  if (e.key !== ' ' || e.target.closest('input, select, textarea, button, [role="button"]')) return;
  e.preventDefault();
  togglePlay();
});
function gotJamSong({ song, from, created }) {
  if (from === state.me && !song.deleted) markSeen(song);
  if (created && from === state.me) return openSong(song.id, song);
  if (song.id !== jam.openId) return;
  if (song.deleted) return $('jam-dialog').close();
  const was = jam.song;
  jam.song = song;
  markSeen(song);
  renderSong();
  if (was && (was.bpm !== song.bpm || was.beats !== song.beats)) syncTempo();
  if (engHas()) eng(engineSync).catch(engError); // a moved or new clip reloads pf-host; mix changes are just mixes
  else if (jam.playing) {
    const placed = (s) => JSON.stringify(s?.tracks.map((t) => t.clips.map((c) => [c.blob, c.start, c.in, c.length])));
    if (placed(was) !== placed(song)) browserPlay(nowPos()); else applyMix();
  }
}
function gotJamNotice(text) { if ($('jam-dialog').open && /jam|record|take|track|song|tempo|bar|room is full|pass/i.test(text)) jamStatus(text); }
function gotJamRoster() {
  renderJams();
  if (!$('jam-dialog').open) return;
  renderSong();
  paintTransport();
}
const editSong = (change) => send({ t: 'jam', do: 'edit', song: jam.song.id, ...change });
$('jam-name').onchange = () => canEdit() && jam.song && editSong({ name: $('jam-name').value });
$('jam-bpm').onchange = () => canEdit() && jam.song && editSong({ bpm: Number($('jam-bpm').value) });
$('jam-beats').onchange = () => canEdit() && jam.song && editSong({ beats: Number($('jam-beats').value) });
$('jam-delete').onclick = () => jam.song && ask(`Delete “${jam.song.name}” and all its takes, for everyone?`, 'Delete song', () => send({ t: 'jam', do: 'delsong', song: jam.song.id }));
$('jam-add-track').onclick = () => jam.song && canEdit() && send({ t: 'jam', do: 'addtrack', song: jam.song.id });
const editTrack = (t, change) => send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, ...change });
const mine = (who) => desktop && (who === myName() || amAdmin());

// ---------- drawing
function renderSong() {
  const s = jam.song;
  if (!s) return;
  const ro = !canEdit();
  for (const [id, v] of [['jam-name', s.name], ['jam-bpm', s.bpm], ['jam-beats', s.beats]]) if (document.activeElement !== $(id)) $(id).value = v;
  for (const id of ['jam-name', 'jam-bpm', 'jam-beats']) $(id).readOnly = ro;
  $('jam-add-track').disabled = $('jam-import').disabled = ro;
  $('jam-delete').hidden = !mine(s.by);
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
    const key = JSON.stringify([t, i, jam.pps, s.bpm, s.beats, jam.solo.has(t.id), jam.armed === t.id, ro, mine(t.by), t.clips.map((c) => mine(c.by))]);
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
}
function paintLock() {
  const l = lockOf(), song = l && jam.list.find((x) => x.id === l.rec);
  const where = l && l.rec !== jam.openId ? ` in “${song?.name ?? 'another song'}”` : '';
  $('jam-lock').textContent = !l ? '' : l.id === state.me ? 'You are recording: the room hears you in voice. Nothing can change until you stop.'
    : `${l.name} is recording${where}. Nothing can change until they stop; join their voice channel to hear them live.`;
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
  if (desktop && t.clips.every((c) => mine(c.by))) {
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
function clipBox(t, c, color, ro, lane) {
  const where = `bar ${Math.floor(c.start / bar()) + 1}, ${(c.length / RATE).toFixed(1)} s`;
  const box = el('div', { className: 'jam-clip', tabIndex: 0, title: ro ? where : `${where}. Drag or ← → to move (snaps to beats; Alt or Shift: free), Delete to delete` });
  box.setAttribute('role', 'button');
  box.dataset.f = `clip-${c.id}`;
  box.setAttribute('aria-label', `Take by ${c.by}, ${where}${c.lanes ? `, pass ${c.lane + 1} of ${c.lanes.length}` : ''}`);
  box.style.left = `${px(c.start)}px`;
  box.style.width = `${Math.max(2, px(c.length))}px`;
  const canvas = el('canvas');
  box.append(canvas);
  if (c.lanes) { // a loop take: one lane per pass, the active one lit; pick another
    const lanes = el('div', { className: 'jam-lanes', role: 'group' });
    lanes.setAttribute('aria-label', 'Passes');
    c.lanes.forEach((_, k) => lanes.append(toggle('lane', String(k + 1), `Pass ${k + 1}`, `Pass ${k + 1}`, k === c.lane,
      (e) => { e.stopPropagation(); if (k !== c.lane) send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, lane: k }); }, ro)));
    lanes.onpointerdown = (e) => e.stopPropagation();
    box.append(lanes);
    box.classList.add('has-lanes');
  }
  drawWave(canvas, c, color);
  if (!jam.peaks.has(c.blob)) bufferOf(c).then(() => drawWave(canvas, c, color)).catch((e) => jamStatus(`Couldn't load a take by ${c.by}: ${e.message}`));
  if (ro) { box.onpointerdown = (e) => seekAt(e, lane); return box; }
  draggable(box, t, c, lane);
  box.onkeydown = (e) => {
    const step = e.shiftKey ? bar() : e.altKey ? RATE / 100 : beat();
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      moveClip(t, c, Math.max(0, Math.round(c.start + (e.key === 'ArrowLeft' ? -step : step))));
    } else if ((e.key === 'Delete' || e.key === 'Backspace') && mine(c.by)) {
      e.preventDefault();
      ask(`Delete this take by ${c.by} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t.id, clip: c.id }));
    }
  };
  return box;
}
const moveClip = (t, c, start) => start !== c.start && send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, start });
// The waveform of the clip's part of its file: the loudest sample per pixel column, mirrored around the middle
function drawWave(canvas, c, color) {
  const w = Math.max(2, px(c.length)), h = 52, dpr = devicePixelRatio || 1;
  canvas.width = Math.min(16000, Math.round(w * dpr)); // past that it's stretched (a very long take, zoomed in)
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
function seekAt(e, lane) {
  if (jam.rec) return;
  seek(Math.max(0, Math.round(((e.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE)));
}
$('jam-ruler').onpointerdown = (e) => seekAt(e, $('jam-ruler'));
// Drag a clip sideways: its start for everyone. Snapping moves it by whole beats, so a take keeps its own timing.
function draggable(box, t, c, lane) {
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
      box.style.left = `${px(start)}px`;
    };
    box.onpointerup = box.onpointercancel = () => {
      box.onpointermove = box.onpointerup = box.onpointercancel = null;
      if (!moved) return seekAt(e, lane);
      moveClip(t, c, start);
    };
  };
}

// ---------- audio files: from the local disk cache (desktop) or the room server, decoded once
function bytesOf(c) {
  if (!jam.downloads.has(c.blob)) {
    const p = (async () => {
      if (desktop) { try { return await jamFile('get', { blob: c.blob, ext: c.ext }); } catch {} } // not cached yet
      jam.fetches++;
      const res = await fetch(`${httpBase()}/jam/blob/${encodeURIComponent(c.blob)}?key=${encodeURIComponent(jam.key ?? '')}`);
      if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error ?? `download failed (${res.status})`);
      const bytes = new Uint8Array(await res.arrayBuffer());
      if (desktop) await jamFile('put', { blob: c.blob, ext: c.ext, bytes }).catch(() => {}); // kept on disk: pf-host plays it from there
      return bytes;
    })();
    p.catch(() => jam.downloads.delete(c.blob)); // tried again next time
    jam.downloads.set(c.blob, p);
  }
  return jam.downloads.get(c.blob);
}
function bufferOf(c) {
  if (!jam.buffers.has(c.blob)) {
    const p = bytesOf(c).then((b) => ctxOf().decodeAudioData(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength))).then((buf) => {
      jam.peaks.set(c.blob, peaksOf(buf));
      return buf;
    });
    p.catch(() => jam.buffers.delete(c.blob)); // a later render tries again
    jam.buffers.set(c.blob, p);
  }
  return jam.buffers.get(c.blob);
}
// the loudest sample per 240 (5 ms at 48 kHz) over every channel
function peaksOf(buf) {
  const chans = Array.from({ length: buf.numberOfChannels }, (_, k) => buf.getChannelData(k));
  const out = new Float32Array(Math.ceil(buf.length / 240));
  for (const d of chans) for (let i = 0; i < d.length; i++) { const v = Math.abs(d[i]); if (v > out[(i / 240) | 0]) out[(i / 240) | 0] = v; }
  return out;
}

// ---------- playback. play/stop/seek go to pf-host when it plays the song, else to Web Audio.
// pf-host has the open song (and is still there: leaving voice closes the interface)
const engHas = () => engineOn() && !!jam.eng?.loaded && jam.eng.loaded === jam.openId;
const engPlaying = () => engHas() && (jam.eng.playing || jam.eng.recording);
function nowPos() {
  if (engPlaying()) {
    let p = jam.eng.pos + ((performance.now() - jam.eng.at) * RATE) / 1000;
    const l = jam.eng.loop;
    if (l && p >= l.end) p = l.start + ((p - l.start) % (l.end - l.start));
    return p;
  }
  if (engHas() && !jam.playing) return jam.eng.pos;
  return jam.playing ? (jam.playing.from + Math.max(0, jam.ctx.currentTime - jam.playing.t0)) * RATE : jam.pos;
}
const jamPlaying = () => !!jam.playing || engPlaying();
function togglePlay() {
  if (jam.rec) return stopRecording();
  if (jamPlaying()) return stopPlayback();
  play();
}
async function play(from = nowPos()) {
  if (engineOn()) {
    return eng(async () => {
      if (!(await engineSync())) return;
      engState(await ncall('jam.seek', { pos: Math.round(from) }));
      engState(await ncall('jam.play'));
    }).catch(engError);
  }
  browserPlay(from);
}
function stopPlayback() {
  if (engPlaying() && !jam.rec) eng(async () => engState(await ncall('jam.stop'))).catch(engError);
  browserStop();
}
function seek(pos) {
  jam.pos = pos;
  if (engHas()) eng(async () => engState(await ncall('jam.seek', { pos: Math.round(pos) }))).catch(engError);
  else if (jam.playing) browserPlay(pos);
  paintHead();
}
$('jam-play').onclick = togglePlay;
$('jam-start').onclick = () => !jam.rec && seek(jam.loop.on ? loopRange().start : 0);
$('jam-click').onclick = () => { jam.click = !jam.click; localStorage.jamClick = jam.click ? 'on' : 'off'; paintTransport(); syncTempo(); };
// Recording offset (ms, per interface): moves takes earlier (+) for converter delay the driver doesn't report
const guitarDevice = () => rtc.inputs.find((i) => i.type === 'guitar')?.native?.device || 'default';
const offsetMs = () => Number(localStorage[`jamOffset:${guitarDevice()}`]) || 0;
$('jam-offset').onchange = () => {
  const ms = Math.max(-1000, Math.min(1000, Number($('jam-offset').value) || 0));
  localStorage[`jamOffset:${guitarDevice()}`] = ms;
  $('jam-offset').value = ms;
};
$('jam-countin').onchange = () => { jam.countIn = Number($('jam-countin').value); localStorage.jamCountIn = jam.countIn; syncTempo(); };
$('jam-snap').onclick = () => { jam.snap = !jam.snap; paintTransport(); };
$('jam-loop').onclick = () => { jam.loop.on = !jam.loop.on; loopChanged(); };
$('jam-loop-from').onchange = $('jam-loop-to').onchange = () => {
  const from = Math.max(1, Math.round(Number($('jam-loop-from').value)) || 1);
  jam.loop = { ...jam.loop, from, to: Math.max(from + 1, Math.round(Number($('jam-loop-to').value)) || from + 1) };
  loopChanged();
};
function loopChanged() {
  paintLoop();
  paintTransport();
  if (engHas()) eng(syncLoop).catch(engError);
}
function paintLoop() {
  $('jam-loop-from').value = jam.loop.from;
  $('jam-loop-to').value = jam.loop.to;
  const { start, end } = loopRange(), band = $('jam-loop-band');
  band.hidden = !jam.loop.on;
  band.style.left = `${px(start)}px`;
  band.style.width = `${px(end - start)}px`;
}
const zoom = (f) => { jam.pps = Math.min(200, Math.max(8, jam.pps * f)); jam.rows.clear(); renderSong(); };
$('jam-zoom-in').onclick = () => zoom(1.5);
$('jam-zoom-out').onclick = () => zoom(1 / 1.5);
addEventListener('resize', () => $('jam-dialog').open && renderSong());

function frame() {
  jam.raf = 0;
  paintHead();
  // the transport stops at the end of the last clip (not while looping or recording)
  if (jamPlaying() && !jam.rec && !jam.loop.on && songEnd() > 0 && nowPos() > songEnd() + 0.3 * RATE) { stopPlayback(); seek(0); }
  if ((jamPlaying() || jam.rec) && $('jam-dialog').open) jam.raf = requestAnimationFrame(frame);
}
const jamClock = (s) => `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, '0')}`;
function paintHead() {
  const pos = Math.max(0, nowPos());
  $('jam-tracks').style.setProperty('--ph', `${px(pos)}px`);
  $('jam-time').textContent = jamClock(pos / RATE);
  $('jam-bar').textContent = engPlaying() && jam.eng.counting ? 'count-in' : `${Math.floor(pos / bar()) + 1}.${Math.floor((pos % bar()) / beat()) + 1}`;
}
function paintTransport() {
  const on = jamPlaying() || !!jam.rec;
  setIcon($('jam-play'), on ? 'pause' : 'play', jam.rec ? 'Stop recording' : on ? 'Stop' : 'Play');
  $('jam-click').setAttribute('aria-pressed', jam.click);
  $('jam-snap').setAttribute('aria-pressed', jam.snap);
  $('jam-loop').setAttribute('aria-pressed', jam.loop.on);
  $('jam-countin').value = String(jam.countIn);
  $('jam-loop-from').disabled = $('jam-loop-to').disabled = $('jam-loop').disabled = $('jam-start').disabled = !!jam.rec;
  const recBtn = $('jam-rec');
  recBtn.setAttribute('aria-pressed', !!jam.rec);
  recBtn.textContent = !jam.rec ? 'Record' : jam.rec.state === 'locking' ? 'Starting…' : jam.rec.state === 'stopping' ? 'Saving…' : 'Stop';
  recBtn.disabled = !jam.rec && (!engineOn() || lockedOut() || !jam.song) || jam.rec?.state === 'locking' || jam.rec?.state === 'stopping';
  recBtn.title = !engineOn() ? 'Recording uses your Guitar strip: join voice with one (Mixer → Add guitar)' : lockedOut() ? `${lockOf().name} is recording` : 'Record a take from your Guitar strip';
  paintHow();
  if (on && !jam.raf) jam.raf = requestAnimationFrame(frame);
}
function paintHow() {
  if (!desktop || !jam.song) return;
  const onto = jam.song.tracks.find((t) => t.id === jam.armed);
  if (document.activeElement !== $('jam-offset')) $('jam-offset').value = offsetMs(); // this interface's
  $('jam-how').textContent = !rtc.nativeOk ? 'Recording needs the guitar engine (the Windows or macOS app).'
    : !engineOn() ? 'To record: join voice with a Guitar strip (Mixer → Add guitar). The song then plays through your interface, and the room hears it in voice.'
      : `Record takes your Guitar strip (its rack) onto ${onto ? `“${onto.name}”` : 'a new track'}; the room hears the song and you in voice.`;
}

// ---------- pf-host (desktop, a Guitar strip open): the song is loaded into it from the local cache
const eng = (fn) => (jam.queue = jam.queue.catch(() => {}).then(fn)); // one command chain at a time
function engState(r) {
  if (!r || typeof r !== 'object') return;
  jam.eng = { ...jam.eng, pos: r.pos ?? jam.eng?.pos ?? 0, playing: !!r.playing, recording: !!r.recording, counting: !!r.counting, loop: r.loop ?? null, at: performance.now() };
  paintTransport();
}
function engError(e) { jamStatus(`Guitar engine: ${e.message}`); paintTransport(); }
const mixOf = (t) => ({ gain: t.gain, pan: t.pan, mute: t.mute, solo: jam.solo.has(t.id), stereo: t.stereo });
// The open song into pf-host if its clips changed (downloading what isn't cached), else just the mix. false: no engine.
async function engineSync() {
  const s = jam.song;
  if (!engineOn() || !s) return false;
  const key = JSON.stringify([s.id, s.tracks.map((t) => t.clips.map((c) => [c.blob, c.start, c.in, c.length]))]);
  if (jam.eng?.key !== key) {
    const all = clips();
    const have = new Set(await jamFile('has', { clips: all.map(({ blob, ext }) => ({ blob, ext })) }));
    const missing = all.filter((c) => !have.has(c.blob));
    if (missing.length) jamStatus(`Downloading ${missing.length} take${missing.length === 1 ? '' : 's'}…`);
    await Promise.all(missing.map(bytesOf));
    if (missing.length) jamStatus('');
    const was = jam.eng?.loaded === s.id && jam.eng.playing ? nowPos() : null;
    engState(await ncall('jam.load', { tracks: s.tracks.map((t) => ({ ...mixOf(t), clips: t.clips.map(({ blob, ext, start, in: at, length }) => ({ blob, ext, start, in: at, length })) })) }));
    jam.eng = { ...jam.eng, key, loaded: s.id };
    await syncTempo(true);
    await syncLoop();
    if (was !== null) { engState(await ncall('jam.seek', { pos: Math.round(was) })); engState(await ncall('jam.play')); } // someone changed the song: play on
  } else await applyEngineMix();
  return true;
}
async function applyEngineMix() {
  for (const [i, t] of jam.song.tracks.entries()) await ncall('jam.mix', { track: i, ...mixOf(t) });
}
// The room's tempo and meter, your click and count-in (pf-host's metronome: your monitor only, never the call or a take)
async function syncTempo(now) {
  if (!jam.song || !engHas()) return;
  const run = () => ncall('jam.tempo', { bpm: jam.song.bpm, beats: jam.song.beats, click: jam.click, level: 0.5, countIn: jam.countIn }).catch(() => {}); // an older engine has none
  return now ? run() : eng(run);
}
async function syncLoop() {
  const { start, end } = loopRange();
  engState(await ncall('jam.loop', jam.loop.on ? { start, end } : {}));
}
function gotJamEngine(ev) {
  if (ev.event === 'jam') return engState(ev);
  if (ev.event === 'stats') return $('jam-dialog').open && paintTransport(); // the interface is open: Record can go
  if (ev.event === 'take.done') return gotTake(ev);
  if (ev.event === 'restarting' || ev.event === 'closed' || ev.event === 'restarted') {
    jam.eng = null; // loaded again on the next play
    if (jam.rec && ev.event === 'restarting') { jam.rec = null; unlock(); jamStatus('The guitar engine stopped: that take was lost.'); }
    paintTransport();
  }
}

// ---------- Web Audio (the web app; the desktop app outside voice): one AudioContext at 48 kHz on your chosen output
function ctxOf() {
  if (!jam.ctx) {
    jam.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: RATE });
    jam.master = new GainNode(jam.ctx);
    jam.master.connect(jam.ctx.destination);
    jam.clickGain = new GainNode(jam.ctx, { gain: 0.5 });
    jam.clickGain.connect(jam.master);
    jam.clicks = [clickBuffer(jam.ctx, 1760), clickBuffer(jam.ctx, 1320)]; // the bar's first beat, the others
  }
  if (state.outputId && jam.ctx.sinkId !== state.outputId) jam.ctx.setSinkId?.(state.outputId).catch(() => {}); // like friends' voices
  return jam.ctx;
}
function clickBuffer(ctx, freq) { // a short decaying sine
  const n = Math.round(ctx.sampleRate * 0.03), buf = new AudioBuffer({ length: n, sampleRate: ctx.sampleRate }), d = buf.getChannelData(0);
  for (let i = 0; i < n; i++) d[i] = Math.sin((2 * Math.PI * freq * i) / ctx.sampleRate) * Math.exp(-i / (ctx.sampleRate * 0.004)) * 0.9;
  return buf;
}
// a track: its gain (mono: one channel, the sum) into a panner
function chainOf(id) {
  if (!jam.chains.has(id)) {
    const gain = new GainNode(ctxOf(), { channelCountMode: 'explicit', channelCount: 2 });
    const pan = new StereoPannerNode(jam.ctx);
    gain.connect(pan).connect(jam.master);
    jam.chains.set(id, { gain, pan });
  }
  return jam.chains.get(id);
}
function resetChains() { jam.chains.forEach(({ gain, pan }) => { gain.disconnect(); pan.disconnect(); }); jam.chains.clear(); }
function applyMix() {
  if (engHas()) eng(applyEngineMix).catch(engError);
  if (!jam.ctx || !jam.song) return;
  for (const t of jam.song.tracks) {
    const on = !t.mute && (!jam.solo.size || jam.solo.has(t.id)), c = chainOf(t.id);
    c.gain.channelCount = t.stereo ? 2 : 1;
    c.gain.gain.setTargetAtTime(on ? t.gain : 0, jam.ctx.currentTime, 0.01);
    c.pan.pan.setTargetAtTime(t.pan, jam.ctx.currentTime, 0.01);
  }
}
// Play from `from` (samples)
async function browserPlay(from = jam.pos) {
  const ctx = ctxOf();
  await ctx.resume();
  browserStop();
  const p = jam.playing = { from: from / RATE, t0: ctx.currentTime + 0.08, sources: [], beat: Math.ceil(from / beat() - 1e-6) };
  applyMix();
  for (const t of jam.song?.tracks ?? []) for (const c of t.clips) bufferOf(c).then((buf) => schedule(p, t, c, buf)).catch(() => {});
  jam.timer = setInterval(tick, 25);
  tick();
  paintTransport();
}
function schedule(p, t, c, buf) {
  if (jam.playing !== p) return; // stopped (or restarted) before this clip finished loading
  const start = c.start / RATE, end = start + Math.min(c.length / RATE, buf.duration - c.in / RATE);
  const at = Math.max(start, p.from, nowPos() / RATE + 0.05); // the song position this clip starts playing from
  if (at >= end) return;
  const src = new AudioBufferSourceNode(jam.ctx, { buffer: buf });
  src.connect(chainOf(t.id).gain);
  src.start(p.t0 + (at - p.from), c.in / RATE + (at - start), end - at);
  p.sources.push(src);
}
function browserStop() {
  const p = jam.playing;
  if (!p) return;
  jam.pos = Math.max(0, nowPos());
  jam.playing = null;
  clearInterval(jam.timer);
  p.sources.forEach((s) => { try { s.stop(); } catch {} s.disconnect(); });
  paintTransport();
  paintHead();
}
// Every 25 ms: the metronome's next clicks (scheduled 200 ms ahead), and the loop
function tick() {
  const p = jam.playing, ctx = jam.ctx;
  if (!p) return;
  const b = beat() / RATE;
  for (let at; (at = p.t0 + (p.beat * b - p.from)) < ctx.currentTime + 0.2; p.beat++) {
    if (jam.click && at >= ctx.currentTime) {
      const src = new AudioBufferSourceNode(ctx, { buffer: jam.clicks[p.beat % (jam.song?.beats ?? 4) === 0 ? 0 : 1] });
      src.connect(jam.clickGain);
      src.start(at);
      p.sources.push(src);
    }
  }
  if (jam.loop.on && nowPos() >= loopRange().end) browserPlay(loopRange().start);
}

// ---------- recording (desktop, pf-host): take the room's record lock, arm a take file, record from the playhead
// (pf-host counts in and loops); the take comes back as take.done, which unlocks and uploads it.
function armedTrack() { return jam.song?.tracks.find((t) => t.id === jam.armed)?.id; }
function unlock() { send({ t: 'jam', do: 'unlock' }); }
const waitFor = (ok, ms) => new Promise((res) => {
  const end = Date.now() + ms;
  const check = () => (ok() ? res(true) : Date.now() > end ? res(false) : setTimeout(check, 50));
  check();
});
async function record() {
  if (jam.rec) return stopRecording();
  const song = jam.song;
  if (!song || !engineOn() || lockedOut()) return paintTransport();
  jamStatus('');
  jam.rec = { state: 'locking', song: song.id, track: armedTrack() };
  paintTransport();
  send({ t: 'jam', do: 'lock', song: song.id });
  if (!(await waitFor(() => lockOf()?.id === state.me || lockedOut(), 5000)) || lockedOut()) {
    jam.rec = null;
    paintTransport();
    if (!$('jam-status').textContent) jamStatus('Couldn\'t start recording: the room server didn\'t answer.');
    return;
  }
  browserStop();
  try {
    await eng(async () => {
      await engineSync();
      // takes start on a bar line (the metronome's grid starts at 0): the loop's start, else the playhead's bar (with Snap)
      const from = jam.loop.on ? loopRange().start : jam.snap ? Math.floor(Math.max(0, nowPos()) / bar()) * bar() : nowPos();
      if (!engPlaying()) engState(await ncall('jam.seek', { pos: Math.round(from) }));
      jam.rec.take = (await ncall('jam.arm', { adjust: Math.round(offsetMs() * RATE / 1000) })).take;
      engState(await ncall('jam.record', { on: true }));
    });
    jam.rec.state = 'recording';
  } catch (e) {
    ncall('jam.arm', { off: true }).catch(() => {});
    jam.rec = null;
    unlock();
    jamStatus(`Couldn't record: ${e.message}`);
  }
  paintTransport();
}
async function stopRecording() {
  if (!jam.rec || jam.rec.state !== 'recording') return;
  jam.rec.state = 'stopping';
  paintTransport();
  await eng(async () => engState(await ncall('jam.stop'))).catch(engError); // take.done follows
}
$('jam-rec').onclick = record;
async function gotTake(ev) {
  const rec = jam.rec ?? { song: jam.openId };
  jam.rec = null;
  unlock();
  paintTransport();
  if (!ev.take) return;
  // a pass per loop pass (one for a plain take, one file); the last full pass plays at first (a stop mid-pass leaves a
  // shorter last one). None: stopped in the count-in
  const passes = (Array.isArray(ev.passes) ? ev.passes : []).map((p) => ({ start: p.start, in: p.in, length: p.length }));
  const longest = Math.max(0, ...passes.map((p) => p.length));
  const lanes = passes.length > 1 ? passes : undefined, lane = lanes && passes.findLastIndex((p) => p.length === longest);
  const place = lanes ? passes[lane] : passes[0];
  if (!(place?.length >= RATE / 10)) { jamFile('drop', { take: ev.take }).catch(() => {}); return jamStatus('Stopped before the take began.'); }
  try {
    jamStatus('Uploading your take…');
    const ext = ev.ext === 'wav' ? 'wav' : 'flac'; // wav: pf-host couldn't convert it
    const bytes = await jamFile('take', { take: ev.take, ext });
    const blob = await upload(rec.song, { track: rec.track, ext, size: bytes.byteLength, ...place, ...(lanes && { lanes, lane }) }, bytes);
    await jamFile('keep', { take: ev.take, blob, ext });
    jamStatus(ev.dropped > 0 ? 'Saved, but your disk fell behind: the take has gaps, and what came after a gap is out of time.' : '');
  } catch (e) {
    jamStatus(`Your take wasn't saved: ${e.message}`); // shortcut: the file stays in userData/takes; offer a retry if this bites
  }
}
// A ticket over the socket (the server checks the lock, size, room and member budgets, the ration), then the bytes over HTTP
// a jam message the room answers with a jamTicket of the same req
async function roomAsk(msg, ms = 15000) {
  const req = jam.nextReq++;
  const answer = new Promise((res, rej) => { jam.reqs.set(req, res); setTimeout(() => rej(new Error('The room server did not answer. Try again.')), ms); });
  send({ t: 'jam', req, ...msg });
  const out = await answer.finally(() => jam.reqs.delete(req));
  if (out.error) throw new Error(out.error);
  return out;
}
async function upload(song, meta, bytes) {
  const ticket = await roomAsk({ do: 'upload', song, ...meta });
  if (ticket.drive) { // the room's Google Drive: main PUTs it there (no CORS in main), then the room checks the file
    const file = await window.pingFloyd.jamFile('drive', { url: ticket.drive, bytes });
    return (await roomAsk({ do: 'uploaded', ticket: ticket.ticket, file }, 30000)).blob;
  }
  // a bare byte body has no Content-Type, so the desktop app's file: page needs no CORS preflight
  const res = await fetch(`${httpBase()}/jam/${encodeURIComponent(ticket.ticket)}`, { method: 'POST', body: bytes });
  const out = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(out.error ?? `The upload failed (${res.status}).`);
  return out.blob;
}
function gotJamTicket(msg) { jam.reqs.get(msg.req)?.(msg); }
// Import a file as a new track (from the start of the song), after checking that it decodes here
$('jam-import').onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = '';
  if (!file || !jam.song || !canEdit()) return;
  const ext = file.name.split('.').pop().toLowerCase();
  if (!JAM_EXTS.includes(ext)) return jamStatus('WAV, AIFF, FLAC, Ogg or MP3 only.');
  if (file.size > (state.drive?.linked ? 2 ** 30 : JAM_FILE_MAX)) return jamStatus(state.drive?.linked ? 'A file can be up to 1 GB.' : 'A file can be up to 50 MB.');
  try {
    jamStatus('Checking the file…');
    const bytes = new Uint8Array(await file.arrayBuffer());
    const buf = await ctxOf().decodeAudioData(bytes.slice().buffer).catch(() => { throw new Error("That file doesn't play here."); });
    jamStatus('Uploading…');
    const blob = await upload(jam.song.id, { name: file.name.replace(/\.[^.]+$/, ''), ext, size: bytes.byteLength, start: 0, in: 0, length: buf.length }, bytes);
    jam.buffers.set(blob, Promise.resolve(buf));
    jam.peaks.set(blob, peaksOf(buf));
    if (desktop) await jamFile('put', { blob, ext, bytes }).catch(() => {});
    jamStatus('');
    renderSong();
  } catch (err) { jamStatus(err.message); }
};
if (state.jamStart) gotJams(...state.jamStart); // the welcome came while this file was loading
