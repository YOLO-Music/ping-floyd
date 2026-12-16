const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');

const SCRIPT = path.join(__dirname, 'verify-mac-app.sh');

// a fake codesign on PATH and fake .app folders whose pf-host is a shell script; FAKE_* env picks what codesign says
function setup() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-verify-'));
  fs.mkdirSync(path.join(dir, 'bin'));
  fs.writeFileSync(
    path.join(dir, 'bin', 'codesign'),
    `#!/bin/sh
case "$*" in
  *--verify*) [ -z "$FAKE_BAD_SIG" ] ;;
  "-d -r- "*) echo "designated => identifier \\"app.pingfloyd.desktop\\" and \${FAKE_REQ:-cdhash H\\"00\\"}" ;;
  "-dv "*) [ -z "$FAKE_UNSIGNED" ] || { echo "$2: code object is not signed at all" >&2; exit 1; }; echo "Identifier=pf-host" >&2; echo "Signature=adhoc" >&2
    case "$2" in *"\${FAKE_NO_RUNTIME:-@none@}"*) echo "flags=0x2(adhoc)" >&2 ;; *) echo "flags=0x10002(adhoc,runtime)" >&2 ;; esac ;;
  "-d --entitlements - "*) case "$4" in *"\${FAKE_NO_MIC:-@none@}"*) ;; *) echo "[Key] com.apple.security.device.audio-input" ;; esac
    [ -z "$FAKE_DYLD" ] || echo "[Key] com.apple.security.cs.allow-dyld-environment-variables" ;;
esac
`,
    { mode: 0o755 }
  );
  fs.writeFileSync(path.join(dir, 'bin', 'npx'), '#!/bin/sh\necho "RunAsNode is ${FAKE_FUSE:-Disabled}"\necho "EnableNodeCliInspectArguments is ${FAKE_INSPECT:-Disabled}"\n', { mode: 0o755 });
  const app = (name, scan = '{"done":true}', code = 0) => {
    const res = path.join(dir, name, 'Contents', 'Resources');
    fs.mkdirSync(res, { recursive: true });
    fs.mkdirSync(path.join(dir, name, 'Contents', 'Frameworks', 'Ping Floyd Helper (Renderer).app'), { recursive: true });
    if (scan !== null) fs.writeFileSync(path.join(res, 'pf-host'), `#!/bin/sh\n[ "$1" = --scan ] && echo '{"type":"x"}' && echo '${scan}'\nexit ${code}\n`, { mode: 0o755 });
    return path.join(dir, name);
  };
  const run = (apps, env = {}) =>
    spawnSync('bash', [SCRIPT, ...apps], {
      encoding: 'utf8',
      env: { ...process.env, PATH: `${path.join(dir, 'bin')}:${process.env.PATH}`, CERT: '', ...env }
    });
  return { dir, app, run };
}

test('verify-mac-app.sh: passes a good app, fails each broken check with the error line', { skip: process.platform === 'win32' }, () => {
  const { dir, app, run } = setup();
  const good = app('good.app'),
    good2 = app('good2.app');
  const ok = run([good, good2]);
  assert.strictEqual(ok.status, 0, ok.stdout + ok.stderr);
  assert.match(ok.stdout, /Identifier=pf-host/); // pf-host's signature printed
  assert.match(ok.stdout, /designated => /); // the app's requirement printed
  assert.strictEqual(run([good], { CERT: 'true', FAKE_REQ: 'certificate leaf = H"e3f2"' }).status, 0);

  const fails = [
    [[good], { CERT: 'true' }, 'ad-hoc with the certificate secret'],
    [[good], { FAKE_BAD_SIG: '1' }, 'signature'],
    [[good], { FAKE_UNSIGNED: '1' }, 'pf-host unsigned'],
    [[good], { FAKE_FUSE: 'Enabled' }, 'RunAsNode fuse on'],
    [[good], { FAKE_INSPECT: 'Enabled' }, '--inspect fuse on'],
    [[good], { FAKE_NO_RUNTIME: 'good.app' }, 'no hardened runtime'],
    [[good], { FAKE_NO_RUNTIME: 'Helper (Renderer)' }, 'a helper without the hardened runtime (not only the last one checked)'],
    [[good], { FAKE_NO_RUNTIME: 'pf-host' }, 'pf-host without the hardened runtime'],
    [[good], { FAKE_NO_MIC: 'Helper' }, 'a helper without the mic entitlement (it would record silence)'],
    [[good], { FAKE_DYLD: '1' }, 'DYLD_* variables allowed'],
    [[app('nohost.app', null)], {}, 'no pf-host'],
    [[app('noscan.app', '{"type":"error"}')], {}, 'scan never done'],
    [[app('crash.app', '{"done":true}', 1)], {}, 'pf-host exits non-zero after done (pipefail, as the old step shell)'],
    [[good, app('bad2.app', null)], {}, 'the second app'],
    [[path.join(dir, 'dist', 'mac*', '*.app')], {}, 'no app built (the glob left as is)']
  ];
  for (const [apps, env, why] of fails) {
    const r = run(apps, env);
    assert.strictEqual(r.status, 1, why);
    assert.match(r.stdout, new RegExp(`::error::${apps.at(-1).replace(/[.*]/g, '\\$&')} failed the signature, hardened runtime, fuses or pf-host check\\n$`), why);
  }
  fs.rmSync(dir, { recursive: true });
});
