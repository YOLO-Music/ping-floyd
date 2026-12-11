const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('pingFloyd', {
  listSources: () => ipcRenderer.invoke('list-sources'),
  pickSource: (src) => ipcRenderer.invoke('pick-source', src),
  startHost: (password) => ipcRenderer.invoke('start-host', password),
});
