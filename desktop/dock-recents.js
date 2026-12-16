// macOS's "Show suggested and recent apps in Dock" (#628): on, it can still show the app with its Dock icon hidden.
const { execFile } = require('child_process');

// `defaults read com.apple.dock show-recents`'s (error, stdout, stderr) -> 'on' | 'off' | 'unknown'. A missing key (or
// domain) is macOS's default: on. macOS 27 says "Could not find key", older ones "does not exist".
function showRecents(err, out, errOut) {
  if (err) return /Could not find key|does not exist/.test(String(errOut)) ? 'on' : 'unknown';
  const v = String(out).trim();
  return v === '0' ? 'off' : v === '1' ? 'on' : 'unknown';
}

const readShowRecents = () => new Promise((done) => execFile('/usr/bin/defaults', ['read', 'com.apple.dock', 'show-recents'], { timeout: 5000 }, (e, o, x) => done(showRecents(e, o, x))));

module.exports = { showRecents, readShowRecents };
