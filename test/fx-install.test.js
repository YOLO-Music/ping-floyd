// fx-install.js against a local fake server, into temporary folders (never the real VST3 folder)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const zlib = require('zlib');
const crypto = require('crypto');
const { install, FREE_FX } = require('../desktop/fx-install.ts');

// a minimal zip (made on Unix, so the mode counts): [name, content | null for a directory, deflate? | 'link']
function zip(entries) {
  const locals = [],
    centrals = [];
  let at = 0;
  for (const [name, content, how] of entries) {
    const deflate = how === true,
      raw = Buffer.from(content ?? ''),
      data = deflate ? zlib.deflateRawSync(raw) : raw,
      n = Buffer.from(name),
      crc = zlib.crc32(raw);
    const mode = how === 'link' ? 0o120777 : content === null ? 0o40755 : 0o100644;
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt16LE(deflate ? 8 : 0, 8);
    head.writeUInt32LE(crc, 14);
    head.writeUInt32LE(data.length, 18);
    head.writeUInt32LE(raw.length, 22);
    head.writeUInt16LE(n.length, 26);
    const c = Buffer.alloc(46);
    c.writeUInt32LE(0x02014b50, 0);
    c.writeUInt16LE(0x031e, 4);
    c.writeUInt16LE(20, 6);
    c.writeUInt16LE(deflate ? 8 : 0, 10);
    c.writeUInt32LE(crc, 16);
    c.writeUInt32LE(data.length, 20);
    c.writeUInt32LE(raw.length, 24);
    c.writeUInt16LE(n.length, 28);
    c.writeUInt32LE((mode << 16) >>> 0, 38);
    c.writeUInt32LE(at, 42);
    locals.push(head, n, data);
    centrals.push(c, n);
    at += 30 + n.length + data.length;
  }
  const cd = Buffer.concat(centrals),
    end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(cd.length, 12);
  end.writeUInt32LE(at, 16);
  return Buffer.concat([...locals, cd, end]);
}

const files = {
  '/good.zip': zip([
    ['pkg/Foo.vst3/', null],
    ['pkg/Foo.vst3/Contents/x86_64-win/Foo.vst3', 'plug-in code', true],
    ['pkg/Foo.clap', 'not wanted'],
    ['pkg/Other.vst3/Contents/x', 'not wanted'],
    ['zz/Foo.vst3/Contents/x86_64-win/Foo.vst3', 'a second copy']
  ]),
  '/dotdot.zip': zip([
    ['Foo.vst3/Contents/x', 'ok'],
    ['Foo.vst3/../../../escaped.txt', 'pwned']
  ]),
  '/absolute.zip': zip([
    ['Foo.vst3/Contents/x', 'ok'],
    ['/abs.txt', 'pwned']
  ]),
  '/link.zip': zip([
    ['Foo.vst3/Contents/x', 'ok'],
    ['Foo.vst3/l', '../../..', 'link']
  ])
};
let server,
  base,
  hits = 0;
test.before(async () => {
  server = http.createServer((req, res) => {
    hits++;
    const f = files[req.url];
    res.writeHead(f ? 200 : 404);
    res.end(f);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  base = `http://127.0.0.1:${server.address().port}`;
});
test.after(() => server.close());

const item = (file, sha256 = crypto.createHash('sha256').update(files[file]).digest('hex')) => ({ name: 'Foo', bundles: ['Foo'], url: base + file, size: files[file].length, sha256 });
function dirs() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-fx-')),
    target = path.join(root, 'user', 'VST3'),
    system = path.join(root, 'system');
  fs.mkdirSync(system);
  return { root, target, existing: [system] };
}
const ls = (d) =>
  fs.existsSync(d)
    ? fs
        .readdirSync(d, { recursive: true })
        .map((f) => f.replaceAll('\\', '/'))
        .sort()
    : [];

// the archive tests need the system's bsdtar: Windows and macOS (Linux has no native engine, and GNU tar reads no zips)
const tar = { skip: process.platform === 'linux' && 'no bsdtar on Linux' };
test('installs only the wanted bundle, with progress, and leaves no temporary files', tar, async () => {
  const d = dirs(),
    said = [];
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
  assert.deepStrictEqual(ls(path.dirname(d.target)), ['VST3']);
});

test('a download bigger than its pinned size is cut off', async () => {
  const d = dirs();
  const r = await install({ items: [{ ...item('/good.zip'), size: 100 }], ...d });
  assert.deepStrictEqual(r.failed, ['Foo: the download is bigger than expected']);
  assert.deepStrictEqual(ls(path.dirname(d.target)), ['VST3']);
});

for (const [file, why] of [
  ['/dotdot.zip', /unsafe path in the archive: Foo.vst3\/\.\.\//],
  ['/absolute.zip', /unsafe path in the archive: \/abs.txt/],
  ['/link.zip', /link in the archive|Can't create/]
]) {
  test(`an archive with ${file.slice(1, -4)} in it is refused whole and writes nothing`, tar, async () => {
    const d = dirs();
    const r = await install({ items: [item(file)], ...d });
    assert.match(r.failed[0] ?? '', why, JSON.stringify(r));
    assert.deepStrictEqual(ls(d.root), ['system', 'user', 'user/VST3']); // nothing installed, nothing left
    assert.ok(!fs.existsSync(path.join(d.root, '..', 'escaped.txt')) && !fs.existsSync(path.join(os.tmpdir(), 'abs.txt')));
  });
}

test('an effect already installed (either folder) is skipped without downloading', async () => {
  for (const where of ['target', 'system']) {
    const d = dirs(),
      folder = where === 'target' ? d.target : d.existing[0];
    fs.mkdirSync(path.join(folder, 'Foo.vst3'), { recursive: true });
    fs.writeFileSync(path.join(folder, 'Foo.vst3', 'mine'), "the user's own");
    const before = hits;
    const r = await install({ items: [item('/good.zip')], ...d });
    assert.deepStrictEqual(r, { installed: [], skipped: ['Foo'], failed: [] });
    assert.strictEqual(hits, before);
    assert.deepStrictEqual(ls(path.join(folder, 'Foo.vst3')), ['mine']);
  }
});

test('a VST3 folder that is a link (a junction to another drive) unpacks beside the real folder', tar, async () => {
  const d = dirs(),
    real = path.join(d.root, 'D', 'VST3');
  fs.mkdirSync(real, { recursive: true });
  fs.mkdirSync(path.dirname(d.target), { recursive: true });
  fs.symlinkSync(real, d.target, 'junction');
  const seen = [];
  const r = await install({ items: [item('/good.zip')], ...d, progress: () => seen.push(fs.existsSync(path.join(d.root, 'D', '.pf-fx-tmp'))) });
  assert.deepStrictEqual(r.installed, ['Foo']);
  assert.ok(seen.every(Boolean) && fs.existsSync(path.join(real, 'Foo.vst3')));
  assert.deepStrictEqual(
    ls(path.join(d.root, 'D')).filter((f) => !f.startsWith('VST3')),
    []
  );
});

test("one failure doesn't stop the others", tar, async () => {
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
