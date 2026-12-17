import './debug-guard.ts'; // first: ES modules run in import order, so a refused switch quits before the rest loads
import electron from 'electron';
import path from 'path';
import { pathToFileURL } from 'url';
import os from 'os';
import fs from 'fs';
import { execFile } from 'child_process';
import { autoUpdater } from 'electron-updater';
import { startHost, hostPort } from './host.ts';
import * as macUpdate from './mac-update.ts';
import { readShowRecents } from './dock-recents.ts';
import { globalOk, MAC_TAKEN } from '../renderer/keys.ts';
import { dawsIn } from '../renderer/native-pick.ts';
import * as nativeHost from './native-host.ts'; // the native guitar engine (pf-host)
import * as jamFiles from './jam-files.ts'; // the jam room's files on disk (jam-file)
import { benchLine } from './bench-log.ts'; // --bench-log's lines
import { SCHEME, proofOf } from './app-link.ts'; // pingfloyd://discord?proof=… from the Discord sign-in page
const { app, BrowserWindow, Menu, globalShortcut, MessageChannelMain, Tray, nativeImage, screen, ipcMain, desktopCapturer, net, session, shell, systemPreferences, powerMonitor } = electron;
const { dialog } = electron; // #628's note from the menu bar icon's menu
const { native, nativeRun, nativeStop, writeJson } = nativeHost;
const { recsGone, clearDrags } = jamFiles;
import * as overlay from './overlay.ts'; // the in-game overlay (#710)

// Per-app sound for the mixer (Windows 11: WASAPI process loopback). Optional dependency: absent on mac.
let LoopbackCapture: any = null; // its package has no types
try {
  ({ LoopbackCapture } = require('loopback-capture'));
} catch {}
const captures = new Map(); // key from the renderer -> { cap: LoopbackCapture, port: its chunks' MessagePortMain }
let loads = 0; // page loads: a capture started for an older page must not reach the new one (its keys start at app1 again)

const TEST_COPY = process.argv.includes('--mute-audio'); // registers nothing (the owner's keys stay theirs) and counts as registered
const PORT = hostPort(TEST_COPY && process.env.PF_PORT_OFFSET); // 7777; a test copy's is shifted by PF_PORT_OFFSET (parallel e2e runs). A real app reads no env here
const PAGE = path.join(import.meta.dirname, '../out/renderer/index.html'); // renderer/ as Vite built it (npm run build; npm start builds first)
let host: ReturnType<typeof startHost> | null = null;
let picked: { id: string; name: string } | null = null; // { id, name } chosen in our share picker

// ---------- tray (like Discord): the window's X hides it and the call, the mix and pf-host go on; Quit quits.
let win: Electron.BrowserWindow | null = null,
  tray: Electron.Tray | null = null,
  quitting = false;
const POPS: Record<string, Electron.BrowserWindowConstructorOptions & { width: number; height: number }> = {
  // the page's own windows (app.js popOut), by name: their options (createWindow's open handler)
  'pf-mixer': { width: 900, height: 700, minWidth: 640, minHeight: 560, title: 'Mixer' }, // outer: a whole strip with its fixed 240 px fader (#772) needs a page ~620 px tall under its views (macOS's title bar 32, Windows' ~40); shorter, the window scrolls
  'pf-jam': { width: 1200, height: 760, minWidth: 720, minHeight: 420, title: 'Jam room' }, // over 700 px: not the phone layout
  'pf-share': { width: 960, height: 600, minWidth: 320, minHeight: 200, title: 'Screen share' } // a share's tile (voice.js popShare)
};
const pops: Record<string, Electron.BrowserWindow> = {}; // name: the open window (createWindow); hidden with win in the tray
const popsHidden = new Set<Electron.BrowserWindow>();
const livePops = () => Object.values(pops).filter((w) => !w.isDestroyed());
const closePops = () => {
  popsHidden.clear();
  livePops().forEach((w) => w.close());
};
let trayMic: { muted?: boolean; deafened?: boolean; inVoice?: boolean } = {}; // { muted, deafened, inVoice } as the page shows them (applyMicState, join/leave voice)
const prefsFile = () => path.join(app.getPath('userData'), 'tray.json');
type Prefs = { closeQuits?: boolean; hinted?: boolean; noMenuBar?: boolean; noDock?: boolean; dockRecentsHinted?: boolean; keys?: Keys; [pop: string]: any }; // pop: a pop-out's bounds (mixer, jam, share)
type Keys = Record<string, string | null>; // action: an accelerator or null
let prefs: Prefs = {}; // { closeQuits, hinted, noMenuBar, noDock, dockRecentsHinted (mac) }
try {
  prefs = JSON.parse(fs.readFileSync(prefsFile(), 'utf8'));
} catch {} // none yet
const savePrefs = (changes: Prefs) => {
  prefs = { ...prefs, ...changes };
  try {
    writeJson(prefsFile(), prefs);
  } catch {}
}; // a temp file and a rename: a crash mid-write never loses it
function showWindow() {
  if (!win) return;
  if (win.isMinimized()) win.restore();
  livePops().forEach((w) => popsHidden.has(w) && w.showInactive()); // back from the tray with the window
  popsHidden.clear();
  win.show();
  win.focus();
}
function trayMenu() {
  tray?.setContextMenu(
    Menu.buildFromTemplate([
      { label: 'Open Ping Floyd', click: showWindow },
      { label: trayMic.muted ? 'Unmute' : 'Mute', click: () => win?.webContents.send('tray', 'mute') },
      { label: trayMic.deafened ? 'Undeafen' : 'Deafen', click: () => win?.webContents.send('tray', 'deafen') },
      update.state === 'ready'
        ? { label: 'Restart to update', click: restartToUpdate }
        : { label: TRAY_CHECK[update.state ?? ''] ?? 'Check for updates', enabled: !TRAY_CHECK[update.state ?? ''], click: () => void checkByHand() }, // its label says how it went
      { type: 'separator' },
      ...(process.platform === 'darwin'
        ? [
            { label: 'Show in menu bar', type: 'checkbox' as const, checked: true, click: () => setImmediate(placeApp, { noMenuBar: true }) }, // back on: User settings > App. Next tick: not while its own menu runs
            { label: 'Show Dock icon', type: 'checkbox' as const, checked: !prefs.noDock, click: (i: Electron.MenuItem) => setImmediate(() => placeApp({ noDock: !i.checked }) && dockDialog()) }
          ]
        : []),
      { label: 'Close button quits the app', type: 'checkbox' as const, checked: !!prefs.closeQuits, click: (i: Electron.MenuItem) => savePrefs({ closeQuits: i.checked }) },
      ...(app.isPackaged
        ? [
            {
              label: 'Start with the computer',
              type: 'checkbox' as const,
              checked: app.getLoginItemSettings(LOGIN).openAtLogin,
              click: (i: Electron.MenuItem) => app.setLoginItemSettings({ ...LOGIN, openAtLogin: i.checked })
            }
          ]
        : []), // in the tray: --hidden (mac: wasOpenedAtLogin)
      { type: 'separator' },
      { label: 'Quit Ping Floyd', click: () => app.quit() }
    ])
  );
}
// ---------- global hotkeys: Mute, Deafen and Clip that from any app. globalShortcut gives keydown only (no push-to-talk: the page's
// own keys do that while it has focus) and takes the key from every other app. The tray's path: the page clicks its buttons.
const KEY_DEFAULTS = { mute: null, deafen: null, clip: null, overlay: 'CommandOrControl+Shift+O' }; // clip: Clip that (renderer/clip.js). Opt-in, like Discord: any combo takes a key from Teams, VS Code, Firefox… overlay: the in-game overlay's controls, registered only while it shows
const keysNow = () => ({ ...KEY_DEFAULTS, ...prefs.keys }); // prefs.keys: an accelerator or null (none) per action
let hotkeys: Record<string, string> = {}; // action: '' registered, else why not
const pressed = (action: string) => (action === 'overlay' ? overlay.toggleOverlay() : win?.webContents.send('tray', action));
function setHotkeys(keys: Keys) {
  globalShortcut.unregisterAll();
  hotkeys = {};
  for (const [action, acc] of Object.entries(keys)) {
    if (!acc || (action === 'overlay' && !overlay.shown())) continue;
    if (process.platform === 'darwin' && MAC_TAKEN.has(acc)) {
      hotkeys[action] = 'macOS uses this key. Pick another.';
      continue;
    } // register says yes for these (see MAC_TAKEN)
    let ok = false;
    try {
      ok = TEST_COPY || globalShortcut.register(acc, () => pressed(action));
    } catch {} // a bad saved one throws
    hotkeys[action] = ok ? '' : 'Another app (or the other hotkey) has this key. Pick another.';
  }
}
function trayIcon(draw = (i: Electron.NativeImage) => i) {
  const big = nativeImage.createFromPath(path.join(import.meta.dirname, '../renderer/icon-512.png'));
  const icon = draw(big.resize({ width: 16, height: 16, quality: 'best' }));
  icon.addRepresentation({ scaleFactor: 2, buffer: draw(big.resize({ width: 32, height: 32, quality: 'best' })).toPNG() }); // HiDPI
  return icon;
}
function dotted(img: Electron.NativeImage) {
  // the unread tray icon: a red dot drawn into the corner of the bitmap (no icon file)
  const { width: w, height: h } = img.getSize(),
    px = img.toBitmap(),
    r = w * 0.28;
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      if ((x + 0.5 - (w - r)) ** 2 + (y + 0.5 - (h - r)) ** 2 <= r * r) px.set([0x43, 0x3f, 0xf2, 0xff], (y * w + x) * 4); // BGRA #f23f43
    }
  return nativeImage.createFromBitmap(px, { width: w, height: h });
}
let trayIcons: { plain: Electron.NativeImage; dot: Electron.NativeImage } | null = null; // Windows' (mac: a template image, unread in its title)
function createTray() {
  if (process.platform === 'darwin')
    tray = new Tray(path.join(import.meta.dirname, 'trayTemplate.png')); // black + alpha (and @2x): macOS tints it for the menu bar
  else {
    trayIcons ??= { plain: trayIcon(), dot: trayIcon(dotted) };
    tray = new Tray(trayIcons.plain);
  }
  tray.setToolTip('Ping Floyd');
  // Windows. Not mac: a left click there opens the menu and also emits 'click' (on mouse-down), so every menu opened
  // (to Mute, Quit) would bring the window and the mixer back from the tray behind it.
  if (process.platform !== 'darwin') tray.on('click', showWindow);
  trayMenu();
}
// mac: the menu bar item and the Dock icon can each go (User settings > App, the item's own menu). The Dock icon only
// while the item shows, so the app can always be reached. True when this turned the Dock icon off.
function placeApp(changes?: Prefs) {
  const hadDock = !prefs.noDock;
  if (changes) savePrefs({ ...changes, ...((changes.noMenuBar ?? prefs.noMenuBar) && { noDock: false }) });
  if (prefs.noMenuBar) {
    tray?.destroy();
    tray = null;
  } else if (!tray) createTray();
  if (prefs.noDock && tray) app.dock?.hide();
  else if (app.dock && !app.dock.isVisible()) app.dock.show();
  setBadge(alerts); // the title of a new item; trayMenu's Show Dock icon
  trayMenu();
  return hadDock && !!prefs.noDock;
}
// #628: macOS's "Show suggested and recent apps in Dock" can still show the app with its icon hidden. Each time the icon
// goes while that's on; once ever when it can't be read. '' for nothing to say.
async function dockNote() {
  const recents = await readShowRecents();
  if (recents === 'off' || (recents === 'unknown' && prefs.dockRecentsHinted)) return '';
  if (recents === 'unknown') savePrefs({ dockRecentsHinted: true });
  return recents === 'on'
    ? 'macOS\'s "Show suggested and recent apps in Dock" is on, so Ping Floyd can still appear in the Dock.'
    : 'If "Show suggested and recent apps in Dock" is on in macOS, Ping Floyd may still appear there.';
}
// System Settings > Desktop & Dock (the pane id of macOS 13+'s DesktopSettings.appex); else System Settings itself
function openDockSettings() {
  if (TEST_COPY) alerts.dockSettings = (alerts.dockSettings ?? 0) + 1;
  else shell.openExternal('x-apple.systempreferences:com.apple.Desktop-Settings.extension').catch(() => shell.openExternal('x-apple.systempreferences:').catch(() => {}));
}
async function dockDialog() {
  const message = await dockNote(); // the menu bar icon's menu has no page to show it on
  if (message && (await dialog.showMessageBox({ message, buttons: ['Open Dock settings', 'OK'], defaultId: 1, cancelId: 1 })).response === 0) openDockSettings();
}
// ---------- unread badge and attention (the page's alerts.js decides what counts): Windows' taskbar overlay (the page
// draws it), the Dock's badge, the tray icon and tooltip; a flash of the taskbar button or a Dock bounce. Test copies
// (--mute-audio) can read the last of both (alert-test).
// Windows: the Run key's value is named `name` (build/installer.nsh deletes it on uninstall), and Electron compares the
// args when asked whether it starts at login.
const LOGIN = { args: ['--hidden'], name: 'Ping Floyd' };
// shortcut: mac's wasOpenedAtLogin may stay false for macOS 13+'s SMAppService login items, so a mac may open visible at
// login; upgrade when Electron reports it there.
const startHidden = () => process.argv.includes('--hidden') || (process.platform === 'darwin' && app.getLoginItemSettings().wasOpenedAtLogin);
// dockSettings, menu, discord: what a test copy did instead (alert-test)
const alerts: { count: number; dot: boolean; flashes: number; dockSettings?: number; menu?: string[]; discord?: string } = { count: 0, dot: false, flashes: 0 };
function setBadge(b: any) {
  const count = Math.min(999, Math.max(0, Math.floor(Number(b?.count)) || 0)),
    dot = !count && !!b?.dot;
  Object.assign(alerts, { count, dot });
  const what = count ? `${count} unread (mentions and direct messages)` : dot ? 'unread messages' : '';
  if (process.platform === 'darwin') {
    const mark = count ? String(count) : dot ? '•' : '';
    app.dock?.setBadge(mark);
    tray?.setTitle(mark); // also with the Dock icon hidden
  } else if (process.platform === 'win32') {
    const ok = (count || dot) && typeof b.image === 'string' && b.image.length < 20000 && b.image.startsWith('data:image/png;base64,');
    win?.setOverlayIcon(ok ? nativeImage.createFromDataURL(b.image) : null, what);
  }
  if (!tray) return;
  if (trayIcons) tray.setImage(count || dot ? trayIcons.dot : trayIcons.plain);
  tray.setToolTip(what ? `Ping Floyd: ${what}` : 'Ping Floyd');
}
function attention() {
  alerts.flashes++;
  if (process.platform === 'darwin') app.dock?.bounce('informational');
  else win?.flashFrame(true); // stopped when the window gets focus (createWindow)
}
// ---------- right-click menu: spelling fixes in a text field, then Cut/Copy/Paste/Select all where they apply. Every
// window: the page's and its pop-outs (they have no preload). A page's own contextmenu handler (preventDefault) wins.
// Test copies (--mute-audio) don't open it (a native menu waits for a click): alert-test answers what it would show.
function textMenu(wc: Electron.WebContents, p: Electron.ContextMenuParams) {
  const f = p.editFlags,
    edit = p.isEditable;
  const items: Electron.MenuItemConstructorOptions[] = [
    ...p.dictionarySuggestions.slice(0, 5).map((s) => ({ label: s, click: () => wc.replaceMisspelling(s) })),
    ...(p.misspelledWord ? [{ label: 'Add to dictionary', click: () => wc.session.addWordToSpellCheckerDictionary(p.misspelledWord) }, { type: 'separator' as const }] : []),
    ...(edit ? [{ role: 'cut' as const, enabled: f.canCut }] : []),
    ...(edit || p.selectionText.trim() ? [{ role: 'copy' as const, enabled: f.canCopy }] : []),
    ...(edit
      ? [
          { role: 'paste' as const, enabled: f.canPaste },
          { role: 'selectAll' as const, enabled: f.canSelectAll }
        ]
      : [])
  ];
  if (TEST_COPY) alerts.menu = items.map((i) => i.role ?? i.label ?? '-');
  else if (items.length) Menu.buildFromTemplate(items).popup({ window: BrowserWindow.fromWebContents(wc) ?? undefined });
}
app.on('web-contents-created', (_e, wc) => wc.on('context-menu', (_e2, p) => textMenu(wc, p)));
app.on('before-quit', () => {
  quitting = true;
}); // tray Quit, Cmd+Q, quitAndInstall, mac's Restart to update
app.on('activate', showWindow); // mac: the Dock icon
// A second launch shows this one. Packaged only: dev runs `npm start` twice (and the e2e two copies) on purpose.
const second = app.isPackaged && !app.requestSingleInstanceLock();
if (second) app.quit();
// The Discord sign-in page's "Open Ping Floyd" (pingfloyd://discord?proof=NNNNNN, app-link.js): Windows starts a second
// copy with the link in its argv, a Mac sends open-url. Only a waiting sign-in in the page uses it (account.js), with its
// own flow id, as if the code were typed. Test copies never take the scheme from the installed app.
if (!TEST_COPY && process.defaultApp)
  app.setAsDefaultProtocolClient(SCHEME, process.execPath, [path.resolve(process.argv[1])]); // dev: electron .
else if (!TEST_COPY) app.setAsDefaultProtocolClient(SCHEME);
const appLink = (url: string) => {
  const proof = proofOf(url);
  if (!proof || !win) return; // a cold start has no sign-in waiting
  win.webContents.send('discord-proof', proof);
  showWindow();
};
app.on('second-instance', (_e, argv) => {
  showWindow();
  argv.forEach(appLink);
});
app.on('open-url', (e, url) => {
  e.preventDefault();
  appLink(url);
});
// Hidden in the tray (or minimized), timers (pings, watchdog, latency poll, file pacing) keep their pace. Not
// backgroundThrottling: false, which also keeps the page "visible" (chat would count as read, no unread badges).
app.commandLine.appendSwitch('disable-background-timer-throttling');
app.commandLine.appendSwitch('disable-renderer-backgrounding');

function createWindow() {
  win = new BrowserWindow({
    width: 1280,
    height: 800,
    minWidth: 900,
    minHeight: 600,
    backgroundColor: '#1e1f22',
    show: !startHidden(), // started with the computer: in the tray
    webPreferences: { preload: path.join(import.meta.dirname, '../out/desktop/preload.js') } // its own bundle (build/desktop.js)
  });
  win.setMenuBarVisibility(false);
  win.on('close', (e) => {
    if (quitting || prefs.closeQuits) return;
    e.preventDefault();
    // an update only installs on a real quit, and a tray app rarely gets one: out of voice, X restarts into it
    if (update.state === 'ready' && !trayMic.inVoice) return restartToUpdate();
    livePops().forEach((w) => {
      if (w.isVisible()) {
        w.hide();
        popsHidden.add(w);
      }
    }); // the mix and the song go on in the tray, as a call does
    win!.hide();
    if (process.platform === 'win32' && !prefs.hinted) {
      tray?.displayBalloon({ title: 'Ping Floyd is still running in the tray', content: 'Right-click its icon to quit.' });
      savePrefs({ hinted: true });
    }
  });
  // Windows shutdown, restart or logoff: no before-quit or will-quit, so will-quit's flush runs here. Not on
  // query-session-end: another app can still cancel the shutdown, and flush() ends the host's saves.
  win.on('session-end', () => {
    host?.flush();
    nativeStop();
  });
  win.on('focus', () => win!.flashFrame(false));
  win.on('closed', () => (closePops(), overlay.closeOverlay())); // a real quit: not child windows (they would minimize with this one), so they don't close by themselves
  win.webContents.ipc.on('focus-pop', (_e, name) => {
    // the page's w.focus() doesn't raise a window in Electron
    const w = Object.hasOwn(POPS, name) && pops[name];
    if (!w || w.isDestroyed()) return;
    if (w.isMinimized()) w.restore();
    w.focus();
  });
  win.webContents.ipc.on('zoom', (_e, z) => {
    if (z > 0 && z <= 5) livePops().forEach((w) => w.webContents.setZoomFactor(z));
  });
  win.webContents.on('did-start-loading', () => {
    // page reloads on disconnect
    closePops(); // its mixer and song windows belonged to the old page
    trayMic = {}; // the new page starts unmuted until it says otherwise
    trayMenu();
    setBadge({}); // and with nothing unread until it says otherwise
    loads++;
    [...captures.keys()].forEach(stopCapture);
    native.pcm.forEach((p) => p.close()); // the old page's worklets are gone
    native.pcm.clear(); // not left to each port's 'close'
    recsGone(); // and its takes being recorded: pending now
    if (native.open)
      nativeRun('editor', { show: false })
        .then(() => nativeRun('close'))
        .catch(() => {}); // the page reopens it if it rejoins voice
  });
  // Only our own page may load here: a remote page in this window would get window.pingFloyd (screens, app sound, host).
  // Not any file: either (a file dropped on the window would load, an .html one with window.pingFloyd).
  const page = pathToFileURL(PAGE).href;
  const ours = (url: string) => url.split(/[?#]/)[0] === page;
  win.webContents.on('will-navigate', (e, url) => {
    if (!ours(url)) e.preventDefault();
  });
  win.webContents.on('will-redirect', (e, url) => {
    if (!ours(url)) e.preventDefault();
  });
  // A link in chat (target=_blank) opens in the user's browser: http(s) only, so no file:, smb: or app protocols
  const external = ({ url }: { url: string }): Electron.WindowOpenHandlerResponse => {
    // never from a test copy (--mute-audio): the e2e's popup checks left dozens of tabs in the owner's browser
    if (/^https?:\/\//i.test(url) && !TEST_COPY) shell.openExternal(url).catch(() => {}); // e.g. no default browser
    return { action: 'deny' };
  };
  // The only windows the page may open (desktop, POPS): empty about:blanks the page fills with its own #mixer, #jam-dialog or a share's tile
  const shown = ({ x, y, width }: { x: number; y: number; width: number }) =>
    screen.getAllDisplays().some(({ workArea: a }) => x + width / 2 >= a.x && x + width / 2 < a.x + a.width && y >= a.y && y < a.y + a.height - 32);
  const last = (name: string) => {
    // its saved size and place (prefs.mixer, prefs.jam); a place no screen shows now: centred (Windows would keep it off-screen)
    const { x, y, width, height } = prefs[name.slice(3)] ?? POPS[name];
    return { width, height, ...(x != null && shown({ x, y, width }) && { x, y }) };
  };
  win.webContents.setWindowOpenHandler((d) =>
    d.url === 'about:blank' && Object.hasOwn(POPS, d.frameName)
      ? { action: 'allow', overrideBrowserWindowOptions: { backgroundColor: '#1e1f22', autoHideMenuBar: true, ...POPS[d.frameName], ...last(d.frameName), show: win!.isVisible() } }
      : external(d)
  );
  win.webContents.on('did-create-window', (child, { frameName }) => {
    pops[frameName] = child;
    if (!win!.isVisible()) popsHidden.add(child); // reopened by a reconnect while in the tray: it waits there too
    child.setMenuBarVisibility(false);
    // its size and place for next time (the page's outerWidth/screenX drifted a few px per open); its page's own close() emits no 'close'
    const save = () => savePrefs({ [frameName.slice(3)]: child.getNormalBounds() });
    child.on('resized', save).on('moved', save).on('close', save);
    child.webContents.on('will-navigate', (e) => e.preventDefault()); // it stays about:blank: never a page of its own
    child.webContents.on('will-redirect', (e) => e.preventDefault());
    child.webContents.setWindowOpenHandler(external); // REQUIRED: links there (the mixer's TONE3000, free effects) open in the browser
  });
  win.loadFile(PAGE, PORT !== 7777 ? { query: { pfPort: String(PORT) } } : undefined); // a shifted test copy: the page's PORT too
}

app.whenReady().then(() => {
  if (second) return; // quitting: the running copy shows its window
  try {
    clearDrags();
  } catch (e: any) {
    console.warn('jam-drag', e.message);
  } // regions made ready to drag last time
  if (process.platform === 'darwin') systemPreferences.askForMediaAccess('microphone');
  // The default menu's shortcuts fire even hidden: Ctrl/Cmd+R reload drops the call, its zoom isn't the app's (zoomKeys).
  // Mac keeps Edit (Cmd+C/V/Z in text fields; the page's own keydown goes first) and Cmd+W/Q/H/M, View has only Full Screen (Ctrl+Cmd+F).
  Menu.setApplicationMenu(
    process.platform === 'darwin'
      ? Menu.buildFromTemplate([{ role: 'appMenu' }, { role: 'fileMenu' }, { role: 'editMenu' }, { label: 'View', submenu: [{ role: 'togglefullscreen' }] }, { role: 'windowMenu' }])
      : null
  );

  // No permission handler: Electron grants all, which the MIDI pedal needs (shortcuts.js). Electron 45 names any Web MIDI
  // request 'midiSysex', so a handler can't refuse only SysEx: the page asks without it (sysexEnabled false), and only our
  // own page ever loads here.

  // getDisplayMedia() in the page lands here; grant the source the user picked in our own picker.
  session.defaultSession.setDisplayMediaRequestHandler((request, callback) => {
    if (!picked) return callback(null);
    // System audio loopback works on Windows and macOS 14.2+. Linux: CI's e2e-linux runs the desktop app here (video only).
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
      const next = startHost({ port: PORT, password, dataFile: path.join(app.getPath('userData'), 'chat.json'), host: TEST_COPY && !app.commandLine.hasSwitch('host-lan') ? '127.0.0.1' : undefined });
      try {
        await next.ready;
      } catch (e: any) {
        throw new Error(`Could not host on port ${PORT}: ${e.message}`);
      }
      host = next;
    }
    // Tailscale addresses are 100.64.0.0/10; list them first so the host knows what to give friends.
    const ips = (Object.values(os.networkInterfaces()) as os.NetworkInterfaceInfo[][])
      .flat()
      .filter((i) => i.family === 'IPv4' && !i.internal)
      .map((i) => i.address)
      .sort((a, b) => isTailscale(b) - isTailscale(a));
    return { ips };
  });

  // Asked when someone first turns their camera on, not at launch: most people never use it.
  ipcMain.handle('camera-access', () => process.platform !== 'darwin' || systemPreferences.askForMediaAccess('camera'));
  // checked on joining voice: with access off, Electron's getUserMedia still succeeds, with silence
  ipcMain.handle('mic-access', () => process.platform !== 'darwin' || systemPreferences.askForMediaAccess('microphone'));

  ipcMain.handle('list-apps', () => listApps());
  ipcMain.handle('daws', () => runningDaws()); // no arguments; answers only names from native-pick.js's DAWS
  ipcMain.handle('idle-time', () => powerMonitor.getSystemIdleTime()); // seconds without input anywhere: people.js's idle

  // name: an app from listApps, or null for every sound except Ping Floyd's own (screen share, no echo of friends)
  ipcMain.handle('start-app-audio', async (e, key, name) => {
    const load = loads;
    if (!LoopbackCapture || process.platform !== 'win32') throw new Error(appAudioMissing());
    let target = name && apps.find((a) => a.name === name);
    if (name && !(target && alive(target.pid))) target = (await listApps()).find((a) => a.name === name);
    if (loads !== load) throw new Error('The page reloaded.'); // during listApps
    if (name && !target) throw new Error(`${name} isn't open.`);
    const cap = new LoopbackCapture();
    const { port1, port2 } = new MessageChannelMain();
    const send = (chunk: ArrayBuffer) => port1.postMessage(new Uint8Array(chunk)); // a copy: a view would clone its whole backing buffer
    // both include child processes: Chrome plays sound from a child, and so does Ping Floyd itself
    try {
      name ? cap.start(target.pid, send) : cap.startSystemAudio(send, process.pid);
    } catch (err: any) {
      port1.close();
      const build = Number(os.release().split('.')[2]);
      throw new Error(build < 20348 ? "Capturing one app's sound needs Windows 11." : `Could not capture ${target?.label ?? 'sound'}: ${err.message}`);
    }
    stopCapture(key); // never two under one key: the older one could never be stopped
    captures.set(key, { cap, port: port1 });
    // the chunks go straight into the page's worklet (preload, rtc.pcmInto): a UI stall can't starve it
    e.sender.postMessage('pcm-port', key, [port2]);
  });

  ipcMain.handle('stop-app-audio', (_e, key) => stopCapture(key));

  nativeHost.ipc(); // native-available, native-pcm, native-call, fx-install
  jamFiles.setup({ native, strand: nativeHost.strand, NATIVE_TEST: nativeHost.NATIVE_TEST, win: () => win, pops }); // jam-file

  ipcMain.handle('update-state', () => update);
  ipcMain.handle('check-update', checkByHand);
  // Restart now (silent install, then relaunch), or open the new dmg (a mac copy that can't update itself). The URL is
  // ours, never the page's.
  ipcMain.handle('install-update', () => {
    if (update.url) return TEST_COPY ? undefined : shell.openExternal(update.url);
    if (update.state === 'ready') restartToUpdate();
  });

  ipcMain.on('tray-state', (_e, s) => {
    trayMic = { muted: !!s?.muted, deafened: !!s?.deafened, inVoice: !!s?.inVoice };
    trayMenu();
  });
  ipcMain.on('show-window', showWindow); // a chat notification clicked while in the tray
  // Sign in with Discord (account.js): Discord's authorize page in the browser, never in our window; nothing else (the page
  // is untrusted input here). Test copies only note it (alert-test's discord): they never open the browser.
  ipcMain.on('open-discord', (_e, url) => {
    if (typeof url !== 'string' || url.length > 2000 || !url.startsWith('https://discord.com/oauth2/authorize?')) return;
    if (TEST_COPY) alerts.discord = url;
    else shell.openExternal(url).catch(() => {});
  });
  // keys {mute, deafen, clip}: change them (each an accelerator or null), or undefined to only ask. fire: test copies only, what
  // pressing that registered hotkey does (the e2e can't send OS keys)
  ipcMain.handle('keys', (_e, keys, fire) => {
    if (keys !== undefined) {
      const next: Keys = {};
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
  // mac: { noMenuBar, noDock } (User settings > App) changes them, undefined only asks. dockNote: its note under the switch
  ipcMain.handle('menu-bar', async (_e, changes) => {
    const hid = process.platform === 'darwin' && !!changes && placeApp({ noMenuBar: !!changes.noMenuBar, noDock: !!changes.noDock });
    const note = hid ? await dockNote() : ''; // before prefs: a quick off-then-on mustn't answer with the stale state
    return { noMenuBar: !!prefs.noMenuBar, noDock: !!prefs.noDock, dockNote: prefs.noDock ? note : '' };
  });
  ipcMain.on('open-dock-settings', openDockSettings);
  ipcMain.on('badge', (_e, b) => setBadge(b));
  ipcMain.on('attention', attention);
  if (TEST_COPY) ipcMain.handle('alert-test', () => alerts); // tests only
  // --bench-log <file> (or =<file>): the page's milestones, each once, for scripts/bench.js and the rewrite's tools/bench
  // (bench-log.ts has the lines)
  const argAt = process.argv.indexOf('--bench-log'),
    benchLog = app.commandLine.getSwitchValue('bench-log') || (argAt > 0 ? (process.argv[argAt + 1] ?? '') : ''),
    benchSaid = new Set();
  if (benchLog)
    ipcMain.on('bench-log', (_e, event) => {
      const line = !benchSaid.has(event) && benchLine(event, Date.now());
      if (line) fs.appendFileSync(benchLog, line);
      benchSaid.add(event);
    });

  overlay.setupOverlay({
    page: path.join(import.meta.dirname, '../out/renderer/overlay.html'),
    preload: path.join(import.meta.dirname, '../out/desktop/overlay-preload.js'),
    mainWin: () => win,
    pressed,
    rekey: () => setHotkeys(keysNow())
  });
  createWindow();
  placeApp(); // the tray, and on mac the Dock icon as saved
  setHotkeys(keysNow());
  const check = () => checkForUpdates().catch((e) => console.warn('update check', e.message));
  check();
  setInterval(check, 30 * 60 * 1000); // an app left open finds a release within half an hour (a small file; releases come often)
});

// Updates come from the room server (server/worker.ts, /update). Windows downloads in the background, check
// the sha512, and install on quit or from the footer's Restart button. macOS (ad-hoc signed: Squirrel.Mac refuses it)
// does the same with mac-update.js; a copy that can't replace itself gets a link to the new dmg instead.
const UPDATES = 'https://ping.shittydev.com/update'; // = build.publish.url in package.json (shared.test.js checks): the packed package.json has no `build`
const FEED = /^http:\/\/127\.0\.0\.1:\d+\//.test(process.env.PF_UPDATE_FEED ?? '') ? process.env.PF_UPDATE_FEED! : UPDATES; // tests only: a local feed
const updatable = app.isPackaged || FEED !== UPDATES; // a test copy on a local feed checks unpackaged too (the e2e)
if (FEED !== UPDATES && process.platform !== 'darwin') {
  autoUpdater.setFeedURL({ provider: 'generic', url: FEED });
  autoUpdater.forceDevUpdateConfig = true;
}
const MAC_APP = path.resolve(process.execPath, '../../..'); // <name>.app/Contents/MacOS/<name>
const macWork = () => path.join(app.getPath('userData'), 'update');
const macFailed = () => path.join(app.getPath('userData'), 'pf-update.failed'); // the version whose swap rolled back
let macBusy = false,
  macRestart = false;
async function checkForUpdates() {
  if (!updatable || update.state === 'ready') return; // a check while one waits could flip it back to Downloading
  if (process.platform !== 'darwin') return autoUpdater.checkForUpdates();
  // net.fetch: the system proxy, like everything else (Node's fetch ignores it); it follows the redirects
  const res = await net.fetch(`${FEED}/latest-mac.yml`);
  const feed = res.ok && macUpdate.parseFeed(await res.text(), process.arch);
  if (!feed) throw new Error(res.ok ? "The update server doesn't list this Mac's download." : `The update server answered ${res.status}.`);
  if (!macUpdate.newer(feed.version, app.getVersion())) return void macUpdate.clean(macWork(), MAC_APP).catch(() => {}); // leftovers
  // a failed update stays a Download button until the next launch (no 130 MB retry every 30 min)
  if (macBusy || update.next === feed.version) return;
  const url = `${FEED}/${feed.url}`;
  let failed = '';
  try {
    failed = fs.readFileSync(macFailed(), 'utf8').trim();
  } catch {} // none
  // the swap of this version failed and rolled back: don't download and fail again on every quit
  const reason = failed === feed.version ? "It didn't install in the app last time." : macUpdate.whyNot(MAC_APP);
  if (reason) return setUpdate({ state: 'available', next: feed.version, url, reason });
  macBusy = true;
  setUpdate({ state: 'downloading', next: feed.version, percent: 0, url: undefined, reason: undefined });
  try {
    await macUpdate.prepare({ fetch: (u, o) => net.fetch(u, o), url, feed, work: macWork(), app: MAC_APP, progress: (percent) => setUpdate({ percent }) });
    setUpdate({ state: 'ready' });
  } catch (e: any) {
    console.warn('mac update', e.message);
    setUpdate({ state: 'available', url, reason: `It couldn't install in the app: ${e.message}` });
  } finally {
    macBusy = false;
  }
}

// What the footer shows: this version, and an update on its way ('downloading', then 'ready'), or on mac 'available'.
// Kept here so a page reload (reconnect) shows it again.
let update: { current: string; dev: boolean; state?: string; next?: string; percent?: number; url?: string; reason?: string } = { current: app.getVersion(), dev: !app.isPackaged }; // dev: no What's new pill (app.js noteVersion)
function setUpdate(changes: Partial<typeof update>) {
  update = { ...update, ...changes };
  BrowserWindow.getAllWindows().forEach((w) => w.webContents.send('update', update));
  trayMenu(); // Restart to update
}
// Check for updates by hand (the page's button, the tray): 'checking', then what checkForUpdates finds (downloading, ready,
// available), else 'latest' for 4 s or 'failed' with a short reason for 10 s, then back to what was there before.
let before: Partial<typeof update> = {};
const TRAY_CHECK: Record<string, string> = { checking: 'Checking for updates…', latest: "You're up to date", downloading: 'Downloading the update…' };
async function checkByHand() {
  if (update.state === 'checking' || update.state === 'downloading' || update.state === 'ready') return;
  if (update.state !== 'latest' && update.state !== 'failed') before = { state: update.state, reason: update.reason }; // not a check's own outcome
  setUpdate({ state: 'checking' });
  if (!updatable) return checked('failed', "This is a dev build: it can't update itself.");
  try {
    await checkForUpdates();
    checked('latest'); // mac; on Windows electron-updater's events came first
  } catch (e) {
    checked('failed', short(e));
  }
}
function checked(state: 'latest' | 'failed', reason?: string) {
  if (update.state !== 'checking') return; // it found one, or it's settled
  if (state === 'latest' && before.state === 'available') return setUpdate(before); // the same version's Download button (mac)
  setUpdate({ state, reason });
  const back = before.state === 'available' ? before : { state: undefined, reason: undefined };
  setTimeout(() => update.state === state && setUpdate(back), state === 'latest' ? 4000 : 10000);
}
// electron-updater's message can carry a whole HTTP response: its first line, cut short
const short = (e: unknown) =>
  String((e as Error)?.message ?? e)
    .split('\n')[0]
    .slice(0, 120);
// Restart to update (footer button, tray, or X out of voice): silent install, then relaunch
function restartToUpdate() {
  if (process.platform !== 'darwin') return autoUpdater.quitAndInstall(true, true);
  macRestart = true; // will-quit starts the swap
  app.quit();
}
autoUpdater.on('update-available', (info) => setUpdate({ state: 'downloading', next: info.version, percent: 0 }));
autoUpdater.on('download-progress', (p) => setUpdate({ percent: Math.floor(p.percent) }));
autoUpdater.on('update-downloaded', (info) => setUpdate({ state: 'ready', next: info.version }));
autoUpdater.on('update-not-available', () => checked('latest'));
autoUpdater.on('error', (e) => {
  if (update.state === 'downloading') setUpdate({ state: undefined }); // retried at the next check
  checked('failed', short(e));
});

function stopCapture(key: unknown) {
  const c = captures.get(key);
  try {
    c?.cap.stop();
  } catch (e: any) {
    console.warn('stop capture', e);
  }
  c?.port.close();
  captures.delete(key);
}

const appAudioMissing = () =>
  process.platform === 'win32' ? "App sound isn't available in this build (the loopback-capture package is missing)." : "Picking an app's sound works on Windows only for now.";
const alive = (pid: number) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};
let apps: { pid: number; name: string; label: string }[] = []; // last listApps result: mix rebuilds reuse it instead of running PowerShell (~1 s) per app

// The windowed processes (Windows), in a child process: UTF-8 (else a non-ASCII name comes back in the console's code page),
// and never longer than 10 s (a hung PowerShell would keep the mixer waiting)
const windowed = (select: string, cb: (err: Error | null, out: string) => void) =>
  execFile(
    'powershell.exe',
    ['-NoProfile', '-Command', `[Console]::OutputEncoding=[Text.Encoding]::UTF8;Get-Process | Where-Object MainWindowTitle | ${select}`],
    { windowsHide: true, timeout: 10000, maxBuffer: 8 << 20 },
    cb
  );
// Apps with an open window: their sound can be picked in the mixer. name = process name (stable across restarts).
function listApps() {
  if (process.platform !== 'win32' || !LoopbackCapture) return Promise.reject(new Error(appAudioMissing()));
  return new Promise<typeof apps>((resolve, reject) =>
    windowed('Select-Object Id, ProcessName, Description | ConvertTo-Json -Compress', (err, out) => {
      if (err) return reject(err);
      try {
        // a throw in this callback would be uncaught in main
        const seen = new Set();
        apps = ([] as any[]) // PowerShell's JSON
          .concat(JSON.parse(out || '[]'))
          .filter((p) => p?.Id !== process.pid && !seen.has(p.ProcessName) && seen.add(p.ProcessName))
          .map((p) => ({ pid: p.Id, name: String(p.ProcessName), label: String(p.Description || p.ProcessName) }))
          .sort((a, b) => a.label.localeCompare(b.label));
        resolve(apps);
      } catch {
        reject(new Error("Couldn't list the apps."));
      }
    })
  );
}

// The DAWs running now (the mixer's DAW help asks when it opens): the windowed processes on Windows (as listApps), every
// process's executable on a Mac, in a child process; one ask at a time. Only the fixed list's names leave here,
// never the process list. Nothing found or a failure: [] (the help shows its general steps).
let dawsAsk: Promise<string[]> | null = null;
function runningDaws() {
  const done = (resolve: (daws: string[]) => void) => (err: Error | null, out: string) => resolve(err ? [] : dawsIn(String(out).split(/\r?\n/)));
  return (dawsAsk ??= new Promise<string[]>((resolve) =>
    process.platform === 'win32' ? windowed('Select-Object -ExpandProperty ProcessName', done(resolve)) : execFile('ps', ['-axo', 'comm='], { timeout: 10000, maxBuffer: 8 << 20 }, done(resolve))
  ).finally(() => {
    dawsAsk = null;
  }));
}

const isTailscale = (ip: string) => {
  const [a, b] = ip.split('.').map(Number);
  return a === 100 && b >= 64 && b <= 127;
};

app.on('window-all-closed', () => app.quit());
app.on('will-quit', () => {
  globalShortcut.unregisterAll();
  nativeStop(); // pf-host quits when its stdin closes
  host?.flush(); // a hosted room's chat not written yet (its saves are async)
  if (!second)
    try {
      clearDrags();
    } catch {} // regions made ready to drag, never dragged
  // macOS: the staged update replaces this app once we've exited (relaunched with our arguments after Restart to update)
  if (process.platform === 'darwin' && update.state === 'ready') {
    try {
      macUpdate.install(MAC_APP, macRestart ? process.argv.slice(1).filter((a) => !a.startsWith('-psn_')) : null, path.join(app.getPath('userData'), 'pf-update.log'), update.next!, macFailed()); // ready: next is set
    } catch (e: any) {
      console.warn('mac update', e.message);
    }
  }
});
