/* global jam, $, el, RATE, playable, trackChain, balance, clipGain, bufferOf, songEnd, loopRange, jamStatus, jamFile */
// ---------- the jam room's Export (desktop): the song mixed offline exactly as Web Audio plays it (playable(), the
// same track chain, gains, fades, mute and your solo), then main encodes and saves it (jamFile export: WAV 24/16, MP3
// 320/192; the page never names a path). Stems: a file per track with audio in the range, each at its own gain and pan
// (mute and solo aside), into one folder picked once (exportDir).
// shortcut: the whole range is decoded and rendered in memory (~23 MB a stereo minute); upgrade: render in windows if long songs run out.
const EXPORT_MAX = RATE * 60 * 30; // main's cap (export-file.js MAX)

// The song from sample `from` to `to`: [L, R] Float32Arrays at 48 kHz. Only track `only` (an id) for a stem.
async function mixdown({ from, to, only }, song = jam.song) {
  const play = playable(song), ctx = new OfflineAudioContext(2, Math.max(1, Math.round(to - from)), RATE);
  const on = (t) => (only !== undefined ? t.id === only : !t.mute && (!jam.solo.size || jam.solo.has(t.id)));
  const parts = song.tracks.flatMap((t, i) => (on(t) ? play[i].filter((c) => c.start < to && c.start + c.length > from).map((c) => ({ t, c })) : []));
  const bufs = await Promise.all(parts.map(({ c }) => bufferOf(c))), chains = new Map();
  parts.forEach(({ t, c }, k) => {
    if (!chains.has(t.id)) {
      const ch = trackChain(ctx, ctx.destination);
      ch.gain.channelCount = t.stereo ? 2 : 1;
      ch.gain.gain.value = t.gain;
      balance(t.pan).forEach((v, j) => { [ch.l, ch.r][j].gain.value = v; });
      chains.set(t.id, ch);
    }
    c = { ...c, length: Math.min(c.length, bufs[k].length - c.in) }; // cut at the file's end, as playback does
    const a = Math.max(c.start, from), b = Math.min(c.start + c.length, to);
    if (b <= a) return;
    const src = new AudioBufferSourceNode(ctx, { buffer: bufs[k] });
    src.connect(clipGain(ctx, c, a, -from / RATE)).connect(chains.get(t.id).gain);
    src.start((a - from) / RATE, (c.in + a - c.start) / RATE, (b - a) / RATE);
  });
  const out = await ctx.startRendering();
  return [out.getChannelData(0), out.getChannelData(1)];
}
function peakOf(channels) {
  let m = 0;
  for (const c of channels) for (let i = 0; i < c.length; i++) { const v = Math.abs(c[i]); if (v > m) m = v; }
  return m;
}

$('jam-export').addEventListener('click', () => { $('jam-export-range').value = jam.loop.on ? 'cycle' : 'song'; });
$('jam-export-go').onclick = async () => {
  const song = jam.song;
  if (jam.exporting || !song) return;
  const what = $('jam-export-what').value, format = $('jam-export-format').value, name = song.name || 'Song';
  const { start: from, end: to } = $('jam-export-range').value === 'cycle' ? loopRange() : { start: 0, end: songEnd() };
  const play = playable(song), filled = song.tracks.filter((t, i) => play[i].some((c) => c.start < to && c.start + c.length > from));
  $('jam-export-pop').hidePopover();
  if (!filled.length) return jamStatus('Nothing to export: no takes in that range.');
  if (to - from > EXPORT_MAX) return jamStatus('Export is limited to 30 minutes: export the cycle instead.');
  jam.exporting = true;
  $('jam-export-go').disabled = true;
  try {
    let token, clipped = false;
    if (what === 'stems') {
      const d = await jamFile('exportDir');
      if (d.canceled) return;
      token = d.token;
    }
    const jobs = what === 'stems' ? filled.map((t) => ({ only: t.id, name: `${name} - ${t.name}` })) : [{ name }], saved = [];
    for (const [k, job] of jobs.entries()) {
      const of = jobs.length > 1 ? `stem ${k + 1} of ${jobs.length}: ` : '';
      jamStatus(`Exporting ${of}mixing…`);
      const channels = await mixdown({ from, to, only: job.only }, song);
      clipped ||= peakOf(channels) > 1;
      jamStatus(`Exporting ${of}saving…`);
      const r = await window.pingFloyd.jamFile('export', { name: job.name, format, channels, ...(token && { token }) }, (p) => { // every 10%: a live region reads each change
        const pc = Math.floor(p * 10) * 10;
        if (pc !== job.pc) jamStatus(`Exporting ${of}encoding MP3… ${(job.pc = pc)}%`);
      });
      if (r.canceled) return jamStatus('');
      saved.push(r.saved);
    }
    jamStatus(`${clipped ? 'Export clipped: turn tracks down. ' : ''}Saved ${saved.length > 1 ? `${saved.length} stems` : `“${saved[0]}”`}. `);
    $('jam-status').append(el('button', { type: 'button', className: 'link', textContent: 'Show in folder', onclick: () => jamFile('reveal') }));
  } catch (e) {
    jamStatus(`Export failed: ${e.message}`);
  } finally {
    jam.exporting = false;
    $('jam-export-go').disabled = false;
  }
};
