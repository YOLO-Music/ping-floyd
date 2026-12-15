// Checks the docs against the repo, so a rename or a deletion can't leave them pointing at nothing:
// (a) every linked `.md` and every backticked repo path in .claude/**/*.md, README.md and AGENTS.md exists: a path
//     under one of the repo's folders, a path to a source file (its folder may be gone: a rename), or a bare source file name like `rtc.js`, anywhere in the repo (a path may
//     start below the root, `engine/pf-host.cpp`; `*` and `<…>` match anything; userData, dist/ and the like aren't ours);
// (b) every backticked name that looks like code (`camelCase`, `fn()`, `obj.camelCase`) appears in the code.
//     history.md is left out of (a) and (b): it records what was, tools and names since removed included;
// (c) .claude/CLAUDE.md (loaded into every session) stays ≤ 12 KB, and no line of .claude/ passes 400 characters
//     (git merges by line: `node scripts/docs-wrap.js` splits long ones).
// `node scripts/check-docs.js` prints the problems (exit 1); ci.yml's `test` job runs it, not `npm test` (which runs
// in the release build too: a doc nit mustn't stop a release). check-docs.test.js, in `npm test`, is its self-test. No dependencies.
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const root = path.join(__dirname, '..');
const CLAUDE_MAX = 12 * 1024;
const LINE_MAX = 400;
const CODE = /\.(js|mjs|cjs|json|ya?ml|html|css|sh|cmd|cpp|h|toml|nsh|webmanifest)$|(^|\/)(Dockerfile|_headers)$/;
const SRC = /\.(js|mjs|cjs|md|cpp|h|html|css|sh|cmd)$/; // a bare name with one of these is a file of ours
const HISTORY = '.claude/notes/history.md';

// Names the docs use on purpose that aren't in our code, each described there as Chromium's or Electron's.
// Keep it short: a name here is unchecked forever.
const NOT_OURS = new Set([
  'jitterBufferTarget', 'playoutDelayHint', // RTCRtpReceiver's: why they can't lower delay (voice-call.md)
  'minBitrate', // "JS has no minBitrate" (voice-call.md)
  'getMediaAccessStatus', // Electron's systemPreferences (voice-call.md, mac-findings.md)
]);
// Paths that are ours but not in git: made at release, by a build or by whoever follows the doc
const NOT_TRACKED = ['changes/', '.claude/notes/mac-shots/', 'build/out/'];

function tracked() {
  return execFileSync('git', ['ls-files', '-z'], { cwd: root, encoding: 'utf8' }).split('\0').filter(Boolean);
}

const glob = (p) => new RegExp(`^${p.replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace(/<[^>]*>|\*/g, '[^/]*')}$`);

function checkAll({ files = tracked(), read = (f) => fs.readFileSync(path.join(root, f), 'utf8') } = {}) {
  const problems = [];
  const docs = files.filter((f) => (f.startsWith('.claude/') && f.endsWith('.md')) || f === 'README.md' || f === 'AGENTS.md');
  const dirs = new Set(files.flatMap((f) => f.split('/').slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join('/'))));
  const segs = new Set(files.flatMap((f) => f.split('/').slice(0, -1)));
  const words = new Set();
  for (const f of files) if (CODE.test(f)) for (const [w] of read(f).matchAll(/[\w$]+/g)) words.add(w);
  const all = [...files, ...dirs];
  // `p` names a file or folder: from the root, from the doc's folder, or as the end of a longer path
  const exists = (p, from) => {
    const clean = p.replace(/\/$/, '');
    const re = glob(clean);
    const tail = new RegExp(`/${re.source.slice(1)}`);
    const rel = path.posix.join(path.posix.dirname(from), clean);
    return all.some((f) => re.test(f) || tail.test(f) || f === rel);
  };

  for (const doc of docs) {
    const text = read(doc);
    const at = (i) => `${doc}:${text.slice(0, i).split('\n').length}`;
    for (const m of text.matchAll(/\]\(([^)\s#]+\.md)(#[^)]*)?\)/g)) {
      if (!/^[a-z]+:/.test(m[1]) && !exists(m[1], doc)) problems.push(`${at(m.index)}: link to a missing file ${m[1]}`);
    }
    const code = text.replace(/^```[\s\S]*?^```/gm, (b) => b.replace(/[^\n]/g, ' ')); // fenced blocks aren't names
    for (const m of code.matchAll(/(?<!`)`([^`\n]+(?:\n[^`\n]+)?)`(?!`)/g)) {
      const t = m[1].replace(/\s+/g, ' ').trim();
      const isPath = /^[\w.*<>-]+(\/[\w.*<>-]*)*$/.test(t) && !/^\.\w+$/.test(t)
        && (SRC.test(t) || (t.includes('/') && segs.has(t.split('/')[0]))); // a source file's path even when its folder is gone
      if (isPath) {
        if (doc !== HISTORY && !NOT_TRACKED.some((n) => t.startsWith(n)) && !exists(t, doc)) problems.push(`${at(m.index)}: no such file ${t}`);
        continue;
      }
      if (doc === HISTORY) continue;
      const id = t.match(/^(?:[\w$]+\.)*([a-z_$][\w$]*[A-Z][\w$]*|[a-z_$][\w$]*(?=\())(?:\([^()]*\))?$/);
      if (id && !words.has(id[1]) && !NOT_OURS.has(id[1])) problems.push(`${at(m.index)}: \`${t}\` is not in the code`);
    }
  }

  const claude = read('.claude/CLAUDE.md');
  if (Buffer.byteLength(claude) > CLAUDE_MAX) problems.push(`.claude/CLAUDE.md is ${Buffer.byteLength(claude)} bytes, over ${CLAUDE_MAX}: move details to a notes file`);
  for (const doc of docs.filter((d) => d.startsWith('.claude/'))) {
    read(doc).split('\n').forEach((l, i) => {
      if (l.length > LINE_MAX) problems.push(`${doc}:${i + 1}: ${l.length} characters, over ${LINE_MAX} (node scripts/docs-wrap.js)`);
    });
  }
  return problems;
}

if (require.main === module) {
  const problems = checkAll();
  for (const p of problems) console.error(p);
  console.log(problems.length ? `${problems.length} problem(s)` : 'docs ok');
  process.exit(problems.length ? 1 : 0);
}

module.exports = { checkAll };
