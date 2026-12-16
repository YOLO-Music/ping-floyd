// The message box's markdown (#723): the rules chat.js formatText draws messages with, and the rich box that writes them
// for you: a formatting bar (Aa), shortcuts, list Enter, rich paste, and the live look (a mirror over a box whose text is
// clear, so IME, spellcheck, undo, paste and screen readers keep the real textarea). Messages stay plain markdown text.
// A page module (index.html: after ui.js, before chat.js; no load-time code) and dual-format: test/composer.test.js.
import { MAC } from './sdp.js';
import { uiId, uiMenu, uiPicker, uiPopover } from './ui.js';

// ---------- the markdown (pure)
// Discord-style inline marks. The leftmost match wins, and at the same spot the earlier alternative: code first (nothing
// inside is formatted), then links (so * and _ in a URL stay), then spoiler, bold, underline, strike, italic, which are
// formatted inside too. \x60 is the backquote. d: each group's indices (the box's live look and its bar read them).
const FORMAT = new RegExp(
  [
    String.raw`\x60\x60\x60(?:([\w+#-]+)\n)?\n?([\s\S]+?)\n?\x60\x60\x60`, // ```lang (1) newline code (2)```
    String.raw`\x60([^\x60\n]+)\x60`, // `code` (3)
    String.raw`\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)`, // [text](link) (4, 5)
    String.raw`(https?:\/\/\S*[^\s)\]}>.,!?;:'"])`, // a link (6), minus trailing punctuation, like imagesIn
    String.raw`\|\|([\s\S]+?)\|\|`, // ||spoiler|| (7)
    String.raw`\*\*([\s\S]+?)\*\*`, // **bold** (8)
    String.raw`__([\s\S]+?)__`, // __underline__ (9), as Discord
    String.raw`~~([\s\S]+?)~~`, // ~~strike~~ (10)
    String.raw`\*(?![\s*])([^*\n]+?)(?<!\s)\*`, // *italic* (11), not "2 * 3 * 4"
    String.raw`(?<!\w)_([^_\n]+?)_(?!\w)`, // _italic_ (12), not snake_case_names
    String.raw`jam:([\w-]{1,40})@(\d{1,4})\b`, // a jam song at a bar (13, 14): jam.js shareSpot
    String.raw`:([a-z0-9_]{2,32}):`, // a room emoji (15), when the room has one by that name
    String.raw`(?<!\w)pf:(voice:)?([\w-]{1,40})(?:\/(\d{1,9}))?\b` // a message (17, 18: its Copy link), a channel (17), a voice channel (16, 17)
  ].join('|'),
  'gd'
);
// FORMAT's group → the kind of span it is (its text is that group; the rest of the match is marks)
const KINDS: (string | undefined)[] = [, , 'block', 'code', 'link', , 'link', 'spoiler', 'bold', 'underline', 'strike', 'italic', 'italic'];
const NESTS = 7; // from spoiler on, marks are formatted inside

// The formatted spans in text, nested ones too: { kind, start, end, inner: [from, to], lang? }, offsets into text
type Span = { kind: string; start: number; end: number; inner: [number, number]; lang?: string };
// the box: its text and selection
type Box = { value: string; start: number; end: number };
function mdSpans(text: string, at = 0): Span[] {
  const out: Span[] = [];
  for (const m of text.matchAll(FORMAT)) {
    const k = KINDS.findIndex((kind, i) => kind && m[i] !== undefined);
    if (k < 0) continue;
    const [s, e] = m.indices![k]!;
    out.push({ kind: KINDS[k]!, start: at + m.index, end: at + m.index + m[0].length, inner: [at + s, at + e], ...(k === 2 && { lang: m[1] ?? '' }) });
    if (k >= NESTS) out.push(...mdSpans(m[k]!, at + s));
  }
  return out;
}

// Each line's block: a heading (h1 to h3), quote, ul or ol mark at its start (`mark`, then `body`; n: an ol's number), or
// none (text). Lines of a ``` block are code: nothing in them is a mark. After `>>> ` every line is quoted.
const LINE = /^(?:(#{1,3}) |(>>> )|(> )|[-*] |(\d{1,9})\. )/;
type Line = { kind: string; mark: string; body: string; n?: number };
function mdLines(text: string): Line[] {
  let fence = false,
    rest = false;
  return text.split('\n').map((line) => {
    if (rest) return { kind: 'quote', mark: '', body: line };
    const odd = (line.match(/```/g) ?? []).length % 2 === 1,
      code = fence || odd;
    if (odd) fence = !fence;
    const m = !code && LINE.exec(line);
    if (!m) return { kind: code ? 'code' : 'text', mark: '', body: line };
    const [mark, h, all, one, n] = m as RegExpExecArray & [string];
    rest = !!all;
    return { kind: h ? `h${h.length}` : all || one ? 'quote' : n ? 'ol' : 'ul', mark, body: line.slice(mark.length), ...(n && { n: +n }) };
  });
}

// The box's live look: [text, classes] runs that join back to exactly text (the mirror draws them over the box)
function mdLook(text: string) {
  const iv = mdSpans(text).flatMap((s): [number, number, string][] => [
    [s.start, s.inner[0], 'md-mark'],
    [...s.inner, `md-${s.kind}`],
    [s.inner[1], s.end, 'md-mark']
  ]);
  let at = 0;
  for (const l of mdLines(text)) {
    if (l.mark) iv.push([at, at + l.mark.length, 'md-mark']);
    if (l.kind !== 'text' && l.kind !== 'code') iv.push([at, at + l.mark.length + l.body.length, `md-${l.kind}`]);
    at += l.mark.length + l.body.length + 1;
  }
  const cuts = [...new Set([0, text.length, ...iv.flatMap(([a, b]) => [a, b])])].sort((a, b) => a - b),
    runs: [string, string][] = [];
  for (let i = 1; i < cuts.length; i++) {
    const [a, b] = [cuts[i - 1]!, cuts[i]!];
    runs.push([text.slice(a, b), [...new Set(iv.filter(([x, y]) => x <= a && b <= y).map(([, , c]) => c))].join(' ')]);
  }
  return runs;
}

// ---------- the box's edits (pure): each takes the box { value, start, end } (its selection) and gives the next one
const WRAP: Record<string, string> = { bold: '**', underline: '__', strike: '~~', spoiler: '||', code: '`', italic: '*' }; // longest first
const MARK: Record<string, string> = { quote: '> ', ul: '- ', h1: '# ', h2: '## ', h3: '### ' };
const lineAt = (value: string, pos: number) => value.slice(0, pos).split('\n').length - 1;
// an empty pair the caret sits in (`**|**`: just pressed), the longest marks first
const pairAt = (value: string, pos: number) => Object.keys(WRAP).find((k) => value.slice(pos - WRAP[k]!.length, pos) === WRAP[k] && value.startsWith(WRAP[k]!, pos));

// What's on where the caret is: the inline kinds around it, and its line's kind (the bar's pressed buttons)
function mdActive({ value, start, end = start }: { value: string; start: number; end?: number }) {
  const on = new Set(mdSpans(value).flatMap((s) => (s.inner[0] <= start && end <= s.inner[1] ? [s.kind] : [])));
  const pair = start === end && pairAt(value, start);
  if (pair) on.add(pair);
  on.add(mdLines(value)[lineAt(value, start)]!.kind);
  return on;
}

// Bold, italic, underline, strike, code or spoiler: on around the selection (its spaces stay outside) or the caret (between
// the marks); off when the selection or caret is in one already. A code selection over lines is a block.
function mdToggle(box: Box, kind: string): Box {
  const { value, start, end } = box,
    w = WRAP[kind]!;
  if (kind === 'code' && value.slice(start, end).includes('\n')) return mdBlock(box);
  const on = mdSpans(value).find((s) => s.kind === kind && s.inner[0] <= start && end <= s.inner[1]);
  if (on) {
    const cut = on.inner[0] - on.start;
    return { value: value.slice(0, on.start) + value.slice(...on.inner) + value.slice(on.end), start: start - cut, end: end - cut };
  }
  if (start === end && pairAt(value, start) === kind) return { value: value.slice(0, start - w.length) + value.slice(start + w.length), start: start - w.length, end: start - w.length };
  const sel = value.slice(start, end),
    s = start + sel.length - sel.trimStart().length,
    e = Math.max(s, end - (sel.length - sel.trimEnd().length));
  return { value: value.slice(0, s) + w + value.slice(s, e) + w + value.slice(e), start: s + w.length, end: e + w.length };
}

// A ``` block around the selection, on lines of its own; off when the selection is in one
function mdBlock({ value, start, end }: Box): Box {
  const on = mdSpans(value).find((s) => s.kind === 'block' && s.start <= start && end <= s.end);
  if (on) {
    const cut = on.inner[0] - on.start,
      len = on.inner[1] - on.inner[0];
    return { value: value.slice(0, on.start) + value.slice(...on.inner) + value.slice(on.end), start: Math.max(on.start, start - cut), end: Math.min(on.start + len, end - cut) };
  }
  const open = `${start && value[start - 1] !== '\n' ? '\n' : ''}\`\`\`\n`,
    close = `\n\`\`\`${end < value.length && value[end] !== '\n' ? '\n' : ''}`;
  return { value: value.slice(0, start) + open + value.slice(start, end) + close + value.slice(end), start: start + open.length, end: end + open.length };
}

// The language of the ``` block the caret is in ('' none); null when it's in none
function mdLang({ value, start, end }: Box, lang: string): Box | null {
  const on = mdSpans(value).find((s) => s.kind === 'block' && s.start <= start && end <= s.end);
  if (!on) return null;
  const from = on.start + 3,
    old = /^[\w+#-]*\n/.exec(value.slice(from))?.[0] ?? '',
    put = `${lang}\n`,
    d = put.length - old.length;
  return { value: value.slice(0, from) + put + value.slice(from + old.length), start: start + d, end: end + d };
}

// A quote, list or heading on the selected lines (a list numbered from 1), replacing another mark; off when all have it
function mdLine({ value, start, end }: Box, kind: string): Box {
  const a = value.lastIndexOf('\n', start - 1) + 1,
    last = end > start && value[end - 1] === '\n' ? end - 1 : end; // a selection to a line's start leaves that line out
  let b = value.indexOf('\n', last);
  if (b < 0) b = value.length;
  const lines = mdLines(value.slice(a, b)),
    off = lines.every((l) => l.kind === kind),
    text = lines.map((l, i) => (off ? '' : kind === 'ol' ? `${i + 1}. ` : MARK[kind]) + l.body).join('\n'),
    d = text.length - (b - a);
  if (lines.length > 1) return { value: value.slice(0, a) + text + value.slice(b), start: a, end: a + text.length };
  return { value: value.slice(0, a) + text + value.slice(b), start: Math.max(a, start + d), end: Math.max(a, end + d) };
}

// Enter in a list item: the next item (an ol counts on); on an empty one, the list ends (its mark goes). null: not in a list
function mdEnter({ value, start, end }: Box): Box | null {
  if (start !== end) return null;
  const l = mdLines(value)[lineAt(value, start)]!;
  if (l.kind !== 'ul' && l.kind !== 'ol') return null;
  const a = value.lastIndexOf('\n', start - 1) + 1;
  if (!l.body.trim()) return { value: value.slice(0, a) + value.slice(a + l.mark.length), start: a, end: a };
  const mark = l.kind === 'ol' ? `${l.n! + 1}. ` : l.mark;
  return { value: `${value.slice(0, start)}\n${mark}${value.slice(start)}`, start: start + 1 + mark.length, end: start + 1 + mark.length };
}

// A link from the link popover: [text](url), or the bare url when there's no other text; null: not a web address
function mdLink(text: string, url: string) {
  let u = url.trim();
  if (u && !/^[a-z][\w+.-]*:/i.test(u)) u = `https://${u}`; // example.com
  if (!/^https?:\/\/[^\s)]+$/i.test(u)) return null;
  const t = text.replace(/[\]\n]/g, ' ').trim();
  return t && t !== u ? `[${t}](${u})` : u;
}

// Pasted HTML (a web page, Word, Google Docs) as markdown: bold, italic, underline, strike, links, lists and code; the rest
// is its text. node: the parsed body (DOMParser: inert, nothing loads or runs).
function mdFromHtml(node: Element): string {
  if (node.nodeType === 3) return node.nodeValue!.replace(/\s+/g, ' ');
  if (node.nodeType !== 1) return '';
  const tag = node.nodeName.toLowerCase(),
    st = node.getAttribute('style') ?? ''; // read as text: the page's CSP drops style attributes, a parsed one's too
  if (/^(script|style|head|title|template)$/.test(tag)) return '';
  if (tag === 'br') return '\n';
  if (tag === 'pre') return `\n\`\`\`\n${node.textContent!.replace(/\n$/, '')}\n\`\`\`\n`;
  if (/^(code|tt|kbd|samp)$/.test(tag)) return node.textContent!.includes('\n') ? `\n\`\`\`\n${node.textContent}\n\`\`\`\n` : `\`${node.textContent!.replace(/`/g, '')}\``;
  let out = [...node.childNodes].map((c) => mdFromHtml(c as Element)).join(''); // text nodes too: the nodeType checks above
  const href = tag === 'a' ? (node.getAttribute('href') ?? '') : '';
  if (/^https?:\/\//i.test(href)) return mdLink(out, href) ?? out;
  if (tag === 'li') return `\n${node.parentNode?.nodeName === 'OL' ? `${[...node.parentNode.children].indexOf(node) + 1}. ` : '- '}${out.trim()}\n`;
  if (/^(p|div|ul|ol|h[1-6]|blockquote|tr|table|section|article|header|footer|figure)$/.test(tag)) return `\n${out}\n`;
  const wrap = (m: string) => {
    const t = out.trim();
    if (t) out = out.replace(t, () => m + t + m); // spaces stay outside the marks
  };
  const weight = /font-weight:\s*(\w+)/i.exec(st)?.[1] ?? '';
  if (((tag === 'b' || tag === 'strong') && !/^(normal|[1-4]00)$/.test(weight)) || +weight >= 600 || weight === 'bold') wrap('**'); // Google Docs wraps all in <b style="font-weight:normal">
  if (/^(i|em|cite)$/.test(tag) || /font-style:\s*italic/i.test(st)) wrap(out.trim().startsWith('*') ? '_' : '*');
  if (tag === 'u' || /text-decoration[\w-]*:[^;]*underline/i.test(st)) wrap('__');
  if (/^(s|strike|del)$/.test(tag) || /text-decoration[\w-]*:[^;]*line-through/i.test(st)) wrap('~~');
  return out;
}
const mdTidy = (md: string) =>
  md
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n[ \t]+/g, '\n')
    .replace(/\n{2,}/g, '\n') // a line per paragraph and item, as a chat message
    .trim();

// ---------- the rich box (DOM)
const FMT: [kind: string, icon: string, label: string, key: string][] = [
  // [kind, icon, label, key]: the bar's buttons; the rest are in its ⋯
  ['bold', 'bold', 'Bold', 'B'],
  ['italic', 'italic', 'Italic', 'I'],
  ['underline', 'underline', 'Underline', 'U'],
  ['strike', 'strikethrough', 'Strikethrough', 'Shift+X'],
  ['code', 'code', 'Inline code', 'E'],
  ['link', 'link', 'Link', 'K'],
  ['ul', 'list', 'Bulleted list', 'Shift+8'],
  ['ol', 'list-ordered', 'Numbered list', 'Shift+7']
];
const MORE: [kind: string, label: string, key?: string][] = [
  ['block', 'Code block', 'Shift+C'],
  ['quote', 'Quote', 'Shift+9'],
  ['spoiler', 'Spoiler'],
  ['h1', 'Heading 1'],
  ['h2', 'Heading 2'],
  ['h3', 'Heading 3']
];
// Ctrl/⌘ + these: the key (Shift: its code, the same on every layout) → the kind
const FMT_KEYS: Record<string, string> = { b: 'bold', i: 'italic', u: 'underline', e: 'code', k: 'link', KeyX: 'strike', KeyC: 'block', Digit9: 'quote', Digit7: 'ol', Digit8: 'ul' };
const LANG_OPTS = [
  ['', 'Plain text'],
  ['js', 'JavaScript'],
  ['ts', 'TypeScript'],
  ['py', 'Python'],
  ['json', 'JSON'],
  ['html', 'HTML'],
  ['css', 'CSS'],
  ['sh', 'Shell'],
  ['ps', 'PowerShell'],
  ['sql', 'SQL'],
  ['lua', 'Lua'],
  ['yaml', 'YAML'],
  ['diff', 'Diff']
].map(([value, label]) => ({ value, label }));
const fmtKey = (k: string) => `${typeof MAC !== 'undefined' && MAC ? '⌘' : 'Ctrl+'}${k}`;

// Makes a textarea rich: wraps it with its mirror and adds the bar (toggle: an Aa button after it opens the bar above its
// .composer; else the bar shows above the box, as in the edit box). Returns the wrapper (remove it to remove the box).
function richBox(ta: HTMLTextAreaElement, toggle = true) {
  const native = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(ta), 'value')!,
    doc = () => ta.ownerDocument; // the song's chat moves to its own window (jam.js popOut)
  const wrap = el('div', { className: 'rich' }),
    mirror = el('div', { className: 'rich-mirror' }),
    said = el('span', { className: 'sr-only', role: 'status' });
  mirror.setAttribute('aria-hidden', 'true'); // the textarea is what's read
  ta.before(wrap);
  wrap.append(mirror, ta, said);
  const box = (): Box => ({ value: ta.value, start: ta.selectionStart, end: ta.selectionEnd });

  // the mirror: the same box (font, padding, size, scroll) with the runs styled
  let width = 0;
  const fit = () => {
    if (ta.clientWidth !== width && (width = ta.clientWidth) && ta.style.height) {
      ta.style.height = 'auto'; // a new width: its height fits its lines again (chat.js fitInput), not the ones it had when narrow
      ta.style.height = `${ta.scrollHeight}px`;
    }
    const cs = doc().defaultView!.getComputedStyle(ta);
    for (const p of ['fontFamily', 'fontSize', 'fontWeight', 'lineHeight', 'letterSpacing', 'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft', 'tabSize'] as const) mirror.style[p] = cs[p];
    Object.assign(mirror.style, { top: `${ta.offsetTop}px`, left: `${ta.offsetLeft}px`, width: `${ta.clientWidth}px`, height: `${ta.clientHeight}px` });
    mirror.scrollTop = ta.scrollTop;
  };
  const paint = () => {
    mirror.replaceChildren(...mdLook(ta.value).map(([t, c]) => (c ? el('span', { className: c, textContent: t }) : t)), '\n'); // the \n: a last empty line shows
    mirror.scrollTop = ta.scrollTop;
    pressed();
  };
  Object.defineProperty(ta, 'value', {
    configurable: true,
    get: () => native.get!.call(ta),
    set: (v: string) => {
      native.set!.call(ta, v);
      paint();
    }
  }); // every .value = (drafts, sending, ↑ recall) repaints
  ta.addEventListener('input', paint);
  ta.addEventListener('scroll', () => (mirror.scrollTop = ta.scrollTop));
  new ResizeObserver(fit).observe(ta);

  // an edit as the user's own typing: one undo step, an input event (drafts, typing, the box's height)
  const apply = (next: Box | null) => {
    if (!next) return;
    ta.focus();
    const v = ta.value,
      n = next.value;
    if (n !== v) {
      let a = 0,
        b = 0;
      while (a < v.length && a < n.length && v[a] === n[a]) a++;
      while (b < v.length - a && b < n.length - a && v[v.length - 1 - b] === n[n.length - 1 - b]) b++;
      ta.setSelectionRange(a, v.length - b);
      const ins = n.slice(a, n.length - b);
      if (!doc().execCommand(ins ? 'insertText' : 'delete', false, ins)) {
        ta.value = n;
        ta.dispatchEvent(new Event('input', { bubbles: true }));
      }
    }
    ta.setSelectionRange(next.start, next.end);
    pressed();
  };
  const label = (kind: string) => FMT.find((f) => f[0] === kind)?.[2] ?? MORE.find((f) => f[0] === kind)![1];
  const act = (kind: string) => {
    if (kind === 'link') return openLink();
    const b = box();
    apply(WRAP[kind] ? mdToggle(b, kind) : kind === 'block' ? mdBlock(b) : mdLine(b, kind));
    said.textContent = `${label(kind)}${mdActive(box()).has(kind) || (kind === 'block' && mdLang(box(), '')) ? '' : ' off'}`;
  };

  // the bar: a toolbar (one Tab stop, ← → Home End move) of icon buttons, a ⋯ for the rest, and a ``` block's language
  const bar = el('div', { className: 'rich-bar', role: 'toolbar', ariaLabel: 'Formatting', id: uiId('fmt') });
  const btns = FMT.map(([kind, icon, name, key]) => {
    const b = setIcon(el('button', { type: 'button', className: 'rich-btn', tabIndex: -1 }), icon, `${name} (${fmtKey(key)})`);
    b.setAttribute('aria-label', name);
    b.setAttribute('aria-keyshortcuts', `${MAC ? 'Meta' : 'Control'}+${key}`);
    b.dataset.kind = kind;
    b.onclick = () => act(kind);
    return b;
  });
  btns[0]!.tabIndex = 0;
  const more = uiMenu(
    { ariaLabel: 'More formatting', title: 'More formatting', tabIndex: -1 },
    MORE.map(([kind, name, key]) => [name, () => act(kind), key ? { hint: fmtKey(key) } : undefined])
  );
  const lang = uiPicker({ ariaLabel: 'Code language', className: 'rich-lang', tabIndex: -1, hidden: true }, LANG_OPTS, '');
  lang.addEventListener('change', () => apply(mdLang(box(), lang.value)));
  bar.append(...btns, more, lang);
  const tools = (): HTMLElement[] => [...bar.querySelectorAll(':scope > button')].filter((b: HTMLElement) => !b.hidden);
  bar.addEventListener('pointerdown', (e: PointerEvent) => (e.target as Element).closest('.rich-btn') && e.preventDefault()); // the box keeps the focus (and a phone its keyboard)
  bar.addEventListener('focusin', (e: FocusEvent) => (e.target as Node).parentNode === bar && tools().forEach((b) => (b.tabIndex = b === e.target ? 0 : -1))); // not in its popovers
  bar.addEventListener('keydown', (e: KeyboardEvent) => {
    if ((e.target as Node).parentNode !== bar) return; // in the ⋯ or the picker
    const t = tools(),
      at = t.indexOf(e.target as HTMLElement),
      k = ({ ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: t.length - 1 } as Record<string, number>)[e.key];
    if (e.key === 'Escape') {
      e.preventDefault();
      ta.focus();
    }
    if (k === undefined) return;
    e.preventDefault();
    t[(k + t.length) % t.length]!.focus();
  });
  // pressed where the caret is; the language picker only in a ``` block
  function pressed() {
    if (bar.hidden) return;
    const on = mdActive(box());
    for (const b of btns) b.setAttribute('aria-pressed', on.has(b.dataset.kind));
    const block = mdSpans(ta.value).find((s) => s.kind === 'block' && s.start <= ta.selectionStart && ta.selectionEnd <= s.end);
    if (!block && lang.tabIndex === 0) [lang.tabIndex, btns[0]!.tabIndex] = [-1, 0]; // the toolbar's Tab stop never hides
    lang.hidden = !block;
    if (block && lang.value !== block.lang) lang.value = block.lang;
  }
  for (const type of ['select', 'keyup', 'pointerup', 'focus']) ta.addEventListener(type, pressed); // the caret moved

  // the link popover: its text (the selection) and address
  const linkText = el('input', { type: 'text', ariaLabel: 'Text to show', placeholder: 'Text to show', autocomplete: 'off' }),
    linkUrl = el('input', { type: 'text', inputMode: 'url', ariaLabel: 'Address', placeholder: 'https://', autocomplete: 'off', spellcheck: false }),
    linkErr = el('p', { className: 'rich-link-err', role: 'alert' }),
    linkAdd = el('button', { type: 'button', textContent: 'Add link' }),
    linkPop = el('div', { className: 'ui-pop rich-link', popover: 'auto', role: 'dialog', ariaLabel: 'Add a link' }, linkText, linkUrl, linkErr, linkAdd),
    linkBtn = btns.find((b) => b.dataset.kind === 'link');
  let linkAt: Box | null = null; // the selection it replaces
  uiPopover(linkBtn, linkPop, () => {
    linkAt = box();
    const sel = ta.value.slice(linkAt.start, linkAt.end),
      url = /^https?:\/\/\S+$/i.test(sel.trim());
    linkText.value = url ? '' : sel;
    linkUrl.value = url ? sel.trim() : '';
    linkErr.textContent = '';
  });
  linkPop.addEventListener('placed', () => (linkText.value ? linkUrl : linkText).focus());
  linkPop.addEventListener('toggle', (e: ToggleEvent) => e.newState === 'closed' && [linkBtn, doc().body].includes(doc().activeElement) && ta.focus());
  const addLink = () => {
    const md = mdLink(linkText.value, linkUrl.value);
    if (!md) {
      linkErr.textContent = 'That isn’t a web address';
      return linkUrl.focus();
    }
    linkPop.hidePopover();
    const { value, start, end } = linkAt!;
    apply({ value: value.slice(0, start) + md + value.slice(end), start: start + md.length, end: start + md.length });
  };
  linkAdd.onclick = addLink;
  linkPop.addEventListener('keydown', (e: KeyboardEvent) => {
    if (e.key === 'Enter') {
      e.preventDefault(); // not the message form's submit
      addLink();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      linkPop.hidePopover();
      ta.focus();
    }
  });
  const openLink = () => {
    show(true);
    if (!linkPop.matches(':popover-open')) linkBtn.click();
  };

  // the Aa button and where the bar goes
  const host = ta.closest('.composer');
  let aa: HTMLElement | null = null;
  const show = (on: boolean) => {
    bar.hidden = !on;
    aa?.setAttribute('aria-expanded', String(on));
    pressed();
  };
  if (toggle && host) {
    aa = el('button', { type: 'button', className: 'composer-btn rich-aa', title: 'Formatting', textContent: 'Aa' }) as HTMLButtonElement;
    aa.setAttribute('aria-label', 'Formatting');
    aa.setAttribute('aria-controls', bar.id);
    aa.onclick = () => {
      show(bar.hidden);
      ta.focus();
    };
    wrap.after(aa);
    host.before(bar);
    show(false);
  } else {
    wrap.prepend(bar);
    show(true);
  }

  // keys: list Enter, the shortcuts, Alt+F10 to the bar
  ta.addEventListener('keydown', (e) => {
    if (e.isComposing || e.defaultPrevented) return; // defaultPrevented: a suggestion was picked
    if (e.key === 'Enter' && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey) {
      const next = mdEnter(box());
      if (!next) return;
      e.preventDefault();
      return apply(next);
    }
    if (e.altKey && e.key === 'F10') {
      e.preventDefault();
      show(true);
      return tools()[0]!.focus();
    }
    const kind = (MAC ? e.metaKey : e.ctrlKey) && !e.altKey && FMT_KEYS[e.shiftKey ? e.code : e.key.toLowerCase()];
    if (!kind) return;
    e.preventDefault();
    act(kind);
  });
  // rich paste: as markdown, when that keeps more than the plain text
  ta.addEventListener('paste', (e) => {
    const html = e.clipboardData?.getData('text/html');
    if (!html || e.defaultPrevented || e.clipboardData!.files.length) return;
    const md = mdTidy(mdFromHtml(new DOMParser().parseFromString(html, 'text/html').body));
    if (!md || md === mdTidy(e.clipboardData!.getData('text/plain'))) return; // nothing gained: the browser pastes it
    e.preventDefault();
    apply({ value: ta.value.slice(0, ta.selectionStart) + md + ta.value.slice(ta.selectionEnd), start: ta.selectionStart + md.length, end: ta.selectionStart + md.length });
  });
  paint();
  fit();
  return wrap;
}

export { mdLines, FORMAT, richBox, mdSpans, mdLook, mdActive, mdToggle, mdBlock, mdLang, mdLine, mdEnter, mdLink };
