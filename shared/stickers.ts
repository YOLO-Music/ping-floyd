// Room stickers (#623): small pictures admins add, sent as their own message `[sticker: name]` (a plain text, so older apps
// show that). crates/pf-relay/src/rules/chat/stickers.rs is the same in Rust.
import { plain } from './rules.ts';

export const STICKER_MAX = 30; // per room
// A room server's socket message at most: a sticker's data: URL is up to ~350k characters (today's host, which has no
// stickers, keeps rules.ts MESSAGE_MAX).
export const STICKER_MESSAGE_MAX = 384 * 1024;
export const STICKER_BYTES = 256 * 1024;
const SIDE = 320;
const PIC = /^data:image\/(png|gif|webp);base64,([A-Za-z0-9+/]+={0,2})$/;

// a PNG's, GIF's or WebP's own width and height, from its header bytes; null when it is not the kind it says
function sizeOf(kind: string, b64: string): [number, number] | null {
  const s = atob(b64.slice(0, 44)); // 33 bytes: the furthest a header here reads is 30
  const at = (i: number, n: number) => [...s.slice(i, i + n)].reduce((v, c, k) => v + c.charCodeAt(0) * 256 ** k, 0); // little-endian
  const be = (i: number) => [...s.slice(i, i + 4)].reduce((v, c) => v * 256 + c.charCodeAt(0), 0);
  if (s.length < 30) return null;
  if (kind === 'png') return s.startsWith('\x89PNG\r\n\x1a\n') && s.slice(12, 16) === 'IHDR' ? [be(16), be(20)] : null;
  if (kind === 'gif') return s.startsWith('GIF89a') || s.startsWith('GIF87a') ? [at(6, 2), at(8, 2)] : null;
  if (s.slice(0, 4) !== 'RIFF' || s.slice(8, 12) !== 'WEBP') return null;
  const chunk = s.slice(12, 16);
  if (chunk === 'VP8X') return [at(24, 3) + 1, at(27, 3) + 1];
  if (chunk === 'VP8L') return s[20] === '/' ? [(at(21, 4) & 0x3fff) + 1, ((at(21, 4) >>> 14) & 0x3fff) + 1] : null;
  return chunk === 'VP8 ' ? [at(26, 2) & 0x3fff, at(28, 2) & 0x3fff] : null;
}

export function stickerPic(pic: unknown): string | null {
  if (typeof pic !== 'string' || pic.length > Math.ceil(STICKER_BYTES / 3) * 4 + 32) return null;
  const m = PIC.exec(pic);
  if (!m || (m[2].length * 3) / 4 - (m[2].match(/=*$/)![0].length) > STICKER_BYTES) return null;
  const size = sizeOf(m[1], m[2]);
  return size && size.every((n) => n > 0 && n <= SIDE) ? pic : null;
}

// { t: 'sticker', do: 'add'|'remove', name, pic? } by an admin: { names } the new list (and the pic to keep), or { error }
export function stickerChange(names: string[], msg: any, me: { admin?: boolean }): { error?: string; names?: string[]; name?: string; pic?: string } {
  if (!me.admin) return { error: 'Only room admins can change the room stickers.' };
  const name = plain(msg.name, 32),
    has = names.includes(name);
  if (msg.do === 'remove') return has ? { names: names.filter((n) => n !== name), name } : { error: `There's no sticker ${name}.` };
  if (msg.do !== 'add') return { error: 'Unknown sticker change.' };
  const pic = /^[a-z0-9_]{2,32}$/.test(name) && stickerPic(msg.pic);
  if (!pic) return { error: 'A sticker is a PNG, WebP or GIF up to 320 px and 256 KB, named with 2–32 letters, numbers or _.' };
  if (has) return { error: `The sticker ${name} already exists.` };
  if (names.length >= STICKER_MAX) return { error: `A room can have ${STICKER_MAX} stickers. Remove one first.` };
  return { names: [...names, name], name, pic };
}
