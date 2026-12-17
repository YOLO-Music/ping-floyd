// The other saved rooms stay live (#543, today's rooms-live.ts): each but the one on screen gets a lite session (no voice,
// the newest history), and its unread and @mention counts feed the rail's pill. A room that refuses a lite join (a changed
// password, a ban) goes back to being a plain saved room until the page reloads.
import { openLite, core } from './core.svelte.js';
import { show } from './notify.svelte.js';
import { presence } from './me.js';
import { wanted } from './lite-rules.js';

export const lite = $state({ rooms: {} }); // address -> { unread, mentions }
const open = new Map(); // address -> the session
const refused = new Set();
const opened = new Map(); // address -> when its session opened (its history arriving is no news)
const SETTLE = 4000;

// A new message or mention in a room we're not showing: a toast (or a browser notification while the tab is away), unless
// Do Not Disturb or the notifications switch is off. shortcut: the per-room level and mute live in the shown room's
// Notifier only, so a muted background room still toasts; wire them when pf-core's lite session reports them.
function toast(address, v, was, since) {
  if (!was || Date.now() - since < SETTLE || presence() === 'dnd') return;
  if (!core.notifyVm.switches.find((x) => x.key === 'notifyToast')?.on) return;
  if (v.mentions > was.mentions) show({ title: address, body: 'You were mentioned', target: null });
  else if (v.unread > was.unread) show({ title: address, body: 'New message', target: null });
}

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
    opened.set(address, Date.now());
    try {
      open.set(
        address,
        openLite(address, name, room.password ?? '', (v) => {
          if (!open.has(address)) return;
          if (v.refused) return refused.add(address), dropLite(address);
          toast(address, v, lite.rooms[address], opened.get(address));
          lite.rooms[address] = { unread: v.unread, mentions: v.mentions, channels: v.channels }; // channels: those Mark as read can clear (a DM clears when opened)
        })
      );
    } catch {
      refused.add(address); // saved by an older app and not joinable from a browser
    }
  }
}

/** Marks a background room's unread channels read. */
export const markRead = (address) => open.get(address)?.markRead();

/** Ends one room's session before we join that room ourselves (the same name is not let in twice). */
export function dropLite(address) {
  open.get(address)?.leave();
  open.get(address)?.free();
  open.delete(address);
  opened.delete(address);
  delete lite.rooms[address];
}

/** Ends every session (leaving the room, or the page's end). */
export function endLite() {
  syncLite(null, [], '');
}
