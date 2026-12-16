// the page's first script (host.test.js requires this file: no document there): style.css keeps macOS's own auto-hiding scrollbars (styling any turns them off); popOut copies it
const MAC = /Mac/.test(globalThis.navigator?.platform); // the page's one test for macOS (its keys, pf-host's driver, its permission hints)
globalThis.document?.documentElement.classList.toggle('mac', MAC);

// Edits a remote SDP so our Opus encoder sends stereo at a constant rate (up to 510 kbps) in 10 ms packets.
// The receiver's SDP tells the sender what it accepts, so we "ask" on the remote's behalf.
// Our own offer/answer gets it too (rtc.setLocal): Chrome's Opus decoder plays stereo only when our local SDP says stereo=1.
// Every Opus line must get identical params (mic + shared audio are bundled; a mismatch fails negotiation).
function mungeOpus(sdp) {
  const pt = sdp.match(/a=rtpmap:(\d+) opus\/48000\/2/i)?.[1];
  if (!pt) return sdp;
  return sdp.replace(/a=ptime:\d+\r\n/g, '').replace(new RegExp(`(a=fmtp:${pt} )([^\\r\\n]*)`, 'g'), (_, head, params) => {
    const set = new Map(
      params
        .split(';')
        .filter(Boolean)
        .map((p) => p.split('='))
    );
    // cbr=1: Opus sends exactly the sender's maxBitrate (owner: "I don't want bitrate to auto adjust"); its default VBR
    // drifted with the sound and with reported loss (measured: 510 down to ~360 kbps over 60 s at 5% loss)
    for (const [k, v] of [
      ['useinbandfec', '1'],
      ['stereo', '1'],
      ['sprop-stereo', '1'],
      ['maxaveragebitrate', '510000'],
      ['cbr', '1']
    ])
      set.set(k, v);
    // 10 ms frames instead of the default 20 ms: 10 ms less delay, more packets
    return head + [...set].map(([k, v]) => `${k}=${v}`).join(';') + '\r\na=ptime:10';
  });
}

// Audio quality (owner: a choice per device, Max by default): each track's Opus ceiling in bps, set by what's in the
// stream (owner: never per strip, never by the network): the voice track carrying speech, or music (musicOnMic: a DAW
// or app strip, or Stereo by hand), and the instrument track. Only the encoder's rate changes: echo cancelling and
// noise suppression stay as set. The SDP asks stereo on every Opus line (BUNDLE), so a mono voice still costs the
// stereo rate.
const QUALITY = {
  max: { speech: 128000, music: 510000, instrument: 510000, name: 'Max', label: 'Max: speech 128 kbps (already sounds like the original), music and instruments 510 kbps' },
  high: { speech: 96000, music: 320000, instrument: 320000, name: 'High', label: 'High: speech 96 kbps, music and instruments 320 kbps' },
  saver: { speech: 64000, music: 128000, instrument: 128000, name: 'Data saver', label: 'Data saver: speech 64 kbps, music and instruments 128 kbps' }
};
// The voice track's rate: music's when music rides on it, or with Max everything (speech at the music rate too)
const micRate = (quality, music, maxAll) => QUALITY[quality][music || maxAll ? 'music' : 'speech'];
// Is audio to a friend losing packets? polls: one per friend every 2 s, { lost: 0–1, remote-inbound-rtp fractionLost }.
// Sustained = the last 5 (10 s) each lost over 5% (the loss may be on their side, so the hint says "try", never switches).
// shortcut: the threshold is picked, not measured on a real weak line; tune it if the hint shows on good lines.
const struggling = (polls) => polls.length >= 5 && polls.slice(-5).every((p) => p.lost > 0.05);

// A friend's connection bars (voice.js), from our side's numbers in the latency poll (rtc.js latency): 3 good, 2 so-so, 1 bad.
// ms: the one-way delay estimate; loss: 0–1 of their packets lost over the last ~4 s; jitter: ms.
// shortcut: thresholds picked (~40 ms is the floor on one computer, Opus FEC hides a little loss), not measured on bad lines.
const qualityOf = ({ ms, loss, jitter }) => (ms > 150 || loss > 0.05 || jitter > 30 ? 1 : ms > 80 || loss > 0.01 || jitter > 10 ? 2 : 3);
// loss over a window of inbound-rtp totals {lost, got} (oldest, newest): lost / expected (packetsLost can fall: duplicates)
const lossOf = (a, b) => {
  const lost = Math.max(0, b.lost - a.lost),
    n = lost + b.got - a.got;
  return n > 0 ? lost / n : 0;
};
const qualityText = ({ ms, loss, jitter }) => `${ms} ms · ${(loss * 100).toFixed(1)}% loss · ${Math.round(jitter)} ms jitter`;

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ MAC: { get: () => MAC }, qualityOf: { get: () => qualityOf }, mungeOpus: { get: () => mungeOpus } }).forEach(
  ([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true })
);
export { mungeOpus, micRate, QUALITY, lossOf, MAC, qualityText, qualityOf, struggling };
