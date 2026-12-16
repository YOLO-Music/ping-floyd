// The jam room's files on disk (moved out of main.js): the jam-file IPC (cache, takes, export, drag) and the paths and
// checks native-host.js uses for pf-host's jam commands. main.js calls setup() in app.whenReady.
import electron from 'electron';
import path from 'path';
import fs from 'fs';
import crypto from 'crypto';
import { driveUpload } from './drive-upload.ts';
import * as exportFile from './export-file.js';
import { JAM, RIFF, jamInt, audioOk } from '../shared/rules.ts';
const { app, BrowserWindow, dialog, ipcMain, nativeImage, net, shell } = electron;
type Win = Electron.BrowserWindow;
type Deps = { native: { takes: Map<string, any> }; strand: (take: string) => void; win: () => Win | null; pops: Record<string, Win> };
// The page's arguments: checked here, field by field (the trust boundary)
type Args = Record<string, any>;
// main.js's (setup): native-host.js's state and strand (no circular require), the app's window (a getter) and its pop-outs
let native: Deps['native'], strand: Deps['strand'], win: Deps['win'], pops: Deps['pops'], EXPORT_TEST: string | null | undefined;

// ---------- jam room (renderer/jam.js): pf-host plays a song's timeline (on the track bus: your monitor, and the call,
// so the room hears it with you) and records takes. The page names clips by blob id and takes by take id, never a path:
// main keeps the files, downloads and uploaded takes in userData/jam-cache/<blob>.<ext>, takes not uploaded yet in
// userData/takes/<take>.flac. A deleted song's files leave the cache (forget). shortcut: a deleted take's file stays in
// the cache until its song goes; prune by the room's songs if it grows.
// A take's dry copy (#512, mix mode #474: before its rack or noise suppression) waits beside it as
// takes/<take>-dry.<ext> and moves to userData/dry/<take>.<ext> when the take is kept; it never leaves this computer
// (the song's clip names it by dry.key, the take id). It goes with a dropped take, and with its song (forget {dry}).
const JAM_ID = /^[\w-]{1,100}$/; // the room's blob ids, or Google Drive file ids
const jamPath = (dir: string, id: unknown, ext: string) => {
  if (!JAM_ID.test(String(id)) || !JAM.EXTS.includes(ext)) throw new Error('No such clip.'); // what pf-host reads (by extension)
  return path.join(app.getPath('userData'), dir, `${id}.${ext}`);
};
const cached = (c: Args | null | undefined) => jamPath('jam-cache', c?.blob, c?.ext);
const takeFile = (take: string, ext = 'flac') => jamPath('takes', take, ext === 'wav' ? 'wav' : 'flac'); // wav: pf-host's FLAC conversion failed
const dryFiles = (take: string) => ['flac', 'wav'].flatMap((ext) => [takeFile(`${take}-dry`, ext), jamPath('dry', take, ext)]); // pending, kept
const jamBool = (v: unknown) => v === true;
// a piece flipped to Dry (Mix, #478; jam-pass.js playable's dryTake): its take's dry copy on this computer, else its own file
const dryOr = (c: Args | null | undefined) => (c?.dryTake !== undefined && dryFiles(c.dryTake).find((f) => fs.existsSync(f))) || cached(c);
// The disk side, with or without pf-host (the desktop app without it still caches downloads)
// Windows: a file just written can be held for a while (pf-host's converter closing it, an antivirus scan or the indexer):
// EPERM/EBUSY/EACCES on rename. Retry ~5 s, backing off; then copy it and delete the original (its own retries; a file
// still held stays behind: a later launch offers it again as a take, which only costs a duplicate prompt).
async function renameRetry(from: string, to: string) {
  const busy = (err: any) => ['EPERM', 'EBUSY', 'EACCES'].includes(err.code);
  for (let i = 0, wait = 50, waited = 0; ; i++) {
    try {
      return await fs.promises.rename(from, to);
    } catch (err) {
      if (!busy(err)) throw err;
      if (waited >= 5000) break;
    }
    await new Promise((r) => setTimeout(r, wait));
    waited += wait;
    wait = Math.min(1000, wait * 2);
  }
  await fs.promises.copyFile(from, to);
  await fs.promises.rm(from, { force: true, maxRetries: 10, retryDelay: 200 }).catch(() => {});
}
async function jamFiles(cmd: string, a: Args, e: Electron.IpcMainInvokeEvent) {
  if (cmd === 'has')
    return (Array.isArray(a.clips) ? a.clips : [])
      .filter((c: Args) => {
        try {
          return fs.existsSync(cached(c));
        } catch {
          return false;
        }
      })
      .map((c: Args) => c.blob);
  if (cmd === 'get') return fs.promises.readFile(dryOr(a));
  if (cmd === 'put') {
    // a download, or an imported file to upload
    if (!(a.bytes instanceof Uint8Array) || a.bytes.length > JAM.DRIVE_MAX) throw new Error('That file is too big.');
    const f = cached(a);
    if (!audioOk(a.ext, a.bytes, false, a.old === true)) throw new Error(`That file isn't ${a.ext} audio.`); // the only way others' bytes reach pf-host; old: a room's file from before the check (cacheOf)
    await fs.promises.mkdir(path.dirname(f), { recursive: true });
    try {
      await fs.promises.writeFile(`${f}.tmp`, a.bytes);
      return await renameRetry(`${f}.tmp`, f);
    } catch (err) {
      await fs.promises.rm(`${f}.tmp`, { force: true }).catch(() => {}); // a full disk or a held file: no leftover (forget removes only f)
      throw err;
    }
  }
  if (cmd === 'rec') return recTake(a);
  if (cmd === 'take') return fs.promises.readFile(takeFile(a.take, a.ext)); // its bytes, to upload
  if (cmd === 'keep') {
    // uploaded: it is that blob now. Its dry copy first: a failed keep is retried, and the take then must still be there
    for (const ext of ['flac', 'wav']) {
      const from = takeFile(`${a.take}-dry`, ext),
        d = jamPath('dry', a.take, ext);
      if (!fs.existsSync(from)) continue;
      await fs.promises.mkdir(path.dirname(d), { recursive: true });
      await renameRetry(from, d);
    }
    const f = cached({ blob: a.blob, ext: a.ext === 'wav' ? 'wav' : 'flac' });
    await fs.promises.mkdir(path.dirname(f), { recursive: true });
    await renameRetry(takeFile(a.take, a.ext), f);
    return void native.takes.delete(a.take);
  }
  if (cmd === 'drop') {
    for (const key of [a.take, `${a.take}-dry`]) {
      // a browser take's writers (recTake), its dry copy's too
      await recs
        .get(key)
        ?.fh.close()
        .catch(() => {});
      recs.delete(key);
    }
    // and its pending dry copy; a kept one (a keep that moved it, then failed) goes only with its song (forget)
    await Promise.all(['flac', 'wav'].flatMap((ext) => [takeFile(a.take, ext), takeFile(`${a.take}-dry`, ext)]).map((f) => fs.promises.rm(f, { force: true })));
    return void native.takes.delete(a.take);
  }
  if (cmd === 'dry') {
    // which of these take ids (a clip's dry.key) have their dry copy on this computer, pending or kept
    const keys = Array.isArray(a.keys) ? a.keys.filter((k: unknown) => JAM_ID.test(String(k))) : [];
    return keys.filter((k) => dryFiles(k).some((f) => fs.existsSync(f)));
  }
  if (cmd === 'move') return renameRetry(cached(a), cached({ blob: a.to, ext: a.ext })); // an import: its blob id now
  if (cmd === 'forget') {
    // a deleted song's files ({blob, ext}) and dry copies ({dry: key})
    for (const c of Array.isArray(a.clips) ? a.clips : []) {
      let files: string[] = [];
      try {
        files = c?.dry !== undefined ? dryFiles(c.dry) : [cached(c)];
      } catch {} // a bad name: nothing of ours
      for (const f of files) await fs.promises.rm(f, { force: true }).catch(() => {});
    }
    return;
  }
  if (cmd === 'pending') {
    // takes not uploaded: done (the upload failed) or cut short (pf-host or the app stopped)
    const names = await fs.promises.readdir(path.join(app.getPath('userData'), 'takes')).catch(() => []);
    for (const n of names) {
      const take = n.split('.')[0];
      if (JAM_ID.test(take) && !take.endsWith('-dry') && !native.takes.has(take)) strand(take); // a dry copy waits with its take
    }
    return [...native.takes.values()].filter(Boolean);
  }
  if (cmd === 'drive') {
    // to the room's Google Drive from disk: only a session URL Google's upload API made (the room got it)
    if (!/^https:\/\/www\.googleapis\.com\/upload\/drive\/v3\/files\?/.test(String(a.url))) throw new Error('Not a Google Drive upload.');
    return driveUpload(a.url, a.take !== undefined ? takeFile(a.take, a.ext) : cached(a), { fetch: (u, o) => net.fetch(u, o) }); // the system proxy
  }
  if (cmd === 'export') return jamExport(a, e);
  if (cmd === 'saveTake') return saveTake(a);
  if (cmd === 'riff') {
    // a chat riff (renderer/riff.js): 1-2 channels, ≤ 60 s, as MP3 192 (a worker), its bytes back
    exportFile.checkAudio('mp3-192', a.channels);
    if (a.channels[0].length > JAM.RATE * RIFF.SECONDS + JAM.RATE) throw new Error('A riff is up to 60 seconds.'); // a second's slack: the recorder stops itself at 60
    return exportFile.encode('mp3-192', a.channels);
  }
  if (cmd === 'exportDir') {
    // stems: a folder picked once, named by a token for 10 min
    const dir = EXPORT_TEST ?? (await pickDir());
    if (!dir) return { canceled: true };
    const token = crypto.randomUUID();
    exportDirs.set(token, { dir, until: Date.now() + 10 * 60e3 });
    return { token };
  }
  if (cmd === 'reveal') return void (lastExport && shell.showItemInFolder(lastExport));
  if (cmd === 'dragFile') return dragFile(a);
  if (cmd === 'drag') return startDrag(a, e);
  throw new Error(`Unknown jam file command: ${cmd}`);
}
// Export (renderer/jam-export.js mixes the song offline): the page sends {name, format, channels} and never names a path.
// One file: the save dialog (default <Downloads>/<song>.<ext>); stems: {token} from exportDir, each a new file in that
// folder ("<name> (2)" rather than overwrite). Encoded here (export-file.js: WAV, MP3 in a worker thread).
// PF_EXPORT_DIR (a test copy only, an absolute folder) skips both dialogs (EXPORT_TEST, set in setup).
const exportDirs = new Map<string, { dir: string; until: number }>(); // token -> { dir, until }
let lastExport: string | null = null; // the last file written (reveal)
const dialogWin = () => (BrowserWindow.getFocusedWindow() ?? win()) as Win; // null (no window yet): Electron's dialogs take it as no parent
async function pickDir() {
  const { canceled, filePaths } = await dialog.showOpenDialog(dialogWin(), { title: 'Export stems to', defaultPath: app.getPath('downloads'), properties: ['openDirectory', 'createDirectory'] });
  return canceled ? null : filePaths[0];
}
async function jamExport(a: Args, e: Electron.IpcMainInvokeEvent) {
  const format: keyof typeof exportFile.FORMATS = a.format,
    channels: Float32Array[] = a.channels; // checked next
  exportFile.checkAudio(format, channels);
  const ext = exportFile.FORMATS[format],
    base = exportFile.safeName(typeof a.name === 'string' ? a.name : '');
  let dir = EXPORT_TEST,
    file: string | null = null;
  if (a.token !== undefined) {
    for (const [t, d] of exportDirs) if (d.until < Date.now()) exportDirs.delete(t);
    const d = exportDirs.get(String(a.token));
    if (!d) throw new Error('Pick the folder again: that one expired.');
    d.until = Date.now() + 10 * 60e3; // 10 min from its last stem: a long song's stems take a while
    dir = d.dir;
  } else if (!dir) {
    const r = await dialog.showSaveDialog(dialogWin(), {
      title: 'Export',
      defaultPath: path.join(app.getPath('downloads'), `${base}.${ext}`),
      filters: [ext === 'mp3' ? { name: 'MP3 audio', extensions: ['mp3'] } : { name: 'WAV audio', extensions: ['wav'] }]
    });
    if (r.canceled || !r.filePath) return { canceled: true };
    file = r.filePath; // the dialog asked before replacing a file
  }
  const bytes = await exportFile.encode(format, channels, (p: number) => !e.sender.isDestroyed() && e.sender.send('jam-progress', p));
  if (file) await fs.promises.writeFile(file, bytes);
  else file = await exportFile.writeNew(dir!, base, ext, bytes); // EXPORT_TEST or the token's: no dialog without one
  lastExport = file;
  return { saved: path.basename(file) };
}
// A take whose song is gone (renderer/jam.js takeToFile): a copy of its own file where the save dialog says (default
// <Downloads>/<name>.<ext>; PF_EXPORT_DIR in tests, never over a file). The page names the take id, never a path; it
// drops the take only after {saved}.
async function saveTake(a: Args) {
  const ext = a.ext === 'wav' ? 'wav' : 'flac',
    from = takeFile(a.take, ext),
    base = exportFile.safeName(typeof a.name === 'string' ? a.name : '');
  await fs.promises.access(from);
  let file: string;
  if (EXPORT_TEST) file = await exportFile.writeNew(EXPORT_TEST, base, ext, await fs.promises.readFile(from));
  else {
    const r = await dialog.showSaveDialog(dialogWin(), {
      title: 'Save take',
      defaultPath: path.join(app.getPath('downloads'), `${base}.${ext}`),
      filters: [{ name: ext === 'wav' ? 'WAV audio' : 'FLAC audio', extensions: [ext] }]
    });
    if (r.canceled || !r.filePath) return { canceled: true };
    file = r.filePath; // the dialog asked before replacing a file
    await fs.promises.copyFile(from, file);
  }
  lastExport = file;
  return { saved: path.basename(file) };
}
// A region dragged out (renderer/jam-export.js dragGrip): dragFile makes its file beforehand, a copy of the cached file
// ({name, blob, ext}: a clone where the disk can, never a hard link: a drop target that edits it in place would change
// the cache), {name, mid} a MIDI region's .mid (1 MB at most) or {name, channels} written as a WAV 24 (export-file.js: in a worker), as
// userData/jam-drag/<uuid>/<name>.<ext> → {id, name, size} (name and size: the page knows its own region dropped back).
// At most DRAGS_READY wait there (the oldest goes). drag {id, pop} moves its folder to jam-dragged (a drop target may
// keep reading it: a DAW that links files in place) and starts the OS drag with it, from the window the pointer is in
// (the song's own, pop). The page names neither. jam-drag is emptied at launch and on quit; jam-dragged is never pruned (a saved DAW project links its files in place).
// shortcut: the folder only grows by what people drag out; when it gets big, add a visible folder or a cleanup the user chooses.
const dragDir = () => path.join(app.getPath('userData'), 'jam-drag');
const draggedDir = () => path.join(app.getPath('userData'), 'jam-dragged');
const DRAGS_READY = 8;
const dragFiles = new Map<string, string>(); // id -> its file, oldest first
let dragIcon: Electron.NativeImage | null = null;
async function dragFile(a: Args) {
  const name = typeof a.name === 'string' ? a.name : '';
  if (a.mid !== undefined) {
    // a MIDI region: the .mid the page wrote (renderer/smf.js writeMid), checked to be one
    const ok = a.mid instanceof Uint8Array && a.mid.byteLength <= 2 ** 20 && Buffer.from(a.mid.subarray(0, 4)).toString('latin1') === 'MThd';
    if (!ok) throw new Error("That isn't a MIDI file.");
    const file = exportFile.dragTarget(dragDir(), name, 'mid');
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    await fs.promises.writeFile(file, a.mid);
    return remember(file);
  }
  if (a.channels === undefined) {
    const from = cached(a),
      file = exportFile.dragTarget(dragDir(), name, a.ext);
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    await fs.promises.copyFile(from, file, fs.constants.COPYFILE_FICLONE); // clone if the disk can, else a copy
    return remember(file);
  }
  exportFile.checkAudio('wav24', a.channels);
  const bytes = await exportFile.encode('wav24', a.channels),
    file = exportFile.dragTarget(dragDir(), name, 'wav');
  await fs.promises.mkdir(path.dirname(file), { recursive: true });
  await fs.promises.writeFile(file, bytes);
  return remember(file);
}
async function remember(file: string) {
  const id = path.basename(path.dirname(file)),
    { size } = await fs.promises.stat(file);
  dragFiles.set(id, file);
  const ready = [...dragFiles].filter(([, f]) => f.startsWith(dragDir() + path.sep));
  for (const [old, f] of ready.slice(0, -DRAGS_READY)) {
    dragFiles.delete(old);
    fs.promises.rm(path.dirname(f), { recursive: true, force: true }).catch(() => {});
  }
  return { id, name: path.basename(file), size };
}
async function startDrag(a: Args, e: Electron.IpcMainInvokeEvent) {
  const id = String(a.id);
  let file = dragFiles.get(id);
  if (!file || !fs.existsSync(file)) throw new Error('That file is gone: drag it again.');
  if (file.startsWith(dragDir() + path.sep)) {
    // dragged now: kept past a quit
    const to = path.join(draggedDir(), id);
    await fs.promises.mkdir(draggedDir(), { recursive: true });
    await fs.promises.rename(path.dirname(file), to);
    dragFiles.set(id, (file = path.join(to, path.basename(file))));
  }
  const w = a.pop === true && pops['pf-jam'] && !pops['pf-jam'].isDestroyed() ? pops['pf-jam'].webContents : e.sender;
  dragIcon ??= nativeImage.createFromPath(path.join(import.meta.dirname, '../renderer/icon-192.png')).resize({ width: 48, height: 48, quality: 'best' }); // mac refuses an empty icon
  w.startDrag({ file, icon: dragIcon });
}
const clearDrags = () => fs.rmSync(dragDir(), { recursive: true, force: true });
// A take the page records (a browser strip, renderer/jam-rec.js: no pf-host): userData/takes/<take>.wav, 24-bit PCM.
// {open: true, channels: 1 | 2} makes the file (a fresh uuid) -> {take}; {take, bytes} appends (whole frames; the page
// made them in its audio thread: nothing is encoded here) and rewrites the header, so a crash keeps all of it (pending
// offers it, as pf-host's); {take, end: true, rate} closes it at its rate (48000 ± 0.1%: pf-host's clock against the
// page's, renderer/jam-pass.js fileRate) and passes -> the pending take {take, ext, size, passes}. A reload of the page
// leaves it pending (crashed: placed where it started).
const recs = new Map<string, { fh: fs.promises.FileHandle; ch: number; size: number; pending: Set<Promise<void>> }>(); // take -> { fh, ch, size }
async function recTake(a: Args) {
  if (a.open) {
    const take = crypto.randomUUID(),
      ch = a.channels === 1 ? 1 : 2;
    native.takes.set(take, null); // recording: not offered as pending
    for (const [key, f] of [[take, takeFile(take, 'wav')], ...(a.dry ? [[`${take}-dry`, takeFile(`${take}-dry`, 'wav')]] : [])]) {
      await fs.promises.mkdir(path.dirname(f), { recursive: true });
      const fh = await fs.promises.open(f, 'wx'); // never over a file
      recs.set(key, { fh, ch, size: 0, pending: new Set() });
      await fh.write(exportFile.wavHeader(0, ch, 24, JAM.RATE), 0, 44, 0);
    }
    return { take };
  }
  const key = `${a.take}${a.dry === true ? '-dry' : ''}`,
    r = recs.get(key);
  if (!r) throw new Error('That take is over.');
  if (a.end) {
    // the dry file beside it ends with it, at the same rate (its frames line up with the take's: jam-rec.js)
    const close = async (key: string, r: NonNullable<ReturnType<typeof recs.get>>) => {
      recs.delete(key);
      await Promise.all(r.pending); // appends still landing
      const size = Math.floor(Math.max(0, (await r.fh.stat()).size - 44) / (3 * r.ch)) * 3 * r.ch; // what the file holds, whole frames
      await r.fh.write(exportFile.wavHeader(size, r.ch, 24, jamInt(a.rate, 47952, 48048) ?? JAM.RATE), 0, 44, 0);
      await r.fh.close();
      return size;
    };
    const dry = recs.get(`${key}-dry`),
      size = await close(key, r),
      drySize = dry ? await close(`${key}-dry`, dry) : 0;
    // its passes (the page placed it: renderer/jam-pass.js passesOf), kept for a retry; none: placed where it started
    const passes =
      Array.isArray(a.passes) && a.passes.length <= 1000
        ? a.passes.map((p: any) => ({ in: jamInt(p?.in, 0, 1e10) ?? 0, start: jamInt(p?.start, 0, 1e10) ?? 0, length: jamInt(p?.length, 0, 1e10) ?? 0 }))
        : null;
    // dry: its local copy's key (the take id: takes/<take>-dry.wav, #512's), placed by the same passes
    const one = { take: String(a.take), ext: 'wav', size: 44 + size, ...(passes ? { passes } : { crashed: true }), ...(dry && { dry: { key: String(a.take), ext: 'wav', size: 44 + drySize } }) };
    native.takes.set(one.take, one); // pending until uploaded (keep) or dropped
    return one;
  }
  if (!(a.bytes instanceof Uint8Array) || a.bytes.length % (3 * r.ch) || 44 + r.size + a.bytes.length > JAM.DRIVE_MAX) throw new Error('That take is too long.');
  const at = 44 + r.size;
  r.size += a.bytes.length; // reserved now: appends may overlap
  const done = (async () => {
    await r.fh.write(a.bytes, 0, a.bytes.length, at);
    await r.fh.write(exportFile.wavHeader(r.size, r.ch, 24, JAM.RATE), 0, 44, 0);
  })();
  r.pending.add(done);
  try {
    await done;
  } finally {
    r.pending.delete(done);
  }
}
function recsGone() {
  // the page went (a reload): its takes stay on disk, offered as pending (strand) to the next page
  for (const [take, r] of recs) {
    r.fh.close().catch(() => {});
    native.takes.delete(take);
  }
  recs.clear();
}

function setup({ NATIVE_TEST, ...deps }: Deps & { NATIVE_TEST: boolean }) {
  ({ native, strand, win, pops } = deps);
  EXPORT_TEST = NATIVE_TEST && path.isAbsolute(process.env.PF_EXPORT_DIR ?? '') ? process.env.PF_EXPORT_DIR : null;
  ipcMain.handle('jam-file', (e, cmd: unknown, args: unknown) =>
    jamFiles(String(cmd), args && typeof args === 'object' ? (args as Args) : {}, e).catch((err) => {
      throw exportFile.fileError(err);
    })
  ); // the page never sees a path
}

export { setup, cached, dryOr, takeFile, jamBool, recsGone, clearDrags };
