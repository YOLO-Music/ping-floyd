// ---------- the jam room's takes (state in jam.js): recording (pf-host's and the browser's strips), landing and uploading
// takes, and the takes left on this computer
import './jam-audio.js';
import { rtc } from './rtc.js';
import { BLUETOOTH } from './native-pick.js';
import { desktop, state, $, roomId, el, send } from './app.js';
import { micLabel, nativeState } from './native-strip.js';
import { ask } from './admin.js';
import { punchEnds, pfOffset, fileRate, passesOf, takePlace } from './jam-pass.js';
import { paintTransfers, takeSaved } from './jam-timeline.js';
import {
  armedStrips,
  routeOf,
  engHas,
  eng,
  engineSync,
  engError,
  browserPlay,
  nowPos,
  paintTransport,
  syncTempo,
  decodeJam,
  takeEnded,
  browserStop,
  engPlaying,
  engState,
  offsetMs
} from './jam-play.js';
import {
  transfersSoon,
  upload,
  RATE,
  JAM_FILE_MAX,
  JAM_FULL,
  JAM_UNPLUGGED,
  jam,
  ncall,
  jamFile,
  engineOn,
  bar,
  clips,
  loopRange,
  punchRange,
  jamStatus,
  myLock,
  othersIn,
  heldBy,
  waitFor,
  TRACKS,
  CLIPS,
  LANES
} from './jam.js';
import { mixFlips, setMix } from './jam-song.js';
import { cacheAll } from './jam-audio.js';
// a mixer strip (an rtc.inputs item): loose, other files hang their fields on it
type Strip = any;
// a take under way (jam.rec): its fields fill in as it locks, starts and ends
type Rec = { state: 'locking' | 'recording' | 'stopping'; song: string; tracks: (number | undefined)[]; strips: Strip[]; host: boolean; [more: string]: any };
// a browser strip's take as it records (startWeb)
type WebTake = {
  input: Strip;
  channels: number;
  dry: boolean;
  bytes: number;
  writes: Promise<unknown>[];
  adjust: number;
  take?: string;
  node?: AudioWorkletNode;
  ended?: Promise<{ from: number; frames: number }> & { done?: boolean };
  part?: any;
  tap?: AudioNode | null;
  dryTap?: AudioNode | null;
  clone?: MediaStreamTrack | null;
  stopped?: boolean;
  failed?: Error;
};
// a take main has (take.done, jamFile pending): its file, and where it plays (passesOf)
type Take = { take: string; ext?: string; size?: number; passes?: any[]; crashed?: boolean; dropped?: number; key?: string; at?: number };
// where a take lands (localStorage jamTake:<take>, saveMeta): its song, track, start and punch
type Meta = { song?: string; track?: number; start?: number; punch?: { start: number; end: number }; dry?: { key: string }; blob?: string; room?: string; name?: string } | null;
// someone else records on a track your next take lands on (or the whole song)
const recBlock = () => othersIn().find((m) => !m.recTracks || armedStrips().some((i: Strip) => m.recTracks.includes(routeOf(i))));

// ---------- recording (desktop): take the room's record lock, then record from a bar line, counting in and looping. A
// Low latency strip records in pf-host (jam.arm: a take file each, back as take.done); any other strip in the browser
// (startWeb: renderer/jam-rec.js on its part's tap before the fader, into main's take file). The song plays in pf-host
// while a Low latency strip has the interface open (a browser take is then placed on pf-host's clock: pfOffset), else in
// Web Audio on its own context (mapped to the mixer's by output timestamps: placeWeb). The end unlocks and uploads every take,
// each onto its armed track (a track's Input and R: jam.routes, jam.armed), else a new track.
function unlock() {
  send({ t: 'jam', do: 'unlock' });
}
// what the room would refuse anyway, said before taking the lock (rules.js's words)
function recordRefusal() {
  const strips = armedStrips(),
    takes = strips.length,
    tracks = strips.filter((i: Strip) => routeOf(i) === undefined).length; // a new track per take not routed onto one
  if (jam.song.tracks.length + tracks > TRACKS) return `A song holds ${TRACKS} tracks. Delete one first.`;
  if (clips().length + takes > CLIPS) return `A song holds ${CLIPS} takes. Delete some first.`;
  return '';
}
// Bluetooth adds 100–300 ms the system often doesn't report (#534): said once, on a take whose song plays in the browser
// through a Bluetooth-looking output, or that records a Bluetooth-looking mic. Not awaited: the take doesn't wait on it.
async function btHint(web: Strip[]) {
  if (localStorage.jamBtHint) return;
  const devices = state.devices?.length ? state.devices : await navigator.mediaDevices.enumerateDevices(); // the mixer not opened yet
  const out = !engineOn() && devices.find((d) => d.kind === 'audiooutput' && d.deviceId === (state.outputId || 'default'))?.label; // with Low latency the song plays through the interface
  const mics = web.filter((i) => !i.type && !i.app).map((i) => micLabel(i, devices));
  if (localStorage.jamBtHint || ![out, ...mics].some((l) => BLUETOOTH.test(l || ''))) return;
  localStorage.jamBtHint = '1';
  jamStatus('Bluetooth adds delay: use wired headphones or Low latency for recording. ');
  $('jam-status').append(el('a', { href: 'https://github.com/YOLO-Music/ping-floyd#how-to-record', target: '_blank', rel: 'noopener noreferrer', textContent: 'How to record' }));
}
// rb (Rebounce, #480; Mix): {t, c, dry}: track t's rack records its clip c (flipped to Dry) from c's start to its end and a
// tail, into c's take folder; the new lane names the dry take it played (dry), so the old sound stays one click away
async function record(rb?: { t: any; c: any; dry?: { key: string } }) {
  if (jam.rec) return stopRecording();
  const song = jam.song,
    strips: Strip[] = rb ? [{ key: `jam-${song.id}-${rb.t.id}`, type: 'guitar' }] : armedStrips();
  if (!song || !strips.length || (rb ? heldBy(rb.t.id) : recBlock())) return paintTransport();
  const no = rb ? '' : recordRefusal();
  jamStatus(no);
  if (no) return;
  if (!rb && mixFlips()) setMix(null); // a take is recorded against the song as everyone hears it: back to Jam
  const nat = strips.filter((i) => i.type === 'guitar'),
    web = strips.filter((i) => i.type !== 'guitar');
  btHint(web).catch(() => {}); // a hint, never in the way of the take
  const rec: Rec = { state: 'locking', song: song.id, tracks: rb ? [rb.t.id] : strips.map(routeOf), strips, host: engineOn() }; // host: pf-host stopping ends it, even before it arms (gotJamEngine)
  jam.rec = rec;
  paintTransport();
  const giveUp = (text: string, locked = true) => {
    // Cancel, a failure, or no lock
    if (jam.rec === rec) jam.rec = null;
    dropWeb(rec);
    if (locked) unlock(); // also a lock that comes after we stopped waiting
    if (text) jamStatus(text);
    paintTransport();
    takeEnded();
  };
  try {
    // the song into pf-host and the browser strips' mix built first, so nobody waits on the lock for downloads or mics
    if (web.length) {
      rec.held = true;
      await rtc.hold('rec');
      await rtc.rebuilding;
    } // the whole mix (an open song alone holds only the Low latency strips)
    if (engineOn()) {
      await cacheAll();
      await eng(engineSync);
    }
  } catch (e: any) {
    return giveUp(`Couldn't record: ${e.message}`, false);
  }
  if (rec.cancel) return giveUp('', false);
  // the lock: the tracks strips are routed onto, and a take per strip (the others: a new track each)
  rec.asked = true;
  send((rec.lockMsg = { t: 'jam', do: 'lock', song: song.id, tracks: rec.tracks.filter((id) => id !== undefined), takes: strips.length })); // again after a reconnect (app.js resumed)
  if (!(await waitFor(() => myLock() || rec.refused || rec.cancel, 5000)) || !myLock() || rec.cancel) {
    return giveUp(rec.cancel || $('jam-status').textContent ? '' : "Couldn't start recording: the room server didn't answer.");
  }
  browserStop();
  // takes start on a bar line (the metronome's grid starts at 0): the loop's start, else the playhead's bar (with Snap);
  // with Punch at the punch-in, after a pre-roll (the count-in, at least a bar), and the take is cut to the punch (takePlace)
  const punch = (rec.punch = jam.punch.on && !rb ? punchRange() : undefined),
    countIn = rb ? 0 : punch ? jam.countIn || 1 : jam.countIn;
  const from = Math.round(rb ? rb.c.start : punch ? punch.start : jam.loop.on ? loopRange().start : jam.snap ? Math.floor(Math.max(0, nowPos()) / bar()) * bar() : nowPos());
  rec.loop = jam.loop.on && !rb ? loopRange() : null;
  // for a take never finished (pf-host or the app stopped): which song and track (its strip's, or a new one), and where
  const saveMeta = () =>
    strips.forEach((i, k) => {
      const pf = rec.takes?.find((t: Take) => t.key === i.key)?.take,
        take = pf ?? rec.web?.find((w: WebTake) => w.input === i)?.take;
      const start = pf ? rec.at : Math.max(0, rec.at - (rec.lead ?? 0)); // a browser take's file starts with the count-in
      if (take) localStorage[`jamTake:${take}`] = JSON.stringify({ room: roomId(state.address!), song: rec.song, name: jam.song?.name, track: rec.tracks[k], start, punch, dry: rb?.dry });
    });
  try {
    if (engineOn()) {
      await eng(async () => {
        if (rec.cancel) return; // pf-host stopped meanwhile: not started again for nothing
        if ((punch || rb) && engPlaying()) engState(await ncall('jam.stop')); // playing: from the pre-roll, as from a stop
        if (rb && jam.loop.on) {
          engState(await ncall('jam.loop', {})); // the clip straight through; its loop again after (takeEnded)
          jam.stale = true;
        }
        // for the browser takes: pf-host's playhead as seen here (engState), from the last one seen
        rec.clock = engPlaying() && jam.eng ? [{ t: jam.eng.at, pos: jam.eng.pos }] : [];
        rec.lead = engPlaying() ? 0 : countIn * bar();
        rec.at = Math.round(engPlaying() ? nowPos() : from); // where the take starts (a punch-in: where it is)
        if (!engPlaying()) engState(await ncall('jam.seek', { pos: from }));
        if (rec.cancel) return;
        await syncTempo(true, countIn);
        if (nat.length) {
          const armed = await ncall('jam.arm', { keys: nat.map((i) => i.key), adjust: Math.round((offsetMs(nat[0]) * RATE) / 1000) });
          Object.assign(rec, { take: armed.take, takes: armed.takes });
          if (rec.cancel) return void (await ncall('jam.arm', { off: true }));
        }
        await startWeb(rec, web);
        if (rec.cancel) return void (nat.length && (await ncall('jam.arm', { off: true })));
        saveMeta();
        // for the browser takes: pf-host's output latency (how late you hear it)
        rec.outLat = rtc.part(nat[0] ?? rtc.inputs.find((i) => i.type === 'guitar' && rtc.part(i)?.native))?.native?.outLatency ?? 0;
        if (nat.length) engState(await ncall('jam.record', { on: true }));
        else if (!engPlaying()) engState(await ncall('jam.play')); // counts in from a stop, as a take does
        rec.stamp = stampOf();
        rec.started = true;
      });
    } else {
      // Web Audio: the record point's time on the song's context is known before it plays (placeWeb maps it to the mixer's)
      rec.at = from;
      rec.lead = countIn * bar();
      await startWeb(rec, web);
      if (!rec.cancel) {
        saveMeta();
        await browserPlay(from - countIn * bar());
        const p = jam.playing;
        if (p) {
          rec.t0 = p.t0 + (from / RATE - p.from);
          rec.started = true;
        } // else stopped as it started: given up below
      }
    }
  } catch (e: any) {
    if (nat.length) ncall('jam.arm', { off: true }).catch(() => {});
    if (!engineOn()) browserStop();
    return giveUp(`Couldn't record: ${e.message}`);
  }
  if (!rec.started) return giveUp('');
  rec.state = 'recording';
  paintTransport();
  // the auto punch-out: half a second, a positive Recording offset and the armed strips' slowest plug-ins past the punch-out
  if (rb) {
    rec.punchAt = rb.c.start + rb.c.length + RATE; // shortcut: a fixed 1 s tail, not until -90 dBFS; longer if reverbs get cut
    rec.timer = setInterval(() => (jam.rec !== rec || rec.state !== 'recording' ? clearInterval(rec.timer) : nowPos() > rec.punchAt && stopRecording()), 100);
  } else if (punch && punchEnds(punch, rec.loop)) {
    const lat = (nativeState.stats?.strips ?? []).filter((s: any) => rec.takes?.some((t: Take) => t.key === s.key)).map((s: any) => s.latencySamples || 0);
    rec.punchAt = punch.end + RATE / 2 + Math.max(0, ...strips.map((i) => (offsetMs(i) * RATE) / 1000)) + Math.max(0, ...lat);
    // checked on a timer, not frames: a minimized window gets none
    rec.timer = setInterval(() => (jam.rec !== rec || rec.state !== 'recording' ? clearInterval(rec.timer) : nowPos() > rec.punchAt && punchOut()), 100);
  }
  if (rec.cancel) stopRecording(); // Cancel came as it started
}
async function stopRecording() {
  const rec = jam.rec;
  if (rec?.state === 'locking') {
    rec.cancel = true;
    return;
  } // record() stops at its next step
  if (rec?.state === 'stopping') return engHas() ? eng(async () => engState(await ncall('jam.stop'))).catch(engError) : browserStop(); // punched out: playing stops
  if (!rec || rec.state !== 'recording') return;
  rec.state = 'stopping';
  paintTransport();
  endWeb(rec);
  if (engHas())
    await eng(async () => engState(await ncall('jam.stop'))).catch(engError); // take.done follows (pf-host's takes)
  else browserStop();
  if (!rec.takes?.length) gotTake({}, rec); // browser takes only: no take.done
}
// The auto punch-out (rec.punchAt): the take ends, playing goes on. shortcut: past the punch-out by a margin, as the playhead
// is seen here; takePlace cuts it exactly. A pf-host command if it must be sooner.
async function punchOut() {
  const rec = jam.rec;
  rec.state = 'stopping';
  paintTransport();
  endWeb(rec);
  if (rec.takes?.length)
    await eng(async () => engState(await ncall('jam.record', { on: false }))).catch(engError); // take.done follows
  else gotTake({}, rec);
}
$('jam-rec').onclick = () => record();
const takeMeta = (take?: string): Meta => {
  try {
    return JSON.parse(localStorage[`jamTake:${take}`]);
  } catch {
    return null;
  }
};
// take.done (or the end of a take of browser strips only): unlock, then every take onto its strip's track (rec.tracks,
// else a new track), one upload at a time
// ev: pf-host's take.done ({ takes } or one take), or {} (browser takes only)
function gotTake(ev: { takes?: Take[]; take?: string }, rec: Rec | null = jam.rec) {
  if (jam.rec === rec) jam.rec = null;
  unlock();
  paintTransport();
  takeEnded();
  return landTakes(
    rec,
    (ev.takes ?? [ev as Take]).filter((t) => t.take)
  );
}
async function landTakes(rec: Rec | null, pf: Take[]) {
  // said again once every landing take is saved (saveTake clears the line): a mixed take lands its browser strips' takes,
  // then pf-host's (take.done) while the first still uploads
  if ([JAM_FULL, JAM_UNPLUGGED].includes($('jam-status').textContent)) jam.said = $('jam-status').textContent;
  jam.landing++;
  try {
    await landAll(rec, pf);
  } finally {
    if (!--jam.landing) {
      if (jam.said && !$('jam-status').textContent) jamStatus(jam.said);
      jam.said = '';
    }
  }
}
async function landAll(rec: Rec | null, pf: Take[]) {
  pf.forEach((t) => jam.queued.add(t.take)); // not offered as pending meanwhile
  endWeb(rec);
  const web: Take[] = (await rec?.webDone) ?? [];
  web.forEach((t) => jam.queued.add(t.take));
  if (rec?.held) {
    rec.held = false;
    rtc.release('rec');
  }
  const takes = [...pf.map((t) => ({ ...t, at: rec?.strips.findIndex((i) => i.key === t.key) ?? 0 })), ...web].sort((a, b) => a.at! - b.at!);
  const metaOf = (t: Take): Meta => takeMeta(t.take) ?? { song: rec?.song ?? jam.openId, track: rec?.tracks?.[t.at!] };
  for (const t of takes) if (t.passes) flight(t.take, metaOf(t), takePlace(t.passes, metaOf(t)?.punch).place, true); // Waiting, in place
  for (const t of takes) {
    jam.queued.delete(t.take);
    await saveTake(t, metaOf(t));
  }
}

// ---------- a browser strip's take: renderer/jam-rec.js on its part's tap before the fader (`pre`; a lone direct mic: a clone
// of its track, which the take's mute in voice disables), 24-bit PCM into main's takes/<take>.wav (jamFile rec: the header rewritten as it grows, so a crash keeps
// it, offered as pending). It records from when it starts; the record point's frame (from the song's context, rec.t0, or pf-host's clock)
// and the latency then place it as pf-host places its own (passesOf).
// How late this strip's sound is in the mix after you play along to what you hear, in s: its capture latency, the
// context's base and output latency (rtc.selfLatency; 30 ms until the output reports one), an app's ~30 ms capture
// (Add app: grabbed before your speakers, then buffered) and the delay live inputs get beside an app
const selfOf = (p: any): number => (rtc.selfLatency(p.stream?.getAudioTracks()[0]) ?? 0.01 + rtc.actx!.baseLatency + 0.02) + (p.input.app ? 0.02 : 0) + (p.delay?.delayTime.value ?? 0);
// when the context's frames are heard: { contextTime (s), performanceTime (ms) }
type Stamp = { contextTime: number; performanceTime: number };
const stampOf = (ctx: AudioContext = rtc.actx!): Stamp => {
  const s = ctx.getOutputTimestamp?.();
  return s?.performanceTime ? (s as Stamp) : { contextTime: ctx.currentTime, performanceTime: performance.now() };
};
async function startWeb(rec: Rec, inputs: Strip[]) {
  if (!inputs.length) return;
  const ctx = rtc.audio();
  await rtc.module('jam-rec.js');
  rec.web = [];
  for (const input of inputs) {
    const part = rtc.part(input),
      n = rtc.inputs.indexOf(input) + 1;
    if (!part?.pre) throw new Error(`${input.name || `Input ${n}`} isn't open${part?.error ? `: ${part.error}` : ''}.`);
    const mono = part.stream?.getAudioTracks()[0]?.getSettings().channelCount === 1 || (part.pre.channelCountMode === 'explicit' && part.pre.channelCount === 1);
    // Record a dry copy on (the strip's setting): a dry take too (#477), the strip after its trim (before Noise/Gate and the EQ), late by what RNNoise (992 frames: rtc.js) and the
    // live delay add, so it lines up with the take. shortcut: that lag is the take's start's; Strong changed mid-take
    // moves the dry file by up to 21 ms
    const dry = input.recordDry === true,
      lag = dry ? (part.rnnoise ? 992 : 0) + Math.round((part.delay?.delayTime.value ?? 0) * RATE) : 0;
    const channels = mono ? 1 : 2,
      w: WebTake = { input, channels, dry, bytes: 0, writes: [], adjust: Math.round((offsetMs(input) * RATE) / 1000) };
    rec.web.push(w); // before the await: a failure drops what's made (dropWeb)
    w.take = (await jamFile('rec', { open: true, channels, dry })).take;
    const node = (w.node = new AudioWorkletNode(ctx, 'jam-rec', {
      numberOfInputs: dry ? 2 : 1,
      numberOfOutputs: 0,
      channelCount: channels,
      channelCountMode: 'explicit',
      processorOptions: { channels, dry, lag }
    }));
    w.ended = new Promise((res) => {
      node.port.onmessage = ({ data }) => (data.end ? res(data) : gotBytes(w, data.bytes, data.dry));
    });
    tapWeb(w, part);
  }
}
// A chunk into the take's file (and its dry file's, which stays here: not in the cap); the room's file cap (no Drive) or a
// failed write ends the take there, keeping what was written
function gotBytes(w: WebTake, bytes: Uint8Array, dry?: Uint8Array) {
  const stop = (text: string) => {
    if (w.stopped) return;
    w.stopped = true;
    jamStatus(text);
    stopRecording();
  };
  if (w.stopped) return;
  if (!state.drive?.linked && 44 + w.bytes + bytes.length > JAM_FILE_MAX) return stop(JAM_FULL);
  w.bytes += bytes.length;
  const fail = (e: Error) => {
    w.failed = e;
    stop(`Your take couldn't be written: ${e.message}`);
  };
  w.writes.push(jamFile('rec', { take: w.take, bytes }).catch(fail));
  if (dry) w.writes.push(jamFile('rec', { take: w.take, bytes: dry, dry: true }).catch(fail));
}
// Its part's tap before the fader into the recorder; again after a rebuild made the strip anew (retapRec, from rtc.use)
function tapWeb(w: WebTake, part: any) {
  untap(w);
  w.part = part ?? w.part; // a gone strip keeps its last part (its latency places the take)
  if (!part?.pre) return; // gone: it records silence, keeping time
  // a direct part has no send: a clone of its track, enabled (the take's mute in voice disables the track itself)
  const tap: AudioNode = (w.tap = part.send
    ? part.pre
    : rtc.actx!.createMediaStreamSource(new MediaStream(part.stream.getAudioTracks().map((t: MediaStreamTrack) => (w.clone = Object.assign(t.clone(), { enabled: true }))))));
  tap.connect(w.node!);
  if (w.dry) (w.dryTap = part.trim ?? tap).connect(w.node!, 0, 1); // a direct mic or an app (no trim): the take's own signal
}
function retapRec() {
  for (const w of (jam.rec?.web ?? []) as WebTake[]) if (w.node && !w.ended!.done && rtc.part(w.input) !== w.part) tapWeb(w, rtc.part(w.input));
}
// Stops the browser takes (once): rec.webDone, the pending takes they became
function endWeb(rec: Rec | null) {
  if (!rec?.web?.length || rec.webDone) return;
  rec.end = { stamp: stampOf(), song: !rec.clock && jam.ctx && stampOf(jam.ctx), t: performance.now() };
  rec.webDone = Promise.all(
    rec.web.map((w: WebTake) =>
      finishWeb(rec, w).catch((e: Error) => {
        jamStatus(`Your take wasn't saved: ${e.message}`);
        return null;
      })
    )
  ).then((l: (Take | null)[]) => l.filter(Boolean));
}
async function finishWeb(rec: Rec, w: WebTake): Promise<Take> {
  w.node!.port.postMessage('stop');
  const ended = w.ended!,
    { from, frames: made } = await ended,
    frames = Math.min(made, w.bytes / (3 * w.channels)); // past the cap: not in the file
  ended.done = true;
  untap(w);
  await Promise.all(w.writes);
  let placed: { rate?: number; passes?: any[] } = {};
  if (!w.failed)
    try {
      placed = placeWeb(rec, w, from, frames);
    } catch {} // else placed where it started (main: crashed)
  return { ...(await jamFile('rec', { take: w.take, end: true, rate: placed.rate, passes: placed.passes })), at: rec.strips.indexOf(w.input) };
}
// The take's passes (and its WAV rate): `from` is its first frame on the mixer's context, `frames` long
function placeWeb(rec: Rec, w: WebTake, from: number, frames: number) {
  const self = selfOf(w.part);
  // a context's frame <-> when it is heard (performance.now() ms), from its output timestamp
  const frameAt = (s: Stamp, ms: number) => Math.round((s.contextTime + (ms - s.performanceTime) / 1000) * RATE);
  const msAt = (s: Stamp, f: number) => s.performanceTime + (f / RATE - s.contextTime) * 1000;
  // Web Audio played the song (its own context, together.js's click's, on the same output): the mixer's frame heard
  // when the record point is heard. shortcut: stamps from the end, so two outputs' clock drift over the take isn't
  // followed; pick the same output for the mixer and the song if takes drift
  let g0 = rec.end.song && frameAt(rec.end.stamp, msAt(rec.end.song, rec.t0 * RATE)),
    latency = Math.round(self * RATE) + w.adjust,
    rate = RATE;
  if (rec.clock) {
    // pf-host played: the frame you played its record point at, from its clock and when the context is heard
    const c0 = pfOffset(rec.clock, rec.loop, -Infinity, rec.stamp.performanceTime + 3000),
      c1 = pfOffset(rec.clock, rec.loop, rec.end.t - 3000);
    if (c0 === null) throw new Error('No clock.');
    g0 = frameAt(rec.stamp, c0 + rec.at / 48 + self * 1000);
    latency = rec.outLat + w.adjust;
    if (c1 !== null) rate = fileRate(from + frames - g0, (msAt(rec.end.stamp, from + frames) - self * 1000 - c1) * 48 - rec.at); // pf-host's clock ran apart
  }
  if (!Number.isFinite(g0)) throw new Error('No record point.'); // placed where it started (main: crashed)
  const k = RATE / rate,
    head = Math.round((g0 - from) * k);
  return { rate, passes: passesOf({ at: rec.at, recorded: Math.round(frames * k) - head, latency, loop: rec.loop, head }) };
}
function untap(w: WebTake) {
  for (const t of [w.tap, w.dryTap])
    try {
      t?.disconnect(w.node!);
    } catch {}
  w.clone?.stop();
  w.tap = w.dryTap = w.clone = null;
} // its strip may have gone
// A take that didn't start (Cancel, a failure): its files go, and the mix it held
function dropWeb(rec: Rec | null) {
  for (const w of rec?.web ?? []) {
    w.node?.port.postMessage('stop');
    untap(w);
    if (w.take) jamFile('drop', { take: w.take }).catch(() => {});
  }
  if (rec?.web) rec.web = [];
  if (rec?.held) {
    rec.held = false;
    rtc.release('rec');
  }
}
// A take to the room: from take.done (its passes) or one pf-host never finished (crashed: placed where it started).
// m: {song, track, start, punch?}
async function saveTake(p: Take, m: Meta) {
  if (jam.uploading.has(p.take)) return;
  jam.uploading.add(p.take);
  paintPending();
  let flown: ReturnType<typeof flight> = null;
  const ext = p.ext === 'wav' ? 'wav' : 'flac'; // wav: pf-host couldn't convert it, or it stopped mid-take
  try {
    let { place, lanes, lane } = takePlace(p.passes, m?.punch),
      bytes;
    if (p.crashed) {
      // no passes: its length from the file
      bytes = await jamFile('take', { take: p.take, ext });
      ({ place } = takePlace([{ start: m?.start ?? 0, in: 0, length: (await decodeJam(bytes)).length }], m?.punch));
    }
    if (!((place?.length ?? 0) >= RATE / 10)) {
      // stopped during the count-in
      await jamFile('drop', { take: p.take });
      localStorage.removeItem(`jamTake:${p.take}`);
      return jamStatus('Stopped before the take began.');
    }
    // a ghost region where it lands, with how far it is (#643): nothing in the status line
    flown = flight(p.take, m, place);
    let blob = m?.blob; // in the room already (its keep failed): only the keep again, never a second copy
    if (!blob) {
      const song = m?.song ?? jam.openId,
        track = jam.song?.id === song && !jam.song.tracks.some((t: any) => t.id === m?.track) ? undefined : m?.track; // its track deleted meanwhile: a new one
      const into = track === undefined ? undefined : overTake(song, track, lanes ?? [place!]);
      // a dry copy beside it (#512) stays on this computer: the song only names it, by the take id
      // a rebounce's lane names its source's dry take (record's rb)
      const dry = m?.dry ?? ((await jamFile('dry', { keys: [p.take] }).catch(() => [])).length > 0 ? { key: p.take } : undefined);
      blob = await upload(
        song,
        { track, ext, size: p.size, ...place, ...(lanes && { lanes, lane }), ...(into !== undefined && { into }), ...(dry && { dry }) },
        { file: { take: p.take, ext }, bytes },
        (f) => {
          if (flown) flown.p = f;
          transfersSoon();
        }
      );
      localStorage[`jamTake:${p.take}`] = JSON.stringify({ ...m, blob });
    }
    await jamFile('keep', { take: p.take, blob, ext });
    localStorage.removeItem(`jamTake:${p.take}`);
    takeSaved(blob);
    jamStatus(
      (p.dropped ?? 0) > 0
        ? 'Saved, but your disk fell behind: the take has gaps, and what came after a gap is out of time.'
        : p.crashed
          ? 'Saved what was recorded. It starts where you pressed Record: nudge it if it sounds late.'
          : ''
    );
  } catch (e: any) {
    jamStatus(`Your take wasn't saved: ${e.message} It's kept on this computer for now.`);
  } finally {
    jam.uploading.delete(p.take);
    jam.sending.delete(p.take);
    paintTransfers();
    checkPending();
  }
}
// A take on its way up (#643): its ghost region (place: where it lands), Waiting while queued; null without a place
function flight(take: string, m: Meta, place: { start: number; length: number } | undefined, wait = false) {
  if (!place?.length) return null;
  const f: { song: string; track?: number; start: number; length: number; p: number | null; wait: boolean } = {
    song: m?.song ?? jam.openId,
    track: m?.track,
    start: place.start,
    length: place.length,
    p: null,
    wait
  };
  jam.sending.set(take, f);
  paintTransfers();
  return f;
}
// Recording over a take (Logic's take folder): the clip on the armed track the new take's passes overlap most (in the
// open song as it is now), whose folder it joins as new takes (rules.js intoFolder), or undefined (a clip of its own;
// also when the folder is full)
function overTake(song: string, track: number, passes: { start: number; length: number }[]) {
  const t = jam.song?.id === song ? jam.song.tracks.find((x: any) => x.id === track) : undefined;
  const over = (c: any) => passes.reduce((n, p) => n + Math.max(0, Math.min(p.start + p.length, c.start + c.length) - Math.max(p.start, c.start)), 0);
  const best = t?.clips.reduce((b: any, c: any) => (over(c) > (b ? over(b) : 0) ? c : b), undefined);
  return best && (best.lanes?.length ?? 1) + passes.length <= LANES ? best.id : undefined;
}
// Takes main still has (an upload failed, or pf-host stopped mid-take) for the open song: offered to upload or discard.
// One whose song is gone (deleted meanwhile; only takes that name their room: older ones as before) shows in any open song, to save to a file.
const songGone = (m: Meta) => !!m?.song && m.room === roomId(state.address!) && !jam.list.some((s: any) => s.id === m.song);
async function checkPending() {
  if (!desktop || !jam.song) return paintPending();
  const all = await jamFile('pending').catch(() => []);
  jam.pending = all.filter((p: Take) => (takeMeta(p.take)?.song ?? jam.openId) === jam.openId || songGone(takeMeta(p.take)));
  paintPending();
}
function paintPending() {
  const p: Take | undefined = jam.pending.find((x: Take) => !jam.uploading.has(x.take) && !jam.queued.has(x.take) && !jam.rec?.takes?.some((t: Take) => t.take === x.take));
  const gone = songGone(takeMeta(p?.take));
  // over the room's cap with no Drive (a pf-host take isn't stopped at it, as gotBytes stops a browser take): the room
  // refuses it every time, so it is saved to a file instead
  const big = !gone && (p?.size ?? 0) > JAM_FILE_MAX && !state.drive?.linked;
  $('jam-pending').hidden = !p || !jam.song;
  $('jam-pending-text').textContent = !p
    ? ''
    : `${gone ? "A take of a song that isn't in this room any more" : 'Your last take'} wasn't uploaded${big ? `: it is over the room's ${JAM_FILE_MAX / 2 ** 20} MB a file (a linked Google Drive allows far more)` : ''}${jam.pending.length > 1 ? ` (and ${jam.pending.length - 1} more)` : ''}.`;
  $('jam-pending-up').textContent = gone || big ? 'Save to a file' : 'Upload your last take';
  $('jam-pending-up').onclick = () => p && (gone || big ? takeToFile(p) : saveTake(p, takeMeta(p.take) ?? { song: jam.openId }));
  $('jam-pending-drop').onclick = () =>
    p &&
    ask('Discard your last take? It is deleted from this computer.', 'Discard', async () => {
      await jamFile('drop', { take: p.take }).catch(() => {});
      localStorage.removeItem(`jamTake:${p.take}`);
      checkPending();
    });
}
// A take whose song is gone: a copy of its file where you choose (main's save dialog), then off this computer's list;
// canceled or failed, it stays
async function takeToFile(p: Take) {
  if (jam.uploading.has(p.take)) return;
  jam.uploading.add(p.take);
  paintPending();
  try {
    jamStatus('Saving your take…');
    const r = await jamFile('saveTake', { take: p.take, ext: p.ext === 'wav' ? 'wav' : 'flac', name: `${takeMeta(p.take)?.name ?? 'Song'} take` });
    if (r.canceled) return jamStatus('');
    await jamFile('drop', { take: p.take });
    localStorage.removeItem(`jamTake:${p.take}`);
    jamStatus(`Saved “${r.saved}”. `);
    $('jam-status').append(el('button', { type: 'button', className: 'link', textContent: 'Show in folder', onclick: () => jamFile('reveal') }));
  } catch (e: any) {
    jamStatus(`Your take wasn't saved to a file
: ${e.message}`);
  } finally {
    jam.uploading.delete(p.take);
    checkPending();
  }
}
export { placeWeb, stampOf, selfOf, saveTake, checkPending, gotTake, landTakes, paintPending, recBlock, record, retapRec, stopRecording, unlock };
