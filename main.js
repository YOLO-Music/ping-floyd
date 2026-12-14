const { app, BrowserWindow, Menu, globalShortcut, MessageChannelMain, Tray, nativeImage, dialog, screen, ipcMain, desktopCapturer, net, session, shell, systemPreferences } = require('electron');
const path = require('path');
const { pathToFileURL } = require('url');
const os = require('os');
const fs = require('fs');
const crypto = require('crypto');
const { driveUpload } = require('./drive-upload');
const exportFile = require('./export-file');
const { JAM, RIFF } = require('./rules');
const { execFile, spawn } = require('child_process');
const { autoUpdater } = require('electron-updater');
const { startHost } = require('./host');
const fxInstall = require('./fx-install');
const macUpdate = require('./mac-update');
const { nativeTypes, openArgs, checkNames, guarded, openNative } = require('./renderer/native-pick');
const { globalOk } = require('./renderer/keys');

// Per-app sound for the mixer (Windows 11: WASAPI process loopback). Optional dependency: absent on mac.
let LoopbackCapture = null;
try { ({ LoopbackCapture } = require('loopback-capture')); } catch {}
const captures = new Map(); // key from the renderer -> { cap: LoopbackCapture, port: its chunks' MessagePortMain }
let loads = 0; // page loads: a capture started for an older page must not reach the new one (its keys start at app1 again)

const PORT = 7777;
let host = null;
let picked = null; // { id, name } chosen in our share picker

// ---------- tray (like Discord): the window's X hides it and the call, the mix and pf-host go on; Quit quits.
let win = null, tray = null, quitting = false;
const POPS = { // the page's own windows (app.js popOut), by name: their options (createWindow's open handler)
  'pf-mixer': { width: 900, height: 640, minWidth: 480, minHeight: 380, title: 'Mixer' },
  'pf-jam': { width: 1200, height: 760, minWidth: 720, minHeight: 420, title: 'Jam room' }, // over 700 px: not the phone layout
};
const pops = {}; // name: the open window (createWindow); hidden with win in the tray
const popsHidden = new Set();
const livePops = () => Object.values(pops).filter((w) => !w.isDestroyed());
const closePops = () => { popsHidden.clear(); livePops().forEach((w) => w.close()); };
let trayMic = {}; // { muted, deafened, inVoice } as the page shows them (applyMicState, join/leave voice)
const prefsFile = () => path.join(app.getPath('userData'), 'tray.json');
let prefs = {}; // { closeQuits, hinted }
try { prefs = JSON.parse(fs.readFileSync(prefsFile(), 'utf8')); } catch {} // none yet
const savePrefs = (changes) => { prefs = { ...prefs, ...changes }; try { fs.writeFileSync(prefsFile(), JSON.stringify(prefs)); } catch {} };
function showWindow() {
  if (!win) return;
  if (win.isMinimized()) win.restore();
  livePops().forEach((w) => popsHidden.has(w) && w.showInactive()); // back from the tray with the window
  popsHidden.clear();
  win.show();
  win.focus();
}
function trayMenu() {
  tray?.setContextMenu(Menu.buildFromTemplate([ // Linux shows only this menu (no click events there)
    { label: 'Open Ping Floyd', click: showWindow },
    { label: trayMic.muted ? 'Unmute' : 'Mute', click: () => win?.webContents.send('tray', 'mute') },
    { label: trayMic.deafened ? 'Undeafen' : 'Deafen', click: () => win?.webContents.send('tray', 'deafen') },
    ...(update.state === 'ready' ? [{ label: 'Restart to update', click: restartToUpdate }] : []),
    { type: 'separator' },
    { label: 'Close button quits the app', type: 'checkbox', checked: !!prefs.closeQuits, click: (i) => savePrefs({ closeQuits: i.checked }) },
    ...(app.isPackaged && process.platform !== 'linux' ? [{ label: 'Start with the computer', type: 'checkbox', checked: app.getLoginItemSettings(LOGIN).openAtLogin,
      click: (i) => app.setLoginItemSettings({ ...LOGIN, openAtLogin: i.checked }) }] : []), // in the tray: --hidden (mac: wasOpenedAtLogin)
    { type: 'separator' },
    { label: 'Quit Ping Floyd', click: () => app.quit() },
  ]));
}
// ---------- global hotkeys: Mute, Deafen and Clip that from any app. globalShortcut gives keydown only (no push-to-talk: the page's
// own keys do that while it has focus) and takes the key from every other app. The tray's path: the page clicks its buttons.
const KEY_DEFAULTS = { mute: null, deafen: null, clip: null }; // clip: Clip that (renderer/clip.js). Opt-in, like Discord: any combo takes a key from Teams, VS Code, Firefox…
const keysNow = () => ({ ...KEY_DEFAULTS, ...prefs.keys }); // prefs.keys: an accelerator or null (none) per action
const TEST_COPY = process.argv.includes('--mute-audio'); // registers nothing (the owner's keys stay theirs) and counts as registered
let hotkeys = {}; // action: '' registered, else why not
const pressed = (action) => win?.webContents.send('tray', action);
function setHotkeys(keys) {
  globalShortcut.unregisterAll();
  hotkeys = {};
  for (const [action, acc] of Object.entries(keys)) {
    if (!acc) continue;
    let ok = false;
    try { ok = TEST_COPY || globalShortcut.register(acc, () => pressed(action)); } catch {} // a bad saved one throws
    hotkeys[action] = ok ? '' : 'Another app (or the other hotkey) has this key. Pick another.';
  }
}
function trayIcon(draw = (i) => i) {
  const big = nativeImage.createFromPath(path.join(__dirname, 'renderer', 'icon-512.png'));
  const icon = draw(big.resize({ width: 16, height: 16, quality: 'best' }));
  icon.addRepresentation({ scaleFactor: 2, buffer: draw(big.resize({ width: 32, height: 32, quality: 'best' })).toPNG() }); // HiDPI
  return icon;
}
function dotted(img) { // the unread tray icon: a red dot drawn into the corner of the bitmap (no icon file)
  const { width: w, height: h } = img.getSize(), px = img.toBitmap(), r = w * 0.28;
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    if ((x + 0.5 - (w - r)) ** 2 + (y + 0.5 - (h - r)) ** 2 <= r * r) px.set([0x43, 0x3f, 0xf2, 0xff], (y * w + x) * 4); // BGRA #f23f43
  }
  return nativeImage.createFromBitmap(px, { width: w, height: h });
}
let trayIcons = null;
function createTray() {
  trayIcons = { plain: trayIcon(), dot: trayIcon(dotted) };
  tray = new Tray(trayIcons.plain);
  tray.setToolTip('Ping Floyd');
  tray.on('click', showWindow); // Windows (mac opens the menu)
  trayMenu();
}
// ---------- unread badge and attention (the page's alerts.js decides what counts): Windows' taskbar overlay (the page
// draws it), the Dock's badge, the tray icon and tooltip; a flash of the taskbar button or a Dock bounce. Test copies
// (--mute-audio) can read the last of both (alert-test).
// Windows: the Run key's value is named `name` (build/installer.nsh deletes it on uninstall), and Electron compares the
// args when asked whether it starts at login.
const LOGIN = { args: ['--hidden'], name: 'Ping Floyd' };
// shortcut: mac's wasOpenedAtLogin may stay false for macOS 13+'s SMAppService login items, so a mac may open visible at
// login; upgrade when Electron reports it there.
const startHidden = () => process.platform !== 'linux' && (process.argv.includes('--hidden') || (process.platform === 'darwin' && app.getLoginItemSettings().wasOpenedAtLogin));
const alerts = { count: 0, dot: false, flashes: 0 };
function setBadge(b) {
  const count = Math.min(999, Math.max(0, Math.floor(Number(b?.count)) || 0)), dot = !count && !!b?.dot;
  Object.assign(alerts, { count, dot });
  const what = count ? `${count} unread (mentions and direct messages)` : dot ? 'unread messages' : '';
  if (process.platform === 'darwin') app.dock?.setBadge(count ? String(count) : dot ? '•' : '');
  else if (process.platform === 'win32') {
    const ok = (count || dot) && typeof b.image === 'string' && b.image.length < 20000 && b.image.startsWith('data:image/png;base64,');
    win?.setOverlayIcon(ok ? nativeImage.createFromDataURL(b.image) : null, what);
  } else app.setBadgeCount(count); // Linux: Unity-style launchers only
  if (!tray) return;
  tray.setImage(count || dot ? trayIcons.dot : trayIcons.plain);
  tray.setToolTip(what ? `Ping Floyd: ${what}` : 'Ping Floyd');
}
function attention() {
  alerts.flashes++;
  if (process.platform === 'darwin') app.dock?.bounce('informational');
  else win?.flashFrame(true); // stopped when the window gets focus (createWindow)
}
app.on('before-quit', () => { quitting = true; }); // tray Quit, Cmd+Q, quitAndInstall, mac's Restart to update
app.on('activate', showWindow); // mac: the Dock icon
// A second launch shows this one. Packaged only: dev runs `npm start` twice (and the e2e two copies) on purpose.
const second = app.isPackaged && !app.requestSingleInstanceLock();
if (second) app.quit();
app.on('second-instance', showWindow);
// Hidden in the tray (or minimized), timers (pings, watchdog, latency poll, file pacing) keep their pace. Not
// backgroundThrottling: false, which also keeps the page "visible" (chat would count as read, no unread badges).
app.commandLine.appendSwitch('disable-background-timer-throttling');
app.commandLine.appendSwitch('disable-renderer-backgrounding');

function createWindow() {
  win = new BrowserWindow({
    width: 1280, height: 800, minWidth: 900, minHeight: 600,
    backgroundColor: '#1e1f22',
    show: !startHidden(), // started with the computer: in the tray
    webPreferences: { preload: path.join(__dirname, 'preload.js') },
  });
  win.setMenuBarVisibility(false);
  win.on('close', (e) => {
    if (quitting || prefs.closeQuits) return;
    e.preventDefault();
    // an update only installs on a real quit, and a tray app rarely gets one: out of voice, X restarts into it
    if (update.state === 'ready' && !trayMic.inVoice) return restartToUpdate();
    // Linux: no reliable tray (stock GNOME has no AppIndicator, Electron can't tell), so stay on the taskbar
    if (process.platform === 'linux') return win.minimize();
    livePops().forEach((w) => { if (w.isVisible()) { w.hide(); popsHidden.add(w); } }); // the mix and the song go on in the tray, as a call does
    win.hide();
    if (process.platform === 'win32' && !prefs.hinted) {
      tray?.displayBalloon({ title: 'Ping Floyd is still running in the tray', content: 'Right-click its icon to quit.' });
      savePrefs({ hinted: true });
    }
  });
  win.on('focus', () => win.flashFrame(false));
  win.on('closed', closePops); // a real quit: not child windows (they would minimize with this one), so they don't close by themselves
  win.webContents.ipc.on('focus-pop', (_e, name) => { // the page's w.focus() doesn't raise a window in Electron
    const w = Object.hasOwn(POPS, name) && pops[name];
    if (!w || w.isDestroyed()) return;
    if (w.isMinimized()) w.restore();
    w.focus();
  });
  win.webContents.ipc.on('zoom', (_e, z) => { if (z > 0 && z <= 5) livePops().forEach((w) => w.webContents.setZoomFactor(z)); });
  win.webContents.on('did-start-loading', () => { // page reloads on disconnect
    closePops(); // its mixer and song windows belonged to the old page
    trayMic = {}; // the new page starts unmuted until it says otherwise
    trayMenu();
    setBadge({}); // and with nothing unread until it says otherwise
    loads++;
    [...captures.keys()].forEach(stopCapture);
    native.pcm.forEach((p) => p.close()); // the old page's worklets are gone
    recsGone(); // and its takes being recorded: pending now
    if (native.open) nativeRun('editor', { show: false }).then(() => nativeRun('close')).catch(() => {}); // the page reopens it if it rejoins voice
  });
  // Only our own page may load here: a remote page in this window would get window.pingFloyd (screens, app sound, host).
  // Not any file: either (a file dropped on the window would load, an .html one with window.pingFloyd).
  const page = pathToFileURL(path.join(__dirname, 'renderer', 'index.html')).href;
  const ours = (url) => url.split(/[?#]/)[0] === page;
  win.webContents.on('will-navigate', (e, url) => { if (!ours(url)) e.preventDefault(); });
  win.webContents.on('will-redirect', (e, url) => { if (!ours(url)) e.preventDefault(); });
  // A link in chat (target=_blank) opens in the user's browser: http(s) only, so no file:, smb: or app protocols
  const external = ({ url }) => {
    if (/^https?:\/\//i.test(url)) shell.openExternal(url).catch(() => {}); // e.g. no default browser
    return { action: 'deny' };
  };
  // The only windows the page may open (desktop, POPS): empty about:blanks the page fills with its own #mixer or #jam-dialog
  const shown = ({ x, y, width }) => screen.getAllDisplays().some(({ workArea: a }) => x + width / 2 >= a.x && x + width / 2 < a.x + a.width && y >= a.y && y < a.y + a.height - 32);
  const last = (name) => { // its saved size and place (prefs.mixer, prefs.jam); a place no screen shows now: centred (Windows would keep it off-screen)
    const { x, y, width, height } = prefs[name.slice(3)] ?? POPS[name];
    return { width, height, ...(x != null && shown({ x, y, width }) && { x, y }) };
  };
  win.webContents.setWindowOpenHandler((d) => (d.url === 'about:blank' && Object.hasOwn(POPS, d.frameName)
    ? { action: 'allow', overrideBrowserWindowOptions: { backgroundColor: '#1e1f22', autoHideMenuBar: true, ...POPS[d.frameName], ...last(d.frameName), show: win.isVisible() } } : external(d)));
  win.webContents.on('did-create-window', (child, { frameName }) => {
    pops[frameName] = child;
    if (!win.isVisible()) popsHidden.add(child); // reopened by a reconnect while in the tray: it waits there too
    child.setMenuBarVisibility(false);
    // its size and place for next time (the page's outerWidth/screenX drifted a few px per open); its page's own close() emits no 'close'
    for (const e of ['resized', 'moved', 'close']) child.on(e, () => savePrefs({ [frameName.slice(3)]: child.getNormalBounds() }));
    child.webContents.on('will-navigate', (e) => e.preventDefault()); // it stays about:blank: never a page of its own
    child.webContents.on('will-redirect', (e) => e.preventDefault());
    child.webContents.setWindowOpenHandler(external); // REQUIRED: links there (the mixer's TONE3000, free effects) open in the browser
  });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));
}

app.whenReady().then(() => {
  if (second) return; // quitting: the running copy shows its window
  try { clearDrags(); } catch (e) { console.warn('jam-drag', e.message); } // regions made ready to drag last time
  pruneDragged();
  if (process.platform === 'darwin') systemPreferences.askForMediaAccess('microphone');
  // Win/Linux hide the menu bar but its shortcuts still fire (Ctrl+R reload drops the call). Mac keeps it for Cmd+C/V.
  else Menu.setApplicationMenu(null);

  // No permission handler: Electron grants all, which the MIDI pedal needs (shortcuts.js). Electron 45 names any Web MIDI
  // request 'midiSysex', so a handler can't refuse only SysEx: the page asks without it (sysexEnabled false), and only our
  // own page ever loads here.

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
      // test copies (always --mute-audio) host on loopback only (--host-lan: the Linux Docker call test joins by LAN IP): Windows Firewall asks nothing for 127.0.0.1, and each worktree's dev electron.exe used to prompt
      const next = startHost({ port: PORT, password, dataFile: path.join(app.getPath('userData'), 'chat.json'), host: app.commandLine.hasSwitch('mute-audio') && !app.commandLine.hasSwitch('host-lan') ? '127.0.0.1' : undefined });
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
    const load = loads;
    if (!LoopbackCapture || process.platform !== 'win32') throw new Error(appAudioMissing());
    let app = name && apps.find((a) => a.name === name);
    if (name && !(app && alive(app.pid))) app = (await listApps()).find((a) => a.name === name);
    if (loads !== load) throw new Error('The page reloaded.'); // during listApps
    if (name && !app) throw new Error(`${name} isn't open.`);
    const cap = new LoopbackCapture();
    const { port1, port2 } = new MessageChannelMain();
    const send = (chunk) => port1.postMessage(new Uint8Array(chunk)); // a copy: a view would clone its whole backing buffer
    // both include child processes: Chrome plays sound from a child, and so does Ping Floyd itself
    try { name ? cap.start(app.pid, send) : cap.startSystemAudio(send, process.pid); } catch (err) {
      port1.close();
      const build = Number(os.release().split('.')[2]);
      throw new Error(build < 20348 ? 'Capturing one app\'s sound needs Windows 11.' : `Could not capture ${app?.label ?? 'sound'}: ${err.message}`);
    }
    stopCapture(key); // never two under one key: the older one could never be stopped
    captures.set(key, { cap, port: port1 });
    // the chunks go straight into the page's worklet (preload, rtc.pcmInto): a UI stall can't starve it
    e.sender.postMessage('pcm-port', key, [port2]);
  });

  ipcMain.handle('stop-app-audio', (_e, key) => stopCapture(key));

  ipcMain.handle('native-available', () => !!NATIVE_EXE);
  // a port for pf-host's call bus, straight into the page's worklet like Add app's; outlives pf-host restarts
  ipcMain.handle('native-pcm', (e, key) => {
    const { port1, port2 } = new MessageChannelMain();
    native.pcm.add(port1);
    port1.on('close', () => native.pcm.delete(port1)); // the worklet closed it (its mix stopped) or its page went
    port1.start();
    e.sender.postMessage('pcm-port', String(key), [port2]);
  });
  ipcMain.handle('native-call', (e, cmd, args) => {
    if (!NATIVE_EXE) throw new Error('The native guitar engine isn\'t in this build.');
    native.owner = e.sender; // events and PCM go to this window
    return nativeRun(String(cmd), args && typeof args === 'object' ? args : {});
  });

  ipcMain.handle('jam-file', (e, cmd, args) => jamFiles(String(cmd), args && typeof args === 'object' ? args : {}, e).catch((err) => { throw exportFile.fileError(err); })); // the page never sees a path
  // Install free effects (fx-install.js: its own pinned URLs and hashes, the per-user VST3 folder); progress to the page
  let fxBusy = null;
  ipcMain.handle('fx-install', (e) => {
    if (!NATIVE_EXE) throw new Error('The native guitar engine isn\'t in this build.');
    return fxBusy ??= fxInstall.install({ progress: (text) => e.sender.send('fx-progress', text) }).finally(() => { fxBusy = null; });
  });

  ipcMain.handle('update-state', () => update);
  // Restart now (silent install, then relaunch), or open the new dmg (a mac copy that can't update itself). The URL is
  // ours, never the page's.
  ipcMain.handle('install-update', () => {
    if (update.url) return shell.openExternal(update.url);
    if (update.state === 'ready') restartToUpdate();
  });

  ipcMain.on('tray-state', (_e, s) => { trayMic = { muted: !!s?.muted, deafened: !!s?.deafened, inVoice: !!s?.inVoice }; trayMenu(); });
  ipcMain.on('show-window', showWindow); // a chat notification clicked while in the tray
  // keys {mute, deafen, clip}: change them (each an accelerator or null), or undefined to only ask. fire: test copies only, what
  // pressing that registered hotkey does (the e2e can't send OS keys)
  ipcMain.handle('keys', (_e, keys, fire) => {
    if (keys !== undefined) {
      const next = {};
      for (const a of Object.keys(KEY_DEFAULTS)) {
        if (keys?.[a] != null && !globalOk(keys[a])) throw new Error('Use Ctrl, Alt or ⌘ with the key (or F13–F24).');
        next[a] = keys?.[a] ?? null;
      }
      savePrefs({ keys: next });
      setHotkeys(next);
    }
    if (TEST_COPY && hotkeys[fire] === '') pressed(fire);
    return { keys: keysNow(), status: hotkeys };
  });
  ipcMain.on('badge', (_e, b) => setBadge(b));
  ipcMain.on('attention', attention);
  if (app.commandLine.hasSwitch('mute-audio')) ipcMain.handle('alert-test', () => alerts); // tests only

  createWindow();
  createTray();
  setHotkeys(keysNow());
  const check = () => checkForUpdates().catch((e) => console.warn('update check', e.message));
  check();
  setInterval(check, 30 * 60 * 1000); // an app left open finds a release within half an hour (a small file; releases come often)
});

// Updates come from the room server (server/worker.js, /update). Windows and Linux download in the background, check
// the sha512, and install on quit or from the footer's Restart button. macOS (ad-hoc signed: Squirrel.Mac refuses it)
// does the same with mac-update.js; a copy that can't replace itself gets a link to the new dmg instead.
const UPDATES = 'https://ping.shittydev.com/update'; // same as build.publish.url in package.json
const FEED = /^http:\/\/127\.0\.0\.1:\d+\//.test(process.env.PF_UPDATE_FEED ?? '') ? process.env.PF_UPDATE_FEED : UPDATES; // tests only: a local feed
const MAC_APP = path.resolve(process.execPath, '../../..'); // <name>.app/Contents/MacOS/<name>
const macWork = () => path.join(app.getPath('userData'), 'update');
const macFailed = () => path.join(app.getPath('userData'), 'pf-update.failed'); // the version whose swap rolled back
let macBusy = false, macRestart = false;
async function checkForUpdates() {
  if (!app.isPackaged) return;
  if (process.platform !== 'darwin') return autoUpdater.checkForUpdates();
  // net.fetch: the system proxy, like everything else (Node's fetch ignores it); it follows the redirects
  const feed = macUpdate.parseFeed(await (await net.fetch(`${FEED}/latest-mac.yml`)).text(), process.arch);
  if (!feed) return;
  if (!macUpdate.newer(feed.version, app.getVersion())) return void macUpdate.clean(macWork(), MAC_APP).catch(() => {}); // leftovers
  // a failed update stays a Download button until the next launch (no 130 MB retry every 30 min)
  if (macBusy || update.next === feed.version) return;
  const url = `${FEED}/${feed.url}`;
  let failed = '';
  try { failed = fs.readFileSync(macFailed(), 'utf8').trim(); } catch {} // none
  // the swap of this version failed and rolled back: don't download and fail again on every quit
  const reason = failed === feed.version ? 'It didn\'t install in the app last time.' : macUpdate.whyNot(MAC_APP);
  if (reason) return setUpdate({ state: 'available', next: feed.version, url, reason });
  macBusy = true;
  setUpdate({ state: 'downloading', next: feed.version, percent: 0, url: undefined, reason: undefined });
  try {
    await macUpdate.prepare({ fetch: (u, o) => net.fetch(u, o), url, feed, work: macWork(), app: MAC_APP, progress: (percent) => setUpdate({ percent }) });
    setUpdate({ state: 'ready' });
  } catch (e) {
    console.warn('mac update', e.message);
    setUpdate({ state: 'available', url, reason: `It couldn't install in the app: ${e.message}` });
  } finally { macBusy = false; }
}

// What the footer shows: this version, and an update on its way ('downloading', then 'ready'), or on mac 'available'.
// Kept here so a page reload (reconnect) shows it again.
let update = { current: app.getVersion() };
function setUpdate(changes) {
  update = { ...update, ...changes };
  BrowserWindow.getAllWindows().forEach((w) => w.webContents.send('update', update));
  trayMenu(); // Restart to update
}
// Restart to update (footer button, tray, or X out of voice): silent install, then relaunch
function restartToUpdate() {
  if (process.platform !== 'darwin') return autoUpdater.quitAndInstall(true, true);
  macRestart = true; // will-quit starts the swap
  app.quit();
}
autoUpdater.on('update-available', (info) => setUpdate({ state: 'downloading', next: info.version, percent: 0 }));
autoUpdater.on('download-progress', (p) => setUpdate({ percent: Math.floor(p.percent) }));
autoUpdater.on('update-downloaded', (info) => setUpdate({ state: 'ready', next: info.version }));
autoUpdater.on('error', () => update.state === 'downloading' && setUpdate({ state: undefined })); // retried at the next check

function stopCapture(key) {
  const c = captures.get(key);
  try { c?.cap.stop(); } catch (e) { console.warn('stop capture', e); }
  c?.port.close();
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
app.on('will-quit', () => {
  globalShortcut.unregisterAll();
  nativeStop(); // pf-host quits when its stdin closes
  if (!second) try { clearDrags(); } catch {} // regions made ready to drag, never dragged
  // macOS: the staged update replaces this app once we've exited (relaunched with our arguments after Restart to update)
  if (process.platform === 'darwin' && update.state === 'ready') {
    try {
      macUpdate.install(MAC_APP, macRestart ? process.argv.slice(1).filter((a) => !a.startsWith('-psn_')) : null,
        path.join(app.getPath('userData'), 'pf-update.log'), update.next, macFailed());
    } catch (e) { console.warn('mac update', e.message); }
  }
});

// ---------- native guitar engine (native-monitor/engine: pf-host, Windows and macOS)
// pf-host runs the interface (ASIO on Windows, else Windows audio: WASAPI exclusive or shared; CoreAudio on macOS) and a console of up to 16 strips, each an input (or
// stereo pair) of that one interface with its own rack of VST3 plug-ins in the driver's callback: PRE effects, the amp
// (the TONE3000 plug-in, or none for a hardware amp), POST effects, then its fader. Commands go to its stdin as JSON
// lines, replies and events come back on stderr, and its stdout is the call's stereo (the strips with Send on, plus the
// track) as float32 48 kHz PCM (unclamped), posted on MessagePorts into the page's worklets like Add app's chunks (app-audio.js). Started on demand. After a crash
// it is restarted with the last device, strips, racks, mixes and monitoring (the call goes on: the page's worklet plays
// silence meanwhile). The page names strips by its input.key; pf-host knows them by short ids ("main" first) that never
// reach the page. Each rack is saved per key in userData/racks/<key>.json and restored when the strip opens. The page never names a file: effects are
// picked by the uid of a scanned plug-in (`pf-host --scan`, its own process, cached in userData/plugins.json), and a
// backing track by main's own file dialog.
// A test copy (--mute-audio, which doesn't reach pf-host) or PF_NATIVE_NULL gets only pf-host's null device (no audio
// I/O, test tones) and never a real interface: nothing a test runs can play through speakers.
const NATIVE_TEST = !!process.env.PF_NATIVE_NULL || process.argv.includes('--mute-audio');
// Linux has no native engine (guitar isn't offered there, as on the web). macOS: Contents/Resources/pf-host, signed
// with the app; a child of the app, so macOS asks for the microphone as Ping Floyd (its Info.plist text).
const NATIVE_TYPE = { win32: 'ASIO', darwin: 'CoreAudio' }[process.platform];
const NATIVE_BIN = process.platform === 'win32' ? 'pf-host.exe' : 'pf-host';
const NATIVE_EXE = NATIVE_TYPE ? [app.isPackaged && path.join(process.resourcesPath, NATIVE_BIN),
  path.join(__dirname, 'native-monitor/engine/build/out/pf-host_artefacts/Release', NATIVE_BIN)].find((f) => f && fs.existsSync(f)) : null;
const native = { proc: null, ready: null, waiting: new Map(), id: 0, owner: null, pcm: new Set(), open: null, opened: null, master: null, crashes: [],
  strips: [], ids: 0, adding: null, plugins: null, scanning: null, track: null, trackSend: false, // the track bus's Send (the page's)
  takes: new Map() }; // jam take id -> null while armed, then its take.done (or { crashed }) until uploaded or dropped
// strips: the page's interface strips in pf-host, in order: [{ key, id (pf-host's), rack, restored, applied, missing, error, mix }]
// rack: { amp: base64 state, ampOn, hear: 'both' | 'track', inputs: [i] | [i, i+1], outputs: [o, o+1], pre/post: [{ uid, state, bypass, slot }] }
// (slot: pf-host's id for a running effect, not saved). mix: the page's { gain (dB), send, monitor, solo }.
// plugins: { plugins: [{ name, vendor, category, file, uid, bundle }], bad: [bundle] }
const RACK_KEY = /^[\w-]{1,64}$/;
const SIDES = ['pre', 'post'];
const rackFile = (key) => path.join(app.getPath('userData'), 'racks', `${key}.json`);
const pluginsFile = () => path.join(app.getPath('userData'), 'plugins.json');
function writeJson(f, value) { // never a half-written file
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(`${f}.tmp`, JSON.stringify(value, (k, v) => (k === 'slot' ? undefined : v)));
  fs.renameSync(`${f}.tmp`, f);
}
const stripOf = (key) => native.strips.find((s) => s.key === key);
const keyOf = (id) => native.strips.find((s) => s.id === id)?.key;
function stripFor(key) { // a rack command's strip, by the page's key
  const st = stripOf(String(key));
  if (!st?.applied) throw new Error('The guitar engine isn\'t ready.');
  return st;
}
function rackSave(st) {
  if (!stripOf(st.key)) return; // forgotten (removed)
  try { writeJson(rackFile(st.key), st.rack); } catch (e) { nativeSend({ event: 'error', message: `Your guitar settings weren't saved: ${e.message}` }); }
}
const effects = (st) => SIDES.flatMap((s) => st.rack[s] ?? []);
function pluginsLoad() {
  try { native.plugins ??= JSON.parse(fs.readFileSync(pluginsFile(), 'utf8')); } catch {} // not scanned yet
  return native.plugins;
}
function pluginsSave(p) {
  native.plugins = p;
  try { writeJson(pluginsFile(), p); } catch (e) { console.warn('plugins', e.message); }
}

// pf-host --scan lists the VST3 effects in the standard folders, a line per file before it reads it. A file it crashes
// or hangs on (30 s) is left out from then on and the scan starts again without it.
function scanOnce(skip) {
  return new Promise((resolve) => {
    const p = spawn(NATIVE_EXE, ['--scan', ...skip.flatMap((f) => ['--skip', f])], { stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true });
    const found = [];
    let current = null, done = false, text = '', timer;
    const hang = () => { clearTimeout(timer); timer = setTimeout(() => p.kill(), 30000); };
    hang();
    p.stdout.setEncoding('utf8');
    p.stdout.on('data', (d) => {
      text += d;
      for (let i; (i = text.indexOf('\n')) >= 0; text = text.slice(i + 1)) {
        let m;
        try { m = JSON.parse(text.slice(0, i)); } catch { continue; }
        if (m?.scanning) current = m.scanning;
        if (m?.plugin) found.push({ ...m.plugin, bundle: current });
        if (m?.done) done = true;
      }
      hang();
    });
    p.on('error', () => resolve({ done: false }));
    p.on('exit', () => { clearTimeout(timer); resolve({ done, found, current }); });
  });
}
async function scanPlugins() {
  const bad = [...(pluginsLoad()?.bad ?? [])];
  for (let tries = 0; tries < 20; tries++) {
    const { done, found, current } = await scanOnce(bad);
    if (done) return pluginsSave({ plugins: found.filter((p) => p.name !== 'TONE3000'), bad }); // TONE3000 is the amp slot
    if (!current || bad.includes(current)) break;
    bad.push(current);
  }
  throw new Error('The plug-in scan failed.');
}

// Monitoring (Hear yourself, per strip: the page's Listen): the strip, or nothing of it with Hear "track only" (default
// with a hardware amp, which monitors the guitar itself). `monitor {on}` is the master switch for the strips, the track
// and the click: the page turns it off when no strip is heard, and on Deafen.
const hearOf = (r) => r.hear ?? (r.ampOn === false ? 'track' : 'both');
const mixCmd = (st) => st.mix && nativeCmd('mix', { strip: st.id, ...st.mix, monitor: !!st.mix.monitor && hearOf(st.rack) === 'both' });
const TRACK_DIALOG = { title: 'Backing track', properties: ['openFile'], filters: [{ name: 'Audio', extensions: ['wav', 'aiff', 'aif', 'flac', 'ogg', 'mp3'] }] };

// The saved channels if the open device has them, else its first input and outputs 1 + 2
const chans = (a, n, sizes) => Array.isArray(a) && sizes.includes(a.length) && a.every((c, k) => Number.isInteger(c) && c >= 0 && c < n && c === a[0] + k);
function routeOf(r) {
  const { inputNames = [], outputNames = [] } = native.opened?.reply ?? {};
  return { inputs: chans(r.inputs, inputNames.length, [1, 2]) ? r.inputs : [0], outputs: chans(r.outputs, outputNames.length, [2]) ? r.outputs : [0, 1] };
}
// What the page draws: pf-host's rack (names, latency, bypass) and the channels. Brings our order in line with pf-host's.
async function rackView(st) {
  const r = await nativeCmd('rack', { strip: st.id });
  const all = effects(st);
  for (const s of SIDES) st.rack[s] = r[s].map((x) => all.find((e) => e.slot === x.slot)).filter(Boolean);
  rackSave(st);
  const { inputNames = [], outputNames = [] } = native.opened?.reply ?? {};
  return { pre: r.pre, post: r.post, amp: r.amp, ampOn: r.ampOn, hear: hearOf(st.rack), latencySamples: r.latencySamples, ...routeOf(st.rack), inputNames, outputNames };
}
async function rackAdd(st, side, index, e) {
  const p = pluginsLoad()?.plugins.find((x) => x.uid === e.uid);
  if (!p) throw new Error('it isn\'t installed (any more?)');
  native.adding = p; // if pf-host dies now, this plug-in did it
  try { e.slot = (await nativeCmd('add', { strip: st.id, side, index, file: p.file, uid: p.uid })).slot; } finally { native.adding = null; }
}
// The amp plug-in into the strip: missing (not installed) is told to the page, which offers the download
async function ampLoad(st) {
  st.error = '';
  try { await nativeCmd('load', { strip: st.id }); st.missing = false; } catch (e) {
    st.missing = /not installed/.test(e.message);
    if (!st.missing) st.error = `Sending your dry guitar: ${e.message}`;
  }
}
// The saved rack into its pf-host strip (when the strip opens, and after a crash)
async function rackApply(st) {
  const r = st.rack, strip = st.id, warn = (e) => console.warn('rack', e.message);
  await ampLoad(st);
  const running = await nativeCmd('rack', { strip }).catch(() => ({ pre: [], post: [] }));
  for (const s of [...running.pre, ...running.post]) await nativeCmd('remove', { strip, slot: s.slot }).catch(warn);
  await nativeCmd('route', { strip, ...routeOf(r) }).catch(warn);
  await nativeCmd('amp', { strip, on: r.ampOn !== false }).catch(warn);
  if (typeof r.amp === 'string') await nativeCmd('setState', { strip, state: r.amp }).catch(warn);
  for (const side of SIDES) {
    for (const e of r[side]) {
      e.slot = null;
      try {
        await rackAdd(st, side, 6, e);
        if (typeof e.state === 'string') await nativeCmd('setState', { strip, slot: e.slot, state: e.state });
        if (e.bypass) await nativeCmd('bypass', { strip, slot: e.slot, on: true });
      } catch (err) { nativeSend({ event: 'error', message: `An effect in your rack didn't load: ${err.message}` }); }
    }
  }
  st.applied = true;
  await mixCmd(st)?.catch(warn); // its fader, Send and monitor as the page last set them
  return rackView(st); // what didn't load is dropped
}
// The page's strip list into pf-host. A strip that stays keeps its pf-host id, rack and mix; the first new one gets
// "main" (pf-host's one strip before any `strips`), later ones a fresh id, and its saved rack (channel: the strip's input
// from before racks were saved).
// One strip list at a time (the page's, a crash restart's): two interleaved would mix up ids and racks
const stripsQueued = (list) => (native.stripsQ = (native.stripsQ ?? Promise.resolve()).catch(() => {}).then(() => stripsSet(list)));
async function stripsSet(list) {
  const next = list.map(({ key, channel }) => stripOf(key) ?? { key, rack: null, channel });
  for (const st of next.filter((s) => !s.id)) {
    st.id = native.ids++ ? `s${native.ids}` : 'main'; // main, then s2, s3…, never reused: a removed strip's rack may still be in pf-host
    let rack = null;
    try { rack = JSON.parse(fs.readFileSync(rackFile(st.key), 'utf8')); } catch {} // none yet
    const r = rack && typeof rack === 'object' ? rack : { inputs: [Number.isInteger(st.channel) ? st.channel : 0] };
    for (const s of SIDES) r[s] = (Array.isArray(r[s]) ? r[s] : []).filter((e) => typeof e?.uid === 'string').slice(0, 6);
    Object.assign(st, { rack: r, restored: !!rack, applied: false });
  }
  // the monitor pair is the interface's: a new strip takes the running one, so adding a strip never moves Hear on
  const outputs = (next.find((s) => s.applied) ?? next[0]).rack.outputs;
  for (const st of next) if (outputs) st.rack.outputs = outputs;
  await nativeCmd('strips', { list: next.map((st) => ({ id: st.id, ...routeOf(st.rack), outputs: undefined })) });
  // private until the page's mix sends it (pf-host starts a new strip unsent; a reused implicit main was sent)
  for (const st of next) if (!st.applied) await nativeCmd('mix', { strip: st.id, send: false });
  await nativeCmd('mix', { strip: 'track', send: native.trackSend }); // the track bus too (pf-host starts it sent)
  native.strips = next;
  const out = {};
  for (const st of next) {
    if (st.applied && st.missing && st.rack.ampOn !== false) await ampLoad(st); // Check again: installed meanwhile?
    const rack = st.applied ? await rackView(st) : await rackApply(st);
    out[st.key] = { rack, restored: st.restored, missing: !!st.missing, error: st.error || undefined };
  }
  return out;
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
    const n = all.length - (all.length % 8); // whole stereo float32 frames only
    rest = all.subarray(n);
    if (!n || !native.pcm.size) return;
    const chunk = new Uint8Array(all.subarray(0, n)); // a copy: a view would clone its whole backing buffer
    for (const port of native.pcm) port.postMessage(chunk);
  });
  proc.stderr.setEncoding('utf8'); // a UTF-8 character split across two chunks stays whole
  proc.stderr.on('data', (d) => {
    text += d;
    for (let i; (i = text.indexOf('\n')) >= 0; text = text.slice(i + 1)) nativeLine(text.slice(0, i));
  });
  proc.stdin.on('error', () => {}); // it died: 'exit' handles that
  proc.on('exit', (code) => nativeExit(proc, code));
  // the plug-ins' states (the tone) change in their own windows: fetch them now and then to save, and to restore after a crash
  native.poll = setInterval(async () => {
    if (native.proc !== proc || native.polling) return;
    native.polling = true;
    for (const st of native.strips.filter((s) => s.applied)) {
      const rack = st.rack;
      const get = (slot) => nativeCmd('getState', { strip: st.id, slot }).then((r) => r.state, () => null);
      let changed = false;
      const amp = await get(0);
      if (amp && amp !== rack.amp) { rack.amp = amp; changed = true; }
      for (const e of SIDES.flatMap((s) => rack[s])) {
        const state = e.slot && await get(e.slot);
        if (state && state !== e.state) { e.state = state; changed = true; }
      }
      if (changed && st.applied) rackSave(st); // still running (rackSave skips a forgotten strip)
    }
    native.polling = false;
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
  if (m.event === 'track' && native.track) native.track.seek = m.pos; // where it comes back after a crash
  if (m.event === 'take.done') m = takeDone(m);
  // pf-host's strip ids never reach the page: its keys instead
  if (m.event === 'levels') m.strips = Object.fromEntries(Object.entries(m.strips ?? {}).map(([id, v]) => [keyOf(id), v]).filter(([k]) => k));
  if (m.event === 'stats' && Array.isArray(m.strips)) m.strips = m.strips.map(({ id, ...s }) => ({ ...s, key: keyOf(id) }));
  if ('strip' in m) { m.key = keyOf(m.strip); delete m.strip; }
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
  const slot = Number(args.slot);
  // what the page may open: the null device in tests, else the platform's own (ASIO, CoreAudio) and, on Windows, any
  // device through Windows audio ("WASAPI": main picks exclusive or shared mode, renderer/native-pick.js)
  const listTypes = async () => {
    const { types } = await nativeCmd('list');
    return NATIVE_TEST ? types.filter((t) => t.type === 'null') : nativeTypes(types, NATIVE_TYPE);
  };
  if (cmd === 'list') return listTypes();
  if (cmd === 'open') {
    // only what list offers (renderer/native-pick.js); CoreAudio and Windows audio: a device with no outputs (a mic) plays
    // you back on another device (output); WASAPI: shared when exclusive mode would take a device the browser uses
    const open = openArgs(args, NATIVE_TYPE, NATIVE_TEST);
    const key = JSON.stringify(open);
    if (native.opened?.key === key) return native.opened.reply; // a rebuild: no rescan of the devices
    if (open.output !== undefined || open.type === 'WASAPI') checkNames(open, await listTypes());
    native.open = open; // a crash restart opens it the same way (WASAPI: exclusive first again)
    native.opened = null;
    // a close (or another open) during the exclusive check stops it: nothing reopens what the page closed
    const reply = await openNative(open, guarded(nativeCmd, () => native.open === open));
    native.opened = { key, reply };
    for (const st of native.strips) if (st.applied) await nativeCmd('route', { strip: st.id, ...routeOf(st.rack) }); // another interface may have fewer channels
    return reply;
  }
  if (cmd === 'close') {
    native.open = native.opened = native.master = native.track = null; // pf-host keeps the track loaded: unloaded below
    await nativeCmd('track', { unload: true }).catch(() => {});
    nativeSend({ event: 'track', loaded: false });
    return nativeCmd('close');
  }
  // The page's interface strips (input.key; channel: a strip's input from before racks were saved), in its order, all on
  // the open interface: each strip's saved rack is applied once per running engine. Answers each strip's rack.
  if (cmd === 'strips') {
    if (!native.opened) throw new Error('Your interface isn\'t open.');
    const list = Array.isArray(args.list) ? args.list : [];
    if (!list.length || list.length > 16) throw new Error('1 to 16 interface strips.');
    const keys = list.map((x) => String(x?.key));
    if (keys.some((k) => !RACK_KEY.test(k)) || new Set(keys).size !== keys.length) throw new Error('Bad guitar strip key.');
    return { strips: await stripsQueued(list.map((x, k) => ({ key: keys[k], channel: Number.isInteger(x.channel) && x.channel >= 0 && x.channel < 64 ? x.channel : 0 }))) };
  }
  if (cmd === 'forget') { // the strip was removed
    if (!RACK_KEY.test(String(args.key))) throw new Error('Bad guitar strip key.');
    native.strips = native.strips.filter((s) => s.key !== args.key); // pf-host drops it with the page's next strip list
    return fs.promises.rm(rackFile(args.key), { force: true });
  }
  if (cmd === 'setState') { // a state saved by an older version (the page's IndexedDB)
    const st = stripOf(String(args.key));
    if (typeof args.state !== 'string' || !st?.applied) return {};
    st.rack.amp = args.state;
    rackSave(st);
    return nativeCmd('setState', { strip: st.id, state: args.state });
  }
  if (cmd === 'plugins') { // the effects to pick from (never their files)
    if (args.rescan || !pluginsLoad()) await (native.scanning ??= scanPlugins().finally(() => { native.scanning = null; }));
    return native.plugins.plugins.map(({ name, vendor, category, uid }) => ({ name, vendor, category, uid }));
  }
  if (cmd === 'monitor') { native.master = { on: !!args.on }; return nativeCmd('monitor', native.master); } // the master switch
  // The track bus's Send (the backing track and the jam song in the call): {track: true, send}
  if (cmd === 'mix' && args.track === true) {
    if (typeof args.send !== 'boolean') throw new Error('The track\'s Send is on or off.');
    native.trackSend = args.send;
    return native.strips.length ? nativeCmd('mix', { strip: 'track', send: args.send }) : {}; // none yet: stripsSet sends it
  }
  // A strip's fader (dB), Send (the app's Mute too: off), Listen (monitor) and Solo
  if (cmd === 'mix') {
    const st = stripOf(String(args.key)), m = {};
    if (!st) throw new Error('No such interface strip.');
    if (args.gain !== undefined) {
      if (!Number.isFinite(args.gain)) throw new Error('A fader level is a number of dB.');
      m.gain = Math.min(18, Math.max(-100, args.gain));
    }
    for (const k of ['send', 'monitor', 'solo']) if (typeof args[k] === 'boolean') m[k] = args[k];
    st.mix = { ...st.mix, ...m };
    return st.applied ? mixCmd(st) : {}; // not yet: rackApply sends it (a restart under way)
  }
  const RACK_CMDS = ['rack', 'add', 'remove', 'move', 'bypass', 'amp', 'hear', 'route'];
  const st = RACK_CMDS.includes(cmd) || (cmd === 'editor' && args.key !== undefined) ? stripFor(args.key) : null, strip = st?.id;
  if (cmd === 'rack') return rackView(st);
  if (cmd === 'add') {
    const side = args.side === 'post' ? 'post' : 'pre', e = { uid: String(args.uid), bypass: false };
    await rackAdd(st, side, Number(args.index) || 0, e);
    st.rack[side].push(e); // rackView puts it in pf-host's order
    return rackView(st);
  }
  if (cmd === 'remove' || cmd === 'move' || cmd === 'bypass') {
    const e = effects(st).find((x) => x.slot === slot);
    if (!e) throw new Error('No such effect.');
    if (cmd === 'bypass') await nativeCmd('bypass', { strip, slot, on: e.bypass = !!args.on });
    else if (cmd === 'move') await nativeCmd('move', { strip, slot, side: args.side === 'post' ? 'post' : 'pre', index: Number(args.index) || 0 });
    else await nativeCmd('remove', { strip, slot });
    return rackView(st);
  }
  if (cmd === 'amp') { // TONE3000, or none (a hardware amp)
    st.rack.ampOn = !!args.on;
    await nativeCmd('amp', { strip, on: st.rack.ampOn });
    await mixCmd(st); // the default monitor mode follows the amp
    return rackView(st);
  }
  if (cmd === 'hear') {
    if (!['both', 'track'].includes(args.mode)) throw new Error('Hear the guitar and track, or the track only.');
    st.rack.hear = args.mode;
    await mixCmd(st);
    return rackView(st);
  }
  if (cmd === 'route') { // the strip's input (one, or a stereo pair), and the monitor's output pair (the interface's: every strip's), on the open device
    const { inputNames = [], outputNames = [] } = native.opened?.reply ?? {};
    if (!chans(args.inputs, inputNames.length, [1, 2]) || !chans(args.outputs, outputNames.length, [2])) throw new Error('No such channel on this interface.');
    st.rack.inputs = args.inputs;
    for (const s of native.strips) { s.rack.outputs = args.outputs; if (s !== st) rackSave(s); }
    await nativeCmd('route', { strip, ...routeOf(st.rack) });
    return rackView(st);
  }
  // the backing track: a file picked in main's own dialog (the page never names one), played into the outputs and the call
  if (cmd === 'trackFile') {
    if (!native.opened) throw new Error('Join voice first: the track plays through your interface.');
    const win = BrowserWindow.getFocusedWindow() ?? (native.owner && BrowserWindow.fromWebContents(native.owner)); // the mixer's or the song's own window (mac: its sheet), else the app's
    const { canceled, filePaths } = NATIVE_TEST && process.env.PF_TEST_TRACK ? { filePaths: [process.env.PF_TEST_TRACK] } // tests can't click a dialog
      : await (win ? dialog.showOpenDialog(win, TRACK_DIALOG) : dialog.showOpenDialog(TRACK_DIALOG));
    if (canceled || !filePaths[0]) return native.track ? nativeCmd('track', {}) : { loaded: false };
    const track = { load: filePaths[0], loop: native.track?.loop ?? false, volume: native.track?.volume ?? 0.8, seek: 0 };
    const info = await nativeCmd('track', track);
    native.track = track;
    return info;
  }
  if (cmd === 'track') {
    if (!native.track || !native.opened) return { loaded: false };
    if (args.unload) { native.track = null; return nativeCmd('track', { unload: true }); }
    const t = {};
    if (typeof args.play === 'boolean') t.play = args.play;
    if (typeof args.loop === 'boolean') native.track.loop = t.loop = args.loop;
    if (Number.isFinite(args.volume)) native.track.volume = t.volume = Math.min(1, Math.max(0, args.volume));
    if (Number.isFinite(args.seek)) native.track.seek = t.seek = Math.max(0, args.seek);
    return nativeCmd('track', t);
  }
  // a strip's amp (no slot) or effect window; no strip and show false: every window
  if (cmd === 'editor') return nativeCmd('editor', { ...(st && { strip }), ...(args.slot !== undefined && { slot: Number.isInteger(slot) ? slot : -1 }), show: !!args.show });
  if (cmd === 'stats') { const s = await nativeCmd('stats'); return { ...s, strips: (s.strips ?? []).map(({ id, ...x }) => ({ ...x, key: keyOf(id) })) }; }
  if (cmd.startsWith('jam.')) return jamRun(cmd.slice(4), args);
  throw new Error(`Unknown guitar engine command: ${cmd}`);
}

// ---------- jam room (renderer/jam.js): pf-host plays a song's timeline (on the track bus: your monitor, and the call,
// so the room hears it with you) and records takes. The page names clips by blob id and takes by take id, never a path:
// main keeps the files, downloads and uploaded takes in userData/jam-cache/<blob>.<ext>, takes not uploaded yet in
// userData/takes/<take>.flac. A deleted song's files leave the cache (forget). shortcut: a deleted take's file stays in
// the cache until its song goes; prune by the room's songs if it grows.
const JAM_ID = /^[\w-]{1,100}$/; // the room's blob ids, or Google Drive file ids
const jamPath = (dir, id, ext) => {
  if (!JAM_ID.test(String(id)) || !JAM.EXTS.includes(ext)) throw new Error('No such clip.'); // what pf-host reads (by extension)
  return path.join(app.getPath('userData'), dir, `${id}.${ext}`);
};
const cached = (c) => jamPath('jam-cache', c?.blob, c?.ext);
const takeFile = (take, ext = 'flac') => jamPath('takes', take, ext === 'wav' ? 'wav' : 'flac'); // wav: pf-host's FLAC conversion failed
const jamInt = (v, lo, hi, fallback) => (Number.isInteger(v) && v >= lo && v <= hi ? v : fallback);
const jamNum = (v, lo, hi, fallback) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : fallback);
const jamBool = (v) => v === true;
// The disk side, with or without pf-host (the desktop app without it still caches downloads)
// Windows: a file just written can be held for a while (pf-host's converter closing it, an antivirus scan or the indexer):
// EPERM/EBUSY/EACCES on rename. Retry ~5 s, backing off; then copy it and delete the original (its own retries; a file
// still held stays behind: a later launch offers it again as a take, which only costs a duplicate prompt).
async function renameRetry(from, to) {
  const busy = (err) => ['EPERM', 'EBUSY', 'EACCES'].includes(err.code);
  for (let i = 0, wait = 50, waited = 0; ; i++) {
    try { return await fs.promises.rename(from, to); } catch (err) { if (!busy(err)) throw err; if (waited >= 5000) break; }
    await new Promise((r) => setTimeout(r, wait));
    waited += wait; wait = Math.min(1000, wait * 2);
  }
  await fs.promises.copyFile(from, to);
  await fs.promises.rm(from, { force: true, maxRetries: 10, retryDelay: 200 }).catch(() => {});
}
async function jamFiles(cmd, a, e) {
  if (cmd === 'has') return (Array.isArray(a.clips) ? a.clips : []).filter((c) => { try { return fs.existsSync(cached(c)); } catch { return false; } }).map((c) => c.blob);
  if (cmd === 'get') return fs.promises.readFile(cached(a));
  if (cmd === 'put') { // a download, or an imported file to upload
    if (!(a.bytes instanceof Uint8Array) || a.bytes.length > JAM.DRIVE_MAX) throw new Error('That file is too big.');
    const f = cached(a);
    await fs.promises.mkdir(path.dirname(f), { recursive: true });
    await fs.promises.writeFile(`${f}.tmp`, a.bytes);
    return fs.promises.rename(`${f}.tmp`, f);
  }
  if (cmd === 'rec') return recTake(a);
  if (cmd === 'take') return fs.promises.readFile(takeFile(a.take, a.ext)); // its bytes, to upload
  if (cmd === 'keep') { // uploaded: it is that blob now
    const f = cached({ blob: a.blob, ext: a.ext === 'wav' ? 'wav' : 'flac' });
    await fs.promises.mkdir(path.dirname(f), { recursive: true });
    await renameRetry(takeFile(a.take, a.ext), f);
    return void native.takes.delete(a.take);
  }
  if (cmd === 'drop') {
    await recs.get(a.take)?.fh.close().catch(() => {});
    recs.delete(a.take);
    await Promise.all(['flac', 'wav'].map((ext) => fs.promises.rm(takeFile(a.take, ext), { force: true })));
    return void native.takes.delete(a.take);
  }
  if (cmd === 'move') return fs.promises.rename(cached(a), cached({ blob: a.to, ext: a.ext })); // an import: its blob id now
  if (cmd === 'forget') { // a deleted song's files
    for (const c of Array.isArray(a.clips) ? a.clips : []) await fs.promises.rm(cached(c), { force: true }).catch(() => {});
    return;
  }
  if (cmd === 'pending') { // takes not uploaded: done (the upload failed) or cut short (pf-host or the app stopped)
    const names = await fs.promises.readdir(path.join(app.getPath('userData'), 'takes')).catch(() => []);
    for (const n of names) { const take = n.split('.')[0]; if (JAM_ID.test(take) && !native.takes.has(take)) strand(take); }
    return [...native.takes.values()].filter(Boolean);
  }
  if (cmd === 'drive') { // to the room's Google Drive from disk: only a session URL Google's upload API made (the room got it)
    if (!/^https:\/\/www\.googleapis\.com\/upload\/drive\/v3\/files\?/.test(String(a.url))) throw new Error('Not a Google Drive upload.');
    return driveUpload(a.url, a.take !== undefined ? takeFile(a.take, a.ext) : cached(a));
  }
  if (cmd === 'export') return jamExport(a, e);
  if (cmd === 'riff') { // a chat riff (renderer/riff.js): 1-2 channels, ≤ 60 s, as MP3 192 (a worker), its bytes back
    exportFile.checkAudio('mp3-192', a.channels);
    if (a.channels[0].length > JAM.RATE * RIFF.SECONDS + JAM.RATE) throw new Error('A riff is up to 60 seconds.'); // a second's slack: the recorder stops itself at 60
    return exportFile.encode('mp3-192', a.channels);
  }
  if (cmd === 'exportDir') { // stems: a folder picked once, named by a token for 10 min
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
// PF_EXPORT_DIR (a test copy only, an absolute folder) skips both dialogs.
const EXPORT_TEST = NATIVE_TEST && path.isAbsolute(process.env.PF_EXPORT_DIR ?? '') ? process.env.PF_EXPORT_DIR : null;
const exportDirs = new Map(); // token -> { dir, until }
let lastExport = null; // the last file written (reveal)
const dialogWin = () => BrowserWindow.getFocusedWindow() ?? win;
async function pickDir() {
  const { canceled, filePaths } = await dialog.showOpenDialog(dialogWin(), { title: 'Export stems to', defaultPath: app.getPath('downloads'), properties: ['openDirectory', 'createDirectory'] });
  return canceled ? null : filePaths[0];
}
async function jamExport(a, e) {
  const { format, channels } = a;
  exportFile.checkAudio(format, channels);
  const ext = exportFile.FORMATS[format], base = exportFile.safeName(typeof a.name === 'string' ? a.name : '');
  let dir = EXPORT_TEST, file = null;
  if (a.token !== undefined) {
    for (const [t, d] of exportDirs) if (d.until < Date.now()) exportDirs.delete(t);
    const d = exportDirs.get(String(a.token));
    if (!d) throw new Error('Pick the folder again: that one expired.');
    d.until = Date.now() + 10 * 60e3; // 10 min from its last stem: a long song's stems take a while
    dir = d.dir;
  } else if (!dir) {
    const r = await dialog.showSaveDialog(dialogWin(), { title: 'Export', defaultPath: path.join(app.getPath('downloads'), `${base}.${ext}`),
      filters: [ext === 'mp3' ? { name: 'MP3 audio', extensions: ['mp3'] } : { name: 'WAV audio', extensions: ['wav'] }] });
    if (r.canceled || !r.filePath) return { canceled: true };
    file = r.filePath; // the dialog asked before replacing a file
  }
  const bytes = await exportFile.encode(format, channels, (p) => !e.sender.isDestroyed() && e.sender.send('jam-progress', p));
  if (file) await fs.promises.writeFile(file, bytes);
  else file = await exportFile.writeNew(dir, base, ext, bytes);
  lastExport = file;
  return { saved: path.basename(file) };
}
// A region dragged out (renderer/jam-export.js dragGrip): dragFile makes its file beforehand, a copy of the cached file
// ({name, blob, ext}: a clone where the disk can, never a hard link: a drop target that edits it in place would change
// the cache) or {name, channels} written as a WAV 24 (export-file.js: in a worker), as
// userData/jam-drag/<uuid>/<name>.<ext> → {id, name, size} (name and size: the page knows its own region dropped back).
// At most DRAGS_READY wait there (the oldest goes). drag {id, pop} moves its folder to jam-dragged (a drop target may
// keep reading it: a DAW that links files in place) and starts the OS drag with it, from the window the pointer is in
// (the song's own, pop). The page names neither. jam-drag is emptied at launch and on quit; jam-dragged loses folders
// older than 30 days at launch.
const dragDir = () => path.join(app.getPath('userData'), 'jam-drag');
const draggedDir = () => path.join(app.getPath('userData'), 'jam-dragged');
const DRAGS_READY = 8;
const dragFiles = new Map(); // id -> its file, oldest first
let dragIcon = null;
async function dragFile(a) {
  const name = typeof a.name === 'string' ? a.name : '';
  if (a.channels === undefined) {
    const from = cached(a), file = exportFile.dragTarget(dragDir(), name, a.ext);
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    await fs.promises.copyFile(from, file, fs.constants.COPYFILE_FICLONE); // clone if the disk can, else a copy
    return remember(file);
  }
  exportFile.checkAudio('wav24', a.channels);
  const bytes = await exportFile.encode('wav24', a.channels), file = exportFile.dragTarget(dragDir(), name, 'wav');
  await fs.promises.mkdir(path.dirname(file), { recursive: true });
  await fs.promises.writeFile(file, bytes);
  return remember(file);
}
async function remember(file) {
  const id = path.basename(path.dirname(file)), { size } = await fs.promises.stat(file);
  dragFiles.set(id, file);
  const ready = [...dragFiles].filter(([, f]) => f.startsWith(dragDir() + path.sep));
  for (const [old, f] of ready.slice(0, -DRAGS_READY)) {
    dragFiles.delete(old);
    fs.promises.rm(path.dirname(f), { recursive: true, force: true }).catch(() => {});
  }
  return { id, name: path.basename(file), size };
}
async function startDrag(a, e) {
  const id = String(a.id);
  let file = dragFiles.get(id);
  if (!file || !fs.existsSync(file)) throw new Error('That file is gone: drag it again.');
  if (file.startsWith(dragDir() + path.sep)) { // dragged now: kept past a quit
    const to = path.join(draggedDir(), id);
    await fs.promises.mkdir(draggedDir(), { recursive: true });
    await fs.promises.rename(path.dirname(file), to);
    dragFiles.set(id, file = path.join(to, path.basename(file)));
  }
  const w = a.pop === true && pops['pf-jam'] && !pops['pf-jam'].isDestroyed() ? pops['pf-jam'].webContents : e.sender;
  dragIcon ??= nativeImage.createFromPath(path.join(__dirname, 'renderer', 'icon-192.png')).resize({ width: 48, height: 48, quality: 'best' }); // mac refuses an empty icon
  w.startDrag({ file, icon: dragIcon });
}
const clearDrags = () => fs.rmSync(dragDir(), { recursive: true, force: true });
async function pruneDragged() {
  const old = Date.now() - 30 * 24 * 3600e3;
  for (const d of await fs.promises.readdir(draggedDir()).catch(() => [])) {
    const p = path.join(draggedDir(), d);
    if ((await fs.promises.stat(p).catch(() => null))?.mtimeMs < old) await fs.promises.rm(p, { recursive: true, force: true }).catch(() => {});
  }
}
// A take the page records (a browser strip, renderer/jam-rec.js: no pf-host): userData/takes/<take>.wav, 24-bit PCM.
// {open: true, channels: 1 | 2} makes the file (a fresh uuid) -> {take}; {take, bytes} appends (whole frames; the page
// made them in its audio thread: nothing is encoded here) and rewrites the header, so a crash keeps all of it (pending
// offers it, as pf-host's); {take, end: true, rate} closes it at its rate (48000 ± 0.1%: pf-host's clock against the
// page's, renderer/jam-pass.js fileRate) and passes -> the pending take {take, ext, size, passes}. A reload of the page
// leaves it pending (crashed: placed where it started).
const recs = new Map(); // take -> { fh, ch, size }
async function recTake(a) {
  if (a.open) {
    const take = crypto.randomUUID(), ch = a.channels === 1 ? 1 : 2, f = takeFile(take, 'wav');
    await fs.promises.mkdir(path.dirname(f), { recursive: true });
    const fh = await fs.promises.open(f, 'wx'); // never over a file
    recs.set(take, { fh, ch, size: 0, pending: new Set() });
    native.takes.set(take, null); // recording: not offered as pending
    await fh.write(exportFile.wavHeader(0, ch, 24, JAM.RATE), 0, 44, 0);
    return { take };
  }
  const r = recs.get(String(a.take));
  if (!r) throw new Error('That take is over.');
  if (a.end) {
    recs.delete(String(a.take));
    await Promise.all(r.pending); // appends still landing
    const size = Math.floor(Math.max(0, (await r.fh.stat()).size - 44) / (3 * r.ch)) * 3 * r.ch; // what the file holds, whole frames
    await r.fh.write(exportFile.wavHeader(size, r.ch, 24, jamInt(a.rate, 47952, 48048, JAM.RATE)), 0, 44, 0);
    await r.fh.close();
    // its passes (the page placed it: renderer/jam-pass.js passesOf), kept for a retry; none: placed where it started
    const passes = Array.isArray(a.passes) && a.passes.length <= 1000 ? a.passes.map((p) => ({ in: jamInt(p?.in, 0, 1e10, 0), start: jamInt(p?.start, 0, 1e10, 0), length: jamInt(p?.length, 0, 1e10, 0) })) : null;
    const one = { take: String(a.take), ext: 'wav', size: 44 + size, ...(passes ? { passes } : { crashed: true }) };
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
  try { await done; } finally { r.pending.delete(done); }
}
function recsGone() { // the page went (a reload): its takes stay on disk, offered as pending (strand) to the next page
  for (const [take, r] of recs) { r.fh.close().catch(() => {}); native.takes.delete(take); }
  recs.clear();
}
// A take pf-host finished: the page gets its take id, not its file
// (<take>.flac, or <take>.flac.wav when pf-host couldn't convert it: renamed <take>.wav so the extension says what it is)
// A multi-strip take has one per armed strip (`takes`), each its own file, all from the same sample; the first one's
// fields stay at the top as before.
function takeDone(m) {
  const { file, dry, takes = [{ strip: undefined, file, latencySamples: m.latencySamples, passes: m.passes }], ...rest } = m; // no paths for the page
  const done = takes.map((t) => {
    const name = path.basename(String(t.file)), take = name.split('.')[0], ext = name.endsWith('.flac') ? 'flac' : 'wav';
    if (!native.takes.has(take)) console.warn('jam: a take main.js didn\'t arm', t.file);
    if (name.endsWith('.flac.wav')) try { fs.renameSync(t.file, takeFile(take, 'wav')); } catch (e) { console.warn('jam: take rename', e.message); }
    let size = 0;
    try { size = fs.statSync(takeFile(take, ext)).size; } catch {}
    const one = { dropped: rest.dropped, underruns: rest.underruns, latencySamples: t.latencySamples, passes: t.passes, take, ext, size, key: keyOf(t.strip) };
    native.takes.set(take, one); // pending until uploaded (keep) or dropped
    return one;
  });
  return { ...rest, ...done[0], takes: done };
}
// A take with no take.done (pf-host or the app stopped mid-take): its WAV is all but ~the last second (pf-host rewrites
// the header every second). Pending as { take, ext, crashed: true }; nothing on disk: forgotten.
function strand(take) {
  const flac = takeFile(take), wav = takeFile(take, 'wav');
  try { fs.rmSync(flac.replace(/\.flac$/, '.part.flac'), { force: true }); } catch {} // pf-host's FLAC cut short: the .flac.wav beside it is the take
  try { if (fs.existsSync(`${flac}.wav`)) fs.renameSync(`${flac}.wav`, wav); } catch (e) { console.warn('jam: take rename', e.message); }
  const ext = fs.existsSync(flac) ? 'flac' : fs.existsSync(wav) ? 'wav' : null;
  if (ext) native.takes.set(take, { take, ext, size: fs.statSync(takeFile(take, ext)).size, crashed: true }); else native.takes.delete(take);
}
// The page's jam commands for pf-host, checked (positions: whole 48 kHz samples)
async function jamRun(cmd, a) {
  const HOUR = JAM.RATE * 3600;
  if (['play', 'stop', 'state'].includes(cmd)) return nativeCmd(`jam.${cmd}`);
  if (cmd === 'seek') return nativeCmd('jam.seek', { pos: jamInt(a.pos, 0, HOUR, 0) });
  if (cmd === 'loop') { // {start, end}, or {} for off
    if (a.end === undefined) return nativeCmd('jam.loop', {});
    return nativeCmd('jam.loop', { start: jamInt(a.start, 0, HOUR, 0), end: jamInt(a.end, 0, HOUR, 0) });
  }
  if (cmd === 'record') return nativeCmd('jam.record', { on: jamBool(a.on) });
  if (cmd === 'tempo') { // the metronome: on the monitor only, never in the call or the take
    return nativeCmd('jam.tempo', { bpm: jamNum(a.bpm, 20, 300, 120), beats: jamInt(a.beats, 1, 12, 4), click: jamBool(a.click), level: jamNum(a.level, 0, 1, 0.5), countIn: jamInt(a.countIn, 0, 2, 0) });
  }
  if (cmd === 'mix') {
    const m = { track: jamInt(a.track, 0, 15, -1) };
    if (a.gain !== undefined) m.gain = jamNum(a.gain, 0, 2, 1);
    if (a.pan !== undefined) m.pan = jamNum(a.pan, -1, 1, 0);
    for (const k of ['mute', 'solo', 'stereo']) if (typeof a[k] === 'boolean') m[k] = a[k];
    return nativeCmd('jam.mix', m);
  }
  if (cmd === 'load') { // the song's tracks, each clip a cached blob
    const tracks = Array.isArray(a.tracks) ? a.tracks : [];
    if (tracks.length > JAM.TRACKS || tracks.reduce((n, t) => n + (t?.clips?.length ?? 0), 0) > JAM.SEGMENTS) throw new Error('Too many tracks or clips.');
    return nativeCmd('jam.load', { tracks: tracks.map((t) => ({
      gain: jamNum(t.gain, 0, 2, 1), pan: jamNum(t.pan, -1, 1, 0), mute: jamBool(t.mute), solo: jamBool(t.solo), stereo: t.stereo !== false,
      clips: (Array.isArray(t.clips) ? t.clips : []).map((c) => {
        const file = cached(c);
        if (!fs.existsSync(file)) throw new Error('A clip isn\'t downloaded yet.');
        const length = jamInt(c.length, 1, HOUR, 1), fadeIn = Math.min(jamInt(c.fadeIn, 0, HOUR, 0), length); // fades: whole samples, within the clip
        return { file, start: jamInt(c.start, 0, HOUR, 0), in: jamInt(c.in, 0, HOUR, 0), length, gain: jamNum(c.gain, 0, 4, 1), fadeIn, fadeOut: Math.min(jamInt(c.fadeOut, 0, HOUR, 0), length - fadeIn) };
      }),
    })) });
  }
  // {keys: the interface strips to record}: a new take file each (FLAC, 24-bit; a fresh name: pf-host refuses one that
  // exists), all starting on the same sample; {off: true} disarms
  if (cmd === 'arm') {
    if (a.off) { for (const [t, d] of native.takes) if (d === null) native.takes.delete(t); return nativeCmd('jam.arm', { file: null }); } // pf-host deletes the empty files
    const keys = (Array.isArray(a.keys) && a.keys.length ? a.keys : native.strips.slice(0, 1).map((s) => s.key)).map(String);
    if (!keys.length || new Set(keys).size !== keys.length) throw new Error('Arm one or more interface strips.');
    const takes = keys.map((key) => ({ key, strip: stripFor(key).id, take: crypto.randomUUID() }));
    await fs.promises.mkdir(path.dirname(takeFile(takes[0].take)), { recursive: true });
    // adjust: the "Recording offset" (converter delay the driver doesn't report), in samples
    const reply = await nativeCmd('jam.arm', { takes: takes.map((t) => ({ strip: t.strip, file: takeFile(t.take) })), adjust: jamInt(a.adjust, -48000, 48000, 0) });
    for (const t of takes) native.takes.set(t.take, null); // armed: recording until take.done
    return { ...reply, take: takes[0].take, takes: takes.map(({ key, take }) => ({ key, take })) };
  }
  throw new Error(`Unknown jam command: ${cmd}`);
}

function nativeExit(proc, code) {
  if (native.proc !== proc) return;
  clearInterval(native.poll);
  native.proc = null;
  native.polling = false;
  native.waiting.forEach((done) => done({ ok: false, error: 'the guitar engine stopped' }));
  for (const [take, done] of native.takes) if (!done) strand(take); // the take it was recording
  const { open, adding } = native;
  Object.assign(native, { opened: null, adding: null });
  for (const st of native.strips) st.applied = false;
  if (adding) { // that plug-in took the engine down: out of every rack, and left out of the list from now on
    pluginsSave({ plugins: native.plugins.plugins.filter((p) => p.bundle !== adding.bundle), bad: [...native.plugins.bad, adding.bundle] });
    for (const st of native.strips) {
      for (const s of SIDES) st.rack[s] = st.rack[s]?.filter((e) => e.uid !== adding.uid);
      rackSave(st);
    }
    nativeSend({ event: 'error', message: `${adding.name} stopped the guitar engine, so it was taken out of your rack and the effects list.` });
  }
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
      if (native.strips.length) await stripsQueued(native.strips); // every strip, its rack and mix
      if (native.master) await nativeRun('monitor', native.master); // as it is now: a Deafen may have come meanwhile
      if (native.track) await nativeCmd('track', native.track).catch(() => { native.track = null; nativeSend({ event: 'track', loaded: false }); }); // paused where it was
      nativeSend({ event: 'restarted' });
    } catch (e) { nativeSend({ event: 'error', message: `The guitar engine stopped and couldn't restart: ${e.message}` }); }
  }, 500);
}

function nativeStop() {
  native.quitting = true;
  native.proc?.stdin.end(); // pf-host closes its device and quits when its stdin closes
}
