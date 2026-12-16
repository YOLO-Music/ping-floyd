// Direct messages: the conversations, their list, one shown in the main column. A page module, loaded after profiles.ts
// (split from people.js, S6; load-time code uses only earlier files).
import './profiles.js';
import { el, state, $, setIcon, nameOf, showTab } from './app.js';
import { notice } from './admin.js';
import {
  cancelReply,
  renderMessages,
  renderChannels,
  sayChat,
  raise,
  away,
  paintUnread,
  channelStart,
  set$below,
  set$stuck,
  atBottom,
  paintJump,
  timeOf,
  fwdLine,
  formatText,
  viewImage
} from './chat.js';
import { setView } from './voice.js';
import { paintAvatar, byline } from './profiles.js';
import { phoneLayout, personId } from './people.js';
import { presenceOf, shownLine } from './status.js';

// a conversation: their name (as they last sent it), its messages (as the room passed them on), how many unread, gone
type Dm = { name: string; msgs: any[]; unread: number | false; left: boolean };

// ---------- direct messages: live only (the owner's choice). The room passes them on and stores nothing; each app keeps
// them in memory per friend's member id, so they're gone when either side leaves or reloads (ids change every join).
// Shown in the main column like a channel (state.dm = their id; null for channels), as plain text.
const dms = new Map<number, Dm>(); // member id -> { name, msgs, unread, left }
const dmOf = (id: number) => {
  if (!dms.has(id)) dms.set(id, { name: nameOf(id), msgs: [], unread: false, left: false });
  return dms.get(id)!;
};
// on screen now: the open conversation, in the chat view (computers) or on the Chat tab (phones)
const dmVisible = (id: number | null) =>
  state.dm === id && document.visibilityState === 'visible' && (phoneLayout.matches ? document.body.dataset.tab === 'chat' : document.body.dataset.view !== 'call');
document.addEventListener('visibilitychange', () => state.dm && renderDms()); // back from the tray: the open DM counts as read
function openDm(id: number) {
  dmOf(id);
  state.dm = id;
  cancelReply(); // a reply is to a channel message
  if (phoneLayout.matches) showTab('chat');
  setView('chat'); // also draws the list (renderChannels)
  renderMessages();
  $('chat-input').focus();
}
function closeDm(id: number) {
  dms.delete(id);
  if (state.dm !== id) return renderDms();
  state.dm = null;
  renderChannels();
  renderMessages();
}
function gotDm(m: any) {
  const peer = m.from === state.me ? m.to : m.from;
  const c = dmOf(peer);
  if (m.from === peer) c.name = m.name;
  c.msgs.push(m);
  if (m.fwd && m.from === state.me) notice(`Forwarded to @${c.name}.`);
  if (state.dm === peer) appendDm(m);
  if (m.from === peer) sayChat({ ...m, name: `DM from ${m.name}` }); // #messages isn't a live region: said once, open or not
  if (!dmVisible(peer) && m.from === peer) c.unread = (c.unread || 0) + 1; // how many: the badge's number
  renderDms();
  if (m.from === peer) raise(m, { dm: true, here: dmVisible(peer) && !away(), title: `${m.name} (direct message)`, tag: `dm-${peer}`, open: () => openDm(peer) });
}
// The list (sidebar; the drawer on phones), and the title and message box while one is open.
let shownDm: number | null = null;
function renderDms() {
  if (shownDm !== state.dm && shownDm !== null) $('chat-input').value = ''; // a half-typed DM must not go to a channel or someone else
  shownDm = state.dm;
  const open = dms.get(state.dm!);
  if (open && dmVisible(state.dm)) open.unread = false;
  $('dm-head').hidden = $('dms').hidden = !dms.size;
  $('dms').replaceChildren(
    ...[...dms].map(([id, c]) => {
      const b = el(
        'button',
        { type: 'button', className: c.unread ? 'channel dm unread' : 'channel dm' },
        paintAvatar(el('span', { className: 'avatar mini' }), c.name, state.pics.get(id)),
        el('span', { className: 'dm-name', textContent: c.name }),
        ...(c.unread ? [el('span', { className: 'badge', textContent: c.unread })] : []) // a DM counts like a mention (#744)
      );
      b.setAttribute('aria-label', `Direct messages with ${c.name}${c.unread ? ', new message' : ''}`);
      b.setAttribute('aria-current', id === state.dm && (phoneLayout.matches || document.body.dataset.view !== 'call'));
      b.onclick = () => openDm(id);
      const x = setIcon(el('button', { type: 'button', className: 'btn-ghost dm-x' }), 'x', `Close the conversation with ${c.name}`);
      x.onclick = () => closeDm(id);
      return el('li', { className: 'dm-row' }, b, x);
    })
  );
  paintDmStatus(); // their dots; an open DM's topic line is their custom status
  paintUnread(); // the Chat tab's dot: channels and DMs in one place (each used to clear the other's)
  $('chat-input').disabled = !!open?.left;
  $('gif-btn').hidden = !!open; // no GIF search in a DM; the paperclip sends only a small GIF there (files.js)
  $('file-input').accept = open ? 'image/gif' : '';
  $('notify-btn').hidden = !!open; // a DM always notifies: the bell is a channel's
  if (!open) return;
  $('channel-title').textContent = `@${open.name}`;
  $('babytalk-chip').hidden = true; // DMs stay as typed
  $('chat-input').placeholder = open.left ? `${open.name} left` : `Message @${open.name}`;
  $('channels')
    .querySelectorAll('.channel')
    .forEach((b: Element) => b.setAttribute('aria-current', false));
}
function renderDm() {
  const c = dms.get(state.dm!)!;
  $('messages').replaceChildren(
    channelStart(
      paintAvatar(el('span', { className: 'avatar start-disc' }), c.name, state.pics.get(state.dm!)),
      c.name,
      `This is the beginning of your direct message history with ${c.name}.`,
      "Direct messages aren't saved: they're gone when either of you leaves or reloads."
    )
  );
  c.msgs.forEach(appendDm);
  if (c.left) notice(`${c.name} left.`);
  set$below(0);
  set$stuck(atBottom());
  paintJump();
}
function appendDm(m: any) {
  const box = $('messages');
  const nearBottom = atBottom(box);
  const li = el('li'),
    who = el('strong', { textContent: m.name });
  byline(li, who, m, box.lastElementChild); // their picture; their name in their color and font
  li.append(who, timeOf(m.ts), ...(m.fwd ? [fwdLine(m.fwd)] : []), el('p', {}, formatText(m.text))); // like a channel message: links, formatting; DOM nodes, never innerHTML
  if (m.image) {
    // a GIF sent from the paperclip (files.js): the server passes only a small JPEG or GIF data: URL
    const pic = { src: m.image, w: m.w, h: m.h, link: '', host: '', gif: m.image.startsWith('data:image/gif') };
    const img = el('img', { src: pic.src, alt: pic.gif ? 'GIF' : 'Image', width: pic.w, height: pic.h, onclick: () => viewImage(pic) });
    img.onload = () => nearBottom && (box.scrollTop = box.scrollHeight);
    li.append(el('div', { className: 'pics' }, el('figure', { className: pic.gif ? 'pic gif' : 'pic' }, img)));
  }
  box.append(li);
  if (nearBottom || m.from === state.me) box.scrollTop = box.scrollHeight;
  return li;
}
document.querySelector('.tabs [data-tab="chat"]')!.addEventListener('click', () => renderDms()); // phones: the Chat tab shows the open one, so it's read
$('person-dm').onclick = () => {
  const id = personId!;
  $('person-dialog').close();
  openDm(id);
};

// The DM list's dots, and an open DM's line under its title: their custom status (the roster changed)
function paintDmStatus() {
  const rows = $('dms').children;
  [...dms.keys()].forEach((id, i) => {
    const av = rows[i]?.querySelector('.avatar');
    if (av) av.dataset.presence = presenceOf(state.members.find((m) => m.id === id));
  });
  if (dms.has(state.dm!)) $('channel-topic').textContent = $('channel-topic').title = shownLine(state.members.find((m) => m.id === state.dm)!);
}

export { appendDm, closeDm, dmOf, dms, gotDm, openDm, paintDmStatus, renderDm, renderDms };
