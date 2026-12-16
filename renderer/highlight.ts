// Syntax colors for ```lang code blocks in chat, like Discord. Not a parser: per language, one regex of alternatives
// (comments, its own extras, strings, keywords, numbers, function and type names), leftmost match wins, ties go to the
// earlier rule. tokens() gives [class or null, text] pairs; highlight() turns them into text and <span class="tok-…">
// nodes (textContent only: the code comes from other people). Unknown languages stay plain.
// a language: c comments, s strings, x extra [class, regex] rules, k keywords, f regex flags, n numbers (default on)
type Lang = { c?: string; s?: string | false; x?: [string, string][]; k?: string; f?: string; n?: false; code?: true };
const Highlight = (() => {
  const SLASH = String.raw`\/\/[^\n]*|\/\*[\s\S]*?\*\/`;
  const BLOCK = String.raw`\/\*[\s\S]*?\*\/`;
  const HASH = String.raw`#[^\n]*`;
  const DQ = String.raw`"(?:\\.|[^"\\\n])*"`;
  const SQ = String.raw`'(?:\\.|[^'\\\n])*'`;
  const BT = String.raw`\x60(?:\\[\s\S]|[^\x60\\])*\x60`; // a JS template string (\x60 is the backquote)
  const NUM = String.raw`\b0[xX][\dA-Fa-f_]+\b|\b\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?\b`;
  const CODE: [string, string][] = [
    ['fn', String.raw`\b[A-Za-z_]\w*(?=\s*\()`],
    ['type', String.raw`\b[A-Z][A-Za-z0-9_]*\b`]
  ];
  const JS =
    'async await break case catch class const continue debugger default delete do else export extends false finally for from function if import in instanceof let new null of return static super switch this throw true try typeof undefined var void while yield';
  const C =
    'auto break case char const continue default do double else enum extern float for goto if int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false NULL include define';
  const c = (k: string): Lang => ({ c: SLASH, k, code: true }); // the C family: shared rules, its own keywords
  // c: comments, s: strings, x: extra [class, regex] rules, k: keywords, f: regex flags, n: numbers (default on)
  const LANGS: Record<string, Lang> = {
    js: { c: SLASH, s: `${BT}|${DQ}|${SQ}`, k: JS, code: true },
    ts: {
      c: SLASH,
      s: `${BT}|${DQ}|${SQ}`,
      k: `${JS} interface type enum implements private public protected readonly as namespace declare abstract keyof any number string boolean never unknown`,
      code: true
    },
    py: {
      c: HASH,
      s: String.raw`"""[\s\S]*?"""|'''[\s\S]*?'''|[rbf]?${DQ}|[rbf]?${SQ}`,
      x: [['attr', String.raw`@[\w.]+`]],
      k: 'and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield print',
      code: true
    },
    json: { s: DQ, x: [['attr', String.raw`${DQ}(?=\s*:)`]], k: 'true false null' },
    html: {
      c: String.raw`<!--[\s\S]*?-->`,
      s: `${DQ}|${SQ}`,
      x: [
        ['keyword', String.raw`<\/?[\w:-]+|\/?>`],
        ['attr', String.raw`(?<![\w:-])[\w:-]+(?==)`]
      ],
      n: false
    },
    css: {
      c: BLOCK,
      x: [
        ['keyword', String.raw`@[\w-]+|!important`],
        ['attr', String.raw`(?<![\w-])[\w-]+(?=\s*:[^:])`],
        ['number', String.raw`#[\dA-Fa-f]{3,8}\b|(?<![\w.])-?(?:\d+(?:\.\d+)?|\.\d+)(?:px|em|rem|%|vh|vw|s|ms|deg|fr)?\b`]
      ]
    },
    sh: {
      c: String.raw`(?<![\w$])#[^\n]*`,
      x: [['attr', String.raw`\$\{[^}\n]*\}|\$\w+|\$[@#?*!$-]`]],
      k: 'if then else elif fi for while until do done case esac function in return export local echo exit source cd set unset read shift sudo'
    },
    ps: {
      c: String.raw`<#[\s\S]*?#>|#[^\n]*`,
      x: [
        ['attr', String.raw`\$[\w:]+`],
        ['fn', String.raw`\b[a-z]+-[a-z]\w*`]
      ],
      f: 'i',
      k: 'function param if else elseif foreach for while do switch return try catch finally throw begin process end in'
    },
    c: c(C),
    cpp: c(`${C} class namespace template typename public private protected virtual override new delete this using try catch throw nullptr std`),
    cs: c(
      'abstract as base bool break byte case catch char class const continue decimal default delegate do double else enum event false finally float for foreach if in int interface internal is lock long namespace new null object out override params private protected public readonly ref return sealed short static string struct switch this throw true try typeof uint ulong using var virtual void while async await get set'
    ),
    java: c(
      'abstract boolean break byte case catch char class continue default do double else enum extends final finally float for if implements import instanceof int interface long new null package private protected public return short static super switch this throw throws true false try var void while'
    ),
    go: c(
      'break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var nil true false string int int64 float64 bool error byte rune make len append'
    ),
    rust: c(
      'as async await break const continue crate else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while i32 i64 u8 u32 u64 usize f64 bool str Some None Ok Err'
    ),
    kotlin: c('as break class continue do else false for fun if in interface is null object package return super this throw true try typealias val var when while import private public override data'),
    swift: c(
      'as break case class continue default defer do else enum extension false for func guard if import in init let nil private protocol public return self static struct switch throw throws true try var while'
    ),
    sql: {
      c: String.raw`--[^\n]*|${BLOCK}`,
      s: SQ,
      f: 'i',
      k: 'select from where and or not insert into values update set delete create table index drop alter join left right inner outer on as group by order having limit offset null is in like distinct union all primary key foreign references default exists case when then else end count sum avg min max asc desc integer text varchar'
    },
    lua: {
      c: String.raw`--\[\[[\s\S]*?\]\]|--[^\n]*`,
      s: String.raw`\[\[[\s\S]*?\]\]|${DQ}|${SQ}`,
      k: 'and break do else elseif end false for function goto if in local nil not or repeat return then true until while',
      code: true
    },
    yaml: { c: String.raw`(?<!\S)#[^\n]*`, x: [['attr', String.raw`(?<=^[ \t]*(?:- )?)[\w.-]+(?=:(?:\s|$))`]], k: 'true false null yes no', f: 'm' },
    diff: {
      s: false,
      n: false,
      x: [
        ['add', String.raw`^\+[^\n]*`],
        ['del', String.raw`^-[^\n]*`],
        ['meta', String.raw`^@@[^\n]*`]
      ],
      f: 'm'
    }
  };
  const ALIAS: Record<string, string> = {
    javascript: 'js',
    jsx: 'js',
    mjs: 'js',
    cjs: 'js',
    typescript: 'ts',
    tsx: 'ts',
    python: 'py',
    xml: 'html',
    svg: 'html',
    htm: 'html',
    bash: 'sh',
    shell: 'sh',
    zsh: 'sh',
    console: 'sh',
    powershell: 'ps',
    ps1: 'ps',
    pwsh: 'ps',
    h: 'c',
    'c++': 'cpp',
    cc: 'cpp',
    hpp: 'cpp',
    csharp: 'cs',
    'c#': 'cs',
    golang: 'go',
    rs: 'rust',
    kt: 'kotlin',
    yml: 'yaml',
    patch: 'diff'
  };

  const compiled = new Map<string, { classes: string[]; re: RegExp }>();
  function grammar(lang?: string | null) {
    const low = lang?.toLowerCase() ?? '',
      name = ALIAS[low] ?? low;
    const def = LANGS[name];
    if (!def) return null;
    if (!compiled.has(name)) {
      // every source above uses only (?:…) and lookarounds, so group i+1 is rule i
      const rules = [
        ['comment', def.c],
        ...(def.x ?? []),
        ['string', def.s ?? `${DQ}|${SQ}`],
        ['keyword', def.k && String.raw`\b(?:${def.k.replace(/ /g, '|')})\b`],
        ['number', def.n !== false && NUM],
        ...(def.code ? CODE : [])
      ].filter((r): r is [string, string] => !!r[1]);
      compiled.set(name, { classes: rules.map(([cls]) => cls), re: new RegExp(rules.map(([, src]) => `(${src})`).join('|'), `g${def.f ?? ''}`) });
    }
    return compiled.get(name);
  }

  function tokens(code: string, lang?: string | null): [string | null, string][] {
    const g = grammar(lang);
    if (!g) return [[null, code]];
    const out: [string | null, string][] = [];
    let last = 0;
    for (const m of code.matchAll(g.re)) {
      if (!m[0]) continue;
      if (m.index > last) out.push([null, code.slice(last, m.index)]);
      out.push([g.classes[m.slice(1).findIndex((x) => x !== undefined)], m[0]]);
      last = m.index + m[0].length;
    }
    if (last < code.length) out.push([null, code.slice(last)]);
    return out;
  }

  function highlight(code: string, lang?: string | null) {
    const f = document.createDocumentFragment();
    for (const [cls, text] of tokens(code, lang)) f.append(cls ? Object.assign(document.createElement('span'), { className: `tok-${cls}`, textContent: text }) : text);
    return f;
  }

  return { tokens, highlight };
})();

export { Highlight };
