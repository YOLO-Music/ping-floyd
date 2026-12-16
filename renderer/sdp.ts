// the page's first script (host.test.js requires this file: no document there): style.css keeps macOS's own auto-hiding scrollbars (styling any turns them off); popOut copies it
const MAC = /Mac/.test(globalThis.navigator?.platform); // the page's one test for macOS (its keys, pf-host's driver, its permission hints)
globalThis.document?.documentElement.classList.toggle('mac', MAC);

// Edits a remote SDP so our Opus encoder sends stereo at a constant rate (up to 510 kbps) in 10 ms packets.
// The receiver's SDP tells the sender what it accepts, so we "ask" on the remote's behalf.
// Our own offer/answer gets it too (rtc.setLocal): Chrome's Opus decoder plays stereo only when our local SDP says stereo=1.
// Every Opus line must get identical params (mic + shared audio are bundled; a mismatch fails negotiation).
function mungeOpus(sdp = '') {
  const pt = sdp.match(/a=rtpmap:(\d+) opus\/48000\/2/i)?.[1];
  if (!pt) return sdp;
  return sdp.replace(/a=ptime:\d+\r\n/g, '').replace(new RegExp(`(a=fmtp:${pt} )([^\\r\\n]*)`, 'g'), (_, head: string, params: string) => {
    const set = new Map(
      params
        .split(';')
        .filter(Boolean)
        .map((p) => p.split('=') as [string, string])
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
// stream (owner: never per strip, never by the network; except #747's back-off under upload strain, which cuts the
// instrument, share and camera senders for a while, never the voice): the voice track carrying speech, or music (musicOnMic: a DAW
// or app strip, or Stereo by hand), and the instrument track. Only the encoder's rate changes: echo cancelling and
// noise suppression stay as set. The SDP asks stereo on every Opus line (BUNDLE), so a mono voice still costs the
// stereo rate.
type Quality = 'max' | 'high' | 'saver';
const QUALITY: Record<Quality, { speech: number; music: number; instrument: number; name: string; label: string }> = {
  max: { speech: 128000, music: 510000, instrument: 510000, name: 'Max', label: 'Max: speech 128 kbps (already sounds like the original), music and instruments 510 kbps' },
  high: { speech: 96000, music: 320000, instrument: 320000, name: 'High', label: 'High: speech 96 kbps, music and instruments 320 kbps' },
  saver: { speech: 64000, music: 128000, instrument: 128000, name: 'Data saver', label: 'Data saver: speech 64 kbps, music and instruments 128 kbps' }
};
// The voice track's rate: music's when music rides on it, or with Max everything (speech at the music rate too)
const micRate = (quality: Quality, music: boolean, maxAll: boolean) => QUALITY[quality][music || maxAll ? 'music' : 'speech'];
// Is audio to a friend losing packets? polls: one per friend every 2 s, { lost: 0–1, remote-inbound-rtp fractionLost }.
// Sustained = the last 5 (10 s) each lost over 5% (the loss may be on their side, so the hint says "try", never switches).
// shortcut: the threshold is picked, not measured on a real weak line; tune it if the hint shows on good lines.
const struggling = (polls: { lost: number }[]) => polls.length >= 5 && polls.slice(-5).every((p) => p.lost > 0.05);

// A friend's connection bars (voice.js), from our side's numbers in the latency poll (rtc.js latency): 3 good, 2 so-so, 1 bad.
// ms: the one-way delay estimate; loss: 0–1 of their packets lost over the last ~4 s; jitter: ms.
// shortcut: thresholds picked (~40 ms is the floor on one computer, Opus FEC hides a little loss), not measured on bad lines.
const qualityOf = ({ ms, loss, jitter }: { ms: number; loss: number; jitter: number }) => (ms > 150 || loss > 0.05 || jitter > 30 ? 1 : ms > 80 || loss > 0.01 || jitter > 10 ? 2 : 3);
// loss over a window of inbound-rtp totals {lost, got} (oldest, newest): lost / expected (packetsLost can fall: duplicates)
type Count = { lost: number; got: number };
const lossOf = (a: Count, b: Count) => {
  const lost = Math.max(0, b.lost - a.lost),
    n = lost + b.got - a.got;
  return n > 0 ? lost / n : 0;
};
// path, half, buffer (#747, from statsOf): Direct (host) or Relayed, and the delay's parts (rtc.js latency)
const qualityText = ({ ms, loss, jitter, path, half, buffer }: { ms: number; loss: number; jitter: number; path?: string | null; half?: number; buffer?: number }) =>
  `${path ? `${path} · ` : ''}${ms} ms${path ? ` (RTT/2 ${half} + buffer ${buffer} + packet 10)` : ''} · ${(loss * 100).toFixed(1)}% loss · ${Math.round(jitter)} ms jitter`;

// One getStats() report's numbers for the latency poll (#747): the nominated pair's round trip (s) and the link's
// estimate of what we can send (bps), Direct (host: both ends on a LAN; srflx: through a NAT) or Relayed (TURN), the
// worst loss friends report on our audio (0–1), and their voice's inbound-rtp (the mic is negotiated first: lowest mid).
// The pair: the transport's selected one, else the nominated one (an older browser)
function statsOf(stats: RTCStatsReport) {
  let pair: RTCIceCandidatePairStats | null = null,
    sel: RTCIceCandidatePairStats | null = null,
    mic: RTCInboundRtpStreamStats | null = null,
    lost = 0;
  for (const r of stats.values()) {
    if (r.type === 'transport' && r.selectedCandidatePairId) sel = stats.get(r.selectedCandidatePairId);
    if (r.type === 'candidate-pair' && r.nominated && r.currentRoundTripTime != null) pair = r;
    if (r.type === 'remote-inbound-rtp' && r.kind === 'audio') lost = Math.max(lost, r.fractionLost ?? 0);
    if (r.type === 'inbound-rtp' && r.kind === 'audio' && (!mic || Number(r.mid) < Number(mic.mid))) mic = r;
  }
  if (sel?.currentRoundTripTime != null) pair = sel; // the pair in use: after a network change an old one may still say nominated
  const ends = pair ? [pair.localCandidateId, pair.remoteCandidateId].map((id) => stats.get(id)?.candidateType) : [];
  // prflx (learned from the checks) reads as host: mostly a LAN friend's hidden (mDNS) address; through a NAT the srflx shows
  const path = !pair ? null : ends.includes('relay') ? 'Relayed' : `Direct (${ends.includes('srflx') ? 'srflx' : 'host'})`;
  return { rtt: pair?.currentRoundTripTime ?? null, out: pair?.availableOutgoingBitrate ?? null, path, lost, mic };
}

// Upload strain (#747): a rate cut by the back-off level (halved per level), never under its floor
const cut = (bps: number, level: number, floor: number) => Math.max(floor, Math.round(bps / 2 ** level));
// The instrument, share and camera senders' back-off per friend, once per 2 s poll; the voice is never cut. Up a level (max 3)
// when the link's estimate (out) is falling and under 0.8 of what our audio must send at this level (need(level): Opus
// is CBR here, it can't adapt by itself), or the round trip climbs 80 ms over its best (a queue filling); down one
// after 5 calm polls (10 s). Falling, not just low: the estimate starts low and climbs with what is sent, so a low one
// alone would trip every call's start and then hold itself down. best creeps up 5 ms a poll, so a new route's longer
// trip becomes the baseline within a minute or so. The round trip also climbs with the friend's own queue: their app
// backs off its side the same way; ours costs only a while of lower instrument and video rates.
// shortcut: 0.8, 80 ms, 5 ms and 10 s are picked, not measured on a bad line; tune them from the debug log's numbers.
type Back = { level: number; calm: number; best: number | null; out: number | null };
function backoff({ level = 0, calm = 0, best = null, out: was = null }: Partial<Back> = {}, { out, need, rtt }: { out: number | null; need: (level: number) => number; rtt: number | null }): Back {
  if (rtt != null) best = Math.min(rtt, (best ?? rtt) + 0.005);
  const falling = out != null && was != null && out < was && out < need(level) * 0.8;
  if ((rtt != null && best != null && rtt - best > 0.08) || falling) return { level: Math.min(3, level + 1), calm: 0, best, out };
  if (level && ++calm >= 5) return { level: level - 1, calm: 0, best, out };
  return { level, calm: level ? calm : 0, best, out };
}

export { mungeOpus, micRate, QUALITY, lossOf, MAC, qualityText, qualityOf, struggling, statsOf, cut, backoff };
