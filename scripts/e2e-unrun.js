// Which e2e checks never PASSed: every check name in scripts/e2e.js and scripts/web-e2e.js (read as text: e2e.js loads
// Electron), against the PASS/FAIL/SKIP lines of logs. `node scripts/e2e-unrun.js [log ...] [--ci]`: the logs given, and
// with --ci (or no log given) the latest CI ones: ci.yml's e2e-linux and web-e2e artifacts on main, and native-mac.yml's
// latest finished run's log (its e2e.log is printed there, not uploaded). Prints what never passed, by file and by
// whether it needs pf-host (the native and jam recording groups, which the Linux CI skips), then what only FAILed.
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');

const FILES = ['e2e.js', 'web-e2e.js'];

// From the start of a `${` hole's code (i just past `${`) to just past its closing `}`: strings, comments and nested
// templates skipped. shortcut: no regex literals (none hold a brace or quote in a check name's hole today).
function skipHole(src, i) {
  for (let depth = 0; i < src.length; i++) {
    const c = src[i];
    if (c === '"' || c === "'") i = skipString(src, i).end - 1;
    else if (c === '`') i = readTemplate(src, i).end - 1;
    else if (c === '/' && src[i + 1] === '*') i = src.indexOf('*/', i + 2) + 1;
    else if (c === '/' && src[i + 1] === '/') i = src.indexOf('\n', i);
    else if (c === '{') depth++;
    else if (c === '}' && depth-- === 0) return i + 1;
  }
  return i;
}
const ESC = { n: '\n', t: '\t', r: '\r', 0: '\0' };
function skipString(src, i) {
  // '…' or "…" at i: its text and the index past it
  const q = src[i];
  let s = '';
  for (i++; i < src.length && src[i] !== q; i++) s += src[i] === '\\' ? (ESC[src[++i]] ?? src[i]) : src[i];
  return { parts: [s], end: i + 1 };
}
function readTemplate(src, i) {
  // `…` at i: its text split at the holes, and the index past it
  const parts = [''];
  for (i++; i < src.length && src[i] !== '`'; i++) {
    if (src[i] === '\\') parts[parts.length - 1] += ESC[src[++i]] ?? src[i];
    else if (src[i] === '$' && src[i + 1] === '{') {
      i = skipHole(src, i + 2) - 1;
      parts.push('');
    } else parts[parts.length - 1] += src[i];
  }
  return { parts, end: i + 1 };
}

// Every check(name, …) in src as { parts: the name's literal text between holes, line, onlyFail: its ok is `false` (a
// catch block's report) }. The search goes on past each name, so a name's own "check (…" isn't taken for a call.
function checkNames(src) {
  const out = [],
    re = /(?<![\w$.])check\s*\(\s*(['"`])/g;
  for (let m; (m = re.exec(src));) {
    const at = m.index + m[0].length - 1;
    const { parts, end } = m[1] === '`' ? readTemplate(src, at) : skipString(src, at);
    out.push({ parts, line: src.slice(0, at).split('\n').length, onlyFail: /^\s*,\s*false\b/.test(src.slice(end, end + 20)) });
    re.lastIndex = end;
  }
  return out;
}

const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
// A log line's name (what follows "PASS  ") matches a check when it starts with it, holes taking any text; the check
// helpers put two spaces (or nothing) between the name and its detail
const matcher = (parts) => new RegExp('^' + parts.map(esc).join('[^]*?') + '(?:  |\\s*$)');
const shown = (parts) => parts.join('*');

// Lines of src that need pf-host: in a function, those after its "SKIP … pf-host not built" return; then (repeated) a
// whole function called only from such lines. shortcut: top-level `function`s ending at a column-0 `}`; a check that an
// `if (native)` skips silently (anytimeChecks' guitar ones, midiChecks' bounce, share sound) counts as without pf-host:
// look at its line when one shows up there.
function pfHostLines(src) {
  const lines = src.split(/\r?\n/),
    fns = [],
    need = new Set();
  lines.forEach((l, k) => {
    const m = /^(?:async )?function (\w+)/.exec(l);
    if (m) fns.push({ name: m[1], from: k + 1, to: lines.length });
    else if (l === '}' && fns.length && fns.at(-1).to === lines.length) fns.at(-1).to = k + 1;
  });
  for (const f of fns) {
    for (let k = f.from; k <= f.to; k++)
      if (/SKIP .*pf-host not built/.test(lines[k - 1])) {
        for (let j = k; j <= f.to; j++) need.add(j);
        break;
      }
  }
  for (let grew = true; grew;) {
    grew = false;
    for (const f of fns) {
      if (need.has(f.from)) continue;
      const calls = [];
      lines.forEach((l, k) => {
        if (k + 1 !== f.from && new RegExp(`(?<![\\w$.])${f.name}\\(`).test(l)) calls.push(k + 1);
      });
      if (calls.length && calls.every((k) => need.has(k))) {
        for (let j = f.from; j <= f.to; j++) need.add(j);
        grew = true;
      }
    }
  }
  return need;
}

// PASS/FAIL/SKIP/KNOWN lines of a log (plain, or `gh run view --log`'s "job<TAB>step<TAB>time " prefix) as [status, name]
const results = (text) =>
  text
    .split(/\r?\n/)
    .map((l) => /^(?:[^\t]*\t[^\t]*\t\S+ )?(PASS|FAIL|SKIP|KNOWN)  (.+)$/.exec(l))
    .filter(Boolean)
    .map((m) => [m[1], m[2]]);

// Each check of each file with what its own logs said of it (logs[file]: a name both scripts use can't pass from the other's log)
function report(sources, logs) {
  return Object.entries(sources).map(([file, src]) => {
    const logLines = logs[file] ?? [];
    const host = pfHostLines(src),
      seen = new Map();
    for (const c of checkNames(src)) {
      const key = shown(c.parts),
        re = matcher(c.parts);
      const e = seen.get(key) ?? seen.set(key, { name: key, line: c.line, pfHost: host.has(c.line), onlyFail: c.onlyFail, pass: 0, fail: 0 }).get(key);
      for (const [status, name] of logLines) if (re.test(name)) status === 'PASS' ? e.pass++ : (status === 'FAIL' || status === 'KNOWN') && e.fail++; // KNOWN: a FAIL let through (e2e-lib.js)
    }
    return { file, checks: [...seen.values()] };
  });
}

function gh(args, opts = {}) {
  return execFileSync('gh', args, { encoding: 'utf8', maxBuffer: 1 << 28, ...opts });
}
// The latest CI logs into dir: each artifact's newest copy from a main run, the newest finished native-mac run's log
function fetchCi(dir) {
  const got = [];
  for (const name of ['e2e-linux', 'web-e2e']) {
    const a = JSON.parse(gh(['api', `repos/{owner}/{repo}/actions/artifacts?name=${name}&per_page=50`])).artifacts.find((x) => !x.expired && x.workflow_run.head_branch === 'main');
    if (!a) {
      got.push(`${name}: no artifact from main`);
      continue;
    }
    gh(['run', 'download', String(a.workflow_run.id), '-n', name, '-D', path.join(dir, name)]);
    got.push(`${name}: run ${a.workflow_run.id} (main ${a.workflow_run.head_sha.slice(0, 7)}, ${a.created_at})`);
  }
  const run = JSON.parse(gh(['run', 'list', '--workflow', 'native-mac.yml', '--limit', '20', '--json', 'databaseId,headBranch,headSha,conclusion,createdAt'])).find(
    (r) => r.conclusion === 'success' || r.conclusion === 'failure'
  );
  if (run) {
    fs.writeFileSync(path.join(dir, 'native-mac.log'), gh(['run', 'view', String(run.databaseId), '--log']));
    got.push(`native-mac: run ${run.databaseId} (${run.headBranch} ${run.headSha.slice(0, 7)}, ${run.conclusion}, ${run.createdAt}; it never runs on main)`);
  } else got.push('native-mac: no finished run');
  return got;
}
const logsIn = (dir) =>
  fs
    .readdirSync(dir, { recursive: true })
    .filter((f) => f.endsWith('.log'))
    .map((f) => path.join(dir, f));

function main(argv) {
  const files = argv.filter((a) => a !== '--ci'),
    from = [...files];
  let tmp;
  const logs = { 'scripts/e2e.js': [], 'scripts/web-e2e.js': [] };
  try {
    if (argv.includes('--ci') || !files.length) {
      tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-unrun-'));
      from.push(...fetchCi(tmp));
      files.push(...logsIn(tmp));
    }
    // A log goes to web-e2e.js when it or its folder (the web-e2e artifact) is named web, else to e2e.js
    for (const f of files) logs[/web/i.test(path.basename(path.dirname(f)) + '/' + path.basename(f)) ? 'scripts/web-e2e.js' : 'scripts/e2e.js'].push(...results(fs.readFileSync(f, 'utf8')));
  } finally {
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  }
  const lines = Object.values(logs).flat();
  const sources = Object.fromEntries(FILES.map((f) => ['scripts/' + f, fs.readFileSync(path.join(__dirname, f), 'utf8')]));
  const rep = report(sources, logs);
  const out = [`Logs: ${from.join('; ')}`, `${lines.length} PASS/FAIL/SKIP lines`, ''];
  for (const { file, checks } of rep) {
    const never = checks.filter((c) => !c.pass && !c.onlyFail),
      errs = checks.filter((c) => c.onlyFail);
    out.push(
      `## ${file}: ${checks.length} checks, ${never.length} never PASSed (and ${errs.length} that only report a thrown step: ${errs.map((c) => `${c.name} ${c.fail ? 'FAILed' : 'not seen'}`).join(', ')})`
    );
    for (const [label, pf] of [
      ['needs pf-host (native / jam recording)', true],
      ['runs without pf-host', false]
    ]) {
      const list = never.filter((c) => c.pfHost === pf);
      if (list.length) out.push(`### ${label}: ${list.length}`, ...list.map((c) => `- ${c.fail ? 'FAIL ' : ''}${c.name}  (:${c.line})`));
    }
    out.push('');
  }
  const onlyFail = rep.flatMap(({ file, checks }) => checks.filter((c) => c.fail && !c.pass && !c.onlyFail).map((c) => `- ${file}:${c.line} ${c.name}`));
  out.push(`## Only FAILed: ${onlyFail.length}`, ...onlyFail, '');
  const skips = [...new Set(lines.filter(([s]) => s === 'SKIP').map(([, n]) => n))];
  out.push(`## SKIP lines: ${skips.length}`, ...skips.map((s) => `- ${s}`));
  console.log(out.join('\n'));
}

if (require.main === module) main(process.argv.slice(2));
module.exports = { checkNames, matcher, shown, pfHostLines, results, report };
