// A picture as a room emoji: the room takes a PNG or GIF of at most 8192 characters as a data URL. A small GIF goes as it
// is (it may move); anything else is drawn smaller until its PNG fits. Throws in words the page can show.
const MAX = 8192;
export async function emojiPic(file) {
  if (file.type === 'image/gif' && file.size <= 6000) {
    const bytes = new Uint8Array(await file.arrayBuffer());
    return `data:image/gif;base64,${btoa(String.fromCharCode(...bytes))}`;
  }
  let img;
  try {
    img = await createImageBitmap(file);
  } catch {
    throw new Error("That isn't a picture this browser can read.");
  }
  if (typeof OffscreenCanvas === 'undefined') throw new Error("This browser can't resize pictures: use a GIF under 6 KB.");
  for (const size of [64, 48, 32, 24]) {
    const c = new OffscreenCanvas(size, size);
    const k = Math.min(size / img.width, size / img.height);
    c.getContext('2d').drawImage(img, (size - img.width * k) / 2, (size - img.height * k) / 2, img.width * k, img.height * k);
    const blob = await c.convertToBlob({ type: 'image/png' });
    const url = await new Promise((r) => Object.assign(new FileReader(), { onload() { r(this.result); } }).readAsDataURL(blob));
    if (url.length <= MAX) return url;
  }
  throw new Error('That picture is too detailed for an emoji.');
}
