// {t:'sticker'} on the room server (#623): the names in one storage value, each picture in its own (a welcome carries
// only the names; an app asks for the pictures it shows).
import { LIMITS, limited } from '../shared/rules.ts';
import { stickerChange } from '../shared/stickers.ts';

export const stickerNames = async (room): Promise<string[]> => (await room.ctx.storage.get('stickers')) ?? [];

export async function stickerMessage(room, ws, me, msg) {
  const names = await stickerNames(room);
  if (msg.do === 'get') {
    // shortcut: over the ration the ask is dropped, and the app asks again only after a reconnect
    if (!names.includes(msg.name) || limited((room.stickerTimes ??= new Map()), me.ip, LIMITS.stickerGet)) return;
    return room.send(ws, { t: 'sticker', name: msg.name, pic: await room.ctx.storage.get(`sticker:${msg.name}`) });
  }
  const error = limited((room.emojiTimes ??= new Map()), me.ip, LIMITS.emoji);
  const change: ReturnType<typeof stickerChange> = error ? { error } : stickerChange(names, msg, me);
  if (change.error) return room.send(ws, { t: 'notice', text: change.error });
  if (change.pic) await room.ctx.storage.put(`sticker:${change.name}`, change.pic);
  else await room.ctx.storage.delete(`sticker:${change.name}`);
  await room.ctx.storage.put('stickers', change.names);
  for (const m of room.members()) room.send(m.ws, { t: 'stickers', stickers: change.names });
}
