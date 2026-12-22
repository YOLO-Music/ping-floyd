// Seconds of audio in a take's file, read from its header before the decoder spends the memory: exact for WAV and
// FLAC, else the shortest it can be (320 kbps, 40,000 bytes a second).
export function takeSeconds(buf) {
  const v = new DataView(buf);
  const tag = (at) => (at + 4 <= v.byteLength ? String.fromCharCode(...new Uint8Array(buf, at, 4)) : '');
  if (tag(0) === 'fLaC' && v.byteLength >= 26) {
    const rate = v.getUint32(18) >>> 12;
    const frames = (v.getUint8(21) & 15) * 2 ** 32 + v.getUint32(22);
    if (rate && frames) return frames / rate;
  }
  if (tag(0) === 'RIFF' && tag(8) === 'WAVE') {
    let perSecond = 0;
    for (let at = 12; at + 8 <= v.byteLength; ) {
      const size = v.getUint32(at + 4, true);
      if (tag(at) === 'fmt ' && at + 20 <= v.byteLength) perSecond = v.getUint32(at + 16, true);
      if (tag(at) === 'data' && perSecond) return Math.min(size, v.byteLength - at - 8) / perSecond;
      at += 8 + size + (size & 1);
    }
  }
  return v.byteLength / 40000;
}
