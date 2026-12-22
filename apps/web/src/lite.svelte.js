// The other saved rooms stay live (#543, today's rooms-live.ts): each but the one on screen gets a lite session (no voice,
// the newest history), and its unread and @mention counts feed the rail's pill. A room that refuses a lite join (a changed
// password, a ban) goes back to being a plain saved room until the page reloads.
import { openLite, setLook, titleOf } from './core.svelte.js';
import { showAlerts } from './notify.svelte.js';
import { inviteStep, invited } from './inviting.svelte.js';
import { wanted } from './lite-rules.js';

// rooms: address -> { unread, mentions, reads }; near: address -> { joined, may, people }, for invites (#547); rev: a roster changed
export const lite = $state({ rooms: {}, near: {}, rev: 0 });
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
    delete lite.near[address];
    lite.rev++;
  }
  for (const address of want) {
    if (open.has(address)) continue;
    const room = rooms.find((r) => r.address === address);
    try {
      open.set(
        address,
        openLite(address, name, room.password ?? '', (v) => {
          if (!open.has(address)) return;
          const set = (n) => (lite.near[address] = { joined: false, may: false, people: [], ...lite.near[address], ...n });
          if (v.people) return lite.rev++, set({ people: v.people });
          if ('joined' in v) return set(v);
          if (v.answer) return inviteStep(address, v.answer);
          if (v.invited) return invited(v.invited);
          if (v.look) return setLook(address, v.look.name, v.look.pic);
          if (v.refused) return refused.add(address), dropLite(address);
          // pf-core's Notifier for that room decided (its levels and mutes, DND, the switches); a click on one opens nothing yet
          showAlerts({ ...v.alerts, toasts: v.alerts.toasts.map((t) => ({ ...t, title: `${titleOf(address)}: ${t.title}`, target: null })) });
          lite.rooms[address] = { unread: v.unread, mentions: v.mentions, reads: v.reads }; // reads: what Mark as read clears (channels and DMs)
        })
      );
    } catch {
      refused.add(address); // saved by an older app and not joinable from a browser
    }
  }
}

/** Sends a background room a command. */
export const liteSend = (address, c) => open.get(address)?.send(JSON.stringify(c));

/** Marks a background room's unread channels and DMs read. */
export const markRead = (address) => open.get(address)?.markRead();

/** Ends one room's session before we join that room ourselves (the same name is not let in twice). */
export function dropLite(address) {
  open.get(address)?.leave();
  open.get(address)?.free();
  open.delete(address);
  delete lite.rooms[address];
  delete lite.near[address];
  lite.rev++;
}

/** Ends every session (leaving the room, or the page's end). */
export function endLite() {
  syncLite(null, [], '');
}
