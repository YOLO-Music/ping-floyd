// Writes a release's section of CHANGELOG.md, `## <version> (<date>)`, from the `## Unreleased` section (replaced)
// and every changes/*.md fragment grouped under New / Better / Fixed, then deletes the fragments. The release
// workflow runs it before committing "Release x.y.z"; a release PR runs it after `npm version`. It also writes the newest
// releases' notes as plain text to renderer/whats-new.json, the app's "What's new" (tracked, so the release's `commit -a`
// takes it; changelog.test.js checks it matches CHANGELOG.md).
// Usage: node scripts/changelog.js [version] [date]  (default: package.json's version, today in UTC)
//        node scripts/changelog.js --release-notes <tag>  prints the GitHub release notes for v<version> (release.yml)
//        node scripts/changelog.js --notes  (only rewrites renderer/whats-new.json from CHANGELOG.md)
const fs = require('fs');
const path = require('path');

const GROUPS = ['New', 'Better', 'Fixed'];
const HEAD = /^(?:#+\s*)?(new|better|fixed):?\s*$/i;
const BETH = /\bbeth\b/i;

// collect one text's lines into groups ('' = before any heading); fragments' plain lines become bullets
function collect(groups, text, fragment) {
  let at = '';
  for (const line of text.split(/\r?\n/)) {
    const m = line.trim().match(HEAD);
    if (m) at = m[1][0].toUpperCase() + m[1].slice(1).toLowerCase();
    else if (!fragment) groups[at].push(line);
    else if (line.trim()) groups[at].push(/^(\s|[-*] )/.test(line) ? line.trimEnd() : `- ${line.trim()}`);
  }
}

function trim(lines) {
  while (lines.length && !lines[0].trim()) lines.shift();
  while (lines.length && !lines.at(-1).trim()) lines.pop();
  return lines;
}

function build(changelog, fragments, version, date) {
  const lines = changelog.split(/\r?\n/);
  let start = lines.findIndex((l) => /^## \[?Unreleased\b/i.test(l));
  let end;
  if (start < 0) {
    start = end = lines.findIndex((l) => l.startsWith('## '));
    if (start < 0) start = end = lines.length;
  } else {
    end = lines.findIndex((l, i) => i > start && l.startsWith('## '));
    if (end < 0) end = lines.length;
  }
  const groups = { '': [], New: [], Better: [], Fixed: [] };
  collect(groups, lines.slice(start + 1, end).join('\n'), false);
  for (const g in groups) trim(groups[g]); // fragments add no blank lines
  for (const f of fragments) collect(groups, f, true);
  if (!Object.values(groups).some((g) => g.length)) {
    throw new Error('Nothing to release: no changes/ fragments and an empty Unreleased section.');
  }
  // the Beth easter egg is a surprise (CLAUDE.md): never in the release notes
  if (Object.values(groups).some((g) => g.some((l) => BETH.test(l)))) {
    throw new Error('Release notes mention Beth: keep the surprise.');
  }
  const out = [`## ${version} (${date})`, ''];
  if (groups[''].length) out.push(...groups[''], '');
  for (const g of GROUPS) if (groups[g].length) out.push(`### ${g}`, ...groups[g], '');
  return [...lines.slice(0, start), ...out, ...lines.slice(end)].join('\n');
}

// The release's notes: CHANGELOG.md's `## <version>` section (a heading that is the version alone or followed by a
// space; up to the next `## `), then the install line and when it went live. Was an awk line in release.yml.
function releaseNotes(changelog, tag, now, warn) {
  const head = `## ${tag.replace(/^v/, '')}`;
  const lines = changelog.split('\n');
  if (lines.at(-1) === '') lines.pop(); // awk sees no record after the last newline
  let on = false,
    section = '';
  for (const l of lines) {
    if (l === head || l.startsWith(head + ' ')) {
      on = true;
      continue;
    }
    if (on && l.startsWith('## ')) break;
    if (on) section += l + '\n';
  }
  if (!section) warn(`::warning::No '${head}' section in CHANGELOG.md; the release notes are just the install line.`);
  const when = now.toISOString().slice(0, 16).replace('T', ' ') + ' UTC';
  return (
    section +
    '\nInstallers for Windows and Mac (Apple Silicon and Intel); on Linux or a phone, use the web app. Install steps are in the README.\n' +
    `\nLive on ping.shittydev.com and the desktop update feed since ${when}.\n`
  );
}

// The newest `count` release sections as [{version, date, groups: {'': [...], New: [...], Better: [...], Fixed: [...]}}]:
// only the groups a section has ('' = before any heading), plain text (no **, `, links), wrapped lines joined; other
// headings (For developers) left out, #### sub-headings ignored.
function notes(changelog, count = 5) {
  const out = [];
  let rel = null,
    group = null;
  for (const line of changelog.split(/\r?\n/)) {
    const v = line.match(/^## (\d+\.\d+\.\d+\S*)(?: \((.+)\))?\s*$/);
    if (v) {
      if (out.length === count) break;
      out.push((rel = { version: v[1], date: v[2] ?? '', groups: {} }));
      group = '';
    } else if (line.startsWith('## '))
      rel = null; // Unreleased
    else if (!rel || line.startsWith('#### ')) continue;
    else if (line.startsWith('### ')) group = GROUPS.find((g) => g === line.slice(4).trim()) ?? null;
    else if (group === null || !line.trim()) continue;
    else {
      const text = line
        .trim()
        .replace(/^[-*] /, '')
        .replace(/\*\*|`/g, '')
        .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1');
      const items = (rel.groups[group] ??= []);
      if (/^\s*[-*] /.test(line) || !items.length) items.push(text);
      else items[items.length - 1] += ` ${text}`; // a wrapped line
    }
  }
  if (out.some((r) => Object.values(r.groups).some((g) => g.some((l) => BETH.test(l))))) {
    throw new Error('Release notes mention Beth: keep the surprise.');
  }
  return out;
}
const notesJson = (changelog) => `${JSON.stringify(notes(changelog), null, 1)}\n`;

module.exports = { build, notes, notesJson, releaseNotes };

if (require.main === module && process.argv[2] === '--release-notes') {
  const file = path.join(__dirname, '..', 'CHANGELOG.md');
  process.stdout.write(releaseNotes(fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '', process.argv[3], new Date(), console.error));
} else if (require.main === module) {
  const root = path.join(__dirname, '..');
  const json = path.join(root, 'renderer', 'whats-new.json');
  if (process.argv[2] === '--notes') {
    fs.writeFileSync(json, notesJson(fs.readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8')));
    return console.log('renderer/whats-new.json from CHANGELOG.md.');
  }
  const version = process.argv[2] || require(path.join(root, 'package.json')).version;
  const date = process.argv[3] || new Date().toISOString().slice(0, 10);
  const dir = path.join(root, 'changes');
  const files = fs.existsSync(dir)
    ? fs
        .readdirSync(dir)
        .filter((f) => f.endsWith('.md'))
        .sort()
        .map((f) => path.join(dir, f))
    : [];
  const file = path.join(root, 'CHANGELOG.md');
  let text, notesText;
  try {
    text = build(
      fs.readFileSync(file, 'utf8'),
      files.map((f) => fs.readFileSync(f, 'utf8')),
      version,
      date
    );
    notesText = notesJson(text);
  } catch (e) {
    console.error((process.env.GITHUB_ACTIONS ? '::error::' : '') + e.message);
    process.exit(1);
  }
  fs.writeFileSync(file, text);
  fs.writeFileSync(json, notesText);
  for (const f of files) fs.unlinkSync(f);
  console.log(`CHANGELOG.md: ## ${version} (${date}) from ${files.length} fragment(s).`);
}
