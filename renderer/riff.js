// Riffs: up to a minute of your own mix (what friends hear) recorded into chat, and an inline player for riffs and for
// audio files shared in chat. A classic script sharing app.js's globals (index.html's order; load-time code uses only
// earlier files; jam.js's roomAsk, httpBase and fetchBlob only in callbacks).
// ---------- riffs: the server side is rules.js riffChange/riffAdd (a jam upload ticket, then the bytes over HTTP post
// the chat message); its audio is a jam blob, downloaded with the member key like a take.
import './files.js';
import { rtc } from './rtc.js';
import { el, setIcon, state, $, setPressed } from './app.js';
import { clock } from './native-strip.js';
import { routeOutput } from './mixer.js';
import { notice } from './admin.js';
import { unBidi, FILE_LINE, sharedFiles, downloadFile } from './files.js';
import { fetchBlob, roomAsk, httpBase } from './jam.js';
const { SECONDS: RIFF_SECONDS, PEAKS: RIFF_PEAKS } = rules.RIFF;
const AUDIO_FILE = /\.(mp3|wav|ogg|oga|opus|flac|m4a|aac|aiff?|webm)$/i; // a file in chat that gets the player
// n peaks (0-1, two decimals) of 1-2 channels: each slice's largest sample of either channel
function riffPeaks(channels, n = RIFF_PEAKS) {
  const len = channels[0].length,
    out = [];
  for (let i = 0; i < n; i++) {
    let p = 0;
    for (const c of channels) for (let j = Math.floor((i * len) / n), end = Math.floor(((i + 1) * len) / n); j < end; j++) p = Math.max(p, Math.abs(c[j]));
    out.push(Math.round(Math.min(1, p) * 100) / 100);
  }
  return out;
}

// ---------- the player: play/pause, the waveform (a click or the arrow keys seek), the time. One plays at a time;
// Deafen pauses it. load(): the audio as a Blob, or null (it failed and said why; a click tries again).
let riffNow = null; // the <audio> playing
const riffUrls = new Map(); // blob or file id -> { url, size, peaks? }: a redrawn chat doesn't download (or decode) again
const RIFF_URLS_MAX = 200e6; // shared files may be big: past this the oldest URLs go (not the one playing)
function keepUrl(key, blob, peaks) {
  riffUrls.set(key, { url: URL.createObjectURL(blob), size: blob.size, peaks });
  let total = [...riffUrls.values()].reduce((n, u) => n + u.size, 0);
  for (const [k, u] of riffUrls) {
    if (total <= RIFF_URLS_MAX) break;
    if (k === key || riffNow?.src === u.url) continue;
    URL.revokeObjectURL(u.url); // a player still holding it loads again on its next play (ready() sees it gone)
    riffUrls.delete(k);
    total -= u.size;
  }
}
/** @param {{ key: string, name: string, length?: number, peaks?: number[], load: () => Promise<any> }} opts */
function audioPlayer({ key, name, length = 0, peaks, load }) {
  const play = el('button', { type: 'button', className: 'riff-play' });
  const wave = el('canvas', { className: 'riff-wave', tabIndex: 0, height: 32 });
  wave.setAttribute('role', 'slider');
  wave.setAttribute('aria-label', `Seek ${name}`);
  wave.setAttribute('aria-valuemin', 0);
  const time = el('span', { className: 'riff-time' });
  const box = el('div', { className: 'riff' }, play, wave, time);
  let audio = null,
    loading = null,
    icon = '',
    colors = null; // colors: --played, --unplayed, read once per play
  peaks ??= riffUrls.get(key)?.peaks;
  const dur = () => (Number.isFinite(audio?.duration) ? audio.duration : length);
  const paint = () => {
    const at = audio?.currentTime ?? 0,
      d = dur() || 1,
      on = audio && !audio.paused ? 'Pause' : 'Play';
    if (icon !== on) setIcon(play, (icon = on) === 'Pause' ? 'pause' : 'play', `${on} ${name}`);
    const text = `${clock(at)} / ${clock(dur())}`;
    if (time.textContent !== text) time.textContent = text;
    wave.setAttribute('aria-valuemax', Math.round(dur()));
    wave.setAttribute('aria-valuenow', Math.round(at));
    wave.setAttribute('aria-valuetext', `${clock(at)} of ${clock(dur())}`);
    const w = Math.round((wave.clientWidth || 200) * devicePixelRatio),
      h = Math.round(32 * devicePixelRatio);
    if (wave.width !== w || wave.height !== h) Object.assign(wave, { width: w, height: h });
    const css = !colors && getComputedStyle(box),
      [played, unplayed] = colors ?? ['--played', '--unplayed'].map((v) => css.getPropertyValue(v));
    if (!colors && box.isConnected) colors = [played, unplayed];
    const g = wave.getContext('2d'),
      p = peaks?.length ? peaks : [0];
    g.clearRect(0, 0, w, h);
    const top = Math.max(0.1, ...p); // a quiet riff still shows its shape; silence stays flat
    const bar = w / p.length;
    p.forEach((v, i) => {
      g.fillStyle = (i + 0.5) / p.length <= at / d ? played : unplayed;
      const bh = Math.max(devicePixelRatio, (v / top) * h);
      g.fillRect(i * bar, (h - bh) / 2, Math.max(1, bar - devicePixelRatio), bh);
    });
  };
  const frames = () => {
    paint();
    if (audio && !audio.paused) requestAnimationFrame(frames);
  };
  const ready = () => {
    if (audio && !riffUrls.has(key)) loading = null; // its URL was let go (keepUrl): load it again
    return (loading ??= (async () => {
      if (!riffUrls.has(key)) {
        const blob = await load();
        if (!blob) return (loading = null);
        if (!peaks?.length && blob.size < 50e6) {
          // a shared file: its waveform from the audio
          // decoded at 3 kHz: enough for 100 bars, and a 45-min file is ~30 MB, not ~1 GB at 48 kHz stereo
          try {
            peaks = riffPeaks(audioOf(await new OfflineAudioContext(1, 1, 3000).decodeAudioData(await blob.arrayBuffer())));
          } catch {}
        }
        keepUrl(key, blob, peaks);
      }
      audio?.pause();
      audio = new Audio(riffUrls.get(key).url);
      audio.onpause = audio.onended = audio.onseeked = frames;
      audio.onplay = () => {
        colors = null;
        frames();
      }; // a theme or a move to another window since: read again
      await new Promise((r) => {
        audio.onloadedmetadata = audio.onerror = r;
      });
      paint();
      return audio;
    })());
  };
  play.onclick = async () => {
    const a = await ready();
    if (!a) return;
    if (!a.paused) return a.pause();
    if (riffNow !== a) riffNow?.pause();
    riffNow = a;
    if (state.outputId && a.sinkId !== state.outputId) await routeOutput(a); // Play friends through changed since it loaded
    a.play().catch(() => {});
  };
  const seek = async (to) => {
    const a = await ready();
    if (a) a.currentTime = Math.max(0, Math.min(dur(), to));
    paint();
  };
  wave.onclick = (e) => seek((e.offsetX / wave.clientWidth) * dur());
  wave.onkeydown = (e) => {
    const to = { ArrowLeft: -5, ArrowDown: -5, ArrowRight: 5, ArrowUp: 5 }[e.key];
    if (to !== undefined) seek((audio?.currentTime ?? 0) + to);
    else if (e.key === 'Home' || e.key === 'End') seek(e.key === 'Home' ? 0 : dur());
    else if (e.key === ' ' || e.key === 'Enter') play.click();
    else return;
    e.preventDefault();
  };
  requestAnimationFrame(paint); // once it's in the chat: its width
  paint();
  return box;
}
const audioOf = (buf) => Array.from({ length: buf.numberOfChannels }, (_, k) => buf.getChannelData(k));

// A riff message's player (chat.js appendMessage); its audio from the room, like a take
const riffPlayer = (m) =>
  audioPlayer({
    key: m.riff.blob,
    name: `riff by ${m.name}`,
    length: m.riff.length,
    peaks: m.riff.peaks,
    load: () =>
      fetchBlob(m.riff).then(
        (b) => new Blob([b], { type: 'audio/mpeg' }),
        (e) => {
          notice(`Couldn't load the riff: ${e.message}`);
          return null;
        }
      )
  });
// An audio file shared in chat (files.js fileCard): its player, put in its card, or null for other files. Ours plays
// from memory; a friend's downloads from its sender the first time (the card's status line says how it goes)
function audioFile(m, id, card) {
  const name = unBidi(m.text.match(FILE_LINE)?.[1] ?? '');
  if (!name || !AUDIO_FILE.test(name)) return null;
  const status = card.querySelector('.file-status');
  const player = audioPlayer({
    key: id,
    name,
    load: () =>
      m.from === state.me && !(m.file && !sharedFiles.has(id)) // a stored one of yours whose copy is gone: from the room
        ? Promise.resolve(sharedFiles.get(id) ?? (notice('Share the file again to play it here.'), null)) // shared before a rejoin: that copy's memory is gone
        : card.querySelector('.file-get')?.disabled
          ? null // its Download is running: one transfer at a time
          : new Promise((res) => downloadFile(m, id, card.querySelector('.file-get') ?? status, name, res, status))
  });
  card.append(player);
  return player;
}

// ---------- recording: 🎤 by the message box (desktop) records your mix (rtc.hold: the running one, or built like
// voice's) through riff-rec.js, up to RIFF_SECONDS; Stop encodes it in main (MP3 192, mono when both sides are the
// same), then you play it, send it or discard it. Sending: a ticket (roomAsk), the bytes over HTTP; the room posts it.
const riff = { rec: null, take: null }; // the recording; the take: { channel, length, peaks, bytes?, sending? }
setIcon($('riff-btn'), 'mic', 'Record a riff');
$('riff-btn').onclick = () => (riff.rec ? stopRiff() : startRiff());
$('riff-stop').onclick = () => stopRiff();
$('riff-discard').onclick = () => {
  riff.take = null;
  paintRiff();
  $('chat-input').focus();
};
$('riff-send').onclick = () => sendRiff();
function paintRiff() {
  const { rec, take } = riff;
  $('riff-bar').hidden = !rec && !take;
  $('riff-level').hidden = $('riff-stop').hidden = !rec;
  $('riff-send').hidden = $('riff-discard').hidden = !take?.bytes;
  $('riff-send').disabled = !!take?.sending;
  setPressed($('riff-btn'), !!rec);
  const ch = (rec ?? take)?.channel;
  const text = rec ? `Recording for #${ch}: ${clock(rec.frames / 48000)} of ${clock(RIFF_SECONDS)}` : take ? (take.sending ? 'Sending…' : take.bytes ? `Riff for #${ch}` : 'Getting it ready…') : '';
  if ($('riff-state').textContent !== text) $('riff-state').textContent = text;
  if (!take?.bytes) $('riff-preview').replaceChildren();
  else if (!$('riff-preview').childElementCount)
    $('riff-preview').append(audioPlayer({ key: `take:${take.id}`, name: 'your riff', length: take.length, peaks: take.peaks, load: async () => new Blob([take.bytes], { type: 'audio/mpeg' }) }));
}
async function startRiff() {
  if (riff.take) return notice('Send or discard the riff you recorded first.');
  if (state.dm) return notice('Riffs go in a text channel.');
  /** @type {{ channel: string, parts: Float32Array[][], frames: number, [more: string]: any }} */
  const rec = (riff.rec = { channel: state.channel, parts: [[], []], frames: 0 });
  paintRiff();
  try {
    const mic = await rtc.hold('riff');
    const track = mic?.getAudioTracks()[0];
    if (!track?.enabled) throw new Error("You're muted, and a riff records what friends would hear. Unmute, then record.");
    const ctx = rtc.audio();
    await ctx.resume();
    await rtc.module('riff-rec.js');
    if (riff.rec !== rec) return; // stopped while it started
    // a clone: a second MediaStreamSource on the sent track (the speaking light has one) starved both (see the mixer)
    rec.track = track.clone();
    rec.src = ctx.createMediaStreamSource(new MediaStream([rec.track]));
    rec.node = new AudioWorkletNode(ctx, 'riff-rec', { channelCount: 2, channelCountMode: 'explicit', outputChannelCount: [1] });
    rec.meter = new AnalyserNode(ctx, { fftSize: 1024 });
    rec.src
      .connect(rec.node)
      .connect(new GainNode(ctx, { gain: 0 }))
      .connect(ctx.destination); // pulled by the graph, silent
    rec.src.connect(rec.meter);
    // the guitar track (its own sender) is what friends hear too: its bus summed in, under the same Mute
    if (rtc.gbus) {
      rec.gbus = rtc.gbus;
      rec.guitar = new GainNode(ctx);
      rec.gbus.out.connect(rec.guitar);
      rec.guitar.connect(rec.node);
      rec.guitar.connect(rec.meter);
    }
    rec.node.port.onmessage = ({ data }) => {
      if (data === 'done') return riffDone(rec);
      rec.track.enabled = track.enabled; // Mute while recording silences the riff too
      if (rec.guitar) rec.guitar.gain.value = track.enabled ? 1 : 0;
      // a rebuild that swapped the sent track (direct <-> mixed): the clone hears the old one, so stop here
      if (rtc.mic?.getAudioTracks()[0] !== track && !rec.stopping) {
        notice('Your mix changed, so the riff stopped there.');
        stopRiff();
      }
      data.forEach((c, k) => rec.parts[k].push(c));
      rec.frames += data[0].length;
      if (rec.frames >= RIFF_SECONDS * 48000) stopRiff();
    };
    const buf = new Float32Array(rec.meter.fftSize);
    const level = () => {
      if (riff.rec !== rec) return;
      rec.meter.getFloatTimeDomainData(buf);
      $('riff-level').value = buf.reduce((p, v) => Math.max(p, Math.abs(v)), 0);
      paintRiff();
      requestAnimationFrame(level);
    };
    level();
  } catch (e) {
    endRec(rec);
    paintRiff();
    notice(`Couldn't record: ${e.message}`);
  }
}
function stopRiff() {
  const rec = riff.rec;
  if (!rec || rec.stopping) return;
  rec.stopping = true;
  if (rec.node)
    rec.node.port.postMessage('stop'); // it posts its last samples, then 'done'
  else {
    endRec(rec);
    paintRiff();
  } // still starting
}
function endRec(rec) {
  if (riff.rec !== rec) return;
  riff.rec = null;
  rec.src?.disconnect();
  if (rec.guitar) {
    rec.gbus.out.disconnect(rec.guitar);
    rec.guitar.disconnect();
  }
  rec.node?.disconnect();
  rec.track?.stop();
  rtc.release('riff');
}
async function riffDone(rec) {
  endRec(rec);
  const join = (parts) => {
    const out = new Float32Array(rec.frames);
    let at = 0;
    for (const p of parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  };
  const [l, r] = rec.parts.map(join);
  if (rec.frames < 48000 / 2) {
    paintRiff();
    return notice('Too short: record at least half a second.');
  }
  await makeRiff(l.every((v, i) => v === r[i]) ? [l] : [l, r], rec.channel); // a mono source: a mono MP3
}
// A take for the riff bar from 1–2 channels (48 kHz, ≤ 60 s): encoded in main, then played, sent or discarded there.
// Also Clip that's (clip.js).
async function makeRiff(channels, channel) {
  /** @type {{ id: string, channel: string, length: number, peaks: number[], bytes?: any }} */
  const take = (riff.take = { id: crypto.randomUUID(), channel, length: channels[0].length / 48000, peaks: riffPeaks(channels) });
  paintRiff();
  try {
    take.bytes = await window.pingFloyd.jamFile('riff', { channels });
    paintRiff();
    if (document.activeElement === document.body) $('riff-send').focus(); // Stop had it, and went
  } catch (e) {
    riff.take = null;
    paintRiff();
    notice(`Couldn't make the riff: ${e.message}`);
  }
}
async function sendRiff() {
  const take = riff.take;
  if (!take?.bytes || take.sending) return;
  take.sending = true;
  paintRiff();
  try {
    const { ticket } = await roomAsk({ do: 'riff', channel: take.channel, size: take.bytes.length, length: take.length, peaks: take.peaks });
    const res = await fetch(`${httpBase()}/jam/${encodeURIComponent(ticket)}`, { method: 'POST', body: take.bytes }); // no Content-Type: no preflight
    const out = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(out.error ?? `The upload failed (${res.status}).`);
    const had = $('riff-bar').contains(document.activeElement);
    riff.take = null;
    paintRiff();
    if (had) $('chat-input').focus();
  } catch (e) {
    take.sending = false;
    paintRiff();
    notice(`Couldn't send the riff: ${e.message}`);
  }
}

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  riff: { get: () => riff },
  riffNow: { get: () => riffNow, set: (v) => (riffNow = v) },
  RIFF_SECONDS: { get: () => RIFF_SECONDS },
  startRiff: { get: () => startRiff },
  stopRiff: { get: () => stopRiff },
  sendRiff: { get: () => sendRiff }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { riff, audioFile, riffPlayer, AUDIO_FILE, riffNow, audioOf, RIFF_SECONDS, makeRiff };
