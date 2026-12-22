// The room logic both room servers share (#504): server/worker.ts (a Durable Object) and desktop/host.ts (the app's Host)
// each give createRoom a port: who is in the room, how to reach them, what is stored. The core never touches sockets,
// SQL or files. Message types move here one group at a time; a type not here yet is still each server's own.
import { LIMITS, limited, isTyping, ringOf, togetherOf, isJamVoice, plain, searchSounds, dragOf } from './rules.ts';
import { micOf, sameMic, statusOf, clipNotice, nameFrom, renameError } from './rules.ts'; // roster state
import { CHANNELS, VOICE_CHANNELS, voiceOf, clickBack, dmEntry, forwardEntry, nonceOf, avatarOf, profileOf } from './rules.ts'; // voice, DMs, people
import { isChat, chatEntry, shown, magicFx, babySeedOf, isMessageChange, messageChange, searchSpec, readsOf, newerReads, str } from './rules.ts'; // chat
import { historyFor, jamShown, jamSongFor, jamList, JAM } from './rules.ts'; // the jam room
import { joinName, topicsOf } from './rules.ts'; // joins
import { adminError, roomNameChange, roomPicChange, boardChange, emojiChange, eventChange, eventsFor, topicChange, channelChange, renameChange, eeChange, magicOf, magicChange, openNotice, babySeed, babyNotice } from './rules.ts'; // stored room settings

export interface Member {
  id: number;
  ip: string; // rules.js lockoutKey: the address every per-address ration keys on
  name: string;
  voice: string | false;
  click?: object;
  play?: object;
  mic?: object; // Mute and Deafen (rules.js micOf), while in voice
  clip?: boolean; // Clip that's buffer is on, while in voice
  jamLock?: object; // the jam room's record lock (rules.js jamChange), shown as rec in the roster
  jamKey?: string; // lets this member download the room's jam audio while connected (none for a lite join)
  byKey?: string; // its install's ownerKey, hashed (rules.js joinName: its own older socket)
  byKeys?: string[];
  lite?: boolean; // a lite join (#542): no resume, no history, never replaces a full one
  st?: object; // the status line, idle/DND, the DAW (rules.js statusOf)
  admin?: boolean;
  song?: string; // the jam song it last opened: who others' drags in it are told (#697)
  who?: string; // who this is (#551): `a:<account>` signed in, else `g:<per room>`
  profiled?: boolean; // sent a profile already (a member's first is free)
}
// The room's stored settings (room server: ctx.storage.kv; hosted room: chat.db's meta rows), all synchronous so a handler
// never awaits between its read and its write. Unset: undefined (the core supplies the defaults).
type Kv = 'channels' | 'voiceChannels' | 'topics' | 'board' | 'emoji' | 'events' | 'ee' | 'magic' | 'babytalk' | 'open' | 'roomName' | 'roomPic';
export interface RoomPort<M extends Member> {
  members(): M[]; // everyone joined, in join order
  send(m: M, msg: object): void;
  update(m: M, patch: Partial<M>): void; // a field set to undefined goes
  exempt(m: M): boolean; // no rations: the host's own app (loopback admin); never on the room server
  chats(channel: unknown): string[]; // where a message to that channel may go (rules.js chatChannels)
  roster(gone?: number): void; // everyone gets the members list (each server builds its own: the room server adds devices); gone: hang up on them at once
  kv: { get(k: Kv): any; put(k: Kv, v: unknown): void };
  source(src: unknown): object | null; // the stored message a forward copies (only from a channel the sender may see), or null
  pic(m: M, pic: string | null): void; // a member's picture kept for later joins (null: none)
  profile(m: M, profile: object): void; // likewise its profile
  voiced?(m: M): void | Promise<void>; // m went into voice from none (the room server notes it for /busy)
  rekey?(): void | Promise<void>; // someone may have lost access: peek keys change (room server only)
  // the stored chat, SQL-shaped (the room server reads rows, never everything): message ids are each server's own
  chat: {
    rename?(from: string, to: string): void | Promise<void>; // a channel's messages and read places move (#667); a server without it can't rename text channels
    add(entry: object): { entry: any; done?: Promise<void> }; // stored with its id (the channel trimmed as each server does)
    get(channel: string, id: number): any; // a stored message (messageChange checks its channel)
    put(entry: any): void; // a changed message, by its id
    pinned(channel: string): any[]; // oldest first, without pictures (the list doesn't show them)
    last(channel: string): any[]; // its newest messages (a welcome's worth), oldest first, deleted ones left out
    after(channel: string, since: number): any[]; // a lite welcome's: the messages after since (at most LITE_SEND), oldest first, deleted ones left out
    newest(channel: string): number | undefined; // its newest message's ts (deleted ones left out)
    search(spec: object): { results: unknown[] };
    free(blobs: string[], trash?: string): void | Promise<void>; // a deleted message's riff or stored file; trash: its kept Drive file
    drop(channel: string): void | Promise<void>; // a deleted channel's messages, and the audio and files only they listed
  };
  // the jam room (rules.js jamChange): each server keeps its songs, its caps (the room server's audio budget, a Drive)
  // and its upload tickets; the core does the socket's side
  jam: {
    songs(): any[]; // the room's songs, oldest first
    change(me: M, msg: any, upload: boolean): any; // rules.js jamChange (riffChange, fileChange) with this server's caps and locks; may be a promise
    ticket(me: M, change: any, msg: any): Ticket | Promise<Ticket>; // an upload's one-time ticket (its bytes come over HTTP), or why not
    save(change: any): void | Promise<void>; // a song stored or removed (its chat with it) and freed audio gone, before anyone is told; a promise's wait comes after
  };
  guard: { ban(m: M): void; unban(): void }; // banned addresses (rules.js lockoutKey)
  people(): { pics: Record<string, string>; profiles: Record<string, object> }; // the pictures and profiles kept for the members here (a welcome's)
  drop(m: M, resumed: boolean): void; // quietly out: a joiner's own older socket (its name, rules.js joinName), or a resumed id's old one (the id goes on)
  remove(m: M, why: string): void; // out now: told why, its socket closed, its resume (and on the room server its Offline row) forgotten
  promote(m: M, on: boolean): void | Promise<void>; // admin or not (the room server's keys follow the account, #749)
  destroy(me: M, why: string): string | void | Promise<string | void>; // the room deleted, everyone out (told why); or why not
  reads: {
    get(who: string): Record<string, number> | undefined; // read state (#744): the who's { channel: last read ts }
    put(me: M, reads: Record<string, number>): boolean | void; // newer times; false: not stored (the room server's write budget)
  };
  myinstants?: string; // MyInstants' address (tests: a fake)
  rowBudget?: boolean; // the room server: rows read and written count against daily budgets (chat search's per-room cap; reads spend writes, no ration)
}
type Times = Map<unknown, number[]>;
type Ticket = { error?: string; ticket?: string; drive?: string }; // drive: the Drive's upload session (the room server)
type Found = { error?: string; results?: unknown[]; preview?: unknown; [k: string]: unknown };
type Limit = { n: number; ms: number; error: string };
type Ration = Omit<Limit, 'ms'> & { ms?: number; room?: Limit | null }; // a search's: ms is a minute unless given; room null: no per-room cap
const SEARCH_CACHE_MS = 30 * 60 * 1000; // GIF and sound results

// Rations and caches live here, in memory: a sleeping room server forgets them (only a few more get through), a hosted
// room keeps them while the app runs.
export function createRoom<M extends Member>(port: RoomPort<M>) {
  const times: Record<string, Times> = {};
  const ration = (kind: string, key: unknown, l: Limit) => limited((times[kind] ??= new Map()), key, l);
  const others = (me: M) => port.members().filter((m) => m.id !== me.id);
  const notice = (m: M, text: string, tag = {}) => void port.send(m, { t: 'notice', text, ...tag }); // void: only a handler's false means not the core's
  const all = (msg: object) => port.members().forEach((m) => port.send(m, msg));
  const kv = port.kv;
  const voiceChannels = (): string[] => kv.get('voiceChannels') ?? VOICE_CHANNELS;
  // the room's display name and picture (#621, #622), each left out while unset: an app from before them sees no change
  const look = () => {
    const roomName = kv.get('roomName'),
      roomPic = kv.get('roomPic');
    return { ...(roomName && { roomName }), ...(roomPic && { roomPic }) };
  };
  // the new one stored and everyone told both (an absent one is unset)
  const setLook = (me: M, key: 'roomName' | 'roomPic', value: string) => {
    const error = limit('roomLook', me, LIMITS.roomLook);
    if (error) return void notice(me, error);
    if ((kv.get(key) ?? '') === value) return;
    kv.put(key, value);
    const { roomName: name, roomPic: pic } = look();
    all({ t: 'roomLook', ...(name && { name }), ...(pic && { pic }) });
    return true;
  };
  // every chat message reads these: kept in memory (the room server's reads are its daily budget), changed only here
  let magicNow, babyNow;
  const magic = () => (magicNow ??= magicOf(kv.get('magic')));
  const baby = (): number => (babyNow ??= babySeedOf(kv.get('babytalk')));
  const babyKeep = () => !!baby() && { names: port.members().map((m) => m.name), ee: kv.get('ee') ?? [] }; // babyTalk's, while it's on
  // A new chat message, stored then sent to everyone; the sender alone gets its nonce (tag); fx: its magic words' markers
  function post(entry: object, from?: M, tag = {}, fx: unknown[] = []) {
    const { entry: e, done } = port.chat.add(entry);
    const out = { t: 'chat', msg: shown(e), ...(fx.length && { fx }) };
    for (const m of port.members()) port.send(m, m.id === from?.id ? { ...out, ...tag } : out);
    return done;
  }
  // A jam event as a small line in the song's chat (#637). Its own frame (and jamChat's system), never a chat one: an
  // app from before it ignores both, so it counts and notifies nothing there. from: the parser's; nobody owns the line
  const LINES = { voice: 'started jamming', take: 'added a take', song: 'made this song' };
  function jamLine(me: { id: number; name: string }, song: string, system: keyof typeof LINES) {
    const { entry, done } = port.chat.add({ channel: `jam:${song}`, from: me.id, name: me.name, text: `${me.name} ${LINES[system]}`, ts: Date.now(), system });
    all({ t: 'system', msg: shown(entry) });
    return done;
  }
  // a ration the member's exempt from when port.exempt says so (the host's own app); per address unless a key is given
  const limit = (kind: string, me: M, l: Limit, key: unknown = me.ip) => (port.exempt(me) ? null : ration(kind, key, l));
  const searchCache: Record<string, Map<string, { at: number; found: Found }>> = {};
  const searchRuns = new Map<string, Promise<Found>>();

  // GIF, sound and chat searches and link previews: rationed per address (`l`: LIMITS.gifs, sounds or search, or n a
  // minute) and per room (LIMITS.roomSearch); none when exempt. With a `key`, what was found is cached `ms` (30 min) per
  // query: a forgotten cache only costs a search. Errors aren't cached, but a link with no preview is.
  async function searchOnce(kind: string, me: M, key: string | undefined, l: Ration, run: () => Found | Promise<Found>, ms = SEARCH_CACHE_MS): Promise<Found> {
    const now = Date.now(),
      cache = key !== undefined && (searchCache[kind] ??= new Map());
    const hit = cache && cache.get(key);
    if (hit && now - hit.at < ms) return hit.found;
    const at = `${kind}\n${key}`;
    if (cache && searchRuns.has(at)) return searchRuns.get(at); // the same search already running: shared (one fetch, one count)
    const error = port.exempt(me) ? null : (ration(`search:${kind}`, me.ip, { ms: 60000, ...l }) ?? (l.room === null ? null : ration('roomSearch', kind, l.room ?? LIMITS.roomSearch)));
    if (error) return { error };
    const running = Promise.resolve(run()); // chat search answers at once (not a promise)
    if (cache) searchRuns.set(at, running);
    const found = await running.finally(() => searchRuns.delete(at));
    if (cache && (found.results || 'preview' in found)) {
      if (cache.size > 200) cache.delete(cache.keys().next().value);
      cache.set(key, { at: now, found });
    }
    return found;
  }

  // One handler per message type: true when handled (or a promise for one that answers later), false when not this type.
  const handlers: Record<string, (me: M, msg: any) => boolean | void | Promise<void>> = {
    // the room clock; per member, dropped without a word
    time(me, msg) {
      if (typeof msg.c === 'number' && !ration('time', me.id, LIMITS.time)) port.send(me, { t: 'time', c: msg.c, s: Date.now() });
    },
    // WebRTC signaling, to one member; per member, silently: housemates share an address
    signal(me, msg) {
      if (!port.exempt(me) && ration('signal', me.id, LIMITS.signal)) return;
      const to = port.members().find((m) => m.id === msg.to);
      if (to) port.send(to, { t: 'signal', from: me.id, data: msg.data });
    },
    // relayed, never stored
    typing(me, msg) {
      if (!isTyping(msg, port.chats(msg.channel)) || ration('typing', me.id, LIMITS.typing)) return;
      for (const m of others(me)) port.send(m, { t: 'typing', id: me.id, channel: msg.channel });
    },
    // relayed, never stored: only within a song both have open
    jamDrag(me, msg) {
      const d = dragOf(msg);
      if (!d || d.song !== me.song || ration('jamDrag', me.id, LIMITS.jamDrag)) return;
      for (const m of others(me)) if (m.song === d.song) port.send(m, { t: 'jamDrag', id: me.id, ...d });
    },
    // ring a friend into voice: to them only, never stored
    ring(me, msg) {
      const to = port.members().find((m) => m.id === msg.to),
        out = ringOf(msg, me, to);
      const error = out?.error ?? (out && (ration('rings', me.ip, LIMITS.rings) ?? ration('ring', `${me.ip}>${to.id}`, LIMITS.ring)));
      if (error) return notice(me, error);
      if (out) port.send(to, out);
    },
    // Playing together (rules.js togetherOf): to the sender's voice channel only (the sender too: every app starts from the
    // same message), never stored. A click stays on those members, and a jam voice's play, so a latecomer gets it.
    click: together,
    play: together,
    // Mute and Deafen: the badges on friends' call tiles
    mic(me, msg) {
      const mic = micOf(msg);
      if (!me.voice || !mic || sameMic(me.mic, mic)) return;
      if (limit('state', me, LIMITS.state)) return notice(me, LIMITS.state.error);
      port.update(me, { mic } as Partial<M>);
      port.roster();
    },
    // Clip that's buffer (renderer/clip.js): the roster's clip, so the channel knows; said in the channel too (apps
    // without the badge show notices)
    clip(me, msg) {
      if (!me.voice || typeof msg.on !== 'boolean' || !!me.clip === msg.on) return;
      if (limit('state', me, LIMITS.state)) return notice(me, LIMITS.state.error); // each turn-on tells the channel
      port.update(me, { clip: msg.on || undefined } as Partial<M>);
      port.roster();
      if (msg.on) for (const m of others(me)) if (m.voice === me.voice) notice(m, clipNotice(me.name));
    },
    // people.js: the status line, idle/DND, the DAW that's open
    status(me, msg) {
      const st = statusOf(msg);
      if (JSON.stringify(st) === JSON.stringify(me.st ?? {})) return; // no change: no roster
      if (limit('state', me, LIMITS.state)) return notice(me, LIMITS.state.error);
      port.update(me, { st } as Partial<M>); // ≤ 88 characters: the room server's worst-case attachment (room.test.js) holds it
      port.roster();
    },
    rename(me, msg) {
      const name = nameFrom(msg.name);
      const error = renameError(me, name, port.members()) ?? ration('rename', me.ip, LIMITS.rename);
      if (error) return notice(me, error);
      const old = me.name;
      port.update(me, { name } as Partial<M>);
      port.roster();
      for (const m of port.members()) notice(m, `${old} is now ${name}.`);
    },
    // MyInstants search for the soundboard
    async sounds(me, msg) {
      const q = plain(msg.q, 50).toLowerCase();
      port.send(me, { t: 'sounds', q, ...(await searchOnce('sounds', me, q, LIMITS.sounds, () => searchSounds(q, port.myinstants))) });
    },
    // a direct message, or a forward to one (src): to the two of them only, never stored; the ration before the row read
    dm(me, msg) {
      const to = port.members().find((m) => m.id === msg.to),
        tag = nonceOf(msg);
      if (!to) return notice(me, "They aren't in the room anymore.", tag);
      let entry: any, error: string | null | undefined;
      if (msg.src) {
        error = ration('dm', me.ip, LIMITS.message);
        if (!error) ({ entry, error } = forwardEntry(port.source(msg.src), me, to));
      } else error = (entry = dmEntry(msg, me, to)) && ration('dm', me.ip, LIMITS.message);
      if (error) return notice(me, error, tag);
      if (entry) for (const m of [to, me]) port.send(m, { t: 'dm', msg: entry, ...(m === me ? tag : {}) });
    },
    // a sound from the board, to everyone in the sender's voice channel (the sender too)
    sound(me, msg) {
      const sound = me.voice && (kv.get('board') ?? []).find((s) => s.url === msg.url);
      if (!sound) return;
      const error = ration('sound', me.ip, LIMITS.sound);
      if (error) return notice(me, error);
      for (const m of port.members()) if (m.voice === me.voice) port.send(m, { t: 'sound', from: me.id, ...sound });
    },
    // into a voice channel (or a live song's jam voice), or out (joined: false)
    voice(me, msg) {
      const c = msg.channel,
        song = isJamVoice(c) && port.chats(c).includes(c) ? [c.slice(4)] : []; // a live song's
      const voice = voiceOf(msg, voiceChannels(), song);
      if (voice === undefined) return;
      if (limit('state', me, LIMITS.state)) return notice(me, LIMITS.state.error);
      const was = me.voice;
      // the channel's running click; a reconnecting app's own when nobody else is there yet (the room forgot it); a jam
      // voice's song playing for everyone too, so a latecomer joins it in step (alone after a reconnect: its own)
      const there = voice ? others(me).filter((m) => m.voice === voice) : [];
      const click = there.find((m) => m.click)?.click ?? (voice && !there.length ? (clickBack(msg.click, Date.now(), me.id) ?? undefined) : undefined);
      const play = isJamVoice(voice) ? (there.find((m) => m.play)?.play ?? ((was === voice && me.play) || undefined)) : undefined;
      port.update(me, { voice, click, play, ...(!voice && { clip: undefined, mic: undefined }) } as Partial<M>); // the clip buffer ends with voice; Mute and Deafen too
      port.send(me, click ?? { t: 'click' });
      if (play) port.send(me, play);
      // one device per account in voice (#560): its other device drops out of voice (no echo of yourself), staying in the room
      const moved = voice && me.who?.startsWith('a:') ? others(me).find((m) => m.who === me.who && m.voice) : undefined;
      if (moved) {
        port.update(moved, OUT as Partial<M>);
        port.send(moved, { t: 'moved' });
      }
      port.roster(voice ? moved?.id : me.id); // gone: left voice, so friends hang up at once (never kept as reconnecting)
      // said once per 10 minutes a song, read from its chat: a room server that slept still knows
      const said = () => port.chat.last(voice as string).some((m) => m.system === 'voice' && Date.now() - m.ts < JAM.VOICE_GAP_MS);
      const done = isJamVoice(voice) && voice !== was && !said() ? jamLine(me, (voice as string).slice(4), 'voice') : undefined;
      if (voice && !was) return done ? Promise.all([done, port.voiced?.(me)]).then(() => {}) : port.voiced?.(me);
      return done;
    },
    // each picture or profile change is a write and goes to everyone; a member's first profile is free
    avatar(me, msg) {
      const pic = avatarOf(msg.pic);
      if (pic === undefined || limit('avatar', me, LIMITS.avatar)) return;
      port.pic(me, pic);
      all({ t: 'avatar', id: me.id, pic });
    },
    profile(me, msg) {
      const profile = profileOf(msg.profile);
      if (!profile || (limit('profile', me, LIMITS.profile) && me.profiled)) return;
      if (!me.profiled) port.update(me, { profiled: true } as Partial<M>);
      port.profile(me, profile);
      all({ t: 'profile', id: me.id, profile });
    },
    // the soundboard: anyone edits it
    board(me, msg) {
      const error = limit('board', me, LIMITS.board);
      const change: any = error ? { error } : boardChange(kv.get('board') ?? [], msg);
      if (change.error) return notice(me, change.error);
      kv.put('board', change.board);
      all({ t: 'board', sounds: change.board });
    },
    // room emoji: admins only (rules.js emojiChange)
    emoji(me, msg) {
      const error = limit('emoji', me, LIMITS.emoji);
      const change: any = error ? { error } : emojiChange(kv.get('emoji') ?? [], msg, me);
      if (change.error) return notice(me, change.error);
      kv.put('emoji', change.emoji);
      all({ t: 'emoji', emoji: change.emoji });
    },
    // scheduled jams: anyone adds and says Going; its maker or an admin deletes
    event(me, msg) {
      const error = limit('event', me, LIMITS.event);
      const change: any = error ? { error } : eventChange(kv.get('events'), msg, me, { admin: me.admin, voices: voiceChannels() });
      if (change.error) return notice(me, change.error);
      kv.put('events', change.events);
      for (const m of port.members()) port.send(m, eventsFor(change.events, m)); // each their own mine
    },
    // per address: friends never hit it; a script would use up the room server's daily writes
    chat(me, msg) {
      if (!isChat(msg, port.chats(msg.channel))) return;
      const tag = nonceOf(msg),
        error = limit('chat', me, LIMITS.message);
      if (error) return notice(me, error, tag);
      return post(chatEntry(msg, me, babyKeep()), me, tag, magicFx(msg.text, magic()));
    },
    // { t: 'forward', channel, src: { channel, id } } into a channel: chat's ration, then the one row read
    forward(me, msg) {
      if (!port.chats(msg.channel).includes(msg.channel)) return notice(me, 'That channel is gone.');
      const error = limit('chat', me, LIMITS.message);
      const f: any = error ? { error } : forwardEntry(port.source(msg.src), me, msg.channel);
      if (f.error) return notice(me, f.error);
      return post(f.entry);
    },
    // reactions, edits, deletes, pins and votes: a row read and a row write each
    react: change,
    edit: change,
    delete: change,
    pin: change,
    vote: change,
    pins(me, msg) {
      if (!port.chats(msg.channel).includes(msg.channel)) return;
      if (limit('change', me, LIMITS.change)) return notice(me, LIMITS.change.error);
      port.send(me, { t: 'pins', channel: msg.channel, msgs: port.chat.pinned(msg.channel) });
    },
    async search(me, msg) {
      const spec = searchSpec(msg);
      // the per-room cap guards the room server's daily rows read; a hosted room's search reads memory
      const l = { ...LIMITS.search, ...(!port.rowBudget && { room: null }) };
      if (spec) port.send(me, { t: 'search', q: spec.q, ...(await searchOnce('chat', me, undefined, l, () => port.chat.search(spec))) });
    },
    // read state (#744): newer times for a channel or live song chat; the same who's other sockets get them. Silent (a
    // background read). Each is a save: a hosted room rations it as a change; the room server spends its write budget
    read(me, msg) {
      if (!me.who || (!port.rowBudget && limit('change', me, LIMITS.change))) return;
      const channels = kv.get('channels') ?? CHANNELS; // read once: a message lists up to READS_MAX
      const got = newerReads(
        port.reads.get(me.who),
        readsOf(msg.reads, (c) => channels.includes(c) || (isJamVoice(c) && port.chats(c).includes(c)))
      );
      if (!Object.keys(got).length || port.reads.put(me, got) === false) return;
      for (const m of others(me)) if (m.who === me.who) port.send(m, { t: 'read', reads: got });
    },
    // an admin's command: the ones here are the same on both servers; any other is the server's own (false)
    admin(me, msg) {
      const op = typeof msg.do === 'string' && Object.hasOwn(admins, msg.do) ? admins[msg.do] : null;
      if (!op) return false;
      const them = port.members().find((m) => m.id === msg.id);
      const error = adminError(me, msg, them) ?? (msg.do === 'ban' && them.ip === me.ip ? 'They share your internet connection: kick them instead.' : null);
      return error ? notice(me, error) : op(me, msg, them);
    },
    // the song chats' messages since the app last read them (#631), for its unread and @-counts: its own marks or the
    // account's, else `since`. Reads only, no write; rationed like opening a song
    songNews(me, msg) {
      if (limit('news', me, LIMITS.open, me.id)) return;
      const sent = readsOf(msg.reads, isJamVoice),
        stored = (me.who && port.reads.get(me.who)) || {},
        since = Number.isSafeInteger(msg.since) && msg.since > 0 ? msg.since : 0;
      const news: Record<string, any> = {};
      for (const { id } of port.jam.songs()) {
        const c = `jam:${id}`,
          from = Math.max(sent[c] ?? 0, stored[c] ?? 0) || since;
        const found = from ? port.chat.after(c, from) : [];
        if (found.length) news[c] = found;
      }
      if (Object.keys(news).length) port.send(me, { t: 'songNews', ...historyFor(news, me) });
    },
    // the jam room: a song opened (its chat, then the song), an edit (each a save), the record lock, an upload's ticket
    async jam(me, msg) {
      if (typeof msg.do !== 'string') return;
      if (msg.do === 'open') {
        const song = port.jam.songs().find((s) => s.id === msg.song),
          c = song && `jam:${song.id}`;
        // its chat's history first, as a welcome sends a channel's (the app takes none before the song as an older server);
        // only that is rationed (LIMITS.open, per member): the song itself always comes
        if (song && limit('open', me, LIMITS.open, me.id))
          port.send(me, { t: 'jamChat', channel: c, rationed: true }); // the app keeps what it has
        else if (song) {
          const last = port.chat.last(c),
            system = last.filter((m) => m.system).map(shown);
          const { history, mine } = historyFor({ [c]: last.filter((m) => !m.system) }, me);
          port.send(me, { t: 'jamChat', channel: c, msgs: history[c], mine, ...(system.length && { system }) });
        }
        port.update(me, { song: song?.id } as Partial<M>);
        return port.send(me, { t: 'jamSong', song: song ? jamSongFor(song, me) : { id: str(msg.song).slice(0, 40), deleted: true } });
      }
      const upload = msg.do === 'upload' || msg.do === 'dry' || msg.do === 'riff' || msg.do === 'file'; // a riff: a chat message's audio; a file: a chat file (the room server's)
      const req = Number.isInteger(msg.req) ? msg.req : undefined; // the app's own number for this upload
      const tag = Number.isInteger(msg.req) && msg.req > 0 && msg.req <= 2 ** 31 ? msg.req : undefined; // an edit's own number, echoed to its sender
      const fail = (error: string) => port.send(me, upload ? { t: 'jamTicket', req, error } : { t: 'notice', text: error, ...(tag && { req: tag }) });
      // per address: uploads always, edits (each a save) unless exempt
      const slow = upload ? ration('jamUpload', me.ip, LIMITS.jamUpload) : limit('jamEdit', me, LIMITS.jamEdit);
      if (slow) return fail(slow);
      // the host's change is no promise: then nothing waits before it's saved (ws hands over several frames from one read
      // with no pause between, so 11 quick addtracks awaited here would each change the same old song)
      const changing = port.jam.change(me, msg, upload);
      const change = changing instanceof Promise ? await changing : changing;
      if (change.error) return fail(change.error);
      if (change.lock || change.unlock) {
        port.update(me, { jamLock: change.lock } as Partial<M>); // the record lock: rec in the roster
        return port.roster();
      }
      if (!upload) return jamDone(change, me, msg.do === 'new' || msg.do === 'dupsong', tag); // created: the maker's app opens it
      const t = await port.jam.ticket(me, change, msg);
      if (t.error) return fail(t.error);
      port.send(me, { t: 'jamTicket', req, ticket: t.ticket, ...(t.drive && { drive: t.drive }) });
    }
  };
  function change(me: M, msg: any) {
    if (!isMessageChange(msg, port.chats(msg.channel))) return;
    const error = limit('change', me, LIMITS.change);
    if (error) return notice(me, error);
    const custom = str(msg.emoji).startsWith(':') ? (kv.get('emoji') ?? []).map((e) => e.name) : []; // a room emoji's reaction
    const pins = () => port.chat.pinned(msg.channel).length;
    const c: any = messageChange(port.chat.get(msg.channel, msg.id), msg, me, pins, custom, msg.t === 'edit' && babyKeep());
    if (c.error) return notice(me, c.error);
    port.chat.put(c.entry);
    all({ t: 'update', msg: shown(c.entry) });
    if (c.freed?.length || c.trash) return port.chat.free(c.freed ?? [], c.trash); // a deleted riff's audio, a kept file
  }
  const OUT = { voice: false, click: undefined, play: undefined, clip: undefined, mic: undefined }; // out of voice: nothing of the call stays
  const admins: Record<string, (me: M, msg: any, them?: M) => void | Promise<void>> = {
    // out of the room now, with no way back under that id; a ban keeps their address out (and ends their access)
    async kick(me, msg, them) {
      if (msg.do === 'ban') port.guard.ban(them);
      port.remove(them, `${me.name} removed you from the room.`);
      port.roster(them.id); // gone: removed, so apps hang up at once (never kept as reconnecting)
      await port.rekey?.(); // their peek key ends; everyone still here gets the new one
      all({ t: 'notice', text: `${me.name} ${msg.do === 'ban' ? 'banned' : 'removed'} ${them.name}.` });
    },
    ban: (me, msg, them) => admins.kick(me, msg, them),
    unban(me) {
      port.guard.unban();
      notice(me, 'Everyone banned can join again.');
    },
    async admin(me, msg, them) {
      const on = msg.do === 'admin';
      await port.promote(them, on);
      port.roster();
      all({ t: 'notice', text: `${them.name} ${on ? 'is now an admin' : 'is no longer an admin'}.` });
    },
    unadmin: (me, msg, them) => admins.admin(me, msg, them),
    roomname(me, msg) {
      const change = roomNameChange(msg);
      if (change.error !== undefined) return notice(me, change.error);
      if (setLook(me, 'roomName', change.name)) all({ t: 'notice', text: change.name ? `${me.name} renamed the room to ${change.name}.` : `${me.name} removed the room's name.` });
    },
    roompic(me, msg) {
      const change = roomPicChange(msg);
      if (change.error !== undefined) return notice(me, change.error);
      setLook(me, 'roomPic', change.pic);
    },
    // a deleted text channel's messages go with it (riffs' audio too), and its topic
    newchannel: textChannel,
    deletechannel: textChannel,
    // the Danger zone (#772): everything the room keeps goes, and everyone is out; their apps forget the room (code deleted)
    async deleteroom(me) {
      const why = await port.destroy(me, `${me.name} deleted the room.`);
      if (why) return notice(me, why);
      magicNow = babyNow = undefined;
    },
    topic(me, msg) {
      const channels = kv.get('channels') ?? CHANNELS,
        change = topicChange(channels, kv.get('topics') ?? {}, msg);
      if (change.error) return notice(me, change.error);
      kv.put('topics', change.topics);
      all({ t: 'channels', channels, topics: change.topics });
      all({ t: 'notice', text: `${me.name} ${change.text ? 'set' : 'cleared'} the topic of #${change.name}.` });
    },
    newvoice: voiceChannel,
    deletevoice: voiceChannel,
    renamechannel: renameChannel,
    renamevoice: renameChannel,
    // out of voice, still in the room: their app hangs up on `moved`, as for a move to another device
    disconnect(me, msg, them) {
      if (!them.voice) return notice(me, "They aren't in voice.");
      port.update(them, OUT as Partial<M>);
      port.send(them, { t: 'moved', by: me.name });
      port.roster();
      all({ t: 'notice', text: `${me.name} disconnected ${them.name} from voice.` });
    },
    // #483: anyone may join without the password, until turned off
    async open(me, msg) {
      const open = msg.open === true;
      kv.put('open', open);
      all({ t: 'open', open });
      if (!open) await port.rekey?.(); // strangers who came in while it was open lose their peek key (as after a kick)
      all({ t: 'notice', text: openNotice(me, open) });
    },
    // the surprise's extra phrases (rules.js eeChange); every app gets the list to match with
    ee(me, msg) {
      const error = limit('ee', me, LIMITS.ee);
      const change: any = error ? { error } : eeChange(kv.get('ee') ?? [], msg);
      if (change.error) return notice(me, change.error);
      kv.put('ee', change.ee);
      all({ t: 'ee', ee: change.ee });
      notice(me, change.text);
    },
    // magic words (rules.js magicChange): the list to admins only; everyone else gets only the markers on new messages
    magic(me, msg) {
      if (msg.op === 'get') return void port.send(me, { t: 'magic', magic: magicOf(kv.get('magic')) });
      const error = limit('magic', me, LIMITS.magic);
      const change: any = error ? { error } : magicChange(magicOf(kv.get('magic')), msg);
      if (change.error) return notice(me, change.error);
      kv.put('magic', (magicNow = change.magic));
      for (const m of port.members()) if (m.admin) port.send(m, { t: 'magic', magic: change.magic });
    },
    babytalk(me, msg) {
      const slow = limit('babytalk', me, LIMITS.babytalk);
      if (slow) return notice(me, slow);
      const seed = msg.on === true ? babySeed() : 0; // a new one each time it's turned on: the babies reshuffle (#718)
      kv.put('babytalk', (babyNow = seed));
      all({ t: 'babytalk', on: !!seed, ...(seed && { seed }) });
      all({ t: 'notice', text: babyNotice(me, !!seed) });
    }
  };
  // A jam change stored, then everyone told: the song (each their own mine) or that it's gone, then the list. A deleted
  // song's jam voice goes with it: those in it are out of voice (their apps leave when the song leaves their list).
  // me: who made it (an upload's: its ticket's, who may have left since)
  async function jamDone(change: any, me: { id: number; name: string }, created?: boolean, req?: number) {
    // an uploaded dry take lands on every song that names it: each saved before the first await
    if (change.songs) return void (await Promise.all(change.songs.map((song) => jamDone({ song }, me))));
    const saved = port.jam.save(change);
    const { song, removed } = change;
    const out = { t: 'jamSong', song: { id: removed, deleted: true }, from: me.id, ...(created && { created }) },
      seen = song && jamShown(song);
    for (const m of port.members()) {
      const o = req && m.id === me.id ? { ...out, req } : out; // only the sender's copy carries its req
      port.send(m, song ? { ...o, song: jamSongFor(song, m, seen) } : o);
    } // each their own mine
    all({ t: 'jams', jams: jamList(port.jam.songs()) });
    const gone = removed ? port.members().filter((m) => m.voice === `jam:${removed}`) : [];
    for (const m of gone) port.update(m, OUT as Partial<M>);
    if (gone.length) port.roster();
    const said = song && (created || change.take) ? jamLine(me, song.id, created ? 'song' : 'take') : undefined;
    await saved;
    await said;
  }
  // ---------- join. Each server decides who gets in (bans, lockouts, the password or an invite, its join ration) and
  // gives the id and the resume secret; the core does what both do alike.
  // A join's name among the members here (rules.js joinName): why not, or null; this install's own older socket gives
  // way (dropped). A lite join is checked only against lite ones (it never replaces another device's call); skip: members
  // the server lets share the name (the room server: the same account's other devices, #560). back: the id a seamless
  // reconnect comes back under: the name it still has here is its own; else someone may have it by now (not a lite
  // member: that is the same person's other computer, showing another room), and nobody is dropped
  function clash(name: string, keys: (string | undefined)[], ip: string, lite: boolean, skip = (_m: M) => false, back?: number) {
    if (back !== undefined && port.members().some((m) => m.id === back && m.name.toLowerCase() === name.toLowerCase())) return null;
    const c = joinName(
      name,
      port.members().filter((m) => (!lite || m.lite) && m.id !== back && (back === undefined || !m.lite) && !skip(m)),
      keys,
      ip
    );
    if (c?.ghost && back === undefined) port.drop(c.ghost, false);
    return c?.error ?? null;
  }
  // A seamless reconnect's id, as it was: its voice channel and the call's state (click, play, clip, mic, record lock)
  // carry over, and its old socket (a blip the server hasn't noticed yet) leaves quietly, so friends never see it out of voice
  function resumed(id: number) {
    const old = port.members().filter((m) => m.id === id);
    old.forEach((m) => port.drop(m, true));
    const was: Partial<M> = old.at(-1) ?? {};
    const voice: M['voice'] = was.voice ?? false;
    return { id, voice, click: was.click, play: was.play, clip: voice ? was.clip : undefined, mic: voice ? was.mic : undefined, jamLock: was.jamLock };
  }
  // The welcome (me joined: in port.members()), then the roster, its read state (#744) and the scheduled jams. A lite
  // join (#542: a room the app isn't showing) gets only each channel's messages after its since and newest ts. extra:
  // the server's own fields (the room server's TURN logins, Offline list, chat file size, a new admin key)
  function welcome(me: M, w: { resume?: string; resumed?: boolean; lite?: Record<string, number> | null }, extra: object = {}) {
    const channels: string[] = kv.get('channels') ?? CHANNELS;
    const open = kv.get('open') === true && { open: true };
    if (w.lite) {
      const after = Object.fromEntries(channels.map((c) => [c, port.chat.after(c, w.lite![c])]));
      const latest = Object.fromEntries(channels.map((c) => [c, port.chat.newest(c)]).filter(([, ts]) => ts));
      port.send(me, { t: 'welcome', v: 2, id: me.id, lite: true, channels, voiceChannels: voiceChannels(), ...historyFor(after, me), latest, ...open, ...look(), ...extra });
      reads(me);
      return port.roster();
    }
    const ee = kv.get('ee') ?? [];
    port.send(me, {
      t: 'welcome',
      v: 2, // the protocol: who in the roster (#551)
      id: me.id,
      resume: w.resume,
      ...(w.resumed && { resumed: true }),
      channels,
      topics: topicsOf(channels, kv.get('topics')),
      voiceChannels: voiceChannels(),
      ...historyFor(Object.fromEntries(channels.map((c) => [c, port.chat.last(c)])), me), // not the songs' chats: those come on opening the song
      ...port.people(),
      board: kv.get('board') ?? [],
      emoji: kv.get('emoji') ?? [],
      jams: jamList(port.jam.songs()),
      jamKey: me.jamKey,
      ...(ee.length && { ee }),
      ...open,
      ...look(),
      ...(baby() && { babytalk: true, babySeed: baby() }),
      ...extra
    });
    port.roster();
    reads(me);
    port.send(me, eventsFor(kv.get('events'), me)); // scheduled jams: their own message (the welcome is where every change adds a field)
  }
  const reads = (me: M) => {
    const r = me.who ? port.reads.get(me.who) : undefined;
    if (r && Object.keys(r).length) port.send(me, { t: 'read', reads: r });
  };
  function textChannel(me: M, msg: any) {
    const change = channelChange(kv.get('channels') ?? CHANNELS, msg);
    if (change.error) return notice(me, change.error);
    const gone = msg.do === 'deletechannel' && change.name;
    const done = gone ? port.chat.drop(gone) : undefined;
    kv.put('channels', change.channels);
    const topics = { ...kv.get('topics') };
    if (gone && Object.hasOwn(topics, gone)) {
      delete topics[gone];
      kv.put('topics', topics);
    }
    all({ t: 'channels', channels: change.channels, topics });
    all({ t: 'notice', text: `${me.name} ${gone ? 'deleted' : 'added'} #${change.name}.` });
    return done;
  }
  // people in a deleted voice channel are out of voice (their apps leave the call on voiceChannels)
  function voiceChannel(me: M, msg: any) {
    const change = channelChange(voiceChannels(), msg);
    if (change.error) return notice(me, change.error);
    kv.put('voiceChannels', change.channels);
    for (const m of port.members()) if (m.voice === change.name) port.update(m, OUT as Partial<M>);
    all({ t: 'voiceChannels', voiceChannels: change.channels });
    if (msg.do === 'deletevoice') port.roster();
    all({ t: 'notice', text: `${me.name} ${msg.do === 'newvoice' ? 'added' : 'deleted'} 🔊 ${change.name}.` });
  }
  // `channelRenamed` goes first, so apps move what they keep under the old name before the new list arrives
  function renameChannel(me: M, msg: any) {
    const voice = msg.do === 'renamevoice';
    const change = renameChange(voice ? voiceChannels() : (kv.get('channels') ?? CHANNELS), msg);
    if (change.error) return notice(me, change.error);
    const { from, to } = change;
    if (!to) return;
    if (!voice && !port.chat.rename) return notice(me, "This room can't rename text channels.");
    const slow = limit('channelRename', me, LIMITS.channelRename);
    if (slow) return notice(me, slow);
    const renamed = { t: 'channelRenamed', from, to, ...(voice && { voice }) },
      tag = voice ? '🔊 ' : '#';
    const done = voice ? undefined : port.chat.rename!(from, to);
    kv.put(voice ? 'voiceChannels' : 'channels', change.channels);
    all(renamed);
    if (voice) {
      // the people in it stay in it, and its scheduled jams follow
      for (const m of port.members()) if (m.voice === from) port.update(m, { voice: to } as Partial<M>);
      all({ t: 'voiceChannels', voiceChannels: change.channels });
      port.roster();
      const events: any[] = kv.get('events') ?? [];
      if (events.some((e) => e.voice === from)) {
        const next = events.map((e) => (e.voice === from ? { ...e, voice: to } : e));
        kv.put('events', next);
        for (const m of port.members()) port.send(m, eventsFor(next, m));
      }
    } else {
      const topics = Object.fromEntries(Object.entries(kv.get('topics') ?? {}).map(([k, v]) => [k === from ? to : k, v]));
      kv.put('topics', topics);
      all({ t: 'channels', channels: change.channels, topics });
    }
    all({ t: 'notice', text: `${me.name} renamed ${tag}${from} to ${tag}${to}.` });
    return done;
  }
  function together(me: M, msg: any) {
    const out: any = me.voice && togetherOf(msg, Date.now());
    if (!out) return;
    const error = ration('together', me.ip, LIMITS.together);
    if (error) return notice(me, error);
    if (out.song && isJamVoice(me.voice) && out.song !== (me.voice as string).slice(4)) return; // a jam voice plays only its own song
    const relay = { ...out, id: me.id };
    const keep = out.t === 'click' ? 'click' : isJamVoice(me.voice) && 'play'; // a plain channel's play isn't kept
    for (const m of port.members().filter((x) => x.voice === me.voice)) {
      if (keep) port.update(m, { [keep]: out.bpm || out.song ? relay : undefined } as Partial<M>);
      port.send(m, relay);
    }
  }

  return {
    // a joined member's message: false when its type isn't the core's (yet)
    message(me: M, msg: { t?: unknown }): boolean | Promise<void> {
      const h = typeof msg.t === 'string' && Object.hasOwn(handlers, msg.t) ? handlers[msg.t] : null;
      const done = h ? h(me, msg) : false;
      return done === false ? false : done || true;
    },
    // a member left: its own counts go (a new id never reuses them)
    forget(id: number) {
      for (const kind of ['time', 'signal', 'typing', 'open', 'news', 'jamDrag']) times[kind]?.delete(id);
    },
    types: Object.keys(handlers), // what it answers (test/shared.test.js: with each server's own, the same on both)
    adminOps: Object.keys(admins),
    searchOnce,
    post, // a riff's or chat file's message, once its audio is in (each server's jam upload)
    jamDone, // a song changed by an upload that landed (each server's jam upload)
    clash, // a join's name (each server's join, after its access decision)
    resumed, // a seamless reconnect's member as it was
    welcome, // a joined member's welcome, roster, read state and scheduled jams
    baby, // /babytalk's seed, 0 when off (the welcome's)
    limit // a ration the servers still use themselves: voice shares LIMITS.state's ('state') with mic, clip and status
  };
}
