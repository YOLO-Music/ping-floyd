// The / commands, and inviting someone by who they are (#547; pf-core decides, over JSON): their room gives them access, then
// a room you share tells them. An invite names a room, always one on this page's own server.
import { core, session, send, me, notice, titleOf, account, inbox } from './core.svelte.js';
import { lite, liteSend } from './lite.svelte.js';
import { away, permission, show } from './notify.svelte.js';
import { Slash, slashSuggestions, inviteRooms } from './pkg/pf_wasm.js';

export const inviting = $state({
  cards: [], // invites waiting for an answer: { who, name, room }
  link: null // { text, room }: a guest needs a link, so the page asks
});
// one block list, the direct messages' (a guest's key there is "<room> <who>")
const blocks = (who) => core.inbox.blocked.filter((b) => who && (b.key === who || b.key.slice(b.key.indexOf(' ') + 1) === who));
export const isBlocked = (who) => blocks(who).length > 0;
const WAITING_MAX = 5;
let slash;

// as pf-core's near_people: someone invisible is away like anyone offline (an invite waits for them)
const people = () => [
  ...core.people.members.filter((p) => !p.isMe && !p.ghost).map((p) => ({ name: p.name, who: p.who, away: !p.lite && p.presence === 'invisible' })),
  ...core.people.offline.map(({ name, who }) => ({ name, who, away: true }))
].filter((p) => !p.away || p.who?.startsWith('a:'));
const near = () => [
  ...(core.room.phase.kind === 'joined' ? [{ room: session.address, title: titleOf(session.address), may: core.room.mayInvite, people: people() }] : []),
  ...Object.entries(lite.near)
    .filter(([room, n]) => n.joined && room !== session.address)
    .map(([room, n]) => ({ room, title: titleOf(room), may: n.may, people: n.people }))
];
const here = (channel = null) =>
  JSON.stringify({
    amAdmin: !!me()?.admin,
    roomHasAdmin: core.people.members.some((p) => p.admin),
    channel,
    members: core.people.members.filter((p) => !p.ghost).map((p) => [p.id, p.name]),
    babytalk: !!core.room.babytalk,
    near: near(),
    room: session.address
  });

function step(s) {
  if (s.t === 'say') notice(s.text);
  else if (s.t === 'done') notice(s.text, true);
  else if (s.t === 'run') send(s.c.t, s.c.c);
  else if (s.t === 'link') inviting.link = s;
  else if (s.t === 'send') s.room === session.address ? send(s.c.t, s.c.c) : liteSend(s.room, s.c);
}

/** What's typed: the text to send, or null when it was a command (`stay`: it said why not, so it stays in the box). */
export function runSlash(text, channel) {
  if (!text.startsWith('/')) return { text };
  const s = JSON.parse((slash ??= new Slash()).run(text, here(channel)));
  if (s.t === 'chat') return { text: s.text };
  step(s);
  return { text: null, stay: s.t === 'say' };
}
export const slashList = (text, channel) => JSON.parse(slashSuggestions(text, here(channel), core.chat.channels.map((c) => c.name), core.room.voiceChannels));

/** The rooms to offer on their card: [[room, title]]. */
export const roomsFor = (p) => (p.isMe ? [] : JSON.parse(inviteRooms(p.who ?? undefined, here())));
export const inviteTo = (p, room) => step(JSON.parse((slash ??= new Slash()).invite(p.who, room, here())));

/** `room`'s answer to a step of our invite. */
export function inviteStep(room, { who, error }) {
  const next = slash?.answer(room, who, error ?? undefined);
  if (next) step(JSON.parse(next));
}

/** We're in `room` now. */
export const isIn = (room) => near().some((n) => n.room === room);

/** Someone gave us access to `room`; not from someone blocked, nor to a room we're in. */
export function invited({ who, name, room }) {
  if (!who || isBlocked(who) || inviting.cards.length >= WAITING_MAX) return;
  if (isIn(room) || inviting.cards.some((c) => c.room === room)) return;
  inviting.cards.push({ who, name, room });
  // as a message: with the switch on and the browser's permission (without, the card is enough), never in Do Not Disturb
  const on = core.notifyVm.switches.find((s) => s.key === 'notifyToast')?.on !== false;
  if (on && away() && permission.v === 'granted' && me()?.presence !== 'dnd') show({ title: `${name} invites you to ${titleOf(room)}`, body: 'Open Ping Floyd to answer', target: null });
}
/** The ones that waited on the account server (#548): [{ room, by, name }]. They come again at each look until answered. */
export const waited = (list) => list.forEach(({ room, by, name }) => invited({ who: by, name, room }));
/** Accepted or declined: it stops waiting there too. `by`: only that person's. */
export function answered(room, by = null) {
  inviting.cards = inviting.cards.filter((c) => c.room !== room || (by && c.who !== by));
  account('answerInvite', { room, by });
}
export function setBlocked(who, name, on) {
  if (on) inbox('block', { key: who, name });
  else for (const b of blocks(who)) inbox('unblock', b.key);
  if (on) for (const c of inviting.cards.filter((c) => c.who === who)) answered(c.room, who);
}
