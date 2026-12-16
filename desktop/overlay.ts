// The in-game overlay (#710): a small window over games that shows who's in the call and who's talking, like Discord's.
// It's on top of everything (macOS: a panel, so full-screen apps' Spaces too), takes no clicks and never the focus,
// until its hotkey (keys' `overlay`, registered only while it shows) makes it interactive for Mute and Deafen; the next
// press, Escape or a click elsewhere gives the clicks back to the game. The page feeds it (renderer/overlay-feed.ts) over
// IPC; it shows only while that feed says on (the setting on and in voice). Its page (renderer/overlay.html) is ours
// only: no navigation, no popups, and its preload can only listen and press.
// shortcut: windowed and borderless games only: nothing draws over an exclusive full-screen DirectX/Vulkan game without
// injecting into it (#710's option 2); upgrade if friends' games need it.
import electron from 'electron';
import type { Rectangle } from 'electron';
const { BrowserWindow, ipcMain, screen } = electron; // electron's own module is CommonJS: no named imports (the tests load this file unbundled)

const CORNERS = ['top-left', 'top-right', 'bottom-left', 'bottom-right'];
const SIZE = { width: 240, height: 360 }; // room for about eight people; the rest of it is see-through and takes no clicks
const MARGIN = 16;

// Where the overlay goes in a display's work area: a corner, top-left for anything else (pure: test/overlay.test.js)
function placeOverlay(corner: unknown, area: Rectangle, size = SIZE, margin = MARGIN): Rectangle {
  const c = typeof corner === 'string' && CORNERS.includes(corner) ? corner : 'top-left';
  return {
    x: c.endsWith('left') ? area.x + margin : area.x + area.width - size.width - margin,
    y: c.startsWith('top') ? area.y + margin : area.y + area.height - size.height - margin,
    ...size
  };
}

// What the page sends: off, or the call as the overlay draws it (renderer/overlay-feed.ts)
type Feed = { on: boolean; corner?: string; [k: string]: unknown };
let win: electron.BrowserWindow | null = null;
let feed: Feed = { on: false };
let live = false; // interactive: takes clicks and the focus
let rekey = () => {}; // setupOverlay's

const shown = () => !!win;
const send = () => win?.webContents.send('overlay', { ...feed, live });

function setLive(on: boolean) {
  if (!win || live === on) return;
  live = on;
  win.setIgnoreMouseEvents(!on);
  win.setFocusable(on);
  if (on) win.focus();
  send();
}

// page: renderer/overlay.html as built; preload: its bundle; mainWin: the app window (the only feed); pressed: what
// main's Mute or Deafen hotkey does; rekey: registers the hotkeys again (the overlay's only while it shows)
function setupOverlay({
  page,
  preload,
  mainWin,
  pressed,
  rekey: rekeyHotkeys
}: {
  page: string;
  preload: string;
  mainWin: () => electron.BrowserWindow | null;
  pressed: (action: string) => void;
  rekey: () => void;
}) {
  rekey = rekeyHotkeys;
  ipcMain.on('overlay', (e, s: Feed) => {
    if (e.sender !== mainWin()?.webContents) return; // only the app page feeds it
    const was = feed.corner;
    feed = s && typeof s === 'object' ? s : { on: false };
    if (!feed.on) return closeOverlay();
    if (!win) open(page, preload);
    else if (feed.corner !== was) win.setBounds(placeOverlay(feed.corner, screen.getPrimaryDisplay().workArea));
    send();
  });
  ipcMain.on('overlay-press', (e, what: unknown) => {
    if (e.sender !== win?.webContents) return;
    if (what === 'mute' || what === 'deafen') pressed(what);
    else if (what === 'done') setLive(false);
  });
}

function open(page: string, preload: string) {
  const w = (win = new BrowserWindow({
    ...placeOverlay(feed.corner, screen.getPrimaryDisplay().workArea), // shortcut: the main display, where games usually run; follow the main window's display if friends ask
    type: process.platform === 'darwin' ? 'panel' : undefined, // macOS: an NSPanel floats over other apps' full-screen Spaces
    frame: false,
    transparent: true,
    hasShadow: false,
    resizable: false,
    movable: false,
    minimizable: false,
    maximizable: false,
    fullscreenable: false,
    focusable: false,
    skipTaskbar: true,
    show: false,
    title: 'Ping Floyd overlay',
    webPreferences: { preload }
  }));
  w.setAlwaysOnTop(true, 'screen-saver'); // above full-screen windows (Windows: borderless games)
  w.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true }); // macOS: every Space; skip: no Dock flicker
  w.setIgnoreMouseEvents(true);
  w.webContents.on('will-navigate', (e) => e.preventDefault());
  w.webContents.on('will-redirect', (e) => e.preventDefault());
  w.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  w.webContents.on('did-finish-load', send);
  w.on('blur', () => win === w && setLive(false)); // clicked back into the game
  w.once('ready-to-show', () => w.showInactive()); // never takes the focus from the game
  w.on('closed', () => win === w && closeOverlay()); // closed some other way than closeOverlay (the OS)
  w.loadFile(page).catch(() => {}); // closed while loading
  rekey();
}

const toggleOverlay = () => setLive(!live);
// Off, or the app window closed for good (nothing may keep the app from quitting). Forgotten at once, not at 'closed': an
// on right after an off opens a new window instead of feeding the closing one
function closeOverlay() {
  const w = win;
  if (!w) return;
  win = null;
  live = false;
  w.close();
  rekey();
}

export { setupOverlay, placeOverlay, toggleOverlay, closeOverlay, shown, CORNERS };
