// fx-install.js against a local fake server, into temporary folders (never the real VST3 folder)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const zlib = require('zlib');
const crypto = require('crypto');
const { install, FREE_FX } = require('./fx-install');

// a minimal zip: [name, content | null for a directory, deflate?]
function zip(entries) {
  const locals = [], centrals = [];
  let at = 0;
  for (const [name, content, deflate] of entries) {
    const raw = Buffer.from(content ?? ''), data = deflate ? zlib.deflateRawSync(raw) : raw, n = Buffer.from(name);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0); head.writeUInt16LE(deflate ? 8 : 0, 8);
    head.writeUInt32LE(data.length, 18); head.writeUInt32LE(raw.length, 22); head.writeUInt16LE(n.length, 26);
    const c = Buffer.alloc(46);
    c.writeUInt32LE(0x02014b50, 0); c.writeUInt16LE(deflate ? 8 : 0, 10); c.writeUInt32LE(data.length, 20);
    c.writeUInt32LE(raw.length, 24); c.writeUInt16LE(n.length, 28); c.writeUInt32LE(((content === null ? 0o40755 : 0o100644) << 16) >>> 0, 38); c.writeUInt32LE(at, 42);
    locals.push(head, n, data); centrals.push(c, n);
    at += 30 + n.length + data.length;
  }
  const cd = Buffer.concat(centrals), end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(entries.length, 8); end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(cd.length, 12); end.writeUInt32LE(at, 16);
  return Buffer.concat([...locals, cd, end]);
}

const files = {
  '/good.zip': zip([['pkg/Foo.vst3/', null], ['pkg/Foo.vst3/Contents/x86_64-win/Foo.vst3', 'plug-in code', true], ['pkg/Foo.clap', 'not wanted'], ['pkg/Other.vst3/Contents/x', 'not wanted']]),
  '/evil.zip': zip([['Foo.vst3/Contents/x', 'ok'], ['Foo.vst3/../../../escaped.txt', 'pwned']]),
};
let server, base, hits = 0;
test.before(async () => {
  server = http.createServer((req, res) => { hits++; const f = files[req.url]; res.writeHead(f ? 200 : 404); res.end(f); });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  base = `http://127.0.0.1:${server.address().port}`;
});
test.after(() => server.close());

const item = (file, sha256 = crypto.createHash('sha256').update(files[file]).digest('hex')) =>
  ({ name: 'Foo', bundles: ['Foo'], url: base + file, size: files[file].length, sha256 });
function dirs() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-fx-')), target = path.join(root, 'user', 'VST3'), system = path.join(root, 'system');
  fs.mkdirSync(system);
  return { root, target, existing: [system] };
}
const ls = (d) => (fs.existsSync(d) ? fs.readdirSync(d, { recursive: true }).map((f) => f.replaceAll('\\', '/')).sort() : []);

test('installs only the wanted bundle, with progress, and leaves no temporary files', async () => {
  const d = dirs(), said = [];
  const r = await install({ items: [item('/good.zip')], ...d, progress: (t) => said.push(t) });
  assert.deepStrictEqual(r, { installed: ['Foo'], skipped: [], failed: [] });
  assert.deepStrictEqual(ls(d.target), ['Foo.vst3', 'Foo.vst3/Contents', 'Foo.vst3/Contents/x86_64-win', 'Foo.vst3/Contents/x86_64-win/Foo.vst3']);
  assert.strictEqual(fs.readFileSync(path.join(d.target, 'Foo.vst3/Contents/x86_64-win/Foo.vst3'), 'utf8'), 'plug-in code');
  assert.ok(said.includes('Downloading Foo… 100%') && said.includes('Installing Foo…'), said.join('|'));
  assert.deepStrictEqual(ls(path.dirname(d.target)), ['VST3', ...ls(d.target).map((f) => `VST3/${f}`)]);
});

test('a hash mismatch is refused and installs nothing', async () => {
  const d = dirs();
  const r = await install({ items: [item('/good.zip', '0'.repeat(64))], ...d });
  assert.deepStrictEqual(r.installed, []);
  assert.match(r.failed[0], /^Foo: the download doesn't match its checksum$/);
  assert.deepStrictEqual(ls(path.dirname(d.target)), []);
});

test('path traversal in the archive is refused and writes nothing', async () => {
  const d = dirs();
  const r = await install({ items: [item('/evil.zip')], ...d });
  assert.match(r.failed[0], /unsafe path in the archive/);
  assert.deepStrictEqual(ls(d.root), ['system', 'user']); // user: the VST3 folder's parent, where it unpacks
  assert.ok(!fs.existsSync(path.join(d.root, '..', 'escaped.txt')) && !fs.existsSync(path.join(d.root, 'escaped.txt')));
});

test('an effect already installed (either folder) is skipped without downloading', async () => {
  for (const where of ['target', 'system']) {
    const d = dirs(), folder = where === 'target' ? d.target : d.existing[0];
    fs.mkdirSync(path.join(folder, 'Foo.vst3'), { recursive: true });
    fs.writeFileSync(path.join(folder, 'Foo.vst3', 'mine'), 'the user\'s own');
    const before = hits;
    const r = await install({ items: [item('/good.zip')], ...d });
    assert.deepStrictEqual(r, { installed: [], skipped: ['Foo'], failed: [] });
    assert.strictEqual(hits, before);
    assert.deepStrictEqual(ls(path.join(folder, 'Foo.vst3')), ['mine']);
  }
});

test('one failure doesn\'t stop the others', async () => {
  const d = dirs();
  const r = await install({ items: [{ ...item('/good.zip'), name: 'Gone', url: `${base}/missing.zip` }, item('/good.zip')], ...d });
  assert.deepStrictEqual(r, { installed: ['Foo'], skipped: [], failed: ['Gone: download failed (HTTP 404)'] });
});

test('the real list is pinned: https GitHub release assets with a size and SHA-256', () => {
  for (const it of [...FREE_FX.win32, ...FREE_FX.darwin]) {
    assert.match(it.url, /^https:\/\/github\.com\/[\w-]+\/[\w-]+\/releases\/download\/[^/]+\/[^/]+\.(zip|dmg)$/, it.url);
    assert.match(it.sha256, /^[0-9a-f]{64}$/);
    assert.ok(it.size > 0 && it.bundles.length > 0);
    if (FREE_FX.win32.includes(it)) assert.ok(it.url.endsWith('.zip'), 'Windows only reads zips');
  }
});
