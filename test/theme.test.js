// The themes (renderer/theme.js THEMES, their tokens in renderer/tokens.css): every text, muted, link and button pair is
// readable (4.5:1, High contrast 7:1), and a picked accent is moved until it is too.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const { THEMES, LIGHT_THEMES, ACCENTS, contrastOf, accentTokens } = require('../renderer/theme.js');

const css = fs.readFileSync(path.join(__dirname, '../renderer/tokens.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
// the custom properties of the rule whose selector list starts with sel
function block(sel) {
  const at = css.indexOf(`${sel}`);
  assert.ok(at >= 0, sel);
  const body = css.slice(css.indexOf('{', at) + 1, css.indexOf('}', at));
  return Object.fromEntries([...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}
const dark = block(':root, [data-scheme="dark"] {');
const light = { ...dark, ...block('[data-scheme="light"], :root[data-theme="aubergine"]'), ...block('[data-scheme="light"] { --accent') };
// --header and --channel-name are optional (unset: --text and --muted, style.css)
const tokens = (t) => {
  const v = { ...(LIGHT_THEMES.includes(t) ? light : dark), ...(t === 'dark' || t === 'light' ? {} : block(`[data-theme="${t}"] {`)) };
  return { '--header': v['--text'], '--channel-name': v['--muted'], ...v };
};
const themes = Object.keys(THEMES).filter((t) => t !== 'system'); // Dark or Light
const hex = /^#[0-9a-f]{6}$/;

// what each theme must pass: [foreground, background]
const PAIRS = [
  ['--text', '--bg'],
  ['--text', '--bg-2'],
  ['--text', '--bg-3'],
  ['--text', '--input'],
  ['--muted', '--bg'],
  ['--muted', '--bg-2'],
  ['--muted', '--bg-3'],
  ['--text-2', '--bg-2'],
  ['--header', '--bg'],
  ['--header', '--bg-2'],
  ['--channel-name', '--bg-2'],
  ['--link', '--bg'],
  ['--accent-text', '--bg'],
  ['#ffffff', '--accent'] // a button's label
];
const ratio = (v, a, b) => contrastOf(a.startsWith('#') ? a : v[a], v[b]);

test('every theme: text, muted, link and button at 4.5:1 or more (High contrast: 7:1, and its lines too)', () => {
  for (const t of themes) {
    const v = tokens(t),
      min = t === 'contrast' ? 7 : 4.5;
    for (const k of ['--bg', '--bg-3']) assert.match(v[k], hex, `${t} ${k}: theme.js reads it`);
    for (const [a, b] of PAIRS) {
      assert.match(v[b], hex, `${t} ${b}`);
      assert.ok(ratio(v, a, b) >= min, `${t}: ${a} on ${b} is ${ratio(v, a, b).toFixed(2)}:1`);
    }
    if (t === 'contrast') for (const k of ['--line', '--line-2']) assert.ok(contrastOf(v[k], v['--bg-2']) >= 7, `${t}: ${k}`);
  }
});

test("Aubergine's purple rail and sidebar: their text and focus ring", () => {
  const v = { ...light, ...block(':root[data-theme="aubergine"] :is(.rail, .sidebar), [data-theme="aubergine"] > .theme-side {') };
  for (const bg of ['--bg-2', '--bg-3', '--hover', '--panel-2'])
    for (const fg of ['--text', '--muted', '--text-2', '--link', '--led-green-text', '--led-amber-text']) assert.ok(ratio(v, fg, bg) >= 4.5, `${fg} on ${bg}`);
  assert.ok(ratio(v, '--focus', '--bg-2') >= 3);
});

test('a picked accent is darkened or lightened until it passes on every theme', () => {
  for (const t of themes) {
    const v = tokens(t),
      min = t === 'contrast' ? 7 : 4.5;
    for (const a of [...Object.values(ACCENTS), '#ffff00', '#000080', '#808080', '#ffffff', '#000000']) {
      const k = accentTokens(a, v['--bg'], LIGHT_THEMES.includes(t), min);
      assert.ok(contrastOf('#ffffff', k['--accent']) >= min, `${t} ${a}: button`);
      assert.ok(contrastOf(k['--link'], v['--bg']) >= min, `${t} ${a}: link`);
    }
  }
  // one that already passes is kept as it is
  assert.strictEqual(accentTokens('#1164a3', '#ffffff', true, 4.5)['--link'], '#1164a3');
});
