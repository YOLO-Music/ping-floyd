// export-file.js writeNew when the write fails partway (a full disk): nothing half-written is left, and no other file is touched
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { writeNew } = require('../desktop/export-file.ts');

test('writeNew: a write cut short (ENOSPC) leaves no partial file and rejects', async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-export-'));
  const writeFile = fs.promises.writeFile;
  t.after(() => {
    fs.promises.writeFile = writeFile;
    fs.rmSync(dir, { recursive: true, force: true });
  });
  fs.writeFileSync(path.join(dir, 'Song.wav'), 'theirs'); // there before: never touched
  fs.promises.writeFile = async (file, bytes, opts) => {
    // half of it lands, then the disk is full
    await writeFile(file, bytes.subarray(0, bytes.length / 2), opts);
    throw Object.assign(new Error('no space'), { code: 'ENOSPC' });
  };
  await assert.rejects(writeNew(dir, 'Song', 'wav', Buffer.alloc(1000, 1)), { code: 'ENOSPC' });
  assert.deepEqual(fs.readdirSync(dir), ['Song.wav']);
  assert.equal(fs.readFileSync(path.join(dir, 'Song.wav'), 'utf8'), 'theirs');
});
