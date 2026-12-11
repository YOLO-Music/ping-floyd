const { contextBridge, ipcRenderer, webFrame } = require('electron');

contextBridge.exposeInMainWorld('pingFloyd', {
  listSources: () => ipcRenderer.invoke('list-sources'),
  pickSource: (src) => ipcRenderer.invoke('pick-source', src),
  startHost: (password) => ipcRenderer.invoke('start-host', password),
  setZoom: (factor) => webFrame.setZoomFactor(factor),
});
