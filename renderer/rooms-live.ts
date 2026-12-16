// Every saved room live in the background (#543). On a computer, each saved room but the one on screen keeps a lite
// socket (#542: about 1 write, no history, no resume), so the rail's pill and mention count, toasts and the message sound
// are live at that room's own levels, and DMs and rings reach you there. It never touches `state` (the room on screen is
// connect.ts's). Phones keep rooms.ts's peek: mobile browsers suspend background tabs, and each return would cost a write
// per room. A room that refuses the lite join (a changed password, a ban, a name taken there) goes back to the peek until a reload.
import { alertOf, muteOn, pingsOf } from './alerts.js';
import { identityFor } from './account.js';
import { roomOwnerKey } from './sync.js';
import { playCue } from './soundboard.js';
import { away, toast } from './chat.js';
import { SERVER, desktop, isRoom, keyFor, roomId, state, urlFor } from './app.js';
import { ownerKey, ownerKeysOld, savedRoom, savedRooms } from './connect.js';
import { parsed, peeked, readIn, renderRail, roomLevels, switchRoom } from './rooms.js';

// every other saved room (connect.ts keeps 10). Measured in Chrome, 9 live vs none (#543's PR): +0.02 to 0.06 MB of heap, a
// few ms of CPU a minute (idle, two shared pings); the server's request budget, not the device, is what a higher cap would spend
const LIVE_MAX = 9;
type Msg = { channel: string; ts: number; from: number; name: string; text?: string; fwd?: unknown };
type Live = {
  ws: WebSocket | null;
  n: number; // reconnect tries since the last welcome
  timer?: ReturnType<typeof setTimeout>;
  id?: number; // ours there
  chans: string[];
  latest: Record<string, number>; // each channel's newest message time, as a peek's
  reads?: Record<string, number>; // signed in: what we read there on any device (#744)
  ments: Record<string, number[]>; // the times of the messages that mention us, per channel
  members?: { id: number; name: string }[];
};
const live = new Map<string, Live>();
const refused = new Set<string>();
let pinger: ReturnType<typeof setInterval> | undefined;
const isLive = (address: string) => live.has(address);

// After each rail render: on a computer and joined, every saved room but this one live; the rest (forgotten, on screen now) closed.
// A hosted room only in the app: an https page can't open ws://.
function liveSync() {
  const here = state.joined && state.address ? roomId(state.address) : null;
  const want =
    here && (desktop || matchMedia('(pointer: fine)').matches)
      ? savedRooms()
          .map((r) => r.address)
          .filter((a) => a !== here && !refused.has(a) && (desktop || isRoom(a)))
          .slice(0, LIVE_MAX)
      : [];
  for (const a of [...live.keys()]) if (!want.includes(a)) drop(a);
  for (const a of want) if (!live.has(a)) open(a, { ws: null, n: 0, chans: [], latest: {}, ments: {} });
  // one timer for every socket, so the radio wakes once, not once a room; a quiet socket isn't dropped as idle
  if (live.size) pinger ??= setInterval(() => live.forEach((l) => l.ws?.readyState === 1 && l.ws.send('ping')), 30e3);
}
function drop(address: string) {
  const l = live.get(address);
  if (!l) return;
  live.delete(address);
  clearTimeout(l.timer);
  const ws = l.ws;
  l.ws = null; // its close doesn't reconnect
  ws?.close();
  if (!live.size) pinger = void clearInterval(pinger);
}
function open(address: string, l: Live) {
  live.set(address, l);
  const u = urlFor(address),
    ws = (l.ws = new WebSocket(u));
  ws.onopen = async () => {
    const [keys, identity] = await Promise.all([Promise.all([ownerKey(), ...ownerKeysOld()].map((k) => roomOwnerKey(k, u, SERVER))), identityFor(u)]);
    if (l.ws !== ws || ws.readyState !== 1) return;
    ws.send(
      JSON.stringify({
        t: 'join',
        v: 2,
        lite: { since: parsed(`seen:${u}`) ?? {} }, // the messages after what this device saw there
        name: localStorage.name ?? '',
        password: savedRoom(address)?.password ?? '',
        key: localStorage[keyFor(address)],
        ownerKey: keys[0], // our own lite socket from before a reload gives way to this one, and to a full join of ours
        ...(keys.length > 1 && { ownerKeysOld: keys.slice(1) }),
        ...(identity && { identity })
      })
    );
  };
  ws.onmessage = (e) => l.ws === ws && e.data !== 'pong' && got(address, l, JSON.parse(e.data));
  ws.onclose = () => {
    if (l.ws !== ws) return; // closed by us, or refused
    l.ws = null;
    l.timer = setTimeout(() => live.get(address) === l && open(address, l), Math.min(60, 2 ** l.n++) * 1000); // 1, 2, 4 … 60 s, as connect.ts
  };
}

// one message into a room's tally: its channel's newest time, and its time if it mentions us (name) and isn't ours (id). true: it does
function tally(l: Pick<Live, 'chans' | 'latest' | 'ments' | 'id'>, m: Msg, name: string) {
  if (!m || !l.chans.includes(m.channel) || !(m.ts > 0)) return false; // a song's chat: not a channel's
  l.latest[m.channel] = Math.max(l.latest[m.channel] ?? 0, m.ts);
  const pinged = m.from !== l.id && pingsOf(m, rules.mentionOf(['everyone', ...(name ? [name] : [])]).test(m.text ?? ''));
  if (pinged) (l.ments[m.channel] ??= []).push(m.ts);
  return pinged;
}
// the mentions per channel after what was read there (rooms.ts readIn), as a peek's summary (#744)
const mentionsAfter = (ments: Record<string, number[]>, read: Record<string, number> | null) =>
  Object.fromEntries(
    Object.entries(ments)
      .map(([c, ts]) => [c, ts.filter((t) => t > (Number(read?.[c]) || 0)).length])
      .filter(([, n]) => n)
  );
function paint(address: string, l: Live) {
  peeked.set(address, { latest: l.latest, reads: l.reads, mentions: mentionsAfter(l.ments, readIn(urlFor(address), l.reads)) });
  renderRail();
}

function got(address: string, l: Live, msg: any) {
  const name = localStorage.name ?? '';
  switch (msg.t) {
    case 'welcome': // its unread since what we saw: counted, but no toasts or sounds for them (as a peek)
      Object.assign(l, { n: 0, id: msg.id, chans: msg.channels ?? [], latest: { ...msg.latest }, ments: {} });
      for (const m of Object.values(msg.history ?? {}).flat() as Msg[]) tally(l, m, name);
      return paint(address, l);
    case 'error': // refused: the peek has it again, until a reload
      refused.add(address);
      drop(address);
      return;
    case 'channels':
      l.chans = msg.channels ?? l.chans;
      return;
    case 'members':
      l.members = msg.members;
      return;
    case 'read':
      l.reads = { ...l.reads, ...rules.newerReads(l.reads, msg.reads) };
      return paint(address, l);
    case 'chat': {
      const pinged = tally(l, msg.msg, name);
      if (l.chans.includes(msg.msg?.channel) && msg.msg.from !== l.id) alert(address, msg.msg, pinged, `${msg.msg.name} in ${address} · #${msg.msg.channel}`);
      return paint(address, l);
    }
    case 'dm':
      return msg.msg?.from !== l.id && alert(address, msg.msg, true, `${msg.msg.name} in ${address} (direct message)`, true);
    case 'ring': {
      const m = l.members?.find((x) => x.id === msg.from);
      return m && alert(address, { ...m, from: m.id, channel: '', ts: Date.now(), text: `Join them in ${address}` }, true, `${m.name} is ringing you`, true);
    }
  }
}
// what a message there does to get your attention (alerts.js alertOf), at that room's levels and mutes; a click goes there
let pingAt = 0;
function alert(address: string, m: Msg, mention: boolean, title: string, dm = false) {
  const u = urlFor(address);
  const a = alertOf({
    level: roomLevels(u)(m.channel),
    dm,
    mention,
    away: away(),
    here: false,
    dnd: localStorage.dnd === '1',
    deafened: state.deafened,
    sound: localStorage.msgSound !== 'off',
    toast: localStorage.notifyToast !== 'off',
    flash: localStorage.notifyFlash !== 'off',
    muted: muteOn(localStorage[`mute:${u}`]) || muteOn(localStorage[`mute:${u}:${m.channel}`])
  });
  if (a.sound && Date.now() - pingAt > 1000) {
    pingAt = Date.now(); // one ping a second at most
    playCue('message');
  }
  if (a.attention) window.pingFloyd?.attention();
  if (a.notify) toast(title, m.text ?? '', `live-${address}-${dm ? 'dm' : m.channel}`, () => switchRoom(address, savedRoom(address)?.password ?? ''), a.sound);
}

export { LIVE_MAX, isLive, live, liveSync, mentionsAfter, tally };
