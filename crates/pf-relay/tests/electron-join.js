// Today's Electron app (two MUTED test copies) joins a pf-relay room and chats both ways.
// Run: cargo build -p pf-relay && npx vite build && node crates/pf-relay/tests/electron-join.js   (needs `npm ci` at the repo root)
// The relay binds 127.0.0.1 (no Windows Firewall prompt); both copies are launched with --mute-audio.
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const root = path.join(__dirname, '..', '..', '..');
const electron = require(path.join(root, 'node_modules', 'electron'));
const { sleep, until, connect } = require(path.join(root, 'scripts', 'e2e-lib'));

const OFFSET = Number(process.env.PF_PORT_OFFSET || 3900); // a test copy hosts and joins on 7777 + this
const PORT = 7777 + OFFSET;
const bin = process.env.PF_RELAY_BIN || path.join(root, 'target', 'debug', `pf-relay${process.platform === 'win32' ? '.exe' : ''}`);

function launch(debugPort) {
  require(path.join(root, 'build', 'desktop')).once();
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-relay-electron-'));
  const proc = spawn(electron, [root, `--remote-debugging-port=${debugPort}`, `--user-data-dir=${dir}`, '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--mute-audio'], {
    stdio: 'ignore',
    env: { ...process.env, PF_PORT_OFFSET: String(OFFSET) }
  });
  proc.dir = dir;
  return proc;
}
async function page(port) {
  for (let i = 0; i < 60; i++) {
    try {
      const t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === 'page' && x.url.startsWith('file:') && !x.url.endsWith('overlay.html'));
      if (t?.webSocketDebuggerUrl) return (await connect(t.webSocketDebuggerUrl.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${port}`), true)).evaluate;
    } catch {}
    await sleep(500);
  }
  throw new Error('no page');
}

(async () => {
  const data = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'pf-relay-data-')), 'chat.json');
  const relay = spawn(bin, ['--port', String(PORT), '--host', '127.0.0.1', '--password', 'pw', '--data', data], { stdio: ['pipe', 'pipe', 'inherit'] });
  await new Promise((res, rej) => (relay.once('error', rej), relay.stdout.on('data', (d) => /listening/.test(String(d)) && res())));
  const procs = [launch(9601 + OFFSET), launch(9602 + OFFSET)];
  let ok = false;
  try {
    const [A, B] = [await page(9601 + OFFSET), await page(9602 + OFFSET)];
    for (const X of [A, B]) {
      await until(() => X(`return document.readyState === 'complete' && !!$('connect-form')`), 10000);
      await until(() => X(`localStorage.signinHinted = '1'; return true`).catch(() => false), 10000);
    }
    await A(`$('name').value = 'alice'; $('password').value = 'pw'; $('address').value = '127.0.0.1'; $('connect-form').requestSubmit();`);
    await until(() => A('return !!state.joined'), 8000);
    await B(`$('name').value = 'bob'; $('password').value = 'pw'; $('address').value = '127.0.0.1'; $('connect-form').requestSubmit();`);
    const members = await until(async () => (await B(`return state.members.map((m) => m.name).join()`)) === 'alice,bob' && 'alice,bob', 8000);
    const heard = async (X, text) => until(() => X(`return [...document.querySelectorAll('#messages li p')].some((m) => m.textContent === ${JSON.stringify(text)})`), 8000);
    await A(`$('chat-input').value = 'hello from alice'; $('chat-form').requestSubmit();`);
    const b = await heard(B, 'hello from alice');
    await B(`$('chat-input').value = 'hello from bob'; $('chat-form').requestSubmit();`);
    const a = await heard(A, 'hello from bob');
    ok = members === 'alice,bob' && b && a;
    process.stdout.write(`${ok ? 'PASS' : 'FAIL'} electron (muted) joins pf-relay and chats both ways: roster=${members} b-heard-alice=${!!b} a-heard-bob=${!!a}\n`);
  } finally {
    for (const p of procs) {
      p.kill();
      await new Promise((r) => (p.exitCode !== null ? r() : p.once('exit', r)));
      fs.rmSync(p.dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    }
    relay.stdin.end();
  }
  process.exit(ok ? 0 : 1);
})().catch((e) => {
  process.stdout.write(`FAIL ${e.stack}\n`);
  process.exit(1);
});
