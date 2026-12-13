// Cost of feeding the processed guitar from a helper process to the page: an Electron utilityProcess posts
// 128-frame mono float blocks (512 bytes) (as an audio callback would, 375/s) straight to a renderer over a MessagePort
// (MessageChannelMain: main only hands out the ports). Prints one-way delay and gaps as the page sees them.
//   npx electron native-monitor/ipc-bench.js [seconds=10]      (no sound: nothing here plays audio)
const { app, BrowserWindow, MessageChannelMain, utilityProcess } = require('electron');
const SECS = +(process.argv.at(-1)) || 10;

if (process.parentPort) { // the helper
  process.parentPort.once('message', ({ ports: [port] }) => {
    const start = performance.timeOrigin + performance.now();
    let sent = 0;
    const block = new Float64Array(64); // 512 bytes, the size of 128 float32 frames; [0] carries the send time
    const timer = setInterval(() => { // send every block that is due (timers tick ~1 ms; a driver callback would be exact)
      const now = performance.timeOrigin + performance.now();
      while (sent < ((now - start) * 48) / 128) {
        block[0] = now;
        port.postMessage(block.buffer.slice(0)); sent++;
      }
      if (now - start > SECS * 1000) { clearInterval(timer); port.postMessage('done'); }
    }, 1);
  });
} else {
  app.commandLine.appendSwitch('mute-audio');
  app.whenReady().then(() => {
    const win = new BrowserWindow({ show: false, webPreferences: { nodeIntegration: true, contextIsolation: false } });
    win.loadURL('data:text/html,<script>' + encodeURIComponent(`
      require('electron').ipcRenderer.on('port', (e) => {
        const d = [], gaps = []; let last = 0;
        e.ports[0].onmessage = ({ data }) => {
          const now = performance.timeOrigin + performance.now();
          if (data === 'done') {
            const q = (a, p) => a.sort((x, y) => x - y)[Math.floor(a.length * p)].toFixed(2);
            require('electron').ipcRenderer.send('result', { blocks: d.length, delayMs: { p50: q(d, .5), p99: q(d, .99), max: q(d, .9999) }, gapMs: { p50: q(gaps, .5), p99: q(gaps, .99), max: q(gaps, .9999) } });
            return;
          }
          d.push(now - new Float64Array(data)[0]);
          if (last) gaps.push(now - last); last = now;
        };
      });`) + '</script>');
    win.webContents.once('did-finish-load', () => {
      const { port1, port2 } = new MessageChannelMain();
      const child = utilityProcess.fork(__filename, [String(SECS)], { serviceName: 'pf-ipc-bench' });
      child.postMessage(null, [port1]);
      win.webContents.postMessage('port', null, [port2]);
      require('electron').ipcMain.once('result', (_e, r) => { console.log(JSON.stringify(r)); child.kill(); app.quit(); });
    });
  });
}
