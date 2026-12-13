/* global state, send, el, $, colorOf, urlFor, roomId, amAdmin, ask, setIcon, desktop, phoneLayout, openDrawer, myName, JamAudio */
// ---------- jam room: songs friends build on their own time (rules.js jamChange). Anyone makes a song, uploads a backing
// track and records takes over it; everyone in the room sees the song change live and plays the mix. The desktop app
// records, uploads and edits; the web app (phones) only listens. Audio goes over HTTP (an upload ticket from the
// socket, then POST …/jam/<ticket>; GET …/jam/blob/<id>?key=<welcome.jamKey>), metadata over the socket:
// welcome.jams, {t:'jams'}, {t:'jamSong'}, {t:'jamTicket'}. Playback: one AudioContext (48 kHz, your chosen output),
// each blob decoded once, an AudioBufferSourceNode per part through a GainNode per part.
const JAM_FILE_MAX = 20 * 2 ** 20; // rules.js JAM.FILE_MAX
const HEAD_W = 240; // the track names column (computers), as in style.css
const jam = {
  list: [], key: null, openId: null, song: null,
  ctx: null, master: null, clickGain: null, clicks: null, gains: new Map(), worklet: null,
  buffers: new Map(), // blob id -> Promise<AudioBuffer>, decoded once
  peaks: new Map(), // blob id -> loudest sample per 5 ms (the waveform)
  fetches: 0, // downloads from the room server (tests: a reopened song comes from the local cache)
  pps: phoneLayout.matches ? 24 : 40, pos: 0, playing: null, timer: 0,
  click: localStorage.jamClick === 'on', snap: true, solo: new Set(),
  rec: null, take: null, calibrating: false, reqs: new Map(), nextReq: 1, encoded: null, rows: new Map(),
};
const beatLen = () => 60 / (jam.song?.bpm ?? 120);
const barLen = () => 4 * beatLen(); // 4/4
const parts = () => (jam.song ? [jam.song.backing, ...jam.song.tracks].filter(Boolean) : []);
const takePart = () => jam.take && { id: 'take', label: 'Your new take', by: myName(), offset: jam.take.offset, dur: jam.take.buffer.duration, gain: 1, muted: false };
const songEnd = () => Math.max(0, ...[...parts(), takePart()].filter(Boolean).map((t) => t.offset + t.dur));
const httpBase = () => urlFor(state.address).replace(/^ws/, 'http'); // wss://…/room/x -> https://…/room/x; ws://ip:7777 -> http://ip:7777
const jamStatus = (text) => { $('jam-status').textContent = text; };
const chansOf = (buf) => Array.from({ length: buf.numberOfChannels }, (_, k) => buf.getChannelData(k));

// ---------- the list (sidebar; phones: a row on the Chat tab), with a dot on songs changed since you last opened them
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
  const seen = seenAll();
  $('jams').replaceChildren(...jam.list.map((s) => {
    const b = el('button', { type: 'button', className: 'channel jam-song', title: `${s.bpm} BPM · ${s.trackCount} take${s.trackCount === 1 ? '' : 's'} · by ${s.by}` },
      el('span', { className: 'jam-song-name', textContent: `♫ ${s.name}` }), el('span', { className: 'jam-count', textContent: String(s.trackCount) }));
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
  if (jam.openId !== id) { resetGains(); jam.solo.clear(); jam.pos = 0; jam.rows.clear(); $('jam-rows').replaceChildren(); }
  // decoded audio is ~23 MB a stereo minute: keep only the last song's (every song's could run a phone tab out of memory)
  if (jam.decodedFor !== id) { jam.buffers.clear(); jam.decodedFor = id; }
  jam.openId = id;
  jam.song = song;
  openDrawer(false); // phones: the list was in the drawer
  if (!$('jam-dialog').open) { $('jam-dialog').showModal(); $('jam-play').focus(); } // not the name: it would stop updating
  $('jam-warn').hidden = !(desktop && state.inVoice);
  jamStatus('');
  if (song) { markSeen(song); renderSong(); } else {
    $('jam-name').value = jam.list.find((s) => s.id === id)?.name ?? '';
    send({ t: 'jam', do: 'open', song: id });
  }
  if (desktop) fillInputs();
  paintTransport();
  renderJams();
}
function closeSong() {
  if (jam.take || jam.rec) return ask('Throw away your new take?', 'Discard', () => { discardTake(); $('jam-dialog').close(); });
  $('jam-dialog').close();
}
$('jam-close').onclick = closeSong;
$('jam-dialog').addEventListener('cancel', (e) => { e.preventDefault(); closeSong(); }); // Escape
$('jam-dialog').addEventListener('close', () => {
  if ($('jam-dialog').open) return; // the close event comes later: the song was opened again meanwhile
  stopPlayback();
  if (jam.rec) stopRecording(true);
  jam.take = null;
  jam.openId = jam.song = null;
  renderJams();
});
function gotJamSong({ song, from, created }) {
  if (from === state.me && !song.deleted) markSeen(song);
  if (created && from === state.me) return openSong(song.id, song);
  if (song.id !== jam.openId) return;
  if (song.deleted) {
    jam.take = null;
    $('jam-dialog').close();
    return;
  }
  const placed = (s) => JSON.stringify(s && [s.backing, ...s.tracks].filter(Boolean).map((t) => [t.blob, t.offset]));
  const moved = placed(jam.song) !== placed(song);
  jam.song = song;
  markSeen(song);
  renderSong();
  if (jam.playing && moved && !jam.rec) play(nowPos()); // someone moved, added or removed a part: reschedule
  else applyGains();
}
$('jam-name').onchange = () => desktop && jam.song && send({ t: 'jam', do: 'edit', song: jam.song.id, name: $('jam-name').value });
$('jam-bpm').onchange = () => desktop && jam.song && send({ t: 'jam', do: 'edit', song: jam.song.id, bpm: Number($('jam-bpm').value) });
$('jam-delete').onclick = () => jam.song && ask(`Delete “${jam.song.name}” and all its takes, for everyone?`, 'Delete song', () => send({ t: 'jam', do: 'delsong', song: jam.song.id }));
const edit = (t, change) => send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, ...change });
const mayDelete = (t) => desktop && (t.by === myName() || amAdmin());

function renderSong() {
  const s = jam.song;
  if (!s) return;
  if (document.activeElement !== $('jam-name')) $('jam-name').value = s.name;
  if (document.activeElement !== $('jam-bpm')) $('jam-bpm').value = s.bpm;
  $('jam-name').readOnly = $('jam-bpm').readOnly = !desktop;
  $('jam-delete').hidden = !mayDelete(s);
  const box = $('jam-tracks');
  const head = phoneLayout.matches ? 0 : HEAD_W;
  const len = Math.max(30, songEnd() + 2 * barLen(), (box.clientWidth - head) / jam.pps);
  box.style.setProperty('--lane', `${Math.ceil(len * jam.pps)}px`);
  box.style.setProperty('--beat', `${beatLen() * jam.pps}px`);
  box.style.setProperty('--bar', `${barLen() * jam.pps}px`);
  box.style.setProperty('--view', `${box.clientWidth}px`);
  const every = [1, 2, 4, 8, 16].find((n) => n * barLen() * jam.pps >= 36) ?? 32; // bar numbers that fit
  $('jam-ruler').replaceChildren(...Array.from({ length: Math.ceil(len / barLen() / every) }, (_, i) => {
    const sp = el('span', { textContent: String(i * every + 1) });
    sp.style.left = `${i * every * barLen() * jam.pps}px`;
    return sp;
  }));
  const all = [...(s.backing ? [[s.backing, 'backing']] : []), ...s.tracks.map((t) => [t]), ...(jam.take ? [[takePart(), 'take']] : [])];
  const rows = all.map(([t, kind]) => {
    const key = JSON.stringify([t, kind, jam.pps, jam.solo.has(t.id), mayDelete(t), jam.take?.saving]);
    const had = jam.rows.get(t.id);
    if (had && (had.key === key || had.row.contains(document.activeElement))) return had.row; // keep a row being typed in
    const row = trackRow(t, kind);
    jam.rows.set(t.id, { key, row });
    return row;
  });
  for (const id of jam.rows.keys()) if (!all.some(([t]) => t.id === id)) jam.rows.delete(id);
  if (!rows.length) rows.push(el('p', { className: 'jam-empty', textContent: desktop ? 'Upload a backing track or press Record to start.' : 'Nothing recorded yet.' }));
  if (rows.some((r, i) => $('jam-rows').children[i] !== r) || $('jam-rows').children.length !== rows.length) $('jam-rows').replaceChildren(...rows);
  paintHead();
}
function trackRow(t, kind) {
  const take = kind === 'take', color = colorOf(t.by);
  const label = el('input', { className: 'jam-label', value: t.label, maxLength: 40, readOnly: !desktop || take, autocomplete: 'off' });
  label.setAttribute('aria-label', `Name of ${t.label}`);
  label.onchange = () => edit(t, { label: label.value });
  const who = el('span', { className: 'jam-who', textContent: kind === 'backing' ? `backing · ${t.by}` : t.by });
  const ctl = el('div', { className: 'jam-ctl' });
  if (desktop && !take) {
    const gain = el('input', { type: 'range', min: 0, max: 150, step: 5, value: Math.round(t.gain * 100), title: 'Volume (for everyone)' });
    gain.setAttribute('aria-label', `Volume of ${t.label}`);
    gain.oninput = () => { t.gain = gain.value / 100; applyGains(); };
    gain.onchange = () => edit(t, { gain: gain.value / 100 });
    const mute = el('button', { type: 'button', className: 'jam-tog m', textContent: 'M', title: 'Mute (for everyone)' });
    mute.setAttribute('aria-pressed', t.muted);
    mute.setAttribute('aria-label', `Mute ${t.label}`);
    mute.onclick = () => edit(t, { muted: !t.muted });
    ctl.append(gain, mute);
  }
  const solo = el('button', { type: 'button', className: 'jam-tog s', textContent: 'S', title: 'Solo (only for you)' });
  solo.setAttribute('aria-pressed', jam.solo.has(t.id));
  solo.setAttribute('aria-label', `Solo ${t.label}`);
  solo.onclick = () => { jam.solo.has(t.id) ? jam.solo.delete(t.id) : jam.solo.add(t.id); applyGains(); renderSong(); };
  ctl.append(solo);
  if (take) {
    const keep = el('button', { type: 'button', className: 'jam-keep', textContent: jam.take.saving ? 'Saving…' : 'Keep', disabled: !!jam.take.saving });
    const drop = el('button', { type: 'button', className: 'jam-discard', textContent: 'Discard', disabled: !!jam.take.saving });
    keep.onclick = keepTake;
    drop.onclick = discardTake;
    ctl.append(keep, drop);
  } else if (mayDelete(t)) {
    const del = el('button', { type: 'button', className: 'jam-del', textContent: '×', title: kind === 'backing' ? 'Delete the backing track' : 'Delete this take' });
    del.setAttribute('aria-label', `Delete ${t.label}`);
    del.onclick = () => ask(`Delete “${t.label}” for everyone?`, 'Delete', () => send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id }));
    ctl.append(del);
  }
  const cell = el('div', { className: 'jam-head-cell' }, el('div', { className: 'jam-title' }, label, who), ctl);
  const canvas = el('canvas');
  const clip = el('div', { className: 'jam-clip', title: desktop && !take ? 'Drag to move (snaps to beats unless you hold Alt or Shift)' : '' }, canvas);
  clip.style.left = `${t.offset * jam.pps}px`;
  clip.style.width = `${Math.max(2, t.dur * jam.pps)}px`;
  const lane = el('div', { className: 'jam-lane' }, clip);
  lane.onpointerdown = (e) => e.target === lane && seekAt(e, lane);
  if (desktop && !take) draggable(clip, t, lane);
  else clip.onpointerdown = (e) => seekAt(e, lane);
  const row = el('div', { className: `jam-row${take ? ' jam-take' : ''}${t.muted ? ' muted' : ''}` }, cell, lane);
  row.dataset.id = t.id;
  row.style.setProperty('--c', color);
  if (take) drawWave(canvas, jam.take.peaks, t.dur, color);
  else {
    drawWave(canvas, jam.peaks.get(t.blob), t.dur, color);
    if (!jam.peaks.has(t.blob)) bufferOf(t.blob).then(() => drawWave(canvas, jam.peaks.get(t.blob), t.dur, color)).catch((e) => jamStatus(`Couldn't load “${t.label}”: ${e.message}`));
  }
  return row;
}
// The waveform: the loudest sample per pixel column, mirrored around the middle
function drawWave(canvas, peaks, dur, color) {
  const w = Math.max(2, dur * jam.pps), h = 52, dpr = devicePixelRatio || 1;
  canvas.width = Math.min(16000, Math.round(w * dpr)); // past that it's stretched (a very long take, zoomed in)
  canvas.height = h * dpr;
  canvas.style.width = `${w}px`;
  if (!peaks) return;
  const g = canvas.getContext('2d');
  g.fillStyle = color;
  const per = peaks.length / canvas.width, mid = canvas.height / 2;
  for (let x = 0; x < canvas.width; x++) {
    let a = 0;
    for (let i = Math.floor(x * per), end = Math.max(i + 1, Math.floor((x + 1) * per)); i < end && i < peaks.length; i++) a = Math.max(a, peaks[i]);
    const y = Math.max(dpr / 2, Math.min(1, a) * mid * 0.95);
    g.fillRect(x, mid - y, 1, 2 * y);
  }
}
function seekAt(e, lane) {
  const pos = Math.max(0, (e.clientX - lane.getBoundingClientRect().left) / jam.pps);
  if (jam.rec) return;
  if (jam.playing) play(pos); else { jam.pos = pos; paintHead(); }
}
$('jam-ruler').onpointerdown = (e) => seekAt(e, $('jam-ruler'));
// Drag a part sideways: its offset for everyone. Snapping moves it by whole beats, so a take keeps its own timing.
function draggable(clip, t, lane) {
  clip.onpointerdown = (e) => {
    if (e.button !== 0) return;
    try { clip.setPointerCapture(e.pointerId); } catch {}
    const x0 = e.clientX, o0 = t.offset;
    let moved = false;
    clip.onpointermove = (ev) => {
      if (!moved && Math.abs(ev.clientX - x0) < 3) return;
      moved = true;
      const dx = (ev.clientX - x0) / jam.pps;
      const free = !jam.snap || ev.altKey || ev.shiftKey;
      t.offset = Math.min(3600, Math.max(-30, o0 + (free ? dx : Math.round(dx / beatLen()) * beatLen())));
      clip.style.left = `${t.offset * jam.pps}px`;
    };
    clip.onpointerup = clip.onpointercancel = () => {
      clip.onpointermove = clip.onpointerup = clip.onpointercancel = null;
      if (!moved) return seekAt(e, lane);
      t.offset = Math.round(t.offset * 1000) / 1000;
      edit(t, { offset: t.offset });
      if (jam.playing) play(nowPos());
    };
  };
}

// ---------- sound: download (desktop: kept in a local cache), decode, play
// The desktop app keeps each download in its profile's Cache Storage (blob ids are never reused), so a song reopens
// without downloading. shortcut: never evicted (Chromium evicts under disk pressure); prune by the room's songs if it grows.
const CACHE = 'https://jam.invalid/';
const jamCache = () => (desktop && window.caches ? caches.open('jam').catch(() => null) : Promise.resolve(null));
async function cacheBytes(blob, bytes) { (await jamCache())?.put(CACHE + blob, new Response(bytes.slice(0))).catch(() => {}); }
async function loadBytes(blob) {
  const hit = await (await jamCache())?.match(CACHE + blob);
  if (hit) return hit.arrayBuffer();
  jam.fetches++;
  const res = await fetch(`${httpBase()}/jam/blob/${encodeURIComponent(blob)}?key=${encodeURIComponent(jam.key ?? '')}`);
  if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error ?? `download failed (${res.status})`);
  const bytes = await res.arrayBuffer();
  cacheBytes(blob, bytes);
  return bytes;
}
function bufferOf(blob) {
  if (!jam.buffers.has(blob)) {
    const p = loadBytes(blob).then((bytes) => ctxOf().decodeAudioData(bytes)).then((buf) => {
      jam.peaks.set(blob, JamAudio.peaks(chansOf(buf), buf.sampleRate));
      return buf;
    });
    p.catch(() => jam.buffers.delete(blob)); // a later render tries again
    jam.buffers.set(blob, p);
  }
  return jam.buffers.get(blob);
}
function clickBuffer(ctx, freq) { // a short decaying sine: the metronome, the count-in and calibration
  const n = Math.round(ctx.sampleRate * 0.03), buf = new AudioBuffer({ length: n, sampleRate: ctx.sampleRate }), d = buf.getChannelData(0);
  for (let i = 0; i < n; i++) d[i] = Math.sin((2 * Math.PI * freq * i) / ctx.sampleRate) * Math.exp(-i / (ctx.sampleRate * 0.004)) * 0.9;
  return buf;
}
function ctxOf() {
  if (!jam.ctx) {
    jam.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 }); // Opus' rate: takes encode without resampling
    jam.master = new GainNode(jam.ctx);
    jam.master.connect(jam.ctx.destination);
    jam.clickGain = new GainNode(jam.ctx, { gain: 0.5 });
    jam.clickGain.connect(jam.master);
    jam.clicks = [clickBuffer(jam.ctx, 1760), clickBuffer(jam.ctx, 1320)]; // the bar's first beat, the others
  }
  if (state.outputId && jam.ctx.sinkId !== state.outputId) jam.ctx.setSinkId?.(state.outputId).catch(() => {}); // like friends' voices
  return jam.ctx;
}
function gainOf(id) {
  if (!jam.gains.has(id)) { const g = new GainNode(ctxOf()); g.connect(jam.master); jam.gains.set(id, g); }
  return jam.gains.get(id);
}
function resetGains() { jam.gains.forEach((g) => g.disconnect()); jam.gains.clear(); }
function applyGains() {
  if (!jam.ctx) return;
  for (const t of [...parts(), takePart()].filter(Boolean)) {
    const on = !t.muted && (!jam.solo.size || jam.solo.has(t.id));
    gainOf(t.id).gain.setTargetAtTime(on ? t.gain : 0, jam.ctx.currentTime, 0.01);
  }
}
const nowPos = () => (jam.playing ? jam.playing.from + Math.max(0, jam.ctx.currentTime - jam.playing.t0) : jam.pos);
// Play from song position `from`, starting at AudioContext time t0 (recording passes one a bar later, for the count-in)
async function play(from = jam.pos, t0) {
  const ctx = ctxOf();
  await ctx.resume();
  stopPlayback();
  const p = jam.playing = { from, t0: t0 ?? ctx.currentTime + 0.08, sources: [], beat: Math.ceil(from / beatLen() - 1e-6) };
  applyGains();
  for (const t of parts()) bufferOf(t.blob).then((buf) => schedule(p, t.id, t.offset, buf)).catch(() => {});
  if (jam.take) schedule(p, 'take', jam.take.offset, jam.take.buffer);
  jam.timer = setInterval(tick, 25);
  tick();
  requestAnimationFrame(frame);
  paintTransport();
}
function schedule(p, id, offset, buf) {
  if (jam.playing !== p) return; // stopped (or restarted) before this part finished loading
  const at = Math.max(offset, p.from, nowPos() + 0.05); // the song position this part starts playing from
  if (at >= offset + buf.duration) return;
  const src = new AudioBufferSourceNode(jam.ctx, { buffer: buf });
  src.connect(gainOf(id));
  src.start(p.t0 + (at - p.from), at - offset);
  p.sources.push(src);
}
function clickAt(p, at, first) {
  const src = new AudioBufferSourceNode(jam.ctx, { buffer: jam.clicks[first ? 0 : 1] });
  src.connect(jam.clickGain);
  src.start(at);
  p.sources.push(src);
}
function stopPlayback() {
  const p = jam.playing;
  if (!p) return;
  jam.pos = Math.max(0, nowPos());
  jam.playing = null;
  clearInterval(jam.timer);
  p.sources.forEach((s) => { try { s.stop(); } catch {} s.disconnect(); });
  paintTransport();
  paintHead();
}
// Every 25 ms: the metronome's next clicks (scheduled 200 ms ahead), and the end of the song
function tick() {
  const p = jam.playing, ctx = jam.ctx;
  if (!p) return;
  for (let at; (at = p.t0 + (p.beat * beatLen() - p.from)) < ctx.currentTime + 0.2; p.beat++) if (jam.click && at >= ctx.currentTime) clickAt(p, at, p.beat % 4 === 0);
  if (!jam.rec && songEnd() > 0 && nowPos() > songEnd() + 0.3) { stopPlayback(); jam.pos = 0; paintHead(); }
}
function frame() {
  paintHead();
  if (jam.playing) requestAnimationFrame(frame);
}
const clock = (s) => `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, '0')}`;
function paintHead() {
  const pos = nowPos();
  $('jam-tracks').style.setProperty('--ph', `${pos * jam.pps}px`);
  const counting = jam.rec && jam.ctx.currentTime < jam.rec.t0;
  $('jam-time').textContent = clock(Math.max(0, pos));
  $('jam-bar').textContent = counting ? 'count-in' : `${Math.floor(pos / barLen()) + 1}.${Math.floor((pos % barLen()) / beatLen()) + 1}`;
  if (jam.rec) jamStatus(counting ? 'Count-in…' : `Recording · ${clock(pos - jam.rec.from)}`);
}
function paintTransport() {
  const playing = !!jam.playing;
  setIcon($('jam-play'), playing ? 'pause' : 'play', playing ? 'Pause' : 'Play');
  $('jam-play').disabled = !!jam.rec;
  $('jam-click').setAttribute('aria-pressed', jam.click);
  $('jam-snap').setAttribute('aria-pressed', jam.snap);
  $('jam-rec').setAttribute('aria-pressed', !!jam.rec);
  $('jam-rec').textContent = jam.rec ? 'Stop' : 'Record';
  $('jam-rec').disabled = !!jam.take || jam.calibrating;
}
$('jam-play').onclick = () => (jam.playing ? stopPlayback() : play());
$('jam-start').onclick = () => { const was = !!jam.playing; stopPlayback(); jam.pos = 0; paintHead(); if (was) play(0); };
$('jam-click').onclick = () => { jam.click = !jam.click; localStorage.jamClick = jam.click ? 'on' : 'off'; paintTransport(); };
$('jam-snap').onclick = () => { jam.snap = !jam.snap; paintTransport(); };
const zoom = (f) => { jam.pps = Math.min(200, Math.max(8, jam.pps * f)); renderSong(); };
$('jam-zoom-in').onclick = () => zoom(1.5);
$('jam-zoom-out').onclick = () => zoom(1 / 1.5);
addEventListener('resize', () => $('jam-dialog').open && renderSong());

// ---------- recording (desktop): an input and its channel (interfaces put a guitar on input 1 or 2), no voice
// processing, a bar of clicks, then the mix plays while an AudioWorklet (jam-worklet.js) records with exact frame times.
function jamInput() { try { return { deviceId: '', channel: 'both', ...JSON.parse(localStorage.jamInput ?? '{}') }; } catch { return { deviceId: '', channel: 'both' }; } }
async function fillInputs() {
  const saved = jamInput();
  const devices = (await navigator.mediaDevices?.enumerateDevices().catch(() => [])) ?? [];
  $('jam-input').replaceChildren(...devices.filter((d) => d.kind === 'audioinput').map((d) => new Option(d.label || 'Microphone', d.deviceId, false, d.deviceId === saved.deviceId)));
  $('jam-channel').value = saved.channel;
  paintLatency();
}
$('jam-input').onchange = $('jam-channel').onchange = () => {
  localStorage.jamInput = JSON.stringify({ deviceId: $('jam-input').value, channel: $('jam-channel').value });
  paintLatency();
};
// What a take is shifted back by: the time from the mix leaving the AudioContext to your playing coming back in.
// Calibrate measures it per input and output; otherwise the browser's own figures (often too low).
const calKey = () => `${$('jam-input').value}|${state.outputId ?? ''}`;
function calibrations() { try { return JSON.parse(localStorage.jamLatency ?? '{}'); } catch { return {}; } }
function latencyOf(track) {
  const cal = calibrations()[calKey()];
  if (Number.isFinite(cal)) return { s: cal, how: 'calibrated' };
  const ctx = ctxOf();
  return { s: ctx.baseLatency + (ctx.outputLatency || 0) + (track?.getSettings().latency ?? 0), how: 'estimated' };
}
function paintLatency() { const l = latencyOf(); $('jam-latency').textContent = `${Math.round(l.s * 1000)} ms latency, ${l.how}`; }
async function openInput() {
  const ctx = ctxOf();
  await ctx.resume();
  await (jam.worklet ??= ctx.audioWorklet.addModule('jam-worklet.js'));
  const id = $('jam-input').value;
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { ...(id && { deviceId: { exact: id } }), echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: { ideal: 2 } } });
  const src = ctx.createMediaStreamSource(stream);
  const node = new AudioWorkletNode(ctx, 'jam-recorder', { channelCount: 2, channelCountMode: 'explicit', outputChannelCount: [1] });
  const sink = new GainNode(ctx, { gain: 0 }); // the graph pulls the recorder through it; nothing is heard
  src.connect(node).connect(sink).connect(ctx.destination);
  const chunks = [];
  let done;
  const finished = new Promise((r) => { done = r; });
  node.port.onmessage = ({ data }) => (data.done ? done() : chunks.push(data));
  const track = stream.getAudioTracks()[0];
  return {
    chunks, track, mono: track.getSettings().channelCount === 1,
    async close() {
      node.port.postMessage('stop');
      await Promise.race([finished, new Promise((r) => setTimeout(r, 1000))]);
      stream.getTracks().forEach((t) => t.stop());
      [src, node, sink].forEach((n) => n.disconnect());
    },
  };
}
function pickChannels([l, r], channel, mono) {
  if (channel === 'left') return [l];
  if (channel === 'right') return [r];
  return mono || l.every((v, i) => v === r[i]) ? [l] : [l, r]; // a mono input fills both: keep one
}
async function record() {
  if (jam.rec) return stopRecording();
  if (!jam.song || jam.take) return;
  jamStatus('');
  $('jam-warn').hidden = !state.inVoice;
  let input;
  try { input = await openInput(); } catch (e) { return jamStatus(`Couldn't open the input: ${e.message}`); }
  fillInputs(); // device names show once the input is allowed
  const ctx = jam.ctx, from = jam.pos, bar = barLen();
  const t0 = ctx.currentTime + 0.2 + bar; // the take starts here, after a bar of clicks
  jam.rec = { input, from, t0 };
  await play(from, t0);
  for (let i = 0; i < 4; i++) clickAt(jam.playing, t0 - bar + i * beatLen(), i === 0);
  paintTransport();
}
async function stopRecording(discard) {
  const r = jam.rec;
  if (!r) return;
  const ctx = jam.ctx, end = Math.round(ctx.currentTime * ctx.sampleRate);
  const lat = latencyOf(r.input.track);
  jam.rec = null;
  stopPlayback();
  jam.pos = r.from;
  await r.input.close();
  paintTransport();
  paintHead();
  if (discard) return;
  const start = Math.round(r.t0 * ctx.sampleRate);
  if (end - start < ctx.sampleRate * 0.25) return jamStatus('Stopped before the take began.');
  const chans = pickChannels(JamAudio.assemble(r.input.chunks, start, end), $('jam-channel').value, r.input.mono);
  const buffer = new AudioBuffer({ numberOfChannels: chans.length, length: chans[0].length, sampleRate: ctx.sampleRate });
  chans.forEach((c, k) => buffer.copyToChannel(c, k));
  // what you played at frame t0 answered the mix as it sounded lat earlier: the take goes that much earlier in the song
  jam.take = { chans, buffer, offset: Math.round((r.from - lat.s) * 1000) / 1000, peaks: JamAudio.peaks(chans, ctx.sampleRate), latency: lat };
  jamStatus(`New take: ${buffer.duration.toFixed(1)} s, moved ${Math.round(lat.s * 1000)} ms earlier (${lat.how} latency). Play it with the song, then Keep or Discard.`);
  renderSong();
  paintTransport();
}
$('jam-rec').onclick = record;
function discardTake() {
  jam.take = null;
  if (jam.playing) play(nowPos());
  jamStatus('');
  renderSong();
  paintTransport();
}
async function keepTake() {
  const take = jam.take;
  if (!take || take.saving) return;
  take.saving = true;
  renderSong();
  try {
    jamStatus('Encoding…');
    const { bytes, kind } = await encode(take.chans, take.buffer.sampleRate);
    jam.encoded = kind;
    if (bytes.length > JAM_FILE_MAX) throw new Error('That take is over 20 MB. Record a shorter one.');
    jamStatus('Uploading…');
    const blob = await upload('take', bytes, { label: `Take ${jam.song.tracks.length + 1}`, offset: take.offset, dur: take.buffer.duration });
    jam.buffers.set(blob, Promise.resolve(take.buffer));
    jam.peaks.set(blob, take.peaks);
    cacheBytes(blob, bytes);
    if (jam.take === take) jam.take = null;
    jamStatus('');
  } catch (e) {
    take.saving = false;
    jamStatus(e.message);
  }
  renderSong();
  paintTransport();
}
// Opus (WebCodecs) in an Ogg file, ~160 kbps mono / 256 kbps stereo; 16-bit WAV where there's no Opus encoder
async function encode(chans, rate) {
  const channels = chans.length, n = chans[0].length;
  const config = { codec: 'opus', sampleRate: rate, numberOfChannels: channels, bitrate: channels > 1 ? 256000 : 160000 };
  if (rate === 48000 && window.AudioEncoder && (await AudioEncoder.isConfigSupported(config).catch(() => null))?.supported) {
    try {
      const packets = [];
      let head = null, failed = null;
      const enc = new AudioEncoder({
        output: (chunk, meta) => {
          const data = new Uint8Array(chunk.byteLength);
          chunk.copyTo(data);
          packets.push({ data, samples: Math.round(((chunk.duration ?? 20000) * 48000) / 1e6) });
          const d = meta?.decoderConfig?.description; // Chromium's OpusHead, with the encoder's pre-skip
          if (d && !head) head = ArrayBuffer.isView(d) ? new Uint8Array(d.buffer, d.byteOffset, d.byteLength) : new Uint8Array(d);
        },
        error: (e) => { failed = e; },
      });
      enc.configure(config);
      for (let i = 0; i < n; i += 4800) {
        const len = Math.min(4800, n - i), data = new Float32Array(len * channels);
        chans.forEach((c, k) => data.set(c.subarray(i, i + len), k * len));
        const frame = new AudioData({ format: 'f32-planar', sampleRate: rate, numberOfFrames: len, numberOfChannels: channels, timestamp: Math.round((i / rate) * 1e6), data });
        enc.encode(frame);
        frame.close();
      }
      await enc.flush();
      enc.close();
      if (!failed && packets.length) return { bytes: JamAudio.oggOpus(packets, { channels, samples: n, head }), kind: 'opus' };
    } catch {} // the WAV below
  }
  return { bytes: JamAudio.wav(chans, rate), kind: 'wav' };
}
// A ticket over the socket (the server checks size, room and member budgets, the ration), then the bytes over HTTP
async function upload(kind, bytes, meta) {
  const req = jam.nextReq++;
  const answer = new Promise((res, rej) => { jam.reqs.set(req, res); setTimeout(() => rej(new Error('The room server did not answer. Try again.')), 15000); });
  send({ t: 'jam', do: 'upload', song: jam.song.id, kind, size: bytes.byteLength, req, ...meta });
  const ticket = await answer.finally(() => jam.reqs.delete(req));
  if (ticket.error) throw new Error(ticket.error);
  // a bare byte body has no Content-Type, so the desktop app's file: page needs no CORS preflight
  const res = await fetch(`${httpBase()}/jam/${encodeURIComponent(ticket.ticket)}`, { method: 'POST', body: bytes });
  const out = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(out.error ?? `The upload failed (${res.status}).`);
  return out.blob;
}
function gotJamTicket(msg) { jam.reqs.get(msg.req)?.(msg); }
// A backing track: the file as it is (mp3, wav, ogg, m4a, flac), after checking that it decodes here
$('jam-backing').onclick = () => $('jam-backing-file').click();
$('jam-backing-file').onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = '';
  if (!file || !jam.song) return;
  if (file.size > JAM_FILE_MAX) return jamStatus('A backing track can be up to 20 MB.');
  try {
    jamStatus('Checking the file…');
    const bytes = new Uint8Array(await file.arrayBuffer());
    const buf = await ctxOf().decodeAudioData(bytes.slice().buffer).catch(() => { throw new Error("That file doesn't play here. Try mp3, wav, ogg, m4a or flac."); });
    jamStatus('Uploading…');
    const blob = await upload('backing', bytes, { label: file.name.replace(/\.[^.]+$/, ''), dur: buf.duration });
    jam.buffers.set(blob, Promise.resolve(buf));
    jam.peaks.set(blob, JamAudio.peaks(chansOf(buf), buf.sampleRate));
    cacheBytes(blob, bytes);
    jamStatus('');
    renderSong();
  } catch (err) { jamStatus(err.message); }
};
// Calibrate: five clicks out of your speakers (or a cable from output to input), found in the recording
$('jam-calibrate').onclick = async () => {
  if (jam.rec || jam.calibrating) return;
  stopPlayback();
  jam.calibrating = true;
  paintTransport();
  jamStatus('Calibrating: speakers up and the mic near them (or a cable from an output to this input)…');
  try {
    const input = await openInput();
    const ctx = jam.ctx;
    const at = Array.from({ length: 5 }, (_, i) => ctx.currentTime + 0.4 + i * 0.4);
    at.forEach((t) => { const s = new AudioBufferSourceNode(ctx, { buffer: jam.clicks[0] }); s.connect(jam.master); s.start(t); });
    await new Promise((r) => setTimeout(r, (at.at(-1) - ctx.currentTime + 0.5) * 1000));
    const end = Math.round(ctx.currentTime * ctx.sampleRate), start = Math.round((at[0] - 0.1) * ctx.sampleRate);
    await input.close();
    const rec = JamAudio.assemble(input.chunks, start, end)[$('jam-channel').value === 'right' ? 1 : 0];
    const d = JamAudio.clickDelay(rec, start, at.map((t) => Math.round(t * ctx.sampleRate)), ctx.sampleRate);
    if (d === null) throw new Error("Couldn't hear the clicks clearly. Turn the speakers up or hold the mic closer, then try again.");
    localStorage.jamLatency = JSON.stringify({ ...calibrations(), [calKey()]: d });
    jamStatus(`Calibrated: ${Math.round(d * 1000)} ms from the speakers back to this input.`);
  } catch (e) {
    jamStatus(e.message);
  } finally {
    jam.calibrating = false;
    paintTransport();
    paintLatency();
  }
};
if (state.jamStart) gotJams(...state.jamStart); // the welcome came while this file was loading
