// The page loads shared/rules.ts as the global `rules` (build/rules.js); what it still spells out itself (Node-loaded
// files, CSS maps keyed by rules' names, pf-host's caps) is checked against it here.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { JAM, RIFF, FILE_KEEP_MAX, EMOJI_PIC_MAX, NAME_COLORS, NAME_FONTS, REACTIONS, SEND, nonceOf } = require('../shared/rules.ts');

const src = (f) => require('./classic')(f).replace(/\r\n/g, '\n'); // a Windows checkout has CRLF: the regexes below match \n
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

test('check-scripts noHtml: the HTML-from-a-string APIs, but not the word in a comment', () => {
  const { HTML_SINK } = require('../scripts/check-scripts');
  for (const bad of ['li.innerHTML = m.text', 'el.outerHTML = x', "p.insertAdjacentHTML('beforeend', s)", 'document.write(s)', 'document.writeln(s)']) assert.ok(HTML_SINK.test(bad), bad);
  assert.ok(!HTML_SINK.test('text.append(formatText(m.text)); // DOM nodes, never innerHTML'));
});
