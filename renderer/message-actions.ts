// What you do to a message: its tools bar and right-click menu (react, reply, forward, copy, pin, save, edit, delete),
// a long press on touch screens, a focused message's keys, pins, Saved and its reminders; and the room's
// changes to a message (messageUpdate, redraw). A page module (load-time code uses only earlier files).
import './chat-send.js';
import { appendMessage, flashAt, fromMe, isMine, myName, openChannel, renderChannels } from './chat.js';
import { emojiNode } from './chat-format.js';
import { openEmoji } from './chat-send.js';
import { boxOf, isSongChat, songChatOpen, songOf } from './song-chat.js';
import { markUnread, paintUnread, recount, seen, toast, unread } from './unread.js';
import { amAdmin, ask, notice } from './admin.js';
import { $, el, iconOf, send, setIcon, state, storedJson, urlFor } from './app.js';
import { richBox } from './composer.js';
import { FILE_TAG, sharedFiles } from './files.js';
import { jam } from './jam.js';
import { copyText, openMenu } from './menu.js';
import { dms, openDm, phoneLayout, whoIs } from './people.js';
import type { Msg } from './chat.js';
// ---------- messages: reactions, replies, edits, pins ----------
// Each message has an id from its server (older stored ones have none and get no controls). Changes come back to
// everyone as {t:'update', msg}: the message as it is now (or deleted), redrawn in place. Hover a message for its tools;
// touch screens have a ⋯ button instead.
type MsgLi = HTMLElement & { menu?: () => any[] }; // a drawn message: its menu's items (menu.js), for the right-click and its keys
type Reply = { id: number; name: string; text: string; channel: string };
const REACTIONS = rules.REACTIONS;
// a message's bar: your 3 most-used reactions (counted on this device, reactUse), else 👍 ❤️ 😂
const topReactions = () => {
  const n = storedJson('reactUse', {}),
    here = (x: string) => !x.startsWith(':') || !!state.emoji?.some((e: { name: string }) => `:${e.name}:` === x); // a room emoji only in its room
  return [
    ...new Set([
      ...Object.keys(n)
        .filter(here)
        .sort((a, b) => n[b] - n[a]),
      ...REACTIONS
    ])
  ].slice(0, 3);
};
function countReaction(emoji: string) {
  const n = storedJson('reactUse', {});
  localStorage.reactUse = JSON.stringify({ ...n, [emoji]: (n[emoji] ?? 0) + 1 });
}
let replyTo: Reply | null = null; // { id, name, text, channel }
let popped = ''; // `${id} ${emoji}`: the reaction you just clicked, which pops as its message comes back (never someone else's)

function messageTools(li: MsgLi, m: Msg) {
  if (!m.id) return;
  li.dataset.id = String(m.id);
  const change = (t: string, extra?: object) => send({ t, channel: m.channel, id: m.id, ...extra });
  const react = (emoji: string) => {
    if (!m.reactions?.[emoji]?.includes(myName())) countReaction(emoji);
    popped = `${m.id} ${emoji}`;
    change('react', { emoji });
  };
  const pop = popped.startsWith(`${m.id} `) ? popped : ''; // this redraw is your click's echo
  if (pop) popped = '';
  // an emoji's text, or a Lucide icon (its label is the tooltip and what screen readers say)
  const tool = (label: string, text: string, onclick: (e: MouseEvent) => void, icon?: string) => {
    const b = el('button', { type: 'button', textContent: text, title: label, onclick });
    b.setAttribute('aria-label', label);
    return icon ? setIcon(b, icon, label) : b;
  };
  const time = li.querySelector('time')!; // appendMessage drew it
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
  const reacted = Object.entries<string[]>(m.reactions ?? {});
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
  const keyed = (b: HTMLElement, key: string) => {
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
            const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
            openMenu(more, li.menu!(), { x: r.left, y: r.bottom + 4 }, e.detail === 0); // focus comes back to the ⋯ that stays (the bar hides); a key's opens on its first item
          },
          'ellipsis'
        ),
        { ariaHasPopup: 'menu' }
      )
    );
  // not on touch: a tap also fires pointerenter, and rebuilding the tools swapped the button under the finger (two taps to Reply)
  // (built once on a touch, though: a touch laptop shows them on :hover)
  li.addEventListener('pointerenter', (e: PointerEvent) => (e.pointerType !== 'touch' || !tools.childElementCount) && fill());
  li.addEventListener('focusin', (e: FocusEvent) => tools.contains(e.target as Node) || fill());
  // phones (#648): a bottom sheet, the quick reactions on top, then a row per action with its name (Discord's and Slack's apps)
  const sheet = () => {
    const pickThen = (act: () => void) => () => {
      openSheet(more)?.hidePopover();
      more.focus();
      act();
    };
    const reacts = el(
      'div',
      { className: 'msg-reacts', role: 'group', ariaLabel: 'React' },
      ...REACTIONS.map((emoji: string) => {
        const b = tool(
          `React ${emoji}`,
          '',
          pickThen(() => react(emoji))
        );
        b.append(emojiNode(emoji));
        return b;
      }),
      tool('Add reaction', '', pickThen(pick), 'smile-plus')
    );
    reacts.querySelectorAll('button').forEach((b: HTMLElement) => (b.role = 'menuitem'));
    const rank = (x: any) => (SHEET_ORDER.includes(x.icon) ? SHEET_ORDER.indexOf(x.icon) : SHEET_ORDER.length); // the rest (the line, Delete) last, as they were
    return [
      reacts,
      ...li.menu!()
        .filter((x) => x.icon !== 'smile-plus')
        .sort((a, b) => rank(a) - rank(b))
        .map((x) => (x === '-' ? x : { ...x, key: undefined })) // no R, E, Del hints: a phone's keyboard has no use for them
    ];
  };
  // touch screens show it; elsewhere it's there for the keyboard (seen when focused)
  const more = tool(
    'Message actions',
    '',
    (e) => {
      if (phoneLayout.matches) {
        openMenu(more, sheet(), null, e.detail === 0);
        return sheetTouch(openSheet(more));
      }
      fill();
      li.classList.toggle('tools-open');
    },
    'ellipsis'
  );
  more.className = 'tools-toggle';
  tools.addEventListener('click', () => li.classList.remove('tools-open')); // a tool was picked: the bar goes
  li.append(more, tools);
}

const SHEET_ORDER = ['reply', 'copy', 'link', 'mail', 'pin', 'pin-off', 'forward', 'bookmark', 'bookmark-x', 'message-circle', 'pencil']; // #648's order, by icon
// the open menu (openMenu keeps one, in the anchor's dialog; a song's own pops are .jam-menu too, without the role)
type Sheet = HTMLElement & { anchor?: HTMLElement; wired?: boolean; pressed?: boolean };
const openSheet = (anchor: Element) => anchor.closest('dialog, body')!.querySelector<HTMLElement>('.jam-menu[role="menu"]:popover-open') as Sheet | null;
// The message sheet (#648) opens under the finger of a long press: lifting it (Android's tap after a long press) must not
// pick what is under it, so a pointer's click counts only if it went down on the sheet. A swipe down closes it.
function sheetTouch(m: Sheet | null) {
  if (!m) return;
  m.pressed = false;
  if (m.wired) return;
  m.wired = true; // once: openMenu reuses the one menu
  const mine = () => !!m.querySelector(':scope > .msg-reacts');
  m.addEventListener('pointerdown', () => (m.pressed = true), true);
  m.addEventListener(
    'click',
    (e) => {
      if (!mine() || m.pressed || e.detail === 0) return; // a key's click is the keyboard's
      e.preventDefault();
      e.stopPropagation();
    },
    true
  );
  let y = 0;
  m.addEventListener('touchstart', (e) => (y = e.touches[0].clientY), { passive: true });
  m.addEventListener('touchend', (e) => {
    if (!mine() || m.scrollTop > 0 || e.changedTouches[0].clientY - y < 60) return;
    m.hidePopover();
    m.anchor?.focus();
  });
}

// Touch screens: a long press on a message opens its tools, like Discord's app (its ⋯ shows only while they're open, or
// focused from a keyboard). One listener for the list; the timer runs only while a finger is down. 350 ms: Android starts
// its text selection at ~400 ms and may cancel the touch; its touch contextmenu (a long press) opens them too.
let pressTimer = 0;
const pressed = (e: Event) => !(e.target as Element).closest('button, a, canvas, textarea, .spoiler') && (e.target as Element).closest('li[data-id]');
const openTools = (li: Element) => li.classList.contains('tools-open') || li.querySelector(':scope > .tools-toggle')?.click();
function longPress(list: HTMLElement) {
  // the channel's list, and a song chat's
  list.addEventListener('pointerdown', (e) => {
    clearTimeout(pressTimer);
    const li = e.pointerType === 'touch' && pressed(e);
    if (li) pressTimer = setTimeout(() => openTools(li), 350);
  });
  list.addEventListener('contextmenu', (e) => {
    const li = (e as PointerEvent).pointerType === 'touch' && pressed(e); // a right-click keeps the browser's menu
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
function messageKeys(e: KeyboardEvent) {
  const target = e.target as Element;
  if (e.ctrlKey || e.metaKey || e.altKey || target.closest('textarea, input')) return;
  const key = ({ r: 'R', e: 'E', '+': '+', Delete: 'Del', Backspace: 'Del' } as Record<string, string>)[e.key.length === 1 ? e.key.toLowerCase() : e.key];
  const it =
    key &&
    target
      .closest<MsgLi>('li[data-id]')
      ?.menu?.()
      .find((x) => x.key === key);
  if (!it) return;
  e.preventDefault();
  e.stopPropagation(); // the song chat is in the song's dialog: its Delete is for the selected takes
  it.act();
}
$('messages').addEventListener('keydown', messageKeys);
// Alt + click on a message marks the channel unread from it (the tool below does it on touch screens)
$('messages').addEventListener('click', (e: MouseEvent) => {
  const target = e.target as Element;
  const li = e.altKey && !state.dm && !target.closest('button, a') && target.closest('li[data-id]');
  const m = li && state.history[state.channel]?.find((x) => x.id === Number(li.dataset.id));
  if (m) {
    e.preventDefault();
    markUnread(m);
  }
});

const askDelete = (then: () => void) => ask('Delete this message?', 'Delete', then);

function messageUpdate(m: Msg) {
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
function redraw(m: Msg) {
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
  li!.querySelectorAll('img').forEach((img: HTMLImageElement) => {
    img.onload = null;
  }); // its size is known: no jump to the bottom
  old.replaceWith(li!);
  box.scrollTop = top;
}

function startReply(m: Msg) {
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

// Inline: Enter saves, Shift+Enter is a new line, Esc cancels. The server's update redraws the message.
function startEdit(li: Element, m: Msg) {
  li.classList.remove('tools-open');
  if (li.querySelector('.edit-box')) return;
  const text = li.querySelector(':scope > p');
  const box = el('textarea', { className: 'edit-box', value: m.text, rows: Math.min(8, m.text.split('\n').length) });
  box.setAttribute('aria-label', 'Edit message');
  if (text) {
    text.hidden = true;
    text.after(box);
  } else li.querySelector('time')!.after(box);
  const rich = richBox(box, false); // the bar over it: before its keys, so Enter in a list is the next item
  const done = () => {
    rich.remove();
    if (text) text.hidden = false;
    const now = state.history[m.channel]?.find((x: Msg) => x.id === m.id);
    if (now && now !== m) redraw(now); // changed (e.g. a reaction) while we typed
  };
  box.onkeydown = (e: KeyboardEvent) => {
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

$('pins-btn').onclick = () => {
  $('pins-title').textContent = `Pinned in #${state.channel}`;
  $('pins-list').replaceChildren(el('li', { className: 'hint', textContent: 'Loading…' }));
  $('pins-dialog').showModal();
  send({ t: 'pins', channel: state.channel });
};
function showPins(msg: { channel: string; msgs: Msg[] }) {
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

// ---------- forward and save for later
// "Forwarded from Sam in #song-3": the original's author, place and time (the server wrote fwd; text only)
function fwdLine(f: { channel: string; ts: number; name: string }) {
  const where = isSongChat(f.channel) ? (songOf(f.channel)?.name ?? 'a song') : `#${f.channel}`;
  const line = el('div', { className: 'fwd', title: new Date(f.ts).toLocaleString() }, iconOf('forward'), 'Forwarded from ', el('strong', { textContent: String(f.name) }), ` in ${where}`);
  return line;
}
// Forward: the channels, songs and open conversations in a small list; the server copies the message (a riff by reference)
function forwardPick(m: Msg) {
  const src = { channel: m.channel, id: m.id };
  const to = (label: string, msg: object) => {
    const b = el('button', { type: 'button', className: 'pin-item', textContent: label });
    b.onclick = () => {
      $('forward-dialog').close();
      send({ ...msg, src });
    }; // the server's echo says it went (noteChat, gotDm)
    return el('li', {}, b);
  };
  $('forward-list').replaceChildren(
    ...state.channels.map((c) => to(`#${c}`, { t: 'forward', channel: c })),
    ...jam.list.map((s: { id: string; name: string }) => to(`♫ ${s.name}`, { t: 'forward', channel: `jam:${s.id}` })),
    ...[...dms].filter(([, c]) => !c.left).map(([id, c]) => to(`@${c.name}`, { t: 'dm', to: id }))
  );
  $('forward-dialog').showModal();
}
// Saved: a personal list in localStorage.saved (it follows an account: sync.js), refs plus a short snippet, no message text kept
const SAVED_MAX = 50; // keep in step with the sync's size cap (65536 characters: 50 rows are ~10 KB)
type Saved = { room: string; channel: string; id: number; ts: number; name: string; snippet: string; remindAt?: number; done?: 1 };
function laterList(): Saved[] {
  // read the way a synced value must be: junk dropped, fields clamped
  try {
    const l = JSON.parse(localStorage.saved ?? '[]');
    return (Array.isArray(l) ? l : [])
      .filter((s: any) => s && typeof s.room === 'string' && typeof s.channel === 'string' && Number.isInteger(s.id))
      .slice(0, SAVED_MAX)
      .map((s: any) => ({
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
const setLater = (l: Saved[]) => {
  localStorage.saved = JSON.stringify(l);
};
const sameRef = (a: Pick<Saved, 'room' | 'channel' | 'id'>) => (b: Saved) => a.room === b.room && a.channel === b.channel && a.id === b.id; // a row is found by what it refers to, never by position: a sync may reorder the list
const sameMsg = (m: Msg) => sameRef({ room: urlFor(state.address!), channel: m.channel, id: m.id });
const isLater = (m: Msg) => laterList().some(sameMsg(m));
function toggleLater(m: Msg) {
  const l = laterList();
  if (l.some(sameMsg(m))) return setLater(l.filter((s) => !sameMsg(m)(s)));
  if (l.length >= SAVED_MAX) return notice(`Saved holds ${SAVED_MAX} messages. Remove one first.`);
  setLater([{ room: urlFor(state.address!), channel: m.channel, id: m.id, ts: m.ts, name: m.name, snippet: m.text.replace(FILE_TAG, '').trim().slice(0, 80) }, ...l]);
  notice('Saved for later. Find it under the bookmark.');
}
const REMIND = [
  ['', 'No reminder'],
  ['60', 'In 1 hour'],
  ['180', 'In 3 hours'],
  ['tomorrow', 'Tomorrow morning']
];
function remindAtOf(v: string) {
  if (v !== 'tomorrow') return Date.now() + Number(v) * 60000;
  const d = new Date();
  d.setDate(d.getDate() + 1);
  return d.setHours(9, 0, 0, 0);
}
function showLater() {
  const l = laterList();
  $('saved-list').replaceChildren(
    ...l.map((s) => {
      const here = s.room === urlFor(state.address!);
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
  const due = l.filter((s) => (s.remindAt ?? Infinity) <= now && !s.done);
  if (!due.length) return;
  setLater(l.map((s) => (due.includes(s) ? { ...s, done: 1 } : s)));
  for (const s of due) notice(`Reminder: ${s.name}: ${s.snippet}`); // in the app too: a notification may not show (no permission, Android)
  for (const s of due) toast(`Reminder: ${s.name}`, s.snippet, `saved-${s.channel}-${s.id}`, () => s.room === urlFor(state.address!) && openChannel(s.channel, s.ts), false, true);
  if ($('saved-dialog').open) showLater();
}
setInterval(remindDue, 30000);
setTimeout(remindDue, 5000);
export { cancelReply, fwdLine, longPress, messageKeys, messageTools, messageUpdate, popped, pressed, redraw, remindDue, replyTo, showPins, startEdit, startReply, takeReply };
