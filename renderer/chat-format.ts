// Chat text as DOM nodes (never innerHTML: it comes from other people): the markdown (composer.js's rules), @mentions,
// code blocks, pf: links to a channel or a message, a room emoji's picture. A page module (load-time code uses only earlier
// files), the first of chat's (S6, #505: chat-format, chat-media, chat-send, message-actions, song-chat, unread, chat).
import './admin.js';
import './pics.js';
import './composer.js';
import { flashAt, myName, showChannel } from './chat.js';
import { notice } from './admin.js';
import { pingsOf } from './alerts.js';
import { $, el, setIcon, state } from './app.js';
import { FORMAT, mdLines } from './composer.js';
import { FILE_TAG } from './files.js';
import { Highlight } from './highlight.js';
import { jamLink } from './jam.js';
import { voiceTap, voiceTitle } from './voice.js';
// ---------- chat extras: formatting, mentions, unread, typing, search ----------
// Discord-style markdown (composer.js FORMAT, mdLines), built from DOM nodes (never innerHTML: text comes from other people).
// Lines first: headings, quotes and lists (none: the text as before); then the marks inside them.
import type { Msg } from './chat.js';
function formatText(text: string): DocumentFragment {
  const lines: { kind: string; mark: string; body: string; n?: number }[] = mdLines(text);
  if (!lines.some((l) => l.mark)) return formatInline(text);
  const out = document.createDocumentFragment(),
    group = (k: string) => (k === 'code' ? 'text' : k);
  for (let i = 0, j; i < lines.length; i = j) {
    const { kind, n } = lines[i];
    for (j = i + 1; j < lines.length && !/^h/.test(kind) && group(lines[j].kind) === group(kind); j++);
    const bodies = lines.slice(i, j).map((l) => l.body);
    if (group(kind) === 'text') out.append(formatInline(bodies.join('\n')));
    else if (kind === 'quote') out.append(el('blockquote', {}, formatText(bodies.join('\n'))));
    else if (kind === 'ul' || kind === 'ol') out.append(mdList(kind, n, bodies));
    else out.append(el(`h${+kind[1] + 2}`, { className: `md-${kind}` }, formatInline(bodies[0]))); // # is an h3: the page's own come first
  }
  return out;
}
// a list as divs with list roles: a message is an li, and .messages li rules (and code) are for messages
function mdList(kind: string, n: number | undefined, bodies: string[]) {
  const list = el('div', { className: `md-list md-${kind}`, role: 'list' }, ...bodies.map((b) => el('div', { role: 'listitem' }, formatInline(b))));
  if (kind === 'ol') list.style.counterReset = `list-item ${n! - 1}`; // its first number
  return list;
}
function formatInline(text: string): DocumentFragment {
  const out = document.createDocumentFragment();
  let last = 0;
  for (const m of text.matchAll(FORMAT)) {
    out.append(mentionsIn(text.slice(last, m.index)));
    last = m.index + m[0].length;
    const [, lang, block, code, linkText, linkTo, link, spoiler, bold, under, strike, i1, i2, song, at, custom, pfVoice, pfChannel, pfId] = m;
    if (song) out.append(jamLink(song, Number(at)));
    else if (custom) out.append(emojiNode(m[0]));
    else if (pfChannel) out.append(pfVoice || !pfId ? channelLink(pfChannel, !!pfVoice) : msgLink(pfChannel, Number(pfId)));
    else if (block !== undefined) out.append(codeBlock(block, lang));
    else if (code !== undefined) out.append(el('code', { textContent: code }));
    // a new window: the desktop app's main.js sends https links to the browser (shell.openExternal); never navigates
    else if (link) out.append(el('a', { href: link, textContent: link, target: '_blank', rel: 'noopener noreferrer' }));
    // [text](link): text that looks like an address shows the real one (no [paypal.com](elsewhere)); it shows on hover too
    else if (linkTo) out.append(el('a', { href: linkTo, textContent: /\w\.[a-z]{2,}/i.test(linkText) ? linkTo : linkText, title: linkTo, target: '_blank', rel: 'noopener noreferrer' }));
    else if (spoiler !== undefined) {
      const hid = el('span', {}, formatInline(spoiler));
      hid.setAttribute('aria-hidden', 'true'); // a screen reader says "Spoiler" until it's shown
      const s = el('span', { className: 'spoiler', tabIndex: 0, title: 'Spoiler: click to show' }, hid);
      s.setAttribute('role', 'button');
      s.setAttribute('aria-label', 'Spoiler');
      const show = () => {
        s.classList.add('shown');
        hid.removeAttribute('aria-hidden');
        for (const a of ['role', 'tabindex', 'title', 'aria-label']) s.removeAttribute(a);
      };
      s.onclick = (e: MouseEvent) => {
        if (!s.classList.contains('shown')) {
          e.stopPropagation();
          show();
        }
      };
      s.onkeydown = (e: KeyboardEvent) => {
        if ((e.key === 'Enter' || e.key === ' ') && !s.classList.contains('shown')) {
          e.preventDefault();
          show();
        }
      };
      out.append(s);
    } else out.append(el(bold !== undefined ? 'b' : under !== undefined ? 'u' : strike !== undefined ? 's' : 'i', {}, formatInline(bold ?? under ?? strike ?? i1 ?? i2)));
  }
  out.append(mentionsIn(text.slice(last)));
  return out;
}
// ```lang blocks: colored by Highlight (highlight.js), the language in the corner, a Copy button
function codeBlock(code: string, lang = '') {
  const copy = setIcon(el('button', { type: 'button', className: 'btn-ghost btn-icon code-copy' }), 'copy', 'Copy code');
  copy.onclick = () =>
    navigator.clipboard.writeText(code).then(
      () => {
        setIcon(copy, 'check', 'Copied');
        setTimeout(() => setIcon(copy, 'copy', 'Copy code'), 1000);
      },
      () => {}
    );
  return el(
    'div',
    { className: 'code-block' },
    el('div', { className: 'code-head' }, el('span', { textContent: lang.toLowerCase() }), copy),
    el('pre', {}, el('code', {}, Highlight.highlight(code, lang)))
  );
}

// @mentions: @name of someone here (names may have spaces), or @everyone. Yours are highlighted and notify you.

const mentionOf = rules.mentionOf; // the room server's peek summary counts mentions the same way (#744)
const mentionsMe = (m: Msg) => m.from !== state.me && pingsOf(m, mentionOf(['everyone', myName()]).test(m.text));
let mentionCache: { key: string; re?: RegExp } = { key: '' };
function mentionsIn(s: string) {
  const names = [...new Set(['everyone', myName(), ...state.members.map((m) => m.name)])].sort((a, b) => b.length - a.length); // longest first
  if (mentionCache.key !== names.join('\n')) mentionCache = { key: names.join('\n'), re: mentionOf(names) };
  const out = document.createDocumentFragment();
  let last = 0;
  for (const m of s.matchAll(mentionCache.re!)) {
    const me = /^(everyone)$/i.test(m[1]) || m[1].toLowerCase() === myName().toLowerCase();
    out.append(s.slice(last, m.index), el('span', { className: me ? 'mention me' : 'mention', textContent: m[0] }));
    last = m.index + m[0].length;
  }
  out.append(s.slice(last));
  return out;
}

// A message's link, pf:<channel>/<id> (its Copy link; room-relative: the same room's app opens it, in any channel it can show). Pasted
// into a message it is drawn as a button quoting the message when it is loaded; a click opens its channel and jumps to it.
function msgLink(c: string, id: number) {
  const m = state.history[c]?.find((x) => x.id === id);
  const quote = m ? `${m.name}: ${m.text.replace(FILE_TAG, '').slice(0, 60)}` : 'a message';
  const b = el('button', { type: 'button', className: 'link msg-link', textContent: `# ${c} › ${quote}`, title: 'Jump to that message' });
  b.onclick = () => {
    if (!state.channels.includes(c)) return notice(`There's no #${c} in this room.`);
    if (c !== state.channel || state.dm) $('channels').querySelectorAll('.channel')[state.channels.indexOf(c)].click(); // as its sidebar button does
    if (!$('messages').querySelector(`li[data-id="${id}"]`)) return notice("That message is older than what's loaded, or deleted.");
    flashAt($('messages'), ['id', id], true);
  };
  return b;
}
// a channel's link, pf:<name> or pf:voice:<name> (its right-click's Copy link): a click opens it, or joins the voice channel
function channelLink(c: string, voice: boolean) {
  const b = el('button', { type: 'button', className: 'link msg-link', textContent: voice ? `🔊 ${voiceTitle(c)}` : `# ${c}`, title: voice ? 'Join this voice channel' : 'Open this channel' });
  b.onclick = () => {
    if (!(voice ? state.voiceChannels : state.channels).includes(c)) return notice(voice ? `There's no voice channel ${c} in this room.` : `There's no #${c} in this room.`);
    if (voice) voiceTap(c);
    else showChannel(c);
  };
  return b;
}

// a room emoji's picture (an <img>, never CSS url(): the pictures come from other people), else the text as it is
function emojiNode(key: string) {
  const x = state.emoji?.find((e: { name: string; pic: string }) => `:${e.name}:` === key);
  return x ? el('img', { className: 'emoji', src: x.pic, alt: key, title: key }) : document.createTextNode(key);
}
export { emojiNode, formatText, mentionOf, mentionsMe };
