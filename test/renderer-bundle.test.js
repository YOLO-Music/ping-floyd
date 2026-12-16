// vite.config.mjs: the page's modules as one boot.js (#508), with a size and request budget, so a phone on 3G isn't
// back to ~45 module requests four imports deep (9 s to the room on Fast 3G with 4x CPU; one bundle: 4.6 s)
const test = require('node:test');
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

test('the page builds into one boot.js within budget; the files it loads by URL are still there', () => {
  require('../build/renderer').default();
  const out = path.join(__dirname, '../out/renderer');
  const boot = fs.readFileSync(path.join(out, 'boot.js'));
  assert.ok(!/\b(import|from) ?["'`]\.{0,2}\//.test(boot), 'boot.js imports another file: one more request at startup');
  const scripts = [...fs.readFileSync(path.join(out, 'index.html'), 'utf8').matchAll(/<script [^>]*src="([^"]+)"/g)].map((m) => m[1]);
  assert.deepStrictEqual(scripts, ['theme.js', 'rules.js', 'boot.js']);
  const kb = zlib.gzipSync(boot).length / 1024;
  assert.ok(kb < 200, `boot.js is ${Math.round(kb)} KB gzipped, over the 200 KB budget`); // 191 KB at #508; 156 KB with the jam room lazy (#505)
  // the jam room's lazy part: one chunk boot.js imports only when a song opens, and it imports nothing but boot.js
  const rooms = fs.readdirSync(out).filter((f) => /^jam-room-[\w-]+\.js$/.test(f));
  assert.strictEqual(rooms.length, 1, `jam room chunks: ${rooms}`);
  assert.ok(boot.includes(`import(\`./${rooms[0]}\`)`), "boot.js doesn't import the jam room's chunk by its name");
  const room = fs.readFileSync(path.join(out, rooms[0]), 'utf8');
  assert.deepStrictEqual([...new Set([...room.matchAll(/\bimport ?(?:\{[^}]*\} ?from ?)?["']([^"']+)/g)].map((m) => m[1]))], ['./boot.js']);
  for (const f of ['clip-ring.js', 'jam-rec.js', 'riff-rec.js', 'protect.js', 'noise-gate.js', 'app-audio.js', 'emoji.js', 'status.js', 'theme.js', 'rules.js'])
    assert.ok(fs.existsSync(path.join(out, f)), `${f} missing`); // worklets and pages, by URL
  for (const f of ['app.js', 'chat.js', 'jam.js', 'mixer.js', 'jam-song.js', 'jam-timeline.js', 'jam-room.js', 'master-strip.svelte', 'mixer-card.svelte'])
    assert.ok(!fs.existsSync(path.join(out, f)), `${f} copied though it's in boot.js`);
  assert.ok(boot.includes('master-pk'), "the Svelte components (S7) aren't in boot.js");
  assert.deepStrictEqual(
    fs.readdirSync(out).filter((f) => f.endsWith('.css')),
    ['fader.css', 'menu.css', 'overlay.css', 'status.css', 'style.css', 'tokens.css'],
    'a CSS file the page has no <link> for'
  );
});

// S7 (#506): style.css styles the components (no <style>: Vite's CSS file would have no <link>), and the CSP refuses a
// style="" attribute (a style:--x={v} directive goes through the CSSOM, which it allows)
test('the Svelte components have no <style> and no style attribute', () => {
  const dir = path.join(__dirname, '../renderer');
  const svelte = fs.readdirSync(dir).filter((f) => f.endsWith('.svelte'));
  assert.ok(svelte.length);
  for (const f of svelte) assert.ok(!/<style\b|\sstyle=/.test(fs.readFileSync(path.join(dir, f), 'utf8')), `${f}: a <style> or style="…"`);
});
