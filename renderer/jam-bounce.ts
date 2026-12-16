// ---------- bounces (desktop with pf-host): MIDI regions your own change left stale (jam-pass.js bounceDue) render in
// pf-host (render: its own process and thread, never main's or the audio thread) once your edits rest BOUNCE_REST ms, one
// at a time and never during a take (takeEnded runs them after), then upload like an import (the caps, the ration, a
// linked Drive, the record lock) as the region's bounce; the room marks it fresh if its v still matches (rules.js
// jamAdd), so everyone's playable has it. The track's header says Bouncing…, or why it failed with Retry.
import './jam-take.js';
import { rtc } from './rtc.js';
import { eqOn } from './presets.js';
import { renderNotes, playable } from './jam-pass.js';
import { renderSong } from './jam-timeline.js';
import { upload, RATE, jam, ncall, jamFile, jamStatus, sleep } from './jam.js';
import { record } from './jam-take.js';
const BOUNCE_REST = 1500,
  BOUNCE_GAP = 12000,
  RENDER_MAX = 120000,
  BOUNCE_LATE = 30000;
const canBounce = () => !!window.pingFloyd?.native && rtc.nativeOk; // desktop (the web e2e stubs it)
const needsBounce = (c: any) => !!c.notes && (c.stale || !c.blob);
const clipIn = (song: any, id: number): { t?: any; c?: any } => {
  for (const t of song.tracks) for (const c of t.clips) if (c.id === id) return { t, c };
  return {};
};
function bounceSoon(song: any, ids: number[], wait = BOUNCE_REST) {
  if (!canBounce()) return;
  for (const clip of ids) {
    const { c } = clipIn(song, clip);
    if (!c) continue;
    jam.due.set(`${song.id} ${clip}`, { song, clip, v: c.v });
    jam.staleBy.delete(clip);
  }
  if (!jam.due.size) return;
  clearTimeout(jam.bounceTimer);
  jam.bounceTimer = setTimeout(runBounces, wait);
}
// Bounce now (a region's menu) and Retry: every region on the track that needs it, at once
const bounceTrack = (t: any) =>
  jam.song &&
  bounceSoon(
    jam.song,
    t.clips.filter(needsBounce).map((c: any) => c.id),
    0
  );
// a friend's change: their app bounces it; if it's still stale at that v 30–45 s on (their app closed, the web app), ours does
function bounceLate(song: any, ids: number[]) {
  const vs = new Map(ids.map((id) => [id, clipIn(song, id).c?.v]));
  setTimeout(
    () => {
      if (jam.song?.id !== song.id) return; // closed: the next opener's change (or its Bounce now) does it
      bounceSoon(
        jam.song,
        ids.filter((id) => {
          const { c } = clipIn(jam.song, id);
          return c && needsBounce(c) && c.v === vs.get(id);
        })
      );
    },
    BOUNCE_LATE + Math.random() * 15000
  ); // spread: not every friend's app at once
}
function paintBounce(at: string, how: string | null) {
  if (how) jam.bounceState.set(at, how);
  else jam.bounceState.delete(at);
  if (jam.song) renderSong();
}
async function runBounces() {
  if (jam.bouncing || jam.rec || jam.rebouncing) return; // after it (rebounce, takeEnded)
  jam.bouncing = true;
  try {
    for (const k of [...jam.due.keys()]) {
      // what's due now; edits meanwhile wait for their own rest (below)
      if (jam.rec) break; // the rest after the take
      const due = jam.due.get(k);
      if (!due) continue;
      jam.due.delete(k);
      const song = jam.song?.id === due.song.id ? jam.song : due.song; // as it is now, if it's open
      const { t, c } = clipIn(song, due.clip);
      if (!c || !t.sound || !needsBounce(c) || c.v !== due.v) continue; // gone, bounced or changed meanwhile (a change queues its own)
      const at = `${song.id} ${t.id}`;
      paintBounce(at, 'busy');
      try {
        await bounce(song, t, c);
        paintBounce(at, null);
      } catch (e: any) {
        if (jam.rec) {
          jam.due.set(k, due);
          paintBounce(at, null);
          break;
        } // a take stopped the render: again after it
        paintBounce(at, e.message);
        if (jam.openId === song.id) jamStatus(`Couldn't bounce “${t.name}”: ${e.message}`);
      }
    }
  } finally {
    jam.bouncing = false;
  }
  if (jam.due.size && !jam.rec) {
    clearTimeout(jam.bounceTimer);
    jam.bounceTimer = setTimeout(runBounces, BOUNCE_REST);
  } // its timer fired while this ran
}
// pf-host's render (a bounce, a rebounce) to its render.done (gotRender)
// pf-host's render.done: the file it made ({ ext, size, pre, tail, end })
async function rendered(args: { render: string; [k: string]: unknown }, ms = RENDER_MAX) {
  const { render } = args;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const done = new Promise<any>((res, rej) => {
    jam.renders.set(render, { res, rej });
    timer = setTimeout(() => {
      // a hung render would hold every later bounce
      jam.renders.delete(render);
      ncall('jam.render.stop', { render }).catch(() => {});
      rej(new Error('The render took too long.'));
    }, ms);
  });
  await ncall('jam.render', args).catch((e) => {
    jam.renders.delete(render);
    clearTimeout(timer);
    throw Object.assign(e, { refused: true }); // it never started
  });
  return done.finally(() => clearTimeout(timer));
}
async function bounce(song: any, t: any, c: any) {
  const render = `${song.id}-${c.id}-${c.v}`.replace(/[^\w-]/g, '_'); // what it renders: its notes' version (sound, tempo and trims bump it)
  const r = await rendered({ render, notes: renderNotes(c, song.bpm), length: c.length, sound: t.sound, rt: t.sound.rt === true }),
    file = { blob: `r-${render}`, ext: r.ext };
  try {
    const still = () => {
      // not changed or bounced meanwhile (else a newer bounce is queued, or none is needed)
      const cur = clipIn(jam.song?.id === song.id ? jam.song : song, c.id).c;
      if (!cur || cur.v !== c.v || !needsBounce(cur)) throw null;
    };
    still();
    await sleep(jam.lastBounce + BOUNCE_GAP - Date.now()); // leave the upload ration (10 a minute) to takes and imports
    still();
    jam.lastBounce = Date.now();
    const blob = await upload(song.id, { track: t.id, bounce: c.id, name: t.name, ext: r.ext, size: r.size, pre: r.pre, tail: r.tail, end: r.end, v: c.v }, { file });
    await jamFile('move', { ...file, to: blob }).catch(() => {}); // else downloaded again
  } catch (e) {
    jamFile('forget', { clips: [file] }).catch(() => {});
    if (e) throw e;
  }
}
// Rebounce (#480, #514; Mix): a clip flipped to Dry through its track's rack into a new take of its folder, whose lane
// names the same dry take. Offline (pf-host's render, faster than real time; the amp paced to it) when the clip plays
// one piece of its dry take as is: at unity, no fades, the track's EQ off and stereo (what the render leaves out); else
// as a take of the track's strip (record's rb)
async function rebounce(t: any, c: any) {
  if (jam.rebouncing) return;
  const song = jam.song,
    [p, more] = playable({ tracks: [{ clips: [c] }] }, new Set([c.id]))[0];
  const dry = p?.dryTake ? { key: p.dryTake } : c.dry; // the dry take it plays, a folder lane's own too
  // a bounce rendering (one render at a time): as a take, which stops it (it's done again after)
  if (more || !p?.dryTake || p.gain !== 1 || p.fadeIn || p.fadeOut || eqOn(t.eq) || t.stereo === false || jam.bouncing) return record({ t, c, dry });
  jam.rebouncing = true;
  jamStatus('Rebouncing…');
  const render = `rb-${c.id}-${Date.now()}`,
    file = { blob: `r-${render}`, ext: 'flac' };
  let retake = false;
  try {
    const r = await rendered({ render, rack: `jam-${song.id}-${t.id}`, clip: p, length: p.length }, RENDER_MAX + (p.length / RATE) * 2000); // the amp's is paced to real time
    file.ext = r.ext;
    const blob = await upload(song.id, { track: t.id, ext: r.ext, size: r.size, start: p.start, in: r.pre, length: r.end - r.pre, into: c.id, ...(dry && { dry }) }, { file });
    await jamFile('move', { ...file, to: blob }).catch(() => {}); // else downloaded again
    jamStatus('');
  } catch (e: any) {
    jamFile('forget', { clips: [file] }).catch(() => {});
    // refused (a dry take at a drift-corrected rate, a plug-in that won't load offline): as a take, as the strip plays it
    retake = !!e.refused;
    jamStatus(retake ? '' : `Couldn't rebounce: ${e.message}`);
  } finally {
    jam.rebouncing = false;
  }
  if (retake) await record({ t, c, dry });
  if (jam.due.size) runBounces(); // the bounces that waited for it (not while the take records)
}
// pf-host's render events (jam-play.js gotJamEngine): a render's end; a crash or a take starting ends it with render.error
function gotRender(ev: { render: string; event: string; error?: string }) {
  const p = jam.renders.get(ev.render);
  if (!p || ev.event === 'render') return; // its progress
  jam.renders.delete(ev.render);
  if (ev.event === 'render.done') p.res(ev);
  else p.rej(new Error(ev.error === 'stopped' ? 'The bounce was stopped.' : ev.error));
}
export { bounce, bounceLate, bounceSoon, bounceTrack, canBounce, gotRender, needsBounce, rebounce, runBounces };
