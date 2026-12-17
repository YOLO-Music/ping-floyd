// The other saved rooms stay live (#543, today's rooms-live.ts): each but the one on screen gets a lite session (no voice,
// the newest history), and its unread and @mention counts feed the rail's pill. A room that refuses a lite join (a changed
// password, a ban) goes back to being a plain saved room until the page reloads.
import { openLite } from './core.svelte.js';
import { wanted } from './lite-rules.js';

export const lite = $state({ rooms: {} }); // address -> { unread, mentions }
const open = new Map(); // address -> the session
const refused = new Set();

/** Opens the sessions that are missing and ends those that are not wanted. */
export function syncLite(here, rooms, name) {
  const want = name ? wanted(rooms.map((r) => r.address), here, refused) : [];
  for (const [address, session] of open) {
    if (want.includes(address)) continue;
    session.leave();
    session.free();
    open.delete(address);
    delete lite.rooms[address];
  }
  for (const address of want) {
    if (open.has(address)) continue;
    const room = rooms.find((r) => r.address === address);
    try {
      open.set(
        address,
        openLite(address, name, room.password ?? '', (v) => {
          if (!open.has(address)) return;
          if (v.refused) return refused.add(address), delete lite.rooms[address];
          lite.rooms[address] = { unread: v.unread, mentions: v.mentions };
        })
      );
    } catch {
      refused.add(address); // saved by an older app and not joinable from a browser
    }
  }
}

/** Ends one room's session before we join that room ourselves (the same name is not let in twice). */
export function dropLite(address) {
  open.get(address)?.leave();
  open.get(address)?.free();
  open.delete(address);
  delete lite.rooms[address];
}

/** Ends every session (leaving the room, or the page's end). */
export function endLite() {
  syncLite(null, [], '');
}
