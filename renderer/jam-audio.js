// The jam room's sound helpers that need no browser (unit-tested in host.test.js): an Ogg Opus muxer for the
// packets WebCodecs' AudioEncoder makes, a 16-bit WAV writer (the fallback), the recorder's chunks put back in place,
// waveform peaks, and finding the calibration clicks in a recording.
const JamAudio = (() => {
  // Ogg's CRC-32: polynomial 0x04c11db7, not reflected, starting at 0
  const CRC = new Uint32Array(256).map((_, i) => {
    let r = i << 24;
    for (let k = 0; k < 8; k++) r = r & 0x80000000 ? (r << 1) ^ 0x04c11db7 : r << 1;
    return r >>> 0;
  });
  const crc = (bytes) => { let c = 0; for (const b of bytes) c = ((c << 8) ^ CRC[((c >>> 24) ^ b) & 255]) >>> 0; return c; };
  const ascii = (s) => Uint8Array.from(s, (ch) => ch.charCodeAt(0));
  const concat = (parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    parts.reduce((at, p) => { out.set(p, at); return at + p.length; }, 0);
    return out;
  };
  // One Ogg page holding whole packets. flags: 2 first page, 4 last page.
  function page(packets, { serial, seq, granule, flags }) {
    const lacing = [];
    for (const p of packets) { let n = p.length; for (; n >= 255; n -= 255) lacing.push(255); lacing.push(n); }
    const head = new Uint8Array(27 + lacing.length);
    const v = new DataView(head.buffer);
    head.set(ascii('OggS'));
    head[5] = flags;
    v.setBigInt64(6, BigInt(granule), true);
    v.setUint32(14, serial, true);
    v.setUint32(18, seq, true);
    head[26] = lacing.length;
    head.set(lacing, 27);
    const out = concat([head, ...packets]);
    new DataView(out.buffer).setUint32(22, crc(out), true);
    return out;
  }
  // packets: [{ data: Uint8Array, samples (at 48 kHz) }] from AudioEncoder; samples: the recording's real length (the
  // encoder pads the last packet; the last granule trims it). head: the encoder's OpusHead (its pre-skip), if it gave one.
  function oggOpus(packets, { channels, samples, head }) {
    if (!(head?.length >= 19 && String.fromCharCode(...head.subarray(0, 8)) === 'OpusHead')) {
      head = new Uint8Array(19);
      const v = new DataView(head.buffer);
      head.set(ascii('OpusHead'));
      head[8] = 1; // version
      head[9] = channels;
      v.setUint16(10, 312, true); // libopus' lookahead at 48 kHz
      v.setUint32(12, 48000, true);
    }
    const preskip = new DataView(head.buffer, head.byteOffset).getUint16(10, true);
    const vendor = ascii('ping-floyd');
    const tags = new Uint8Array(8 + 4 + vendor.length + 4);
    tags.set(ascii('OpusTags'));
    new DataView(tags.buffer).setUint32(8, vendor.length, true);
    tags.set(vendor, 12);
    const serial = (Math.random() * 2 ** 32) >>> 0;
    const pages = [page([head], { serial, seq: 0, granule: 0, flags: 2 }), page([tags], { serial, seq: 1, granule: 0, flags: 0 })];
    const end = preskip + samples;
    let granule = 0; // a page's granule counts every sample of its packets, pre-skip included (RFC 7845 §4)
    for (let i = 0; i < packets.length;) {
      const batch = [];
      let segments = 0;
      while (i < packets.length && batch.length < 50 && segments + Math.floor(packets[i].data.length / 255) + 1 <= 255) {
        segments += Math.floor(packets[i].data.length / 255) + 1;
        granule += packets[i].samples;
        batch.push(packets[i++].data);
      }
      const last = i === packets.length;
      pages.push(page(batch, { serial, seq: pages.length, granule: last ? end : Math.min(granule, end), flags: last ? 4 : 0 }));
    }
    return concat(pages);
  }
  // chans: Float32Array per channel -> a 16-bit PCM WAV file
  function wav(chans, rate) {
    const n = chans[0].length, c = chans.length;
    const out = new Uint8Array(44 + n * c * 2);
    const v = new DataView(out.buffer);
    out.set(ascii('RIFF'));
    v.setUint32(4, 36 + n * c * 2, true);
    out.set(ascii('WAVEfmt '), 8);
    v.setUint32(16, 16, true);
    v.setUint16(20, 1, true); // PCM
    v.setUint16(22, c, true);
    v.setUint32(24, rate, true);
    v.setUint32(28, rate * c * 2, true);
    v.setUint16(32, c * 2, true);
    v.setUint16(34, 16, true);
    out.set(ascii('data'), 36);
    v.setUint32(40, n * c * 2, true);
    for (let i = 0, at = 44; i < n; i++) for (let k = 0; k < c; k++, at += 2) v.setInt16(at, Math.max(-1, Math.min(1, chans[k][i])) * 32767, true);
    return out;
  }
  // The recorder worklet's chunks ({ frame, data: [Float32Array per channel] }) -> each channel from frame `from` to `to`
  // (exact sample positions on the AudioContext's clock; gaps stay silent)
  function assemble(chunks, from, to, channels = 2) {
    const out = Array.from({ length: channels }, () => new Float32Array(Math.max(0, to - from)));
    for (const { frame, data } of chunks) {
      const a = Math.max(from, frame), b = Math.min(to, frame + data[0].length);
      if (b > a) out.forEach((o, k) => o.set((data[k] ?? data[0]).subarray(a - frame, b - frame), a - from));
    }
    return out;
  }
  // Loudest sample per 1/perSecond s, over all channels: the waveform, drawn at any zoom
  function peaks(chans, rate, perSecond = 200) {
    const step = rate / perSecond;
    const out = new Float32Array(Math.ceil(chans[0].length / step));
    for (const c of chans) for (let i = 0; i < c.length; i++) { const j = Math.floor(i / step), a = Math.abs(c[i]); if (a > out[j]) out[j] = a; }
    return out;
  }
  // Calibration: clicks were played at frames `clicks`; rec (one channel) starts at frame `start`. Each click's onset is
  // the first sample past half the loudest one in the 400 ms after it, if that stands well above the noise just before.
  // Returns the round trip in seconds (the median), or null when the clicks weren't heard clearly and alike.
  function clickDelay(rec, start, clicks, rate) {
    const delays = [];
    for (const f of clicks) {
      const from = f - start, to = Math.min(rec.length, from + Math.round(rate * 0.4));
      if (from < 0 || to <= from) continue;
      let peak = 0, noise = 0;
      for (let i = from; i < to; i++) peak = Math.max(peak, Math.abs(rec[i]));
      for (let i = Math.max(0, from - Math.round(rate * 0.05)); i < from; i++) noise = Math.max(noise, Math.abs(rec[i]));
      if (peak < 0.01 || peak < noise * 4) continue;
      let i = from;
      while (Math.abs(rec[i]) < peak / 2) i++;
      delays.push((i - from) / rate);
    }
    delays.sort((a, b) => a - b);
    const median = delays[Math.floor(delays.length / 2)];
    // most clicks must agree within 2 ms: otherwise it heard an echo or noise, not the click
    return delays.filter((d) => Math.abs(d - median) <= 0.002).length >= Math.ceil(clicks.length * 0.6) ? median : null;
  }
  return { crc, oggOpus, wav, assemble, peaks, clickDelay };
})();

if (typeof module !== 'undefined') module.exports = JamAudio;
