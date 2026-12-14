// the page's first script (host.test.js requires this file: no document there): style.css keeps macOS's own auto-hiding scrollbars (styling any turns them off); popOut copies it
globalThis.document?.documentElement.classList.toggle('mac', /Mac/.test(navigator.platform));

// Edits a remote SDP so our Opus encoder sends stereo at up to 510 kbps in 10 ms packets.
// The receiver's SDP tells the sender what it accepts, so we "ask" on the remote's behalf.
// Our own offer/answer gets it too (rtc.setLocal): Chrome's Opus decoder plays stereo only when our local SDP says stereo=1.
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

if (typeof module !== 'undefined') module.exports = { mungeOpus };
