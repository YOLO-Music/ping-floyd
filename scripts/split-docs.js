// Splits the one-file .claude/CLAUDE.md into a short CLAUDE.md (loaded into every session, ≤ BUDGET bytes) plus area
// notes in .claude/notes/, moving every line unchanged, by its section heading (and, in the sections listed below, by
// its start). Deterministic: the same CLAUDE.md always gives the same files.
// Usage: node scripts/split-docs.js [one-file CLAUDE.md]  (default .claude/CLAUDE.md, which it overwrites)
// To regenerate on a newer main: git checkout origin/main -- .claude/CLAUDE.md && node scripts/split-docs.js
// It stops, writing nothing, if an expected heading is missing, a heading or Key rule has no route (add one below),
// a line would be lost or duplicated, or CLAUDE.md would pass BUDGET. No dependencies.
const fs = require('fs');
const path = require('path');

const BUDGET = 12 * 1024;
const C = 'CLAUDE.md';
const MAP_HEAD = '## Notes map: read before you touch these files';
const TITLES = {
  'architecture.md': 'Architecture',
  'data.md': 'Where data lives',
  'voice-call.md': 'Voice, calls, screen share and camera',
  'mixer.md': 'The mixer and its strips',
  'native.md': 'The native guitar engine (pf-host) and effects',
  'jam.md': 'The jam room and playing together',
  'chat.md': 'Chat, rooms, people and admins',
  'accounts.md': 'Accounts',
  'release.md': 'Updates, deploys, CI, builds, signing and releases',
  'web.md': 'The web app, the room connection and the app shell',
  'tests.md': 'Tests and test sessions',
  'status.md': 'Status',
  'backlog.md': 'Backlog'
};
// [old section heading's start, where it and its lines go, [line start, where that line goes instead]..., strict].
// Every heading here must be in CLAUDE.md, and every `## ` heading in CLAUDE.md must be here. Key rules is strict:
// each rule is routed by name, so a new one stops the script instead of landing somewhere by accident.
const SECTIONS = [
  ['', C],
  [
    '## What the owner wants',
    C,
    [
      ['- **Release notes live in `CHANGELOG.md`**', 'release.md'],
      ['- **Stacked PRs**', 'release.md'],
      ['**Layout** (#231)', 'architecture.md']
    ]
  ],
  [
    '## Architecture',
    'architecture.md',
    [
      ...[
        'test/host.test.js',
        'scripts/e2e.js',
        'scripts/web-e2e.js',
        'scripts/e2e-lib.js',
        'scripts/smoke-packaged.js',
        'scripts/latency.js',
        'scripts/resources.js',
        'scripts/monitor-latency.js',
        'test/shared.test.js'
      ].map((s) => ['| `' + s + '`', 'tests.md']),
      ['| `.github/workflows/ci.yml`', 'release.md']
    ]
  ],
  ['## Where data lives', 'data.md'],
  [
    '## Key rules',
    C,
    [
      ...[
        'Only the lower member id',
        'Watchdog:',
        'SDP munge must touch',
        'Screen share uses',
        'Share sound**',
        'Watching a share**',
        'Camera**',
        'Clip that**',
        'Audio quality**',
        'Voice delay:',
        "Who's in voice",
        'Your own mix',
        'Voice channels**',
        'Join/leave sounds**',
        'Ring a friend into voice**'
      ].map((s) => ['- **' + s, 'voice-call.md']),
      ...[
        'Mixer:**',
        'The mixer runs without voice',
        'Windows lists one mic',
        'Add app (Windows 11)',
        'Listen / Solo / Mute',
        'Listen delay',
        'Mix rebuilds are queued',
        'Strip settings**',
        'Mixer keyboard',
        'Strip order**',
        'Scenes and strip presets',
        'Noise suppression**',
        'Strips: one kind'
      ].map((s) => ['- **' + s, 'mixer.md']),
      ...['Guitar track**', 'TONE3000**', 'Native guitar engine**', 'Windows audio (WASAPI)', 'Free effects**'].map((s) => ['- **' + s, 'native.md']),
      ...['Playing together**', 'Jam room (experimental)', 'Jam room on the servers', 'Jam engine**', 'Render (MIDI bounces)', 'Google Drive for jam audio', 'Scheduled jams**'].map((s) => [
        '- **' + s,
        'jam.md'
      ]),
      ...[
        'Images and GIFs in chat',
        'Files in chat',
        'Riffs in chat',
        'Admins**',
        'Your rooms**',
        'Profile pictures**',
        'Profiles**',
        'Status**',
        'Song chat**',
        'Notifications**',
        'Soundboard**',
        'Message tools**',
        'Emoji**',
        'Room emoji**',
        'Direct messages and rename',
        'Room settings and',
        'Room switcher**',
        'Password guessing:'
      ].map((s) => ['- **' + s, 'chat.md']),
      ['- **Accounts (optional', 'accounts.md'],
      ['- **macOS needs**', 'release.md'],
      ['- **Updates:**', 'release.md'],
      ['- **Deploys go out right away', 'release.md'],
      ...[
        '`renderer/` also runs in a plain browser',
        'The web app stays on the deployed',
        'Keybinds**',
        'Zoom**',
        'Room vs address',
        'Reconnect (seamless)',
        'The room server must answer a close'
      ].map((s) => ['- **' + s, 'web.md']),
      // safety-critical: stay in CLAUDE.md
      ...['Test copies must run with', 'No third-party code whose license', 'The relay must never crash', 'Beth easter egg'].map((s) => ['- **' + s, C]),
      ['- Render untrusted text', C],
      ['- The app window only shows our own page', C],
      ['- `chat.json` is written to', C]
    ],
    true
  ],
  [
    '## Commands',
    C,
    [
      ['Artifacts are named', 'release.md'],
      ['**Dependencies and actions:**', 'release.md'],
      ['**Type checking**', 'tests.md']
    ]
  ],
  ['## On Windows', 'tests.md'],
  ['## On a Mac', 'tests.md'],
  ['## Status', 'status.md'],
  ['## Backlog', 'backlog.md', [['- Releases:', 'release.md']]]
];

const N = (f) => '`.claude/notes/' + f + '`';
const MAP = [
  MAP_HEAD,
  "Notes files are not loaded automatically. Before you change an area's files, read its notes file in `.claude/notes/` (the details, and the rules learned the hard way, moved there from this file unchanged by `scripts/split-docs.js`).",
  `- New here, or a change that crosses areas: ${N('architecture.md')} (the folder layout and what each file does) and ${N('data.md')} (where data lives: storage keys, Durable Object tables, chat.json)`,
  `- Calls, voice, share sound, screen share, camera, Clip that, voice channels, ringing a friend (\`renderer/rtc.ts\`, \`sdp.ts\`, \`voice.ts\`, \`clip.ts\`, \`clip-ring.ts\`, \`desktop/main.ts\`'s share handler): ${N('voice-call.md')}`,
  `- The mixer and its strips, Listen, noise suppression, scenes (\`renderer/mixer.js\`, \`native-strip.js\`, \`presets.js\`, \`noise-gate.js\`, \`app-audio.js\`, the mix in \`mix.ts\` and \`native-mix.ts\`): ${N('mixer.md')}`,
  `- The native guitar engine, TONE3000, effects, WASAPI/ASIO, the guitar track (\`native/\`, \`desktop/native-host.ts\`, \`renderer/native-pick.ts\`, \`desktop/fx-install.ts\`): ${N('native.md')}`,
  `- The jam room, playing together, scheduled jams, Drive (\`renderer/jam*.js\`, \`together.ts\`, \`events.ts\`, \`clock.ts\`, \`mp3.ts\`, \`desktop/jam-files.ts\`, \`desktop/export-file.ts\`, \`server/drive.ts\`, the jam parts of \`server/worker.ts\`, \`desktop/host.ts\` and pf-host): ${N('jam.md')}`,
  `- Chat, files, riffs, emoji, people, status, profiles, admins, rooms (\`rooms.ts\`, \`connect.ts\`'s \`savedRooms\`, \`boot.js\`), notifications, soundboard (\`renderer/chat*.ts\`, \`files.ts\`, \`riff.ts\`, \`emoji.ts\`, \`people.ts\`, \`profiles.ts\`, \`dms.ts\`, \`me.ts\`, \`admin.ts\`, \`alerts.ts\`, \`soundboard.ts\`, \`shared/rules.ts\`): ${N('chat.md')}`,
  `- Accounts and synced settings (\`server/accounts.ts\`, the account code in the page): ${N('accounts.md')}`,
  `- Updates, deploys, CI, builds, mac signing and Info.plist, releases, dependencies (\`.github/\`, \`package.json\`'s \`build\`, \`desktop/main.ts\`'s updater, \`scripts/changelog.js\`, \`scripts/mac-sign*\`, \`server/\` deploys): ${N('release.md')}`,
  `- The web app on phones, the room connection and reconnect, keybinds, zoom (\`renderer/app.ts\`, \`connect.ts\`, \`index.html\`, \`shortcuts.ts\`, \`keys.ts\`, \`server/worker.ts\`): ${N('web.md')}`,
  `- The room protocol (both servers): ${N('protocol.md')}`,
  `- Tests, e2e, type checking, latency scripts, testing on Windows or a Mac (\`test/\`, \`*.test.js\`, \`scripts/e2e.js\`, \`web-e2e.js\`, \`e2e-lib.js\`, \`latency.js\`, \`monitor-latency.js\`, \`check-*.js\`, \`typecheck.js\`): ${N('tests.md')} (on a Mac also \`mac-test-plan.md\`, \`mac-findings.md\`)`,
  `- The Rust rewrite (not started: waits for the owner's go): ${N('rewrite.md')}; parity checklist: \`parity.md\``,
  `- What is verified and what isn't: ${N('status.md')}; ideas not started: ${N('backlog.md')}; why the rules exist: ${N('history.md')}`
];
const POINTERS = [
  '### More rules, each in full in its notes file',
  `- **Feature PRs never edit \`CHANGELOG.md\`**: each adds a \`changes/<branch-or-topic>.md\` fragment (plain words for the friends, never Beth); \`scripts/changelog.js\` writes the notes at release: ${N('release.md')}.`,
  `- **Stacked PRs** use \`gh stack\`; each PR in the stack is queued on its own, bottom first: ${N('release.md')}.`,
  `- **Password guessing:** 5 wrong passwords from one address lock it out for a minute; every per-address limit, lockout and ban keys on rules.js \`lockoutKey\` (a global IPv6 address by its /64): ${N('chat.md')}.`,
  `- **Only the lower member id starts a call**; the other side answers the offer (and the watchdog): ${N('voice-call.md')}.`,
  `- **SDP munge touches every Opus \`a=fmtp\` line, remote and local**: ${N('voice-call.md')}.`,
  `- **Screen share uses \`degradationPreference: 'maintain-resolution'\`**: ${N('voice-call.md')}.`,
  `- **macOS needs its Info.plist usage strings** (mic, camera, audio capture): ${N('release.md')}.`,
  `- **Deploys go out right away** (a deploy restarts every room; seamless reconnect keeps calls up, older apps reload and redial): ${N('release.md')}.`,
  `- **Never a path filter on required CI checks** (a filtered-out required check stays pending; \`ci.yml\`): ${N('release.md')}.`,
  `- **\`renderer/\` is the public web root: never put a secret or token there** (the web app serves it as is): ${N('architecture.md')}.`,
  `- **Account secrets** (the synced room passwords, admin keys and ownerKey are encrypted on the device; the key is never sent): ${N('accounts.md')} and ${N('data.md')}.`
];
const EXTRA = { '': MAP, '## Key rules': POINTERS }; // added to CLAUDE.md after that section's lines
const NOTE = 'Moved from `.claude/CLAUDE.md` by `scripts/split-docs.js`, text unchanged. Read the map in CLAUDE.md for which notes cover which files.';

// The non-blank lines of `old` and of `outputs` minus `added`, as multisets, must be equal: no line lost or duplicated.
function account(old, outputs, added) {
  const count = (lines) => lines.reduce((m, l) => m.set(l, (m.get(l) || 0) + 1), new Map());
  const got = count(
    Object.values(outputs)
      .flatMap((t) => t.split('\n'))
      .filter((l) => l.trim())
  );
  for (const a of added) {
    if (!got.get(a)) throw new Error(`added line missing from the output: ${a.slice(0, 80)}`);
    got.set(a, got.get(a) - 1);
  }
  const want = count(old.split('\n').filter((l) => l.trim()));
  const bad = [...new Set([...want.keys(), ...got.keys()])].filter((l) => (want.get(l) || 0) !== (got.get(l) || 0));
  if (bad.length) throw new Error(bad.map((l) => `line ${want.get(l) || 0}x in CLAUDE.md, ${got.get(l) || 0}x moved: ${l.slice(0, 100)}`).join('\n'));
}

// old CLAUDE.md text -> { outputs: { 'CLAUDE.md' | 'notes/<file>': text }, added: [lines this wrote that weren't in old] }
function split(old) {
  if (old.includes(MAP_HEAD)) throw new Error('CLAUDE.md is already split: git checkout origin/main -- .claude/CLAUDE.md first');
  // Parse into sections of lines, each remembering whether a blank line came before it.
  const sections = [{ head: null, key: '', lines: [] }];
  let blank = false;
  old.split('\n').forEach((text, i) => {
    if (text.trim() === '') {
      blank = true;
      return;
    }
    if (text.startsWith('## ')) {
      const def = SECTIONS.find(([k]) => k && text.startsWith(k));
      if (!def) throw new Error(`line ${i + 1}: unknown section "${text}": add it to SECTIONS in scripts/split-docs.js`);
      if (sections.some((s) => s.key === def[0])) throw new Error(`line ${i + 1}: section "${text}" appears twice`);
      sections.push({ head: text, key: def[0], lines: [] });
    } else sections[sections.length - 1].lines.push({ text, blank, n: i + 1 });
    blank = false;
  });
  const missing = SECTIONS.filter(([k]) => !sections.some((s) => s.key === k)).map(([k]) => k);
  if (missing.length) throw new Error(`expected heading(s) missing from CLAUDE.md: ${missing.join(', ')}`);

  // Route every line into (file, group); a group is a heading plus lines, in the old file's order.
  const files = {}; // file -> [{ head, lines: [{ text, blank }] }]
  const added = [];
  const groupOf = {};
  for (const sec of sections) {
    const [, home, routes = [], strict] = SECTIONS.find(([k]) => k === sec.key);
    const tableHead = sec.lines.filter((l) => l.text.startsWith('|')).slice(0, 2);
    const group = (file) => {
      const id = `${sec.key}|${file}`;
      if (groupOf[id]) return groupOf[id];
      const g = { head: sec.head, lines: [] }; // the old heading moves with its section
      if (file !== home) added.push((g.head = `## ${sec.head.slice(3).replace(/ \(.*\)$/, '')} (from CLAUDE.md)`));
      (files[file] = files[file] || []).push(g);
      return (groupOf[id] = g);
    };
    for (const l of sec.lines) {
      const r = routes.find(([s]) => l.text.startsWith(s));
      const file = r ? r[1] : strict ? null : home;
      if (!file) throw new Error(`line ${l.n}: no route for "${l.text.slice(0, 60)}": add it to ${sec.key}'s routes in scripts/split-docs.js`);
      const g = group(file);
      if (file !== home && !tableHead.includes(l) && l.text.startsWith('|') && !g.lines.length) {
        for (const h of tableHead) {
          g.lines.push({ text: h.text });
          added.push(h.text);
        }
      }
      g.lines.push(l);
    }
    if (EXTRA[sec.key]) {
      (files[C] = files[C] || []).push({ head: null, lines: EXTRA[sec.key].map((text, i) => ({ text, blank: i === 0 })) });
      added.push(...EXTRA[sec.key]);
    }
  }

  // Notes files get a title and a note; groups are separated by a blank line.
  const outputs = {};
  for (const file of Object.keys(files).sort()) {
    const parts = [];
    if (file !== C) {
      parts.push(`# ${TITLES[file]}`, '', NOTE, '');
      added.push(`# ${TITLES[file]}`, NOTE);
    }
    for (const g of files[file]) {
      if (g.head) parts.push(g.head);
      g.lines.forEach((l, i) => {
        if (l.blank && (i || !g.head) && parts.length && parts[parts.length - 1] !== '') parts.push('');
        parts.push(l.text);
      });
      parts.push('');
    }
    outputs[file === C ? C : `notes/${file}`] = parts.join('\n');
  }
  account(old, outputs, added);
  const size = Buffer.byteLength(outputs[C]);
  if (size > BUDGET) throw new Error(`CLAUDE.md would be ${size} bytes, over ${BUDGET}: route more to a notes file`);
  return { outputs, added };
}

if (require.main === module) {
  const dir = path.join(__dirname, '..', '.claude');
  const old = fs.readFileSync(process.argv[2] || path.join(dir, C), 'utf8');
  let outputs, added;
  try {
    ({ outputs, added } = split(old));
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
  for (const [f, text] of Object.entries(outputs)) {
    fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true });
    fs.writeFileSync(path.join(dir, f), text);
    console.log(`.claude/${f}: ${Buffer.byteLength(text)} bytes`);
  }
  const n = old.split('\n').filter((l) => l.trim()).length;
  console.log(
    `ok: ${Buffer.byteLength(old)} bytes, ${n} non-blank lines moved unchanged, each into exactly one file; ${added.length} lines added (titles, headings, table headers, the map, the pointers)`
  );
}

module.exports = { split, account, BUDGET, SECTIONS };
