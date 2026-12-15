const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const asar = require('@electron/asar');
const { asarList } = require('./smoke-packaged');

test('asarList: paths inside an asar, slash-separated, no leading slash', async () => {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'smoke-asar-'));
  try {
    fs.mkdirSync(path.join(d, 'src/renderer'), { recursive: true });
    fs.writeFileSync(path.join(d, 'src/main.js'), '');
    fs.writeFileSync(path.join(d, 'src/renderer/index.html'), '');
    await asar.createPackage(path.join(d, 'src'), path.join(d, 'a.asar'));
    const l = asarList(path.join(d, 'a.asar'));
    assert.ok(l.includes('main.js') && l.includes('renderer/index.html'), l.join());
    assert.ok(!l.includes('package.json'));
  } finally {
    fs.rmSync(d, { recursive: true, force: true });
  }
});
