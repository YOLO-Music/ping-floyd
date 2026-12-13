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
  // TONE3000's sign-in window (main.js): { code, state, tone_id } | { canceled } | { error }
  tone3000SignIn: (authorizeUrl) => ipcRenderer.invoke('tone3000-sign-in', authorizeUrl),
  tone3000SignOut: () => ipcRenderer.invoke('tone3000-sign-out'), // forgets TONE3000's own sign-in cookie
  tone3000Download: (url, token) => call('tone3000-download', url, token), // a model file: { ok, status, text }
  // The native guitar engine (main.js, pf-host): call(cmd, args) -> its reply; onEvent(cb) for stats, editor, state,
  // restarts and errors; onPcm(cb) gets the processed stereo (16-bit 48 kHz) and returns a function that stops it.
  native: {
    available: () => ipcRenderer.invoke('native-available'),
    call: (cmd, args) => call('native-call', cmd, args),
    onEvent: (cb) => ipcRenderer.on('native-event', (_e, ev) => cb(ev)),
    onPcm: (cb) => {
      const listener = (_e, chunk) => cb(chunk);
      ipcRenderer.on('native-pcm', listener);
      return () => ipcRenderer.removeListener('native-pcm', listener);
    },
  },
  // onChunk gets 16-bit stereo 48 kHz PCM; resolves to a function that stops the capture
  startAppAudio: async (key, name, onChunk) => {
    const listener = (_e, k, chunk) => { if (k === key) onChunk(chunk); };
    ipcRenderer.on('app-audio', listener);
    const stop = () => { ipcRenderer.removeListener('app-audio', listener); return ipcRenderer.invoke('stop-app-audio', key); };
    try { await call('start-app-audio', key, name); } catch (e) { stop(); throw e; }
    return stop;
  },
});
