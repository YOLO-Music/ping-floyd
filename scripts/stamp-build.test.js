const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { stamp, stampDir } = require('./stamp-build');

const renderer = path.join(__dirname, '..', 'renderer');

// a temp copy of the real index.html and status.html, optionally spoiled
function fixture(spoil = (f, t) => t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-stamp-'));
  for (const f of ['index.html', 'status.html']) fs.writeFileSync(path.join(dir, f), spoil(f, fs.readFileSync(path.join(renderer, f), 'utf8')));
  return dir;
}

test('stamps the real pages: meta tags and ?v= on every style and script link', () => {
  const dir = fixture();
  assert.deepStrictEqual(stampDir(dir, '0.3.1', 'abc1234'), []);
  const index = fs.readFileSync(path.join(dir, 'index.html'), 'utf8');
  const status = fs.readFileSync(path.join(dir, 'status.html'), 'utf8');
  assert.match(index, /<meta name="build" content="abc1234">/);
  assert.match(index, /<meta name="version" content="0\.3\.1">/);
  assert.match(index, /src="boot\.js\?v=abc1234"/);
  assert.match(status, /src="status\.js\?v=abc1234"/);
  for (const t of [index, status]) assert.doesNotMatch(t, /(src|href)="[a-z0-9-]*\.(js|css)"/); // none left unstamped
  fs.rmSync(dir, { recursive: true });
});

test("a chunk's import of boot.js gets the page's ?v= (one module, not two: #505)", () => {
  const dir = fixture();
  fs.writeFileSync(path.join(dir, 'jam-room-x1.js'), 'import{a as b}from"./boot.js";import("./other.js");b()');
  fs.writeFileSync(path.join(dir, 'boot.js'), 'import(`./jam-room-x1.js`)');
  assert.deepStrictEqual(stampDir(dir, '0.3.1', 'abc1234'), []);
  assert.strictEqual(fs.readFileSync(path.join(dir, 'jam-room-x1.js'), 'utf8'), 'import{a as b}from"./boot.js?v=abc1234";import("./other.js");b()');
  assert.strictEqual(fs.readFileSync(path.join(dir, 'boot.js'), 'utf8'), 'import(`./jam-room-x1.js`)');
  fs.rmSync(dir, { recursive: true });
});

test("sed's rules: the first match per line, lowercase names only, nothing else touched", () => {
  assert.strictEqual(
    stamp('<link href="a.css"><link href="b.css">\n<script src="x.js"></script><script src="y.js">', '1', 'b'),
    '<link href="a.css?v=b"><link href="b.css">\n<script src="x.js?v=b"></script><script src="y.js">'
  );
  assert.strictEqual(stamp('<script src="Big.js"></script> <script src="https://x/a.js"></script>\r\n', '1', 'b'), '<script src="Big.js"></script> <script src="https://x/a.js"></script>\r\n');
});

test('fails exactly where the greps did', () => {
  const cases = [
    ['index.html', (t) => t.replace('<meta name="build" content="dev">', ''), ['index.html has no content="abc1234"']],
    ['index.html', (t) => t.replace('<meta name="version" content="dev">', ''), ['index.html has no content="0.3.1"']],
    ['index.html', (t) => t.replace('src="boot.js"', 'src="Boot.js"'), ['index.html has no boot.js?v=abc1234']],
    ['status.html', (t) => t.replace('src="status.js"', 'src="./status.js"'), ['status.html has no status.js?v=abc1234']],
    ['status.html', (t) => t.replace(/<meta name="(build|version)"[^>]*>/g, ''), []] // status.html's meta tags were never checked
  ];
  for (const [file, spoil, want] of cases) {
    const dir = fixture((f, t) => (f === file ? spoil(t) : t));
    assert.deepStrictEqual(stampDir(dir, '0.3.1', 'abc1234'), want, want.join() || 'none');
    fs.rmSync(dir, { recursive: true });
  }
});
