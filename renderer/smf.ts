// Standard MIDI Files (.mid), our own, written from the public SMF 1.0 specification (the MIDI Association's "Standard
// MIDI Files 1.0"): the jam room's MIDI import and export. A page module Node requires too (smf.test.js).
// Notes come out as the jam room keeps them (rules.js notesOf): a flat [t, dur, key, vel, …] in ticks at SMF_PPQ (480)
// a beat, sorted by t then key.
const SMF_PPQ = 480,
  SMF_MAX = 2 ** 20,
  SMF_NOTES = 4096; // rules.js JAM.PPQ and JAM.NOTES (shared.test.js); files over 1 MB are refused

// parseMid(bytes) → { bpm?, beats?, parts: [{ name, channel (0–15), notes }], dropped } or throws an Error saying why.
// Format 0 and 1 (2, a set of separate patterns, is refused), running status, a note-on with velocity 0 as a note-off,
// the sustain pedal (CC 64) folded into note lengths; tempo and time signature: the first of each. A part is one track's
// notes on one channel (a format 0 file holds every channel in one track). dropped: what a region can't keep (pitch bend,
// other controllers, aftertouch, program changes), for the status line.
type Part = { name: string; channel: number; notes: number[] };
type Parsed = { bpm?: number; beats?: number; parts: Part[]; dropped: Set<string> };
function parseMid(bytes: Uint8Array | ArrayBuffer): { bpm?: number; beats?: number; parts: Part[]; dropped: string[] } {
  const b = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  if (b.length > SMF_MAX) throw new Error('That MIDI file is over 1 MB.');
  const str = (at: number) => String.fromCharCode(b[at], b[at + 1], b[at + 2], b[at + 3]);
  const u32 = (at: number) => ((b[at] << 24) >>> 0) + (b[at + 1] << 16) + (b[at + 2] << 8) + b[at + 3];
  const u16 = (at: number) => (b[at] << 8) + b[at + 1];
  const cut = () => new Error('That MIDI file is cut short.');
  if (b.length < 14 || str(0) !== 'MThd') throw new Error('Not a MIDI file.');
  const hlen = u32(4),
    format = u16(8),
    ntrks = u16(10),
    division = u16(12);
  if (hlen < 6 || 8 + hlen > b.length) throw cut();
  if (format > 2) throw new Error('Not a MIDI file.');
  if (format === 2) throw new Error("Type 2 MIDI files (separate patterns) aren't supported.");
  if (division & 0x8000) throw new Error("MIDI files timed in SMPTE frames aren't supported.");
  if (!division) throw new Error('That MIDI file is damaged.');
  const scale = (t: number) => Math.round((t * SMF_PPQ) / division);
  const out: Parsed = { parts: [], dropped: new Set() };
  let at = 8 + hlen;
  for (let k = 0; k < ntrks; k++) {
    if (at + 8 > b.length) throw cut();
    const len = u32(at + 4),
      end = at + 8 + len;
    if (end > b.length) throw cut();
    if (str(at) === 'MTrk') smfTrack(b, at + 8, end, out, scale);
    else k--; // an unknown chunk: skipped (the spec says to), not a track
    at = end;
  }
  return { ...out, dropped: [...out.dropped] };
}
function smfTrack(b: Uint8Array, at: number, end: number, out: Parsed, scale: (t: number) => number) {
  const cut = () => new Error('That MIDI file is cut short.');
  const vlq = () => {
    // a variable-length quantity: at most 4 bytes
    let v = 0;
    for (let i = 0; i < 4; i++) {
      if (at >= end) throw cut();
      const x = b[at++];
      v = v * 128 + (x & 0x7f);
      if (!(x & 0x80)) return v;
    }
    throw new Error('That MIDI file is damaged.');
  };
  // (ch, key) -> starts; ch -> key -> notes the pedal holds (a queue per key: O(1) per note-on); ch -> its note-ons
  type On = { t: number; vel: number };
  const open = new Map<number, On[]>(),
    held = new Map<number, Map<number, On[]>>(),
    notes = new Map<number, number[][]>(),
    down = new Set<number>(),
    count = new Map<number, number>();
  let t = 0,
    status = 0,
    name = '';
  const add = (ch: number, key: number, start: number, vel: number, stop: number) => {
    if (!notes.has(ch)) notes.set(ch, []);
    notes.get(ch)!.push([start, stop, key, vel]);
  };
  const off = (ch: number, key: number) => {
    const q = open.get(ch * 128 + key);
    const n = q?.shift();
    if (!n) return; // an off with no on: ignored
    if (down.has(ch)) {
      // the pedal holds it
      if (!held.has(ch)) held.set(ch, new Map());
      const h = held.get(ch)!;
      if (!h.has(key)) h.set(key, []);
      h.get(key)!.push(n);
    } else add(ch, key, n.t, n.vel, t);
  };
  const pedalUp = (ch: number) => {
    down.delete(ch);
    for (const [key, q] of held.get(ch) ?? []) for (const n of q) add(ch, key, n.t, n.vel, t);
    held.delete(ch);
  };
  while (at < end) {
    t += vlq();
    if (at >= end) throw cut();
    let s = b[at];
    if (s & 0x80) at++;
    else if (status)
      s = status; // running status: the last channel message's status again
    else throw new Error('That MIDI file is damaged.');
    if (s === 0xff) {
      // meta: type, length, data (running status is kept past it: a valid file never needs that, some broken ones do)
      if (at >= end) throw cut();
      const type = b[at++],
        len = vlq();
      if (at + len > end) throw cut();
      const d = b.subarray(at, at + len);
      at += len;
      if (type === 0x2f) break; // end of track
      if (type === 0x03 && !name)
        name = new TextDecoder()
          .decode(d)
          .replace(/[\0-\x1f]+/g, ' ')
          .trim();
      if (type === 0x51 && len === 3) {
        // the first tempo is the song's; a region can't follow later changes
        const bpm = 60e6 / ((d[0] << 16) + (d[1] << 8) + d[2]);
        if (out.bpm === undefined) out.bpm = bpm;
        else if (bpm !== out.bpm) out.dropped.add('tempo changes');
      }
      if (type === 0x58 && len >= 2 && out.beats === undefined) out.beats = d[0];
      continue;
    }
    if (s === 0xf0 || s === 0xf7) {
      const len = vlq();
      if (at + len > end) throw cut();
      at += len;
      continue;
    } // sysex: skipped
    if (s >= 0xf0) throw new Error('That MIDI file is damaged.'); // system messages don't belong in a file
    status = s;
    const kind = s >> 4,
      ch = s & 15,
      n = kind === 0xc || kind === 0xd ? 1 : 2;
    if (at + n > end) throw cut();
    const d1 = b[at],
      d2 = b[at + 1];
    at += n;
    if ((d1 | (n === 2 ? d2 : 0)) & 0x80) throw new Error('That MIDI file is damaged.');
    if (kind === 0x9 && d2 > 0) {
      const id = ch * 128 + d1,
        c = (count.get(ch) ?? 0) + 1;
      // each note-on is one note: refused as it parses, before a hostile file's notes pile up
      if (c > SMF_NOTES) throw new Error(`${name || 'A track'} has ${c} notes: a region holds ${SMF_NOTES}.`);
      count.set(ch, c);
      const was = held.get(ch)?.get(d1)?.shift();
      if (was) add(ch, d1, was.t, was.vel, t); // struck again under the pedal: the old one ends
      if (!open.has(id)) open.set(id, []);
      open.get(id)!.push({ t, vel: d2 });
    } else if (kind === 0x8 || kind === 0x9) off(ch, d1);
    else if (kind === 0xb && d1 === 64) {
      if (d2 >= 64) down.add(ch);
      else pedalUp(ch);
    }
    // what a region can't keep (channel mode messages, all notes off and the like, have nothing to keep)
    else if (!(kind === 0xb && d1 >= 120)) out.dropped.add(kind === 0xe ? 'pitch bend' : kind === 0xb ? 'controllers' : kind === 0xc ? 'program changes' : 'aftertouch');
  }
  for (const ch of down) pedalUp(ch); // held to the end of the track
  for (const [id, q] of open) for (const n of q) add(id >> 7, id & 127, n.t, n.vel, t); // never let go: to the end
  for (const [ch, list] of notes) {
    const flat = list
      .map(([a, z, key, vel]) => [scale(a), Math.max(1, scale(z) - scale(a)), key, vel])
      .sort((x, y) => x[0] - y[0] || x[2] - y[2])
      .flat();
    out.parts.push({ name, channel: ch, notes: flat });
  }
}

// writeMid(parts, bpm, beats) → a format 1 file (Uint8Array): a tempo track (tempo, time signature), then a track per part
// ({ name, notes, channel? }: notes as above, at SMF_PPQ), its notes on its channel (default 0; 9 for drums).
function writeMid(parts: { name?: string; notes: number[]; channel?: number }[], bpm: number, beats: number) {
  const out: number[] = [];
  const u32 = (v: number) => [v >>> 24, (v >> 16) & 255, (v >> 8) & 255, v & 255];
  const vlq = (v: number) => {
    const o = [v & 127];
    while ((v = Math.floor(v / 128))) o.unshift((v & 127) | 128);
    return o;
  };
  const chunk = (events: [number, number[]][]) => {
    // [t, bytes] sorted: offs before ons at one tick (a repeated note sounds again)
    const body: number[] = [];
    let now = 0;
    for (const [t, bytes] of events) {
      body.push(...vlq(t - now), ...bytes);
      now = t;
    }
    body.push(...vlq(0), 0xff, 0x2f, 0);
    out.push(...[0x4d, 0x54, 0x72, 0x6b], ...u32(body.length), ...body); // MTrk
  };
  const name = (s?: string): [number, number[]][] => {
    const d = new TextEncoder().encode([...(s ?? '')].slice(0, 31).join(''));
    return d.length ? [[0, [0xff, 0x03, d.length, ...d]]] : [];
  }; // ≤ 124 bytes: a one-byte length, no character cut
  out.push(0x4d, 0x54, 0x68, 0x64, ...u32(6), 0, 1, 0, parts.length + 1, SMF_PPQ >> 8, SMF_PPQ & 255); // MThd: format 1, PPQ
  const us = Math.round(60e6 / bpm);
  chunk([
    [0, [0xff, 0x51, 3, us >> 16, (us >> 8) & 255, us & 255]],
    [0, [0xff, 0x58, 4, beats, 2, 24, 8]]
  ]); // tempo; beats/4
  for (const p of parts) {
    const ch = p.channel ?? 0,
      ev: [number, number[], number][] = [],
      last = new Map<number, { t: number; key: number; end: number }>(); // key -> its note sounding, ended at the next strike of that key
    const off = (n: { key: number; end: number }) => ev.push([n.end, [0x80 | ch, n.key, 64], 0]);
    for (let i = 0; i < p.notes.length; i += 4) {
      // sorted by t
      const [t, dur, key, vel] = p.notes.slice(i, i + 4),
        was = last.get(key);
      if (was?.t === t) continue; // the same key twice on one tick: one note
      if (was) off({ ...was, end: Math.min(was.end, t) });
      ev.push([t, [0x90 | ch, key, vel], 1]);
      last.set(key, { t, key, end: t + dur });
    }
    for (const n of last.values()) off(n);
    chunk([...name(p.name), ...ev.sort((a, z) => a[0] - z[0] || a[2] - z[2]).map(([t, bytes]): [number, number[]] => [t, bytes])]);
  }
  return new Uint8Array(out);
}

export { SMF_MAX, parseMid, writeMid, SMF_PPQ, SMF_NOTES };
