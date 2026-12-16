// Makes renderer/emoji.ts, the emoji picker's list, from Unicode's emoji-test.txt (its names are CLDR's short names):
//   curl -O https://unicode.org/Public/emoji/15.0/emoji-test.txt && node scripts/emoji-data.js emoji-test.txt
// Fully-qualified emoji only, no skin-tone variants (they'd double the file). 15.0: what Windows 11 and macOS draw.
const fs = require('fs');
const path = require('path');

const groups = [];
for (const line of fs.readFileSync(process.argv[2], 'utf8').split('\n')) {
  const group = /^# group: (.+)/.exec(line)?.[1];
  if (group && group !== 'Component') groups.push([group.trim(), []]);
  const m = /; fully-qualified\s+# (\S+) E[\d.]+ (.+)/.exec(line);
  if (m && groups.length && !/[\u{1F3FB}-\u{1F3FF}]/u.test(m[1])) groups.at(-1)[1].push(`${m[1]} ${m[2].trim()}`);
}
const list = groups.filter(([, e]) => e.length).map(([g, e]) => [g, e.join('|')]);
fs.writeFileSync(
  path.join(__dirname, '..', 'renderer', 'emoji.ts'),
  `// The emoji picker's list (chat.js loads it when first needed): [group, "emoji name|emoji name|…"].
// From Unicode's emoji-test.txt 15.0 (the CLDR short names), © Unicode, Inc., Unicode License v3
// (https://www.unicode.org/license.txt). Made by scripts/emoji-data.js: don't edit by hand.
const EMOJI: [string, string][] = ${JSON.stringify(list)};
if (typeof module !== 'undefined') module.exports = EMOJI;
`
);
console.log(list.map(([g, e]) => `${g}: ${e.split('|').length}`).join('\n'));
