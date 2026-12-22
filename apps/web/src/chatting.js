// What every chat box and list does: the channel's (Chat.svelte) and the song's (Song.svelte).
import { send } from './core.svelte.js';

/** "Typing" goes to the room at most every 3 s while you type; a / command is no message. */
export function typer() {
  let at = 0;
  return (channel, value) => {
    if (value.startsWith('/') || Date.now() - at < 3000) return;
    at = Date.now();
    send('typing', { channel });
  };
}

/** Reads a chat on sight, except one just marked unread: that stays until it's read elsewhere or you leave it. */
export function reader() {
  let held = '';
  let was = {};
  return {
    hold: (name) => (held = name),
    leave: () => (held = ''),
    see({ name, unread }) {
      if (held !== name || (was.name === name && was.unread && !unread)) held = '';
      was = { name, unread };
      if (unread && !held) send('markRead', { channel: name });
    }
  };
}
