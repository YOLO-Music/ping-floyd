// renderer/smf.ts: MIDI files built here byte by byte (from the SMF 1.0 spec), parsed and written back
const test = require('node:test');
const assert = require('node:assert');
const { parseMid, writeMid, SMF_PPQ } = require('../renderer/smf.ts');

const u32 = (v) => [v >>> 24, (v >> 16) & 255, (v >> 8) & 255, v & 255];
const head = (format, ntrks, ppq) => [...Buffer.from('MThd'), ...u32(6), 0, format, 0, ntrks, ppq >> 8, ppq & 255];
// a track of events [delta, ...bytes]: the delta as a variable-length quantity (an array: those bytes as they are)
const vlq = (v) => {
  const o = [v & 127];
  while ((v = Math.floor(v / 128))) o.unshift((v & 127) | 128);
  return o;
};
const trk = (...ev) => {
  const body = [...ev.flatMap(([d, ...rest]) => [...(Array.isArray(d) ? d : vlq(d)), ...rest]), 0, 0xff, 0x2f, 0];
  return [...Buffer.from('MTrk'), ...u32(body.length), ...body];
};
const mid = (...parts) => new Uint8Array(parts.flat());

test('a format 0 file: running status, a velocity-0 note-on as the note-off, tempo, meter and name metas, PPQ 96 rescaled to 480', () => {
  const file = mid(
    head(0, 1, 96),
    trk(
      [0, 0xff, 0x03, 4, ...Buffer.from('Beat')],
      [0, 0xff, 0x51, 3, 0x09, 0x27, 0xc0], // 600000 µs a beat: 100 BPM
      [0, 0xff, 0x58, 4, 3, 2, 24, 8], // 3/4
      [0, 0x99, 36, 100], // kick on channel 10
      [0, 42, 80], // running status: the hat at the same tick
      [48, 36, 0], // running status, velocity 0: the kick's off half a beat on
      [0, 42, 0],
      [48, 0x89, 38, 64], // an explicit note-off with no note on: ignored
      [0, 0x91, 60, 90],
      [96, 0x81, 60, 0] // channel 2: its own part
    )
  );
  const r = parseMid(file);
  assert.equal(SMF_PPQ, 480);
  assert.deepEqual([r.bpm, r.beats, r.dropped], [100, 3, []]);
  assert.deepEqual(r.parts, [
    { name: 'Beat', channel: 9, notes: [0, 240, 36, 100, 0, 240, 42, 80] },
    { name: 'Beat', channel: 1, notes: [480, 480, 60, 90] }
  ]);
});

test('a format 1 file: a tempo track, then a track each; unknown chunks skipped; notes sorted by time then key', () => {
  const file = mid(
    head(1, 3, 480),
    trk([0, 0xff, 0x51, 3, 0x07, 0xa1, 0x20]), // 120 BPM, no meter
    [...Buffer.from('XFIH'), ...u32(3), 1, 2, 3], // a chunk nobody knows
    trk([0, 0xff, 0x03, 4, ...Buffer.from('Bass')], [960, 0x90, 40, 100], [0, 0x90, 28, 100], [480, 0x80, 40, 0], [0, 0x80, 28, 0]),
    trk([0, 0xff, 0x03, 4, ...Buffer.from('Keys')], [0, 0x90, 64, 1], [[0x83, 0x60], 0x80, 64, 0])
  ); // a 2-byte delta: 480
  const r = parseMid(file);
  assert.deepEqual([r.bpm, r.beats], [120, undefined]);
  assert.deepEqual(
    r.parts.map((p) => [p.name, p.channel, p.notes]),
    [
      ['Bass', 0, [960, 480, 28, 100, 960, 480, 40, 100]],
      ['Keys', 0, [0, 480, 64, 1]]
    ]
  );
});

test('the sustain pedal (CC 64) lengthens notes; a re-strike under it ends the old one; bends and other controllers are dropped and said', () => {
  const r = parseMid(
    mid(
      head(0, 1, 480),
      trk(
        [0, 0xb0, 64, 127], // pedal down
        [0, 0x90, 60, 100],
        [240, 0x80, 60, 0], // let go at 240, held by the pedal
        [240, 0x90, 60, 90], // struck again at 480: the first ends there
        [0, 0xe0, 0, 64],
        [0, 0xb0, 1, 10],
        [0, 0xc0, 5], // a bend, the mod wheel, a program change
        [240, 0x80, 60, 0],
        [240, 0xb0, 64, 0], // pedal up at 960: the second ends there
        [0, 0x90, 62, 80], // never let go: to the end of the track
        [100, 0xb0, 123, 0] // all notes off (a mode message): nothing to keep, nothing dropped
      )
    )
  );
  assert.deepEqual(r.parts[0].notes, [0, 480, 60, 100, 480, 480, 60, 90, 960, 100, 62, 80]);
  assert.deepEqual(r.dropped.sort(), ['controllers', 'pitch bend', 'program changes']);
});

test('junk and cut-short files are refused with the reason; nothing throws anything else', () => {
  const good = mid(head(0, 1, 96), trk([0, 0x90, 60, 100], [96, 0x80, 60, 0]));
  const no = (bytes, re) => assert.throws(() => parseMid(bytes), re);
  no(new Uint8Array(0), /Not a MIDI file/);
  no(new TextEncoder().encode('RIFF....WAVEfmt '), /Not a MIDI file/);
  no(mid(head(2, 1, 96), trk()), /Type 2/);
  no(mid(head(0, 1, 0xe728), trk()), /SMPTE/);
  no(mid(head(0, 1, 0), trk()), /damaged/);
  no(mid(head(0, 1, 96), trk([0, 60, 100])), /damaged/); // a data byte with no status before it
  no(mid(head(0, 1, 96), trk([0, 0xf2, 0, 0])), /damaged/); // a system message
  no(mid(head(0, 1, 96), trk([[0xff, 0xff, 0xff, 0xff, 0x7f], 0x90, 60, 100])), /damaged/); // a 5-byte delta
  no(mid(head(0, 1, 96), trk([0, 0x90, 0x80, 100])), /damaged/);
  no(new Uint8Array(2 ** 20 + 1), /over 1 MB/);
  for (let n = 14; n < good.length - 4; n++) no(good.slice(0, n), /cut short/); // every cut inside the track (the end-of-track meta's own bytes aside)
  no(mid(head(0, 2, 96), trk()), /cut short/); // a track it promised
  const big = Array.from({ length: 4097 }, () => [0, 0x90, 60, 100, 1, 0x80, 60, 0]);
  no(mid(head(0, 1, 96), trk(...big)), /4097 notes: a region holds 4096/);
  // random bytes after a good header: refused or parsed, never another kind of error
  let seed = 1;
  const rnd = () => (seed = (seed * 1103515245 + 12345) % 2 ** 31) & 255;
  for (let k = 0; k < 500; k++) {
    const junk = mid(head(k & 1, 1, 96), [...Buffer.from('MTrk'), ...u32(40)], Array.from({ length: 40 }, rnd));
    try {
      parseMid(junk);
    } catch (e) {
      assert.match(e.message, /damaged|cut short|notes: a region/, e.stack);
    }
  }
});

test('a hostile ~1 MB file under the sustain pedal is refused at once; a big valid one parses quickly', () => {
  // one key struck n times, let go n times under the pedal (n held), then another key n times: each strike used to scan
  // every held note (and the cap came only after parsing): ~27 s on a 1 MB file
  const pile = (ch, n) => [[0, 0xb0 | ch, 64, 127], ...[60, 61].flatMap((key) => [...Array(n).fill([0, 0x90 | ch, key, 100]), ...Array(n).fill([0, 0x80 | ch, key, 0])])];
  const bigTrk = (ev) => {
    // trk() without spreading ~250k events into arguments
    const body = new Uint8Array(ev.length * 4 + 4);
    ev.forEach((e, i) => body.set(e, i * 4));
    body.set([0, 0xff, 0x2f, 0], ev.length * 4);
    return [...Buffer.from('MTrk'), ...u32(body.length), ...body];
  };
  const hostile = mid(head(0, 1, 96), bigTrk(pile(0, 60000)));
  assert.ok(hostile.length > 900000 && hostile.length < 2 ** 20, hostile.length);
  let t0 = performance.now();
  assert.throws(() => parseMid(hostile), /4097 notes: a region holds 4096/);
  assert.ok(performance.now() - t0 < 1000, `took ${performance.now() - t0} ms`);
  // every channel at the cap (2048 + 2048 notes each), the pedal held throughout: 65,536 notes
  const big = mid(head(0, 1, 96), bigTrk(Array.from({ length: 16 }, (_, ch) => pile(ch, 2048)).flat()));
  t0 = performance.now();
  const r = parseMid(big);
  assert.ok(performance.now() - t0 < 1000, `took ${performance.now() - t0} ms`);
  assert.deepEqual(
    r.parts.map((p) => p.notes.length / 4),
    Array(16).fill(4096)
  );
});

test('random bytes (a few hundred buffers, with and without a real header) only ever return or throw one of its own Errors', () => {
  let seed = 7;
  const rnd = () => (seed = (seed * 1103515245 + 12345) % 2 ** 31) >> 8;
  for (let k = 0; k < 400; k++) {
    const len = rnd() % 3000,
      body = Array.from({ length: len }, () => rnd() & 255);
    const bytes = k % 3 === 0 ? mid(body) : mid(head(rnd() % 2, 1 + (rnd() % 3), 1 + (rnd() % 960)), [...Buffer.from('MTrk'), ...u32(rnd() % (len + 8))], body);
    let r;
    try {
      r = parseMid(bytes);
    } catch (e) {
      assert.match(e.message, /Not a MIDI|damaged|cut short|notes: a region|Type 2|SMPTE/, e.stack);
      continue;
    }
    assert.ok(Array.isArray(r.parts));
  }
});

test('writeMid: format 1 at 480 PPQ, tempo and meter, a track per part on its channel; parsed back the same', () => {
  const parts = [
    { name: 'Drums', channel: 9, notes: [0, 120, 36, 100, 0, 120, 42, 70, 480, 120, 38, 110] },
    { name: 'Keys', notes: [0, 960, 60, 90, 960, 1, 60, 5, 200000, 300, 127, 127] }
  ];
  const bytes = writeMid(parts, 90, 7);
  assert.equal(Buffer.from(bytes.slice(0, 14)).toString('hex'), '4d546864000000060001000301e0');
  const r = parseMid(bytes);
  assert.deepEqual([Math.round(r.bpm * 1000) / 1000, r.beats], [90, 7]);
  assert.deepEqual(r.parts, [
    { name: 'Drums', channel: 9, notes: parts[0].notes },
    { name: 'Keys', channel: 0, notes: parts[1].notes }
  ]);
  assert.deepEqual(parseMid(writeMid([], 120, 4)).parts, []);
});

test('writeMid: a key struck again before it ends is let go there (one note per key at a time); a long name is cut by characters', () => {
  const name = '🎸'.repeat(40);
  const r = parseMid(writeMid([{ name, notes: [0, 960, 60, 90, 0, 100, 60, 10, 480, 960, 60, 80, 480, 100, 62, 70] }], 120, 4));
  assert.deepEqual(r.parts[0].notes, [0, 480, 60, 90, 480, 960, 60, 80, 480, 100, 62, 70]);
  assert.equal(r.parts[0].name, '🎸'.repeat(31));
});

test('a later tempo change is said as left out; the same tempo again is not', () => {
  const tempo = (us) => [0, 0xff, 0x51, 3, us >> 16, (us >> 8) & 255, us & 255];
  const notes = [
    [0, 0x90, 60, 90],
    [480, 0x80, 60, 0]
  ];
  assert.deepEqual(parseMid(mid(head(0, 1, 480), trk(tempo(500000), ...notes, tempo(500000)))).dropped, []);
  const r = parseMid(mid(head(0, 1, 480), trk(tempo(500000), ...notes, tempo(400000))));
  assert.deepEqual([r.bpm, r.dropped], [120, ['tempo changes']]);
});
