import electron from 'electron';
const { contextBridge, ipcRenderer, webFrame } = electron;

// invoke, minus Electron's "Error invoking remote method ..." prefix so messages read well in the UI
// The page's values pass through as they are: main checks them (the IPC trust boundary)
type Cb = (v: any) => void;
const call = (channel: string, ...args: unknown[]) =>
  ipcRenderer.invoke(channel, ...args).catch((e) => {
    throw new Error(e.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, ''));
  });

// Main's PCM ports (Add app's capture, pf-host's call bus) go on to the page, which moves each into its worklet
// (rtc.pcmInto): contextBridge can't carry a MessagePort
ipcRenderer.on('pcm-port', (e, key) => window.postMessage({ pcmPort: key }, '*', e.ports));

contextBridge.exposeInMainWorld('pingFloyd', {
  listSources: () => call('list-sources'),
  pickSource: (src: unknown) => call('pick-source', src),
  startHost: (password: unknown) => call('start-host', password),
  setZoom: (factor: number) => {
    webFrame.setZoomFactor(factor);
    ipcRenderer.send('zoom', factor);
  }, // main zooms the mixer's window too
  cameraAccess: () => call('camera-access'), // macOS camera prompt (once); true elsewhere
  micAccess: () => call('mic-access'), // macOS: false when the app's mic access is off; true elsewhere
  listApps: () => call('list-apps'),
  daws: () => call('daws'), // the DAWs running now, by name (main.js runningDaws)
  idleTime: () => ipcRenderer.invoke('idle-time'), // seconds since the last keyboard or mouse input anywhere
  // cb({ current, state: undefined | 'checking' | 'latest' | 'failed' | 'downloading' | 'ready' | 'available' (mac), next, percent, reason }) now and on every change
  onUpdate: (cb: Cb) => {
    ipcRenderer.on('update', (_e, u) => cb(u));
    call('update-state').then(cb);
  },
  installUpdate: () => call('install-update'),
  checkUpdate: () => call('check-update'), // a check by hand: its outcome comes through onUpdate (checking, then latest, failed or an update)
  // The tray menu (main.js): cb('mute' | 'deafen') on its clicks; trayState tells it what Mute and Deafen show
  onTray: (cb: Cb) => ipcRenderer.on('tray', (_e, what) => cb(what)),
  trayState: (s: unknown) => ipcRenderer.send('tray-state', s),
  overlay: (s: unknown) => ipcRenderer.send('overlay', s), // the in-game overlay's feed (overlay-feed.ts, desktop/overlay.ts): { on: false } or the call as it draws it
  // Global hotkeys (main.js): keys({mute, deafen}) sets them (accelerators or null), keys() only asks; resolves to
  // { keys, status: {action: '' | why not} }. They arrive as onTray's 'mute'/'deafen'. fire: test copies only.
  keys: (keys: unknown, fire: unknown) => call('keys', keys, fire),
  openDiscord: (url: unknown) => ipcRenderer.send('open-discord', url), // Sign in with Discord in the browser (main.js takes only Discord's authorize page)
  onDiscordProof: (cb: Cb) => ipcRenderer.on('discord-proof', (_e, proof) => cb(proof)), // the sign-in page's pingfloyd:// link (6 digits, checked in main.js)
  menuBar: (changes: unknown) => call('menu-bar', changes), // mac: { noMenuBar, noDock } (main.js placeApp); none only asks. Resolves with dockNote too
  openDockSettings: () => ipcRenderer.send('open-dock-settings'), // mac: System Settings > Desktop & Dock
  benchLog: (event: string) => ipcRenderer.send('bench-log', event), // 'interactive' | 'joined' | 'in-call': main writes each once, only with --bench-log
  showWindow: () => ipcRenderer.send('show-window'), // out of the tray (window.focus() can't show a hidden window)
  // Unread: badge({count, dot, image}) for the taskbar overlay (image: a PNG data: URL), Dock and tray; attention() flashes
  // the taskbar button / bounces the Dock. alertTest() answers only in test copies (--mute-audio): the last of both.
  badge: (b: unknown) => ipcRenderer.send('badge', b),
  attention: () => ipcRenderer.send('attention'),
  alertTest: () => call('alert-test'),
  focusPop: (name: unknown) => ipcRenderer.send('focus-pop', name), // the mixer's or the song's own window ('pf-mixer', 'pf-jam') to the front (app.js popOut)
  // The native guitar engine (native-host.ts, pf-host): call(cmd, args) -> its reply; onEvent(cb) for stats, editor, state,
  // restarts and errors; pcm(key, bus) has main post a MessagePort for a call bus (float32 stereo 48 kHz; bus 0 the guitar
  // track's, 1 the voice's) as { pcmPort: key }.
  native: {
    available: () => call('native-available'),
    call: (cmd: unknown, args: unknown) => call('native-call', cmd, args),
    // Install free effects (main's pinned list) into the per-user VST3 folder: progress(text) as it goes; resolves to
    // { installed, skipped, failed }
    installFx: (progress: Cb) => {
      const listener = (_e: unknown, text: string) => progress(text);
      ipcRenderer.on('fx-progress', listener);
      return call('fx-install').finally(() => ipcRenderer.removeListener('fx-progress', listener));
    },
    onEvent: (cb: Cb) => ipcRenderer.on('native-event', (_e, ev) => cb(ev)),
    pcm: (key: unknown, bus: unknown) => call('native-pcm', key, bus)
  },
  // The jam room's files on disk (jam-files.js jamFiles: has, get, put, take, keep, drop, export…), by blob or take id, never a
  // path. pf-host's jam commands go through native.call('jam.<cmd>'). progress(0..1): an MP3 export's encoding.
  jamFile: (cmd: unknown, args: unknown, progress?: Cb) => {
    if (!progress) return call('jam-file', cmd, args);
    const listener = (_e: unknown, p: number) => progress(p);
    ipcRenderer.on('jam-progress', listener);
    return call('jam-file', cmd, args).finally(() => ipcRenderer.removeListener('jam-progress', listener));
  },
  // Its 16-bit stereo 48 kHz PCM comes on a MessagePort posted as { pcmPort: key }; resolves to a function that stops it
  startAppAudio: async (key: unknown, name: unknown) => {
    await call('start-app-audio', key, name);
    return () => call('stop-app-audio', key);
  }
});
