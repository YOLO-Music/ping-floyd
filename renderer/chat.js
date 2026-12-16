// Text chat: channels, messages, images and GIFs, formatting, mentions, unread, typing, search, message tools.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// ---------- text chat ----------
import './admin.js';
import './pics.js';
import './composer.js';
import { workletUrl } from './rtc.js';
import { Highlight } from './highlight.js';
import { pingsOf, badgeOf, LEVELS, muteOn, alertOf, searchFilters } from './alerts.js';
import { $, state, el, iconOf, showTab, send, searchBox, online, roomId, setIcon, urlFor, storedJson, desktop, renderRail, setToggle, nameOf, setPressed } from './app.js';
import { notice, runCommand, hideSuggest, amAdmin, ask, admin, showSuggest } from './admin.js';
import { imagesIn, MAX_PICS, PREVIEW_HOST } from './pics.js';
import { mdLines, FORMAT, richBox } from './composer.js';
import { FILE_TAG, fileCard, sharedFiles } from './files.js';
import { audioFile, riffPlayer } from './riff.js';
import { phoneLayout, renderDms, paintBabyFace, renderDm, byline, appendDm, dms, whoIs, openDm } from './people.js';
import { setView, voiceTitle, voiceTap } from './voice.js';
import { msgSoundKind, MSG_FILE_MAX, msgSoundError } from './msg-sound.js';
import { playCue, soundHas, set$cueCtx, cueCtx, soundPut, set$customBuf, set$soundHas } from './soundboard.js';
import { jamStatus, jamLink, openSong, jam, jview, renderJams } from './jam.js';
import { copyText, openMenu } from './menu.js';
import { uiSegments } from './ui.js';
import { openSettings } from './settings-nav.js';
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
  document.querySelectorAll('.avatar[data-baby]').forEach(paintBabyFace);
}
// a text channel shown (its button, a search result, a notification): it closes the open DM and a reply in progress
function showChannel(c) {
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
function channelStart(disc, title, line, sub) {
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
function drawHistory(box, c, top) {
  const since = seen[c]; // before it's marked seen
  let n = 0,
    at = 0; // the unread messages, and the first one's time: the New bar says them (paintNewBar)
  box.replaceChildren(...(top ? [top] : []));
  (state.history[c] ?? []).forEach((m, i, h) => {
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
function sayChat(m, said = $('chat-said')) {
  if (m.from === state.me) return;
  const text = m.text
    .replace(FILE_TAG, '')
    .replace(/\|\|[\s\S]+?\|\|/g, 'spoiler')
    .trim();
  said.textContent = `${m.name}: ${text || 'a file'}`;
}

// the server's list (welcome, jamChat: by our install's key, so any visit) plus what we send; an older server: this visit's
function isMine(m) {
  return state.mine ? state.mine.has(m.id) : m.from === state.me;
}
// yours for unread and alerts: sent from here, this install's (any visit: isMine), or your account's on another device here now (#560)
const whoOf = (id) => state.members.find((x) => x.id === id)?.who;
const fromMe = (m) => m.from === state.me || isMine(m) || (!!whoOf(m.from)?.startsWith('a:') && whoOf(m.from) === whoOf(state.me));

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
const dayOf = (ts) => new Date(ts).toDateString();
function breaksBefore(m, prev, isNew) {
  const line = (text, className) => el('li', { className }, el('span', { textContent: text }));
  const out = [];
  if (!prev || dayOf(prev.ts) !== dayOf(m.ts)) out.push(line(new Date(m.ts).toLocaleDateString([], { dateStyle: 'long' }), 'divider'));
  if (isNew) out.push(line('New', 'divider new-line'));
  return out;
}
// a message's time: the time of day, its full date and time as the tooltip
function timeOf(ts) {
  const d = new Date(ts);
  return el('time', {
    dateTime: d.toISOString(),
    title: d.toLocaleString([], { dateStyle: 'full', timeStyle: 'short' }),
    textContent: d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  });
}

function appendMessage(m, box = $('messages'), prev = box.lastElementChild, scroll = true) {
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
  const sent = /^data:image\/(jpeg|gif);base64,/.test(m.image) ? [{ src: m.image, w: m.w, h: m.h, link: '', host: '', gif: m.image.startsWith('data:image/gif') }] : []; // a shared picture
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
      const off = (img) => {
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

// ---------- images and GIFs in chat: which links are pictures (pics.js imagesIn) ----------

// ---------- link previews ----------
// The first YouTube, Spotify, SoundCloud or Bandcamp link in a message gets a card under it, like Discord's embed. The
// room server fetches it (worker.js previewTarget: the exact URL shapes), so friends' addresses never reach those
// sites; the thumbnail loads from the provider's image host like any chat picture. No player or iframe (the CSP and
// the no-navigation rule): the card is a link, so the desktop app opens it in the browser (main.js shell.openExternal).
// Asked once a message scrolls into view, once per link per session.
const PREVIEW_LOOK = { youtube: ['YouTube', '#ff0000'], spotify: ['Spotify', '#1db954'], soundcloud: ['SoundCloud', '#ff5500'], bandcamp: ['Bandcamp', '#1da0c3'] };
// shortcut: an answer lost to a dropped socket leaves its link waiting until a reload; re-ask on welcome if that shows up
const previews = new Map(); // link -> the server's answer, or the cards waiting for it
const previewAsks = new WeakMap(); // a message -> its asks (its card's, its GIF links') once it is in view
const previewSeen = new IntersectionObserver((seen) =>
  seen.forEach(({ isIntersecting, target }) => {
    if (isIntersecting) {
      previewSeen.unobserve(target);
      previewAsks.get(target)?.forEach((ask) => ask());
      previewAsks.delete(target);
    }
  })
);
const hostOf = (link) => {
  try {
    return new URL(link).hostname;
  } catch {
    return '';
  }
};
function linkPreview(li, text, grew) {
  const link = (text.match(/https:\/\/\S+/g) ?? []).map((l) => l.replace(/[)\]}>.,!?;:'"]+$/, '')).find((l) => l.length <= 500 && PREVIEW_HOST.test(hostOf(l)));
  if (!link) return;
  const card = el('a', { className: 'embed', href: link, target: '_blank', rel: 'noopener noreferrer', hidden: true });
  li.append(card);
  const show = (got) => fillPreview(card, got.preview, grew);
  const got = previews.get(link);
  if (got && !Array.isArray(got)) return show(got);
  askPreview(li, link, show);
}
// show(answer) once target scrolls into view: the session's answer, or the room server's ({error} when it can't be asked)
function askPreview(target, link, show) {
  const ask = () => {
    const now = previews.get(link);
    if (Array.isArray(now)) now.push(show);
    else if (now) show(now);
    else if (send({ t: 'preview', url: link })) previews.set(link, [show]);
    else show({ error: 'offline' });
  };
  previewAsks.set(target, [...(previewAsks.get(target) ?? []), ask]); // a message's card and its GIF links
  previewSeen.observe(target);
}
// A link the room server looks at for a GIF (#709, pics.js gifLookup): a shimmer in its place until it answers with the
// GIF or GIF-style clip, put() then; else gone() (desktop/host.js has no previews: links stay links)
function askGif(li, fig, pic, put, gone) {
  pic.ask = true; // asked once: a found GIF that fails to load is a placeholder
  fig.classList.add('loading');
  askPreview(li, pic.link, ({ preview: p }) => {
    fig.classList.remove('loading');
    if (p?.provider !== 'gif' || !/^https:\/\//.test(p.thumb)) return gone();
    Object.assign(pic, { src: p.thumb, video: !!p.video, gif: true, w: p.w > 0 && p.h > 0 ? p.w : 0, h: p.w > 0 && p.h > 0 ? p.h : 0 });
    fig.classList.add('gif');
    put();
  });
}
// app.js: the server's answer, {preview} or {error}: a card stays hidden (a GIF link stays a link). After an error that
// isn't the server's cached no (preview: null), a later drawing of the message asks again (a rate limit passes)
function gotPreview(msg) {
  const waiting = previews.get(msg.url);
  if (!Array.isArray(waiting)) return;
  if (msg.error && !('preview' in msg)) previews.delete(msg.url);
  else previews.set(msg.url, msg); // a preview, or the server's cached no (asked again only after a reload)
  waiting.forEach((show) => show(msg));
}
function fillPreview(card, p, grew) {
  const [site, color] = PREVIEW_LOOK[p?.provider] ?? [];
  if (!site || typeof p.title !== 'string') return;
  card.style.setProperty('--bar', color);
  card.append(el('span', { className: 'embed-site', textContent: site }));
  if (typeof p.author === 'string') card.append(el('span', { className: 'embed-author', textContent: p.author }));
  card.append(el('span', { className: 'embed-title', textContent: p.title }));
  if (typeof p.thumb === 'string' && p.thumb.startsWith('https://')) {
    const img = el('img', { src: p.thumb, alt: '', loading: 'lazy', decoding: 'async', referrerPolicy: 'no-referrer' });
    if (p.w > 0 && p.h > 0) {
      img.width = p.w;
      img.height = p.h;
    } // reserves its space
    img.onload = grew;
    img.onerror = () => img.remove();
    card.append(img);
  }
  card.hidden = false;
  grew();
}

// Tap a picture: fitted to the window, with its link to copy (#535). A click on it toggles fit / actual size (a small one: 200%);
// the wheel, a pinch or + − 0 1 zoom around the pointer (fit to 800%); a drag pans; a right-click opens a linked one in the
// browser. A click beside it, × or Esc closes.
const view = { scale: 1, fit: 1, link: '', pts: new Map(), down: null, moved: false, pinch: 0, t: 0 };
function viewImage(pic) {
  $('viewer-img').src = pic.src;
  $('viewer-img').alt = pic.gif ? 'GIF' : 'Image';
  $('viewer-link').textContent = view.link = pic.link;
  $('viewer').showModal();
}
// scale s, the picture's point under (x, y) kept there
function viewZoom(s, x = innerWidth / 2, y = innerHeight / 2) {
  const img = $('viewer-img'),
    box = $('viewer'),
    r = img.getBoundingClientRect();
  const fx = r.width ? (x - r.left) / r.width : 0.5,
    fy = r.height ? (y - r.top) / r.height : 0.5;
  view.scale = Math.min(Math.max(8, view.fit), Math.max(view.fit, s));
  img.style.cssText = `width: ${img.naturalWidth * view.scale}px; max-width: none; max-height: none`;
  const n = img.getBoundingClientRect();
  box.scrollLeft += n.left + fx * n.width - x;
  box.scrollTop += n.top + fy * n.height - y;
  box.classList.toggle('zoomed', view.scale > view.fit);
  $('viewer-zoom').textContent = `${Math.round(view.scale * 100)}%`;
  $('viewer-zoom').classList.add('on');
  clearTimeout(view.t);
  view.t = setTimeout(() => $('viewer-zoom').classList.remove('on'), 1000);
}
$('viewer-img').onload = (e) => {
  const img = e.target,
    box = $('viewer');
  view.fit = Math.min(1, (box.clientWidth * 0.94) / img.naturalWidth, (box.clientHeight * 0.86) / img.naturalHeight); // never upscaled
  viewZoom(view.fit);
};
$('viewer').onclick = (e) => {
  if (view.moved || e.target === $('viewer-link')) return; // the end of a drag or pinch; the link is there to copy
  if (e.target !== $('viewer-img')) return $('viewer').close();
  viewZoom(view.scale > view.fit ? view.fit : view.fit < 1 ? 1 : 2, e.clientX, e.clientY);
};
$('viewer').onwheel = (e) => {
  e.preventDefault(); // a trackpad pinch is ctrl + wheel in Chromium
  viewZoom(view.scale * Math.exp(-e.deltaY / 400), e.clientX, e.clientY);
};
$('viewer').onkeydown = (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return; // Ctrl/⌘ + = - 0 zoom the app (app.js zoomKeys)
  const s = { '+': view.scale * 1.25, '=': view.scale * 1.25, '-': view.scale / 1.25, '−': view.scale / 1.25, 0: view.fit, 1: 1 }[e.key];
  if (s === undefined) return;
  e.preventDefault();
  viewZoom(s);
};
// one finger or the mouse pans (the dialog is touch-action: none, so a pinch zooms the picture, not the page); two pinch
$('viewer').onpointerdown = (e) => {
  const box = $('viewer');
  if (e.button || e.target === $('viewer-link') || e.clientX >= box.clientWidth || e.clientY >= box.clientHeight) return; // not on a scroll bar
  if (!view.pts.size) [view.down, view.moved] = [e, false];
  view.pts.set(e.pointerId, e);
  view.pinch = 0;
};
$('viewer').onpointermove = (e) => {
  const last = view.pts.get(e.pointerId);
  if (!last) return;
  view.pts.set(e.pointerId, e);
  if (Math.hypot(e.clientX - view.down.clientX, e.clientY - view.down.clientY) > 5) view.moved = true;
  if (view.pts.size === 1) {
    $('viewer').scrollLeft -= e.clientX - last.clientX;
    $('viewer').scrollTop -= e.clientY - last.clientY;
    return;
  }
  const [a, b] = view.pts.values(),
    d = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
  if (view.pinch) viewZoom((view.scale * d) / view.pinch, (a.clientX + b.clientX) / 2, (a.clientY + b.clientY) / 2);
  view.pinch = d;
};
// leave: a mouse let go outside the window sends no pointerup
for (const t of ['pointerup', 'pointercancel', 'pointerleave'])
  $('viewer').addEventListener(t, (e) => {
    view.pts.delete(e.pointerId);
    view.pinch = 0;
  });
$('viewer-img').oncontextmenu = (e) => {
  // a sent picture (data:) has no web address, and a phone's long press keeps its own menu
  if (e.pointerType === 'touch' || !view.link.startsWith('https://')) return;
  e.preventDefault();
  window.open(view.link, '_blank', 'noopener'); // the desktop app's main.js sends it to the browser (shell.openExternal), never navigates
};
$('viewer').onclose = () => {
  if ($('viewer').open) return; // reopened before this close event (it comes a task later)
  $('viewer-img').removeAttribute('src');
  $('viewer-img').removeAttribute('style');
  view.pts.clear();
};

const gifCache = new Map(); // search + page -> { results, next }, for this session
let gifQuery = '';
// pos: where the next page starts (More GIFs), '' for the first
function searchGifs(q, pos = '') {
  gifQuery = q;
  $('gif-error').textContent = '';
  const hit = gifCache.get(`${q}\n${pos}`);
  if (hit) return showGifs(hit, !!pos);
  if (!pos) $('gif-results').replaceChildren(el('p', { className: 'hint', textContent: 'Searching…' }));
  send({ t: 'gifs', q, pos });
}
function gotGifs(msg) {
  const page = { results: msg.results, next: msg.next };
  if (msg.results) gifCache.set(`${msg.q}\n${msg.pos ?? ''}`, page);
  if (msg.q !== gifQuery || !$('gif-dialog').open) return;
  if (msg.error) {
    if (msg.pos) $('gif-results').querySelector('.gif-more')?.remove();
    else $('gif-results').replaceChildren(); // keep what's shown
    $('gif-error').textContent = msg.error;
    return;
  }
  showGifs(page, !!msg.pos);
}
function showGifs({ results, next }, more) {
  if (!results.length && !more) return $('gif-results').replaceChildren(el('p', { className: 'hint', textContent: 'No GIFs found.' }));
  $('gif-results').querySelector('.gif-more')?.remove();
  const q = gifQuery; // '' for trending: no caption
  const picks = results.map((r) => {
    const b = el('button', { type: 'button', className: 'gif-pick', title: r.title || 'GIF' });
    b.setAttribute('aria-label', r.title || 'GIF');
    b.append(el('img', { src: r.preview, alt: '', loading: 'lazy', referrerPolicy: 'no-referrer' }));
    b.onclick = () => {
      let link = r.url;
      try {
        const u = new URL(r.url);
        if (r.w && r.h) {
          u.searchParams.set('ww', r.w);
          u.searchParams.set('hh', r.h);
        }
        if (q) u.searchParams.set('gq', q);
        link = u.href;
      } catch {}
      send({ t: 'chat', channel: state.channel, text: link });
      $('gif-dialog').close();
    };
    return b;
  });
  if (more) $('gif-results').append(...picks);
  else {
    $('gif-results').replaceChildren(...picks);
    $('gif-results').scrollTop = 0;
  }
  if (!next) return;
  // a button, not endless scrolling: each page is a KLIPY search, and those are rationed
  const b = el('button', { type: 'button', className: 'secondary gif-more', textContent: 'More GIFs' });
  b.onclick = () => {
    b.disabled = true;
    b.textContent = 'Loading…';
    searchGifs(gifQuery, next);
  };
  $('gif-results').append(b);
}
$('gif-btn').onclick = () => {
  $('gif-search').value = '';
  $('gif-dialog').showModal();
  searchGifs(''); // trending
  if (matchMedia('(pointer: fine)').matches) $('gif-search').focus(); // phones: don't pop the keyboard over the GIFs
};
searchBox(
  $('gif-search'),
  () => {
    const q = $('gif-search').value.trim().toLowerCase();
    searchGifs(q.length >= 2 ? q : '');
  },
  600
);

$('chat-form').onsubmit = (e) => {
  e.preventDefault();
  const text = $('chat-input').value;
  if (!text.trim()) return;
  if (!online()) return notice("Reconnecting to the room… Your message stays in the box: send it once it's back.");
  if (!runCommand(text.trim())) {
    sendChat(state.dm ? { t: 'dm', to: state.dm, text } : { t: 'chat', channel: state.channel, text, ...takeReply() });
    lastSent = { text, at: Date.now() };
  }
  const back = recall?.before ?? ''; // a recalled message sent: the draft that was in the box comes back
  endRecall(false);
  $('chat-input').value = back;
  saveDraft(state.channel, back);
  hideSuggest();
};
// ---------- pending: your message shows at once, dimmed, until the room's copy comes back with its nonce (#461)
// The room echoes the nonce to this socket only, with the message or with the notice that refused it (app.js). No answer in
// 10 s, or a refusal: failed, with Retry. shortcut: a redraw of the list (a channel switch, a reconnect's welcome) drops a
// pending one from view; its timer still says it failed if no copy comes, so draw them again there if that bites.
const pending = new Map(); // nonce -> { li, msg, timer }
function sendChat(msg) {
  const nonce = crypto.randomUUID();
  const m = { ...msg, from: state.me, name: myName(), ts: Date.now() };
  $('messages').querySelector('.arrive')?.classList.remove('arrive');
  const li = msg.t === 'dm' ? appendDm(m) : appendMessage(m); // no id yet: no message tools (messageTools)
  li.classList.add('pending', 'arrive');
  pending.set(nonce, { li, msg, timer: setTimeout(() => sendFailed(nonce), 10000) });
  send({ ...msg, nonce });
}
// The room's copy came (even after it was marked failed: a slow network): the pending one goes, this one is drawn
// in its place. True when it was ours.
function gotEcho(nonce) {
  const p = pending.get(nonce);
  if (!p) return false;
  clearTimeout(p.timer);
  pending.delete(nonce);
  p.li.remove();
  return true;
}
function sendFailed(nonce) {
  const p = pending.get(nonce);
  if (!p || p.failed) return;
  p.failed = true; // kept: a late copy still replaces it
  clearTimeout(p.timer);
  p.li.classList.replace('pending', 'failed');
  const retry = el('button', { type: 'button', className: 'btn-ghost send-retry', textContent: 'Retry' });
  retry.onclick = () => {
    if (!online()) return notice('Reconnecting to the room… Retry once it is back.');
    if ($('chat-input').value === p.msg.text) $('chat-input').value = ''; // a refusal put it back in the box: sent from here instead
    pending.delete(nonce);
    p.li.remove();
    sendChat(p.msg);
  };
  p.li.append(el('p', { className: 'send-failed', textContent: 'Not sent. ' }, retry));
  if (p.li.isConnected) $('chat-said').textContent = 'Your message was not sent.'; // said once; the list isn't a live region
}

// Drafts: one per channel in localStorage (`drafts:<room>`, {channel: {t: text, at: ms}}), so switching channels, a reload and a
// restart keep what you were typing, and a pencil marks the channel. Small (DRAFT_MAX of them, none past 7 days), local only (it
// isn't in sync.js's lists: never on the account). A "Slow down" refusal puts the refused text back (chatNotice). Not a DM's: DMs are live only.
const DRAFT_MAX = 50,
  DRAFT_AGE = 7 * 864e5;
let lastSent = null,
  draftFor = null, // draftFor: the channel whose draft the box shows
  recall = null; // while the box shows a recalled message (↑): { list (newest first), i, before }
const draftsKey = () => `drafts:${roomId(state.address)}`;
function draftsRead() {
  // the live ones, newest first
  let d;
  try {
    d = JSON.parse(localStorage[draftsKey()]);
  } catch {}
  const live = Object.entries(d && typeof d === 'object' ? d : {}).filter(([, v]) => typeof v?.t === 'string' && v.t && v.at > Date.now() - DRAFT_AGE);
  return rules.dict(Object.fromEntries(live.sort((x, y) => y[1].at - x[1].at).slice(0, DRAFT_MAX)));
}
function saveDraft(c = state.channel, text = $('chat-input').value) {
  if (state.dm) return;
  const d = draftsRead(),
    had = c in d;
  if (text.trim()) d[c] = { t: text, at: Date.now() };
  else delete d[c];
  if (Object.keys(d).length) localStorage[draftsKey()] = JSON.stringify(d);
  else localStorage.removeItem(draftsKey());
  if (had !== c in d) renderChannels(); // the pencil
}
$('chat-input').addEventListener('input', () => saveDraft());
function showDraft() {
  // the box holds the open channel's draft (renderMessages: a channel or DM was opened)
  const c = state.dm ? null : state.channel;
  if (c === draftFor) return;
  draftFor = c;
  endRecall(false);
  $('chat-input').value = (c && draftsRead()[c]?.t) || '';
  fitInput();
}
function restoreDraft() {
  // after a welcome, before the channel is drawn: back in the channel you were typing in a minute ago
  const [c, d] = Object.entries(draftsRead())[0] ?? [];
  if (c && draftFor === null && Date.now() - d.at < 36e5 && !$('chat-input').value && state.channels.includes(c)) state.channel = c; // only at load: a reconnect's welcome mustn't move you
}
function chatNotice(text) {
  if (!/^Slow down: too many messages/.test(text) || !lastSent || Date.now() - lastSent.at > 5000) return;
  if (isSongChat(lastSent.channel)) {
    // the song's own box: the notice lands in the main chat behind the song
    if ($('jam-chat-input').value) return;
    $('jam-chat-input').value = lastSent.text;
    lastSent = null;
    fitInput($('jam-chat-input'));
    return jamStatus(text);
  }
  if ($('chat-input').value) return;
  $('chat-input').value = lastSent.text;
  lastSent = null;
  fitInput();
  saveDraft();
}

// ---------- chat extras: formatting, mentions, unread, typing, search ----------
// Discord-style markdown (composer.js FORMAT, mdLines), built from DOM nodes (never innerHTML: text comes from other people).
// Lines first: headings, quotes and lists (none: the text as before); then the marks inside them.
function formatText(text) {
  const lines = mdLines(text);
  if (!lines.some((l) => l.mark)) return formatInline(text);
  const out = document.createDocumentFragment(),
    group = (k) => (k === 'code' ? 'text' : k);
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
function mdList(kind, n, bodies) {
  const list = el('div', { className: `md-list md-${kind}`, role: 'list' }, ...bodies.map((b) => el('div', { role: 'listitem' }, formatInline(b))));
  if (kind === 'ol') list.style.counterReset = `list-item ${n - 1}`; // its first number
  return list;
}
function formatInline(text) {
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
      s.onclick = (e) => {
        if (!s.classList.contains('shown')) {
          e.stopPropagation();
          show();
        }
      };
      s.onkeydown = (e) => {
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
function codeBlock(code, lang = '') {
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
    el('pre', {}, el('code', {}, /** @type {any} */ (Highlight).highlight(code, lang)))
  );
}

// @mentions: @name of someone here (names may have spaces), or @everyone. Yours are highlighted and notify you.
const myName = () => state.members.find((m) => m.id === state.me)?.name ?? ($('name').value.trim().slice(0, 32) || 'anon'); // as the server names us
const mentionOf = rules.mentionOf; // the room server's peek summary counts mentions the same way (#744)
const mentionsMe = (m) => m.from !== state.me && pingsOf(m, mentionOf(['everyone', myName()]).test(m.text));
let mentionCache = { key: null };
function mentionsIn(s) {
  const names = [...new Set(['everyone', myName(), ...state.members.map((m) => m.name)])].sort((a, b) => b.length - a.length); // longest first
  if (mentionCache.key !== names.join('\n')) mentionCache = { key: names.join('\n'), re: mentionOf(names) };
  const out = document.createDocumentFragment();
  let last = 0;
  for (const m of s.matchAll(mentionCache.re)) {
    const me = /^(everyone)$/i.test(m[1]) || m[1].toLowerCase() === myName().toLowerCase();
    out.append(s.slice(last, m.index), el('span', { className: me ? 'mention me' : 'mention', textContent: m[0] }));
    last = m.index + m[0].length;
  }
  out.append(s.slice(last));
  return out;
}
// in the suggestion list: @ then the start of a name (called by suggestions())
function mentionSuggestions(text) {
  const typed = /(?:^|\s)@([^\s@]*)$/.exec(text)?.[1];
  if (typed === undefined) return null;
  return ['everyone', ...state.members.filter((m) => m.id !== state.me).map((m) => m.name)]
    .filter((n) => n.toLowerCase().startsWith(typed.toLowerCase()))
    .map((n) => ({ text: `${text.slice(0, text.length - typed.length)}${n} `, label: `@${n}`, help: n === 'everyone' ? 'Notify everyone here' : '' }));
}
function markMessage(li, m) {
  li.dataset.ts = m.ts; // search results find their message by time
  if (mentionsMe(m)) li.classList.add('mentioned');
}

// Unread: per channel, messages newer than the last one seen (by ts, saved per room), and how many mention you.
const unread = new Map(); // channel -> { n, mentions }
let seen = {}; // channel -> ts of the newest message seen
const seenKey = () => `seen:${urlFor(state.address)}`;
const newest = (c) => state.history[c]?.at(-1)?.ts ?? 0;
const chatInView = () =>
  !state.dm && document.visibilityState === 'visible' && document.hasFocus() && (phoneLayout.matches ? document.body.dataset.tab === 'chat' : document.body.dataset.view !== 'call');
function loadUnread() {
  // on welcome
  const stored = storedJson(seenKey(), null);
  seen = rules.dict(stored ?? Object.fromEntries(state.channels.map((c) => [c, newest(c)]))); // a room new on this device: nothing is new
  guessed = new Set(stored ? [] : state.channels); // ...until the room server says what your account read there (gotRead)
  unread.clear();
  loadLevels();
  state.channels.forEach(recount);
  paintUnread(); // welcome's renderMessages marks the open channel seen (after drawing its New line)
  askToNotify();
}
function recount(c) {
  // a channel's unread from its history (on welcome; after an unread message is edited or deleted)
  unread.delete(c);
  for (const m of state.history[c] ?? []) if (m.ts > (seen[c] ?? 0) && !fromMe(m)) countUnread(c, m);
}
function countUnread(c, m) {
  const u = unread.get(c) ?? { n: 0, mentions: 0 };
  u.n++;
  if (mentionsMe(m)) u.mentions++;
  unread.set(c, u);
}
// Mark as read / unread: seen[c] is a time, so unread is everything after it. A channel marked unread while open stays so until you leave it.
let kept = null;
function markChannelSeen(c, ts) {
  seen[c] = ts;
  saveSeen(c);
  recount(c);
  renderChannels();
  paintUnread();
}
function markRead(c) {
  const held = kept === c;
  if (held) kept = null;
  markChannelSeen(c, Math.max(seen[c] ?? 0, newest(c)));
  if (held)
    renderMessages(); // its New line goes
  else if (c === state.channel && !state.dm) {
    $('messages').querySelector('.new-line')?.remove();
    paintNewBar();
  }
}
// the whole room: every channel and song chat with unread (Shift+Esc, the room's right-click menu)
const markRoomRead = () => [...unread.keys()].forEach(markRead);
// Esc marks the open channel read, Shift+Esc the room (#744, like Discord): only when nothing else took the key (a reply,
// an edit, suggestions, a menu, a dialog) and the chat is on screen
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape' || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || !state.joined || document.querySelector('dialog:modal, :popover-open')) return;
  if (e.target !== document.body && !(/** @type {Element} */ (e.target).closest?.('.main'))) return;
  if (phoneLayout.matches ? document.body.dataset.tab !== 'chat' : document.body.dataset.view === 'call') return;
  if (e.shiftKey) markRoomRead();
  else if (!state.dm) markRead(state.channel);
});
function markUnread(m) {
  if (!state.channels.includes(m.channel) || m.ts <= 1) return;
  kept = m.channel;
  markChannelSeen(m.channel, m.ts - 1);
  if (m.channel === state.channel) renderMessages(); // its New line moves here
}
function chatShown() {
  // the open channel counts as seen while it's on screen
  songChatShown(); // and an open song's chat
  paintTyping();
  if (kept && kept !== state.channel) kept = null;
  if (!state.joined || !chatInView() || kept) return;
  seen[state.channel] = Math.max(seen[state.channel] ?? 0, newest(state.channel));
  saveSeen(state.channel);
  if (unread.delete(state.channel)) {
    renderChannels();
    paintUnread();
  }
}
// Read state on the room server (#744): signed in, the seen times newer than the server's go up (gathered: flushReads), and the server's (after a join, and from your other devices) come back here (gotRead): the newest
// wins. Guests keep it on this device only.
// Only channels really seen here go up (toSend), never loadUnread's guesses for a room new on this device (guessed).
const sentReads = {}, // channel -> the time the server has
  toSend = new Set();
let readTimer = 0,
  guessed = new Set();
function saveSeen(c) {
  localStorage[seenKey()] = JSON.stringify(seen);
  guessed.delete(c);
  if (!localStorage.account) return;
  toSend.add(c);
  readTimer ||= setTimeout(flushReads, 30e3);
}
// at most every 30 s (each send spends the room's daily writes for your address), and at once when the page is hidden or
// goes: your other devices need it once you look away
function flushReads() {
  clearTimeout(readTimer);
  readTimer = 0;
  if (!state.joined || !toSend.size || sessionStorage.left) return; // kept for the next one; none after Leave (the room just forgot you, #610)
  const reads = rules.newerReads(sentReads, Object.fromEntries([...toSend].map((x) => [x, seen[x]])));
  if (Object.keys(reads).length) {
    // state.room, not send(): a room switch or Leave nulls state.ws before its reload's pagehide (as app.js's pagehide)
    if (state.reconnecting || state.room?.readyState !== 1) return void (readTimer = setTimeout(flushReads, 30e3)); // kept, tried again
    state.room.send(JSON.stringify({ t: 'read', reads }));
    Object.assign(sentReads, reads);
  }
  toSend.clear();
}
document.addEventListener('visibilitychange', () => document.hidden && flushReads());
addEventListener('pagehide', flushReads);
function gotRead(raw) {
  const reads = rules.readsOf(raw);
  Object.assign(sentReads, rules.newerReads(sentReads, reads));
  const got = rules.newerReads(seen, reads);
  for (const c of guessed) if (Object.hasOwn(reads, c)) got[c] = reads[c]; // new on this device: what the account read, not the guess
  guessed.clear();
  if (!Object.keys(got).length) return;
  Object.assign(seen, got);
  localStorage[seenKey()] = JSON.stringify(seen);
  Object.keys(got).forEach(recount);
  if (got[state.channel] && !state.dm) {
    $('messages').querySelector('.new-line')?.remove(); // read on another device
    paintNewBar();
  }
  renderChannels();
  paintUnread();
}
function unreadBadge(b, c) {
  // called by renderChannels
  const u = unread.get(c);
  b.classList.toggle('unread', !!u && !isMuted(c)); // a muted channel never looks unread (#744)
  b.classList.toggle('muted', isMuted(c));
  if (u?.mentions && !isMuted(c)) b.append(el('span', { className: 'badge', textContent: u.mentions, title: `${u.mentions} mentioning you` })); // a muted channel: the dot only
}
let songsPainted = '';
function paintUnread() {
  // a song chat's dot in the Jams list (jam.js): the list is rebuilt only when which songs have one changes (a rebuild
  // drops keyboard focus), not per message; the open song's Chat count is painted on its own
  const songs = [...unread]
    .filter(([c]) => isSongChat(c))
    .map(([c, u]) => `${c}:${isMuted(c) ? 0 : u.mentions}`)
    .sort()
    .join();
  if (songs !== songsPainted) {
    songsPainted = songs;
    renderJams?.();
  } else paintSongChat();
  const counted = (/** @type {any[]} */ [c]) => state.channels.includes(c) || !!songOf(c); // a deleted channel's or song's doesn't count
  const n = [...unread].reduce((sum, [c, u]) => sum + (counted([c]) ? u.n : 0), 0);
  document.title = `${n ? `(${n}) ` : ''}${document.title.replace(/^\(\d+\) /, '')}`; // keeps whatever title the page has
  document.querySelector('.tabs [data-tab="chat"]').classList.toggle('unread', n > 0 || [...dms.values()].some((c) => c.unread)); // phones (and ☰)
  // desktop: the taskbar overlay / Dock badge and the tray icon (main.js); a number for mentions and DMs, else a dot
  const b = badgeOf(
    [...unread].filter(counted),
    levelOf,
    [...dms.values()].reduce((s, c) => s + (c.unread || 0), 0),
    isMuted,
    localStorage.notifyBadge !== 'off'
  );
  if (!window.pingFloyd || `${b.count}/${b.dot}` === badgeSent) return;
  badgeSent = `${b.count}/${b.dot}`;
  window.pingFloyd.badge({ ...b, image: b.count || b.dot ? badgeImage(b.count) : '' });
}
let badgeSent = '0/false'; // main starts with none
function badgeImage(count) {
  // Windows' taskbar overlay: a red circle with the number (9+), or a smaller dot
  const c = document.createElement('canvas'),
    g = c.getContext('2d');
  c.width = c.height = 32;
  g.fillStyle = '#f23f43';
  g.beginPath();
  g.arc(16, 16, count ? 16 : 10, 0, 2 * Math.PI);
  g.fill();
  if (count) {
    Object.assign(g, { fillStyle: '#fff', font: 'bold 20px sans-serif', textAlign: 'center', textBaseline: 'middle' });
    g.fillText(count > 9 ? '9+' : String(count), 16, 17);
  }
  return c.toDataURL('image/png');
}
function noteChat(m) {
  // every chat message that arrives (a song chat's too)
  typing.delete(m.from);
  if (m.fwd && m.from === state.me) notice(`Forwarded to ${chatName(m.channel)}.`);
  const song = isSongChat(m.channel);
  const here = song ? songChatInView(m.channel) : m.channel === state.channel && chatInView();
  if (here) (song ? songChatShown : chatShown)();
  else if (!fromMe(m)) {
    countUnread(m.channel, m);
    if (!song) renderChannels();
    paintUnread();
    paintTyping();
  } // a song chat isn't in the channel list
  raise(m, { level: levelOf(m.channel), here, title: `${m.name} in ${chatName(m.channel)}`, tag: `chat-${m.channel}`, open: () => openChannel(m.channel, m.ts) });
}
document.addEventListener('visibilitychange', chatShown);
addEventListener('focus', chatShown); // read only once you look: chatInView needs the window focused
document.querySelectorAll('.tabs button').forEach((b) => b.addEventListener('click', chatShown));

// ---------- notifications (alerts.js decides): per channel All / Mentions / Nothing (the bell, saved per room), the
// message sound (profile dialog), Do Not Disturb (the moon by your name), the badge and taskbar flash (main.js).
// The web app asks for permission once, on the first click after joining (browsers want a click for it).
const away = () => document.hidden || !document.hasFocus();
const levelsKey = () => `notify:${urlFor(state.address)}`;
let levels = {}; // channel -> level, this room's (loadLevels on welcome)
function loadLevels() {
  levels = rules.dict(storedJson(levelsKey(), {}));
}
// no level of its own: a song's chat follows User settings' Song chats (All), a text channel this room's default
// (`notifyRoom:<url>`), else the old single bell (`notify`), else Only @mentions
const levelIn = (v, d) => (LEVELS.includes(v) ? v : d);
const levelOf = (c) =>
  levels[c] ??
  (isSongChat(c) ? levelIn(localStorage.songLevel, 'all') : levelIn(localStorage[`notifyRoom:${state.address ? urlFor(state.address) : ''}`], localStorage.notify === 'all' ? 'all' : 'mentions'));
// A mute is a time (ms since 1970; 0 = until turned back on) in `mute:<url>` (the room) or `mute:<url>:<channel>`, checked
// when used (alerts.js muteOn), never by a timer
const roomMuteKey = (address = state.address) => `mute:${urlFor(address)}`;
const isMuted = (c) => !!state.address && (muteOn(localStorage[roomMuteKey()]) || muteOn(localStorage[`${roomMuteKey()}:${c}`]));
let pingAt = 0;
/** @param {any} m @param {{ dm?: boolean, level?: string, here: boolean, title: string, tag: string, open: () => void }} opts */
function raise(m, { dm = false, level, here, title, tag, open }) {
  if (fromMe(m)) return;
  const a = alertOf({
    level,
    dm,
    mention: mentionsMe(m),
    away: away(),
    here,
    dnd: localStorage.dnd === '1',
    deafened: state.deafened,
    sound: localStorage.msgSound !== 'off',
    toast: localStorage.notifyToast !== 'off',
    flash: localStorage.notifyFlash !== 'off',
    muted: isMuted(m.channel)
  });
  if (a.sound && Date.now() - pingAt > 1000) {
    // one ping a second at most
    pingAt = Date.now();
    playCue('message');
  }
  if (a.attention) window.pingFloyd?.attention();
  if (a.notify) toast(title, m.text, tag, open, a.sound);
}
const toastAt = new Map(); // tag -> when it last showed
function toast(title, body, tag, open, silent = false, test = false) {
  if (!('Notification' in window) || Notification.permission !== 'granted') return;
  if (localStorage.notifyToast === 'off' && !test) return; // Desktop notifications off: none, ever (the test button aside)
  if (Date.now() - (toastAt.get(tag) ?? 0) < 3000) return; // a burst in one channel (or song) is one notification
  toastAt.set(tag, Date.now());
  let n;
  try {
    n = new Notification(title, { body: body.replace(FILE_TAG, '').slice(0, 200), tag, silent });
  } catch {
    return;
  } // Android Chrome throws: it shows notifications only from a service worker
  n.onclick = () => {
    window.focus();
    window.pingFloyd?.showWindow();
    open();
    n.close();
  };
}
function askToNotify() {
  if (desktop || !('Notification' in window) || Notification.permission !== 'default' || localStorage.notifyAsked) return;
  addEventListener(
    'click',
    () => {
      localStorage.notifyAsked = 1;
      Notification.requestPermission()?.catch(() => {});
    },
    { once: true }
  );
}
// a level: its icon, its name, its short name (a value on the right, a segment)
const BELLS = { all: ['bell-ring', 'All messages', 'All'], mentions: ['bell', 'Only @mentions', '@mentions'], none: ['bell-off', 'Nothing', 'Nothing'] };
// when a mute stored as v ends: "until 3:40 PM", another day's with its weekday, or (0) until you unmute
function muteEnd(v) {
  if (!+v) return 'until you unmute';
  const d = new Date(+v);
  return `until ${d.toLocaleTimeString([], { ...(d.toDateString() !== new Date().toDateString() && { weekday: 'short' }), hour: 'numeric', minute: '2-digit' })}`;
}
// a channel's bell (or a song chat's: its panel has its own); its icon shows the level, a click opens bellMenu. Muted (the
// channel or the room) it's an amber bell-off (menu.css), so it reads apart from Nothing
function paintNotify(btn = $('notify-btn'), c = state.channel) {
  const muted = isMuted(c),
    end = muted && [localStorage[roomMuteKey()], localStorage[`${roomMuteKey()}:${c}`]].find((v) => muteOn(v));
  const [icon, what] = muted ? ['bell-off', `Muted ${muteEnd(end)}`] : BELLS[levelOf(c)];
  setIcon(btn, icon, `Notifications for ${chatName(c)}: ${what}`); // three levels: the name says which (no aria-pressed)
  btn.classList.toggle('bell-muted', muted);
}
paintNotify();
function paintBells() {
  paintNotify();
  if (!$('jam-chat').hidden) paintNotify($('jam-chat-bell'), songChannel());
}
function setLevel(c, v) {
  levels[c] = v;
  localStorage[levelsKey()] = JSON.stringify(levels);
  paintBells();
  paintUnread();
  renderChannels();
  if ('Notification' in window && Notification.permission === 'default') Notification.requestPermission()?.catch(() => {});
}
// a room's default level (`notifyRoom:<url>`): its channels' without their own
const roomLevel = (address) => levelIn(localStorage[`notifyRoom:${urlFor(address)}`], localStorage.notify === 'all' ? 'all' : 'mentions');
function setRoomLevel(address, v) {
  localStorage[`notifyRoom:${urlFor(address)}`] = v;
  paintBells();
  paintUnread();
  renderChannels();
  renderRail();
}
$('notify-btn').onclick = () => bellMenu(state.channel, $('notify-btn'));
$('jam-chat-bell').onclick = () => bellMenu(songChannel(), $('jam-chat-bell'));
const MUTES = [
  ['15 minutes', 15 * 60e3],
  ['1 hour', 3600e3],
  ['8 hours', 8 * 3600e3],
  ['24 hours', 24 * 3600e3],
  ['Until I turn it back on', 0]
];
function setMute(key, ms) {
  // ms undefined: unmute
  for (const k of Object.keys(localStorage)) if (k.startsWith('mute:') && !muteOn(localStorage[k])) delete localStorage[k]; // the ended ones
  if (ms === undefined) delete localStorage[key];
  else localStorage[key] = ms ? Date.now() + ms : 0;
  paintBells();
  renderChannels();
  renderRail();
  paintUnread();
}
// The menus' notification rows (#772 d): the three levels as radio items; "Mute <what> ▸" its durations, or once muted
// "Unmute <what>" with when it ends on the right. wrap: around each action (the channel list puts the focus back)
const levelItems = (now, pick) => Object.entries(BELLS).map(([v, [, text]]) => ({ text, act: () => pick(v), check: now === v }));
function muteItem(what, key, wrap = (f) => f) {
  const v = localStorage[key];
  return muteOn(v)
    ? { text: `Unmute ${what}`, icon: 'bell-ring', hint: muteEnd(v), act: wrap(() => setMute(key)) }
    : { text: `Mute ${what}`, icon: 'bell-off', sub: MUTES.map(([text, ms]) => ({ text, act: wrap(() => setMute(key, ms)) })) };
}
// a room's (its rail menu): Notifications ▸ showing its default level, and Mute room ▸
function roomNotifyItems(address) {
  const now = roomLevel(address);
  return [{ text: 'Notifications', icon: BELLS[now][0], hint: BELLS[now][2], sub: levelItems(now, (v) => setRoomLevel(address, v)) }, muteItem('room', roomMuteKey(address))];
}
// a text channel's right-click menu (menu.js): Mark as read, Notifications ▸ showing its level, Mute channel ▸, its link; admins delete it
function channelItems(c) {
  const back = (act) => () => {
    act();
    $('channels').querySelectorAll('.channel')[state.channels.indexOf(c)]?.focus();
  }; // the list was redrawn: its row again
  const now = levelOf(c);
  return [
    { text: 'Mark as read', icon: 'check-check', act: back(() => markRead(c)) },
    { text: 'Notifications', icon: BELLS[now][0], hint: BELLS[now][2], sub: levelItems(now, (v) => back(() => setLevel(c, v))()) },
    muteItem('channel', `${roomMuteKey()}:${c}`, back),
    '-',
    { text: 'Copy link', icon: 'link', act: () => copyText(`pf:${c}`) },
    // shortcut: no Rename: the room server has no op to rename a channel (its history and links go by name); add one with it (#667)
    ...(amAdmin()
      ? ['-', { text: 'Delete channel', icon: 'trash-2', danger: true, act: () => ask(`Delete #${c}? Its messages are deleted too.`, 'Delete', () => admin('deletechannel', { name: c })) }]
      : [])
  ];
}
// The bell (#772 d): this chat's level as segments (it stays open), Mute ▸ for it; then the room's, apart (its default and
// its mute, in Room ▸, showing its state), and the rest in User settings
function bellMenu(c, anchor) {
  const song = isSongChat(c),
    seg = uiSegments(
      { ariaLabel: `Notify me about ${chatName(c)}` },
      Object.entries(BELLS).map(([v, [, text, short]]) => [v, short, text]),
      levelOf(c)
    );
  seg.onchange = () => setLevel(c, seg.value);
  const now = roomLevel(state.address),
    roomKey = roomMuteKey();
  openMenu(anchor, [
    { heading: chatName(c) },
    el('div', { className: 'menu-seg' }, seg),
    muteItem(song ? 'song chat' : 'channel', `${roomKey}:${c}`),
    '-',
    {
      text: 'This room',
      icon: 'users',
      hint: muteOn(localStorage[roomKey]) ? 'Muted' : song ? '' : BELLS[now][2], // a song's chat has its own default (User settings)
      sub: [...(song ? [] : [{ heading: 'Room default' }, ...levelItems(now, (v) => setRoomLevel(state.address, v)), '-']), muteItem('room', roomKey)]
    },
    { text: 'Notification settings', icon: 'settings', act: () => openSettings('us-notify-title') }
  ]);
}
function paintDnd() {
  setToggle($('dnd-btn'), localStorage.dnd === '1', ['moon', 'Do Not Disturb is on: no sounds or notifications. Turn it off'], ['moon', 'Do Not Disturb']);
}
paintDnd();
$('dnd-btn').onclick = () => {
  if (localStorage.dnd === '1') delete localStorage.dnd;
  else localStorage.dnd = '1';
  paintDnd();
};
// Opens a channel (from a notification or a search result) and shows that message if it is loaded.
function openChannel(c, ts) {
  if (isSongChat(c) && songOf(c)) {
    // a song's chat: the song, its chat open (the message shows once its history is in)
    if ($('search-dialog').open) $('search-dialog').close();
    openSong(c.slice(4));
    if (jam.openId === c.slice(4)) {
      songChatAt = ts;
      openSongChat(true);
    } // (not while recording in another song)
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
function flashAt(box, [key, value], smooth = false) {
  const li = box.querySelector(`li[data-${key}="${Number(value)}"]`);
  if (!li) return false;
  li.scrollIntoView({ block: 'center', behavior: smooth && !reducedMotion.matches ? 'smooth' : 'auto' });
  li.classList.add('flash');
  setTimeout(() => li.classList.remove('flash'), 2000); // style.css's flash animation
  return true;
}

// Typing: a note to the room at most every 3 s while typing; others show it for 5 s or until that person's message.
const typing = new Map(); // member id -> { channel, until }
let typingSent = 0;
const typingSaid = new Map(); // member id -> when "is typing" was last said: once as they start, then not for 30 s (a busy channel)
function gotTyping(msg) {
  if (!(typing.get(msg.id)?.until > Date.now()) && msg.channel === state.channel && !state.dm && !(typingSaid.get(msg.id) > Date.now() - 30000)) {
    typingSaid.set(msg.id, Date.now());
    $('chat-said').textContent = `${nameOf(msg.id)} is typing…`;
  }
  typing.set(msg.id, { channel: msg.channel, until: Date.now() + 5000 });
  setTimeout(paintTyping, 5100);
  paintTyping();
}
function paintTyping() {
  for (const [id, t] of typing) if (t.until <= Date.now() || !state.members.some((m) => m.id === id)) typing.delete(id);
  const names = [...typing].filter(([, t]) => t.channel === state.channel).map(([id]) => nameOf(id));
  const verb = ` ${names.length > 1 ? 'are' : 'is'} typing…`;
  const text = names.length > 2 ? 'Several people are typing…' : names.length ? names.join(' and ') + verb : '';
  if ($('typing').textContent === text) return; // unchanged: left alone
  if (names.length > 2 || !names.length) $('typing').textContent = text;
  else $('typing').replaceChildren(...names.flatMap((n, i) => [i ? ' and ' : '', el('strong', { textContent: n })]), verb); // the names stand out
}
const fitInput = (t = $('chat-input')) => {
  t.style.height = 'auto';
  if (t.scrollHeight) t.style.height = `${t.scrollHeight}px`;
}; // 0 while hidden (sent from another tab)
// phones: the keyboard takes half the screen, so the voice bar and tabs make way while typing (like Discord)
// iPhone Safari doesn't shrink the page for the keyboard (Android does: interactive-widget in index.html), only the visual
// viewport, so it panned the whole page and the top bar slid away: while typing, the app is the visible height (#633)
const fitKeyboard = () => {
  const vv = window.visualViewport,
    on = document.body.classList.contains('typing-open');
  $('app').style.height = on && vv ? `${vv.height}px` : '';
  if (on) scrollTo(0, 0);
};
window.visualViewport?.addEventListener('resize', fitKeyboard);
$('chat-input').addEventListener('focus', () => {
  document.body.classList.toggle('typing-open', phoneLayout.matches);
  fitKeyboard();
});
$('chat-input').addEventListener('blur', () => {
  document.body.classList.remove('typing-open');
  fitKeyboard();
});
// Android's Back hides the keyboard but keeps the focus: the page growing back (interactive-widget) ends the typing
let shortest = innerHeight;
$('chat-input').addEventListener('focus', () => {
  shortest = innerHeight;
});
addEventListener('resize', () => {
  shortest = Math.min(shortest, innerHeight);
  if (document.activeElement === $('chat-input') && innerHeight > shortest + 150) $('chat-input').blur();
});
$('chat-input').addEventListener('input', () => {
  fitInput();
  const text = $('chat-input').value;
  if (!text.trim() || text.startsWith('/') || Date.now() - typingSent < 3000) return;
  typingSent = Date.now();
  if (!state.dm) send({ t: 'typing', channel: state.channel }); // DMs show no typing (the channel would see it)
});
// Enter sends; Shift+Enter, or Enter inside an unclosed ``` block, is a new line, like Discord (a song chat's box too)
const enterSends = (input, form) =>
  input.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing || e.defaultPrevented) return; // defaultPrevented: a suggestion was picked
    if ((input.value.slice(0, input.selectionStart).match(/```/g) ?? []).length % 2) return;
    e.preventDefault();
    form.requestSubmit();
  });
richBox($('chat-input')); // before enterSends: Enter in a list is the next item (composer.js)
enterSends($('chat-input'), $('chat-form'));
$('chat-form').addEventListener('submit', () => {
  typingSent = 0;
  fitInput();
});

// Search: all channels on the server (stored chat, not only what's loaded), newest first.
let searchQ = '',
  inbox = null; // the q we asked for; inbox: set while this dialog shows the mentions list: { q, since }
const mentionKey = () => `mentionsSeen:${urlFor(state.address)}`;
function openSearch(mentions) {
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
  if (mentions) send({ t: 'search', q: inbox.q });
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
function gotSearch(msg) {
  if (msg.q !== (inbox ? inbox.q : searchQ)) return; // an older search
  if (msg.error) {
    $('search-error').textContent = msg.error;
    return;
  }
  // shortcut: the server's LIKE '@Al' also returns @Alex and keeps only the newest 50, so a short name can see too few; upgrade with a word-boundary filter in the search
  if (inbox) msg = { ...msg, results: msg.results.filter((r) => r.name !== myName() && mentionOf([myName()]).test(r.text)) }; // @Al also matches @Alex
  if (!msg.results.length) return $('search-results').replaceChildren(el('li', { className: 'hint', textContent: inbox ? 'Nobody has mentioned you yet.' : 'No messages found.' }));
  const since = inbox?.since;
  if (inbox) localStorage[mentionKey()] = Math.max(since, msg.results[0].ts); // seen now; this list still lights the new ones
  $('search-results').replaceChildren(
    ...msg.results.map((r) => {
      const when = new Date(r.ts).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
      const go = el('button', {
        type: 'button',
        className: 'link search-go',
        textContent: `${isSongChat(r.channel) ? `♫ ${songOf(r.channel)?.name ?? 'a song'}` : `# ${r.channel}`} · ${r.name} · ${when}`
      });
      go.setAttribute('aria-label', `Go to ${r.name}'s message in ${chatName(r.channel)}, ${when}`);
      go.onclick = () => openChannel(r.channel, r.ts);
      const li = el('li', { className: since !== undefined && r.ts > since ? 'unread-mention' : '' }, go, el('p', {}, formatText(r.text.replace(FILE_TAG, ''))));
      li.onclick = (e) => {
        if (!e.target.closest('a, button, .spoiler')) openChannel(r.channel, r.ts);
      }; // keyboard: its Go button
      return li;
    })
  );
}

// ---------- messages: reactions, replies, edits, pins ----------
// Each message has an id from its server (older stored ones have none and get no controls). Changes come back to
// everyone as {t:'update', msg}: the message as it is now (or deleted), redrawn in place. Hover a message for its tools;
// touch screens have a ⋯ button instead.
const REACTIONS = rules.REACTIONS;
// a message's bar: your 3 most-used reactions (counted on this device, reactUse), else 👍 ❤️ 😂
const topReactions = () => {
  const n = storedJson('reactUse', {}),
    here = (x) => !x.startsWith(':') || !!state.emoji?.some((e) => `:${e.name}:` === x); // a room emoji only in its room
  return [
    ...new Set([
      ...Object.keys(n)
        .filter(here)
        .sort((a, b) => n[b] - n[a]),
      ...REACTIONS
    ])
  ].slice(0, 3);
};
function countReaction(emoji) {
  const n = storedJson('reactUse', {});
  localStorage.reactUse = JSON.stringify({ ...n, [emoji]: (n[emoji] ?? 0) + 1 });
}
let replyTo = null; // { id, name, text, channel }
let popped = ''; // `${id} ${emoji}`: the reaction you just clicked, which pops as its message comes back (never someone else's)

// /poll [2h|3d] Question | option | option (2-10 options; the server checks it all). Votes are keyed by name, like reactions.
function sendPoll(arg) {
  if (state.dm) return notice('Polls go in a channel.');
  const [, n, unit, rest] = /^(?:(\d+)([hd])\s+)?(.*)$/s.exec(arg);
  const hours = n && Number(n) * (unit === 'd' ? 24 : 1);
  const [question, ...options] = rest.split('|').map((s) => s.trim());
  if (!question || options.length < 2 || options.length > 10 || options.includes('')) return notice('Type /poll [2h] Question | option | option (2 to 10 options).');
  send({ t: 'chat', channel: state.channel, text: pollText({ question, options }), poll: { question, options, ...(hours && { hours }) } });
}
const pollText = (p) => `📊 ${p.question}\n${p.options.map((o, i) => `${i + 1}. ${o}`).join('\n')}`; // same as rules.js pollText: a host without polls keeps this text
function pollCard(m) {
  const p = m.poll,
    votes = Object.entries(p.votes ?? {}),
    mine = p.votes?.[myName()];
  const closed = p.ends && Date.now() > p.ends;
  const opts = p.options.map((o, i) => {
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

function messageTools(li, m) {
  if (!m.id) return;
  li.dataset.id = m.id;
  const change = (t, extra) => send({ t, channel: m.channel, id: m.id, ...extra });
  const react = (emoji) => {
    if (!m.reactions?.[emoji]?.includes(myName())) countReaction(emoji);
    popped = `${m.id} ${emoji}`;
    change('react', { emoji });
  };
  const pop = popped.startsWith(`${m.id} `) ? popped : ''; // this redraw is your click's echo
  if (pop) popped = '';
  // an emoji's text, or a Lucide icon (its label is the tooltip and what screen readers say)
  const tool = (label, text, onclick, icon) => {
    const b = el('button', { type: 'button', textContent: text, title: label, onclick });
    b.setAttribute('aria-label', label);
    return icon ? setIcon(b, icon, label) : b;
  };
  const time = li.querySelector('time');
  if (m.edited) time.after(el('span', { className: 'edited', textContent: '(edited)' }));
  if (m.pinned) {
    const mark = el('span', { className: 'pinned-mark', title: 'Pinned' }, iconOf('pin'));
    mark.setAttribute('role', 'img');
    mark.setAttribute('aria-label', 'Pinned');
    time.after(mark);
  }
  if (m.reply) {
    // the quoted message as it is now when loaded here; missing but newer than the oldest loaded means deleted (ids only grow)
    const h = state.history[m.channel] ?? [];
    const now = h.find((x) => x.id === m.reply.id);
    const gone = !now && m.reply.id > (h.find((x) => x.id)?.id ?? Infinity);
    const text = now ? now.text.replace(FILE_TAG, '').trim().slice(0, 100) : gone ? 'Original message was deleted' : m.reply.text;
    const quote = el(
      'button',
      { type: 'button', className: 'reply-quote', title: 'Show the message this replies to', onclick: () => flashAt(boxOf(m.channel), ['id', m.reply.id], true) },
      el('strong', { textContent: m.reply.name }),
      text
    );
    li.prepend(quote);
  }
  const me = myName();
  const reacted = Object.entries(m.reactions ?? {});
  if (reacted.length) {
    li.append(
      el(
        'div',
        { className: 'reactions' },
        ...reacted.map(([emoji, names]) => {
          const chip = tool(`${emoji} ${names.join(', ')}`, `${emoji} ${names.length}`, () => react(emoji));
          chip.className = pop === `${m.id} ${emoji}` ? 'reaction pop' : 'reaction';
          chip.onanimationend = () => chip.classList.remove('pop'); // once: not again when the chat is shown again
          chip.replaceChildren(emojiNode(emoji), ` ${names.length}`); // a room emoji's picture
          chip.title = names.join(', ');
          chip.setAttribute('aria-pressed', names.includes(me));
          return chip;
        })
      )
    );
  }
  const mine = isMine(m),
    file = FILE_TAG.test(m.text),
    editable = mine && !m.poll && !m.fwd && !file;
  const pick = () => openEmoji((emoji) => react(emoji));
  // its right-click menu and the bar's ⋯ More (menu.js); a key's item also works on a focused message (messageKeys)
  li.menu = () => {
    const who = whoIs(m.from, m.name);
    return [
      { text: 'Add reaction', icon: 'smile-plus', key: '+', act: pick },
      { text: 'Reply', icon: 'reply', key: 'R', act: () => startReply(m) },
      ...(file ? [] : [{ text: 'Forward', icon: 'forward', act: () => forwardPick(m) }]),
      { text: 'Copy text', icon: 'copy', act: () => copyText(m.text.replace(FILE_TAG, '').trim()) },
      ...(isSongChat(m.channel)
        ? []
        : [
            { text: 'Copy link', icon: 'link', act: () => copyText(`pf:${m.channel}/${m.id}`) },
            { text: 'Mark unread', icon: 'mail', act: () => markUnread(m) }
          ]),
      ...(who !== undefined && who !== state.me ? [{ text: `Message ${m.name}`, icon: 'message-circle', act: () => openDm(who) }] : []),
      { text: m.pinned ? 'Unpin' : 'Pin', icon: m.pinned ? 'pin-off' : 'pin', act: () => change('pin', { pinned: !m.pinned }) },
      { text: isLater(m) ? 'Remove from Saved' : 'Save for later', icon: isLater(m) ? 'bookmark-x' : 'bookmark', act: () => toggleLater(m) },
      ...(editable ? [{ text: 'Edit', icon: 'pencil', key: 'E', act: () => startEdit(li, m) }] : []),
      ...(mine || amAdmin() ? ['-', { text: 'Delete', icon: 'trash-2', key: 'Del', danger: true, act: () => askDelete(() => change('delete')) }] : [])
    ];
  };
  const keyed = (b, key) => {
    b.title = `${b.title} (${key})`;
    return b;
  };
  const tools = el('div', { className: 'msg-tools' });
  // built when shown, not drawn: whether we're an admin is known only once the roster is in. Compact (#660): your 3
  // reactions, add one, Reply, Edit (else Forward), and ⋯ More for the rest: the right-click menu
  const fill = () =>
    tools.replaceChildren(
      ...topReactions().map((emoji) => {
        const b = tool(`React ${emoji}`, '', () => react(emoji));
        b.append(emojiNode(emoji)); // a room emoji's picture
        return b;
      }),
      keyed(tool('Add reaction', '', pick, 'smile-plus'), '+'),
      el('span', { className: 'tools-sep' }),
      keyed(
        tool('Reply', '', () => startReply(m), 'reply'),
        'R'
      ),
      ...(editable
        ? [
            keyed(
              tool('Edit', '', () => startEdit(li, m), 'pencil'),
              'E'
            )
          ]
        : file
          ? []
          : [tool('Forward', '', () => forwardPick(m), 'forward')]),
      Object.assign(
        tool(
          'More',
          '',
          (e) => {
            const r = e.currentTarget.getBoundingClientRect();
            openMenu(more, li.menu(), { x: r.left, y: r.bottom + 4 }, e.detail === 0); // focus comes back to the ⋯ that stays (the bar hides); a key's opens on its first item
          },
          'ellipsis'
        ),
        { ariaHasPopup: 'menu' }
      )
    );
  // not on touch: a tap also fires pointerenter, and rebuilding the tools swapped the button under the finger (two taps to Reply)
  // (built once on a touch, though: a touch laptop shows them on :hover)
  li.addEventListener('pointerenter', (e) => (e.pointerType !== 'touch' || !tools.childElementCount) && fill());
  li.addEventListener('focusin', (e) => tools.contains(e.target) || fill());
  // touch screens show it; elsewhere it's there for the keyboard (seen when focused)
  const more = tool(
    'Message actions',
    '',
    () => {
      fill();
      li.classList.toggle('tools-open');
    },
    'ellipsis'
  );
  more.className = 'tools-toggle';
  tools.addEventListener('click', () => li.classList.remove('tools-open')); // a tool was picked: the bar goes
  li.append(more, tools);
}

// Touch screens: a long press on a message opens its tools, like Discord's app (its ⋯ shows only while they're open, or
// focused from a keyboard). One listener for the list; the timer runs only while a finger is down. 350 ms: Android starts
// its text selection at ~400 ms and may cancel the touch; its touch contextmenu (a long press) opens them too.
let pressTimer = 0;
const pressed = (e) => !e.target.closest('button, a, canvas, textarea, .spoiler') && e.target.closest('li[data-id]');
const openTools = (li) => li.classList.contains('tools-open') || li.querySelector(':scope > .tools-toggle')?.click();
function longPress(list) {
  // the channel's list, and a song chat's
  list.addEventListener('pointerdown', (e) => {
    clearTimeout(pressTimer);
    const li = e.pointerType === 'touch' && pressed(e);
    if (li) pressTimer = setTimeout(() => openTools(li), 350);
  });
  list.addEventListener('contextmenu', (e) => {
    const li = e.pointerType === 'touch' && pressed(e); // a right-click keeps the browser's menu
    if (li) {
      e.preventDefault();
      clearTimeout(pressTimer);
      openTools(li);
    }
  });
  for (const t of ['pointerup', 'pointercancel', 'pointerleave']) list.addEventListener(t, () => clearTimeout(pressTimer)); // a scroll cancels the pointer
}
longPress($('messages'));
// A focused message's keys (#660): R reply, E edit, + react, Delete: its menu's items with that key
function messageKeys(e) {
  if (e.ctrlKey || e.metaKey || e.altKey || e.target.closest('textarea, input')) return;
  const key = { r: 'R', e: 'E', '+': '+', Delete: 'Del', Backspace: 'Del' }[e.key.length === 1 ? e.key.toLowerCase() : e.key];
  const it =
    key &&
    e.target
      .closest('li[data-id]')
      ?.menu?.()
      .find((x) => x.key === key);
  if (!it) return;
  e.preventDefault();
  e.stopPropagation(); // the song chat is in the song's dialog: its Delete is for the selected takes
  it.act();
}
$('messages').addEventListener('keydown', messageKeys);
// Alt + click on a message marks the channel unread from it (the tool below does it on touch screens)
$('messages').addEventListener('click', (e) => {
  const li = e.altKey && !state.dm && !e.target.closest('button, a') && e.target.closest('li[data-id]');
  const m = li && state.history[state.channel]?.find((x) => x.id === Number(li.dataset.id));
  if (m) {
    e.preventDefault();
    markUnread(m);
  }
});

// A message's link, pf:<channel>/<id> (its Copy link; room-relative: the same room's app opens it, in any channel it can show). Pasted
// into a message it is drawn as a button quoting the message when it is loaded; a click opens its channel and jumps to it.
function msgLink(c, id) {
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
function channelLink(c, voice) {
  const b = el('button', { type: 'button', className: 'link msg-link', textContent: voice ? `🔊 ${voiceTitle(c)}` : `# ${c}`, title: voice ? 'Join this voice channel' : 'Open this channel' });
  b.onclick = () => {
    if (!(voice ? state.voiceChannels : state.channels).includes(c)) return notice(voice ? `There's no voice channel ${c} in this room.` : `There's no #${c} in this room.`);
    if (voice) voiceTap(c);
    else showChannel(c);
  };
  return b;
}
const askDelete = (then) => ask('Delete this message?', 'Delete', then);

function messageUpdate(m) {
  // only changes that can touch the list: a reaction burst must not resend it (each costs reads and the change ration)
  if ($('pins-dialog').open && m.channel === state.channel && (m.deleted || 'pinned' in m)) send({ t: 'pins', channel: m.channel });
  const h = state.history[m.channel] ?? [];
  const i = h.findIndex((x) => x.id === m.id);
  if (i < 0) return ((m.channel === state.channel && !state.dm) || songChatOpen(m.channel)) && redraw(m); // not in the list (past the cap), maybe still drawn
  const was = h[i];
  if (m.deleted && h[i].from === state.me) sharedFiles.delete(h[i].text.match(FILE_TAG)?.[1]); // a deleted file stops being served
  if (m.deleted) h.splice(i, 1);
  else h[i] = m;
  if (unread.has(m.channel) && was.ts > (seen[m.channel] ?? 0) && !fromMe(was)) {
    recount(m.channel);
    renderChannels();
    paintUnread();
  } // a mention deleted or edited out
  if (m.channel !== state.channel && !songChatOpen(m.channel)) return;
  const next = m.deleted && boxOf(m.channel).querySelector(`li[data-id="${m.id}"]`)?.nextElementSibling; // the one below regroups under what is now above it
  redraw(m);
  const below = next?.dataset.id && h.find((x) => String(x.id) === next.dataset.id);
  if (below) redraw(below);
  h.filter((x) => x.reply?.id === m.id).forEach(redraw); // replies quote it as it is now
}

// A message drawn again in its place (or removed), keeping the scroll. Not while it's being edited: that redraws when it ends.
function redraw(m) {
  const box = boxOf(m.channel);
  const old = box.querySelector(`li[data-id="${m.id}"]`);
  if (!old || m.deleted) {
    // its day and New lines go with it when nothing of theirs is left after it (else two date lines, or a line last)
    if (old && !old.nextElementSibling?.matches(':not(.divider)')) while (old.previousElementSibling?.classList.contains('divider')) old.previousElementSibling.remove();
    return old?.remove();
  }
  if (old.querySelector('.edit-box')) return;
  const top = box.scrollTop;
  appendMessage(m, box, old.previousElementSibling, false); // drawn like any message (grouped under what is above it), then moved into the old one's place
  const li = box.lastElementChild;
  li.querySelectorAll('img').forEach((img) => {
    img.onload = null;
  }); // its size is known: no jump to the bottom
  old.replaceWith(li);
  box.scrollTop = top;
}

function startReply(m) {
  cancelReply(); // one reply at a time: the other box's bar goes
  replyTo = { id: m.id, name: m.name, text: m.text.replace(FILE_TAG, '').trim().slice(0, 100), channel: m.channel };
  const [bar, name, input] = isSongChat(m.channel) ? ['jam-chat-reply', 'jam-chat-reply-name', 'jam-chat-input'] : ['reply-bar', 'reply-name', 'chat-input'];
  $(name).textContent = m.name;
  $(bar).hidden = false;
  $(input).focus();
}
function cancelReply() {
  replyTo = null;
  $('reply-bar').hidden = $('jam-chat-reply').hidden = true;
}
// the reply for the message being sent to c ({} if none), and the reply bar goes
function takeReply(c = state.channel) {
  const r = replyTo?.channel === c && replyTo;
  cancelReply();
  return r ? { reply: { id: r.id, name: r.name, text: r.text } } : {};
}
$('reply-cancel').onclick = cancelReply;
$('chat-input').addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && replyTo && $('suggest').hidden) {
    e.preventDefault(); // only the reply goes, not the unread too
    cancelReply();
  }
});

// Inline: Enter saves, Shift+Enter is a new line, Esc cancels. The server's update redraws the message.
function startEdit(li, m) {
  li.classList.remove('tools-open');
  if (li.querySelector('.edit-box')) return;
  const text = li.querySelector(':scope > p');
  const box = el('textarea', { className: 'edit-box', value: m.text, rows: Math.min(8, m.text.split('\n').length) });
  box.setAttribute('aria-label', 'Edit message');
  if (text) {
    text.hidden = true;
    text.after(box);
  } else li.querySelector('time').after(box);
  const rich = richBox(box, false); // the bar over it: before its keys, so Enter in a list is the next item
  const done = () => {
    rich.remove();
    if (text) text.hidden = false;
    const now = state.history[m.channel]?.find((x) => x.id === m.id);
    if (now && now !== m) redraw(now); // changed (e.g. a reaction) while we typed
  };
  box.onkeydown = (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      done();
    }
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing || e.defaultPrevented) return;
    e.preventDefault();
    if (box.value.trim() && box.value !== m.text) send({ t: 'edit', channel: m.channel, id: m.id, text: box.value });
    done();
  };
  box.focus();
}

// ↑ in the message box brings back your earlier messages here, like a shell (#533): ↑ older, ↓ newer, ↓ past the newest or Esc puts back what
// was in the box. Enter sends it as a new message; → on it unchanged (caret at the end) edits that message instead. Typing keeps it as typed.
// Only from an empty box, or with the caret at its start (a draft isn't lost to one stray ↑), and on the first/last line. Not in DMs (no editing there).
function endRecall(restore) {
  $('messages').querySelector('li.recalled')?.classList.remove('recalled');
  if (restore && recall) {
    $('chat-input').value = recall.before; // not saved: the draft in storage never changed
    fitInput();
  }
  recall = null;
}
function recallShow(i) {
  const input = $('chat-input'),
    m = recall.list[i];
  $('messages').querySelector('li.recalled')?.classList.remove('recalled');
  recall.i = i;
  input.value = m.text;
  input.setSelectionRange(m.text.length, m.text.length);
  fitInput();
  const li = $('messages').querySelector(`li[data-id="${m.id}"]`);
  li?.classList.add('recalled');
  li?.scrollIntoView({ block: 'nearest' });
  $('chat-said').textContent = `Recalled message ${i + 1} of ${recall.list.length}, press Right to edit`;
}
$('chat-input').addEventListener('input', () => endRecall(false));
$('chat-input').addEventListener('keydown', (e) => {
  if (e.altKey || e.shiftKey || e.ctrlKey || e.metaKey || e.isComposing || e.defaultPrevented || state.dm || !$('suggest').hidden) return;
  const v = e.target.value,
    { selectionStart: at, selectionEnd: end } = e.target;
  if (recall && e.key === 'Escape') {
    e.preventDefault();
    endRecall(true);
  } else if (recall && e.key === 'ArrowDown' && !v.slice(end).includes('\n')) {
    e.preventDefault();
    if (recall.i) recallShow(recall.i - 1);
    else endRecall(true);
  } else if (recall && e.key === 'ArrowRight' && at === v.length && end === at) {
    const m = recall.list[recall.i],
      li = $('messages').querySelector(`li[data-id="${m.id}"]`);
    if (!li) return;
    e.preventDefault();
    endRecall(true);
    startEdit(li, m);
  } else if (e.key === 'ArrowUp' && at === end && !v.slice(0, at).includes('\n') && (recall || !v || !at)) {
    recall ??= {
      list: (state.history[state.channel] ?? []).filter((x) => isMine(x) && !x.deleted && !x.poll && !x.fwd && typeof x.text === 'string' && !FILE_TAG.test(x.text)).reverse(),
      i: -1,
      before: v
    };
    if (recall.i + 1 < recall.list.length) recallShow(recall.i + 1);
    else if (recall.i < 0) return void (recall = null); // nothing of yours here
    e.preventDefault();
  }
});

$('pins-btn').onclick = () => {
  $('pins-title').textContent = `Pinned in #${state.channel}`;
  $('pins-list').replaceChildren(el('li', { className: 'hint', textContent: 'Loading…' }));
  $('pins-dialog').showModal();
  send({ t: 'pins', channel: state.channel });
};
function showPins(msg) {
  if (!$('pins-dialog').open || msg.channel !== state.channel) return;
  $('pins-list').replaceChildren(
    ...msg.msgs.map((m) => {
      const when = new Date(m.ts).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
      const b = el(
        'button',
        { type: 'button', className: 'pin-item', title: 'Show it in the chat' },
        el('strong', { textContent: m.name }),
        el('time', { textContent: when }),
        el('span', { textContent: m.text.replace(FILE_TAG, '') })
      );
      b.onclick = () => {
        $('pins-dialog').close();
        flashAt($('messages'), ['id', m.id], true);
      };
      return el('li', {}, b);
    })
  );
  if (!msg.msgs.length) $('pins-list').append(el('li', { className: 'hint', textContent: 'Nothing is pinned here yet. Pin a message with its pin button.' }));
}

// ---------- emoji: the picker (the message box's smiley, a message's Add reaction) and : suggestions ----------
// The list (renderer/emoji.js, ~40 KB: Unicode's emoji and CLDR names) loads the first time either is used.
// code: the name as typed after a colon ("face with tears of joy" -> face_with_tears_of_joy)
let emojiList = null,
  emojiLoading = null;
const loadEmoji = () =>
  (emojiLoading ??= new Promise((ok, fail) =>
    document.head.append(
      el('script', {
        src: workletUrl('emoji.js'),
        onload: ok,
        onerror: () => {
          emojiLoading = null;
          fail(new Error('no emoji list'));
        }
      })
    )
  ).then(
    () =>
      (emojiList = EMOJI.flatMap(([group, list]) =>
        list.split('|').map((s) => {
          const name = s.slice(s.indexOf(' ') + 1);
          return {
            e: s.slice(0, s.indexOf(' ')),
            name,
            group,
            code: name
              .normalize('NFD')
              .replace(/\p{M}/gu, '')
              .toLowerCase()
              .replace(/[^a-z0-9]+/g, '_')
              .replace(/^_|_$/g, '')
          };
        })
      ))
  ));
// the room's own emoji (#288), as the list's entries: typed and sent as :name:
const roomEmoji = () => (state.emoji ?? []).map((x) => ({ e: `:${x.name}:`, name: x.name, group: 'This room', code: x.name, pic: x.pic }));
// a room emoji's picture (an <img>, never CSS url(): the pictures come from other people), else the text as it is
function emojiNode(key) {
  const x = state.emoji?.find((e) => `:${e.name}:` === key);
  return x ? el('img', { className: 'emoji', src: x.pic, alt: key, title: key }) : document.createTextNode(key);
}
// names starting with q first, then names with a word starting with it (":joy" finds face_with_tears_of_joy); the room's first
const emojiFind = (q) => {
  const all = [...roomEmoji(), ...(emojiList ?? [])];
  return [...all.filter((x) => x.code.startsWith(q)), ...all.filter((x) => !x.code.startsWith(q) && x.code.includes(`_${q}`))];
};
// in the suggestion list: a colon and 2+ letters of a name, like Discord (called by suggestions())
function emojiSuggestions(text) {
  const typed = /(?:^|\s):([\w+-]{2,})$/.exec(text)?.[1];
  if (!typed) return null;
  if (!emojiList)
    loadEmoji().then(
      () => document.activeElement === $('chat-input') && showSuggest(),
      () => {}
    ); // the room's meanwhile
  return emojiFind(typed.toLowerCase().replace(/[^a-z0-9]+/g, '_'))
    .slice(0, 8)
    .map((x) => ({ text: `${text.slice(0, -typed.length - 1)}${x.e} `, label: x.pic ? '' : x.e, pic: x.pic, help: `:${x.code}:` }));
}
const pickButton = (x) => {
  const b = el(
    'button',
    {
      type: 'button',
      className: 'emoji-pick',
      title: `:${x.code}:`,
      onclick: () => {
        $('emoji-dialog').close();
        emojiPicked?.(x.e);
      }
    },
    x.pic ? el('img', { className: 'emoji', src: x.pic, alt: '' }) : x.e
  );
  b.setAttribute('aria-label', x.name);
  b.dataset.code = x.code;
  return b;
};
const withGroups = (list) => list.flatMap((x, i) => [...(x.group === list[i - 1]?.group ? [] : [el('h3', { className: 'emoji-group', textContent: x.group })]), pickButton(x)]);
let emojiPicked = null; // what a pick does: put it in the message box, or react with it
function openEmoji(then) {
  emojiPicked = then;
  // like ask(): in the window whose click asked (a song's own window, for its chat's Add reaction); dock() brings it back
  const d = $('emoji-dialog'),
    here = /** @type {Node} */ (window.event?.target)?.ownerDocument ?? document;
  if (d.open) d.close();
  if (d.ownerDocument !== here) here.body.append(d);
  $('emoji-search').value = '';
  $('emoji-room').replaceChildren(...withGroups(roomEmoji())); // they change: drawn each time
  d.showModal();
  if (matchMedia('(pointer: fine)').matches) $('emoji-search').focus(); // phones: don't pop the keyboard over the grid
  filterEmoji();
  if ($('emoji-all').querySelector('.emoji-pick')) return;
  $('emoji-all').replaceChildren(el('p', { className: 'hint', textContent: 'Loading…' }));
  loadEmoji().then(
    () => {
      $('emoji-all').replaceChildren(...withGroups(emojiList)); // built once (~1,900 buttons); a search only hides the others
      filterEmoji();
    },
    () => $('emoji-all').replaceChildren(el('p', { className: 'error', textContent: "Couldn't load the emoji. Close this and try again." }))
  );
}
const emojiQuery = () =>
  $('emoji-search')
    .value.trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '_')
    .replace(/^_|_$/g, '');
function filterEmoji() {
  const q = emojiQuery();
  for (const n of $('emoji-grid').querySelectorAll('.emoji-pick, .emoji-group')) n.hidden = n.matches('h3') ? !!q : !!q && !n.dataset.code.startsWith(q) && !n.dataset.code.includes(`_${q}`);
}
$('emoji-search').oninput = filterEmoji;
$('emoji-search').onkeydown = (e) => {
  // Enter: the one named that, else the first whose name starts with it ("fire": 🔥, not ❤️‍🔥), else the first shown
  if (e.key !== 'Enter') return;
  e.preventDefault();
  const shown = [...$('emoji-grid').querySelectorAll('.emoji-pick:not([hidden])')];
  const q = emojiQuery();
  (shown.find((b) => b.dataset.code === q) ?? shown.find((b) => b.dataset.code.startsWith(q)) ?? shown[0])?.click();
};
$('emoji-btn').onclick = () => {
  const t = $('chat-input'),
    at = [t.selectionStart, t.selectionEnd]; // the modal dialog loses the box's caret
  openEmoji((emoji) => {
    t.setRangeText(emoji, ...at, 'end');
    t.focus();
    t.dispatchEvent(new Event('input')); // the draft, the box's height
  });
};

// ---------- forward and save for later
// "Forwarded from Sam in #song-3": the original's author, place and time (the server wrote fwd; text only)
function fwdLine(f) {
  const where = isSongChat(f.channel) ? (songOf(f.channel)?.name ?? 'a song') : `#${f.channel}`;
  const line = el('div', { className: 'fwd', title: new Date(f.ts).toLocaleString() }, iconOf('forward'), 'Forwarded from ', el('strong', { textContent: String(f.name) }), ` in ${where}`);
  return line;
}
// Forward: the channels, songs and open conversations in a small list; the server copies the message (a riff by reference)
function forwardPick(m) {
  const src = { channel: m.channel, id: m.id };
  const to = (label, msg) => {
    const b = el('button', { type: 'button', className: 'pin-item', textContent: label });
    b.onclick = () => {
      $('forward-dialog').close();
      send({ ...msg, src });
    }; // the server's echo says it went (noteChat, gotDm)
    return el('li', {}, b);
  };
  $('forward-list').replaceChildren(
    ...state.channels.map((c) => to(`#${c}`, { t: 'forward', channel: c })),
    ...jam.list.map((s) => to(`♫ ${s.name}`, { t: 'forward', channel: `jam:${s.id}` })),
    ...[...dms].filter(([, c]) => !c.left).map(([id, c]) => to(`@${c.name}`, { t: 'dm', to: id }))
  );
  $('forward-dialog').showModal();
}
// Saved: a personal list in localStorage.saved (it follows an account: sync.js), refs plus a short snippet, no message text kept
const SAVED_MAX = 50; // keep in step with the sync's size cap (65536 characters: 50 rows are ~10 KB)
function laterList() {
  // read the way a synced value must be: junk dropped, fields clamped
  try {
    const l = JSON.parse(localStorage.saved ?? '[]');
    return (Array.isArray(l) ? l : [])
      .filter((s) => s && typeof s.room === 'string' && typeof s.channel === 'string' && Number.isInteger(s.id))
      .slice(0, SAVED_MAX)
      .map((s) => ({
        room: s.room.slice(0, 200),
        channel: s.channel.slice(0, 40),
        id: s.id,
        ts: Number(s.ts) || 0,
        name: String(s.name ?? '').slice(0, 32),
        snippet: String(s.snippet ?? '').slice(0, 80),
        ...(Number.isFinite(s.remindAt) && { remindAt: s.remindAt }),
        ...(s.done && { done: 1 })
      }));
  } catch {
    return [];
  }
}
const setLater = (l) => {
  localStorage.saved = JSON.stringify(l);
};
const sameRef = (a) => (b) => a.room === b.room && a.channel === b.channel && a.id === b.id; // a row is found by what it refers to, never by position: a sync may reorder the list
const sameMsg = (m) => sameRef({ room: urlFor(state.address), channel: m.channel, id: m.id });
const isLater = (m) => laterList().some(sameMsg(m));
function toggleLater(m) {
  const l = laterList();
  if (l.some(sameMsg(m))) return setLater(l.filter((s) => !sameMsg(m)(s)));
  if (l.length >= SAVED_MAX) return notice(`Saved holds ${SAVED_MAX} messages. Remove one first.`);
  setLater([{ room: urlFor(state.address), channel: m.channel, id: m.id, ts: m.ts, name: m.name, snippet: m.text.replace(FILE_TAG, '').trim().slice(0, 80) }, ...l]);
  notice('Saved for later. Find it under the bookmark.');
}
const REMIND = [
  ['', 'No reminder'],
  ['60', 'In 1 hour'],
  ['180', 'In 3 hours'],
  ['tomorrow', 'Tomorrow morning']
];
function remindAtOf(v) {
  if (v !== 'tomorrow') return Date.now() + Number(v) * 60000;
  const d = new Date();
  d.setDate(d.getDate() + 1);
  return d.setHours(9, 0, 0, 0);
}
function showLater() {
  const l = laterList();
  $('saved-list').replaceChildren(
    ...l.map((s) => {
      const here = s.room === urlFor(state.address);
      const jump = el(
        'button',
        { type: 'button', className: 'pin-item', title: here ? 'Show it in the chat' : 'Saved in another room' },
        el('strong', { textContent: s.name }),
        el('time', { textContent: s.channel.startsWith('jam:') ? 'in a song' : `#${s.channel}` }),
        el('span', { textContent: s.snippet })
      );
      jump.disabled = !here || (!state.channels.includes(s.channel) && !isSongChat(s.channel));
      jump.onclick = () => {
        $('saved-dialog').close();
        openChannel(s.channel, s.ts);
      };
      const pick = el('select', { className: 'saved-remind' }, ...REMIND.map(([v, t]) => el('option', { value: v, textContent: t })));
      pick.setAttribute('aria-label', `Remind me about the message from ${s.name}`);
      const when = el('span', {
        className: 'saved-when',
        textContent: s.done ? 'Reminder sent' : s.remindAt ? `Reminder ${new Date(s.remindAt).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' })}` : ''
      });
      pick.onchange = () => {
        const now = laterList();
        setLater(
          now.map((x) => {
            const { remindAt, done, ...rest } = x;
            return sameRef(s)(x) ? { ...rest, ...(pick.value && { remindAt: remindAtOf(pick.value) }) } : x;
          })
        );
        showLater();
      };
      const x = setIcon(el('button', { type: 'button', className: 'btn-ghost' }), 'x', 'Remove from Saved');
      x.onclick = () => {
        setLater(laterList().filter((r) => !sameRef(s)(r)));
        showLater();
      };
      return el('li', { className: 'saved-row' }, jump, el('div', { className: 'saved-ctl' }, pick, when, x));
    })
  );
  if (!l.length) $('saved-list').append(el('li', { className: 'hint', textContent: 'Nothing saved yet. Save a message with its bookmark button.' }));
}
$('saved-btn').onclick = () => {
  showLater();
  $('saved-dialog').showModal();
};
// Reminders are local: every 30 s (and at launch: ones missed while closed) a due one is a notification, once
function remindDue() {
  const l = laterList(),
    now = Date.now();
  const due = l.filter((s) => s.remindAt <= now && !s.done);
  if (!due.length) return;
  setLater(l.map((s) => (due.includes(s) ? { ...s, done: 1 } : s)));
  for (const s of due) notice(`Reminder: ${s.name}: ${s.snippet}`); // in the app too: a notification may not show (no permission, Android)
  for (const s of due) toast(`Reminder: ${s.name}`, s.snippet, `saved-${s.channel}-${s.id}`, () => s.room === urlFor(state.address) && openChannel(s.channel, s.ts), false, true);
  if ($('saved-dialog').open) showLater();
}
setInterval(remindDue, 30000);
setTimeout(remindDue, 5000);

// ---------- song chat: each jam song has its own chat, `jam:<song id>` (rules.js chatChannels): ordinary messages, never
// in state.channels. The room sends its history when the song is opened ({t:'jamChat'}, before the song), live messages
// like any channel's. It shows in the song's side panel (#jam-chat, docked or in the song's own window: $ looks there), drawn
// by appendMessage like the channel's; its unread count is on the song's Chat and a dot in the Jams list (jam.js renderJams).
function isSongChat(c) {
  return typeof c === 'string' && c.startsWith('jam:');
}
function songOf(c) {
  return isSongChat(c) ? jam.list.find((s) => s.id === c.slice(4)) : undefined;
}
function chatName(c) {
  return isSongChat(c) ? `“${songOf(c)?.name ?? 'a song'}”` : `#${c}`;
}
function boxOf(c) {
  return isSongChat(c) ? $('jam-chat-list') : $('messages');
}
const songChannel = () => jam.openId && `jam:${jam.openId}`;
function songChatOpen(c) {
  return !!c && c === songChannel() && !$('jam-chat').hidden;
}
const songChatInView = (c) => songChatOpen(c) && $('jam-dialog').open && !jview().document.hidden && jview().document.hasFocus(); // the song's own window when popped out
const songChats = new Set(); // song chats whose history came: a room server without song chat sends none
let songChatOld = false; // the open song's server has no song chat (said once, in the panel)
let songChatAt = 0; // a message to show once its history is in (a notification or search result)
let songStuck = true; // the song chat's list is at its bottom (the main list's stuck)
$('jam-chat-list').addEventListener(
  'scroll',
  (e) => {
    songStuck = atBottom(e.currentTarget);
  },
  { passive: true }
);
const firstLive = new Map(); // song chat -> the ts of its first message that came live this session (gotSongChat)
function songChatShown() {
  // the open song's chat counts as seen while it's on screen
  const c = songChannel();
  if (!c || !songChatInView(c)) return;
  seen[c] = Math.max(seen[c] ?? 0, newest(c));
  saveSeen(c);
  if (unread.delete(c)) paintUnread();
}
function openSongChat(on = $('jam-chat').hidden) {
  // the song's Chat (and the panel's back button on phones)
  $('jam-chat').hidden = !on;
  if (!on && isSongChat(replyTo?.channel)) cancelReply();
  paintSongChat();
  if (!on) return $('jam-chat-btn').focus();
  $('jam-dialog').style.setProperty('--chat-top', `${$('jam-dialog').querySelector('.jam-head').offsetHeight}px`); // under the header
  renderSongChat();
  if (!phoneLayout.matches) $('jam-chat-input').focus(); // phones: no keyboard over it at once
}
function renderSongChat() {
  const c = songChannel(),
    box = $('jam-chat-list');
  if (!c || $('jam-chat').hidden) return;
  $('jam-chat-note').hidden = !songChatOld;
  $('jam-chat-input').disabled = songChatOld;
  paintNotify($('jam-chat-bell'), c);
  drawHistory(box, c);
  if (songChatAt) flashAt(box, ['ts', songChatAt]); // until the history asked for comes (gotSongHistory)
  songStuck = atBottom(box); // (its scroll event comes a frame later)
  songChatShown();
}
function paintSongChat() {
  // the Chat button's count and the message box's words (jam.js renderJams)
  const c = songChannel();
  if (!c) return;
  const n = unread.get(c)?.n ?? 0;
  $('jam-chat-count').textContent = n > 99 ? '99+' : String(n);
  $('jam-chat-count').hidden = !n;
  $('jam-chat-btn').title = n ? `${n} new message${n > 1 ? 's' : ''} in this song's chat` : "This song's own chat";
  $('jam-chat-btn').setAttribute('aria-pressed', !$('jam-chat').hidden);
  $('jam-chat-input').placeholder = `Message ${songOf(c)?.name ?? 'this song'}`;
}
const songRationed = new Set(); // song chats whose last open came without history: the room rationed that read (LIMITS.open)
function gotSongHistory({ channel: c, msgs, rationed, mine }) {
  // {t:'jamChat'}: opening the song
  if (!isSongChat(c)) return;
  if (rationed === true) return songRationed.add(c); // what we have stays; the next open fetches it (songOpened)
  if (!Array.isArray(msgs)) return;
  songRationed.delete(c);
  songChats.add(c);
  state.history[c] = msgs;
  if (Array.isArray(mine)) mine.forEach((id) => state.mine?.add(id));
  if (!(c in seen)) {
    // new on this device: nothing is new (loadUnread's rule for channels) but what came live this session
    seen[c] = firstLive.has(c) ? firstLive.get(c) - 1 : (msgs.at(-1)?.ts ?? 0);
    localStorage[seenKey()] = JSON.stringify(seen);
  }
  recount(c);
  paintUnread();
  if (c !== songChannel()) return;
  songChatOld = false;
  if (songChatOpen(c)) renderSongChat();
  songChatAt = 0;
}
function gotSongChat(m) {
  // a live message (app.js), drawn if its chat is open
  if (isSongChat(m.channel) && !firstLive.has(m.channel)) firstLive.set(m.channel, m.ts);
  if (!songChatOpen(m.channel)) return;
  const box = $('jam-chat-list');
  box.append(...breaksBefore(m, state.history[m.channel].at(-2), false));
  box.querySelector('.arrive')?.classList.remove('arrive');
  appendMessage(m, box).classList.add('arrive');
  sayChat(m, $('jam-chat-said'));
}
function songOpened(id) {
  // jam.js: a song opened (its own reply); none of its history before it: an older room server
  if (songChats.has(`jam:${id}`)) return; // drawn as it came (a redraw would lose a found message)
  // rationed (LIMITS.open): not an older server, so its chat works, empty until the next open brings the history
  songChatOld = !songRationed.delete(`jam:${id}`);
  songChatAt = 0;
  renderSongChat();
}
function resetSongChat() {
  // jam.js: another song opened
  $('jam-chat').hidden = true;
  $('jam-chat-list').replaceChildren();
  songChatOld = false;
  if (isSongChat(replyTo?.channel)) cancelReply();
}
function forgetSongChat(id) {
  // jam.js: the song was deleted, and its chat with it
  const c = `jam:${id}`;
  delete state.history[c];
  songChats.delete(c);
  firstLive.delete(c);
  if (unread.delete(c)) paintUnread();
  if (c in seen) {
    delete seen[c];
    localStorage[seenKey()] = JSON.stringify(seen);
  }
  if (c in levels) {
    delete levels[c];
    localStorage[levelsKey()] = JSON.stringify(levels);
  }
}
// Escape in the panel: the reply goes, else the panel (not the song: jam.js's cancel asks this first)
function songChatEscape() {
  if ($('jam-chat').hidden || !$('jam-chat').contains(jview().document.activeElement)) return false;
  if (isSongChat(replyTo?.channel)) cancelReply();
  else openSongChat(false);
  return true;
}
$('jam-chat-btn').onclick = () => openSongChat();
$('jam-chat-back').onclick = () => openSongChat(false);
$('jam-chat-reply-x').onclick = cancelReply;
$('jam-chat-form').onsubmit = (e) => {
  e.preventDefault();
  const input = $('jam-chat-input'),
    text = input.value,
    c = songChannel();
  if (!text.trim() || !c || songChatOld) return;
  if (!online()) return jamStatus("Reconnecting to the room… Your message stays in the box: send it once it's back.");
  send({ t: 'chat', channel: c, text, ...takeReply(c) });
  lastSent = { text, at: Date.now(), channel: c }; // a Slow down puts it back (chatNotice)
  input.value = '';
  fitInput(input);
};
richBox($('jam-chat-input'));
enterSends($('jam-chat-input'), $('jam-chat-form'));
$('jam-chat-input').addEventListener('input', () => fitInput($('jam-chat-input')));
longPress($('jam-chat-list'));
$('jam-chat-list').addEventListener('keydown', messageKeys);

// User settings > Notifications: switches (each saved as 'off' when off, so a missing key means on, as msgSound always was;
// those in OFF_BY_DEFAULT saved as 'on' when on). shortcut: jam events have global switches only, per song waits for #629.
const OFF_BY_DEFAULT = ['jamTakes'];
const switchOn = (key) => (OFF_BY_DEFAULT.includes(key) ? localStorage[key] === 'on' : localStorage[key] !== 'off');
const SWITCHES = {
  'us-toast': 'notifyToast',
  'us-badge': 'notifyBadge',
  'us-flash': 'notifyFlash',
  'us-snd-msg': 'msgSound',
  'us-snd-join': 'soundJoin',
  'us-snd-mute': 'soundMute',
  'us-snd-board': 'soundBoard',
  'us-jam-voice': 'jamVoice',
  'us-jam-song': 'jamSongs',
  'us-jam-take': 'jamTakes'
};
function paintSwitches() {
  for (const [id, key] of Object.entries(SWITCHES)) setPressed($(id), switchOn(key));
  $('us-song').value = levelIn(localStorage.songLevel, 'all');
  $('us-snd-kind').value = msgSoundKind(localStorage.msgSoundKind, soundHas);
  $('us-snd-pick').hidden = $('us-snd-kind').value !== 'custom';
  const blocked = 'Notification' in window && Notification.permission === 'denied';
  $('us-toast-hint').hidden = !blocked;
  $('us-toast').disabled = blocked; // not ON while nothing can show
  if (blocked) setPressed($('us-toast'), false);
  $('us-toast-hint').textContent = blocked
    ? desktop
      ? "Notifications are blocked: allow Ping Floyd in your system's notification settings."
      : 'Notifications are blocked: click the lock by the address, allow Notifications, then reload.'
    : '';
}
for (const [id, key] of Object.entries(SWITCHES)) {
  $(id).onclick = () => {
    if (switchOn(key) === OFF_BY_DEFAULT.includes(key)) delete localStorage[key];
    else localStorage[key] = OFF_BY_DEFAULT.includes(key) ? 'on' : 'off';
    paintSwitches();
    paintUnread(); // the badge switch
  };
}
// The message sound's choice. Custom: a file of ≤ 200 KB and ≤ 3 s, kept in IndexedDB on this device (soundboard.js)
const setKind = (k) => {
  if (k === 'uhoh') delete localStorage.msgSoundKind;
  else localStorage.msgSoundKind = k;
  paintSwitches();
};
$('us-snd-kind').onchange = () => {
  $('us-snd-err').textContent = '';
  const k = $('us-snd-kind').value;
  if (k === 'custom' && !soundHas) $('us-snd-pick').hidden = false;
  else setKind(k); // chosen only once a file passes; never a file dialog from change (arrow keys fire it)
};
$('us-snd-pick').onclick = () => $('us-snd-file').click();
$('us-snd-play').onclick = () => playCue('message');
$('us-snd-file').onchange = async () => {
  const f = $('us-snd-file').files[0];
  $('us-snd-file').value = '';
  $('us-snd-err').textContent = '';
  if (!f) return;
  const err = (t) => {
    $('us-snd-err').textContent = t;
    paintSwitches();
  };
  if (f.size > MSG_FILE_MAX) return err(msgSoundError(f.size, 1));
  const bytes = await f.arrayBuffer();
  const ctx = cueCtx ?? set$cueCtx(new AudioContext());
  let buf;
  try {
    buf = await ctx.decodeAudioData(bytes.slice(0));
  } catch {
    return err("That isn't a sound this app can play.");
  }
  const bad = msgSoundError(f.size, buf.duration);
  if (bad) return err(bad);
  try {
    await soundPut({ name: f.name.slice(0, 80), bytes });
  } catch {
    return err("This browser won't keep the file.");
  }
  set$customBuf(buf);
  set$soundHas(true);
  setKind('custom');
  $('us-snd-note').textContent = `Using ${f.name.slice(0, 80)}. It stays on this device only.`;
};
$('us-song').onchange = () => {
  if ($('us-song').value === 'all') delete localStorage.songLevel;
  else localStorage.songLevel = $('us-song').value;
  paintUnread();
};
$('us-test-toast').onclick = async () => {
  if (!('Notification' in window)) return notice('This browser has no notifications.');
  if (Notification.permission === 'default') await Notification.requestPermission()?.catch(() => {});
  paintSwitches();
  toast('Ping Floyd', 'This is a test notification.', `test-${Date.now()}`, () => {}, false, true);
};

function set$below(v) {
  return (below = v);
}
function set$stuck(v) {
  return (stuck = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  view: { get: () => view },
  pressed: { get: () => pressed },
  levels: { get: () => levels, set: (v) => (levels = v) },
  below: { get: () => below, set: (v) => (below = v) },
  seen: { get: () => seen, set: (v) => (seen = v) },
  renderMessages: { get: () => renderMessages },
  kept: { get: () => kept, set: (v) => (kept = v) },
  unread: { get: () => unread },
  popped: { get: () => popped, set: (v) => (popped = v) },
  away: { get: () => away },
  newest: { get: () => newest },
  SEND: { get: () => SEND },
  chatInView: { get: () => chatInView },
  typing: { get: () => typing },
  toast: { get: () => toast },
  paintUnread: { get: () => paintUnread },
  previews: { get: () => previews },
  appendMessage: { get: () => appendMessage },
  breaksBefore: { get: () => breaksBefore },
  redraw: { get: () => redraw },
  pending: { get: () => pending },
  inbox: { get: () => inbox, set: (v) => (inbox = v) },
  runSearch: { get: () => runSearch },
  renderChannels: { get: () => renderChannels },
  recall: { get: () => recall, set: (v) => (recall = v) },
  draftsRead: { get: () => draftsRead },
  levelsKey: { get: () => levelsKey },
  paintNotify: { get: () => paintNotify },
  longPress: {
    get: () => longPress,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (longPress = v)
  },
  fwdLine: { get: () => fwdLine },
  remindDue: { get: () => remindDue },
  fitKeyboard: { get: () => fitKeyboard },
  showChannel: { get: () => showChannel },
  roomEmoji: { get: () => roomEmoji },
  typingSent: { get: () => typingSent, set: (v) => (typingSent = v) },
  channelItems: { get: () => channelItems },
  viewImage: { get: () => viewImage },
  songChats: { get: () => songChats },
  toastAt: { get: () => toastAt },
  noteChat: { get: () => noteChat },
  roomMuteKey: { get: () => roomMuteKey },
  startReply: { get: () => startReply },
  openSongChat: { get: () => openSongChat },
  firstLive: { get: () => firstLive },
  songChatAt: { get: () => songChatAt, set: (v) => (songChatAt = v) },
  atBottom: { get: () => atBottom },
  pingAt: { get: () => pingAt, set: (v) => (pingAt = v) },
  levelOf: { get: () => levelOf },
  setLevel: { get: () => setLevel },
  raise: { get: () => raise },
  isMuted: { get: () => isMuted },
  paintSwitches: { get: () => paintSwitches },
  openChannel: { get: () => openChannel }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  sendFailed,
  chatNotice,
  paintBaby,
  renderChannels,
  renderMessages,
  restoreDraft,
  loadUnread,
  gotSongChat,
  breaksBefore,
  gotEcho,
  appendMessage,
  atBottom,
  set$below,
  below,
  set$stuck,
  paintJump,
  sayChat,
  noteChat,
  gotGifs,
  gotPreview,
  gotTyping,
  gotSearch,
  messageUpdate,
  showPins,
  redraw,
  gotSongHistory,
  levelIn,
  BELLS,
  levelOf,
  setLevel,
  chatShown,
  reducedMotion,
  mentionSuggestions,
  emojiSuggestions,
  sendPoll,
  emojiNode,
  openEmoji,
  myName,
  cancelReply,
  raise,
  away,
  paintUnread,
  channelStart,
  timeOf,
  fwdLine,
  formatText,
  viewImage,
  roomMuteKey,
  toast,
  paintSwitches,
  unread,
  isMuted,
  paintSongChat,
  resetSongChat,
  songChatEscape,
  forgetSongChat,
  songOpened,
  songChatOld,
  songChannel,
  markRead,
  markRoomRead,
  gotRead,
  paintNotify,
  roomNotifyItems,
  channelItems
};
