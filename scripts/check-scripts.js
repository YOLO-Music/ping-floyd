// The page's scripts (theme.ts, rules.js, then the modules in their chain's order, imports and exports blanked) compiled
// as one script: a syntax error fails here, and so does a top-level name declared in two files (modules since S4, #503:
// two would compile, but one name for one thing keeps the imports and the global bridge unambiguous).
// Then `checks`: the names the page's HTML, CSS and scripts share (icons, ids, the documented load order).
// `node scripts/check-scripts.js` (CI) or require it (shared.test.js runs each check): it throws on failure.
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const dir = path.join(__dirname, '..', 'renderer');
const read = (...p) => fs.readFileSync(path.join(...p), 'utf8');
const { pageSource, pageFiles } = require('../build/page-ts.js'); // a .ts module (S6) as the .js the page loads
const html = read(dir, 'index.html');
// the load order: the classic scripts, and a module script's chain (its bare imports: the module before it, then the
// leaf modules between them)
const chainOf = (f) => {
  const bare = [...pageSource(f).matchAll(/^import '\.\/([\w-]+\.js)';/gm)].map((m) => m[1]);
  return [...(bare.length ? chainOf(bare[0]) : []), ...bare.slice(1), f];
};
const order = [...html.matchAll(/<script\b([^>]*)\bsrc="([^"?]+)/g)].flatMap(([, attrs, f]) => (/type="module"/.test(attrs) ? chainOf(f) : [f]));
// the jam room's lazy part (jam.ts loadRoom imports jam-room.js): its own chain, after the page's (the files it reaches that boot.js loaded already left out)
const lazy = chainOf('jam-room.js').filter((f) => !order.includes(f));
const files = [...order, ...lazy].filter((f) => f !== 'rules.js'); // rules.js is built from shared/rules.ts (build/rules.js), not a file in renderer/
if (!files.includes('app.js')) throw new Error('no <script src> found in renderer/index.html');
const src = files.map((f) => pageSource(f).replace(/^(?:import|export) [^;]*;/gm, (s) => s.replace(/[^\n]/g, ' ')));
new vm.Script(src.join('\n;\n'), { filename: files.join('+') });
const fns = new Map(); // name -> the file declaring it (top-level: at the line's start)
src.forEach((s, i) => {
  for (const [, name] of s.matchAll(/^(?:async\s+)?function\*?\s*([\w$]+)/gm)) {
    if (fns.has(name) && fns.get(name) !== files[i]) throw new Error(`function ${name} is declared in both ${fns.get(name)} and ${files[i]}: the later one wins`);
    fns.set(name, files[i]);
  }
});

const js = src.join('\n'),
  css = read(dir, 'tokens.css') + read(dir, 'style.css'); // contrast(): the :root tokens first
const e2e = ['e2e.js', 'web-e2e.js'].map((f) => read(__dirname, f)).join('\n');
const idsOf = (page) => new Set([...page.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
// a clickable li's lines with no `keyboard: …` note in the statement: on its line, or (Prettier splits a long one) on
// the line that closes it, the first one back at its indent starting with } or )
const clickableLis = (code) => {
  const lines = code.split('\n');
  const statement = (i) => {
    const indent = lines[i].match(/^\s*/)[0];
    let j = i;
    if (/[{(]\s*$/.test(lines[i])) while (j < lines.length - 1 && !/^[})]/.test(lines[++j].slice(indent.length)));
    return lines.slice(i, j + 1).join('\n');
  };
  return lines.flatMap((l, i) => (/\bli\.(onclick\s*=|addEventListener\(\s*['"]click)/.test(l) && !/keyboard: /.test(statement(i)) ? [l.trim().slice(0, 80)] : []));
};
const fail = (what, list) => {
  if (list.length) throw new Error(`${what}: ${[...new Set(list)].join(', ')}`);
};

// the index of the quote that closes the string or template opening at i (a template's ${…} may hold more of them)
function endOf(s, i) {
  for (let j = i + 1; j < s.length; j++) {
    if (s[j] === '\\') j++;
    else if (s[j] === s[i]) return j;
    else if (s[i] === '`' && s[j] === '$' && s[j + 1] === '{') {
      for (let d = 0, k = j + 1; k < s.length; k++) {
        if ('\'"`'.includes(s[k])) k = endOf(s, k);
        else if (s[k] === '{') d++;
        else if (s[k] === '}' && --d === 0) {
          j = k;
          break;
        }
      }
    }
  }
  return s.length;
}
// the arguments' source texts of the call whose '(' is at i
function argsAt(s, i) {
  const args = [];
  for (let j = i, depth = 0, from = i + 1; j < s.length; j++) {
    if ('\'"`'.includes(s[j])) j = endOf(s, j);
    else if ('([{'.includes(s[j])) depth++;
    else if (')]}'.includes(s[j]) && --depth === 0) return [...args, s.slice(from, j)];
    else if (s[j] === ',' && depth === 1) {
      args.push(s.slice(from, j));
      from = j + 1;
    }
  }
  return args;
}
const HTML_SINK = /\.(?:inner|outer)HTML\b|\.insertAdjacentHTML\b|\bdocument\.write|\{@html\b/; // the property or call (a Svelte component's {@html}), not a comment's word
// the Svelte components (S7, #506): their markup is the page's too (their ids, the HTML rule)
const svelte = () => fs.readdirSync(dir).filter((f) => f.endsWith('.svelte'));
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
    fail(
      'icons with no <symbol id="i-…"> in index.html',
      used.filter((n) => !symbols.has(n))
    );
    const quoted = new Set(names(js));
    fail(
      'icons in index.html that nothing uses',
      [...symbols].filter((n) => !used.includes(n) && !quoted.has(n))
    );
  },
  // every literal $('id') is in its page (status.ts: status.html), or made by a script (id: '…')
  ids() {
    for (const [page, scripts] of [
      ['index.html', js],
      ['status.html', pageSource('status.js')]
    ]) {
      const markup = page === 'index.html' ? [page, ...svelte()] : [page];
      const have = new Set([...markup.flatMap((f) => [...idsOf(read(dir, f))]), ...[...scripts.matchAll(/\bid: '([\w-]+)'/g)].map((m) => m[1])]);
      fail(
        `$('…') of an id not in ${page}`,
        [...scripts.matchAll(/\$\('([\w-]+)'\)/g)].map((m) => m[1]).filter((id) => !have.has(id))
      );
    }
  },
  // every index.html id (but the icons') is used: by a script or the e2e (quoted, or #id in a selector), style.css (#id),
  // or another element's for=, form=, list=, popovertarget= or aria-*; and every aria-labelledby names one that exists
  usedIds() {
    const ids = idsOf(html),
      refs = new Set();
    for (const [, v] of html.matchAll(/\b(?:for|form|list|popovertarget|aria-[\w-]+)="([^"]*)"/g)) v.split(/\s+/).forEach((id) => refs.add(id));
    const text = `${js}\n${css}\n${e2e}`;
    const used = (id) => refs.has(id) || text.includes(`'${id}'`) || text.includes(`"${id}"`) || text.includes(`\`${id}\``) || new RegExp(`#${id.replace(/[$]/g, '\\$&')}(?![\\w-])`).test(text);
    fail(
      'ids in index.html that nothing uses',
      [...ids].filter((id) => !id.startsWith('i-') && !used(id))
    );
    fail(
      'aria-labelledby of an id not in index.html',
      [...html.matchAll(/aria-labelledby="([^"]*)"/g)].flatMap((m) => m[1].split(/\s+/)).filter((id) => !ids.has(id))
    );
  },
  // index.html's <script> list is the load order the docs give ("index.html's order: sdp, rtc, …")
  order() {
    const docs = ['.claude/notes/architecture.md', '.claude/CLAUDE.md']
      .map((f) => path.join(__dirname, '..', f))
      .filter((f) => fs.existsSync(f))
      .map((f) => [f, read(f).match(/index\.html's order: ([^.]+)\./)])
      .find(([, m]) => m);
    if (!docs) return console.warn('warning: no "index.html\'s order: …" list in .claude/CLAUDE.md or .claude/notes/architecture.md: the script order is unchecked');
    const listed = docs[1][1].split(/,\s*/).join(', '),
      real = order.map((f) => f.replace(/\.js$/, '')).join(', ');
    if (listed !== real) throw new Error(`${path.relative(path.join(__dirname, '..'), docs[0])} lists the scripts as\n  ${listed}\nbut index.html loads\n  ${real}`);
  }, // screen readers and keyboards: the chat lists are refilled on every switch, so they aren't live regions (chat.js sayChat
  // says new messages); a row that does something is a button inside its li, so Tab reaches it (an li's click is only a
  // pointer shortcut, its line saying how the keyboard gets there: "keyboard: …"); the app has one h1 (the channel)
  a11y() {
    fail(
      'live regions refilled on every switch',
      ['messages', 'jam-chat-list'].filter((id) => new RegExp(`<[^>]*\\bid="${id}"[^>]*\\baria-live=`).test(html))
    );
    fail('clickable li with no button (Tab never reaches it)', clickableLis(js));
    const shell = html.slice(html.indexOf('<div id="app"'), html.indexOf('<div id="audio-sink"')),
      h1s = shell.match(/<h1\b/g)?.length ?? 0;
    if (h1s !== 1) throw new Error(`the app shell (#app) has ${h1s} <h1>: it needs one, the channel's title`);
  },
  // the XSS rule (untrusted text with textContent, never as HTML): no HTML-from-a-string API in renderer/ (vendor/ aside)
  noHtml() {
    fail('HTML from a string in renderer/ (build it with el() and textContent)', [
      ...pageFiles().filter((f) => /\.(js|html)$/.test(f) && HTML_SINK.test(pageSource(f))),
      ...svelte().filter((f) => HTML_SINK.test(read(dir, f)))
    ]);
  },
  // WCAG AA (4.5:1) for text whose colors were fixed for it: style.css's rules, var(--…) from :root
  contrast() {
    const root = Object.fromEntries([...css.match(/^:root[^{]*\{([^}]*)\}/m)[1].matchAll(/(--[\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
    const value = (sel, prop) => {
      const rule = css.match(new RegExp(`^${sel.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} \\{([^}]*)\\}`, 'm'))?.[1] ?? '';
      let v = rule.match(new RegExp(`(?:^|[;\\s])${prop}:\\s*([^;]+)`))?.[1].trim();
      while (v?.startsWith('var(')) v = root[v.slice(4, -1)];
      if (!/^#[\da-f]{3}([\da-f]{3})?$/i.test(v ?? '')) throw new Error(`style.css: no hex ${prop} in "${sel}" (${v})`);
      return v;
    };
    const lum = (hex) =>
      (hex.length === 4 ? [1, 2, 3].map((i) => parseInt(hex[i] + hex[i], 16)) : [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)))
        .map((c) => c / 255)
        .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
        .reduce((s, c, i) => s + c * [0.2126, 0.7152, 0.0722][i], 0);
    const ratio = (a, b) => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);
    const white = value('button', 'color'),
      pairs = [
        ['GIF and / on the message box', value(':is(.gif-btn, #cmd-btn):not(:hover)', 'color'), value('.composer', 'background')],
        ["a scheduled jam's pressed answer", white, value('.event-buttons [aria-pressed="true"]', 'background')],
        ['Update on its button', white, value('.update button', 'background')],
        ["the web app's update pill", white, value('.web-update', 'background')],
        ["the soundboard's ✓ Added on its card", value('.sb-add.added, .sb-add:disabled', 'color'), value('.card', 'background')]
      ];
    fail(
      'text under 4.5:1',
      pairs.filter(([, fg, bg]) => ratio(fg, bg) < 4.5).map(([what, fg, bg]) => `${what} (${fg} on ${bg}: ${ratio(fg, bg).toFixed(2)}:1)`)
    );
  }
};
module.exports = { checks, clickableLis, HTML_SINK };
if (require.main === module) {
  Object.values(checks).forEach((check) => check());
  console.log(`ok: ${files.join(', ')}`);
}
