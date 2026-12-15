// The page loads shared/rules.ts as the global `rules` (build/rules.js); what it still spells out itself (Node-loaded
// files, CSS maps keyed by rules' names, pf-host's caps) is checked against it here.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { JAM, RIFF, FILE_KEEP_MAX, EMOJI_PIC_MAX, NAME_COLORS, NAME_FONTS, REACTIONS, SEND, nonceOf } = require('../shared/rules.ts');

const src = (f) => fs.readFileSync(path.join(__dirname, '../renderer', f), 'utf8');
const value = (text, re) => vm.runInThisContext(`(${text.match(re)[1]})`); // the literal after `const X = `

test('renderer scripts compile together in index.html order', () => {
  require('../scripts/check-scripts');
});
// icons, ids and the documented script order (scripts/check-scripts.js)
for (const [name, check] of Object.entries(require('../scripts/check-scripts').checks)) test(`renderer names: ${name}`, check);

test('a11y: a clickable li needs a `keyboard: …` note in its statement, on one line or split (Prettier)', () => {
  const { clickableLis } = require('../scripts/check-scripts');
  assert.deepEqual(clickableLis('  li.onclick = () => go(p); // keyboard: Enter'), []);
  assert.deepEqual(clickableLis('  li.onclick = () => go(p);'), ['li.onclick = () => go(p);']);
  const split = (note) => ['  li.onclick = (e) => {', '    go(e);', `  };${note}`, '  other(); // keyboard: not this one'].join('\n');
  assert.deepEqual(clickableLis(split(' // keyboard: its Go button')), []);
  assert.deepEqual(clickableLis(split('')), ['li.onclick = (e) => {']);
  assert.deepEqual(clickableLis("  li.addEventListener('click', () => {\n    go();\n  });"), ["li.addEventListener('click', () => {"]);
});

// The page's classic scripts read the rest from the global `rules` (build/rules.js): no copies to check
test("the page's rules.js is shared/rules.ts: its exports, as the global `rules`", () => {
  const page = vm.runInNewContext(`${require('../build/rules').rulesScript()};rules`);
  assert.deepStrictEqual(Object.keys(page).sort(), Object.keys(require('../shared/rules.ts')).sort());
  const used = (r) => JSON.stringify([r.JAM, r.RIFF, r.FILE_KEEP_MAX, r.EMOJI_PIC_MAX, r.SEND, r.REACTIONS]); // what the page reads (another realm's arrays: compared as JSON)
  assert.equal(used(page), used({ JAM, RIFF, FILE_KEEP_MAX, EMOJI_PIC_MAX, SEND, REACTIONS }));
});

test("smf.js's and jam-timeline.js's copies (smf.js is also a Node module) match rules.ts JAM", () => {
  const smf = require('../renderer/smf'); // .mid import and export
  assert.deepStrictEqual([smf.SMF_PPQ, smf.SMF_NOTES], [JAM.PPQ, JAM.NOTES]);
  assert.equal(value(src('jam-timeline.js'), /\bJAM_COLORS = (\[[^\]]*\])/).length, JAM.COLORS); // track colors 0–11
});

test("jam-pass.js's and pf-host's caps on the pieces a song plays are rules.js's JAM.SEGMENTS; pf-host's tracks JAM.TRACKS", () => {
  assert.equal(require('../renderer/jam-pass').PIECES, JAM.SEGMENTS);
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.equal(Number(cpp.match(/\+\+clips > (\d+)\) return "(\d+) clips at most"/)?.[1]), JAM.SEGMENTS);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)?.[1]), JAM.TRACKS);
});

test("people.js's name colors and fonts are rules.ts's keys", () => {
  const people = src('people.js');
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_COLORS = (\{[^}]*\})/)), NAME_COLORS);
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_FONTS = (\{[^}]*\})/)), NAME_FONTS);
});

// Values the page and main (or the stylesheet, or pf-host) each spell out: one exported copy where both can load it,
// else checked here
test("Export's cap is export-file.js's MAX; the jam heads' width is style.css's --head", () => {
  const RATE = value(src('jam.js'), /\bRATE = (\d+)/);
  assert.equal(vm.runInNewContext(src('jam-export.js').match(/\bEXPORT_MAX = ([^;]+);/)[1], { RATE }), require('../desktop/export-file').MAX);
  assert.equal(`${value(src('jam.js'), /\bHEAD_W = (\d+)/)}px`, src('style.css').match(/--head: (\d+px)/)[1]);
});

test("native-pick.js's GUITARS is pf-host's strip cap, BUFFERS presets.js's range; mixer.js's DAW steps are for DAWS it knows", () => {
  const { GUITARS, BUFFERS, DAWS } = require('../renderer/native-pick');
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.match(cpp, /list->size\(\) > Jam::MAX_TRACKS\) return "list must hold 1-(\d+) strips"/);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)[1]), GUITARS);
  // presets.js (the Worker imports it too) keeps a range: a scene's buffer outside BUFFERS opens at BUFFERS[0] (openArgs)
  assert.deepStrictEqual(value(src('presets.js'), /\bNATIVE = (\{[^}]*\})/).buffer, [Math.min(...BUFFERS), Math.max(...BUFFERS)]);
  const steps = vm.runInNewContext(`${src('mixer.js').match(/\bDAW_STEPS = (\(\(mac\) => \{[\s\S]*?\n\}\))\(DRIVER/)[1]}(false)`);
  const names = DAWS.map(([name]) => name);
  for (const k of Object.keys(steps)) assert.ok(names.includes(k), `${k} is in DAWS`);
});

test("every emoji in the picker's list (renderer/emoji.js) is one the servers take as a reaction, and the quick picks are in it", () => {
  const { reactionOk } = require('../shared/rules.ts');
  const all = require('../renderer/emoji').flatMap(([, list]) => list.split('|').map((s) => s.split(' ')[0]));
  assert.ok(all.length > 1500, `${all.length}`);
  assert.deepStrictEqual(
    all.filter((e) => !reactionOk(e)),
    []
  );
  assert.deepStrictEqual(
    REACTIONS.filter((e) => !all.includes(e)),
    []
  );
});

test("status: rules.js's DAW_NAMES are native-pick.js's DAWS (the only activities); statusOf keeps only valid parts", () => {
  const { DAW_NAMES, STATUS_MAX, statusOf } = require('../shared/rules.ts');
  assert.deepStrictEqual(
    DAW_NAMES,
    require('../renderer/native-pick').DAWS.map(([name]) => name)
  );
  assert.equal(src('index.html').match(/id="us-status" maxlength="(\d+)"/)[1], String(STATUS_MAX)); // the field's cap
  assert.deepStrictEqual(statusOf({ status: ' 🎸 tracking\nvocals‮ ', presence: 'idle', activity: 'Reaper' }), { status: '🎸 tracking vocals', presence: 'idle', activity: 'Reaper' });
  assert.deepStrictEqual(statusOf({ status: 5, presence: 'invisible', activity: 'chrome.exe' }), {}); // junk: left out
  assert.deepStrictEqual([statusOf(null), statusOf('x'), statusOf({ status: '   ' })], [{}, {}, {}]);
  assert.equal([...statusOf({ status: '𝄞'.repeat(200) }).status].length, STATUS_MAX); // capped by characters
});

// Read by script, so a message or IPC channel added on one side only fails here instead of doing nothing at run time.
const file = (f) => fs.readFileSync(path.join(__dirname, '..', f), 'utf8');
const names = (text, re) => new Set([...text.matchAll(re)].map((m) => m[1]));
const minus = (a, b) => [...a].filter((x) => !b.has(x)).sort();

test('both room servers handle the same socket messages, but for the declared differences', () => {
  const kinds = (f) => names(file(f), /msg\.t [!=]== '(\w+)'/g); // the message types each one's switch takes
  const dos = (f) => names(file(f), /(?:(?<!typeof )msg\.do [!=]== |case )'(\w+)'/g); // admin and jam requests
  const host = kinds('desktop/host.js'),
    worker = kinds('server/worker.ts');
  assert.ok(host.size > 15 && worker.has('join'), 'the patterns still find the switches');
  // worker only: drive (a room's Google Drive: status, link, unlink), and a jam take uploaded to it (do: 'uploaded')
  assert.deepStrictEqual({ host: minus(host, worker), worker: minus(worker, host) }, { host: [], worker: ['drive'] });
  assert.deepStrictEqual({ host: minus(dos('desktop/host.js'), dos('server/worker.ts')), worker: minus(dos('server/worker.ts'), dos('desktop/host.js')) }, { host: [], worker: ['uploaded'] });
});

test('IPC: every channel preload.js uses has a main-side handler, and every event main sends, a preload listener', () => {
  const preload = file('desktop/preload.js'),
    main = ['desktop/main.js', 'desktop/native-host.js', 'desktop/jam-files.js'].map(file).join('\n');
  const asks = names(preload, /(?:\bcall|ipcRenderer\.(?:invoke|send))\('([\w-]+)'/g);
  const handled = names(main, /\b(?:ipcMain|ipc)\.(?:handle|on)\('([\w-]+)'/g);
  const heard = names(preload, /ipcRenderer\.on\('([\w-]+)'/g);
  const sent = names(main, /\.(?:send|postMessage)\('([\w-]+)'/g);
  assert.ok(asks.size > 20 && sent.size > 4, 'the patterns still find the channels');
  assert.deepStrictEqual({ unhandled: minus(asks, handled), unused: minus(handled, asks) }, { unhandled: [], unused: [] });
  assert.deepStrictEqual({ unheard: minus(sent, heard), neverSent: minus(heard, sent) }, { unheard: [], neverSent: [] });
});

test("main.js's UPDATES is package.json's build.publish.url (electron-builder drops `build` from the packed copy)", () => {
  assert.equal(value(file('desktop/main.js'), /\bUPDATES = ('[^']*')/), require('../package.json').build.publish.url);
});

test("direction overrides (U+202A–202E, U+2066–2069) leave names (both servers' nameFrom) and files.js's file names alike", () => {
  const { nameFrom } = require('../shared/rules.ts');
  const unBidi = value(src('files.js'), /\bconst unBidi = (\(s\) => [^\n]+);/);
  assert.equal(nameFrom('ann‮gpj.exe'), 'ann gpj.exe');
  assert.equal(unBidi('photo‮gpj.exe'), 'photogpj.exe');
  for (let c = 0x2000; c <= 0x206f; c++) {
    // the same characters go in both
    const s = `a${String.fromCodePoint(c)}b`;
    assert.equal(unBidi(s) !== s, nameFrom(s) !== s, c.toString(16));
  }
  assert.equal(unBidi('‪‫‬‭‮⁦⁧⁨⁩'), '');
});

test('nonceOf: a short [\\w-] string echoed back to its sender, anything else none', () => {
  assert.deepEqual(nonceOf({ nonce: 'ab-12_x' }), { nonce: 'ab-12_x' });
  for (const nonce of [undefined, '', 'x'.repeat(65), '<b>', 5, { toString: 1 }]) assert.deepEqual(nonceOf({ nonce }), {});
});
