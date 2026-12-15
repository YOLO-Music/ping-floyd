// Rewraps the notes so no line passes MAX characters: git merges by line, and one 45 KB line conflicted on any two edits.
// A long paragraph or bullet becomes one sentence per line (continuation lines indented under the bullet's text, so
// markdown renders it the same); a sentence still too long splits at its last `; `, `, ` or space that fits (inside bold or code last).
// A two-column table with a too-long row becomes a bullet list (`- left: right`), since a table row can't wrap.
// Only line breaks and indentation change otherwise: `node scripts/docs-wrap.js --verify` compares the text against
// git's HEAD (its tables listed the same way) with whitespace normalised. Deterministic and idempotent: a second run changes nothing. No dependencies.
// Usage: node scripts/docs-wrap.js [--verify] [files...]  (default every .md under .claude/)
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const MAX = 400;
const root = path.join(__dirname, '..');

function mdFiles(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? mdFiles(p) : e.name.endsWith('.md') ? [p] : [];
  });
}

// [start, end) ranges of inline code spans, so a break lands inside one only as a last resort
function codeSpans(s) {
  const out = [];
  for (let i = 0; i < s.length;) {
    if (s[i] !== '`') { i++; continue; }
    let n = 0;
    while (s[i + n] === '`') n++;
    const close = new RegExp(`(?<!\`)\`{${n}}(?!\`)`, 'g');
    close.lastIndex = i + n;
    const m = close.exec(s);
    if (!m) { i += n; continue; }
    out.push([i, m.index + n]);
    i = m.index + n;
  }
  return out;
}

// A line that would start a new block (list item, heading, quote, fence, table, html, setext underline) can't be a
// continuation line: never break right before one.
const BLOCK = /^([-*+](\s|$)|\d{1,9}[.)](\s|$)|#{1,6}(\s|$)|>|```|~~~|\||<|[=-]+\s*$)/;

// Break points in `s`: indexes of a whitespace run that may become a line break, each with its kind
function breaks(s) {
  const spans = codeSpans(s);
  const inCode = (i) => spans.some(([a, b]) => i >= a && i < b);
  const bold = [...s.matchAll(/\*\*/g)].map((m) => m.index).filter((i) => !inCode(i));
  const inBold = (i) => bold.some((a, k) => k % 2 === 0 && bold[k + 1] !== undefined && i > a && i < bold[k + 1]);
  const out = [];
  for (const m of s.matchAll(/\s+/g)) {
    const i = m.index, j = i + m[0].length;
    if (i === 0 || j === s.length || BLOCK.test(s.slice(j))) continue;
    const before = s.slice(0, i);
    // inside code or bold only as a last resort (it renders the same, a line break there is a space, but reads worse)
    const kind = inCode(i) ? 'code' : inBold(i) ? 'bold' : /[.!?]["')\]*_]*$/.test(before) && /^[A-Z0-9`*("'[]/.test(s.slice(j)) ? 'sentence'
      : /[;]$/.test(before) ? 'semi' : /[,:]$/.test(before) ? 'comma' : 'space';
    out.push({ i, j, kind });
  }
  return out;
}

// Split a too-long line's text into pieces: every sentence, then the long ones again at the best break that fits
function pieces(text, room) {
  const bs = breaks(text);
  const cut = (a, b) => text.slice(a, b);
  const sent = bs.filter((b) => b.kind === 'sentence');
  const parts = [];
  let start = 0;
  for (const b of sent) { parts.push([start, b.i]); start = b.j; }
  parts.push([start, text.length]);
  const out = [];
  for (let [a, z] of parts) {
    while (z - a > room) {
      const inside = bs.filter((b) => b.i > a && b.i - a <= room && b.i < z);
      const best = ['semi', 'comma', 'space', 'bold', 'code'].map((k) => inside.filter((b) => b.kind === k).pop()).find(Boolean);
      if (!best) break; // no space at all: leave it long
      out.push(cut(a, best.i));
      a = best.j;
    }
    out.push(cut(a, z));
  }
  return out;
}

// `| a | b |` -> [a, b], unescaping `\|`
const cells = (row) => row.trim().replace(/^\|/, '').replace(/\|$/, '').split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, '|'));

// Two-column tables with a too-long row become bullet lists (`- left: right`): a table row can't wrap
function lists(src) {
  const lines = src.split('\n');
  const out = [];
  let fence = null;
  for (let k = 0; k < lines.length; k++) {
    const line = lines[k];
    const f = line.match(/^\s*(```|~~~)/);
    if (f && (!fence || f[1] === fence)) fence = fence ? null : f[1];
    if (fence || f || !/^\|/.test(line) || !/^\|[\s:|-]+\|\s*$/.test(lines[k + 1] || '')) { out.push(line); continue; }
    let e = k + 2;
    while (e < lines.length && /^\|/.test(lines[e])) e++;
    const rows = lines.slice(k + 2, e);
    const convert = cells(line).length === 2 && rows.some((r) => r.length > MAX) && rows.every((r) => cells(r).length === 2);
    out.push(...(convert ? rows.map((r) => { const [a, b] = cells(r); return `- ${a}: ${b}`; }) : lines.slice(k, e)));
    k = e - 1;
  }
  return out.join('\n');
}

// Breaks every too-long line (outside fences, headings and tables) into one sentence per line
function breakLines(src) {
  const out = [];
  let fence = null;
  for (const line of src.split('\n')) {
    const f = line.match(/^\s*(```|~~~)/);
    if (f && (!fence || f[1] === fence)) { fence = fence ? null : f[1]; out.push(line); continue; }
    if (fence || line.length <= MAX || /^\s*(#|\|)/.test(line)) { out.push(line); continue; }
    const m = line.match(/^(\s*)((?:[-*+]|\d{1,9}[.)])\s+)?/);
    const lead = m[1] + (m[2] || '');
    const indent = ' '.repeat(lead.length);
    const ps = pieces(line.slice(lead.length), MAX - indent.length);
    out.push(lead + ps[0], ...ps.slice(1).map((p) => indent + p));
  }
  return out.join('\n');
}

const wrap = (src) => breakLines(lists(src));
const norm = (s) => s.replace(/\s+/g, ' ').trim();

if (require.main === module) {
  const args = process.argv.slice(2);
  const verify = args.includes('--verify');
  const files = args.filter((a) => a !== '--verify').map((f) => path.resolve(f));
  const list = files.length ? files : mdFiles(path.join(root, '.claude'));
  let bad = 0;
  for (const file of list) {
    const now = fs.readFileSync(file, 'utf8');
    if (verify) {
      const rel = path.relative(root, file).split(path.sep).join('/');
      const old = execFileSync('git', ['show', `HEAD:${rel}`], { cwd: root, encoding: 'utf8' });
      const same = norm(lists(old)) === norm(now);
      if (!same) { bad++; console.error(`text changed: ${rel}`); }
      continue;
    }
    const next = wrap(now);
    if (next !== now) { fs.writeFileSync(file, next); console.log(`wrapped ${path.relative(root, file)}`); }
    const long = next.split('\n').filter((l) => l.length > MAX && !/^```/.test(l)).length;
    if (long) console.log(`  ${long} line(s) still over ${MAX} (a heading, or no break outside code)`);
  }
  if (bad) process.exit(1);
}

module.exports = { wrap, lists, MAX };
