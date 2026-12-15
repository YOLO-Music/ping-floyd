#!/bin/sh
# #231 phase 1: the repo layout. From the repo root:
#   sh layout-move.sh        on a fresh main (clean tree): 3 commits (1. git mv only, 2. path fixes, 3. docs + this
#                            script as scripts/layout-move.sh)
#   sh scripts/layout-move.sh docs   only the docs pass, no commit: old paths -> new in every .md under .claude/,
#                            README.md, AGENTS.md (not the history notes). Safe to rerun, e.g. after a docs PR lands.
set -eu
docs() {
  D=$(cd desktop && ls *.js | sed 's/\.js$//' | paste -sd'|' -) T=$(cd test && ls *.test.js | sed 's/\.test\.js$//' | paste -sd'|' -)
  export D T
  git ls-files -z -- '.claude/*.md' README.md AGENTS.md | grep -zvE '^\.claude/notes/(history|repo-layout-plan|migration-plan)\.md$' |
    xargs -0 perl -pi -e 's#native-monitor/#native/#g; s#scripts/changelog\.test\.js#test/changelog.test.js#g;
      s#(?<![\w/.-])((?:$ENV{D})\.js)(?![\w-])#desktop/$1#g; s#(?<![\w/.-])rules\.js(?![\w-])#shared/rules.js#g;
      s#(?<![\w/.-])((?:$ENV{T})\.test\.js)#test/$1#g'
  # a Layout line once: before the architecture table, wherever it lives, and in README's developer notes
  git ls-files -z -- '.claude/*.md' | xargs -0 perl -0777 -pi -e 's#^(\#\# Architecture \(read these files first\)\n)#**Layout** (\#231): `desktop/` the Electron main process; `renderer/` the page (also the web app'"'"'s assets root); `server/` the room server; `shared/` what both servers and desktop/ use (`shared/rules.js`); `test/` the unit tests (`server/` and `native/` keep their own); `native/` pf-host; `scripts/`, `build/`, `docs/`, `changes/`. Nothing else at the root but package files, docs and LICENSE: ci.yml'"'"'s `root` job fails on a new loose file.\n\n$1#m unless /^\*\*Layout\*\* \(\#231\)/m'
  perl -0777 -pi -e 's#^(- \*\*Room server and web app:\*\*)#- **Layout:** `desktop/` (Electron main process), `renderer/` (the page, also the web app), `server/` (room server), `shared/` (rules both servers and the desktop use), `native/` (pf-host), `test/` (unit tests), `scripts/` (e2e, release, tools).\n$1#m unless /^- \*\*Layout:\*\*/m' README.md
}
if [ "${1:-}" = docs ]; then docs; exit; fi
SELF=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
TRAILER='Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
Claude-Session: https://claude.ai/code/session_019mNheZNS4nANYb8BrajLWG'
DESKTOP='main preload host native-host jam-files export-file fx-install mac-update drive-upload download'
TESTS=$(git ls-files '*.test.js' | grep -v / | tr '\n' ' ')

# ---- 1. pure renames
mkdir -p desktop shared test
for f in $DESKTOP; do git mv "$f.js" desktop/; done
git mv rules.js shared/
for f in $TESTS; do git mv "$f" test/; done
git mv scripts/changelog.test.js test/
git mv native-monitor native
git commit -q -m "Repo layout: move files into desktop/, shared/, test/, native/ (#231)

Renames only (git mv), no content change: the path fixes are the next commit.

$TRAILER"

# ---- 2. path fixes
# Every relative require/import and path.join(__dirname, '<literal>'...) in tracked .js files is resolved against
# where its file used to be, mapped through the moves, and written relative to where the file is now.
node - $DESKTOP <<'EOF'
const fs = require('fs'), path = require('path').posix, { execSync } = require('child_process');
const moved = new Map(process.argv.slice(2).map((f) => [`${f}.js`, `desktop/${f}.js`]));
moved.set('rules.js', 'shared/rules.js').set('scripts/changelog.test.js', 'test/changelog.test.js');
for (const f of fs.readdirSync('test')) if (!moved.has(`scripts/${f}`)) moved.set(f, `test/${f}`);
const back = new Map([...moved].map(([a, b]) => [b, a]));
const newOf = (p) => moved.get(p) ?? moved.get(`${p}.js`)?.replace(/\.js$/, '') ?? p.replace(/^native-monitor(?=\/|$)/, 'native');
const oldOf = (p) => back.get(p) ?? p.replace(/^native(?=\/|$)/, 'native-monitor');
const rel = (from, to) => { const r = path.relative(path.dirname(from), to) || '.'; return r.startsWith('.') ? r : `./${r}`; };
for (const file of execSync('git ls-files "*.js" "*.mjs"').toString().split('\n').filter(Boolean)) {
  const was = oldOf(file), src = fs.readFileSync(file, 'utf8');
  const out = src
    .replace(/(require\(\s*|\bfrom\s+|import\(\s*)(['"])(\.\.?\/[^'"]+)\2/g, (m, pre, q, spec) => {
      const to = rel(file, newOf(path.join(path.dirname(was), spec)));
      return to === spec ? m : `${pre}${q}${to}${q}`;
    })
    .replace(/(path\.(?:join|resolve)\(__dirname)((?:\s*,\s*'[^']*')+)(?=\s*[,)])/g, (m, pre, lits) => {
      const joined = path.join(...lits.match(/'[^']*'/g).map((s) => s.slice(1, -1)));
      const to = rel(file, newOf(path.join(path.dirname(was), joined))).replace(/^\.\//, '');
      return to === path.normalize(joined) ? m : `${pre}, '${to}'`;
    });
  if (out !== src) fs.writeFileSync(file, out);
}
const pkg = JSON.parse(fs.readFileSync('package.json', 'utf8'));
const out = { name: pkg.name, version: pkg.version, private: true, ...pkg, main: 'desktop/main.js' };
out.scripts.test = out.scripts.test.replace(/(?<=\s)(?:scripts\/)?([\w-]+\.test\.js)/g, (m, f) => (newOf(m) === m ? m : newOf(m)))
  .replace(/native-monitor\//g, 'native/');
out.scripts['native:build'] = out.scripts['native:build'].replace(/native-monitor/g, 'native');
const files = out.build.files.filter((f) => !moved.has(f));
files.splice(0, 0, 'desktop/**', 'shared/**');
out.build.files = files;
for (const os of ['mac', 'win']) for (const r of out.build[os].extraResources) r.from = r.from.replace(/^native-monitor\//, 'native/');
fs.writeFileSync('package.json', `${JSON.stringify(out, null, 2)}\n`);
EOF
# path strings outside requires: comments, CI, the build and ignore files, LICENSE
git ls-files -z -- '*.js' '*.yml' .gitignore LICENSE | xargs -0 perl -pi -e 's#native-monitor/#native/#g'
perl -pi -e "s#require\('\./fx-install'\)#require('./desktop/fx-install')#" .github/workflows/native-mac.yml
perl -0pi -e 's#(  \# Pull requests that touch only docs)#  \# no new loose files at the root (\#231): code goes in a folder (.claude/CLAUDE.md, Layout)
  root:
    runs-on: ubuntu-latest
    timeout-minutes: 5
    steps:
      - uses: actions/checkout\@3d3c42e5aac5ba805825da76410c181273ba90b1 \# v7.0.1
      - run: |
          extra=\$(git ls-files | grep -v / | grep -vxE "\\.gitattributes\|\\.gitignore\|AGENTS\\.md\|CHANGELOG\\.md\|README\\.md\|LICENSE\|package(-lock)?\\.json" \|\| true)
          [ -z "\$extra" ] \|\| { echo "::error::Files at the repo root (put them in a folder): \$extra"; exit 1; }

$1#' .github/workflows/ci.yml
printf '*.sh eol=lf\n*.cmd eol=crlf\n' > .gitattributes
git add -u && git add .gitattributes
git commit -q -m "Repo layout: path fixes for the moves (#231)

Requires and __dirname paths (resolved against each file's old place), package.json (main, test, native:build,
build.files, extraResources, private), server/ -> ../shared/rules.js, CI paths, .gitignore, LICENSE; new
.gitattributes (*.sh LF, *.cmd CRLF) and a CI check against new loose files at the root.

$TRAILER"

# ---- 3. docs, and this script (its docs pass reruns after docs move around)
docs
[ "$SELF" -ef scripts/layout-move.sh ] || cp "$SELF" scripts/layout-move.sh
git add -u .claude README.md AGENTS.md
git add scripts/layout-move.sh
git commit -q -m "Repo layout: docs, and the script that made this (#231)

Old paths -> new in CLAUDE.md, README.md (and a Layout line in each), by scripts/layout-move.sh's docs pass:
\`sh scripts/layout-move.sh docs\` reruns it (e.g. after the CLAUDE.md split lands).

$TRAILER"
