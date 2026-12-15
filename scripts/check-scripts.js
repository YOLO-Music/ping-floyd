// The page's classic scripts share one global scope, so compile them as one script, in index.html's order: a syntax
// error, or a top-level let/const/class declared in two files (a SyntaxError in the browser), fails here. So does a
// top-level function declared in two files: the browser lets the later one replace the earlier, silently.
// Then `checks`: the names the page's HTML, CSS and scripts share (icons, ids, the documented load order).
// `node scripts/check-scripts.js` (CI) or require it (shared.test.js runs each check): it throws on failure.
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const dir = path.join(__dirname, '..', 'renderer');
const read = (...p) => fs.readFileSync(path.join(...p), 'utf8');
const html = read(dir, 'index.html');
const files = [...html.matchAll(/<script\b[^>]*\bsrc="([^"?]+)/g)].map((m) => m[1]);
if (!files.includes('app.js')) throw new Error('no <script src> found in renderer/index.html');
const src = files.map((f) => read(dir, f));
new vm.Script(src.join('\n;\n'), { filename: files.join('+') });
const fns = new Map(); // name -> the file declaring it (top-level: at the line's start)
src.forEach((s, i) => {
  for (const [, name] of s.matchAll(/^(?:async\s+)?function\*?\s*([\w$]+)/gm)) {
    if (fns.has(name) && fns.get(name) !== files[i]) throw new Error(`function ${name} is declared in both ${fns.get(name)} and ${files[i]}: the later one wins`);
    fns.set(name, files[i]);
  }
});

const js = src.join('\n'), css = read(dir, 'style.css');
const e2e = ['e2e.js', 'web-e2e.js'].map((f) => read(__dirname, f)).join('\n');
const idsOf = (page) => new Set([...page.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
const fail = (what, list) => { if (list.length) throw new Error(`${what}: ${[...new Set(list)].join(', ')}`); };

// the index of the quote that closes the string or template opening at i (a template's ${…} may hold more of them)
function endOf(s, i) {
  for (let j = i + 1; j < s.length; j++) {
    if (s[j] === '\\') j++;
    else if (s[j] === s[i]) return j;
    else if (s[i] === '`' && s[j] === '$' && s[j + 1] === '{') {
      for (let d = 0, k = j + 1; k < s.length; k++) {
        if ("'\"`".includes(s[k])) k = endOf(s, k);
        else if (s[k] === '{') d++;
        else if (s[k] === '}' && --d === 0) { j = k; break; }
      }
    }
  }
  return s.length;
}
// the arguments' source texts of the call whose '(' is at i
function argsAt(s, i) {
  const args = [];
  for (let j = i, depth = 0, from = i + 1; j < s.length; j++) {
    if ("'\"`".includes(s[j])) j = endOf(s, j);
    else if ('([{'.includes(s[j])) depth++;
    else if (')]}'.includes(s[j]) && --depth === 0) return [...args, s.slice(from, j)];
    else if (s[j] === ',' && depth === 1) { args.push(s.slice(from, j)); from = j + 1; }
  }
  return args;
}
const names = (text) => [...(text ?? '').matchAll(/'([a-z0-9-]+)'/g)].map((m) => m[1]); // icon names are Lucide's: lowercase

const checks = {
  // every icon the scripts name (iconOf, setIcon, setToggle's [icon, label] pairs) or use as #i-… has a <symbol>, and
  // every <symbol> is used somewhere (by those, by #i-…, or by name in a script's list, as chat.js BELLS)
  icons() {
    const symbols = new Set([...html.matchAll(/<symbol id="i-([\w-]+)"/g)].map((m) => m[1]));
    const used = [...`${html}${js}${css}`.matchAll(/#i-([\w-]+)/g)].map((m) => m[1]);
    for (const m of js.matchAll(/(?<!function )\b(iconOf|setIcon|setToggle)\(/g)) {
      const a = argsAt(js, m.index + m[0].length - 1);
      if (m[1] === 'iconOf') used.push(...names(a[0]));
      else if (m[1] === 'setIcon') used.push(...names(a[1]));
      else for (const pair of a.slice(2)) used.push(...names(pair.match(/^\s*\[\s*('[^']*')/)?.[1]));
    }
    fail('icons with no <symbol id="i-…"> in index.html', used.filter((n) => !symbols.has(n)));
    const quoted = new Set(names(js));
    fail('icons in index.html that nothing uses', [...symbols].filter((n) => !used.includes(n) && !quoted.has(n)));
  },
  // every literal $('id') is in its page (status.js: status.html), or made by a script (id: '…')
  ids() {
    for (const [page, scripts] of [['index.html', js], ['status.html', read(dir, 'status.js')]]) {
      const have = new Set([...idsOf(read(dir, page)), ...[...scripts.matchAll(/\bid: '([\w-]+)'/g)].map((m) => m[1])]);
      fail(`$('…') of an id not in ${page}`, [...scripts.matchAll(/\$\('([\w-]+)'\)/g)].map((m) => m[1]).filter((id) => !have.has(id)));
    }
  },
  // every index.html id (but the icons') is used: by a script or the e2e (quoted, or #id in a selector), style.css (#id),
  // or another element's for=, form=, list=, popovertarget= or aria-*; and every aria-labelledby names one that exists
  usedIds() {
    const ids = idsOf(html), refs = new Set();
    for (const [, v] of html.matchAll(/\b(?:for|form|list|popovertarget|aria-[\w-]+)="([^"]*)"/g)) v.split(/\s+/).forEach((id) => refs.add(id));
    const text = `${js}\n${css}\n${e2e}`;
    const used = (id) => refs.has(id) || text.includes(`'${id}'`) || text.includes(`"${id}"`) || text.includes(`\`${id}\``)
      || new RegExp(`#${id.replace(/[$]/g, '\\$&')}(?![\\w-])`).test(text);
    fail('ids in index.html that nothing uses', [...ids].filter((id) => !id.startsWith('i-') && !used(id)));
    fail('aria-labelledby of an id not in index.html', [...html.matchAll(/aria-labelledby="([^"]*)"/g)].flatMap((m) => m[1].split(/\s+/)).filter((id) => !ids.has(id)));
  },
  // index.html's <script> list is the load order the docs give ("index.html's order: sdp, rtc, …")
  order() {
    const docs = ['.claude/notes/architecture.md', '.claude/CLAUDE.md'].map((f) => path.join(__dirname, '..', f)).filter((f) => fs.existsSync(f))
      .map((f) => [f, read(f).match(/index\.html's order: ([^.]+)\./)]).find(([, m]) => m);
    if (!docs) return console.warn('warning: no "index.html\'s order: …" list in .claude/CLAUDE.md or .claude/notes/architecture.md: the script order is unchecked');
    const listed = docs[1][1].split(/,\s*/).join(', '), real = files.map((f) => f.replace(/\.js$/, '')).join(', ');
    if (listed !== real) throw new Error(`${path.relative(path.join(__dirname, '..'), docs[0])} lists the scripts as\n  ${listed}\nbut index.html loads\n  ${real}`);
  },
};
module.exports = { checks };
if (require.main === module) {
  Object.values(checks).forEach((check) => check());
  console.log(`ok: ${files.join(', ')}`);
}
