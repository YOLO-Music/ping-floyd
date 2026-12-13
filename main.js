const { app, BrowserWindow, Menu, ipcMain, desktopCapturer, session, shell, systemPreferences } = require('electron');
const path = require('path');
const { pathToFileURL } = require('url');
const os = require('os');
const { execFile } = require('child_process');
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
  win.webContents.on('did-start-loading', () => [...captures.keys()].forEach(stopCapture)); // page reloads on disconnect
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
  const version = (await (await fetch(`${UPDATES}/latest.yml`)).text()).match(/^version: (\S+)/m)?.[1]; // Windows' file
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
