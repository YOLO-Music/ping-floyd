// The room logic both room servers share (#504): server/worker.ts (a Durable Object) and desktop/host.js (the app's Host)
// each give createRoom a port: who is in the room, how to reach them, what is stored. The core never touches sockets,
// SQL or files. Message types move here one group at a time; a type not here yet is still each server's own.
import { LIMITS, limited, isTyping, ringOf, togetherOf, isJamVoice, plain, searchSounds } from './rules.ts';
import { micOf, sameMic, statusOf, clipNotice, nameFrom, renameError } from './rules.ts'; // roster state

export interface Member {
  id: number;
  ip: string; // rules.js lockoutKey: the address every per-address ration keys on
  name: string;
  voice: string | false;
  click?: object;
  play?: object;
  mic?: object; // Mute and Deafen (rules.js micOf), while in voice
  clip?: boolean; // Clip that's buffer is on, while in voice
  st?: object; // the status line, idle/DND, the DAW (rules.js statusOf)
}
export interface RoomPort<M extends Member> {
  members(): M[]; // everyone joined, in join order
  send(m: M, msg: object): void;
  update(m: M, patch: Partial<M>): void; // a field set to undefined goes
  exempt(m: M): boolean; // no rations: the host's own app (loopback admin); never on the room server
  chats(channel: unknown): string[]; // where a message to that channel may go (rules.js chatChannels)
  roster(): void; // everyone gets the members list (each server builds its own: the room server adds devices)
  myinstants?: string; // MyInstants' address (tests: a fake)
}
type Times = Map<unknown, number[]>;
type Found = { error?: string; results?: unknown[]; preview?: unknown; [k: string]: unknown };
type Limit = { n: number; ms: number; error: string };
type Ration = Omit<Limit, 'ms'> & { ms?: number; room?: Limit }; // a search's: ms is a minute unless given
const SEARCH_CACHE_MS = 30 * 60 * 1000; // GIF and sound results

// Rations and caches live here, in memory: a sleeping room server forgets them (only a few more get through), a hosted
// room keeps them while the app runs.
export function createRoom<M extends Member>(port: RoomPort<M>) {
  const times: Record<string, Times> = {};
  const ration = (kind: string, key: unknown, l: Limit) => limited((times[kind] ??= new Map()), key, l);
  const others = (me: M) => port.members().filter((m) => m.id !== me.id);
  const notice = (m: M, text: string) => port.send(m, { t: 'notice', text });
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
    const error = port.exempt(me) ? null : (ration(`search:${kind}`, me.ip, { ms: 60000, ...l }) ?? ration('roomSearch', kind, l.room ?? LIMITS.roomSearch));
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
    }
  };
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
      return h ? h(me, msg) || true : false;
    },
    // a member left: its own counts go (a new id never reuses them)
    forget(id: number) {
      for (const kind of ['time', 'signal', 'typing']) times[kind]?.delete(id);
    },
    searchOnce,
    limit // a ration the servers still use themselves: voice shares LIMITS.state's ('state') with mic, clip and status
  };
}
