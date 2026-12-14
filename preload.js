const { contextBridge, ipcRenderer, webFrame } = require('electron');

// invoke, minus Electron's "Error invoking remote method ..." prefix so messages read well in the UI
const call = (channel, ...args) => ipcRenderer.invoke(channel, ...args)
  .catch((e) => { throw new Error(e.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, '')); });

contextBridge.exposeInMainWorld('pingFloyd', {
  listSources: () => ipcRenderer.invoke('list-sources'),
  pickSource: (src) => ipcRenderer.invoke('pick-source', src),
  startHost: (password) => call('start-host', password),
  setZoom: (factor) => webFrame.setZoomFactor(factor),
  cameraAccess: () => ipcRenderer.invoke('camera-access'), // macOS camera prompt (once); true elsewhere
  micAccess: () => ipcRenderer.invoke('mic-access'), // macOS: false when the app's mic access is off; true elsewhere
  listApps: () => call('list-apps'),
  // cb({ current, state: undefined | 'downloading' | 'ready' | 'available' (mac), next, percent }) now and on every change
  onUpdate: (cb) => { ipcRenderer.on('update', (_e, u) => cb(u)); ipcRenderer.invoke('update-state').then(cb); },
  installUpdate: () => ipcRenderer.invoke('install-update'),
  // The tray menu (main.js): cb('mute' | 'deafen') on its clicks; trayState tells it what Mute and Deafen show
  onTray: (cb) => ipcRenderer.on('tray', (_e, what) => cb(what)),
  trayState: (s) => ipcRenderer.send('tray-state', s),
  showWindow: () => ipcRenderer.send('show-window'), // out of the tray (window.focus() can't show a hidden window)
  // The native guitar engine (main.js, pf-host): call(cmd, args) -> its reply; onEvent(cb) for stats, editor, state,
  // restarts and errors; onPcm(cb) gets the call bus (float32 stereo 48 kHz) and returns a function that stops it.
  native: {
    available: () => ipcRenderer.invoke('native-available'),
    call: (cmd, args) => call('native-call', cmd, args),
    // Install free effects (main's pinned list) into the per-user VST3 folder: progress(text) as it goes; resolves to
    // { installed, skipped, failed }
    installFx: (progress) => {
      const listener = (_e, text) => progress(text);
      ipcRenderer.on('fx-progress', listener);
      return call('fx-install').finally(() => ipcRenderer.removeListener('fx-progress', listener));
    },
    onEvent: (cb) => ipcRenderer.on('native-event', (_e, ev) => cb(ev)),
    onPcm: (cb) => {
      const listener = (_e, chunk) => cb(chunk);
      ipcRenderer.on('native-pcm', listener);
      return () => ipcRenderer.removeListener('native-pcm', listener);
    },
  },
  // The jam room's files on disk (main.js jamFiles: has, get, put, take, keep, drop), by blob or take id, never a path.
  // pf-host's jam commands go through native.call('jam.<cmd>').
  jamFile: (cmd, args) => call('jam-file', cmd, args),
  // onChunk gets 16-bit stereo 48 kHz PCM; resolves to a function that stops the capture
  startAppAudio: async (key, name, onChunk) => {
    const listener = (_e, k, chunk) => { if (k === key) onChunk(chunk); };
    ipcRenderer.on('app-audio', listener);
    const stop = () => { ipcRenderer.removeListener('app-audio', listener); return ipcRenderer.invoke('stop-app-audio', key); };
    try { await call('start-app-audio', key, name); } catch (e) { stop(); throw e; }
    return stop;
  },
});
