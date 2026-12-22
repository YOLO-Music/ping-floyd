// Writes the *.json beside it: today's TypeScript helpers run on generated and edge-case inputs. The Rust ports in src/
// must give the same answers (the fixture tests beside each port). Run it against a checkout of `main`, from that checkout's root, then commit:
//   node <this file> [path to its renderer/]      (Node 22.6+, which runs the .ts as is)
// A TS change on main means regenerating; the diff shows what has to be ported.
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';

const src = resolve(process.argv[2] ?? 'renderer');
const out = fileURLToPath(new URL('./', import.meta.url));
mkdirSync(out, { recursive: true });
const load = (f) => import(pathToFileURL(resolve(src, f)).href);
const save = (name, data) => writeFileSync(out + name + '.json', JSON.stringify(data) + '\n');
const plain = (v) => JSON.parse(JSON.stringify(v ?? null)); // what a JSON fixture holds: undefined gone, -0 → 0

// a seeded generator (mulberry32): the same fixtures every run
let seed = 20261216;
const rnd = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (lo, hi) => lo + Math.floor(rnd() * (hi - lo + 1));
const pick = (a) => a[int(0, a.length - 1)];
const chance = (p) => rnd() < p;

// ---- clock
{
  const { clockOf, beatFrom } = await load('clock.ts');
  const samples = [{ in: [], out: clockOf([]) }];
  for (let i = 0; i < 80; i++) {
    const s = Array.from({ length: int(1, 6) }, () => {
      const c = int(0, 100000) + (chance(0.3) ? 0.5 : 0),
        rtt = chance(0.1) ? -int(1, 50) : int(0, 400) + (chance(0.3) ? 0.25 : 0);
      return { c, s: c + int(-5000, 5000) + rtt / 2, r: c + rtt };
    });
    samples.push({ in: s, out: clockOf(s) });
  }
  const beats = [];
  for (let i = 0; i < 120; i++) {
    const bpm = pick([60, 90, 100, 120, 128, 140, 200, 240, 37.5, 72.25, int(40, 240)]);
    const at = int(0, 1e6),
      period = 60000 / bpm,
      k = int(-3, 40);
    const t = pick([at + k * period, at + k * period + 1e-10, at + k * period - 1e-10, at + k * period + 0.001, at + int(-2000, 90000), at]);
    beats.push({ in: [at, bpm, t], out: beatFrom(at, bpm, t) });
  }
  save('clock', plain({ clockOf: samples, beatFrom: beats }));
}

// ---- keys
{
  const K = await load('keys.ts');
  const codes = [
    ...'Space Enter Tab Backspace Delete Insert Home End PageUp PageDown ArrowUp ArrowDown ArrowLeft ArrowRight Minus Equal BracketLeft BracketRight Backslash Semicolon Quote Comma Period Slash Backquote Pause ScrollLock PrintScreen'.split(' '),
    'KeyA', 'KeyZ', 'Key1', 'Keya', 'KeyAB', 'Digit0', 'Digit9', 'Digit10', 'Numpad0', 'Numpad7', 'NumpadAdd', 'Numpad12', 'F1', 'F9', 'F10', 'F12', 'F13', 'F24', 'F25', 'F0', 'F01', 'F100',
    'Escape', 'ShiftLeft', 'ControlLeft', 'MetaLeft', 'AltRight', 'CapsLock', 'ContextMenu', '', 'space', 'IntlBackslash', 'Dead'
  ];
  const combos = [];
  for (const code of codes)
    for (let m = 0; m < 16; m += code.length % 3 === 0 ? 1 : 5)
      for (const mac of [false, true]) {
        const e = { code, metaKey: !!(m & 1), ctrlKey: !!(m & 2), altKey: !!(m & 4), shiftKey: !!(m & 8) };
        combos.push({ in: [e, mac], out: K.comboOf(e, mac) });
      }
  const accs = new Set(['', 'F13', 'F24', 'F12', 'F25', 'Shift+F13', 'Shift+A', 'Ctrl+A', 'Alt+A', 'Alt+Alt+A', 'CommandOrControl+Shift+M', 'Shift+Control+x', 'A+B', '+', 'A', 'a', 'Super+num5', 'Alt+Up', 'Alt+', 'Shift+Shift+F13', 'Super+F1', 'Control+Alt+Delete', 'CommandOrControl+`', 'Alt+Scrolllock', 'Alt+ScrollLock', 'num10', 'Alt+num3', 'alt+A', 'F13+F14']);
  for (const c of combos) if (c.out) accs.add(c.out);
  for (const a of K.MAC_TAKEN) accs.add(a);
  const globals = [...accs].map((a) => ({ in: a, out: K.globalOk(a) }));
  const texts = [];
  for (const a of [...accs, null]) for (const mac of [false, true]) texts.push({ in: [a, mac], out: K.comboText(a, mac) });
  const names = ['Mixer', 'Mic check', 'mixer settings', 'Jam room', 'general', '#general', 'ñandú room', 'Étude', 'a-b_c d', 'x', '', '  ', 'song: Blue Monday', '🎸 guitar', 'amp 🎸 amp', 'The Quick Brown Fox', 'Voice 1', 'voice-2', 'voice_3', 'dev@host.name'];
  const queries = ['', ' ', 'm', 'mix', 'mx', 'mic c', 'jam', 'room', 'rm', 'g', 'ñ', 'e', 'é', '🎸', '🎸a', 'guitar', 'tqbf', 'v1', 'v 2', 'general', '#', '@', '-', 'zzz', 'MIX', 'b c', 'host'];
  const fuzzies = [];
  for (const q of queries) for (const t of names) fuzzies.push({ in: [q, t], out: K.fuzzy(q, t) });
  const ranks = queries.map((q) => ({ in: [q, names], out: K.rank(q, names.map((label, i) => ({ label, i }))).map((x) => x.i) }));
  const midis = [];
  const msgs = [[0x90, 60, 100], [0x90, 60, 0], [0x80, 60, 64], [0x91, 61, 1], [0xb0, 64, 127], [0xb0, 64, 63], [0xb0, 64, 64], [0xb5, 7, 0], [0xe0, 0, 0], [0xf8], [0x90], [0x90, 60], [], [0x9f, 127, 127], [300, 5, 5], [-112, 3, 3], [0xb0, 0, 64]];
  const binds = { rec: 'n0:60', mute: 'c0:64', play: 'n1:61', other: 'c5:7' };
  for (const m of msgs) midis.push({ in: m, event: K.midiEvent(m), action: K.midiAction(m, binds), none: K.midiAction(m, {}) });
  const midiTexts = [null, '', 'n0:60', 'c0:64', 'n1:61', 'c15:127', 'n9', 'x', 'c:5', 'n3:'].map((id) => ({ in: id, out: K.midiText(id) }));
  save('keys', plain({ comboOf: combos, globalOk: globals, comboText: texts, macTaken: [...K.MAC_TAKEN], fuzzy: fuzzies, rank: ranks, midi: midis, midiBinds: Object.entries(binds), midiText: midiTexts }));
}

// ---- highlight
{
  const { Highlight } = await load('highlight.ts');
  const langs = ['js', 'ts', 'py', 'json', 'html', 'css', 'sh', 'ps', 'c', 'cpp', 'cs', 'java', 'go', 'rust', 'kotlin', 'swift', 'sql', 'lua', 'yaml', 'diff',
    'javascript', 'jsx', 'mjs', 'cjs', 'typescript', 'tsx', 'python', 'xml', 'svg', 'htm', 'bash', 'shell', 'zsh', 'console', 'powershell', 'ps1', 'pwsh', 'h', 'c++', 'cc', 'hpp', 'csharp', 'c#', 'golang', 'rs', 'kt', 'yml', 'patch',
    'JS', 'Rust', 'PYTHON', 'text', 'plain', '', 'constructor', 'toString', '__proto__', 'unknown'];
  const snippets = [
    '',
    'const x = 42; // the answer\nfunction foo(a, b) { return `t ${a}` + "s\\"q" + \'z\'; }\nclass Bar extends Baz {}\n/* block\ncomment */ let n = 0xFF_aa + 1.5e-3;',
    'def greet(name):\n    """doc\nstring"""\n    @decorator.x\n    return f"hi {name}" # tail\nprint(None, True, 3.14)',
    '{"a": 1, "b": [true, false, null], "c": {"d": "e"}, "f g": "h"}',
    '<!-- c --><div class="a" id=\'b\' data-x=1>text &amp; <br/></div>\n<svg:rect x="1"/>',
    '@media (max-width: 600px) {\n  .a, #b:hover { color: #fff; margin: -1.5px 0 .5em; width: 100% !important }\n}\n/* c */',
    '#!/bin/bash\nif [ -z "$X" ]; then echo ${HOME}/a $1 $@ # note\nfi\nexport PATH="a:b" # c\necho a#b',
    '<# block #>\nfunction Get-Thing { param($a) $x = Get-ChildItem -Path "C:\\" ; if ($a) { Write-Host \'hi\' } } # c',
    '#include <stdio.h>\nint main(void) {\n  /* c */ char *s = "a\\n"; printf("%d", 0x1F); return NULL; // x\n}\nstruct Foo { unsigned long x; };',
    "SELECT a, count(*) FROM t WHERE b = 'x' AND c IN (1,2) -- c\nGROUP BY a /* b */ ORDER BY a DESC LIMIT 10;\nselect * from T",
    'local t = {1, 2.5, "a", \'b\'}\n-- comment\n--[[ long\ncomment ]]\nfunction f(x) return [[str\ning]] end',
    '# comment\nname: value\nlist:\n  - item: true\n  - key.sub-x: "q" # c\n\tnested: no\nplain # not comment\nurl: http://x#y\n- a: 1',
    '@@ -1,3 +1,3 @@\n context\n-removed line\n+added line\n+++ b/file\n--- a/file\n',
    'fn main() { let x: Vec<i32> = vec![1, 2]; println!("{}", x.len()); } // c\nimpl Foo { pub fn new() -> Self { Self {} } }',
    'package main\nfunc main() { defer f(); var s string = "a"; go run(1) }',
    'unterminated "string\nnext line `tpl\nstill',
    'a "b" \'c\' `d` /* e */ // f\n# g -- h <!-- i --> $j ${k} @l',
    'ünïcödé "ß" 日本語 // 🎸 comment\nlet 名前 = 1 🎸 "emoji 🎸 string"',
    'CRLF line\r\n// comment\r\nfoo: bar\r\n+ added\r\n',
    '  indented: yes\n    - deep: 1\n- - x: 1\n-\tkey: 2',
    'if(x){y()}else{Z.w(1)}\nFoo(Bar(1), baz (2))\nTRUE true True NULL null',
    '1 12 1_000 0x 0xZ 1.5 1. .5 1e5 1E+5 1e 07 1.2.3 a1 _1 $1',
    '\\\\ \\" \\\' " \\',
    '.a{b:c} .d:hover{} a::before{} x{y: 1px;z: -.5}'
  ];
  // random soup of syntax characters, so no rule is only tested on tidy input
  const alphabet = ['"', "'", '`', '/', '*', '#', '-', '$', '@', '<', '>', '!', ':', '{', '}', '(', ')', '\n', ' ', '\t', '\\', '=', '.', '0', '1', 'a', 'B', 'if', 'true', 'x_y', 'select', '--', '//', '/*', '*/', '<!--', '-->', '<#', '#>', '[[', ']]', '+', '@@', 'é', ';', ','];
  const soups = Array.from({ length: 12 }, () => Array.from({ length: int(5, 40) }, () => pick(alphabet)).join(''));
  const cases = [];
  for (const lang of langs) for (const code of [...snippets, ...soups]) cases.push({ in: [code, lang], out: Highlight.tokens(code, lang) });
  for (const code of snippets.slice(0, 6)) cases.push({ in: [code, null], out: Highlight.tokens(code, null) });
  save('highlight', plain(cases));
}

// ---- emoji
{
  const text = readFileSync(resolve(src, 'emoji.ts'), 'utf8');
  const EMOJI = new Function(text.replace(/^const EMOJI[^=]*=/m, 'const EMOJI =').replace(/^if \(typeof module.*$/m, 'return EMOJI;') + '')();
  save('emoji_list', EMOJI);
  // chat-send.ts, "emoji: the picker … and : suggestions": loadEmoji's flatMap, emojiFind, emojiSuggestions, emojiQuery
  const code = (name) => name.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
  const list = EMOJI.flatMap(([group, l]) =>
    l.split('|').map((s) => {
      const name = s.slice(s.indexOf(' ') + 1);
      return { e: s.slice(0, s.indexOf(' ')), name, group, code: code(name) };
    })
  );
  const room = [{ name: 'party', pic: 'data:image/png;base64,AAA' }, { name: 'joy_cat', pic: 'data:image/gif;base64,BBB' }, { name: 'fire2', pic: 'x' }];
  const roomList = room.map((x) => ({ e: `:${x.name}:`, name: x.name, group: 'This room', code: x.name, pic: x.pic }));
  const find = (q) => {
    const all = [...roomList, ...list];
    return [...all.filter((x) => x.code.startsWith(q)), ...all.filter((x) => !x.code.startsWith(q) && x.code.includes(`_${q}`))];
  };
  const suggest = (text) => {
    const typed = /(?:^|\s):([\w+-]{2,})$/.exec(text)?.[1];
    if (!typed) return null;
    return find(typed.toLowerCase().replace(/[^a-z0-9]+/g, '_')).slice(0, 8).map((x) => ({ text: `${text.slice(0, -typed.length - 1)}${x.e} `, label: x.pic ? '' : x.e, pic: x.pic ?? null, help: `:${x.code}:` }));
  };
  const query = (v) => v.trim().toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
  const names = list.filter((x, i) => /[^A-Za-z0-9 ]/.test(x.name) || i % 7 === 0).map((x) => [x.name, x.code]);
  names.push(...['', ' ', '_', 'a  b', 'Å', 'ñ-ñ', '!!!', 'A_B', '--a--', 'São Tomé & Príncipe', 'ÀÉÎÕÜ', 'ǆ', 'ﬁ'].map((n) => [n, code(n)]));
  const queries = ['jo', 'joy', 'fire', 'cat', 'face_with', 'party', 'fi', 'heart', 'thumbs', 'flag_', 'a', 'x', 'sao', 'zzzz', 'o', '1', 'united', '_', 'joy_cat'];
  const finds = queries.map((q) => ({ in: q, out: find(q).map((x) => x.e) }));
  const texts = ['hello :jo', ':fi', 'a :joy', 'x:joy', ':j', ':joy:', 'hi :party', ':Fire', '  :fire', ':+1', ':heart-eyes', ':a_b', ':face with', 'text :FACE_WITH_TEARS', ':sao', ':\u00e9\u00e9', 'ab :', ':', '', ':joy\n', 'line\n:joy', ':thumbs+'];
  const suggestions = texts.map((t) => ({ in: t, out: suggest(t) }));
  const queryCases = ['', '  Fire ', 'Face With', 'a--b', '_x_', 'ÉCLAIR', '1 2', '!!'].map((v) => ({ in: v, out: query(v) }));
  save('emoji', plain({ room: room.map((x) => [x.name, x.pic]), names, finds, suggestions, queryOf: queryCases, count: list.length }));
}

// ---- beth
{
  const B = await load('beth.ts');
  const beth = [
    'beth is gay', 'beths gay', "beth's so gay", 'beth = gay', 'gay beth', 'Beth Is GAAAY', 'beth izzz gay', 'beth is so very totally gay', 'bethgay', 'beth gay', 'beth\tis\tgay', 'beth is gayyy!', 'beth is gayer', 'ergay beth', 'gay bethany', 'beth’s gay', 'beth=gay', 'beth =gay', 'beth is not gay', 'elizabeth is gay', 'beth super gay', 'beth  hella  mega gay', 'gaybeth', 'gay  beth', 'BETH IS SO GAY', 'beth\nis gay', 'beth is\u00a0gay', 'beth is gay.', 'hi beth is gay lol', 'beth sooo extremely really gay', 'beth s gay', 'beth iz gay', 'ṃbeth is gay', 'beth is\u2003gay', '', 'hello'
  ];
  const choco = ['chocolate milk', 'Choco Milk', 'chocolate-milk', 'chocomilk', 'choccy miwkies', 'choccy-miwkies', 'choccymiwkies', 'chocolates milk', 'achocolate milk', 'chocolate milky', 'chocolate  -  milk', 'CHOCOLATE\nMILK', 'chocomilks', 'chocolatemilk', 'choco milk!', 'milk chocolate', ''];
  const norms = ['Hello, World!', "Don't Stop", 'don’t stop', '  So   Cool!!  ', 'ＦＵＬＬ width', 'ﬁne ﬂow', 'café', 'ÇA va', '日本語 text', 'a_b-c.d', '', '   ', '!!!', 'x1y2', '²³', 'İstanbul', 'ΣΑΣ', '🎸 guitar', 'tab\tnew\nline', 'e\u0301', 'Å'];
  const squeezes = ['sooo cool', 'aaa', 'a b', 'ab', '', 'ééé', '🎸🎸🎸', 'a\n\nb', 'x\r\r\ry', '1112', 'aAaA', ' ', '   ', '\u2028\u2028'];
  const phrasesSets = [[], ['so cool'], ['cool', 'so cool'], ['so cool', 5, null, 'cool'], ['hello world'], ['dont stop'], ['sooo cool'], ['a b']];
  const eeTexts = ['sooo  Cool!!', 'so cool', 'COOL', 'cooler', 'say hello, world', "don't stop me", 'Dont Stop', 'a  b', 'aab b', '', 'nothing here', 'so... cool', 'sooo cooool', 'It is cool.'];
  const hits = [];
  for (const t of eeTexts) for (const p of phrasesSets) hits.push({ in: [t, p], out: B.eeHit(t, p) });
  const fxSets = [[], ['sparkle'], ['a', 'b'], ['a', 'b', 'c', 'd']];
  const effects = [];
  for (const t of [...beth.slice(0, 6), ...choco.slice(0, 5), 'so cool', 'beth is gay chocolate milk', 'sooo cool chocolate milk', 'hi']) for (const p of [[], ['so cool']]) for (const fx of fxSets) effects.push({ in: [t, p, fx], out: B.chatEffects(t, p, fx) });
  const seeds = [0, 1, 7, 42, 12345, -1, 2 ** 31, 2 ** 32 + 5, 1.7e12, 1700000000000, 3.5, -2.5, 4294967295, 1e15];
  const names = ['', 'a', 'Beth', 'beth', 'Ping Floyd', 'ñandú', '日本語', '🎸', 'x'.repeat(40), 'Aaron', 'Alice', 'Bob', 'Carol', 'Dave', 'Eve', 'Mallory', 'Trent'];
  const faces = [];
  for (const s of seeds) for (const n of names) faces.push({ in: [s, n], out: B.babyFace(s, n) });
  for (let i = 0; i < 150; i++) {
    const n = `user${i}`,
      s = int(0, 2 ** 40);
    faces.push({ in: [s, n], out: B.babyFace(s, n) });
  }
  save('beth', plain({
    beth: beth.map((t) => ({ in: t, out: B.BETH.test(t) })),
    choco: choco.map((t) => ({ in: t, out: B.CHOCO.test(t) })),
    eeNorm: norms.map((t) => ({ in: t, out: B.eeNorm(t) })),
    squeeze: squeezes.map((t) => ({ in: t, out: B.squeeze(t) })),
    eeHit: hits,
    chatEffects: effects,
    babyFace: faces
  }));
}

// ---- presets
{
  const P = await load('presets.ts');
  const uuid = () => 'xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx'.replace(/x/g, () => '0123456789abcdef'[int(0, 15)]);
  // long strings are ASCII (and any emoji sits early): a cut through a surrogate pair is the one case the port doesn't match
  const str = (max) => pick(['', 'a', 'Mic 1', 'Guitar', 'ñandú', '日本語', 'x'.repeat(max - 1), 'y'.repeat(max), 'z'.repeat(max + 5), 'q'.repeat(max * 3), '🎸 amp', '  padded  ', 'a-b_c', 'with space', 'bad key!', 'tab\there']);
  const num = (lo, hi) => pick([lo, hi, (lo + hi) / 2, lo - 1, hi + 1, lo - 1000, hi + 1000, int(lo, hi) + 0.25, int(lo, hi) + 0.5, Math.round(rnd() * 100) / 7, 0, -0.5, 2.5]);
  const maybe = (f) => (chance(0.8) ? f() : pick([undefined, null, 'x', 7, true, [], {}]));
  const eq = () => (chance(0.7) ? { low: num(-15, 15), mid: num(-15, 15), freq: num(0, 12000), high: num(-15, 15), hp: pick([0, 80, 120, 60, '80', null, undefined]) } : pick([{}, { low: 0, mid: 0, high: 0, hp: 0 }, { hp: 80 }, { low: 0.2 }, null, [], 'eq', { low: 'x', freq: 'y' }]));
  const native = () => ({ type: maybe(() => pick(['asio', 'wasapi', 'x'.repeat(50)])), device: maybe(() => str(200)), output: maybe(() => str(200)), buffer: maybe(() => num(0, 400)), shared: maybe(() => chance(0.5)), extra: 1 });
  const input = () => {
    const o = {};
    const add = (k, f) => chance(0.8) && (o[k] = maybe(f));
    add('id', () => pick(['dev-1', 'dev-2', uuid(), str(200)]));
    add('label', () => pick(['Mic 1', 'Scarlett', 'Built-in', str(200)]));
    add('app', () => (chance(0.15) ? pick(['Spotify', 'Chrome', str(200)]) : ''));
    add('name', () => str(24));
    add('color', () => pick(['#fff', 'red', str(12)]));
    add('type', () => (chance(0.4) ? 'guitar' : pick(['', 'bass', null])));
    add('key', () => pick(['rack-1', 'a_b-C', 'bad key!', 'k'.repeat(64), 'k'.repeat(80), '', 'ñ', uuid()]));
    add('gain', () => num(0, 8));
    add('channel', () => pick([null, num(0, 63), 0, 1, 63, 64, -1, 1.5, 2.5]));
    add('threshold', () => num(-100, 0));
    add('trim', () => num(-24, 24));
    add('pan', () => num(-1, 1));
    add('ns', () => pick(['off', 'standard', 'strong', 'x', 1]));
    add('nsMusic', () => pick(['off', 'standard', 'strong', 'x', null]));
    for (const k of ['muted', 'send', 'music', 'gate', 'agc', 'recordDry', 'vocal']) add(k, () => pick([true, false, 1, 'true']));
    if (chance(0.5)) o.native = chance(0.9) ? native() : pick([null, [], 'x', 5]);
    if (chance(0.5)) o.eq = eq();
    if (chance(0.2)) o.solo = true; // never kept
    if (chance(0.1)) o.listen = true;
    return o;
  };
  const scene = () => ({
    id: chance(0.9) ? uuid() : pick(['x', 5, null, 'ABCDEF01-0000-0000-0000-000000000000', '00000000-0000-0000-0000-00000000000']),
    name: pick(['Gig', '  Rehearsal  ', '', ' ', 'n'.repeat(50), '日本語', 'Scene 2']),
    at: pick([0, 1e12, -5, 1.6, 1e21, 1.5e22, 123456789.5, 'x', null, undefined]),
    inputs: chance(0.9) ? Array.from({ length: pick([0, 1, 2, 3, 5, 25, 30]) }, () => (chance(0.9) ? input() : pick([null, 5, 'x', [], {}]))) : pick([null, {}, 'x']),
    ...(chance(0.3) && { protect: pick([true, false, 1, 'x']) })
  });
  const preset = () => ({ id: chance(0.9) ? uuid() : 'bad', name: pick(['Vocal', ' Guitar ', '', 'p'.repeat(50)]), at: pick([0, 5, 1e12, -1]), strip: chance(0.9) ? input() : pick([null, [], 'x', {}]) });
  const lists = (make, count) => {
    const res = [];
    for (let i = 0; i < count; i++) {
      const items = Array.from({ length: pick([0, 1, 2, 5, 14, 30]) }, () => make());
      if (items.length > 1 && chance(0.3)) items.push(JSON.parse(JSON.stringify(pick(items)))); // a repeated id
      res.push(pick([JSON.stringify(items), JSON.stringify(items), JSON.stringify(items), 'not json', '', '{"a":1}', 'null', '[1,2]', ' [] ']));
    }
    return res;
  };
  const eqs = Array.from({ length: 40 }, () => plain(eq()));
  const inputs = Array.from({ length: 60 }, () => plain(input())).concat([{}, null, 5, 'x', [], { eq: { low: 1 } }, { type: 'guitar', native: { type: 'asio', buffer: 100.5 } }].map(plain));
  const scenes = Array.from({ length: 40 }, () => plain(scene()));
  const presets = Array.from({ length: 40 }, () => plain(preset()));
  const sceneTexts = lists(scene, 16),
    presetTexts = lists(preset, 16);
  // saved things to build the rest from
  const goodScenes = P.scenesFrom(JSON.stringify(scenes));
  const goodPresets = P.presetsFrom(JSON.stringify(presets));
  const goneIds = Array.from({ length: 12 }, uuid);
  const goneTexts = [JSON.stringify(goneIds), JSON.stringify([...goneIds, ...goneIds.slice(0, 3), 'x', 5, null]), '[]', '', 'bad', null, JSON.stringify(Array.from({ length: 130 }, uuid)), JSON.stringify(goneIds.slice(0, 4))];
  const gu = [];
  for (const a of goneTexts) for (const b of goneTexts.slice(0, 3)) gu.push({ in: [a, b], out: P.goneUnion(a, b) });
  const lus = [];
  for (let i = 0; i < 24; i++) {
    const kind = pick(['scenes', 'stripPresets', 'other']);
    const mk = () => JSON.stringify(kind === 'scenes' ? pick([goodScenes, scenes]).slice(0, int(0, 6)) : pick([goodPresets, presets]).slice(0, int(0, 12)));
    const remote = pick([mk(), mk(), null, '', 'bad']),
      local = pick([mk(), mk(), undefined]);
    const gone = chance(0.5) ? [] : [...goodScenes, ...goodPresets].slice(0, int(0, 8)).map((x) => x.id);
    lus.push({ in: [remote, local ?? null, kind, gone], out: P.listUnion(remote, local, kind, gone) });
  }
  let n = 0;
  const newKey = () => `k${++n}`;
  const recalls = [];
  for (const scene of goodScenes) {
    const mics = pick([[], [{ deviceId: 'dev-1', label: 'Mic 1' }], [{ deviceId: 'new-id', label: 'Scarlett' }, { deviceId: 'dev-2', label: 'Built-in' }], [{ deviceId: 'x', label: '' }]]);
    const opt = { mics, lowOk: chance(0.5), appsOk: chance(0.5) };
    n = 0;
    recalls.push({ in: [plain(scene), opt], out: P.recallScene(scene, { ...opt, newKey }) });
  }
  const devices = [];
  for (const i of inputs.slice(0, 60)) for (const mics of [[], [{ deviceId: 'dev-1', label: 'Mic 1' }], [{ deviceId: 'a', label: 'Scarlett' }, { deviceId: 'b', label: 'Built-in' }, { deviceId: 'c', label: '' }]]) devices.push({ in: [P.inputOf(i) ?? {}, mics], out: P.deviceFor(P.inputOf(i) ?? {}, mics) });
  const onto = [];
  for (let i = 0; i < 60; i++) {
    const preset = pick(goodPresets),
      live = plain({ ...input(), ...(chance(0.5) && { type: 'guitar' }), ...(chance(0.3) && { solo: true, level: 0.5 }) });
    n = 0;
    onto.push({ in: [live, plain(preset)], out: P.presetOnto(live, preset, newKey) });
  }
  const bare = [{ strip: { type: 'guitar', key: 'r1', gain: 2, name: 'x' } }, { strip: { trim: 3 } }, { strip: { pan: 0.5 } }, { strip: { gain: 1 } }, { strip: { key: 'k', type: 'guitar' } }];
  for (const preset of bare)
    for (const live of [{ type: 'guitar', key: 'old', pan: 0.3, gain: 1 }, { pan: 1, trim: 5, key: 'v' }, { app: 'x' }, {}, { type: 'guitar' }]) {
      n = 0;
      onto.push({ in: [live, preset], out: P.presetOnto(live, preset, newKey) });
    }
  const fits = [];
  for (const p of [...goodPresets.slice(0, 8), ...bare]) for (const i of inputs.slice(0, 12)) fits.push({ in: [plain(p), i ?? {}], out: P.presetFits(p, i ?? {}), low: P.lowOf(p) });
  save('presets', plain({
    eqOf: eqs.map((e) => ({ in: e, out: P.eqOf(e) ?? null, on: P.eqOn(e) })),
    inputOf: inputs.map((i) => ({ in: i, out: P.inputOf(i) })),
    sceneOf: scenes.map((s) => ({ in: s, out: P.sceneOf(s) })),
    presetOf: presets.map((p) => ({ in: p, out: P.presetOf(p) })),
    scenesFrom: sceneTexts.map((t) => ({ in: t, out: P.scenesFrom(t) })),
    presetsFrom: presetTexts.map((t) => ({ in: t, out: P.presetsFrom(t) })),
    goneFrom: goneTexts.map((t) => ({ in: t, out: P.goneFrom(t) })),
    goneUnion: gu,
    listUnion: lus,
    mixSig: Array.from({ length: 24 }, () => {
      const ins = Array.from({ length: pick([0, 1, 3, 25, 26]) }, () => plain(input()));
      const protect = pick([true, false, undefined, 1, null]);
      return { in: [ins, protect ?? null], out: P.mixSig(ins, protect), sceneInputs: P.sceneInputs(ins) };
    }),
    presetFrom: inputs.slice(0, 80).flatMap((i) => [true, false].map((looks) => ({ in: [i, looks], out: P.presetFrom(i ?? {}, looks) }))),
    recallScene: recalls,
    deviceFor: devices,
    presetOnto: onto,
    presetFits: fits,
    limits: { SCENES_MAX: P.SCENES_MAX, PRESETS_MAX: P.PRESETS_MAX, SCENES_CHARS: P.SCENES_CHARS, PRESETS_CHARS: P.PRESETS_CHARS, GONE_MAX: P.GONE_MAX }
  }));
}
// ---- pics (chat::media)
{
  const P = await load('pics.ts');
  const hosts = ['x.io', 'www.Example.com', 'giphy.com', 'www.giphy.com', 'media2.giphy.com', 'i.giphy.com', 'i.imgur.com', 'imgur.com', 'tenor.com', 'www.tenor.com', 'media.tenor.com', 'c.tenor.com', 'static.klipy.com', 'preview.redd.it', 'i.redd.it', 'v.redd.it', 'cdn.discordapp.com', 'encrypted-tbn0.gstatic.com', 'lh3.googleusercontent.com', 'pbs.twimg.com', 'images.unsplash.com', 'www.youtube.com', 'youtu.be', 'open.spotify.com', 'artist.bandcamp.com', 'notgiphy.com', 'thing.gfycat.com', 'redgifs.com'];
  const paths = ['/a.png', '/a.PNG', '/a.jpg', '/a.jpeg', '/a.gif', '/a.webp', '/a.avif', '/a.svg', '/page', '/', '/ii/abc/def.webp', '/gifs/cat-dance-AbCdEfGh12', '/stickers/AbCdEfGh12/', '/gifs/short', '/abc_1.gifv', '/a-b.gifv', '/x.mp4', '/x.webm', '/view/x-123.gif', '/images', '/media/Fx1', '/photo-1', '/watch'];
  const queries = ['', '?ww=320&hh=200', '?ww=12.5&hh=0', '?ww=6000&hh=10', '?format=mp4', '?gq=%20party%20', '?ww=&hh=abc', '?q=tbn:x'];
  const links = [];
  for (let i = 0; i < 500; i++) links.push(`${pick(['https', 'https', 'https', 'http', 'HTTPS'])}://${chance(0.05) ? 'u:p@' : ''}${pick(hosts)}${pick(paths)}${pick(queries)}`);
  links.push('nope', 'https://', 'https://x.io/' + 'a'.repeat(600) + '.gif', 'https://tenor.com/' + 'a'.repeat(600));
  const seps = [' ', '\n', ', ', ' (see ', '). ', ' look '];
  const texts = Array.from({ length: 150 }, () => Array.from({ length: int(0, 7) }, () => pick(seps) + pick(links) + pick(['', '.', ')', '!?', '"'])).join('') + pick(['', ' hello', '  ']));
  const round = (p) => p && { ...p, w: Math.round(p.w), h: Math.round(p.h) }; // the port rounds a fractional size hint
  save('pics', plain({
    imageOf: links.map((l) => ({ in: l, out: round(P.imageOf(l)) })),
    imagesIn: texts.map((t) => ({ in: t, out: P.imagesIn(t).map(round) })),
    previewHost: hosts.map((h) => ({ in: h.toLowerCase(), out: P.PREVIEW_HOST.test(h.toLowerCase()) }))
  }));
}
console.log('fixtures written to', out);
