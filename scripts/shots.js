// npm run shots: the README's screenshots, into docs/screenshots. Runs the web e2e with SHOTS into a temp folder (its
// made-up people, chat, Low latency strips and song: nothing from this computer) and copies the chosen ones over.
// Needs what npm run e2e:web needs (Chrome, server/ npm install). PF_PORT_OFFSET passes through.
const path = require('path'),
  fs = require('fs'),
  os = require('os');
const { spawnSync } = require('child_process');
const OUT = path.join(__dirname, '..', 'docs', 'screenshots');
const PICK = {
  // the web e2e's file → the README's
  'web-0b-chat-computer.png': 'chat.png',
  'web-3c-call-dock-computer.png': 'call.png',
  'web-5h-mixer-readme-computer.png': 'mixer.png',
  'web-10b-jam-timeline-computer.png': 'jam.png',
  'web-3-voice-tab.png': 'phone.png',
  'web-4b-user-settings-computer.png': 'settings.png',
  'web-12a-person-card-computer.png': 'person.png'
};
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-shots-'));
const run = spawnSync(process.execPath, [path.join(__dirname, 'web-e2e.js')], { stdio: 'inherit', env: { ...process.env, SHOTS: tmp } });
fs.mkdirSync(OUT, { recursive: true });
const missing = [];
for (const [from, to] of Object.entries(PICK)) {
  const f = path.join(tmp, from);
  if (!fs.existsSync(f)) {
    missing.push(from);
    continue;
  }
  fs.copyFileSync(f, path.join(OUT, to));
  console.log(`${to}  ${Math.round(fs.statSync(f).size / 1024)} KB`);
}
fs.rmSync(tmp, { recursive: true, force: true });
if (missing.length) console.error(`Not saved by the web e2e: ${missing.join(', ')}`);
// a failed check still leaves good pictures; say so, but only missing ones fail this
if (run.status) console.error(`The web e2e exited ${run.status}: look at its FAIL lines before committing the pictures.`);
process.exit(missing.length ? 1 : 0);
