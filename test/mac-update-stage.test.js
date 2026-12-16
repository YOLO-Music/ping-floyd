// mac-update.js prepare → stage with fake hdiutil, ditto, xattr and codesign (first in PATH) and a made-up dmg: a staged app
// whose Info.plist names another version than the feed is refused and its staging deleted. The real PlistBuddy reads the
// plist (an absolute path: macOS only).
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const crypto = require('crypto');
const mac = require('../desktop/mac-update.ts');

const plist = (v) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>${v}</string></dict></plist>
`;

test('stage: an app in the dmg that says 1.9.9 for a 2.0.0 feed is refused, nothing staged', { skip: process.platform !== 'darwin' && 'PlistBuddy is macOS only' }, async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-stage-'));
  const bin = path.join(dir, 'bin'),
    inDmg = path.join(dir, 'dmg-content');
  fs.mkdirSync(bin);
  // the "dmg": hdiutil attach copies dmg-content to the mount point; detach is a no-op
  fs.mkdirSync(path.join(inDmg, 'Ping Floyd.app', 'Contents', 'Resources'), { recursive: true });
  fs.writeFileSync(path.join(inDmg, 'Ping Floyd.app', 'Contents', 'Info.plist'), plist('1.9.9'));
  fs.writeFileSync(path.join(inDmg, 'Ping Floyd.app', 'Contents', 'Resources', 'pf-host'), '#!/bin/sh\n', { mode: 0o755 });
  const sh = (name, body) => fs.writeFileSync(path.join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  sh('hdiutil', `[ "$1" = attach ] || exit 0\nwhile [ "$1" != -mountpoint ]; do shift; done\ncp -R "${inDmg}/." "$2"`);
  sh('ditto', 'cp -R "$1" "$2"');
  sh('xattr', 'exit 0');
  sh('codesign', '[ "$1" = -d ] && echo \'# designated => cdhash H"857726b254cebbd483b5e59627ede9f6db88a57f"\'\nexit 0'); // the running app: ad-hoc
  const { PATH } = process.env;
  process.env.PATH = `${bin}:${PATH}`;
  const body = crypto.randomBytes(1000);
  const server = http.createServer((req, res) => res.end(body));
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  t.after(() => {
    process.env.PATH = PATH;
    server.close();
    fs.rmSync(dir, { recursive: true, force: true });
  });

  const app = path.join(dir, 'Apps', 'Ping Floyd.app'),
    work = path.join(dir, 'work');
  fs.mkdirSync(app, { recursive: true });
  const feed = { version: '2.0.0', size: body.length, sha512: crypto.createHash('sha512').update(body).digest('base64') };
  const url = `http://127.0.0.1:${server.address().port}/PingFloyd-2.0.0-mac-arm64.dmg`;
  await assert.rejects(mac.prepare({ fetch, url, feed, work, app }), /the new app is 1\.9\.9, not 2\.0\.0/);
  assert.equal(fs.existsSync(mac.paths(app).dir), false, '.pf-update gone');
  assert.equal(fs.existsSync(work), false);
  assert.ok(fs.existsSync(app), 'the running app untouched');

  // the same dmg saying 2.0.0 stages (the fakes do drive the whole path)
  fs.writeFileSync(path.join(inDmg, 'Ping Floyd.app', 'Contents', 'Info.plist'), plist('2.0.0'));
  await mac.prepare({ fetch, url, feed, work, app });
  assert.ok(fs.existsSync(path.join(mac.paths(app).next, 'Contents', 'Resources', 'pf-host')));
  assert.equal(fs.existsSync(work), false);
});
