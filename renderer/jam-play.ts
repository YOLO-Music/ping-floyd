// ---------- the jam room's transport (state in jam.js): play/stop/seek, the loop, pf-host sync, Web Audio
import './jam-timeline.js';
import { rtc, eqNodes, panNodes, balance, eqApply } from './rtc.js';
import { cableEnd, clickDelay, dawLowLatency, GUITARS } from './native-pick.js';
import { send, desktop, state, $, applyMicState, setIcon } from './app.js';
import { firstGuitar, micLabel, nativeState } from './native-strip.js';
import { eqOf } from './presets.js';
import { shortLabel, lowLatencyFirst, changeInputs, asGuitar } from './mixer.js';
import { loopUntil, takePlan, setInput, playable, levelPoints } from './jam-pass.js';
import type { Song, Played } from './jam-pass.js';
import { engineOn, jam, RATE, songEnd, ncall, loopRange, px, punchRange, jview, bar, beat, JAM_FILE_MAX, jamStatus, JAM_FULL, songFiles, barOf, JAM_UNPLUGGED } from './jam.js';
import { stopRecording, recBlock, gotTake, unlock, landTakes, checkPending } from './jam-take.js';
import { mixFlips } from './jam-song.js';
import { cacheOf, cacheAll, bufferOf } from './jam-audio.js';
import { runBounces, gotRender } from './jam-bounce.js';
import { followHead, renderSong, paintRack } from './jam-timeline.js';
import { together, playForEveryone, roomNow, endTogether, ctxAt } from './together.js';

// a mixer strip (an rtc.inputs item): loose, other files hang their fields on it
type Strip = any;
// a Web Audio play from `from` (s) at context time t0 (pass), up to `until`; next: the loop's next pass, scheduled ahead
type Pass = { from: number; t0: number; sources: (AudioBufferSourceNode | GainNode)[]; beat: number; until: number; next?: Pass };

// ---------- playback. play/stop/seek go to pf-host when it plays the song, else to Web Audio.
// pf-host has the open song (and is still there: the interface closes when nothing holds the mix)
const engHas = () => engineOn() && !!jam.eng?.loaded && jam.eng.loaded === jam.openId;
const engPlaying = () => engHas() && (jam.eng.playing || jam.eng.recording);
function nowPos() {
  if (jam.playing?.next && jam.ctx.currentTime >= jam.playing.next.t0) jam.playing = jam.playing.next; // the loop wrapped
  if (engPlaying()) {
    let p = jam.eng.pos + ((performance.now() - jam.eng.at) * RATE) / 1000;
    const l = jam.eng.loop;
    if (p >= loopUntil(l, jam.eng.pos)) p = l.start + ((p - l.start) % (l.end - l.start));
    return p;
  }
  if (engHas() && !jam.playing) return jam.eng.pos;
  return jam.playing ? (jam.playing.from + Math.max(0, jam.ctx.currentTime - jam.playing.t0)) * RATE : jam.pos;
}
// starting: a Web Audio play waiting on its context; want: the last press, until pf-host agrees. Either way the next press undoes it (#679)
const jamPlaying = () => !!jam.playing || !!jam.starting || (jam.want ? jam.want === 'play' : engPlaying());
// Play from the last clip's end on starts at the top: frame() would stop it at once (a take past the end, then deleted)
const playFrom = () => (!jam.loop.on && songEnd() > 0 && nowPos() >= songEnd() ? 0 : nowPos());
function togglePlay() {
  if (jam.rec) return stopRecording();
  if (together.joined) return send({ t: 'play' }); // playing for everyone (together.js): Stop stops it for all
  if (jamPlaying()) return stopPlayback();
  if (rtc.playsFor === 'all' || (desktop && state.voice === `jam:${jam.openId}`)) return playForEveryone(); // the Song plays for Everyone, or the song's jam voice: Play is everyone's
  play(playFrom());
}
// at: a room time (playing for everyone, together.js): every app starts there; one that starts late begins further in
async function play(from = nowPos(), at = 0) {
  const shared = at && together.play; // playing for everyone: this one (a latecomer's at is its own)
  if (engineOn()) {
    const me = (jam.press = {}); // this press: a later Play or Stop replaces it
    jam.want = 'play'; // the button shows Pause now, not after the song syncs and pf-host cues it (up to 2 s)
    paintTransport();
    return eng(async () => {
      if (jam.press !== me || !(await engineSync())) return unwant(me); // Stop or Play pressed meanwhile, or pf-host gone
      if (at && together.play !== shared) return unwant(me); // stopped for everyone while the song loaded
      await syncTempo(true); // no count-in for playing
      await syncLoop(); // a song already loaded keeps pf-host's old loop otherwise (a shared play may set it)
      engState(await ncall('jam.seek', { pos: Math.round(from) }));
      if (at) {
        // shortcut: pf-host starts when jam.play lands (IPC and a block: a few ms late); a start sample in pf-host would be exact
        await new Promise((r) => setTimeout(r, at - roomNow()));
        if (together.play !== shared) return unwant(me); // stopped meanwhile: never start it (it would play into the call once the Send is back)
        const late = roomNow() - at;
        if (late > 20) engState(await ncall('jam.seek', { pos: Math.round(from + (late * RATE) / 1000) }));
      }
      if (jam.press !== me) return; // Stop or Play pressed while it synced
      engState(await ncall('jam.play'));
    }).catch(engError);
  }
  browserPlay(from, at);
}
// a play that never reached pf-host: its state shows again, unless a newer press is on its way
function unwant(me: object) {
  if (jam.press === me) jam.want = jam.press = null;
  paintTransport();
}
function stopPlayback() {
  if ((jam.want === 'play' || engPlaying()) && !jam.rec) {
    jam.want = 'stop';
    jam.press = null; // a Play still syncing never starts
    paintTransport();
    eng(async () => engState(await ncall('jam.stop'))).catch(engError);
  }
  browserStop();
}
function seek(pos: number) {
  jam.pos = pos;
  if (engHas()) eng(async () => engState(await ncall('jam.seek', { pos: Math.round(pos) }))).catch(engError);
  else if (jam.playing) browserPlay(pos);
  paintHead(true);
}
$('jam-play').onclick = togglePlay;
$('jam-start').onclick = () => !jam.rec && seek(jam.loop.on ? loopRange().start : 0);
$('jam-click').onclick = () => {
  jam.click = !jam.click;
  localStorage.jamClick = jam.click ? 'on' : 'off';
  paintTransport();
  syncTempo(false);
};
// Recording offset (ms, per interface): moves takes earlier (+) for converter delay the driver doesn't report
// (WASAPI shared has its own: Windows' mixer adds delay exclusive mode doesn't); a browser strip's per device, for what
// Chromium's reported latencies leave out. ⚙'s field is the first armed strip's.
const guitarDevice = () => {
  const g = rtc.inputs.find(firstGuitar); // the open interface's strip (rtc.mainNative), whatever its place
  return (g?.native?.device || 'default') + (g && rtc.part(g)?.native?.path === 'WASAPI shared' ? ' (shared)' : '');
};
const offsetKey = (i: Strip = armedStrips()[0]) => `jamOffset:${!i || i.type === 'guitar' ? guitarDevice() : `${i.app ?? i.label ?? 'default'} (browser)`}`;
const offsetMs = (i?: Strip) => Number(localStorage[offsetKey(i)]) || 0;
$('jam-offset').onchange = () => {
  const ms = Math.max(-1000, Math.min(1000, Number($('jam-offset').value) || 0));
  localStorage[offsetKey()] = ms;
  $('jam-offset').value = ms;
};
// Measure (⚙, under the Recording offset): for a browser strip on a virtual cable or an interface's loopback, three clicks
// played into the cable's other end (cableEnd) come back on the strip's device; the round trip minus what the browser
// reports for it (capture + base + output latency) is what the takes' placement misses, put on the input side, which the
// takes share (Chromium's output latency taken as right). shortcut: the DAW's own delay (its buffers, the user's routing)
// isn't in it, and Low latency and app strips keep the manual offset; measuring those needs pf-host to play the click.
async function measureOffset() {
  const input = armedStrips()[0],
    say = (t: string) => {
      $('jam-measure-said').textContent = t;
    };
  const devices: MediaDeviceInfo[] = state.devices?.length ? state.devices : await navigator.mediaDevices.enumerateDevices(); // the mixer not opened yet
  const label = input && !input.type && !input.app ? (micLabel(input, devices) ?? '') : '';
  const out =
    label &&
    cableEnd(
      label,
      devices.filter((d) => d.kind === 'audiooutput')
    );
  if (jam.rec) return say('Stop the take first: Measure plays clicks into your input.');
  if (!out)
    return say(
      !label
        ? "Measure is for an input on a virtual cable or an interface's loopback: set this one's offset by hand."
        : `${shortLabel(label)} has no other end listed as an output, so it can't be measured: set the offset by hand.`
    );
  $('jam-measure').disabled = true;
  say(`Measuring: stop your DAW for a moment. You (and anyone in the call) will hear three quiet clicks through ${shortLabel(out.label)}…`);
  const ctx = new AudioContext({ sampleRate: RATE, latencyHint: 'interactive' });
  let stream: MediaStream | undefined;
  try {
    await ctx.setSinkId(out.deviceId);
    await ctx.resume();
    await rtc.module('jam-rec.js', ctx);
    stream = (await rtc.openInput(input)) as MediaStream;
    const track: MediaStreamTrack & { stats?: { averageLatency?: number } } = stream.getAudioTracks()[0],
      chunks: BlobPart[] = [];
    const node = new AudioWorkletNode(ctx, 'jam-rec', { numberOfInputs: 1, numberOfOutputs: 0, channelCount: 1, channelCountMode: 'explicit', processorOptions: { channels: 1 } });
    const ended = new Promise<{ from: number }>((res) => {
      node.port.onmessage = ({ data }) => (data.end ? res(data) : chunks.push(data.bytes));
    });
    ctx.createMediaStreamSource(stream).connect(node);
    const t0 = ctx.currentTime + 0.4,
      clicks = [0, 0.7, 1.4].map((x) => t0 + x);
    for (const t of clicks) {
      const o = new OscillatorNode(ctx, { frequency: 1000 });
      o.connect(new GainNode(ctx, { gain: 0.1 })).connect(ctx.destination);
      o.start(t);
      o.stop(t + 0.004);
    }
    await new Promise((r) => setTimeout(r, (t0 + 2 - ctx.currentTime) * 1000));
    node.port.postMessage('stop');
    const { from } = await ended,
      bytes = new Uint8Array(await new Blob(chunks).arrayBuffer()); // jam-rec's 24-bit PCM
    const samples = new Float32Array(bytes.length / 3).map((_, i) => (((bytes[3 * i] | (bytes[3 * i + 1] << 8) | (bytes[3 * i + 2] << 16)) << 8) >> 8) / 8388607);
    const d = clickDelay(
      samples,
      from,
      clicks.map((t) => Math.round(t * RATE))
    );
    if (d == null)
      return say(`No click came back on ${shortLabel(label)}. Stop your DAW (or mute its output), check that ${shortLabel(out.label)} feeds this input, and Measure again, or set the offset by hand.`);
    const loop = (d / RATE) * 1000,
      told = ((track.stats?.averageLatency || 10) / 1000 + ctx.baseLatency + ctx.outputLatency) * 1000;
    const ms = Math.round(Math.max(-1000, Math.min(1000, loop - told)) * 10) / 10;
    localStorage[offsetKey(input)] = ms;
    $('jam-offset').value = ms;
    say(
      `Measured: a click took ${loop.toFixed(1)} ms out through ${shortLabel(out.label)} and back on ${shortLabel(label)}; the browser reports ${told.toFixed(1)} ms, so the Recording offset is now ${ms > 0 ? '+' : ''}${ms} ms. Your DAW's own delay isn't in it: if takes still land late, add its output latency.`
    );
  } catch (e) {
    say(`Couldn't measure (${(e as Error).message}): set the offset by hand.`);
  } finally {
    stream?.getTracks().forEach((t) => t.stop());
    ctx.close();
    $('jam-measure').disabled = false;
  }
}
$('jam-measure').onclick = measureOffset;
$('jam-countin').onchange = () => {
  jam.countIn = Number($('jam-countin').value);
  localStorage.jamCountIn = jam.countIn;
}; // sent when a take starts
$('jam-snap').onclick = () => {
  jam.snap = !jam.snap;
  paintTransport();
};
$('jam-loop').onclick = () => {
  jam.loop.on = !jam.loop.on;
  loopChanged();
};
$('jam-loop-from').onchange = $('jam-loop-to').onchange = () => {
  const from = Math.max(1, Math.round(Number($('jam-loop-from').value)) || 1);
  jam.loop = { ...jam.loop, from, to: Math.max(from, Math.round(Number($('jam-loop-to').value)) || from) + 1 };
  loopChanged();
};
$('jam-punch').onclick = () => {
  jam.punch.on = !jam.punch.on;
  paintPunch();
  paintTransport();
};
$('jam-punch-from').onchange = $('jam-punch-to').onchange = () => {
  // bar numbers, to the nearest beat
  const beats = jam.song?.beats ?? 4,
    at = (id: string) => Math.min(999 * beats, Math.max(0, Math.round((Number($(id).value) - 1) * beats) || 0));
  const from = at('jam-punch-from');
  jam.punch = { ...jam.punch, from, to: Math.max(from + 1, at('jam-punch-to')) };
  paintPunch();
};
function loopChanged() {
  paintLoop();
  paintTransport();
  if (engHas()) eng(syncLoop).catch(engError);
  else if (jam.playing) browserPlay(nowPos());
}
function paintLoop() {
  $('jam-loop-from').value = jam.loop.from;
  $('jam-loop-to').value = jam.loop.to - 1;
  const { start, end } = loopRange(),
    band = $('jam-loop-band'),
    box = $('jam-tracks');
  band.classList.toggle('on', jam.loop.on); // the brace stays, dimmed, while Loop is off
  band.style.left = `${px(start)}px`;
  band.style.width = `${px(end - start)}px`;
  box.classList.toggle('looping', jam.loop.on); // shaded down every lane too
  box.style.setProperty('--loop-l', `${px(start)}px`);
  box.style.setProperty('--loop-w', `${px(end - start)}px`);
  $('jam-loop').title = `Loop bars ${jam.loop.from}–${jam.loop.to - 1} (record a loop: a take per pass)`;
  paintPunch(); // the other brace on the ruler: drawn wherever the cycle is
}
// The punch brace (desktop, only while Punch is on) and its bars in ⚙ (a beat shows as a fraction of a bar)
function paintPunch() {
  const { start, end } = punchRange(),
    band = $('jam-punch-band'),
    beats = jam.song?.beats ?? 4,
    barNo = (b: number) => Math.round((1 + b / beats) * 1000) / 1000;
  band.hidden = !jam.punch.on;
  band.parentNode.style.setProperty('--punch-l', `${px(start)}px`);
  band.parentNode.style.setProperty('--punch-w', `${px(end - start)}px`);
  $('jam-punch-from').value = barNo(jam.punch.from);
  $('jam-punch-to').value = barNo(jam.punch.to);
}

function frame() {
  jam.raf = 0;
  paintHead();
  if (jamPlaying() || jam.rec) followHead(Math.max(0, nowPos()));
  // the transport stops at the end of the last clip (not while looping or recording)
  if (jamPlaying() && !jam.want && !jam.rec && !jam.loop.on && songEnd() > 0 && nowPos() > songEnd() + 0.3 * RATE) {
    // a song played for everyone ends for each app; its starter tells the room, so it keeps no dead play for latecomers
    if (together.joined && together.play?.id === state.me) send({ t: 'play' });
    if (together.joined) endTogether();
    else stopPlayback();
    seek(0);
  }
  if ((jamPlaying() || jam.rec) && $('jam-dialog').open) jam.raf = jview().requestAnimationFrame(frame);
}
const jamClock = (s: number) => `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, '0')}`;
function paintHead(seeked = false) {
  const pos = Math.max(0, nowPos());
  // a transform only: a custom property here was inherited by every lane, a whole-timeline restyle each frame (style.css .jam-ph)
  $('jam-ph').style.transform = $('jam-ph-top').style.transform = `translateX(${px(pos)}px)`;
  // the same text again still lays out
  const set = (id: string, text: string) => {
    if ($(id).textContent !== text) $(id).textContent = text;
  };
  set('jam-time', jamClock(pos / RATE));
  set('jam-bar', (engPlaying() && jam.eng.counting) || (jam.playing && jam.rec && nowPos() < jam.rec.at) ? 'count-in' : `${Math.floor(pos / bar()) + 1}.${Math.floor((pos % bar()) / beat()) + 1}`);
  const said = `bar ${Math.floor(pos / bar()) + 1}, beat ${Math.floor((pos % bar()) / beat()) + 1}`,
    ruler = $('jam-ruler-canvas'); // the playhead's slider (jam-timeline.js)
  if (jamPlaying() && !seeked) return; // playing, the slider's value is left alone (it'd be said twice a second): a seek or the stop sets it
  if (ruler.getAttribute('aria-valuetext') === said) return;
  const now = Math.floor(pos / beat());
  ruler.setAttribute('aria-valuenow', now);
  ruler.setAttribute('aria-valuemax', Math.max(now, Math.ceil(songEnd() / beat())));
  ruler.setAttribute('aria-valuetext', said);
}
// A take mutes you in a voice channel (owner: friends shouldn't hear it; in the song's jam voice they do, live) the way the
// master Mute does: the whole call track, so the guitar and the song on pf-host's track bus too; the take and Hear
// yourself are untouched. Every jam.rec change repaints here.
// Rule: the end unmutes only if the take muted you (already muted stays muted; an Unmute meanwhile stands); saveRetry skips it.
function recMute() {
  if (jam.rec && jam.muteFor !== jam.rec && state.voice !== `jam:${jam.openId}`) {
    // the song's jam voice hears takes live (owner)
    jam.muteFor = jam.rec;
    if (!state.muted) {
      jam.recMuted = state.muted = true;
      applyMicState();
    }
  } else if (!jam.rec && jam.recMuted) {
    jam.recMuted = state.muted = false;
    applyMicState();
  }
}
function paintTransport() {
  recMute();
  const on = jamPlaying() || !!jam.rec;
  setIcon($('jam-play'), on ? 'pause' : 'play', jam.rec ? 'Stop recording' : on ? 'Stop' : 'Play');
  $('jam-mode-mix').disabled = !desktop || !!jam.rec; // the web app: no Mix (#693); a take plays the song as everyone hears it: no Mix (and no Dry flip) until it ends
  $('jam-click').setAttribute('aria-pressed', jam.click);
  $('jam-snap').setAttribute('aria-pressed', jam.snap);
  $('jam-loop').setAttribute('aria-pressed', jam.loop.on);
  $('jam-punch').setAttribute('aria-pressed', jam.punch.on);
  $('jam-countin').value = String(jam.countIn);
  $('jam-loop-from').disabled = $('jam-loop-to').disabled = $('jam-loop').disabled = $('jam-start').disabled = !!jam.rec;
  $('jam-punch').disabled = $('jam-punch-from').disabled = $('jam-punch-to').disabled = !!jam.rec;
  const recBtn = $('jam-rec');
  recBtn.setAttribute('aria-pressed', !!jam.rec);
  recBtn.textContent = !jam.rec ? 'Record' : jam.rec.state === 'locking' ? 'Cancel' : jam.rec.state === 'stopping' ? 'Saving…' : 'Stop';
  const block = recBlock();
  recBtn.disabled = (!jam.rec && (!armedStrips().length || !!block || !jam.song)) || jam.rec?.state === 'stopping';
  const why =
    jam.rec || !desktop
      ? ''
      : !rtc.inputs.length
        ? 'Needs an input (Mixer: Add input)'
        : !armedStrips().length
          ? "Its Low latency input isn't open yet"
          : block
            ? `${block.name} is recording ${block.recTracks ? 'on a track you armed: disarm it to record onto a new track' : 'in this song'}`
            : '';
  $('jam-rec-why').textContent = $('jam-rec-why').title = why; // the timing warning is on the track's R (#645), never here
  paintArms();
  recBtn.title = why
    ? `Record: ${why}`
    : !jam.rec
      ? 'Record a take from your inputs' // its word isn't shown (a round key): the title says it
      : (({ locking: 'Cancel: stop starting the take', stopping: 'Saving the take…' } as Record<string, string>)[jam.rec.state] ?? 'Stop recording');
  paintHow();
  if (on && !jam.raf) {
    jam.headAt = undefined;
    jam.raf = jview().requestAnimationFrame(frame);
  } // playing starts: the view may follow
}
// Every strip records (desktop): a Low latency one in pf-host, from its rack on the driver's sample (only while its
// interface is open), any other from the browser (jam.js startWeb: placed by Chromium's reported latencies, about ±10 ms).
// Recording is set up on each track (#719, a DAW's): its Input (jam.routes) and its R (jam.armed), set together by
// jam-pass.js setInput. Record takes every armed track's Input onto it, all from the same start; none armed: the first Low
// latency strip, else the first strip, onto a new track.
const recStrips = (): Strip[] => (desktop ? rtc.inputs.filter((i: Strip) => i.type !== 'guitar' || rtc.part(i)?.native) : []);
const stripName = (i: Strip): string => i.name || `Input ${rtc.inputs.indexOf(i) + 1}`;
function takeNow() {
  const all = recStrips(),
    g = rtc.inputs.find((i: Strip) => i.type === 'guitar'); // a voice mic never stands in for it (closed: nothing records)
  return takePlan(jam, all, jam.song?.tracks.map((t: any) => t.id) ?? [], g ? all.find((i) => i === g) : all[0]);
}
const armedStrips = () => takeNow().map(([i]) => i);
const routeOf = (i: Strip) => takeNow().find(([x]) => x === i)?.[1]; // the track a strip's take lands on (undefined: a new one)
const trackInputOf = (t: { id: number }) => recStrips().find((i) => jam.routes.get(i) === t.id); // a track's Input, armed or not
// a track's Input (i; null: none) and R together
function setTrackInput(t: { id: number }, i: Strip | null, arm?: boolean) {
  Object.assign(jam, setInput(jam, i, t.id, arm));
  renderSong();
  paintTransport();
}
// An armed strip without Low latency records from the browser (it's late, and few know it could be): an amber ! on its
// track's R (#645). Its device could be Low latency (an interface pf-host lists, a strip free): turn that on; else (a mic,
// an app, no pf-host) the offset.
const canLow = (i: Strip) => !i.type && !i.app && rtc.inputs.filter((x: Strip) => x.type).length < GUITARS && (lowLatencyFirst(micLabel(i)) || dawLowLatency(micLabel(i), nativeState.devices ?? []));
function lateWhy(i: Strip) {
  if (i.type) return '';
  return canLow(i)
    ? `${stripName(i)} isn't Low latency: you'll hear yourself late (~70 ms), and takes may land a few ms off. Turn on Low latency in the mixer for tight takes.`
    : `Recording from ${stripName(i)} through the browser: timing is about ±10 ms; set the Recording offset in ⚙ if takes sound early or late.`;
}
// The ! popover's fix: Low latency on (the mixer's switch), else the Recording offset in ⚙
const lateFix = (i: Strip) =>
  canLow(i)
    ? { text: 'Turn on Low latency', icon: 'audio-lines', hint: '⚡ LL', act: () => changeInputs(() => asGuitar(i)) }
    : {
        text: 'Set recording offset',
        icon: 'settings',
        act: () => {
          $('jam-settings-pop').showPopover();
          $('jam-offset').focus();
        }
      };
// painted each second (stats): the track headers again only when the strips, the arms or their warnings change
function paintArms() {
  const key = JSON.stringify([recStrips().map((i) => [i.key, i.type, stripName(i), i.color]), takeNow().map(([i, t]) => [rtc.inputs.indexOf(i), t, lateWhy(i)]), !!jam.rec, jam.openId]);
  if (jam.armsKey === key) return;
  jam.armsKey = key;
  if (jam.song) renderSong();
}
function paintHow() {
  if (!desktop || !jam.song) return;
  const armed = armedStrips(),
    n = armed.length,
    web = armed.filter((i) => i.type !== 'guitar');
  const onto = (i: Strip) => {
    const t = i && jam.song.tracks.find((x: any) => x.id === routeOf(i));
    return t ? `“${t.name}”` : 'a new track';
  };
  if (jview().document.activeElement !== $('jam-offset')) $('jam-offset').value = offsetMs(); // the first armed strip's
  const what =
    n > 1
      ? `your ${n} armed inputs: ${armed.map((i) => `${stripName(i)} onto ${onto(i)}`).join(', ')}`
      : `your ${web.length ? 'input' : 'Low latency input (after its plug-ins)'} onto ${onto(armed[0])}`;
  $('jam-how').textContent = !recStrips().length
    ? 'To record: add an input in the Mixer.'
    : `Record takes ${what}. A take mutes you in voice, so friends don't hear it; otherwise they hear ${engineOn() ? "you and the song (unless the track or a strip isn't sent to the call)" : 'you (the song plays only here: with a Low latency input it can go to the call too)'}.${
        web.length
          ? ` ${web.length > 1 ? 'Inputs without' : 'An input without'} Low latency ${web.length > 1 ? 'are' : 'is'} placed from what the browser reports (about ±10 ms: set the Recording offset if takes sound late or early), and Hear plays ${web.length > 1 ? 'them' : 'it'} ~70 ms late: monitor on your interface or mic instead. Wear headphones: from speakers the song bleeds into your mic.`
          : rtc.inputs.find(firstGuitar)?.native?.output
            ? ' Wear headphones: from speakers the song bleeds into your mic.'
            : ''
      }${jam.punch.on ? ' Punch is on: Record starts your count-in (or a bar) before the red brace and keeps only what you play inside it.' : ''}${state.drive?.linked ? '' : ` A take can be up to about ${web.length ? 3 : 4} minutes (the room's storage: 50 MB a file; a linked Google Drive allows far more).`}`;
}

// ---------- pf-host (desktop, a Guitar strip open): the song is loaded into it from the local cache
const eng = (fn: () => unknown): Promise<unknown> => (jam.queue = jam.queue.catch(() => {}).then(fn)); // one command chain at a time
// pf-host's jam state (a command's answer, a jam event)
function engState(r: any) {
  if (!r || typeof r !== 'object') return;
  if (jam.rec?.clock && r.playing && Number.isFinite(r.pos)) jam.rec.clock.push({ t: performance.now(), pos: r.pos }); // a browser strip's take: pf-host's clock (pfOffset)
  jam.eng = { ...jam.eng, pos: r.pos ?? jam.eng?.pos ?? 0, playing: !!r.playing, recording: !!r.recording, counting: !!r.counting, loop: r.loop ?? null, at: performance.now() };
  if (jam.want && jam.want === (r.playing || r.recording ? 'play' : 'stop')) jam.want = null; // pf-host agrees with the last press
  // pf-host's FLAC takes: the biggest so far (bytes, of `encoded` samples), plus what isn't encoded yet at its worst (24-bit
  // stereo uncompressed: 6 bytes a sample; FLAC's last 4096-sample block) and a second more for the 4x-a-second events and the stop
  if (jam.rec?.state === 'recording' && jam.rec.takes?.length && !state.drive?.linked && r.bytes + (r.recorded - r.encoded + 4096 + RATE) * 6 > JAM_FILE_MAX) {
    jamStatus(JAM_FULL);
    stopRecording();
  }
  paintTransport();
  if (!jamPlaying()) paintHead(); // stopped: the playhead's slider catches up
}
function engError(e: Error) {
  jam.want = null; // pf-host's own state shows again
  jamStatus(`Low latency engine: ${e.message}`);
  paintTransport();
}
// What you hear (Mix, #478): the song, with the clips you flipped to Dry playing their dry takes
const heard = (s: Song | null | undefined) => playable(s, new Set(mixFlips() ?? []));
// a dry take is yours alone: pf-host's track bus leaves the call (rtc.js sendTrack) before one loads, and comes back after
// shortcut: the dry take plays on the track bus with its Send off; #513 plays it through the track's own strip instead
async function dryOut(on: boolean) {
  if (rtc.trackDry === on) return;
  rtc.trackDry = on;
  await rtc.sendTrack();
}
// pf-host's song key: each track's pieces by its id, not its place, so a reorder (rules.js 'order') reloads nothing (applyEngineMix)
const engKey = (s: Song, play = heard(s)) => JSON.stringify([s.id, s.tracks.map((t, i): [number, Played[]] => [t.id, play[i]]).sort((a, b) => a[0] - b[0]), !!mixFlips()]); // Mix: re-amped tracks (#479)
const mixOf = (t: any) => ({ gain: t.gain, pan: t.pan, mute: t.mute, solo: jam.solo.has(t.id), stereo: t.stereo, eq: eqOf(t.eq) ?? eqOf({}) }); // a flat EQ too: one removed goes flat
// The open song into pf-host if its clips changed (downloading what isn't cached), else just the mix. false: no engine.
async function engineSync() {
  const s = jam.song;
  if (!engineOn() || !s) return false;
  const play = heard(s),
    key = engKey(s, play);
  if (jam.eng?.key !== key && jam.rec?.started) {
    jam.stale = true;
    return true;
  } // pf-host refuses jam.load mid-take, and others' mix waits too: takeEnded
  if (jam.eng?.key !== key) {
    const all = songFiles(); // a take folder's retakes too: each region shows its own download (#643), not the status line
    const got = await Promise.allSettled(all.map(cacheOf)); // done already, except for Play's first load
    const ok = new Set(all.filter((_: unknown, i: number) => got[i].status === 'fulfilled')),
      skipped = all.filter((c: any) => !ok.has(c));
    if (skipped.length || /^Couldn't download/.test($('jam-status').textContent)) {
      jamStatus(
        skipped.length ? `Couldn't download ${skipped.map((c: any) => `the take by ${c.by} at bar ${barOf(c.start)}`).join(', ')}: playing without ${skipped.length === 1 ? 'it' : 'them'}.` : ''
      );
    }
    const was = jam.eng?.loaded === s.id && jam.eng.playing ? nowPos() : null;
    const have = new Set([...ok].map((c: any) => c.blob)),
      dry = play.some((t) => t.some((c) => c.dryTake));
    if (dry) await dryOut(true);
    // song and id: a mix track's rack is saved by both (main's jam-<song>-<track>); racks: those tracks' racks (#479)
    const r = await ncall('jam.load', { song: s.id, mix: !!mixFlips(), tracks: s.tracks.map((t: any, i: number) => ({ id: t.id, ...mixOf(t), clips: play[i].filter((c) => have.has(c.blob)) })) });
    const had = JSON.stringify(jam.racks);
    jam.racks = r?.racks ?? {};
    if (JSON.stringify(jam.racks) !== had) renderSong(); // the heads' insert columns (Mix)
    engState(r);
    if (!dry) await dryOut(Object.keys(jam.racks).length > 0); // Mix's track racks are yours alone (never sent): the call gets none of the song, not part of it
    const head = jam.eng?.loaded === s.id ? null : nowPos(); // a song new to pf-host: the page's playhead, not where pf-host's last song was (read after the load: a ruler click meanwhile counts)
    jam.eng = { ...jam.eng, key: skipped.length ? null : key, loaded: s.id, ids: s.tracks.map((t: any) => t.id) }; // null: tried again on the next change or play
    await syncTempo(true);
    await syncLoop();
    if (head !== null) engState(await ncall('jam.seek', { pos: Math.round(Math.max(0, head)) }));
    if (was !== null) {
      engState(await ncall('jam.seek', { pos: Math.round(was) }));
      engState(await ncall('jam.play'));
    } // someone changed the song: play on
  } else await applyEngineMix();
  return true;
}
async function applyEngineMix() {
  // jam.mix is by pf-host's index: each track where it was loaded (reordered since, or one added mid-take: not there till the next load)
  for (const t of jam.song.tracks) {
    const k = jam.eng?.ids?.indexOf(t.id) ?? -1;
    if (k >= 0) await ncall('jam.mix', { track: k, ...mixOf(t) });
  }
}
// Your take ended (or never began): what others changed meanwhile (gotJamSong left the players alone) reaches them now
function takeEnded() {
  if (jam.due.size) runBounces(); // the bounces that waited for it
  if (!jam.stale || !jam.song) return;
  jam.stale = false;
  if (engHas())
    cacheAll()
      .then(() =>
        eng(async () => {
          await syncTempo(true);
          await syncLoop();
          await engineSync();
        })
      )
      .catch(engError);
  else if (jam.playing) browserPlay(nowPos());
}
// The room's tempo and meter, your click and count-in (pf-host's metronome: your monitor only, never the call or a take)
async function syncTempo(now: boolean, countIn = 0) {
  // countIn: only for a take (Play never counts in)
  if (!jam.song || !engHas()) return;
  const run = () => ncall('jam.tempo', { bpm: jam.song.bpm, beats: jam.song.beats, click: jam.click, level: 0.5, countIn }).catch(() => {}); // an older engine has none
  return now ? run() : eng(run);
}
async function syncLoop() {
  const { start, end } = loopRange();
  engState(await ncall('jam.loop', jam.loop.on ? { start, end } : {}));
}
// pf-host's events (native-strip.js passes each on)
function gotJamEngine(ev: any) {
  if (ev.event === 'jam') return engState(ev);
  if (ev.event === 'stats') return $('jam-dialog').open && paintTransport(); // the interface is open: Record can go
  if (ev.event === 'jam.reload') return jam.eng && ((jam.eng.key = null), eng(engineSync).then(() => paintRack(), engError)); // a mix track's strip lost its place (#479)
  if (ev.event === 'take.done') return gotTake(ev);
  if (ev.event?.startsWith('render')) return gotRender(ev);
  if (ev.event === 'restarting' || ev.event === 'closed' || ev.event === 'restarted' || ev.event === 'stopped' || (ev.event === 'error' && /keeps stopping|couldn't restart/.test(ev.message))) {
    jam.eng = jam.want = null; // loaded again on the next play
    // only a take with a pf-host part (pf-host was on as it began, or is its clock): a browser-only take carries on (pf-host's idle quit, #465)
    if ((jam.rec?.host || jam.rec?.clock) && ev.event !== 'restarted') {
      // the take so far is kept (main: pending), offered to upload
      const rec = jam.rec;
      rec.cancel = true; // one still arming: record() gives up at its next step (#471)
      jam.rec = null;
      unlock();
      takeEnded();
      const unplugged = ev.event === 'closed'; // pf-host is fine: it punched the take out, take.done follows and it uploads
      jamStatus(
        rec.started
          ? unplugged
            ? JAM_UNPLUGGED
            : 'The low latency engine stopped while you recorded: the take so far is kept on this computer.'
          : `${unplugged ? 'Your interface' : 'The low latency engine'} stopped: recording didn't start.`
      );
      if (rec.started && rec.web?.length) landTakes(rec, []); // the browser strips' takes are whole: they upload
      checkPending();
    }
    // the mix tracks' racks have new slots in the new pf-host: loaded again now, so an open track rack works on
    if (ev.event === 'restarted' && Object.keys(jam.racks).length) eng(engineSync).then(() => paintRack(), engError);
    paintTransport();
  }
}

// ---------- Web Audio (the web app; the desktop app without a Guitar strip): one AudioContext at 48 kHz on your chosen output
function ctxOf() {
  // its output failed (an `error`: Chromium suspends it and resume() can't bring the device back, e.g. the output picked went
  // away while a take's mic opened a headset's hands-free side): a new one once stopped (a take's placement needs the old clock)
  if (jam.ctx?.failed && !jam.playing && !jam.rec) {
    resetChains();
    jam.ctx.close().catch(() => {});
    jam.ctx = null;
  }
  if (!jam.ctx) {
    const ctx: AudioContext & { failed?: boolean } = (jam.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: RATE }));
    ctx.onerror = () => {
      ctx.failed = true;
      jamStatus("The song's output stopped: press Stop, then Play.");
    }; // no auto-restart: a broken device would loop
    jam.master = new GainNode(jam.ctx);
    jam.master.connect(jam.ctx.destination);
    jam.clickGain = new GainNode(jam.ctx, { gain: 0.5 });
    jam.clickGain.connect(jam.master);
    jam.clicks = [clickBuffer(jam.ctx, 1760), clickBuffer(jam.ctx, 1320)]; // the bar's first beat, the others
  }
  if (state.outputId && jam.ctx.sinkId !== state.outputId) jam.ctx.setSinkId?.(state.outputId).catch(() => {}); // like friends' voices
  return jam.ctx;
}
// decoding needs no running clock: one OfflineAudioContext at the song's rate (its buffers play on jam.ctx), so opening a
// song starts no audio engine that would then run for ever
function decodeJam(bytes: Uint8Array): Promise<AudioBuffer> {
  return (jam.decoder ??= new OfflineAudioContext(1, 1, RATE)).decodeAudioData(bytes.slice().buffer);
} // a copy: decoding detaches its buffer
function clickBuffer(ctx: BaseAudioContext, freq: number) {
  // a short decaying sine
  const n = Math.round(ctx.sampleRate * 0.03),
    buf = new AudioBuffer({ length: n, sampleRate: ctx.sampleRate }),
    d = buf.getChannelData(0);
  for (let i = 0; i < n; i++) d[i] = Math.sin((2 * Math.PI * freq * i) / ctx.sampleRate) * Math.exp(-i / (ctx.sampleRate * 0.004)) * 0.9;
  return buf;
}
// A track's chain into `out` on any context (an OfflineAudioContext for export too), as pf-host mixes it: its gain (mono:
// channelCount 1, the speakers down-mix (L + R) / 2, back on both sides), its EQ (rtc.js eqNodes, the mixer's strips'
// and pf-host's; after the gain here, before it in pf-host: the same sound, both linear), then pan as a balance (centre:
// unity both sides; a StereoPannerNode is equal-power: a mono track 3 dB down): rtc.js's panNodes and balance
function trackChain(ctx: BaseAudioContext, out: AudioNode) {
  const gain = new GainNode(ctx, { channelCountMode: 'explicit', channelCount: 2 }),
    eq = eqNodes(ctx, gain),
    { wide, l, r, merge, nodes } = panNodes(ctx);
  eq.at(-1)!.connect(wide);
  merge.connect(out);
  return { gain, eq, l, r, nodes: [gain, ...eq, ...nodes] };
}
// A clip's gain and fades (playable's numbers) from song sample `from` on, on a GainNode; song sample 0 is context time t0
function clipGain(ctx: BaseAudioContext, c: Played, from: number, t0: number) {
  const g = new GainNode(ctx);
  levelPoints(c, from).forEach(([s, v], i) => (i ? g.gain.linearRampToValueAtTime(v, t0 + s / RATE) : g.gain.setValueAtTime(v, t0 + s / RATE)));
  return g;
}
function chainOf(id: number): ReturnType<typeof trackChain> {
  if (!jam.chains.has(id)) jam.chains.set(id, trackChain(ctxOf(), jam.master));
  return jam.chains.get(id);
}
function resetChains() {
  jam.chains.forEach((c: ReturnType<typeof trackChain>) => c.nodes.forEach((n) => n.disconnect()));
  jam.chains.clear();
}
function applyMix() {
  if (engHas()) eng(applyEngineMix).catch(engError);
  if (!jam.ctx || !jam.song) return;
  for (const t of jam.song.tracks) {
    const on = !t.mute && (!jam.solo.size || jam.solo.has(t.id)),
      c = chainOf(t.id);
    c.gain.channelCount = t.stereo ? 2 : 1;
    c.gain.gain.setTargetAtTime(on ? t.gain : 0, jam.ctx.currentTime, 0.01);
    balance(t.pan).forEach((v, k) => [c.l, c.r][k].gain.setTargetAtTime(v, jam.ctx.currentTime, 0.01));
    eqApply(c.eq, t.eq, (p: AudioParam, v: number) => p.setTargetAtTime(v, jam.ctx.currentTime, 0.01));
  }
}
// Play from `from` (samples), at room time `at` if given (a past one: the clips start where they are by now)
async function browserPlay(from = jam.pos, at = 0) {
  const ctx = ctxOf(),
    go = (jam.starting = {});
  await ctx.resume();
  if (jam.starting !== go) return; // stopped (Stop, the song closed) or played again meanwhile
  browserStop();
  const p = (jam.playing = pass(from / RATE, at ? ctxAt(ctx, at) : ctx.currentTime + 0.08));
  applyMix();
  jam.timer = setInterval(tick, 25);
  tick();
  paintTransport();
}
// Song time from `from` (s) at context time t0: its clips (each from when it's decoded), up to the loop's end while looping
function pass(from: number, t0: number): Pass {
  const p: Pass = { from, t0, sources: [], beat: Math.ceil((from * RATE) / beat() - 1e-6), until: loopUntil(jam.loop.on && loopRange(), from * RATE, jam.rec?.at) / RATE };
  const play = heard(jam.song);
  (jam.song?.tracks ?? []).forEach((t: any, i: number) =>
    play[i].forEach((c) =>
      bufferOf(c)
        .then((buf: AudioBuffer) => schedule(p, t, c, buf))
        .catch(() => {})
    )
  );
  return p;
}
function schedule(p: Pass, t: { id: number }, c: Played, buf: AudioBuffer) {
  if (jam.playing !== p && jam.playing?.next !== p) return; // stopped (or restarted) before this clip finished loading
  c = { ...c, length: Math.min(c.length, buf.length - c.in) }; // cut at the file's end, as pf-host does
  const start = c.start / RATE,
    end = Math.min(p.until, (c.start + c.length) / RATE);
  const at = Math.max(start, p.from + Math.max(0, jam.ctx.currentTime + 0.05 - p.t0)); // the song position it starts playing from
  if (at >= end) return;
  const src = new AudioBufferSourceNode(jam.ctx, { buffer: buf }),
    g = clipGain(jam.ctx, c, at * RATE, p.t0 - p.from);
  src.connect(g).connect(chainOf(t.id).gain);
  src.start(p.t0 + (at - p.from), c.in / RATE + (at - start), end - at);
  p.sources.push(src, g);
}
function browserStop() {
  jam.starting = null;
  const p = jam.playing;
  if (!p) return;
  jam.pos = Math.max(0, nowPos());
  jam.playing = null;
  clearInterval(jam.timer);
  [...p.sources, ...(p.next?.sources ?? [])].forEach((s) => {
    try {
      if ('stop' in s) s.stop();
    } catch {}
    s.disconnect();
  });
  paintTransport();
  paintHead();
}
// Every 25 ms: the metronome's next clicks (scheduled 200 ms ahead), and the loop
function tick() {
  nowPos(); // takes the next loop pass once it plays
  const p = jam.playing,
    ctx = jam.ctx;
  if (!p) return;
  const ahead = ctx.currentTime + 0.2;
  if (p.until < Infinity && !p.next && p.t0 + (p.until - p.from) < ahead) p.next = pass(loopRange().start / RATE, p.t0 + (p.until - p.from));
  for (const q of [p, p.next]) {
    if (!q) continue;
    const b = beat() / RATE,
      stop = Math.min(ahead, q.t0 + (q.until - q.from));
    for (let at; (at = q.t0 + (q.beat * b - q.from)) < stop; q.beat++) {
      const counting = jam.rec?.at !== undefined && q.beat * beat() < jam.rec.at - 1; // a take's count-in clicks with Click off too (pf-host's)
      if ((jam.click || counting) && at >= ctx.currentTime) {
        const src = new AudioBufferSourceNode(ctx, { buffer: jam.clicks[q.beat % (jam.song?.beats ?? 4) === 0 ? 0 : 1] });
        src.connect(jam.clickGain);
        src.start(at);
        q.sources.push(src);
        src.onended = () => {
          const k = q.sources.indexOf(src);
          if (k >= 0) q.sources.splice(k, 1);
        }; // a long play keeps no list of every click
      }
    }
  }
  if (jam.loop.on && !jam.rec && p.until === Infinity && nowPos() >= loopRange().end) browserPlay(loopRange().start); // past the loop: jump in (not in a take: a punch past the loop plays on, as in pf-host)
}

// the e2e stubs this one (scripts/e2e-lib.js assigns through set$<name>)
function set$gotJamEngine(v: typeof gotJamEngine) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  gotJamEngine = v;
}
export {
  armedStrips,
  routeOf,
  engHas,
  eng,
  engineSync,
  engError,
  browserPlay,
  nowPos,
  stopPlayback,
  resetChains,
  paintTransport,
  dryOut,
  togglePlay,
  paintLoop,
  applyEngineMix,
  applyMix,
  syncTempo,
  syncLoop,
  seek,
  decodeJam,
  takeEnded,
  browserStop,
  engPlaying,
  engState,
  offsetMs,
  trackInputOf,
  stripName,
  lateWhy,
  lateFix,
  recStrips,
  paintHead,
  setTrackInput,
  loopChanged,
  paintPunch,
  trackChain,
  clipGain,
  jamPlaying,
  ctxOf,
  playFrom,
  play,
  gotJamEngine,
  recMute,
  jamClock,
  heard,
  pass,
  frame,
  engKey,
  tick,
  set$gotJamEngine
};
