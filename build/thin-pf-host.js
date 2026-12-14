// electron-builder afterPack (before signing): each mac dmg is one arch, so it keeps only that arch's half of the
// universal pf-host, without its local symbols (strip -x; globals stay). Windows' pf-host has no symbols to strip.
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const { Arch } = require('electron-builder');

exports.default = ({ electronPlatformName, appOutDir, arch, packager }) => {
  const want = { x64: 'x86_64', arm64: 'arm64' }[Arch[arch]];
  const f = path.join(appOutDir, `${packager.appInfo.productFilename}.app`, 'Contents', 'Resources', 'pf-host');
  if (electronPlatformName !== 'darwin' || !want || !fs.existsSync(f)) return; // a missing pf-host: release.yml fails first
  const before = fs.statSync(f).size;
  const archs = execFileSync('lipo', ['-archs', f]).toString().trim().split(/\s+/);
  if (!archs.includes(want)) throw new Error(`pf-host has ${archs.join(' ')}, not ${want}`);
  if (archs.length > 1) {
    execFileSync('lipo', [f, '-thin', want, '-output', `${f}.thin`]);
    fs.renameSync(`${f}.thin`, f);
  }
  execFileSync('strip', ['-x', f]);
  console.log(`  • pf-host for ${want}: ${before} -> ${fs.statSync(f).size} bytes`);
};
