// mac-update.js against a local fake feed (the dmg staging and the swap's success path run in native-mac.yml)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const crypto = require('crypto');
const { execFileSync } = require('child_process');
const mac = require('./mac-update');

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
  await mac.download(fetch, `${base}/ok.dmg`, file, item, (p) => seen.push(p));
  assert.ok(fs.readFileSync(file).equals(body));
  assert.strictEqual(seen.at(-1), 100);
  await assert.rejects(mac.download(fetch, `${base}/ok.dmg`, file, { ...item, sha512: crypto.createHash('sha512').update('x').digest('base64') }), /checksum/);
  await assert.rejects(mac.download(fetch, `${base}/big.dmg`, file, item), /bigger/);
  await assert.rejects(mac.download(fetch, `${base}/short.dmg`, file, item), /smaller|checksum/);
  await assert.rejects(mac.download(fetch, `${base}/gone.dmg`, file, item), /HTTP 404/);

  // a refused download leaves neither the work folder nor a staged app behind
  const app = path.join(dir, 'Apps', 'Ping Floyd.app'), work = path.join(dir, 'work');
  fs.mkdirSync(app, { recursive: true });
  fs.mkdirSync(mac.paths(app).dir); // a leftover from before
  await assert.rejects(mac.prepare({ fetch, url: `${base}/big.dmg`, feed: { ...item, version: '9.9.9' }, work, app }), /bigger/);
  assert.ok(!fs.existsSync(work) && !fs.existsSync(mac.paths(app).dir) && fs.existsSync(app));
});

// The swap's rollback: a staged app that fails codesign (here a plain folder) puts the old one back
test('swap: a bad staged app is rolled back', { skip: process.platform === 'win32' && 'needs /bin/sh' }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-swap-'));
  const app = path.join(dir, 'Ping Floyd.app'), { next, old } = mac.paths(app);
  fs.mkdirSync(app); fs.writeFileSync(path.join(app, 'which'), 'old');
  fs.mkdirSync(next, { recursive: true }); fs.writeFileSync(path.join(next, 'which'), 'new');
  // pid 2^22+1 doesn't exist: no wait; relaunch 0
  assert.throws(() => execFileSync('/bin/sh', ['-c', mac.SWAP, 'pf-update', '4194305', app, next, old, '0'], { stdio: 'pipe' }));
  assert.strictEqual(fs.readFileSync(path.join(app, 'which'), 'utf8'), 'old');
  assert.ok(!fs.existsSync(old));
  fs.rmSync(dir, { recursive: true });
});
