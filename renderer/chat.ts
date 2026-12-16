// Text chat's core: the channel list, a channel's history drawn (appendMessage), the New line and Jump to present,
// polls, search. Its jobs around it load first (chat-format … unread), and their names are re-exported here for the files
// that import them from chat.js. A page module (load-time code uses only earlier files).
import './unread.js';
import { formatText, mentionOf, mentionsMe } from './chat-format.js';
import { askGif, linkPreview, previewSeen, viewImage } from './chat-media.js';
import { draftsRead, showDraft } from './chat-send.js';
import { cancelReply, fwdLine, messageTools } from './message-actions.js';
import { chatName, isSongChat, openSongChat, set$songChatAt, songOf, songStuck } from './song-chat.js';
import { chatShown, markRead, paintNotify, seen, unreadBadge } from './unread.js';
import { notice } from './admin.js';
import { searchFilters } from './alerts.js';
import { $, el, iconOf, searchBox, send, showTab, state, urlFor } from './app.js';
import { FILE_TAG, fileCard } from './files.js';
import { jam, openSong } from './jam.js';
import { byline, paintBabyFace, phoneLayout, renderDm, renderDms } from './people.js';
import { MAX_PICS, imagesIn } from './pics.js';
import { audioFile, riffPlayer } from './riff.js';
import { setView } from './voice.js';
import type { Pic } from './chat-media.js';
// A chat message as the room sends it (a channel's, a song chat's or a DM; older stored ones lack some fields, and one
// still pending has no id)
type Msg = { id: number; channel: string; from: number; name: string; text: string; ts: number; [k: string]: any };
function renderChannels() {
  const drafts = draftsRead();
  $('channels').replaceChildren(
    ...state.channels.map((c) => {
      const b = el('button', { className: 'channel', onclick: () => showChannel(c) }, iconOf('hash'), c); // a Lucide # like the voice channels' speaker: the rows line up icon for icon
      unreadBadge(b, c);
      b.classList.toggle('draft', c in drafts);
      if (c in drafts) b.title = 'You have an unsent draft here';
      b.setAttribute('aria-current', c === state.channel && (phoneLayout.matches || document.body.dataset.view !== 'call'));
      return el('li', {}, b);
    })
  );
  $('channel-title').textContent = `# ${state.channel}`;
  $('channel-topic').textContent = $('channel-topic').title = rules.dict(state.topics)[state.channel] ?? ''; // the admins' one line (textContent: it's text from others)
  $('chat-input').placeholder = `Message #${state.channel}`;
  paintBaby();
  paintNotify();
  renderDms();
}
// /babytalk (#683): the header's chip (not in a DM: those stay as typed) and everyone's picture a baby (people.js babyUrl),
// drawn again for the room's new seed (#718)
let babySeedShown = -1;
function paintBaby() {
  $('babytalk-chip').hidden = !state.babytalk || !!state.dm;
  document.body.classList.toggle('babytalk', state.babytalk);
  if (!state.babytalk || babySeedShown === state.babySeed) return;
  babySeedShown = state.babySeed; // once per new seed, not on every render
  document.querySelectorAll<HTMLElement>('.avatar[data-baby]').forEach(paintBabyFace);
}
// a text channel shown (its button, a search result, a notification): it closes the open DM and a reply in progress
function showChannel(c: string) {
  state.dm = null;
  cancelReply(); // a reply belongs to its channel
  state.channel = c;
  setView('chat');
  renderMessages();
  showTab('chat');
}

const SEND = rules.SEND; // messages a join brings per channel
function renderMessages() {
  showDraft();
  previewSeen.disconnect(); // the old rows go: not kept alive waiting to be seen
  if (state.dm) {
    renderDm();
    return paintNewBar();
  }
  below = 0;
  // its top only when the whole history is here: a join brings the newest SEND
  // shortcut: the welcome's size cap can send fewer, so a busy channel with big messages may show it over a cut history; exact if the server said "that's all"
  const c = state.channel,
    start = (state.history[c]?.length ?? 0) < SEND && channelStart(el('span', { className: 'start-disc' }, iconOf('hash')), `Welcome to #${c}!`, `This is the start of the #${c} channel.`);
  drawHistory($('messages'), c, start);
  stuck = atBottom();
  paintJump();
  paintNewBar();
  chatShown();
}
// The top of a channel or DM, like Discord's: a big disc (a # or their picture), a welcome, what this is; the first row of
// the list (above the history, and live messages go under it), never a message (no data-id: no tools, no grouping)
function channelStart(disc: Node, title: string, line: string, sub?: string) {
  return el(
    'li',
    { className: 'channel-start' },
    disc,
    el('h2', { textContent: title }),
    el('p', { textContent: line }),
    ...(sub ? [el('p', { className: 'channel-start-sub', textContent: sub })] : [])
  );
}
// a channel's loaded messages into a list (the channel's, or a song chat's) under its top row if any, its New line in view (else the bottom)
function drawHistory(box: HTMLElement, c: string, top?: Node | false) {
  const since = seen[c]; // before it's marked seen
  let n = 0,
    at = 0; // the unread messages, and the first one's time: the New bar says them (paintNewBar)
  box.replaceChildren(...(top ? [top] : []));
  (state.history[c] ?? []).forEach((m: Msg, i, h) => {
    const later = since !== undefined && m.ts > since && !fromMe(m);
    box.append(...breaksBefore(m, h[i - 1], later && !n));
    if (later && !n++) at = m.ts;
    appendMessage(m, box, undefined, false);
  });
  box.scrollTop = box.scrollHeight; // once, not a layout per message
  const line = box.querySelector('.new-line');
  if (line) Object.assign(line.dataset, { n, at });
  line?.scrollIntoView({ block: 'center' });
}
// "N new messages since 9:28 PM" with Mark as read (#744, like Discord): over the chat while its New line is above the view
function paintNewBar() {
  const box = $('messages'),
    line = !state.dm && box.querySelector('.new-line'),
    show = !!line && line.getBoundingClientRect().bottom < box.getBoundingClientRect().top;
  $('new-bar').hidden = !show;
  if (!show) return;
  const n = +line.dataset.n,
    d = new Date(+line.dataset.at),
    today = d.toDateString() === new Date().toDateString();
  $('new-text').textContent = `${n} new message${n > 1 ? 's' : ''} since ${d.toLocaleString([], { ...(!today && { month: 'short', day: 'numeric' }), hour: 'numeric', minute: '2-digit' })}`;
}
$('new-jump').onclick = () => {
  $('messages')
    .querySelector('.new-line')
    ?.scrollIntoView({ block: 'center', behavior: reducedMotion.matches ? 'auto' : 'smooth' });
  if (!phoneLayout.matches) $('chat-input').focus(); // the bar goes: the focus mustn't fall to the page
};
$('new-read').onclick = () => {
  markRead(state.channel);
  if (!phoneLayout.matches) $('chat-input').focus();
};

// A new message from someone else in the chat on screen, said once (the lists aren't live regions: drawHistory refills them)
function sayChat(m: Msg, said = $('chat-said')) {
  if (m.from === state.me) return;
  const text = m.text
    .replace(FILE_TAG, '')
    .replace(/\|\|[\s\S]+?\|\|/g, 'spoiler')
    .trim();
  said.textContent = `${m.name}: ${text || 'a file'}`;
}

// the server's list (welcome, jamChat: by our install's key, so any visit) plus what we send; an older server: this visit's
function isMine(m: Msg) {
  return state.mine ? (state.mine as Set<unknown>).has(m.id) : m.from === state.me; // message ids (app.ts's Set<string> is the jam's ids' type)
}
// yours for unread and alerts: sent from here, this install's (any visit: isMine), or your account's on another device here now (#560)
const whoOf = (id: number | null) => state.members.find((x) => x.id === id)?.who;
const fromMe = (m: Msg) => m.from === state.me || isMine(m) || (!!whoOf(m.from)?.startsWith('a:') && whoOf(m.from) === whoOf(state.me));

// Scrolled up: a pill over the message box jumps back down, counting what came in meanwhile. One passive scroll listener.
let stuck = true,
  below = 0; // at the bottom (new messages scroll into view); messages that arrived below the view
const atBottom = (box = $('messages')) => box.scrollHeight - box.scrollTop - box.clientHeight < 80;
function paintJump() {
  if (stuck) below = 0;
  const text = below ? `${below} new message${below > 1 ? 's' : ''}` : 'Jump to present';
  $('jump-btn').hidden = stuck;
  if ($('jump-text').textContent !== text) $('jump-text').textContent = text;
}
$('messages').addEventListener(
  'scroll',
  () => {
    paintNewBar();
    if (atBottom() !== stuck) {
      stuck = !stuck;
      paintJump();
    }
  },
  { passive: true }
);
// the box got smaller (the riff or reply bar, the phone keyboard, the window): no scroll event comes, so stay at the bottom
new ResizeObserver(() => {
  if (stuck) $('messages').scrollTop = $('messages').scrollHeight;
}).observe($('messages'));
$('jump-btn').onclick = () => {
  const box = $('messages');
  box.scrollTo({ top: box.scrollHeight, behavior: reducedMotion.matches ? 'auto' : 'smooth' });
  if (!phoneLayout.matches) $('chat-input').focus(); // the pill goes: the focus mustn't fall to the page (phones: no keyboard)
};

// A line with the date before each day's first message, and "New" before the first one you hadn't seen (only when the
// channel is drawn: renderMessages, and the day line for live ones; redraw reuses appendMessage, so never there).
// The last li is always a message; a divider has no <p>, just its readable text (a date, or New).
const dayOf = (ts: number) => new Date(ts).toDateString();
function breaksBefore(m: Msg, prev: Msg | undefined, isNew: boolean) {
  const line = (text: string, className: string) => el('li', { className }, el('span', { textContent: text }));
  const out = [];
  if (!prev || dayOf(prev.ts) !== dayOf(m.ts)) out.push(line(new Date(m.ts).toLocaleDateString([], { dateStyle: 'long' }), 'divider'));
  if (isNew) out.push(line('New', 'divider new-line'));
  return out;
}
// a message's time: the time of day, its full date and time as the tooltip
function timeOf(ts: number) {
  const d = new Date(ts);
  return el('time', {
    dateTime: d.toISOString(),
    title: d.toLocaleString([], { dateStyle: 'full', timeStyle: 'short' }),
    textContent: d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  });
}

// m: a Msg, or yours still pending (no id yet, sent before the roster: chat-send.ts sendChat, files.ts)
function appendMessage(m: any, box: HTMLElement = $('messages'), prev: Element | null = box.lastElementChild, scroll = true): HTMLLIElement {
  // box: a song chat's list too; prev: the element above it (grouping); scroll false: the caller scrolls (a whole list drawn, a redraw)
  const nearBottom = scroll && atBottom(box);
  // a picture that loaded: to the bottom only if the list is there now (not if you scrolled away, or to the New line or a found message)
  const follow = () => (box.id === 'messages' ? stuck : songStuck) || (scroll && m.from === state.me);
  const li = document.createElement('li');
  markMessage(li, m);
  const who = document.createElement('strong');
  who.textContent = m.name;
  byline(li, who, m, prev); // their picture; their name in their color and font
  const time = timeOf(m.ts);
  const text = document.createElement('p');
  text.append(formatText(m.text)); // DOM nodes, never innerHTML: text comes from other people
  li.append(who, time);
  if (m.fwd) li.append(fwdLine(m.fwd));
  const fileId = m.text.match(FILE_TAG)?.[1];
  const sent: Pic[] = /^data:image\/(jpeg|gif);base64,/.test(m.image) ? [{ src: m.image, w: m.w, h: m.h, link: '', host: '', gif: m.image.startsWith('data:image/gif') }] : []; // a shared picture
  const card = fileId && fileCard(m, fileId, !!sent.length); // a file: its card says the 📎 line (files.js); a picture's is its caption
  if (fileId) text.replaceChildren(formatText(m.text.replace(FILE_TAG, '')));
  const linked = imagesIn(m.text);
  const images = [...sent, ...linked].slice(0, MAX_PICS);
  // a message that is only image links shows just the images (the link text comes back if they all fail)
  const links = m.text.match(/https:\/\/\S+/g) ?? [];
  const onlyLinks = linked.length && linked.length === links.length && !m.text.replace(/https:\/\/\S+/g, '').trim(); // every link a picture
  if (!onlyLinks && !(m.riff && !m.edited) && !m.poll && !card) li.append(text); // a riff's text is for older apps; its player says it (riff.js)
  if (card && !sent.length) {
    li.append(card);
    audioFile(m, fileId, card);
  } // an audio file: its player in the card (riff.js)
  if (m.riff) li.append(riffPlayer(m));
  if (m.poll) li.append(pollCard(m)); // its text (question and options) is for older apps
  if (images.length) {
    const wrap = el('div', { className: 'pics' });
    const fit = () => {
      wrap.hidden = !wrap.children.length; // (a looked-up link with no GIF leaves)
      wrap.classList.toggle('grid', wrap.children.length > 1);
    };
    for (const pic of images) {
      const fig = el('figure', { className: pic.gif ? 'pic gif' : 'pic' });
      const showText = () => text.isConnected || card || wrap.before(text); // (a file's card already says its 📎 line)
      // gone, blocked or not an image: a placeholder with its site, and the link text back if it was hidden
      const off = (img: HTMLElement) => {
        img.replaceWith(el('div', { className: 'pic-off', title: "The picture didn't load" }, iconOf('image-off'), el('span', { textContent: pic.host || "Couldn't load" })));
        [...fig.children].find((c) => c.tagName === 'FIGCAPTION' && c.textContent === pic.host)?.remove(); // the placeholder says the site
        showText();
        if (follow()) box.scrollTop = box.scrollHeight; // it grew
      };
      // the picture, or a GIF site's clip: muted, looped, inline, like a GIF
      const put = () => {
        const img = pic.video
          ? el('video', { muted: true, loop: true, autoplay: true, playsInline: true, src: pic.src, ariaLabel: 'GIF' })
          : el('img', { src: pic.src, alt: pic.q ? `GIF: ${pic.q}` : pic.gif ? 'GIF' : 'Image', loading: 'lazy', decoding: 'async', referrerPolicy: 'no-referrer' });
        if (pic.w && pic.h) {
          img.width = pic.w;
          img.height = pic.h;
        } // reserves its space, so the chat doesn't jump
        img.onload = img.onloadeddata = () => {
          if (follow()) box.scrollTop = box.scrollHeight;
        }; // size wasn't known; not if you scrolled away (or to the New line)
        // a .gif link that isn't one (a page, like Tenor's short links): asked once whether its page has a GIF
        img.onerror = () => {
          if (!pic.gif || !pic.link || pic.ask) return off(img);
          askGif(li, fig, pic, put, () => off(img));
          if (follow()) box.scrollTop = box.scrollHeight; // its shimmer is taller than the broken picture: stay at the bottom, or later messages (and their cards) are never seen
        };
        if (!pic.video) img.onclick = () => viewImage(pic);
        fig.querySelector('img, video')?.remove();
        fig.prepend(img);
        fit();
      };
      if (pic.src) put();
      // where a picture comes from, when its link isn't shown (the GIF services are obvious)
      if (onlyLinks && !pic.gif) fig.append(el('figcaption', { textContent: pic.host }));
      if (pic.q) fig.append(el('figcaption', { textContent: pic.q })); // what the sender searched for
      if (pic === sent[0] && card) fig.append(card); // a sent picture is its file: name, size, Download
      if (pic.ask)
        askGif(li, fig, pic, put, () => {
          showText();
          fig.remove();
          fit();
        });
      wrap.append(fig);
    }
    fit();
    li.append(wrap);
  }
  if (box.id === 'messages')
    linkPreview(li, m.text, () => {
      if (follow()) box.scrollTop = box.scrollHeight;
    });
  messageTools(li, m);
  box.append(li);
  if (nearBottom || (scroll && m.from === state.me)) box.scrollTop = box.scrollHeight;
  return li;
}

const myName = () => state.members.find((m) => m.id === state.me)?.name ?? ($('name').value.trim().slice(0, 32) || 'anon'); // as the server names us

// /poll [2h|3d] Question | option | option (2-10 options; the server checks it all). Votes are keyed by name, like reactions.
function sendPoll(arg: string) {
  if (state.dm) return notice('Polls go in a channel.');
  const [, n, unit, rest] = /^(?:(\d+)([hd])\s+)?(.*)$/s.exec(arg)!; // (.*) matches anything
  const hours = n && Number(n) * (unit === 'd' ? 24 : 1);
  const [question, ...options] = rest.split('|').map((s) => s.trim());
  if (!question || options.length < 2 || options.length > 10 || options.includes('')) return notice('Type /poll [2h] Question | option | option (2 to 10 options).');
  send({ t: 'chat', channel: state.channel, text: pollText({ question, options }), poll: { question, options, ...(hours && { hours }) } });
}
const pollText = (p: { question: string; options: string[] }) => `📊 ${p.question}\n${p.options.map((o, i) => `${i + 1}. ${o}`).join('\n')}`; // same as rules.js pollText: a host without polls keeps this text
function pollCard(m: Msg) {
  const p = m.poll,
    votes = Object.entries(p.votes ?? {}),
    mine = p.votes?.[myName()];
  const closed = p.ends && Date.now() > p.ends;
  const opts = p.options.map((o: string, i: number) => {
    const who = votes.filter(([, v]) => v === i).map(([n]) => n);
    const bar = el('span', { className: 'poll-bar' });
    bar.style.width = `${votes.length ? Math.round((100 * who.length) / votes.length) : 0}%`;
    const b = el(
      'button',
      {
        type: 'button',
        className: 'poll-opt',
        title: who.join(', ') || 'No votes yet',
        disabled: !!closed,
        onclick: () => send({ t: 'vote', channel: m.channel, id: m.id, option: mine === i ? null : i })
      },
      bar,
      el('span', { textContent: o }),
      el('span', { textContent: String(who.length) })
    );
    b.setAttribute('aria-pressed', mine === i);
    return b;
  });
  const foot = `${votes.length} vote${votes.length === 1 ? '' : 's'}${p.ends ? (closed ? ' · closed' : ` · closes ${new Date(p.ends).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' })}`) : ''}`;
  return el('div', { className: 'poll' }, el('p', { className: 'poll-q', textContent: p.question }), ...opts, el('p', { className: 'poll-foot', textContent: foot }));
}
function markMessage(li: HTMLElement, m: Msg) {
  li.dataset.ts = String(m.ts); // search results find their message by time
  if (mentionsMe(m)) li.classList.add('mentioned');
}

// Opens a channel (from a notification or a search result) and shows that message if it is loaded.
function openChannel(c: string, ts: number) {
  if (isSongChat(c) && songOf(c)) {
    // a song's chat: the song, its chat open (the message shows once its history is in)
    if ($('search-dialog').open) $('search-dialog').close();
    void openSong(c.slice(4)).then(() => {
      if (jam.openId !== c.slice(4)) return; // not while recording in another song
      set$songChatAt(ts);
      openSongChat(true);
    });
    return;
  }
  if (!state.channels.includes(c)) return;
  if ($('search-dialog').open) $('search-dialog').close();
  showChannel(c);
  flashAt($('messages'), ['ts', ts]);
}
const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
// A loaded message (by its ts or id) scrolled to the middle and flashed; smooth (a reply's quote, a pin) unless reduced motion.
// false: not loaded (deleted, or older than the history loaded)
function flashAt(box: HTMLElement, [key, value]: [string, number], smooth = false) {
  const li = box.querySelector(`li[data-${key}="${Number(value)}"]`);
  if (!li) return false;
  li.scrollIntoView({ block: 'center', behavior: smooth && !reducedMotion.matches ? 'smooth' : 'auto' });
  li.classList.add('flash');
  setTimeout(() => li.classList.remove('flash'), 2000); // style.css's flash animation
  return true;
}

// Search: all channels on the server (stored chat, not only what's loaded), newest first.
let searchQ = '',
  inbox: { q: string; since: number } | null = null; // the q we asked for; inbox: set while this dialog shows the mentions list: { q, since }
const mentionKey = () => `mentionsSeen:${urlFor(state.address!)}`;
function openSearch(mentions: boolean) {
  // the mentions inbox is a search for @you (older rows too), shown in the search dialog
  const field = $('search-input').closest('.search-field');
  if (mentions || inbox) {
    $('search-results').replaceChildren();
    $('search-error').textContent = '';
  }
  inbox = mentions ? { q: `@${myName()}`.slice(0, 100), since: +localStorage[mentionKey()] || 0 } : null;
  $('search-title').textContent = mentions ? 'Mentions' : 'Search messages';
  field.hidden = !!mentions;
  $('search-dialog').showModal();
  if (mentions) send({ t: 'search', q: inbox!.q });
  else $('search-input').select();
}
$('search-btn').onclick = () => openSearch(false);
$('mentions-btn').onclick = () => openSearch(true);
function runSearch() {
  const f = searchFilters($('search-input').value);
  $('search-error').textContent = '';
  searchQ = f.q.length >= 2 ? f.q.slice(0, 100) : '';
  if (searchQ || Object.keys(f).length > 1) send({ t: 'search', ...f, q: searchQ });
  else $('search-results').replaceChildren();
}
searchBox($('search-input'), runSearch, 400);
function gotSearch(msg: any) {
  if (msg.q !== (inbox ? inbox.q : searchQ)) return; // an older search
  if (msg.error) {
    $('search-error').textContent = msg.error;
    return;
  }
  // shortcut: the server's LIKE '@Al' also returns @Alex and keeps only the newest 50, so a short name can see too few; upgrade with a word-boundary filter in the search
  if (inbox) msg = { ...msg, results: msg.results.filter((r: Msg) => r.name !== myName() && mentionOf([myName()]).test(r.text)) }; // @Al also matches @Alex
  if (!msg.results.length) return $('search-results').replaceChildren(el('li', { className: 'hint', textContent: inbox ? 'Nobody has mentioned you yet.' : 'No messages found.' }));
  const since = inbox?.since;
  if (inbox) localStorage[mentionKey()] = Math.max(since!, msg.results[0].ts); // seen now; this list still lights the new ones
  $('search-results').replaceChildren(
    ...msg.results.map((r: Msg) => {
      const when = new Date(r.ts).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
      const go = el('button', {
        type: 'button',
        className: 'link search-go',
        textContent: `${isSongChat(r.channel) ? `♫ ${songOf(r.channel)?.name ?? 'a song'}` : `# ${r.channel}`} · ${r.name} · ${when}`
      });
      go.setAttribute('aria-label', `Go to ${r.name}'s message in ${chatName(r.channel)}, ${when}`);
      go.onclick = () => openChannel(r.channel, r.ts);
      const li = el('li', { className: since !== undefined && r.ts > since ? 'unread-mention' : '' }, go, el('p', {}, formatText(r.text.replace(FILE_TAG, ''))));
      li.onclick = (e: MouseEvent) => {
        if (!(e.target as Element).closest('a, button, .spoiler')) openChannel(r.channel, r.ts);
      }; // keyboard: its Go button
      return li;
    })
  );
}

function set$below(v: number) {
  return (below = v);
}
function set$stuck(v: boolean) {
  return (stuck = v);
}
export type { Msg };
export {
  SEND,
  sendPoll,
  pollCard,
  appendMessage,
  atBottom,
  below,
  breaksBefore,
  channelStart,
  drawHistory,
  flashAt,
  fromMe,
  gotSearch,
  inbox,
  isMine,
  myName,
  openChannel,
  paintBaby,
  paintJump,
  paintNewBar,
  reducedMotion,
  renderChannels,
  renderMessages,
  runSearch,
  sayChat,
  set$below,
  set$stuck,
  showChannel,
  timeOf
};
// moved out of chat.js (S6): the files that import them from here keep doing so
export { sendFailed, chatNotice, restoreDraft, gotEcho, gotTyping, mentionSuggestions, emojiSuggestions, openEmoji } from './chat-send.js';
export {
  loadUnread,
  noteChat,
  levelIn,
  chatShown,
  raise,
  away,
  paintUnread,
  roomMuteKey,
  toast,
  paintSwitches,
  unread,
  isMuted,
  markRead,
  markRoomRead,
  gotRead,
  paintNotify,
  roomNotifyItems,
  channelItems
} from './unread.js';
export { gotSongChat, gotSongHistory, paintSongChat, resetSongChat, songChatEscape, forgetSongChat, songOpened, songChatOld, songChannel } from './song-chat.js';
export { gotGifs, gotPreview, viewImage } from './chat-media.js';
export { messageUpdate, showPins, redraw, cancelReply, fwdLine } from './message-actions.js';
export { emojiNode, formatText } from './chat-format.js';
