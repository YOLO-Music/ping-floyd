// The e2e scripts hand the page JavaScript as template literals: A(`...`), B.run(`...`), X(`...`). A template drops the
// backslash of \' \( \. \d ... so the page got a SyntaxError (aborting a run) or a wrong regex (a check that can never
// pass). This finds every template passed to those helpers, compiles its cooked text (holes as 0) as an async body, and
// flags a raw `\` + one of ( ) . ' [ ] d s w b. Write \\ there. `node scripts/check-e2e.js` or require it: check(src, name).
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const CALLEE = /(?:^|[^\w$])(?:[\w$]+\.)?(?:A|B|X|Y|run)\s*\($/; // what may end the text before the template
const LOST = "().'[]dswb"; // after a backslash these lose it in a template (\\ \n \t \` \$ \u are fine)

// Template literals in src (any depth) as {line, parts: the raw text between ${} holes, page: passed to a helper}.
// shortcut: strings, comments, regex literals and nested templates only; no ASI or `}`-vs-block regex guesses.
function templates(src) {
  const out = [];
  let i = 0,
    prev = '';
  const line = (at) => src.slice(0, at).split('\n').length;
  function code(stopAtBrace) {
    // scan code; at a `}` closing a hole (depth 0) return
    let depth = 0;
    while (i < src.length) {
      const c = src[i],
        d = src[i + 1];
      if (c === '/' && d === '/') {
        while (i < src.length && src[i] !== '\n') i++;
      } else if (c === '/' && d === '*') {
        i = src.indexOf('*/', i + 2) + 2;
      } else if (c === '"' || c === "'") {
        for (i++; i < src.length && src[i] !== c; i += src[i] === '\\' ? 2 : 1);
        i++;
        prev = c;
      } else if (c === '`') template();
      else if (c === '/' && (!prev || '(,=:[!&|?{};+-*%<>~^'.includes(prev) || /(return|typeof)$/.test(src.slice(Math.max(0, i - 7), i).trimEnd()))) {
        let cls = false; // a regex literal
        for (i++; i < src.length && (cls || src[i] !== '/'); i += src[i] === '\\' ? 2 : 1) cls = src[i] === '[' ? true : src[i] === ']' ? false : cls;
        i++;
        prev = '/';
      } else {
        if (c === '{') depth++;
        if (c === '}' && stopAtBrace && depth === 0) return;
        if (c === '}') depth--;
        if (!/\s/.test(c)) prev = c;
        i++;
      }
    }
  }
  function template() {
    const start = i,
      t = { line: line(i), parts: [], page: CALLEE.test(src.slice(Math.max(0, i - 40), i).replace(/\s+$/, '')) };
    out.push(t);
    let from = ++i;
    while (i < src.length && src[i] !== '`') {
      if (src[i] === '\\') i += 2;
      else if (src[i] === '$' && src[i + 1] === '{') {
        t.parts.push(src.slice(from, i));
        i += 2;
        code(true);
        from = ++i;
      } else i++;
    }
    t.parts.push(src.slice(from, i++));
    prev = '`';
  }
  code(false);
  return out;
}

function check(src, name) {
  const bad = [];
  for (const t of templates(src).filter((x) => x.page)) {
    for (const part of t.parts) {
      for (let k = 0; k < part.length; k++) {
        if (part[k] !== '\\') continue;
        if (LOST.includes(part[k + 1])) bad.push(`${name}:${t.line}: "\\${part[k + 1]}" in a template loses its backslash (write \\\\${part[k + 1]})`);
        k++;
      }
    }
    let err; // a hole before a word is a statement (`${WAIT} const x`), else an expression (`${LISTEN}.click()`)
    try {
      const joined = t.parts.reduce((acc, p, k) => acc + (/^\s*([A-Za-z_${]|$)/.test(p) && p !== '' ? '0;' : '$h') + p);
      new vm.Script(`(async () => { ${new Function('return \`' + joined + '\`')()}\n})`, { filename: name });
    } catch (e) {
      err = e;
    }
    if (err) {
      const at = /:(\d+)/.exec(String(err.stack).split('\n')[0]);
      bad.push(`${name}:${t.line}${at ? '+' + (at[1] - 1) : ''}: ${err.name}: ${err.message}`);
    }
  }
  return bad;
}

const FILES = ['e2e.js', 'web-e2e.js'];
function checkAll() {
  return FILES.flatMap((f) => check(fs.readFileSync(path.join(__dirname, f), 'utf8'), 'scripts/' + f));
}
module.exports = { check, checkAll };
if (require.main === module) {
  const bad = checkAll();
  if (bad.length) {
    console.error(bad.join('\n'));
    process.exit(1);
  }
  console.log('ok: ' + FILES.join(', '));
}
