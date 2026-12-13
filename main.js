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

  ipcMain.handle('tone3000-sign-in', (e, url) => tone3000SignIn(BrowserWindow.fromWebContents(e.sender), url));
  ipcMain.handle('tone3000-sign-out', () => session.fromPartition(T3K_PARTITION).clearStorageData());
  ipcMain.handle('tone3000-download', (_e, url, token) => tone3000Download(url, token));
  if (process.env.PF_TONE3000_BASE) [session.defaultSession, session.fromPartition(T3K_PARTITION)].forEach(fakeTone3000);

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

// TONE3000 sign-in and tone picker (renderer/tone3000.js): TONE3000's own pages in a sandboxed modal window on its
// own session, never in the app window. It ends on the registered loopback callback, caught before it loads (no server).
const T3K = 'https://www.tone3000.com';
const T3K_PARTITION = 'persist:tone3000'; // persist: TONE3000 keeps you signed in between launches (else an email code each time)
const T3K_CALLBACK = 'http://127.0.0.1:47877/tone3000/callback';
function tone3000SignIn(parent, authorizeUrl) {
  // the page may only open TONE3000's sign-in, never another address
  if (typeof authorizeUrl !== 'string' || !authorizeUrl.startsWith(`${T3K}/api/v1/oauth/authorize?`)) return { error: 'not a TONE3000 sign-in address' };
  const ses = session.fromPartition(T3K_PARTITION);
  ses.setPermissionRequestHandler((_wc, _perm, cb) => cb(false)); // Electron grants mic, camera, etc. by default
  ses.setPermissionCheckHandler(() => false); // else enumerateDevices() hands the page every mic, camera and output by name
  // not modal on a Mac: there a modal window is a sheet with no close button (closing it is how you cancel)
  const win = new BrowserWindow({
    parent, modal: process.platform !== 'darwin', width: 1000, height: 760, title: 'TONE3000', autoHideMenuBar: true, backgroundColor: '#000000',
    webPreferences: { session: ses, nodeIntegration: false, contextIsolation: true, sandbox: true }, // no preload: no window.pingFloyd
  });
  return new Promise((resolve) => {
    const finish = (result) => { resolve(result); if (!win.isDestroyed()) win.close(); };
    const guard = (e, url) => {
      if (url.split(/[?#]/)[0] === T3K_CALLBACK) { e.preventDefault(); finish(Object.fromEntries(new URL(url).searchParams)); }
      else if (!/^https:\/\/(www\.)?tone3000\.com(\/|$)/i.test(url)) e.preventDefault();
    };
    win.webContents.on('will-navigate', guard);
    win.webContents.on('will-redirect', guard);
    win.webContents.setWindowOpenHandler(({ url }) => {
      if (/^https?:\/\//i.test(url)) shell.openExternal(url).catch(() => {});
      return { action: 'deny' };
    });
    // -3 is ERR_ABORTED: our own preventDefault
    win.webContents.on('did-fail-load', (_e, code, _desc, _url, mainFrame) => mainFrame && code !== -3 && finish({ error: 'TONE3000 is unreachable' }));
    const reloaded = () => finish({ canceled: true }); // the page that asked reloaded (a reconnect): its pick would go nowhere
    parent?.webContents.once('did-start-loading', reloaded);
    win.on('closed', () => {
      resolve({ canceled: true }); // no-op once settled
      if (parent && !parent.isDestroyed()) parent.webContents.off('did-start-loading', reloaded);
    });
    win.loadURL(authorizeUrl).catch(() => {}); // failures arrive in did-fail-load
  });
}

// A picked tone's model file, for renderer/tone3000.js -> { ok, status, text }. Here, not in the page: TONE3000 may serve
// it from (or redirect to) another host, which the page's CSP doesn't allow. It starts on www.tone3000.com, follows only
// https redirects, sends the user's token to www.tone3000.com only (never to a host it's sent on to), and stops at 10 MB.
async function tone3000Download(url, token) {
  for (let hops = 0; hops < 5; hops++) {
    const u = new URL(url);
    if (u.protocol !== 'https:' || (!hops && u.origin !== T3K)) throw new Error(`refused to download from ${u.origin}`);
    // net.request, not net.fetch: its redirect: 'manual' only cancels (Electron 45)
    const { to, res } = await new Promise((resolve, reject) => {
      const req = net.request({ url: u.href, redirect: 'manual' });
      if (u.origin === T3K) req.setHeader('Authorization', `Bearer ${token}`);
      req.on('redirect', (_status, _method, next) => resolve({ to: next })); // not followed here: the next hop is checked first
      req.on('response', (r) => resolve({ res: r }));
      req.on('error', reject);
      setTimeout(() => { req.abort(); reject(new Error('timed out')); }, 60000);
      req.end();
    });
    if (to) { url = to; continue; }
    if (res.statusCode < 200 || res.statusCode > 299) return { ok: false, status: res.statusCode };
    let size = 0;
    const chunks = [];
    for await (const c of res) {
      if ((size += c.length) > 10e6) throw new Error('the model is over 10 MB'); // ends the download
      chunks.push(c);
    }
    return { ok: true, status: res.statusCode, text: Buffer.concat(chunks).toString('utf8') };
  }
  throw new Error('too many redirects');
}

// Test only (scripts/tone3000-e2e.js): answer https://www.tone3000.com, and https://files.test as another host it may send
// downloads to, from a fake server; pages and the CSP still see TONE3000.
function fakeTone3000(ses) {
  const FILES = 'https://files.test';
  ses.protocol.handle('https', async (req) => {
    const base = req.url.startsWith(`${T3K}/`) ? T3K : req.url.startsWith(`${FILES}/`) ? FILES : null;
    if (!base) return net.fetch(req, { bypassCustomProtocolHandlers: true });
    const body = ['GET', 'HEAD'].includes(req.method) ? undefined : await req.arrayBuffer();
    const to = process.env.PF_TONE3000_BASE + (base === FILES ? '/files' : '') + req.url.slice(base.length);
    return fetch(to, { method: req.method, headers: req.headers, body, redirect: 'manual' });
  });
}

const isTailscale = (ip) => { const [a, b] = ip.split('.').map(Number); return a === 100 && b >= 64 && b <= 127; };

app.on('window-all-closed', () => app.quit());
app.on('will-quit', nativeStop);

// ---------- native guitar engine (native-monitor/engine: pf-host, Windows and macOS)
// pf-host runs the interface (ASIO on Windows, CoreAudio on macOS) and the TONE3000 plug-in in the driver's callback.
// Commands go to its stdin as JSON lines, replies and events come back on stderr, and its stdout is the processed stereo
// as 16-bit 48 kHz PCM, sent to the page like Add app's chunks (app-audio.js). Started on demand. After a crash it is restarted with the last device,
// plug-in state and monitoring (the call goes on: the page's worklet plays silence meanwhile).
// A test copy (--mute-audio, which doesn't reach pf-host) or PF_NATIVE_NULL gets only pf-host's null device (no audio
// I/O, a test tone) and never a real interface: nothing a test runs can play through speakers.
const NATIVE_TEST = !!process.env.PF_NATIVE_NULL || process.argv.includes('--mute-audio');
// Linux has no native engine (guitar isn't offered there, as on the web). macOS: Contents/Resources/pf-host, signed
// with the app; a child of the app, so macOS asks for the microphone as Ping Floyd (its Info.plist text).
const NATIVE_TYPE = { win32: 'ASIO', darwin: 'CoreAudio' }[process.platform];
const NATIVE_BIN = process.platform === 'win32' ? 'pf-host.exe' : 'pf-host';
const NATIVE_EXE = NATIVE_TYPE ? [app.isPackaged && path.join(process.resourcesPath, NATIVE_BIN),
  path.join(__dirname, 'native-monitor/engine/build/out/pf-host_artefacts/Release', NATIVE_BIN)].find((f) => f && fs.existsSync(f)) : null;
const native = { proc: null, ready: null, waiting: new Map(), id: 0, owner: null, open: null, opened: null, loaded: null, wasLoaded: false, state: null, monitor: null, crashes: [] };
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
  // the plug-in's state (its tone) changes in its own window: fetch it now and then for the page to save, and to restore after a crash
  native.poll = setInterval(async () => {
    if (!native.wasLoaded || native.proc !== proc) return;
    const { state } = await nativeCmd('getState').catch(() => ({}));
    if (state && state !== native.state) nativeSend({ event: 'state', state: native.state = state });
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
    return types.filter((t) => t.type === (NATIVE_TEST ? 'null' : NATIVE_TYPE));
  }
  if (cmd === 'open') {
    const open = { type: String(args.type), device: String(args.device), buffer: [64, 128, 256].includes(args.buffer) ? args.buffer : 64,
      inputs: Array.isArray(args.inputs) ? args.inputs.filter((c) => [0, 1].includes(c)) : [0] };
    if (open.type !== (NATIVE_TEST ? 'null' : NATIVE_TYPE)) throw new Error('No such device.'); // only what list offers: never WASAPI/DirectSound speakers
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
  if (cmd === 'setState') {
    if (typeof args.state !== 'string' || args.state === native.state) return {};
    native.state = args.state;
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
  const { open, state, wasLoaded } = native;
  Object.assign(native, { opened: null, loaded: null, wasLoaded: false });
  if (!open || native.quitting) return;
  native.crashes = native.crashes.filter((t) => Date.now() - t < 60000);
  if (native.crashes.push(Date.now()) > 3) {
    native.open = null;
    return nativeSend({ event: 'error', message: 'The guitar engine keeps stopping. Pick In-app, or check your interface\'s driver.' });
  }
  nativeSend({ event: 'restarting', code });
  setTimeout(async () => {
    if (native.open !== open) return; // the page closed the device (left voice) or opened another meanwhile
    try {
      await nativeRun('open', open);
      if (wasLoaded) await nativeRun('load');
      if (state) { native.state = null; await nativeRun('setState', { state }); }
      if (native.monitor) await nativeRun('monitor', native.monitor); // as it is now: a Deafen may have come meanwhile
      nativeSend({ event: 'restarted' });
    } catch (e) { nativeSend({ event: 'error', message: `The guitar engine stopped and couldn't restart: ${e.message}` }); }
  }, 500);
}

function nativeStop() {
  native.quitting = true;
  native.proc?.stdin.end(); // pf-host closes its device and quits when its stdin closes
}
