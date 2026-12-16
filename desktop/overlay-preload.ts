// The overlay window's preload (desktop/overlay.ts): it can only hear the call's state and press Mute, Deafen or Done.
// Not the app's preload: the overlay gets nothing else of window.pingFloyd.
import { contextBridge, ipcRenderer } from 'electron';

contextBridge.exposeInMainWorld('pfOverlay', {
  onState: (cb: (s: unknown) => void) => ipcRenderer.on('overlay', (_e, s) => cb(s)),
  press: (what: 'mute' | 'deafen' | 'done') => ipcRenderer.send('overlay-press', what)
});
