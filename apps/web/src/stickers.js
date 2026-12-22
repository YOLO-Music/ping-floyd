// Stickers (#623): which messages are one (pf-core chat/sticker.rs), and a room sticker's picture, asked for once.
import { send } from './core.svelte.js';

const ROOM = /^\[sticker: ([a-z0-9_]{2,32})\]$/;
// { name } of a room sticker the room has, { src } of a KLIPY one, or null (an ordinary message)
export function stickerOf(m, have) {
  if (m.file || m.image || m.riff || m.poll) return null;
  const name = ROOM.exec(m.text)?.[1];
  if (name) return have?.find((s) => s.name === name) ?? null;
  return /^https:\/\/static\.klipy\.com\/ii\/\S*[?&]st=1(&\S*)?$/.test(m.text) ? { src: m.text } : null;
}
export function askSticker(node, s) {
  const ask = (s) => s && !s.src && !s.pic && send('sticker', { do: 'get', name: s.name });
  ask(s);
  return { update: ask };
}
