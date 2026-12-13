const { app, BrowserWindow, Menu, ipcMain, desktopCapturer, net, session, shell, systemPreferences } = require('electron');
const path = require('path');
const { pathToFileURL } = require('url');
const os = require('os');
const fs = require('fs');
const { execFile, spawn } = require('child_process');
const { autoUpdater } = require('electron-updater');
const { startHost } = require('./host');

// Per-app sound for the mixer (Windows 11: WASAPI process loopback). Optional dependency: absent on mac.
let LoopbackCapture = null;
try { ({ LoopbackCapture } = require('loopback-capture')); } catch {}
const captures = new Map(); // key from the renderer -> LoopbackCapture

const PORT = 7777;
let host = null;
let picked = null; // { id, name } chosen in our share picker

function createWindow() {
  const win = new BrowserWindow({
    width: 1280, height: 800, minWidth: 900, minHeight: 600,
    backgroundColor: '#1e1f22',
    webPreferences: { preload: path.join(__dirname, 'preload.js') },
  });
  win.setMenuBarVisibility(false);
  win.webContents.on('did-start-loading', () => { // page reloads on disconnect
    [...captures.keys()].forEach(stopCapture);
    if (native.open) nativeRun('editor', { show: false }).then(() => nativeRun('close')).catch(() => {}); // the page reopens it if it rejoins voice
  });
  // Only our own page may load here: a remote page in this window would get window.pingFloyd (screens, app sound, host).
  // Not any file: either (a file dropped on the window would load, an .html one with window.pingFloyd).
  const page = pathToFileURL(path.join(__dirname, 'renderer', 'index.html')).href;
  const ours = (url) => url.split(/[?#]/)[0] === page;
  win.webContents.on('will-navigate', (e, url) => { if (!ours(url)) e.preventDefault(); });
  win.webContents.on('will-redirect', (e, url) => { if (!ours(url)) e.preventDefault(); });
  // A link in chat (target=_blank) opens in the user's browser: http(s) only, so no file:, smb: or app protocols
  win.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:\/\//i.test(url)) shell.openExternal(url).catch(() => {}); // e.g. no default browser
    return { action: 'deny' };
  });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));
}

app.whenReady().then(() => {
  if (process.platform === 'darwin') systemPreferences.askForMediaAccess('microphone');
  // Win/Linux hide the menu bar but its shortcuts still fire (Ctrl+R reload drops the call). Mac keeps it for Cmd+C/V.
  else Menu.setApplicationMenu(null);

  // getDisplayMedia() in the page lands here; grant the source the user picked in our own picker.
  session.defaultSession.setDisplayMediaRequestHandler((request, callback) => {
    if (!picked) return callback(null);
    // System audio loopback works on Windows and macOS 14.2+; Linux shares video only.
    const audio = request.audioRequested && process.platform !== 'linux' ? 'loopback' : undefined;
    callback({ video: picked, audio });
    picked = null;
  });

  ipcMain.handle('list-sources', async () => {
    const sources = await desktopCapturer.getSources({ types: ['screen', 'window'], thumbnailSize: { width: 320, height: 180 } });
    return sources.map((s) => ({ id: s.id, name: s.name, thumb: s.thumbnail.toDataURL() }));
  });

  ipcMain.handle('pick-source', (_e, src) => {
    picked = { id: String(src.id), name: String(src.name) };
  });

  ipcMain.handle('start-host', async (_e, password) => {
    if (host) {
      host.setPassword(password); // hosting again with a new password: use it instead of silently keeping the old one
    } else {
      const next = startHost({ port: PORT, password, dataFile: path.join(app.getPath('userData'), 'chat.json') });
      try { await next.ready; } catch (e) { throw new Error(`Could not host on port ${PORT}: ${e.message}`); }
      host = next;
    }
    // Tailscale addresses are 100.64.0.0/10; list them first so the host knows what to give friends.
    const ips = Object.values(os.networkInterfaces()).flat()
      .filter((i) => i.family === 'IPv4' && !i.internal).map((i) => i.address)
      .sort((a, b) => isTailscale(b) - isTailscale(a));
    return { ips };
  });

  // Asked when someone first turns their camera on, not at launch: most people never use it.
  ipcMain.handle('camera-access', () => process.platform !== 'darwin' || systemPreferences.askForMediaAccess('camera'));
  // checked on joining voice: with access off, Electron's getUserMedia still succeeds, with silence
  ipcMain.handle('mic-access', () => process.platform !== 'darwin' || systemPreferences.askForMediaAccess('microphone'));

  ipcMain.handle('list-apps', () => listApps());

  // name: an app from listApps, or null for every sound except Ping Floyd's own (screen share, no echo of friends)
  ipcMain.handle('start-app-audio', async (e, key, name) => {
    if (!LoopbackCapture || process.platform !== 'win32') throw new Error(appAudioMissing());
    let app = name && apps.find((a) => a.name === name);
    if (name && !(app && alive(app.pid))) app = (await listApps()).find((a) => a.name === name);
    if (name && !app) throw new Error(`${name} isn't open.`);
    const cap = new LoopbackCapture();
    const send = (chunk) => !e.sender.isDestroyed() && e.sender.send('app-audio', key, chunk);
    // both include child processes: Chrome plays sound from a child, and so does Ping Floyd itself
    try { name ? cap.start(app.pid, send) : cap.startSystemAudio(send, process.pid); } catch (err) {
      const build = Number(os.release().split('.')[2]);
      throw new Error(build < 20348 ? 'Capturing one app\'s sound needs Windows 11.' : `Could not capture ${app?.label ?? 'sound'}: ${err.message}`);
    }
    captures.set(key, cap);
  });

  ipcMain.handle('stop-app-audio', (_e, key) => stopCapture(key));

  ipcMain.handle('native-available', () => !!NATIVE_EXE);
  ipcMain.handle('native-call', (e, cmd, args) => {
    if (!NATIVE_EXE) throw new Error('The native guitar engine isn\'t in this build.');
    native.owner = e.sender; // events and PCM go to this window
    return nativeRun(String(cmd), args && typeof args === 'object' ? args : {});
  });

  ipcMain.handle('update-state', () => update);
  // Restart now (silent install, then relaunch), or on mac open the new dmg. The URL is ours, never the page's.
  ipcMain.handle('install-update', () => (update.url ? shell.openExternal(update.url)
    : update.state === 'ready' && autoUpdater.quitAndInstall(true, true)));

  createWindow();
  const check = () => checkForUpdates().catch((e) => console.warn('update check', e.message));
  check();
  setInterval(check, 30 * 60 * 1000); // an app left open finds a release within half an hour (a small file; releases come often)
});

// Updates come from the room server (server/worker.js, /update). Windows and Linux download in the background, check
// the sha512, and install on quit or from the footer's Restart button.
// shortcut: macOS won't update an ad-hoc signed app in place, so mac only gets a link to the new dmg; needs an Apple Developer ID.
const UPDATES = 'https://ping.shittydev.com/update'; // same as build.publish.url in package.json
async function checkForUpdates() {
  if (!app.isPackaged) return;
  if (process.platform !== 'darwin') return autoUpdater.checkForUpdates();
  // net.fetch: the system proxy, like everything else (Node's fetch ignores it)
  const version = (await (await net.fetch(`${UPDATES}/latest.yml`)).text()).match(/^version: (\S+)/m)?.[1]; // Windows' file
  if (version && version !== app.getVersion()) {
    setUpdate({ state: 'available', next: version, url: `${UPDATES}/PingFloyd-${version}-mac-${process.arch}.dmg` });
  }
}

// What the footer shows: this version, and an update on its way ('downloading', then 'ready'), or on mac 'available'.
// Kept here so a page reload (reconnect) shows it again.
let update = { current: app.getVersion() };
function setUpdate(changes) {
  update = { ...update, ...changes };
  BrowserWindow.getAllWindows().forEach((w) => w.webContents.send('update', update));
}
autoUpdater.on('update-available', (info) => setUpdate({ state: 'downloading', next: info.version, percent: 0 }));
autoUpdater.on('download-progress', (p) => setUpdate({ percent: Math.floor(p.percent) }));
autoUpdater.on('update-downloaded', (info) => setUpdate({ state: 'ready', next: info.version }));
autoUpdater.on('error', () => update.state === 'downloading' && setUpdate({ state: undefined })); // retried at the next check

function stopCapture(key) {
  try { captures.get(key)?.stop(); } catch (e) { console.warn('stop capture', e); }
  captures.delete(key);
}

const appAudioMissing = () => (process.platform === 'win32'
  ? 'App sound isn\'t available in this build (the loopback-capture package is missing).'
  : 'Picking an app\'s sound works on Windows only for now.');
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
let apps = []; // last listApps result: mix rebuilds reuse it instead of running PowerShell (~1 s) per app

// Apps with an open window: their sound can be picked in the mixer. name = process name (stable across restarts).
function listApps() {
  if (process.platform !== 'win32' || !LoopbackCapture) return Promise.reject(new Error(appAudioMissing()));
  const ps = 'Get-Process | Where-Object MainWindowTitle | Select-Object Id, ProcessName, Description | ConvertTo-Json -Compress';
  return new Promise((resolve, reject) => execFile('powershell.exe', ['-NoProfile', '-Command', ps], { windowsHide: true }, (err, out) => {
    if (err) return reject(err);
    const seen = new Set();
    apps = [].concat(JSON.parse(out || '[]'))
      .filter((p) => p.Id !== process.pid && !seen.has(p.ProcessName) && seen.add(p.ProcessName))
      .map((p) => ({ pid: p.Id, name: p.ProcessName, label: p.Description || p.ProcessName }))
      .sort((a, b) => a.label.localeCompare(b.label));
    resolve(apps);
  }));
}

const isTailscale = (ip) => { const [a, b] = ip.split('.').map(Number); return a === 100 && b >= 64 && b <= 127; };

app.on('window-all-closed', () => app.quit());
app.on('will-quit', nativeStop);

// ---------- native guitar engine (native-monitor/engine: pf-host, Windows for now)
// pf-host runs the interface (ASIO) and the TONE3000 plug-in in the driver's callback. Commands go to its stdin as JSON
// lines, replies and events come back on stderr, and its stdout is the processed stereo as 16-bit 48 kHz PCM, sent to
// the page like Add app's chunks (app-audio.js). Started on demand. After a crash it is restarted with the last device,
// plug-in state and monitoring (the call goes on: the page's worklet plays silence meanwhile). The plug-in's state (the
// tone) is saved per guitar strip (the page's input.key) in userData/racks/<key>.json and restored when it opens.
// A test copy (--mute-audio, which doesn't reach pf-host) or PF_NATIVE_NULL gets only pf-host's null device (no audio
// I/O, a test tone) and never a real interface: nothing a test runs can play through speakers.
const NATIVE_TEST = !!process.env.PF_NATIVE_NULL || process.argv.includes('--mute-audio');
const NATIVE_EXE = process.platform === 'win32' ? [app.isPackaged && path.join(process.resourcesPath, 'pf-host.exe'),
  path.join(__dirname, 'native-monitor/engine/build/out/pf-host_artefacts/Release/pf-host.exe')].find((f) => f && fs.existsSync(f)) : null;
const native = { proc: null, ready: null, waiting: new Map(), id: 0, owner: null, open: null, opened: null, loaded: null, wasLoaded: false, monitor: null, crashes: [],
  key: null, rack: {}, applied: false }; // rack: { amp: base64 state } of the strip with that key
const RACK_KEY = /^[\w-]{1,64}$/;
const rackFile = (key) => path.join(app.getPath('userData'), 'racks', `${key}.json`);
function rackSave() {
  if (!native.key) return;
  const f = rackFile(native.key);
  try {
    fs.mkdirSync(path.dirname(f), { recursive: true });
    fs.writeFileSync(`${f}.tmp`, JSON.stringify(native.rack));
    fs.renameSync(`${f}.tmp`, f); // never a half-written file
  } catch (e) { nativeSend({ event: 'error', message: `Your guitar settings weren't saved: ${e.message}` }); }
}
// The saved rack into the running plug-in (after load: on open, and after a crash)
async function rackApply() {
  native.applied = true;
  if (typeof native.rack.amp === 'string') await nativeCmd('setState', { state: native.rack.amp }).catch((e) => console.warn('rack', e.message));
}
const nativeSend = (ev) => native.owner && !native.owner.isDestroyed() && native.owner.send('native-event', ev);

function nativeStart() {
  if (native.proc) return native.ready;
  const proc = native.proc = spawn(NATIVE_EXE, [], { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
  native.ready = new Promise((resolve, reject) => {
    native.onReady = resolve;
    proc.once('error', reject);
    proc.once('exit', () => reject(new Error('The guitar engine didn\'t start.'))); // e.g. a missing DLL: no caller waits forever
  });
  native.ready.catch(() => {});
  let rest = Buffer.alloc(0), text = '';
  proc.stdout.on('data', (d) => {
    const all = rest.length ? Buffer.concat([rest, d]) : d;
    const n = all.length - (all.length % 4); // whole stereo frames only
    rest = all.subarray(n);
    if (n && native.owner && !native.owner.isDestroyed()) native.owner.send('native-pcm', all.subarray(0, n));
  });
  proc.stderr.setEncoding('utf8'); // a UTF-8 character split across two chunks stays whole
  proc.stderr.on('data', (d) => {
    text += d;
    for (let i; (i = text.indexOf('\n')) >= 0; text = text.slice(i + 1)) nativeLine(text.slice(0, i));
  });
  proc.stdin.on('error', () => {}); // it died: 'exit' handles that
  proc.on('exit', (code) => nativeExit(proc, code));
  // the plug-in's state (its tone) changes in its own window: fetch it now and then to save, and to restore after a crash
  native.poll = setInterval(async () => {
    if (!native.applied || native.proc !== proc) return;
    const { state } = await nativeCmd('getState').catch(() => ({}));
    if (state && state !== native.rack.amp) { native.rack.amp = state; rackSave(); }
  }, 5000);
  return native.ready;
}

function nativeLine(line) {
  let m;
  try { m = JSON.parse(line); } catch {}
  if (!m || typeof m !== 'object') return console.log('pf-host:', line); // a plug-in's own logging (a bare `null` line threw below)
  if (m.event === 'ready') return native.onReady(m);
  if (m.id) { native.waiting.get(m.id)?.(m); return native.waiting.delete(m.id); }
  if (m.event === 'closed') native.opened = null; // the interface went away
  nativeSend(m);
}

function nativeCmd(cmd, args = {}) {
  if (!native.proc) return Promise.reject(new Error('The guitar engine isn\'t running.'));
  const id = ++native.id;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => native.waiting.get(id)?.({ ok: false, error: `the guitar engine didn't answer (${cmd})` }), 20000);
    native.waiting.set(id, (m) => { clearTimeout(timer); native.waiting.delete(id); return m.ok ? resolve(m) : reject(new Error(m.error)); });
    native.proc.stdin.write(`${JSON.stringify({ ...args, id, cmd })}\n`);
  });
}

// The page's commands, checked here (it never picks a plug-in file). Opening the same device again, or loading the
// plug-in again, answers from what is already running: a mix rebuild must not reopen the interface.
async function nativeRun(cmd, args = {}) {
  await nativeStart();
  if (cmd === 'list') {
    const { types } = await nativeCmd('list');
    return types.filter((t) => (NATIVE_TEST ? t.type === 'null' : t.type === 'ASIO'));
  }
  if (cmd === 'open') {
    const open = { type: String(args.type), device: String(args.device), buffer: [64, 128, 256].includes(args.buffer) ? args.buffer : 64,
      inputs: Array.isArray(args.inputs) ? args.inputs.filter((c) => [0, 1].includes(c)) : [0] };
    if (open.type !== (NATIVE_TEST ? 'null' : 'ASIO')) throw new Error('No such device.'); // only what list offers: never WASAPI/DirectSound speakers
    const key = JSON.stringify(open);
    if (native.opened?.key === key) return native.opened.reply;
    native.open = open;
    native.opened = null;
    const reply = await nativeCmd('open', { ...open, rate: 48000 });
    native.opened = { key, reply };
    return reply;
  }
  if (cmd === 'close') {
    native.open = native.opened = native.monitor = null;
    return nativeCmd('close');
  }
  if (cmd === 'load') {
    native.loaded ??= nativeCmd('load').then((r) => { native.wasLoaded = true; return r; });
    return native.loaded.catch((e) => {
      native.loaded = null; // tried again next time (installed meanwhile)
      if (/not installed/.test(e.message)) return { missing: true };
      throw e;
    });
  }
  // the strip's saved rack (input.key), applied once per running engine
  if (cmd === 'restore') {
    const key = String(args.key);
    if (!RACK_KEY.test(key)) throw new Error('Bad guitar strip key.');
    if (native.key === key && native.applied) return { restored: true };
    let rack = null;
    try { rack = JSON.parse(fs.readFileSync(rackFile(key), 'utf8')); } catch {} // none yet
    Object.assign(native, { key, rack: rack && typeof rack === 'object' ? rack : {} });
    await rackApply();
    return { restored: !!rack };
  }
  if (cmd === 'forget') { // the strip was removed
    if (!RACK_KEY.test(String(args.key))) throw new Error('Bad guitar strip key.');
    if (native.key === args.key) Object.assign(native, { key: null, rack: {}, applied: false });
    return fs.promises.rm(rackFile(args.key), { force: true });
  }
  if (cmd === 'setState') { // a state saved by an older version (the page's IndexedDB)
    if (typeof args.state !== 'string' || !native.applied) return {};
    native.rack.amp = args.state;
    rackSave();
    return nativeCmd('setState', { state: args.state });
  }
  if (cmd === 'monitor') return nativeCmd('monitor', native.monitor = { on: !!args.on });
  if (cmd === 'editor') return nativeCmd('editor', { show: !!args.show });
  if (cmd === 'stats') return nativeCmd('stats');
  throw new Error(`Unknown guitar engine command: ${cmd}`);
}

function nativeExit(proc, code) {
  if (native.proc !== proc) return;
  clearInterval(native.poll);
  native.proc = null;
  native.waiting.forEach((done) => done({ ok: false, error: 'the guitar engine stopped' }));
  const { open, wasLoaded, applied } = native;
  Object.assign(native, { opened: null, loaded: null, wasLoaded: false, applied: false });
  if (!open || native.quitting) return;
  native.crashes = native.crashes.filter((t) => Date.now() - t < 60000);
  if (native.crashes.push(Date.now()) > 3) {
    native.open = null;
    return nativeSend({ event: 'error', message: 'The guitar engine keeps stopping. Check your interface\'s driver, or take out the last effect you added.' });
  }
  nativeSend({ event: 'restarting', code });
  setTimeout(async () => {
    if (native.open !== open) return; // the page closed the device (left voice) or opened another meanwhile
    try {
      await nativeRun('open', open);
      if (wasLoaded) await nativeRun('load');
      if (wasLoaded && applied) await rackApply();
      if (native.monitor) await nativeRun('monitor', native.monitor); // as it is now: a Deafen may have come meanwhile
      nativeSend({ event: 'restarted' });
    } catch (e) { nativeSend({ event: 'error', message: `The guitar engine stopped and couldn't restart: ${e.message}` }); }
  }, 500);
}

function nativeStop() {
  native.quitting = true;
  native.proc?.stdin.end(); // pf-host closes its device and quits when its stdin closes
}
