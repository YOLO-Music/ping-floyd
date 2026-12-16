// ---------- the jam room's audio files (state in jam.js): the disk cache, decoding and waveforms; the room's takes moved
// to a linked Google Drive; files imported or dropped onto the timeline
import './jam-song.js';
import { desktop, state, $, el, send } from './app.js';
import { audioOf } from './riff.js';
import { filesOf, tickSamples, dropStart } from './jam-pass.js';
import { SMF_MAX, parseMid } from './smf.js';
import { renderSong, headW, recOn } from './jam-timeline.js';
import { decodeJam } from './jam-play.js';
import {
  fetchBlob,
  roomAsk,
  ticketFor,
  upload,
  RATE,
  JAM_FILE_MAX,
  IMPORT_MAX,
  JAM_EXTS,
  jam,
  jamFile,
  engineOn,
  beat,
  songFiles,
  jamStatus,
  songBusy,
  canEdit,
  editSong,
  drivePut,
  sleep,
  TRACKS,
  CLIPS,
  NOTES,
  SONG_NOTES,
  PPQ,
  IMPORT_MAX_LOSSY
} from './jam.js';
// desktop: the clip's file in the disk cache (pf-host plays it from there), downloaded once
// c: a file of the song ({ blob, ext }: filesOf)
function cacheOf(c: { blob: string; ext?: string }) {
  if (!jam.downloads.has(c.blob)) {
    const p = (async () => {
      if ((await jamFile('has', { clips: [{ blob: c.blob, ext: c.ext }] })).length) return;
      await jamFile('put', { blob: c.blob, ext: c.ext, bytes: await fetchBlob(c), old: true }); // a room's file: 0.3.0 stored any bytes
    })();
    p.catch(() => jam.downloads.delete(c.blob)); // tried again next time
    jam.downloads.set(c.blob, p);
  }
  return jam.downloads.get(c.blob);
}
const cacheAll = () => Promise.allSettled(songFiles().map(cacheOf));
async function bytesOf(c: { blob: string; ext?: string; dryTake?: string }) {
  if (!desktop) return fetchBlob(c);
  try {
    await cacheOf(c);
    return await jamFile('get', { blob: c.blob, ext: c.ext, dryTake: c.dryTake }); // a piece flipped to Dry: its dry take (main: else the file)
  } catch {
    return fetchBlob(c);
  } // e.g. a full disk
}
function bufferOf(c: { blob: string; ext?: string; dryTake?: string }): Promise<AudioBuffer> {
  const id = c.dryTake ?? c.blob;
  if (!jam.buffers.has(id)) {
    const p = bytesOf(c)
      .then(decodeJam)
      .then((buf) => {
        jam.peaks.set(id, peaksOf(buf));
        if (engineOn()) jam.buffers.delete(id); // pf-host plays it: only the waveform stays (decoded on demand for Web Audio)
        return buf;
      });
    p.catch(() => jam.buffers.delete(id)); // a later render tries again
    jam.buffers.set(id, p);
  }
  return jam.buffers.get(id);
}
// the loudest sample per 240 (5 ms at 48 kHz) over every channel
function peaksOf(buf: AudioBuffer) {
  const chans = audioOf(buf);
  const out = new Float32Array(Math.ceil(buf.length / 240));
  for (const d of chans)
    for (let i = 0; i < d.length; i++) {
      const v = Math.abs(d[i]);
      if (v > out[(i / 240) | 0]) out[(i / 240) | 0] = v;
    }
  return out;
}

// ---------- takes in the room's own storage (recorded before a Google Drive was linked) to the Drive, one at a time:
// main PUTs each from the disk cache, the room swaps the clip to the Drive file and frees its rows (rules.js jamMove).
// Others' apps download it again once (their cache is by blob id); ours renames its cached file.
const stored = () => songFiles().filter((f) => !f.drive); // a take folder's retakes are files of their own
function paintMove() {
  const n = stored().length,
    m = jam.moving;
  $('jam-move').hidden = !m && !(desktop && state.drive?.linked && n);
  $('jam-move-text').textContent = m ? `Moving ${m.at} of ${m.total}…` : '';
  $('jam-move-go').textContent = m ? (m.cancel ? 'Stopping after this take…' : 'Cancel') : `Move ${n} take${n === 1 ? '' : 's'} to Google Drive`;
  $('jam-move-go').disabled = !!m?.cancel || (!m && !canEdit());
}
$('jam-move-go').onclick = async () => {
  if (jam.moving) {
    jam.moving.cancel = true;
    return paintMove();
  }
  const song = jam.song?.id,
    todo = stored().map((f) => f.blob);
  if (!song || !todo.length || !canEdit()) return;
  const m = (jam.moving = { at: 0, total: todo.length, cancel: false });
  jamStatus('');
  try {
    for (const blob of todo) {
      if (m.cancel || jam.openId !== song) break;
      m.at++;
      paintMove();
      const t = jam.song.tracks.find((x: any) => x.clips.some((c: any) => filesOf(c).some((f) => f.blob === blob)));
      const c = t?.clips.find((x: any) => filesOf(x).some((f) => f.blob === blob)),
        f = c && filesOf(c).find((x) => x.blob === blob);
      try {
        if (f && !f.drive) await moveTake(song, t, c, f, m); // else deleted, or moved by someone else meanwhile
      } catch (e: any) {
        if (!/moved already|is gone|on the Drive already|is recording/.test(e.message)) throw e;
      } // the same, meanwhile; or on a track someone records on (moved next time)
    }
    jamStatus(m.cancel ? 'Stopped: the other takes stay in the room.' : '');
  } catch (e: any) {
    jamStatus(`Moving takes to Google Drive stopped: ${e.message}`);
  }
  jam.moving = null;
  paintMove();
};
async function moveTake(song: string, t: any, c: any, f: { blob: string; ext?: string }, m: { cancel: boolean }) {
  // f: one of c's files (filesOf)
  await cacheOf(f); // downloaded first if this computer doesn't have it
  const ticket = await ticketFor({ song, track: t.id, clip: c.id, blob: f.blob, name: t.name }, () => m.cancel);
  const file = { blob: f.blob, ext: f.ext },
    id = await drivePut(ticket, file);
  // the cached file and the waveform under the new id before the room answers: its jamSong comes first
  const renamed = await jamFile('move', { ...file, to: id }).then(
    () => true,
    () => false
  ); // in use (pf-host): downloaded again
  if (jam.peaks.has(f.blob)) jam.peaks.set(id, jam.peaks.get(f.blob));
  try {
    await roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: id }, 30000);
  } catch (e) {
    if (renamed) await jamFile('move', { blob: id, ext: f.ext, to: f.blob }).catch(() => {});
    throw e;
  }
  jamStatus('');
}
// Import a file onto a track (none, or an instrument track: a new track named after the file) at timeline sample `start`,
// after checking that it decodes here; a .mid: importMid
async function importFile(file: File, track?: number, start = 0) {
  const song = jam.song.id; // the song it was dropped on, whatever is open when the decode ends
  const ext = file.name.split('.').pop()!.toLowerCase();
  if (MID_EXTS.includes(ext)) return importMid(file, track, start);
  if (!JAM_EXTS.includes(ext)) throw new Error('WAV, AIFF, FLAC, Ogg, MP3 or MIDI only.');
  if (jam.song.tracks.find((t: any) => t.id === track)?.sound) track = undefined; // audio goes on an audio track
  // shortcut: the file is decoded whole in the page (a 1 GB WAV is ~2.5 GB of float32 and kills it, dropping the call), so
  // with a Drive's 1 GB imports still stop at IMPORT_MAX (MP3/Ogg IMPORT_MAX_LOSSY); decode in pieces (or in main) to
  // import bigger files
  const max = !state.drive?.linked ? JAM_FILE_MAX : ['mp3', 'ogg'].includes(ext) ? IMPORT_MAX_LOSSY : IMPORT_MAX;
  if (file.size > max) throw new Error(`${file.name} is over ${max / 2 ** 20} MB, too big to import here.`);
  jamStatus('Checking the file…');
  const bytes = new Uint8Array(await file.arrayBuffer());
  const buf = await decodeJam(bytes).catch(() => {
    throw new Error(`${file.name} doesn't play here.`);
  });
  const check = () => {
    if (jam.song?.id !== song) throw new Error(`The song changed while ${file.name} was loading, so it wasn't imported.`);
  }; // also stops a multi-file drop
  check();
  jamStatus('Uploading…');
  const tmp = `import-${crypto.randomUUID()}`; // in the cache under a local name until the room names it
  await jamFile('put', { blob: tmp, ext, bytes });
  try {
    check();
  } catch (e) {
    jamFile('forget', { clips: [{ blob: tmp, ext }] }).catch(() => {});
    throw e;
  }
  const blob = await upload(song, { track, name: file.name.replace(/\.[^.]+$/, ''), ext, size: bytes.byteLength, start, in: 0, length: buf.length }, { file: { blob: tmp, ext }, bytes }).catch((e) => {
    jamFile('forget', { clips: [{ blob: tmp, ext }] }).catch(() => {});
    throw e;
  });
  await jamFile('move', { blob: tmp, ext, to: blob });
  jam.peaks.set(blob, peaksOf(buf));
  if (!engineOn()) jam.buffers.set(blob, Promise.resolve(buf));
  jamStatus('');
  renderSong();
}
// A .mid onto the timeline at `start`: onto an instrument track, one region of all its notes; anywhere else, a new
// instrument track per part (channel 10: Drums, else Keys; named by its track's name, else the file's), each in one
// `midi` change. An empty song takes the file's tempo and meter first. A region ends on the bar after its last note.
const MID_EXTS = ['mid', 'midi'];
async function importMid(file: File, track?: number, start = 0) {
  if (file.size > SMF_MAX) throw new Error(`${file.name} is over 1 MB.`);
  const mid = parseMid(new Uint8Array(await file.arrayBuffer())),
    parts = mid.parts.filter((p) => p.notes.length);
  if (!parts.length) throw new Error(`${file.name} has no notes.`);
  const s = jam.song,
    onto = s.tracks.find((t: any) => t.id === track && t.sound),
    base = file.name.replace(/\.[^.]+$/, '');
  let { bpm, beats } = s;
  if (!s.tracks.some((t: any) => t.clips.length) && (mid.bpm || mid.beats) && !songBusy()) {
    // nothing placed yet: the groove's own tempo
    bpm = Math.min(300, Math.max(30, Math.round(mid.bpm ?? bpm)));
    beats = Math.min(12, Math.max(1, mid.beats ?? beats));
  }
  const region = (notes: number[]) => {
    const per = PPQ * beats;
    let end = 0;
    for (let i = 0; i < notes.length; i += 4) end = Math.max(end, notes[i] + notes[i + 1]);
    return { start, length: tickSamples(bpm, Math.max(1, Math.ceil(end / per)) * per) };
  };
  const msgs: { notes: number[]; start?: number; length?: number; [k: string]: unknown }[] = onto
    ? [
        {
          track: onto.id,
          notes: parts
            .flatMap((p) => Array.from({ length: p.notes.length / 4 }, (_, i) => p.notes.slice(i * 4, i * 4 + 4)))
            .sort((a, b) => a[0] - b[0] || a[2] - b[2])
            .flat()
        }
      ]
    : parts.map((p) => ({ name: p.name || base, sound: { kind: p.channel === 9 ? 'drums' : 'keys' }, notes: p.notes }));
  for (const m of msgs) Object.assign(m, region(m.notes));
  // the room's limits, checked before anything is sent: all of it lands, or nothing
  const clips = s.tracks.reduce((n: number, t: any) => n + t.clips.length, 0),
    notes = s.tracks.reduce((n: number, t: any) => n + t.clips.reduce((k: number, c: any) => k + (c.notes?.length ?? 0) / 4, 0), 0);
  const adding = msgs.reduce((n, m) => n + m.notes.length / 4, 0);
  if (msgs.some((m) => m.notes.length > NOTES * 4)) throw new Error(`${file.name} has a part of over ${NOTES} notes: a region holds ${NOTES}.`);
  if (!onto && s.tracks.length + msgs.length > TRACKS) throw new Error(`${file.name} has ${msgs.length} parts: this song has room for ${TRACKS - s.tracks.length} more tracks.`);
  if (clips + msgs.length > CLIPS) throw new Error(`A song holds ${CLIPS} regions: delete some first.`);
  if (notes + adding > SONG_NOTES) throw new Error(`${file.name} has ${adding} notes: this song has room for ${Math.max(0, SONG_NOTES - notes)} more.`);
  if (msgs.some((m) => m.start! + m.length! > RATE * 3600)) throw new Error(`${file.name} runs past the song's hour.`);
  if (bpm !== s.bpm || beats !== s.beats) editSong({ bpm, beats });
  for (const [i, m] of msgs.entries()) {
    // the room takes 20 changes per 10 s: one per half second never meets "Slow down"
    if (i || bpm !== s.bpm || beats !== s.beats) await sleep(500);
    if (jam.song?.id !== s.id) {
      jamStatus(`Import stopped: ${i} of ${msgs.length} parts arrived.`);
      return;
    } // closed or switched meanwhile
    if (msgs.length > 1) jamStatus(`Importing ${file.name}: part ${i + 1} of ${msgs.length}…`);
    send({ t: 'jam', do: 'midi', song: s.id, ...m });
  }
  const left = [...(mid.dropped ?? [])];
  jamStatus(`${onto ? `Onto ${onto.name}` : `${parts.length} new instrument track${parts.length === 1 ? '' : 's'}`}${left.length ? `; left out: ${left.join(', ')}` : ''}.`);
}
$('jam-import').onchange = (e: Event & { target: HTMLInputElement }) => {
  const file = e.target.files![0];
  e.target.value = '';
  if (file && jam.song && canEdit()) importFile(file).catch((err: Error) => jamStatus(err.message));
};
// ---------- audio files dropped on the timeline (desktop; also in the song's own window): onto a track's lane at the drop
// point (snapped like a move: Snap, Alt or Shift free), or below the tracks onto a new one; more files stack onto new
// tracks at the same point. A ghost region shows where while dragging. Never sent to chat (files.js skips #jam-dialog).
function dropPlace(e: DragEvent) {
  const row = (e.target as Element).closest?.('#jam-rows .jam-row'),
    lane = (row ?? $('jam-rows').querySelector('.jam-row'))?.querySelector('.jam-lane'),
    box = $('jam-tracks');
  const left = lane ? lane.getBoundingClientRect().left : box.getBoundingClientRect().left + headW() - box.scrollLeft;
  const track: number | undefined = jam.song?.tracks.find((t: any) => row && String(t.id) === row.dataset.id)?.id; // the new track's ghost row has none
  return { track, row: track === undefined ? null : row, start: dropStart(e.clientX - left, jam.pps, beat(), jam.snap && !e.altKey && !e.shiftKey) };
}
function dropGhost(e?: DragEvent) {
  clearTimeout(jam.ghostTimer);
  const g = (jam.ghost ??= el('div', { className: 'jam-drop-ghost' }));
  if (!e) {
    g.remove();
    jam.ghostRow?.remove();
    return;
  }
  const { row, start } = dropPlace(e);
  jam.ghostRow ??= el('div', { className: 'jam-row jam-drop-new' }, el('div', { className: 'jam-head-cell', textContent: 'New track' }), el('div', { className: 'jam-lane' }));
  if (row) jam.ghostRow.remove();
  else $('jam-rows').append(jam.ghostRow);
  g.style.setProperty('--x', start / RATE);
  (row ?? jam.ghostRow).querySelector('.jam-lane').append(g);
  jam.ghostTimer = setTimeout(dropGhost, 200); // dragover comes every ~50 ms while a file is over the song: gone once it leaves
}
const draggingFiles = (e: DragEvent) => e.dataTransfer?.types.includes('Files');
$('jam-dialog').addEventListener('dragover', (e: DragEvent) => {
  if (!draggingFiles(e)) return;
  e.preventDefault();
  if (canEdit() && jam.song) dropGhost(e);
});
$('jam-dialog').addEventListener('drop', async (e: DragEvent) => {
  if (!draggingFiles(e)) return;
  e.preventDefault();
  e.stopPropagation();
  const place = jam.song && dropPlace(e),
    all = [...e.dataTransfer!.files];
  const files = all.filter((f) => !jam.out.has(`${f.name}|${f.size}`)); // not a region dragged out of here and let go over it
  dropGhost();
  if (!place || !all.length) return;
  if (!files.length) return jamStatus("That's this song's own region.");
  if (!canEdit()) return jamStatus(desktop ? 'Wait for the take: nothing in this song can change while they record.' : 'Import files in the desktop app.');
  const rec = recOn(place.track); // said before decoding the file
  if (rec) return jamStatus(`${rec === 'You' ? 'You are' : `${rec} is`} recording on that track: drop it on another track, or below them for a new one.`);
  const audio = files.filter((f) => [...JAM_EXTS, ...MID_EXTS].includes(f.name.split('.').pop()!.toLowerCase()));

  if (!audio.length) return jamStatus(files.every((f) => f.type.startsWith('image/')) ? 'Pictures go in chat: drop them there.' : 'WAV, AIFF, FLAC, Ogg, MP3 or MIDI only.');
  try {
    for (const [k, f] of audio.entries()) await importFile(f, k ? undefined : place.track, place.start); // one at a time: the room's tickets
    if (audio.length < files.length) jamStatus(`Only audio goes on the timeline: ${files.length - audio.length} other file${files.length - audio.length === 1 ? '' : 's'} left out.`);
  } catch (err: any) {
    jamStatus(err.message);
  }
});
export { importFile, importMid, stored, dropGhost, dropPlace, bufferOf, cacheAll, cacheOf, paintMove };
