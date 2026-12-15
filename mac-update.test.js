// mac-update.js against a local fake feed (the dmg staging and the swap's success path run in native-mac.yml)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const crypto = require('crypto');
const { execFileSync, spawnSync } = require('child_process');
const mac = require('./mac-update');
const { download } = require('./download'); // mac-update.js's and fx-install.js's

// v0.2.34's latest-mac.yml, as released
const YML = `version: 0.2.34
files:
  - url: PingFloyd-0.2.34-mac-x64.dmg
    sha512: CD3NrAs7coSLuywV4EvdKGWPcbVT4JGRIQ6+/IIAwQwbafoyYTLfWKzfktNfhk1gsO6RAO4n1XXaGxKq9jPbTw==
    size: 134155119
  - url: PingFloyd-0.2.34-mac-arm64.dmg
    sha512: kZBFYb4wIN/2FPNu/sGbEDv+l69T+zwSFxcu4Vg+ZqUA99m1x86iYxJl2g7frQhhfpLP2oTpbCnfwsFAFFuzkw==
    size: 126923495
path: PingFloyd-0.2.34-mac-x64.dmg
sha512: CD3NrAs7coSLuywV4EvdKGWPcbVT4JGRIQ6+/IIAwQwbafoyYTLfWKzfktNfhk1gsO6RAO4n1XXaGxKq9jPbTw==
releaseDate: '2026-12-13T22:22:11.902Z'
`;

test('latest-mac.yml: the dmg for this arch', () => {
  assert.deepStrictEqual(mac.parseFeed(YML, 'arm64'), { version: '0.2.34', url: 'PingFloyd-0.2.34-mac-arm64.dmg',
    sha512: 'kZBFYb4wIN/2FPNu/sGbEDv+l69T+zwSFxcu4Vg+ZqUA99m1x86iYxJl2g7frQhhfpLP2oTpbCnfwsFAFFuzkw==', size: 126923495 });
  assert.strictEqual(mac.parseFeed(YML, 'x64').size, 134155119);
  assert.strictEqual(mac.parseFeed(YML.replace(/\n/g, '\r\n'), 'x64').size, 134155119);
  assert.strictEqual(mac.parseFeed(YML, 'ia32'), null);
  assert.strictEqual(mac.parseFeed(YML.replace(/PingFloyd-0.2.34-mac-arm64/, '../evil'), 'arm64'), null); // only our own name
  assert.strictEqual(mac.parseFeed(YML.replace('version: 0.2.34', 'version: ../x'), 'arm64'), null);
  assert.strictEqual(mac.parseFeed('<html>Not Found</html>', 'arm64'), null);
  assert.ok(mac.newer('0.2.35', '0.2.34') && mac.newer('0.10.0', '0.9.9') && mac.newer('1.0.0', '0.99.99'));
  assert.ok(!mac.newer('0.2.34', '0.2.34') && !mac.newer('0.2.33', '0.2.34'));
});

test('whyNot: translocated, not an app, writable', () => {
  assert.match(mac.whyNot('/private/var/folders/x/AppTranslocation/ABC/d/Ping Floyd.app'), /Applications/);
  assert.match(mac.whyNot('/usr/local/bin/electron'), /app/);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-why-'));
  fs.mkdirSync(path.join(dir, 'Ping Floyd.app'));
  assert.strictEqual(mac.whyNot(path.join(dir, 'Ping Floyd.app')), null);
  fs.rmSync(dir, { recursive: true });
});

test('download: redirects, size and sha512 checked; prepare cleans up', async (t) => {
  const body = crypto.randomBytes(300000);
  const item = { size: body.length, sha512: crypto.createHash('sha512').update(body).digest('base64') };
  const server = http.createServer((req, res) => {
    if (req.url.startsWith('/update/')) return res.writeHead(302, { location: `/files/${req.url.slice(8)}` }).end(); // like the room server
    if (req.url === '/files/ok.dmg') return res.end(body);
    if (req.url === '/files/big.dmg') return res.end(Buffer.concat([body, Buffer.alloc(1000)]));
    if (req.url === '/files/short.dmg') return res.end(body.subarray(1));
    res.writeHead(404).end();
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  t.after(() => server.close());
  const base = `http://127.0.0.1:${server.address().port}/update`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-dl-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'f.dmg');

  const seen = [];
  await download(`${base}/ok.dmg`, file, { ...item, onProgress: (p) => seen.push(p) });
  assert.ok(fs.readFileSync(file).equals(body));
  assert.strictEqual(seen.at(-1), 100);
  await assert.rejects(download(`${base}/ok.dmg`, file, { ...item, sha512: crypto.createHash('sha512').update('x').digest('base64') }), /checksum/);
  await assert.rejects(download(`${base}/big.dmg`, file, item), /bigger/);
  await assert.rejects(download(`${base}/short.dmg`, file, item), /smaller|checksum/);
  await assert.rejects(download(`${base}/gone.dmg`, file, item), /HTTP 404/);
  await assert.rejects(download(`${base}/ok.dmg`, file, { size: item.size }), /size and hash required/); // never fails open

  // a refused download leaves neither the work folder nor a staged app behind
  const app = path.join(dir, 'Apps', 'Ping Floyd.app'), work = path.join(dir, 'work');
  fs.mkdirSync(app, { recursive: true });
  fs.mkdirSync(mac.paths(app).dir); // a leftover from before
  await assert.rejects(mac.prepare({ fetch, url: `${base}/big.dmg`, feed: { ...item, version: '9.9.9' }, work, app }), /bigger/);
  assert.ok(!fs.existsSync(work) && !fs.existsSync(mac.paths(app).dir) && fs.existsSync(app));
});

test('download: a stalled server is given up on', async (t) => {
  const server = http.createServer((req, res) => { res.writeHead(200); res.write(Buffer.alloc(1000)); }); // never ends
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-stall-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  await assert.rejects(download(`http://127.0.0.1:${server.address().port}/x.dmg`, path.join(dir, 'f'),
    { size: 5000, sha512: 'x', idleMs: 300 }), /stalled/);
});

// The running app's requirement, with a fake codesign: a certificate's is kept for the update's check, an ad-hoc cdhash
// isn't, anything else (or a failed codesign) throws
test('signer: only a certificate requirement', { skip: process.platform === 'win32' && 'needs /bin/sh' }, async (t) => {
  const bin = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-signer-'));
  fs.writeFileSync(path.join(bin, 'codesign'), '#!/bin/sh\n[ -n "$FAKE_DR" ] || exit 1\necho "Executable=x" >&2\necho "$FAKE_DR"\n', { mode: 0o755 });
  const { PATH } = process.env;
  process.env.PATH = `${bin}:${PATH}`;
  t.after(() => { process.env.PATH = PATH; delete process.env.FAKE_DR; fs.rmSync(bin, { recursive: true, force: true }); });
  const cert = 'identifier "app.pingfloyd.desktop" and certificate leaf = H"01f70f4240fe3edf48d1f139e44a5e5e9dd9fce8"';
  process.env.FAKE_DR = `designated => ${cert}`;
  assert.strictEqual(await mac.signer('/x.app'), cert);
  process.env.FAKE_DR = '# designated => cdhash H"857726b254cebbd483b5e59627ede9f6db88a57f"';
  assert.strictEqual(await mac.signer('/x.app'), null);
  process.env.FAKE_DR = 'designated => identifier "app.pingfloyd.desktop"'; // neither: never the plain check
  await assert.rejects(mac.signer('/x.app'), /neither a certificate nor an ad-hoc/);
  delete process.env.FAKE_DR; // codesign fails: the update fails rather than skip the certificate check
  await assert.rejects(mac.signer('/x.app'), /codesign/);
});

// The swap script with fake codesign and open (first in PATH): runs on Linux and macOS CI
test('swap: waits, installs, keeps a good install, rolls back', { skip: process.platform === 'win32' && 'needs /bin/sh' }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-swap-'));
  const bin = path.join(dir, 'bin'), opened = path.join(dir, 'opened'), failed = path.join(dir, 'failed');
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(bin, 'codesign'), '#!/bin/sh\n[ -n "$FAKE_RM" ] && rm -rf "$FAKE_RM"\nexit ${FAKE_CODESIGN:-0}\n', { mode: 0o755 });
  fs.writeFileSync(path.join(bin, 'open'), `#!/bin/sh\necho "$@" >> "${opened}"\nexit \${FAKE_OPEN:-0}\n`, { mode: 0o755 });
  const app = path.join(dir, 'Apps', 'Ping Floyd.app'), { next, old } = mac.paths(app);
  const which = () => fs.readFileSync(path.join(app, 'which'), 'utf8');
  const setup = () => {
    for (const f of [path.dirname(app), opened, failed]) fs.rmSync(f, { recursive: true, force: true });
    fs.mkdirSync(app, { recursive: true }); fs.writeFileSync(path.join(app, 'which'), 'old');
    fs.mkdirSync(next, { recursive: true }); fs.writeFileSync(path.join(next, 'which'), 'new');
  };
  // pid: a sleep that isn't our child (a zombie child of ours would pass kill -0 forever: execFileSync blocks reaping)
  const swap = (env = {}, pid = '4194305') => {
    const r = spawnSync('/bin/sh', ['-c', mac.SWAP, 'pf-update', pid, app, next, old, '1', '9.9.9', failed, '--mute-audio'],
      { encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, ...env } });
    return { code: r.status, log: r.stdout + r.stderr };
  };

  setup();
  const pid = execFileSync('/bin/sh', ['-c', 'sleep 1 >/dev/null 2>&1 & echo $!'], { encoding: 'utf8' }).trim();
  const t0 = Date.now();
  let r = swap({}, pid);
  assert.ok(Date.now() - t0 > 600, 'waited for the pid to exit');
  assert.strictEqual(r.code, 0, r.log);
  assert.strictEqual(which(), 'new');
  assert.ok(!fs.existsSync(path.join(path.dirname(app), '.pf-update')), 'old copy and staging folder gone');
  assert.strictEqual(fs.readFileSync(opened, 'utf8').trim(), `${app} --args --mute-audio`);
  assert.ok(!fs.existsSync(failed));

  setup(); // open fails: the new app stays
  r = swap({ FAKE_OPEN: '1' });
  assert.strictEqual(r.code, 0, r.log);
  assert.strictEqual(which(), 'new');

  setup(); // the new app fails its signature: the old one is back, the version recorded, the old one relaunched
  r = swap({ FAKE_CODESIGN: '1' });
  assert.strictEqual(r.code, 1);
  assert.strictEqual(which(), 'old');
  assert.match(r.log, /rolled back/);
  assert.strictEqual(fs.readFileSync(failed, 'utf8').trim(), '9.9.9');
  assert.strictEqual(fs.readFileSync(opened, 'utf8').trim(), `${app} --args --mute-audio`);

  setup(); // the rollback itself fails (the old copy vanished): says where it was
  r = swap({ FAKE_CODESIGN: '1', FAKE_RM: old });
  assert.strictEqual(r.code, 1);
  assert.match(r.log, new RegExp(`rollback failed: the old app is at ${old.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
  fs.rmSync(dir, { recursive: true });
});

test('signed feed (#252): latest-mac.yml and its .sig through the room server\'s redirect, checked before parseFeed', async (t) => {
  const sig = require('./feed-sig');
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519'); // throwaway: never the release key
  const priv = privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64');
  const pub = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
  let files;
  const server = http.createServer((req, res) => {
    if (req.url.startsWith('/update/')) return res.writeHead(302, { location: `/files/${req.url.slice(8)}` }).end();
    const body = files[req.url.slice(7)];
    return body == null ? res.writeHead(404).end() : res.end(body);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/update/latest-mac.yml`;
  const read = async (key) => {
    const { text, signed } = await sig.fetchSigned(fetch, url, key);
    return { signed, feed: mac.parseFeed(text, 'arm64') };
  };
  files = { 'latest-mac.yml': YML, 'latest-mac.yml.sig': sig.sign(Buffer.from(YML), priv) };
  assert.deepStrictEqual(await read(pub), { signed: true, feed: mac.parseFeed(YML, 'arm64') });
  assert.strictEqual((await read('')).signed, true); // no key pinned: as before
  const evil = YML.replace(/sha512: kZBF\S+/, `sha512: ${'A'.repeat(86)}==`); // another dmg's hash, the old signature
  files = { 'latest-mac.yml': evil, 'latest-mac.yml.sig': files['latest-mac.yml.sig'] };
  assert.strictEqual((await read(pub)).signed, false);
  files = { 'latest-mac.yml': YML }; // a release without the .sig
  assert.strictEqual((await read(pub)).signed, false);
  const other = crypto.generateKeyPairSync('ed25519').privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64');
  files = { 'latest-mac.yml': YML, 'latest-mac.yml.sig': sig.sign(Buffer.from(YML), other) }; // signed, but not by us
  assert.strictEqual((await read(pub)).signed, false);
});
