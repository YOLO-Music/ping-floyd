// The message box: sending (shown at once, pending until the room's copy comes), drafts per channel, typing, ↑ to
// recall your earlier messages, @ and : suggestions, the emoji picker. A page module (load-time code uses only earlier files).
import './chat-media.js';
import { appendMessage, isMine, myName, renderChannels } from './chat.js';
import { cancelReply, replyTo, startEdit, takeReply } from './message-actions.js';
import { isSongChat } from './song-chat.js';
import { hideSuggest, notice, runCommand, showSuggest } from './admin.js';
import { $, el, nameOf, online, roomId, send, state } from './app.js';
import { richBox } from './composer.js';
import { FILE_TAG } from './files.js';
import { jamStatus } from './jam.js';
import { appendDm, phoneLayout } from './people.js';
import { workletUrl } from './rtc.js';
import type { Msg } from './chat.js';
declare const EMOJI: [string, string][]; // emoji.js (a classic script, loaded on first use): [group, 'e name|e name|…']
type Emoji = { e: string; name: string; group: string; code: string; pic?: string };
$('chat-form').onsubmit = (e: SubmitEvent) => {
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
const pending = new Map<string, { li: HTMLElement; msg: Out; timer: ReturnType<typeof setTimeout>; failed?: boolean }>(); // nonce -> { li, msg, timer }
type Out = { t: 'chat' | 'dm'; text: string; [k: string]: any }; // a message as we send it
function sendChat(msg: Out) {
  const nonce = crypto.randomUUID();
  const m: any = { ...msg, from: state.me, name: myName(), ts: Date.now() }; // a Msg with no id yet (a DM's has `to`, no channel)
  $('messages').querySelector('.arrive')?.classList.remove('arrive');
  const li = msg.t === 'dm' ? appendDm(m) : appendMessage(m); // no id yet: no message tools (messageTools)
  li.classList.add('pending', 'arrive');
  pending.set(nonce, { li, msg, timer: setTimeout(() => sendFailed(nonce), 10000) });
  send({ ...msg, nonce });
}
// The room's copy came (even after it was marked failed: a slow network): the pending one goes, this one is drawn
// in its place. True when it was ours.
function gotEcho(nonce: string) {
  const p = pending.get(nonce);
  if (!p) return false;
  clearTimeout(p.timer);
  pending.delete(nonce);
  p.li.remove();
  return true;
}
function sendFailed(nonce: string) {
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
let lastSent: { text: string; at: number; channel?: string } | null = null,
  draftFor: string | null = null, // draftFor: the channel whose draft the box shows
  recall: { list: Msg[]; i: number; before: string } | null = null; // while the box shows a recalled message (↑): { list (newest first), i, before }
type Draft = { t: string; at: number };
const draftsKey = () => `drafts:${roomId(state.address!)}`;
function draftsRead(): Record<string, Draft> {
  // the live ones, newest first
  let d: any; // what's stored: checked here
  try {
    d = JSON.parse(localStorage[draftsKey()]);
  } catch {}
  const live = Object.entries<any>(d && typeof d === 'object' ? d : {}).filter(([, v]) => typeof v?.t === 'string' && v.t && v.at > Date.now() - DRAFT_AGE);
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
  if (c && draftFor === null && Date.now() - d!.at < 36e5 && !$('chat-input').value && state.channels.includes(c)) state.channel = c; // only at load: a reconnect's welcome mustn't move you
}
function chatNotice(text: string) {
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

// Typing: a note to the room at most every 3 s while typing; others show it for 5 s or until that person's message.
const typing = new Map<number, { channel: string; until: number }>(); // member id -> { channel, until }
let typingSent = 0;
const typingSaid = new Map<number, number>(); // member id -> when "is typing" was last said: once as they start, then not for 30 s (a busy channel)
function gotTyping(msg: { id: number; channel: string }) {
  if (!((typing.get(msg.id)?.until ?? 0) > Date.now()) && msg.channel === state.channel && !state.dm && !((typingSaid.get(msg.id) ?? 0) > Date.now() - 30000)) {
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
const fitInput = (t: HTMLTextAreaElement = $('chat-input')) => {
  t.style.height = 'auto';
  if (t.scrollHeight) t.style.height = `${t.scrollHeight}px`;
}; // 0 while hidden (sent from another tab)
// phones and tablets: the keyboard takes half the screen, so the voice bar and tabs make way while typing (like Discord)
// iPhone Safari doesn't shrink the page for the keyboard (Android does: interactive-widget in index.html), only the visual
// viewport, so it panned the whole page and the top bar slid away: while typing, the app is the visible height (#633)
const coarse = matchMedia('(pointer: coarse)'); // a tablet
const fitKeyboard = () => {
  const vv = window.visualViewport,
    on = document.body.classList.contains('typing-open');
  $('app').style.height = on && vv ? `${vv.height}px` : '';
  if (on) scrollTo(0, 0);
};
window.visualViewport?.addEventListener('resize', fitKeyboard);
$('chat-input').addEventListener('focus', () => {
  document.body.classList.toggle('typing-open', phoneLayout.matches || coarse.matches); // a tablet's keyboard too (#785)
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
const enterSends = (input: HTMLTextAreaElement, form: HTMLFormElement) =>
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

$('chat-input').addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.key === 'Escape' && replyTo && $('suggest').hidden) {
    e.preventDefault(); // only the reply goes, not the unread too
    cancelReply();
  }
});

// ↑ in the message box brings back your earlier messages here, like a shell (#533): ↑ older, ↓ newer, ↓ past the newest or Esc puts back what
// was in the box. Enter sends it as a new message; → on it unchanged (caret at the end) edits that message instead. Typing keeps it as typed.
// Only from an empty box, or with the caret at its start (a draft isn't lost to one stray ↑), and on the first/last line. Not in DMs (no editing there).
function endRecall(restore: boolean) {
  $('messages').querySelector('li.recalled')?.classList.remove('recalled');
  if (restore && recall) {
    $('chat-input').value = recall.before; // not saved: the draft in storage never changed
    fitInput();
  }
  recall = null;
}
function recallShow(i: number) {
  const input = $('chat-input'),
    m = recall!.list[i];
  $('messages').querySelector('li.recalled')?.classList.remove('recalled');
  recall!.i = i;
  input.value = m.text;
  input.setSelectionRange(m.text.length, m.text.length);
  fitInput();
  const li = $('messages').querySelector(`li[data-id="${m.id}"]`);
  li?.classList.add('recalled');
  li?.scrollIntoView({ block: 'nearest' });
  $('chat-said').textContent = `Recalled message ${i + 1} of ${recall!.list.length}, press Right to edit`;
}
$('chat-input').addEventListener('input', () => endRecall(false));
$('chat-input').addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.altKey || e.shiftKey || e.ctrlKey || e.metaKey || e.isComposing || e.defaultPrevented || state.dm || !$('suggest').hidden) return;
  const box = e.target as HTMLTextAreaElement,
    { value: v, selectionStart: at, selectionEnd: end } = box;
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
      list: (state.history[state.channel] ?? []).filter((x: Msg) => isMine(x) && !x.deleted && !x.poll && !x.fwd && typeof x.text === 'string' && !FILE_TAG.test(x.text)).reverse(),
      i: -1,
      before: v
    };
    if (recall.i + 1 < recall.list.length) recallShow(recall.i + 1);
    else if (recall.i < 0) return void (recall = null); // nothing of yours here
    e.preventDefault();
  }
});

// in the suggestion list: @ then the start of a name (called by suggestions())
function mentionSuggestions(text: string) {
  const typed = /(?:^|\s)@([^\s@]*)$/.exec(text)?.[1];
  if (typed === undefined) return null;
  return ['everyone', ...state.members.filter((m) => m.id !== state.me).map((m) => m.name)]
    .filter((n) => n.toLowerCase().startsWith(typed.toLowerCase()))
    .map((n) => ({ text: `${text.slice(0, text.length - typed.length)}${n} `, label: `@${n}`, help: n === 'everyone' ? 'Notify everyone here' : '' }));
}

// ---------- emoji: the picker (the message box's smiley, a message's Add reaction) and : suggestions ----------
// The list (renderer/emoji.js, ~40 KB: Unicode's emoji and CLDR names) loads the first time either is used.
// code: the name as typed after a colon ("face with tears of joy" -> face_with_tears_of_joy)
let emojiList: Emoji[] | null = null,
  emojiLoading: Promise<Emoji[]> | null = null;
const loadEmoji = () =>
  (emojiLoading ??= new Promise<void>((ok, fail) =>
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
const roomEmoji = (): Emoji[] => (state.emoji ?? []).map((x: { name: string; pic: string }) => ({ e: `:${x.name}:`, name: x.name, group: 'This room', code: x.name, pic: x.pic }));

// names starting with q first, then names with a word starting with it (":joy" finds face_with_tears_of_joy); the room's first
const emojiFind = (q: string) => {
  const all = [...roomEmoji(), ...(emojiList ?? [])];
  return [...all.filter((x) => x.code.startsWith(q)), ...all.filter((x) => !x.code.startsWith(q) && x.code.includes(`_${q}`))];
};
// in the suggestion list: a colon and 2+ letters of a name, like Discord (called by suggestions())
function emojiSuggestions(text: string) {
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
const pickButton = (x: Emoji) => {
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
const withGroups = (list: Emoji[]) => list.flatMap((x, i) => [...(x.group === list[i - 1]?.group ? [] : [el('h3', { className: 'emoji-group', textContent: x.group })]), pickButton(x)]);
let emojiPicked: ((emoji: string) => void) | null = null; // what a pick does: put it in the message box, or react with it
function openEmoji(then: (emoji: string) => void) {
  emojiPicked = then;
  // like ask(): in the window whose click asked (a song's own window, for its chat's Add reaction); dock() brings it back
  const d = $('emoji-dialog'),
    here = (window.event?.target as Node | undefined)?.ownerDocument ?? document;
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
      $('emoji-all').replaceChildren(...withGroups(emojiList!)); // built once (~1,900 buttons); a search only hides the others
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
$('emoji-search').onkeydown = (e: KeyboardEvent) => {
  // Enter: the one named that, else the first whose name starts with it ("fire": 🔥, not ❤️‍🔥), else the first shown
  if (e.key !== 'Enter') return;
  e.preventDefault();
  const shown: HTMLElement[] = [...$('emoji-grid').querySelectorAll('.emoji-pick:not([hidden])')];
  const q = emojiQuery();
  (shown.find((b) => b.dataset.code === q) ?? shown.find((b) => b.dataset.code!.startsWith(q)) ?? shown[0])?.click();
};
$('emoji-btn').onclick = () => {
  const t = $('chat-input'),
    at = [t.selectionStart, t.selectionEnd]; // the modal dialog loses the box's caret
  openEmoji((emoji: string) => {
    t.setRangeText(emoji, ...at, 'end');
    t.focus();
    t.dispatchEvent(new Event('input')); // the draft, the box's height
  });
};
function set$lastSent(v: typeof lastSent) {
  return (lastSent = v);
}
// the e2e's (scripts/e2e-lib.js)
function set$typingSent(v: number) {
  return (typingSent = v);
}
export {
  chatNotice,
  draftsRead,
  emojiSuggestions,
  enterSends,
  fitInput,
  fitKeyboard,
  gotEcho,
  gotTyping,
  mentionSuggestions,
  openEmoji,
  paintTyping,
  pending,
  recall,
  restoreDraft,
  roomEmoji,
  sendFailed,
  showDraft,
  typing,
  typingSent,
  set$lastSent,
  set$typingSent
};
