// Keybinds' pure helpers (renderer/keys.ts): a key press as an accelerator, which ones may be global, how they read, the
// quick switcher's ranking, and a MIDI pedal's messages.
const test = require('node:test');
const assert = require('node:assert');
const { comboOf, globalOk, MAC_TAKEN, comboText, fuzzy, rank, midiEvent, midiAction, midiText } = require('../renderer/keys.ts');

const key = (code, mods = {}) => ({ code, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods });

test('comboOf: a keydown as an Electron accelerator, ⌘ on a Mac and Ctrl elsewhere as CommandOrControl', () => {
  assert.equal(comboOf(key('KeyM', { ctrlKey: true, shiftKey: true }), false), 'CommandOrControl+Shift+M');
  assert.equal(comboOf(key('KeyM', { metaKey: true, shiftKey: true }), true), 'CommandOrControl+Shift+M');
  assert.equal(comboOf(key('KeyM', { ctrlKey: true }), true), 'Control+M'); // a Mac's Ctrl isn't ⌘
  assert.equal(comboOf(key('KeyM', { metaKey: true }), false), 'Super+M');
  assert.equal(comboOf(key('Digit1', { shiftKey: true }), false), 'Shift+1'); // the key, not the "!" it types
  assert.equal(comboOf(key('ArrowUp', { altKey: true }), false), 'Alt+Up');
  assert.equal(comboOf(key('Slash', { ctrlKey: true }), false), 'CommandOrControl+/');
  assert.equal(comboOf(key('F13'), false), 'F13');
  assert.equal(comboOf(key('Numpad5'), false), 'num5');
  assert.equal(comboOf(key('Space'), false), 'Space');
  assert.equal(comboOf(key('ShiftLeft', { shiftKey: true }), false), null); // a modifier alone: wait
  assert.equal(comboOf(key('Escape'), false), null);
  assert.equal(comboOf(key('F25'), false), null);
});

test('globalOk: known keys with a modifier besides Shift, or F13–F24 alone; what main.js accepts from the page', () => {
  for (const ok of ['CommandOrControl+Shift+M', 'Alt+F1', 'F13', 'Control+Alt+Space', 'Super+num5', 'Shift+F24']) assert.ok(globalOk(ok), ok);
  for (const no of ['M', 'Shift+M', 'Space', 'F5', 'Shift+F5', 'F12', 'CommandOrControl+Shift', 'Alt+Alt+M', 'Hyper+M', 'CommandOrControl+Ü', '', null, 42, 'CommandOrControl+F25'])
    assert.ok(!globalOk(no), String(no));
});

test("MAC_TAKEN: macOS's own combos as comboOf writes them, each one globalOk would let through", () => {
  for (const acc of MAC_TAKEN) assert.ok(globalOk(acc), acc); // else the dialog refuses it first and the entry is dead
  assert.ok(MAC_TAKEN.has(comboOf(key('Space', { metaKey: true }), true))); // ⌘Space: Spotlight
  assert.ok(MAC_TAKEN.has(comboOf(key('Digit3', { metaKey: true, shiftKey: true }), true))); // ⌘⇧3: screenshot
  assert.ok(MAC_TAKEN.has(comboOf(key('ArrowLeft', { ctrlKey: true }), true))); // ⌃←: Spaces
  assert.ok(!MAC_TAKEN.has(comboOf(key('KeyM', { metaKey: true, shiftKey: true }), true))); // ⌘⇧M: the dialog's suggestion stays free
});

test('comboText: Ctrl+Shift+M elsewhere, ⌘⇧M on a Mac; None for none', () => {
  assert.equal(comboText('CommandOrControl+Shift+M', false), 'Ctrl+Shift+M');
  assert.equal(comboText('CommandOrControl+Shift+M', true), '⌘⇧M');
  assert.equal(comboText('Alt+Up', true), '⌥↑');
  assert.equal(comboText('Alt+Down', false), 'Alt+↓');
  assert.equal(comboText(null, false), 'None');
});

test('fuzzy and rank: a prefix, then a word start, then a run, then scattered letters; no match is left out', () => {
  assert.equal(fuzzy('', 'general'), 0);
  assert.equal(fuzzy('xyz', 'general'), -1);
  assert.ok(fuzzy('gen', 'general') > fuzzy('gen', 'the-gen-room'));
  assert.ok(fuzzy('gen', 'the-gen-room') > fuzzy('gen', 'gxexnx'));
  assert.ok(fuzzy('mn', 'movie-night') > fuzzy('mn', 'mxxxxxxxn'), 'word starts beat scattered letters');
  assert.ok(fuzzy('Lounge', 'lounge') > 0, 'case-insensitive');
  const items = ['random', 'general', 'Riff 3', 'gear-talk', 'lounge'].map((label) => ({ label }));
  assert.deepStrictEqual(
    rank('g', items).map((x) => x.label),
    ['general', 'gear-talk', 'lounge']
  ); // prefixes (shorter first), then the rest
  assert.deepStrictEqual(rank('', items), items, 'an empty query keeps the list order');
  assert.deepStrictEqual(
    rank('r3', items).map((x) => x.label),
    ['Riff 3']
  );
  assert.deepStrictEqual(rank('zz', items), []);
});

test('midiEvent and midiAction: note on/off and CC ≥ 64 as a pedal down/up, bound by note or controller and channel', () => {
  assert.deepStrictEqual(midiEvent([0x90, 60, 100]), { id: 'n0:60', down: true });
  assert.deepStrictEqual(midiEvent([0x90, 60, 0]), { id: 'n0:60', down: false }); // note on at velocity 0 is a note off
  assert.deepStrictEqual(midiEvent([0x83, 60, 64]), { id: 'n3:60', down: false });
  assert.deepStrictEqual(midiEvent([0xb0, 64, 127]), { id: 'c0:64', down: true }); // a sustain pedal
  assert.deepStrictEqual(midiEvent([0xb0, 64, 63]), { id: 'c0:64', down: false });
  assert.deepStrictEqual(midiEvent([0xb9, 64, 64]), { id: 'c9:64', down: true });
  for (const other of [[0xf8], [0xfe], [0xc0, 5], [0xe0, 0, 64], [], null]) assert.equal(midiEvent(other), null, JSON.stringify(other)); // clock, sensing, program, bend
  const binds = { mute: 'c0:64', ptt: 'n0:60', play: 'n9:36' };
  assert.deepStrictEqual(midiAction([0xb0, 64, 127], binds), { action: 'mute', down: true });
  assert.deepStrictEqual(midiAction([0x80, 60, 0], binds), { action: 'ptt', down: false });
  assert.deepStrictEqual(midiAction([0x99, 36, 90], binds), { action: 'play', down: true });
  assert.equal(midiAction([0x90, 36, 90], binds), null, 'another channel');
  assert.equal(midiAction([0xb0, 65, 127], binds), null);
  assert.equal(midiAction([0xb0, 64, 127], undefined), null);
  assert.equal(midiText('c0:64'), 'CC 64');
  assert.equal(midiText('n9:36'), 'Note 36 (channel 10)');
  assert.equal(midiText(undefined), 'None');
});
