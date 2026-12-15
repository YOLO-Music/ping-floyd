// Release build's pf-host check: it starts, says `ready`, opens its null device and sends a `stats` event. No timing
// bounds (those stay in native/pf-host.test.js, run by CI and native-mac.yml): a slow runner only waits longer.
const { spawn } = require('child_process');
const path = require('path');
const EXE = path.join(__dirname, '../native/engine/build/out/pf-host_artefacts/Release', process.platform === 'win32' ? 'pf-host.exe' : 'pf-host');
const p = spawn(EXE, ['--test'], { stdio: ['pipe', 'ignore', 'ignore', 'pipe'] }); // fd 3: replies and events
const die = (msg) => {
  console.error(`pf-host smoke: ${msg}`);
  p.kill();
  process.exit(1);
};
setTimeout(() => die('no ready + stats within 60 s'), 60000);
let buf = '';
p.on('error', (e) => die(e.message));
p.stdio[3].on('data', (d) => {
  buf += d;
  for (let i; (i = buf.indexOf('\n')) >= 0; buf = buf.slice(i + 1)) {
    let m;
    try {
      m = JSON.parse(buf.slice(0, i));
    } catch {
      continue;
    }
    if (m.event === 'ready') p.stdin.write('{"id":1,"cmd":"open","type":"null","buffer":64}\n');
    else if (m.id === 1 && !m.ok) die(`open failed: ${m.error}`);
    else if (m.event === 'stats' && m.open) {
      console.log('pf-host smoke ok: ready, stats');
      p.kill();
      process.exit(0);
    }
  }
});
