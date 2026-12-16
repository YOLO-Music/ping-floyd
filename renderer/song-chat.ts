// A jam song's own chat (`jam:<song id>`): its panel in the song, its history and live messages. A page module
// (load-time code uses only earlier files).
import './message-actions.js';
import { appendMessage, atBottom, breaksBefore, drawHistory, flashAt, sayChat } from './chat.js';
import { enterSends, fitInput, set$lastSent } from './chat-send.js';
import { cancelReply, longPress, messageKeys, replyTo, takeReply } from './message-actions.js';
import { levels, levelsKey, newest, paintNotify, paintUnread, recount, saveSeen, seen, seenKey, unread } from './unread.js';
import { $, online, send, state } from './app.js';
import { richBox } from './composer.js';
import { jam, jamStatus, jview } from './jam.js';
import { phoneLayout } from './people.js';
import type { Msg } from './chat.js';
// ---------- song chat: each jam song has its own chat, `jam:<song id>` (rules.js chatChannels): ordinary messages, never
// in state.channels. The room sends its history when the song is opened ({t:'jamChat'}, before the song), live messages
// like any channel's. It shows in the song's side panel (#jam-chat, docked or in the song's own window: $ looks there), drawn
// by appendMessage like the channel's; its unread count is on the song's Chat and a dot in the Jams list (jam.js renderJams).
function isSongChat(c: string | undefined) {
  return typeof c === 'string' && c.startsWith('jam:');
}
function songOf(c: string): { id: string; name: string } | undefined {
  return isSongChat(c) ? jam.list.find((s: { id: string }) => s.id === c.slice(4)) : undefined;
}
function chatName(c: string) {
  return isSongChat(c) ? `“${songOf(c)?.name ?? 'a song'}”` : `#${c}`;
}
function boxOf(c: string): HTMLElement {
  return isSongChat(c) ? $('jam-chat-list') : $('messages');
}
const songChannel = () => jam.openId && `jam:${jam.openId}`;
function songChatOpen(c: string) {
  return !!c && c === songChannel() && !$('jam-chat').hidden;
}
const songChatInView = (c: string) => songChatOpen(c) && $('jam-dialog').open && !jview().document.hidden && jview().document.hasFocus(); // the song's own window when popped out
const songChats = new Set<string>(); // song chats whose history came: a room server without song chat sends none
let songChatOld = false; // the open song's server has no song chat (said once, in the panel)
let songChatAt = 0; // a message to show once its history is in (a notification or search result)
let songStuck = true; // the song chat's list is at its bottom (the main list's stuck)
$('jam-chat-list').addEventListener(
  'scroll',
  (e: Event) => {
    songStuck = atBottom(e.currentTarget as HTMLElement);
  },
  { passive: true }
);
const firstLive = new Map<string, number>(); // song chat -> the ts of its first message that came live this session (gotSongChat)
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
const songRationed = new Set<string>(); // song chats whose last open came without history: the room rationed that read (LIMITS.open)
function gotSongHistory({ channel: c, msgs, rationed, mine }: { channel: string; msgs?: Msg[]; rationed?: boolean; mine?: any[] }) {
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
    seen[c] = firstLive.has(c) ? firstLive.get(c)! - 1 : (msgs.at(-1)?.ts ?? 0);
    localStorage[seenKey()] = JSON.stringify(seen);
  }
  recount(c);
  paintUnread();
  if (c !== songChannel()) return;
  songChatOld = false;
  if (songChatOpen(c)) renderSongChat();
  songChatAt = 0;
}
function gotSongChat(m: Msg) {
  // a live message (app.js), drawn if its chat is open
  if (isSongChat(m.channel) && !firstLive.has(m.channel)) firstLive.set(m.channel, m.ts);
  if (!songChatOpen(m.channel)) return;
  const box = $('jam-chat-list');
  box.append(...breaksBefore(m, state.history[m.channel].at(-2), false));
  box.querySelector('.arrive')?.classList.remove('arrive');
  appendMessage(m, box).classList.add('arrive');
  sayChat(m, $('jam-chat-said'));
}
function songOpened(id: string) {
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
function forgetSongChat(id: string) {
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
$('jam-chat-form').onsubmit = (e: SubmitEvent) => {
  e.preventDefault();
  const input = $('jam-chat-input'),
    text = input.value,
    c = songChannel();
  if (!text.trim() || !c || songChatOld) return;
  if (!online()) return jamStatus("Reconnecting to the room… Your message stays in the box: send it once it's back.");
  send({ t: 'chat', channel: c, text, ...takeReply(c) });
  set$lastSent({ text, at: Date.now(), channel: c }); // a Slow down puts it back (chatNotice)
  input.value = '';
  fitInput(input);
};
richBox($('jam-chat-input'));
enterSends($('jam-chat-input'), $('jam-chat-form'));
$('jam-chat-input').addEventListener('input', () => fitInput($('jam-chat-input')));
longPress($('jam-chat-list'));
$('jam-chat-list').addEventListener('keydown', messageKeys);
function set$songChatAt(v: number) {
  return (songChatAt = v);
}
export {
  boxOf,
  chatName,
  firstLive,
  forgetSongChat,
  gotSongChat,
  gotSongHistory,
  isSongChat,
  openSongChat,
  paintSongChat,
  resetSongChat,
  songChannel,
  songChatAt,
  songChatEscape,
  songChatInView,
  songChatOld,
  songChatOpen,
  songChatShown,
  songChats,
  songOf,
  songOpened,
  songStuck,
  set$songChatAt
};
