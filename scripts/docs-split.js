// Splits the old one-file .claude/CLAUDE.md into a short CLAUDE.md (loaded into every session) plus area notes in
// .claude/notes/, moving every line unchanged, then checks it: the old file's non-blank lines, as a multiset, equal
// the new files' lines minus the lines this script adds (titles, headings, table headers, the map, the pointers).
// Usage: node scripts/docs-split.js [old-CLAUDE.md]  (default .claude/CLAUDE.md; an already-split file is refused)
// A line it doesn't know how to route stops it: add a route below. No dependencies.
const fs = require('fs');
const path = require('path');

const dir = path.join(__dirname, '..', '.claude');
const src = process.argv[2] || path.join(dir, 'CLAUDE.md');
const old = fs.readFileSync(src, 'utf8');
const MAP_HEAD = '## Notes map: read before you touch these files';
if (old.includes(MAP_HEAD)) {
  console.error(`${src} is already split. Pass the old one-file CLAUDE.md, e.g. git show <commit>:.claude/CLAUDE.md > old.md`);
  process.exit(1);
}

const C = 'CLAUDE.md';
const TITLES = {
  'architecture.md': 'Architecture', 'data.md': 'Where data lives', 'voice-call.md': 'Voice, calls, screen share and camera',
  'mixer.md': 'The mixer and its strips', 'native.md': 'The native guitar engine (pf-host) and effects',
  'jam.md': 'The jam room and playing together', 'chat.md': 'Chat, rooms, people and admins', 'accounts.md': 'Accounts',
  'release.md': 'Updates, deploys, CI, builds, signing and releases', 'web.md': 'The web app, the room connection and the app shell',
  'tests.md': 'Tests and test sessions', 'status.md': 'Status', 'backlog.md': 'Backlog',
};
// [old section heading's start, where it and its lines go, [line start, where that line goes instead, its heading there?]...,
//  strict: no default for its lines]. Key rules is strict: every rule is routed by name, so a new one can't land by accident.
const SECTIONS = [
  ['', C],
  ['## What the owner wants', C],
  ['## Architecture', 'architecture.md', [
    ['| `host.test.js`', 'tests.md'], ['| `scripts/e2e.js`', 'tests.md'], ['| `scripts/web-e2e.js`', 'tests.md'],
    ['| `scripts/latency.js`', 'tests.md'], ['| `scripts/monitor-latency.js`', 'tests.md'],
    ['| `scripts/linux-docker/`', 'tests.md'], ['| `shared.test.js`', 'tests.md'],
    ['| `.github/workflows/ci.yml`', 'release.md'],
  ]],
  ['## Where data lives', 'data.md'],
  ['## Key rules', C, [
    ...['Only the lower member id', 'Watchdog:', 'SDP munge must touch', 'Screen share uses', 'Share sound**', 'Camera**',
      'Clip that**', 'Audio quality**', 'Voice delay:', 'Who\'s in voice', 'Your own mix', 'Voice channels**',
      'Join/leave sounds**'].map((s) => ['- **' + s, 'voice-call.md']),
    ...['Mixer:**', 'The mixer runs without voice', 'Windows lists one mic', 'Add app (Windows 11)', 'Listen / Solo / Mute',
      'Listen delay', 'Mix rebuilds are queued', 'Strip settings**', 'Mixer keyboard', 'Strip order**', 'Scenes and strip presets',
      'Noise suppression**', 'Strips: one kind'].map((s) => ['- **' + s, 'mixer.md']),
    ...['Guitar track**', 'TONE3000**', 'Native guitar engine**', 'Windows audio (WASAPI)', 'Free effects**']
      .map((s) => ['- **' + s, 'native.md']),
    ...['Playing together**', 'Jam room (experimental)', 'Jam room on the servers', 'Jam engine**', 'Render (MIDI bounces)',
      'Google Drive for jam audio'].map((s) => ['- **' + s, 'jam.md']),
    ...['Images and GIFs in chat', 'Files in chat', 'Riffs in chat', 'Admins**', 'Your rooms**', 'Profile pictures**', 'Profiles**',
      'Song chat**', 'Notifications**', 'Soundboard**', 'Message tools**', 'Direct messages and rename', 'Room settings and',
      'Room switcher**'].map((s) => ['- **' + s, 'chat.md']),
    ['- **Accounts (optional', 'accounts.md'],
    ['- **macOS needs**', 'release.md'], ['- **Updates:**', 'release.md'], ['- **Deploys go out right away', 'release.md'],
    ...['`renderer/` also runs in a plain browser', 'The web app stays on the deployed', 'Keybinds**', 'Zoom**', 'Room vs address',
      'Reconnect (seamless)', 'The room server must answer a close'].map((s) => ['- **' + s, 'web.md']),
    // safety-critical: stay in CLAUDE.md
    ...['Test copies must run with', 'No third-party code whose license', 'The relay must never crash', 'Password guessing:', 'Beth easter egg'].map((s) => ['- **' + s, C]),
    ['- Render untrusted text', C], ['- The app window only shows our own page', C], ['- `chat.json` is written to', C],
  ], true],
  ['## Commands', C, [['Artifacts are named', 'release.md'], ['**Dependencies and actions:**', 'release.md']]],
  ['## On Windows', 'tests.md'],
  ['## On a Mac', 'tests.md'],
  ['## Status', 'status.md'],
  ['## Backlog', 'backlog.md', [['- Releases:', 'release.md']]],
];

const N = (f) => '`.claude/notes/' + f + '`';
const MAP = [
  MAP_HEAD,
  'Notes files are not loaded automatically. Before you change an area\'s files, read its notes file in `.claude/notes/` (the details, and the rules learned the hard way, moved there from this file unchanged by `scripts/docs-split.js`).',
  `- New here, or a change that crosses areas: ${N('architecture.md')} (what each file does) and ${N('data.md')} (where data lives: storage keys, Durable Object tables, chat.json)`,
  `- Calls, voice, share sound, screen share, camera, Clip that, voice channels (\`renderer/rtc.js\`, \`sdp.js\`, \`voice.js\`, \`clip.js\`, \`clip-ring.js\`, \`main.js\`'s share handler): ${N('voice-call.md')}`,
  `- The mixer and its strips, Listen, noise suppression, scenes (\`renderer/mixer.js\`, \`native-strip.js\`, \`presets.js\`, \`noise-gate.js\`, \`app-audio.js\`, the mix in \`rtc.js\`): ${N('mixer.md')}`,
  `- The native guitar engine, TONE3000, effects, WASAPI/ASIO, the guitar track (\`native-monitor/\`, \`native-host.js\`, \`renderer/native-pick.js\`, \`fx-install.js\`): ${N('native.md')}`,
  `- The jam room, playing together, Drive (\`renderer/jam*.js\`, \`together.js\`, \`clock.js\`, \`mp3.js\`, \`jam-files.js\`, \`export-file.js\`, \`server/drive.js\`, the jam parts of \`server/worker.js\`, \`host.js\` and pf-host): ${N('jam.md')}`,
  `- Chat, files, riffs, people, profiles, admins, rooms (\`app.js\`'s room switcher and \`savedRooms\`, \`boot.js\`), notifications, soundboard (\`renderer/chat.js\`, \`files.js\`, \`riff.js\`, \`people.js\`, \`admin.js\`, \`alerts.js\`, \`soundboard.js\`, \`rules.js\`): ${N('chat.md')}`,
  `- Accounts and synced settings (\`server/accounts.js\`, the account code in the page): ${N('accounts.md')}`,
  `- Updates, deploys, CI, builds, mac signing and Info.plist, releases, dependencies (\`.github/\`, \`package.json\`'s \`build\`, \`main.js\`'s updater, \`scripts/changelog.js\`, \`scripts/mac-sign*\`, \`server/\` deploys): ${N('release.md')}`,
  `- The web app on phones, the room connection and reconnect, keybinds, zoom (\`renderer/app.js\`, \`index.html\`, \`shortcuts.js\`, \`keys.js\`, \`server/worker.js\`): ${N('web.md')}`,
  `- Tests, e2e, latency scripts, testing on Windows or a Mac (\`*.test.js\`, \`scripts/e2e.js\`, \`web-e2e.js\`, \`latency.js\`, \`monitor-latency.js\`, \`check-*.js\`, \`linux-docker/\`): ${N('tests.md')} (on a Mac also \`mac-test-plan.md\`, \`mac-findings.md\`)`,
  `- What is verified and what isn't: ${N('status.md')}; ideas not started: ${N('backlog.md')}; why the rules exist: ${N('history.md')}`,
];
const POINTERS = [
  '### More rules, each in full in its notes file',
  `- **Only the lower member id starts a call**; the other side answers the offer (and the watchdog): ${N('voice-call.md')}.`,
  `- **SDP munge touches every Opus \`a=fmtp\` line, remote and local**: ${N('voice-call.md')}.`,
  `- **Screen share uses \`degradationPreference: 'maintain-resolution'\`**: ${N('voice-call.md')}.`,
  `- **macOS needs its Info.plist usage strings** (mic, camera, audio capture): ${N('release.md')}.`,
  `- **Deploys go out right away** (a deploy restarts every room; seamless reconnect keeps calls up, older apps reload and redial): ${N('release.md')}.`,
  `- **Never a path filter on required CI checks** (a filtered-out required check stays pending; \`ci.yml\`): ${N('release.md')}.`,
  `- **\`renderer/\` is the public web root: never put a secret or token there** (the web app serves it as is): ${N('architecture.md')}.`,
  `- **Account secrets** (the synced room passwords, admin keys and ownerKey are encrypted on the device; the key is never sent): ${N('accounts.md')} and ${N('data.md')}.`,
];
const EXTRA = { '': MAP, '## Key rules': POINTERS }; // added to CLAUDE.md after that section's lines
const NOTE = 'Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`, text unchanged. Read the map in CLAUDE.md for which notes cover which files.';

// Parse the old file into sections of lines, each remembering whether a blank line came before it.
const sections = [];
let cur = { head: null, key: '', lines: [] };
sections.push(cur);
let blank = false;
old.split('\n').forEach((text, i) => {
  if (text.trim() === '') { blank = true; return; }
  if (text.startsWith('## ')) {
    const def = SECTIONS.find(([k]) => k && text.startsWith(k));
    if (!def) throw new Error(`line ${i + 1}: unknown section "${text}": add it to SECTIONS`);
    cur = { head: text, key: def[0], lines: [] };
    sections.push(cur);
  } else cur.lines.push({ text, blank, n: i + 1 });
  blank = false;
});

// Route every line into (file, group); a group is a heading plus lines, in the old file's order.
const files = {}; // file -> [{ head, headAdded, lines: [{ text, blank }] }]
const added = []; // every line this script wrote that wasn't in the old file
const groupOf = {};
for (const sec of sections) {
  const [, home, routes = [], strict] = SECTIONS.find(([k]) => k === sec.key);
  const tableHead = sec.lines.filter((l) => l.text.startsWith('|')).slice(0, 2);
  const group = (file, head) => {
    const id = `${sec.key}|${file}|${head || ''}`;
    if (groupOf[id]) return groupOf[id];
    const g = { head: null, lines: [] };
    if (file === home) g.head = sec.head; // the old heading moves with its section
    else {
      g.head = head || `## ${sec.head.slice(3).replace(/ \(.*\)$/, '')} (from CLAUDE.md)`;
      added.push(g.head);
    }
    (files[file] = files[file] || []).push(g);
    return (groupOf[id] = g);
  };
  for (const l of sec.lines) {
    const r = routes.find(([s]) => l.text.startsWith(s));
    const file = r ? r[1] : strict ? null : home;
    if (!file) throw new Error(`line ${l.n}: no route for "${l.text.slice(0, 60)}": add it to ${sec.key}'s routes`);
    const g = group(file, r && r[2]);
    if (file !== home && !tableHead.includes(l) && l.text.startsWith('|') && !g.lines.length) {
      for (const h of tableHead) { g.lines.push({ text: h.text }); added.push(h.text); }
    }
    g.lines.push(l);
  }
  if (EXTRA[sec.key] && files[C]) {
    const g = { head: null, lines: EXTRA[sec.key].map((text, i) => ({ text, blank: i === 0 })) };
    files[C].push(g);
    added.push(...EXTRA[sec.key]);
  }
}

// Write. Notes files get a title and a note; groups are separated by a blank line.
const out = {};
for (const [file, groups] of Object.entries(files)) {
  const parts = [];
  if (file !== C) { parts.push(`# ${TITLES[file]}`, '', NOTE, ''); added.push(`# ${TITLES[file]}`, NOTE); }
  for (const g of groups) {
    if (g.head) parts.push(g.head);
    g.lines.forEach((l, i) => { if (l.blank && (i || !g.head) && parts.length && parts[parts.length - 1] !== '') parts.push(''); parts.push(l.text); });
    parts.push('');
  }
  const target = file === C ? path.join(dir, C) : path.join(dir, 'notes', file);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, parts.join('\n'));
  out[file] = target;
}

// Check: read the files back; their non-blank lines minus the added ones must be exactly the old file's non-blank lines.
const count = (lines) => lines.reduce((m, l) => m.set(l, (m.get(l) || 0) + 1), new Map());
const oldLines = old.split('\n').filter((l) => l.trim());
const newLines = Object.values(out).flatMap((f) => fs.readFileSync(f, 'utf8').split('\n')).filter((l) => l.trim());
const moved = count(newLines);
for (const a of added) {
  if (!moved.get(a)) throw new Error(`added line missing from the output: ${a.slice(0, 80)}`);
  moved.set(a, moved.get(a) - 1);
}
const want = count(oldLines);
const bad = [...new Set([...want.keys(), ...moved.keys()])].filter((l) => (want.get(l) || 0) !== (moved.get(l) || 0));
const words = (lines) => lines.join(' ').split(/\s+/).filter(Boolean).length;
const movedCount = newLines.length - added.length;
console.log(`old ${path.relative(process.cwd(), src)}: ${Buffer.byteLength(old)} bytes, ${oldLines.length} non-blank lines, ${words(oldLines)} words`);
for (const [file, f] of Object.entries(out)) console.log(`  ${path.relative(process.cwd(), f)}: ${fs.statSync(f).size} bytes`);
console.log(`new: ${newLines.length} non-blank lines, ${words(newLines)} words = ${movedCount} moved lines + ${added.length} added lines (${words(added)} words: titles, headings, table headers, the map, the pointers)`);
if (bad.length) {
  for (const l of bad) console.error(`MISMATCH (old ${want.get(l) || 0}, moved ${moved.get(l) || 0}): ${l.slice(0, 100)}`);
  process.exit(1);
}
if (words(newLines) - words(added) !== words(oldLines)) throw new Error('word counts differ');
console.log(`ok: every old line is in exactly one new file (${oldLines.length} lines, ${words(oldLines)} words moved unchanged)`);
