// the page's first script (host.test.js requires this file: no document there): style.css keeps macOS's own auto-hiding scrollbars (styling any turns them off); popOut copies it
globalThis.document?.documentElement.classList.toggle('mac', /Mac/.test(navigator.platform));

// Edits a remote SDP so our Opus encoder sends stereo at up to 510 kbps in 10 ms packets.
// The receiver's SDP tells the sender what it accepts, so we "ask" on the remote's behalf.
// Every Opus line must get identical params (mic + shared audio are bundled; a mismatch fails negotiation).
function mungeOpus(sdp) {
  const pt = sdp.match(/a=rtpmap:(\d+) opus\/48000\/2/i)?.[1];
  if (!pt) return sdp;
  return sdp.replace(/a=ptime:\d+\r\n/g, '').replace(new RegExp(`(a=fmtp:${pt} )([^\\r\\n]*)`, 'g'), (_, head, params) => {
    const set = new Map(params.split(';').filter(Boolean).map((p) => p.split('=')));
    for (const [k, v] of [['useinbandfec', '1'], ['stereo', '1'], ['sprop-stereo', '1'], ['maxaveragebitrate', '510000']]) set.set(k, v);
    // 10 ms frames instead of the default 20 ms: 10 ms less delay, more packets
    return head + [...set].map(([k, v]) => `${k}=${v}`).join(';') + '\r\na=ptime:10';
  });
}

// Audio quality (owner: a choice per device, Max by default): each track's Opus ceiling in bps. Only the encoder's rate
// changes: channels follow the track (a lone voice mic stays mono) and echo cancelling and noise suppression stay as set.
// WebRTC's congestion control still sends less under loss, so Max is safe on a good line.
const QUALITY = {
  max: { voice: 510000, instrument: 510000, label: 'Max' },
  high: { voice: 128000, instrument: 320000, label: 'High' },
  saver: { voice: 64000, instrument: 128000, label: 'Data saver' },
};
// Is your upload struggling? polls: one per friend every 2 s, { lost: 0–1 (remote-inbound-rtp fractionLost), avail:
// bps (candidate-pair availableOutgoingBitrate) or null, need: what the chosen quality asks for }. Sustained = the last
// 5 (10 s) each lost over 5% or had under half the upload asked for (the estimate ramps up from ~300 kbps, so half).
// shortcut: thresholds picked, not measured on a real weak line; tune them if the hint shows on good lines.
const struggling = (polls) => polls.length >= 5 && polls.slice(-5).every((p) => p.lost > 0.05 || (p.avail != null && p.avail < p.need / 2));

if (typeof module !== 'undefined') module.exports = { mungeOpus, QUALITY, struggling };
