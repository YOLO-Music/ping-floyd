// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
import './sdp.js';
import { mungeOpus, micRate, QUALITY, lossOf, statsOf, cut, backoff } from './sdp.js';
import { INTERFACE } from './native-pick.js';
import { nativeState } from './native-strip.js';
import { eqOf, eqOn } from './presets.js';
import { retapRec } from './jam.js';

// Stop a share's or camera's slots, not just their tracks: removeTrack leaves an inactive slot in every later offer, so
// each toggle grew the connection's description for good (11 slots after 10 shares vs 2; the room relay caps a message).
const stopSenders = (pc, senders) => pc.getTransceivers().forEach((t) => senders.includes(t.sender) && t.stop());

// The mix bus's soft clip (WaveShaperNode, no oversampling: no added delay; a DynamicsCompressorNode has 6 ms of
// look-ahead). The bus gain 0.25 puts ±4 (+12 dBFS) at the curve's ends: bit-exact up to −6 dBFS, then a tanh knee to
// −1 dBFS (0.89). WebRTC sends 16-bit, so anything over full scale was a hard clip for friends (a hot guitar: 904 pinned
// samples), and Opus overshoots a clipped wave: a 1.0 ceiling still pinned 6,789 samples at the receiver.
const SOFT_CLIP = Float32Array.from({ length: 4097 }, (_, k) => {
  const u = 4 * (k / 2048 - 1),
    a = Math.abs(u);
  return a < 0.5 ? u : Math.sign(u) * (0.5 + 0.39 * Math.tanh((a - 0.5) / 0.39)); // slope 1 at the knee: no kink
});

// An AudioWorklet module's URL (or the wasm's) with the web deploy's build: deploy.yml stamps <meta name="build"> and
// ?v= on index.html's own links only, so a phone could run an old worklet with new code. dev (desktop, tests): the file.
const workletUrl = (file, build = document.querySelector('meta[name="build"]')?.content) => (build && build !== 'dev' ? `${file}?v=${build}` : file);
// A block of samples' { peak, rms } in dBFS, −100 for silence: pf-host's levels scale, so every meter reads one way
const dbfs = (samples) => {
  let peak = 0,
    sum = 0;
  for (const v of samples) {
    peak = Math.max(peak, Math.abs(v));
    sum += v * v;
  }
  return { peak: Math.max(-100, 20 * Math.log10(peak)) || -100, rms: Math.max(-100, 10 * Math.log10(sum / samples.length)) || -100 }; // a NaN sample would freeze the meter
};
// A strip's input trim in dB (saved and sent): half-dB steps, −24 to +24; unset or junk is 0
const trimOf = (v) => (v != null && Number.isFinite(+v) ? Math.min(24, Math.max(-24, Math.round(+v * 2) / 2)) : 0);
// The input before its trim (raw: the converter, ≥ −0.1 dBFS is a clip there) and after it (peak), from the raw peak
const inLevelOf = (raw, trim) => ({ raw, peak: raw > -100 ? raw + trimOf(trim) : -100 });
// A strip's pan (saved and sent): -1 (left) to 1 (right) in hundredths; unset or junk is 0 (centre)
const panOf = (v) => (v != null && Number.isFinite(+v) ? Math.min(1, Math.max(-1, Math.round(+v * 100) / 100)) : 0);
// Pan as a balance, pf-host's law (its strips, the jam's tracks): [left, right] gains, unity on both sides at centre (so
// centre changes nothing), hard left the left at unity and the right silent. A mono source goes on both sides first, so it
// pans as a mono source; a stereo one keeps its image. Not a StereoPannerNode: equal-power, a mono source 3 dB down at centre
const balance = (pan) => [Math.min(1, 1 - pan), Math.min(1, 1 + pan)];
// The balance on a context: `wide` (a mono source on both sides) -> a splitter -> a gain per side (l, r) -> `merge`
function panNodes(ctx) {
  const wide = new GainNode(ctx, { channelCountMode: 'explicit', channelCount: 2 });
  const split = new ChannelSplitterNode(ctx, { numberOfOutputs: 2 }),
    merge = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
  const l = new GainNode(ctx),
    r = new GainNode(ctx);
  wide.connect(split);
  split.connect(l, 0).connect(merge, 0, 0);
  split.connect(r, 1).connect(merge, 0, 1);
  return { wide, l, r, merge, nodes: [wide, split, l, r, merge] };
}
// The built-in EQ of a browser strip (and a jam track) on a context: pf-host's built-in EQ's bands (pf-fx.h PfEq: a 120 Hz
// low shelf, a Q 1 peak, a 6 kHz high shelf; Web Audio's shelves are its Q 0.707) and a high-pass, as BiquadFilterNodes:
// no added delay. src -> [high-pass, low, mid, high]; eqApply sets presets.js eqOf's values (flat: each passes it as is).
function eqNodes(ctx, src) {
  const f = (type, frequency, Q = 1) => new BiquadFilterNode(ctx, { type, frequency, Q }); // a shelf ignores Q (its slope is 1)
  const nodes = [f('lowshelf', 80, -3.0103), f('lowshelf', 120), f('peaking', 1000), f('highshelf', 6000)]; // the high-pass's Q is in dB: Butterworth's 0.707
  nodes.reduce((a, b) => a.connect(b), src);
  return nodes;
}
// to(param, value): set it, or glide (rtc.strip's)
function eqApply(nodes, eq, to) {
  const [hp, low, mid, high] = nodes,
    e = eqOf(eq) ?? eqOf({});
  const type = e.hp ? 'highpass' : 'lowshelf'; // off: a 0 dB shelf passes it as is
  if (hp.type !== type) hp.type = type;
  if (e.hp) hp.frequency.value = e.hp;
  to(low.gain, e.low);
  to(mid.gain, e.mid);
  to(mid.frequency, e.freq);
  to(high.gain, e.high);
}

// typed loosely: Object.assign adds its parts below (noise suppression, the native engine), and other files read them (S6)
/** @type {Record<string, any>} */
const rtc = {
  myId: null,
  // Tailscale/LAN connect directly; STUN finds a direct path across the internet. The room server replaces this with
  // Cloudflare STUN + TURN when it has TURN set up, for networks that block direct paths.
  iceServers: [{ urls: 'stun:stun.l.google.com:19302' }, { urls: 'stun:stun.cloudflare.com:3478' }], // two providers, if one is down
  sendSignal: /** @type {(to: number, data: any) => any} */ (() => {}), // (to, data) set by app.js
  onRemoteStream: () => {}, // (peerId, stream) called once per track; stream may gain tracks
  onRemoteStreamEnded: () => {}, // (peerId, stream)
  onPeerClosed: () => {}, // (peerId)
  onPeerState: () => {}, // (peerId, connectionState): the call tiles' Connecting…
  onShareEnded: () => {}, // ()
  onWatchers: () => {}, // () a friend started or stopped watching our share (peer.watching)
  onCameraEnded: () => {}, // ()
  peers: new Map(),
  mic: null,
  // the guitar track (rtc.gbus's stream): pf-host's call PCM (Low latency strips, the backing track, the jam song) on its
  // own sender per peer, so each friend sets its volume apart from the voice. Made with the first Low latency strip and
  // kept until the mix stops (its sender too: renegotiated once per peer, never per rebuild)
  guitar: null,
  stereo: false,
  quality: 'max', // Audio quality: a key of QUALITY (sdp.js); voice.js loads the device's saved choice
  maxAll: false, // Max everything: speech at the music rate too (micRate in sdp.js); saved per device
  inputs: [{ id: '', gain: 1, muted: false }], // devices summed into what we send; id '' = system default
  mixParts: [], // the mix's strips (rtc.strip), one per input
  actx: null,
  micOn: true,
  share: null, // { stream, fps, bitrate }
  camera: null, // { stream, fps, bitrate }
  // streamId -> 'camera' | 'guitar', from the sender's { label } signal (sent before its tracks are offered, on the same
  // socket). Unlabelled video is a screen share, unlabelled audio a voice or share sound (also what older versions send).
  remoteKinds: new Map(),

  micConstraints(input) {
    // Stereo/music mode turns off all voice processing (it would collapse audio to mono and eat music).
    const processing = !this.stereo;
    return {
      audio: {
        deviceId: input.id ? { exact: input.id } : undefined,
        channelCount: this.stereo ? 2 : 1,
        sampleRate: 48000,
        echoCancellation: processing,
        noiseSuppression: this.noise(input).ns === 'standard', // the browser's own: on in voice mode unless changed
        autoGainControl: processing && input.agc !== false // Auto level: the browser's own (gain only, slow), never in music mode (it would ride your playing)
      }
    };
  },

  async openInput(input) {
    try {
      return await navigator.mediaDevices.getUserMedia(this.micConstraints(input));
    } catch (e) {
      if (e.name !== 'OverconstrainedError' || !input.id) throw e;
      // the same device on another USB port (or PipeWire profile) gets another id: find it by its saved name. Only one
      // such device, and not hardware another strip is on (two "USB Audio CODEC"s: a voice mic must not become the guitar).
      // The new id is saved in use(), so two strips on one moved interface both find it.
      const mics = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'audioinput');
      const def = (mics.find((d) => d.deviceId === 'default') ?? mics[0])?.groupId; // the system default (Firefox, Safari: listed first)
      const taken = new Set(
        this.inputs
          .filter((x) => x !== input && !x.app && !(x.type && !x.id)) // an app's id '' is no mic, nor a Low latency strip's (pf-host's interface)
          .map((x) => (x.id ? mics.find((d) => d.deviceId === x.id)?.groupId : def))
          .filter(Boolean)
      );
      const named = mics.filter((d) => input.label && d.label === input.label && !taken.has(d.groupId));
      if (named.length === 1 && named[0].deviceId !== input.id) {
        return Object.assign(await this.openInput({ ...input, id: named[0].deviceId }), { movedTo: named[0].deviceId });
      }
      // a voice uses the system default, and keeps the saved id for when it's plugged back in (ondevicechange). Not when
      // another strip is on it: summed twice, and a DAW strip with Hear on would feed back (getMic: this strip's error)
      if (taken.has(def)) throw Object.assign(new Error(`${input.label || 'This input'} isn't plugged in.`), { name: 'OverconstrainedError' });
      return navigator.mediaDevices.getUserMedia(this.micConstraints({ ...input, id: '' }));
    }
  },

  // One input: send the device as-is (no added delay). Two or more, or one with Strong noise suppression or the gate:
  // through Web Audio into one stereo track.
  // the one Web Audio engine for the whole app: mixer, meters and speaking lights
  audio() {
    if (!this.actx) {
      // latencyHint 0 on the Mac app only: CoreAudio's 128-frame buffer, ~5 ms less Listen delay; Windows' virtual
      // devices broke at 0 (notes/mixer.md). More than 5 underruns in a minute (friends hear them: this engine makes
      // the sent mix too) sets safeHint: 'interactive' from the next launch
      const low = window.pingFloyd && /Mac/.test(navigator.platform) && !localStorage.safeHint;
      this.actx = new AudioContext({ latencyHint: low ? 0 : 'interactive', sampleRate: 48000 });
      let was; // the count a minute ago (none in the first minute: the first callbacks underrun everywhere)
      const watch =
        low &&
        setInterval(() => {
          const n = this.actx.playbackStats?.underrunEvents ?? 0;
          if (was !== undefined && n - was > 5) {
            localStorage.safeHint = '1';
            clearInterval(watch);
          }
          was = n;
        }, 60000);
      this.setOutput(this.outputId);
      this.loadProtect();
    } // Protect's module early: the first mix needn't wait for it
    else if (this.asleep) {
      this.asleep = false;
      this.actx.resume();
    } // stopMic suspended it: whatever uses it wakes it
    return this.actx;
  },
  // The "Play friends through" device (mixer.js): Listen and Solo play there too. Moving the engine's sink doesn't touch
  // what we send (measured: the MediaStreamDestination's sine stays continuous across sink changes).
  outputId: '',
  setOutput(id) {
    this.outputId = id;
    if (this.actx && this.actx.sinkId !== id) this.actx.setSinkId?.(id).catch((e) => console.warn('setSinkId', e));
  },
  part(input) {
    return this.mixParts.find((p) => p.input === input) ?? input?.jamPart; // jamPart: a mix track's rack (jam-timeline.js trackRack)
  }, // by input: mixParts keeps the old order until a rebuild ends
  // one plain mic is sent as is: no Web Audio, so no bus soft clip and no added delay
  direct() {
    const [lone] = this.inputs;
    return (
      this.inputs.length === 1 &&
      !lone.app &&
      !lone.type &&
      lone.send !== false &&
      !this.processed(lone) &&
      !eqOn(lone.eq) &&
      !trimOf(lone.trim) &&
      !panOf(lone.pan) &&
      !(this.stereo && [0, 1].includes(lone.channel))
    );
  },

  // Builds the mix from rtc.inputs, keeping what the mix on air already has (the persistent bus): a web strip whose `sig`
  // (what its nodes were built from) is unchanged and whose track still runs on its device is reused as is; a changed one
  // keeps its device, as a clone of its track, when its constraints are the same (`streamSig`: e.g. the lone mic joining a
  // mix; not the track itself: a second MediaStreamSource on one track starved both, a third of the energy at the
  // receiver, measured). So adding, removing or changing one strip opens or closes only that input. While the mix stays
  // mixed the bus (and so rtc.mic, the track peers have) stays: only the direct path <-> mix switch swaps the track.
  // rebuildMic closes what wasn't kept.
  async getMic() {
    const guitar = this.inputs.some((i) => i.type === 'guitar' || i.music); // a guitar or a DAW strip (Add input's preset): music mode, no voice processing
    if (guitar && !this.stereo) this.guitarStereo = this.stereo = true;
    else if (!guitar && this.guitarStereo) this.guitarStereo = this.stereo = false; // the guitar turned it on: voice mode is back
    const jam = this.onlyJam(),
      inputs = jam ? this.inputs.filter((i) => i.type === 'guitar') : this.inputs;
    if (inputs.some((i) => this.processed(i))) await this.loadNoise(); // on failure processed() turns false
    const was = this.mixParts,
      direct = !jam && this.direct(),
      hasApp = inputs.some((i) => i.app);
    const streamSig = (input) => JSON.stringify(this.micConstraints(input));
    const sig = (input) => JSON.stringify(input.app ? [input.app] : [streamSig(input), this.noise(input), this.stereo && input.channel, direct ? 'direct' : hasApp]); // a direct part never serves a mix: it has no send
    const live = (p) => {
      const t = p.stream?.getAudioTracks()[0];
      return !p.error && !p.closed && (!t || (t.readyState === 'live' && (!p.input.id || t.getSettings().deviceId === p.input.id)));
    };
    const old = (input) => was.find((p) => p.input === input && !p.native && live(p));
    const open = async (input) => {
      const p = old(input);
      return p?.stream && p.streamSig === streamSig(input) ? new MediaStream(p.stream.getAudioTracks().map((t) => Object.assign(t.clone(), { enabled: true }))) : this.openInput(input);
    }; // enabled: a direct mic's Send off or Mute disabled it
    if (direct) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const [input] = this.inputs,
        keep = old(input);
      if (keep?.sig === sig(input)) return { stream: keep.stream, parts: [keep], direct: true };
      const stream = await open(input),
        gain = new GainNode(this.audio()),
        source = this.actx.createMediaStreamSource(stream);
      source.connect(gain);
      const raw = source.connect(new AnalyserNode(this.actx, { fftSize: 2048 })); // the converter clip warning (no trim: it isn't direct with one)
      return { stream, parts: [this.strip({ input, stream, source, gain, pre: gain, raw, sig: sig(input), streamSig: streamSig(input) })], direct: true };
    }
    this.audio().resume(); // not awaited: outside a tap (a reconnect) a browser holds it until one; voice must not wait
    if (!this.bus || !this.gbus) await this.loadProtect(); // before a bus is made
    const bus = this.bus ?? this.makeBus();
    const parts = [],
      made = [];
    // the interface strips all run in pf-host, on one interface; its PCM (the strips with Send on, and the track, mixed
    // there) comes in once, straight onto the guitar bus (its own track: rtc.guitar), and stays while the device does
    const guitars = inputs.filter((i) => i.type === 'guitar');
    const gbus = this.gbus ?? (guitars.length ? this.makeBus() : null);
    const nat = guitars.length ? await this.openNatives(guitars, this.nat).catch((e) => ({ error: e.message })) : null;
    try {
      for (const input of inputs) {
        if (input.type === 'guitar') {
          parts.push(this.strip({ ...this.nativePart(input, nat), input }));
          continue;
        } // pf-host's: no nodes here
        const keep = !input.app && old(input); // an app is captured again: its process may have gone (no event says so) or come back
        if (keep?.sig === sig(input)) {
          parts.push(keep);
          continue;
        }
        // an app that's closed (or Windows 10) becomes a silent strip showing why, instead of blocking voice
        const part = input.app
          ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : await open(input).then(
              (stream) => ({ stream, streamSig: streamSig(input) }),
              (e) => {
                if (e.name !== 'OverconstrainedError') throw e; // a missing device fails its strip; anything else the build
                return { error: e.message };
              }
            );
        const gain = new GainNode(this.actx, { gain: input.gain });
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        let src = part.node ?? (part.stream && this.actx.createMediaStreamSource(part.stream));
        if (part.stream) src = this.pick((part.source = src), input);
        if (part.stream) {
          // the trim, before everything else (meters, Solo, a take, the gate, the fader); raw: what the converter gave
          src.connect((part.raw = new AnalyserNode(this.actx, { fftSize: 2048 }))); // 43 ms: the 30 fps meters miss no peak
          src = src.connect((part.trim = new GainNode(this.actx, { gain: 10 ** (trimOf(input.trim) / 20), channelCount: src.channelCount, channelCountMode: src.channelCountMode }))); // a picked In 1/2 stays mono (jam.js reads it)
        }
        if (part.stream && this.processed(input)) src = this.denoise(src, input, part);
        if (part.stream) src = (part.eq = eqNodes(this.actx, src)).at(-1); // always (flat passes it as is): a band moved never rebuilds
        if (hasApp && part.stream) src = src.connect((part.delay = new DelayNode(this.actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }))); // a jam take counts it (jam.js selfOf)
        // Send and Mute gate the strip into what friends hear; Listen and the meter stay post-fader, so Send off is practising
        // privately. Silent until applyStrips: on a bus already on air, a replaced strip's new part comes in as the old one goes.
        // The pan after the fader, before the send and Listen (as in a DAW); the meter before it (the fader's level)
        const send = new GainNode(this.actx, { gain: 0 }),
          pan = panNodes(this.actx);
        src?.connect(gain);
        gain.connect(pan.wide);
        pan.merge.connect(send).connect(bus.gain);
        gain.connect(meter);
        const strip = this.strip({ ...part, input, pre: src, gain, pan, send, meter, sig: sig(input) });
        parts.push(strip);
        made.push(strip);
      }
    } catch (e) {
      made.forEach((p) => p.close());
      if (nat?.pcm !== this.nat) nat?.pcm?.stop(); // the interface, if this build opened it
      [bus, gbus].forEach((b) => b !== this.bus && b !== this.gbus && this.dropBus(b)); // buses this build made
      throw e;
    }
    nat?.node?.connect(gbus.gain); // only now: a changed device's old PCM goes in rebuildMic's same task, never both on the bus
    nat?.vnode?.connect(bus.gain); // pf-host's voice bus (vocal strips) is a voice: on the voice track, not the guitar's
    return { stream: bus.dest.stream, parts, jam, bus, gbus, pcm: nat?.pcm };
  },
  // gain 0.25 -> Protect (`limit`, once its module loaded) -> soft clip (`out`) -> a stereo destination (mono inputs land in
  // the center, stereo inputs stay stereo); `meter` reads what's sent (the master meter: no second source on a sent track)
  makeBus() {
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2;
    const gain = new GainNode(this.actx, { gain: 0.25 }),
      out = new WaveShaperNode(this.actx, { curve: SOFT_CLIP }),
      meter = new AnalyserNode(this.actx, { fftSize: 512 });
    // its ceiling 0.25 here is the strips' sum at 0 dBFS: only peaks past full scale are turned down, and the soft clip
    // shapes −6..0 dBFS as without it; off, or without the module, the soft clip alone still keeps it under −1 dBFS
    const limit = this.protectOk ? new AudioWorkletNode(this.actx, 'protect', { processorOptions: { ceiling: 0.25 } }) : null,
      bus = { dest, gain, out, meter, limit, gr: 0 };
    if (limit) {
      limit.port.postMessage({ on: this.protect });
      limit.port.onmessage = (e) => {
        bus.gr = e.data.gr;
      };
      limit.onprocessorerror = () => {
        gain.disconnect();
        gain.connect(out);
        bus.gr = 0;
      }; // a crashed worklet outputs silence: bypass it
    }
    (limit ? gain.connect(limit) : gain).connect(out).connect(dest);
    out.connect(meter);
    return bus;
  },
  // a bus no mix uses any more: its worklet and its track stop
  dropBus(b) {
    b?.limit?.port.postMessage('close');
    // a suspended engine (stopMic) never runs it to its end: until then its listeners and outputs held the whole bus (#394)
    if (b?.limit) {
      b.limit.port.onmessage = b.limit.onprocessorerror = null;
      b.limit.disconnect();
    }
    b?.dest.stream.getTracks().forEach((t) => t.stop());
  },
  // what the voice track sends, as one analyser (the master meter, your speaking light): a mix's bus meter, or a direct
  // mic's one tap off its part's source; never a new MediaStreamSource on the sent track (a second one starved both, measured)
  micMeter() {
    if (this.bus) return this.bus.meter;
    const p = this.micDirect && this.mixParts[0];
    return p?.source ? (p.sent ??= p.source.connect(new AnalyserNode(this.actx, { fftSize: 512 }))) : null;
  },
  // Protect from clipping (protect.js): saved (mixer.js), on by default; live on both buses
  protect: true,
  setProtect(on) {
    this.protect = on;
    [this.bus, this.gbus].forEach((b) => b?.limit?.port.postMessage({ on }));
  },
  // its module, once; never throws or hangs (a mix must build without it)
  loadProtect() {
    return (this.protectLoad ??= this.within(this.audio().audioWorklet.addModule(workletUrl('protect.js'))).then(
      () => {
        this.protectOk = true;
      },
      (e) => {
        this.protectError = e?.message || String(e);
        console.warn('Protect from clipping unavailable', e);
      }
    ));
  },

  // Another app's sound (by process name) as a Web Audio node, fed by the main process. Windows 11 only.
  // name null: every sound except Ping Floyd's own.
  async openApp(name) {
    const { node, out: stop } = await this.pcmNode('app', (key) => window.pingFloyd.startAppAudio(key, name));
    return {
      node,
      stop: () => {
        stop();
        node.port.postMessage('close');
        node.disconnect();
      }
    }; // 'close': the worklet ends
  },
  appKeys: 0,
  // An app-audio worklet node fed by main: start(key) makes main post on key's port (float: pf-host's float32, else
  // 16-bit). -> { node, out: what start resolved to }; a failure closes the node
  async pcmNode(kind, start, float) {
    await this.module('app-audio.js');
    const node = new AudioWorkletNode(this.actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2], ...(float && { processorOptions: { float: true } }) });
    const key = `${kind}${++this.appKeys}`;
    const out = await this.pcmInto(node, key, () => start(key)).catch((e) => {
      node.port.postMessage('close');
      throw e;
    }); // its worklet ends
    return { node, out };
  },
  // An AudioWorklet module on ctx, loaded once per context; a failed load is tried again next time (a cached rejection
  // failed every later Add app or Low latency open until a reload)
  modules: new WeakMap(),
  module(file, ctx = this.audio()) {
    const has = this.modules.get(ctx) ?? new Map();
    this.modules.set(ctx, has);
    if (!has.has(file))
      has.set(
        file,
        ctx.audioWorklet.addModule(workletUrl(file)).catch((e) => {
          has.delete(file);
          throw e;
        })
      );
    return has.get(file);
  },
  // Main's PCM stream key straight into node's worklet (preload passes its MessagePort on by window.postMessage), so a
  // stall of this thread can't starve the worklet. start() makes main send it; resolves to what start resolves to.
  async pcmInto(node, key, start) {
    let got;
    const port = new Promise((resolve) =>
      addEventListener(
        'message',
        (got = (e) => {
          if (e.source === window && e.data?.pcmPort === key) resolve(e.ports[0]);
        })
      )
    );
    try {
      const out = await start();
      const pcm = await port;
      node.port.postMessage({ pcm }, [pcm]);
      return out;
    } finally {
      removeEventListener('message', got);
    }
  },

  // Keeps your playing in time with an app's sound for friends. The app's sound is grabbed before it reaches your
  // speakers, then waits ~30 ms (10 ms capture period + 20 ms worklet buffer). What you play along to is late by your
  // speaker latency, and your mic adds its input latency, so live inputs are delayed only by what's left over.
  // shortcut: estimated from reported latencies, not measured; measure with a headphone-out -> interface-in cable.
  liveDelay(stream) {
    return Math.max(0, 0.03 - (this.selfLatency(stream.getAudioTracks()[0]) ?? this.actx.baseLatency + 0.02));
  },
  // How late you hear an input yourself, in s: its capture latency (track.stats; getSettings().latency is a constant
  // 10 ms) + the engine's base + output latency (they add up). null while outputLatency reads 0: nothing played yet.
  selfLatency(track) {
    const out = this.actx?.outputLatency;
    return out ? (track?.stats?.averageLatency || 10) / 1000 + this.actx.baseLatency + out : null;
  },

  // Which input of a 2-channel device: channel 0 = In 1, 1 = In 2 (mono, centred). null: as it is (stereo in music
  // mode). A voice input opens 2 channels only in music mode, so it picks only then: a vocal mic on In 2 no longer
  // carries the guitar on In 1.
  pick(src, input) {
    if (![0, 1].includes(input.channel) || !this.stereo) return src;
    const pick = new GainNode(this.actx, { channelCount: 1, channelCountMode: 'explicit' });
    src.connect(new ChannelSplitterNode(this.actx, { numberOfOutputs: 2 })).connect(pick, input.channel);
    return pick; // a mono device has no In 2: that strip is silent
  },

  // A mix part as a strip, backend web (its fader `gain`, Send/Mute gate `send`, analyser `meter`, Listen/Solo taps) or
  // native (pf-host's mix for its key; no Web Audio nodes: the shared PCM goes straight onto the bus). set(patch): the
  // input's state onto it, a live change gliding 10 ms; set() at once, routing Listen/Solo once on air. level(): post-fader
  // dBFS. close() (once).
  strip(part) {
    const { input, gain, send } = part; // a native strip has none: pf-host mixes it
    let tap; // a direct mic's meter, made when first read (it has no `meter`: that marks a Web Audio mix)
    const native = () =>
      window.pingFloyd.native
        .call('mix', {
          key: input.key,
          gain: input.gain > 0 ? 20 * Math.log10(input.gain) : -100,
          send: this.sends(input),
          monitor: !!input.listen,
          solo: !!input.solo,
          trim: trimOf(input.trim),
          pan: panOf(input.pan)
        })
        .catch(() => {});
    const web = (patch) => {
      const to = (param, v) => (patch ? param.setTargetAtTime(v, this.actx.currentTime, 0.01) : (param.value = v)); // no zipper clicks
      to(gain.gain, input.gain); // a direct mic's gain is only its Listen tap
      if (part.trim) to(part.trim.gain, 10 ** (trimOf(input.trim) / 20));
      if (part.pan) balance(panOf(input.pan)).forEach((v, k) => to([part.pan.l, part.pan.r][k].gain, v));
      if (part.eq && (!patch || 'eq' in patch)) eqApply(part.eq, input.eq, to);
      if (part.gate) part.gate.parameters.get('threshold').value = input.threshold ?? -50; // at once (the gate's attack and release smooth it); a part made during a rebuild takes a moved slider
      if (send) to(send.gain, this.sends(input) ? 1 : 0);
      if (patch || !this.monitor || !this.mixParts.includes(part)) return;
      const post = part.pan?.merge ?? gain; // a direct mic has no pan (it isn't direct with one)
      for (const node of [part.pre, gain, part.pan?.merge])
        try {
          node?.disconnect(this.monitor);
        } catch {} // wasn't connected
      // Listen: after the fader and pan; while any strip is soloed, only soloed ones, before them (PFL)
      const soloing = this.inputs.some((x) => x.solo);
      (soloing ? (input.solo ? part.pre : null) : input.listen ? post : null)?.connect(this.monitor);
    };
    return Object.assign(part, {
      set: (patch) => {
        if (part.native) native();
        else if (gain) web(patch);
      }, // neither: a guitar strip in error, silent
      level: () =>
        part.native || !gain
          ? (nativeState.levels?.[input.key] ?? { peak: -100, rms: -100 }) // pf-host's: the PCM part carries every sent strip and the track
          : this.levelOf(part.meter ?? (tap ??= gain.connect(new AnalyserNode(this.actx, { fftSize: 512 })))),
      // its input's peak before the trim (raw) and after it, dBFS; null: none (an app, a strip in error)
      inLevel: () => {
        if (part.native) return inLevelOf(nativeState.levels?.[input.key]?.in ?? -100, input.trim); // pf-host's raw input peak
        if (!part.raw) return null;
        part.raw.getFloatTimeDomainData((part.rawBuf ??= new Float32Array(2048)));
        return inLevelOf(dbfs(part.rawBuf).peak, input.trim);
      },
      close: () => {
        if (part.closed) return;
        part.closed = true;
        const { stream, stop, pre, source, rnnoise, gate } = part;
        stream?.getTracks().forEach((t) => t.stop());
        stop?.();
        pre?.disconnect();
        gain?.disconnect();
        send?.disconnect();
        part.trim?.disconnect();
        part.eq?.forEach((n) => n.disconnect());
        part.pan?.nodes.forEach((n) => n.disconnect());
        [source, rnnoise].forEach((n) => n?.disconnect()); // the gate's level analyser is rendered while anything feeds it
        [rnnoise, gate].forEach((n) => n?.port.postMessage('destroy')); // worklets run until told to stop
      }
    });
  },
  levelOf(analyser) {
    analyser.getFloatTimeDomainData((this.levelBuf ??= new Float32Array(512)));
    return dbfs(this.levelBuf);
  },

  // The mix (and a guitar's interface) runs while anything holds it: 'voice', 'mixer' (the dialog is open), 'jam' (the jam
  // room is open). Voice is one destination of it: joining uses the running mix, leaving keeps it while the others hold.
  // An open song alone builds only the Guitar strip (pf-host): the voice mics stay closed (no OS mic light); voice or
  // the mixer then rebuild it whole, and back to the guitar when only the song holds it again.
  holds: new Set(),
  // a mix of only Low latency strips (no mic open: no OS mic light) outlives its last hold this long, so closing the song
  // and opening the mixer (or the other way round) doesn't close and reopen the interface (its plug-ins, a pop)
  grace: 30000,
  trackPlaying: false, // pf-host's backing track (native-strip.js keeps it from its track events)
  onlyJam() {
    return this.holds.size === 1 && this.holds.has('jam');
  },
  hold(why) {
    clearTimeout(this.graceTimer);
    this.holds.add(why);
    const whole = () => (this.mic && this.mixJam && !this.onlyJam() ? this.restartMic() : this.mic); // the guitar-only mix: now the whole mix
    if (this.mic) return Promise.resolve(whole());
    return (this.starting ??= this.restartMic().finally(() => {
      this.starting = null;
    })).then(whole);
  },
  release(why) {
    clearTimeout(this.graceTimer);
    this.holds.delete(why);
    if (!this.holds.size) {
      // a playing backing track stops now, not cut mid-bar 30 s later, unseen with the mixer closed
      if (this.mixParts.length && this.mixParts.every((p) => p.native) && !this.trackPlaying)
        this.graceTimer = setTimeout(() => {
          if (!this.holds.size) this.stopMic();
        }, this.grace);
      else this.stopMic();
    } else if (this.onlyJam() && this.mic && !this.mixJam) this.restartMic().catch(() => {}); // close the voice mics
  },
  // What the mix's state says, applied to a mix's strips: a Send, Mute or fader change made while it was being built
  // reached only the old parts (rtc.part looks up the mix on air)
  applyStrips(parts) {
    parts.forEach((p) => p.set());
    this.sendTrack(parts);
  },

  // Puts a new mix on air.
  use({ stream, parts, direct, jam, bus, gbus, pcm }) {
    this.mic = stream;
    this.gbus = gbus ?? this.gbus; // a direct mix keeps it (silent): the guitar's senders stay
    this.guitar = this.gbus?.dest.stream ?? null;
    this.mixParts = parts;
    if (this.bus !== bus) this.dropBus(this.bus); // a direct mix drops it: its worklet stops
    this.bus = bus ?? null; // a Web Audio mix's bus, kept by the next build (getMic)
    this.nat = pcm ?? null; // pf-host's PCM into it, kept while the device is the same (openNatives)
    this.micDirect = !!direct; // the mix on air (direct() reads the inputs, which may have changed since)
    this.mixJam = !!jam;
    parts.forEach((p) => {
      if (p.stream?.movedTo) p.input.id = p.stream.movedTo;
    }); // found by name (openInput)
    this.applyMicOn();
    this.applyMonitor();
    retapRec?.(); // a jam take's browser strips follow their new parts (jam.js)
    return stream;
  },

  setListen(i, on) {
    this.inputs[i].listen = on;
    this.applyMonitor();
  },
  setSolo(i, on) {
    this.inputs[i].solo = on;
    this.applyMonitor();
  },
  // What you hear yourself on the output you play friends through (setOutput); never sent. Listen = the strip after its
  // fader (Mute only affects friends). While any strip is soloed you hear only soloed strips, before the fader (PFL), so you
  // can check an input before bringing it up. Friends' mix is untouched. Deafen (deaf) silences it too. A native strip is
  // heard on the interface's own outputs, not here (the browser's output path is ~50 ms): its set() tells pf-host.
  applyMonitor() {
    this.monitor ??= new GainNode(this.audio());
    this.monitor.gain.value = this.deaf ? 0 : 1;
    this.monitor.connect(this.actx.destination);
    this.applyStrips(this.mixParts);
    // pf-host's master switch (the strips, the backing track, the song, the click): on, so the song and the click play with
    // every Hear off (each strip's own monitor is its Hear); off while deafened, or while only a browser strip is soloed
    const soloing = this.inputs.some((x) => x.solo),
      natives = this.mixParts.filter((p) => p.native);
    if (natives.length) window.pingFloyd.native.call('monitor', { on: !this.deaf && (!soloing || natives.some(({ input }) => input.solo)) }).catch(() => {});
  },

  setQuality(q, maxAll = this.maxAll) {
    this.quality = localStorage.audioQuality = q;
    this.maxAll = maxAll;
    localStorage.audioMaxAll = maxAll ? 'on' : 'off';
    this.peers.forEach((p) => {
      p.up = [];
      this.tune(p);
    });
  },
  async setStereo(on) {
    this.stereo = on;
    return this.restartMic();
  },

  // Send: is the strip in what friends hear. Live, unless it moves a lone input on or off the direct path (a rebuild).
  setSend(i, on) {
    const was = this.direct();
    this.inputs[i].send = on;
    if (was !== this.direct()) {
      this.applyMicOn(); // Send off on a direct mic: silent now, not when the rebuild ends
      return this.restartMic();
    }
    this.change(i, { send: on });
    return Promise.resolve(this.mic);
  },
  // Is the strip in what friends hear. Mute only affects friends, like Send off: Listen and the meter go on. A lone direct
  // input has no strip Mute (mixer.js unmutes it; its Mute lamp is the master mute)
  sends(input) {
    return input.send !== false && !input.muted;
  },
  setGain(i, gain) {
    this.change(i, { gain });
  },
  // Live; a lone mic's trim moving off or back to 0 also moves it off or onto the direct path: the caller rebuilds then
  // (rtc.direct() !== rtc.micDirect), once the slider is let go
  setTrim(i, db) {
    this.change(i, { trim: trimOf(db) || undefined });
  },
  setEq(i, eq) {
    this.change(i, { eq: eqOf(eq) });
  }, // live; any band off flat takes a lone mic off Direct (mixer.js rebuilds once it's let go)
  setPan(i, pan) {
    this.change(i, { pan: panOf(pan) || undefined });
  }, // the same: unset at centre; off it a lone mic isn't direct
  setInputMuted(i, muted) {
    this.change(i, { muted });
  },
  // A live change to strip i (no part yet: the mix being built takes it from the input, applyStrips)
  change(i, patch) {
    Object.assign(this.inputs[i], patch);
    this.part(this.inputs[i])?.set(patch);
    if ('send' in patch || 'muted' in patch) this.applyGuitar(); // a Low latency strip's: the guitar track may go on or off
  },

  // One rebuild at a time: an older rebuild finishing last would put a stale mix on air. One waiting is enough: it reads
  // this.inputs when it starts (rapid toggles would each reload a model, a stall of all our sound).
  restartMic() {
    const run = () => {
      this.queued = null;
      return this.rebuildMic();
    };
    return (this.queued ??= this.rebuilding = (this.rebuilding ?? Promise.resolve()).then(run, run));
  },

  // Builds the mix (no mic yet: the first, from hold), or changes the running one: only what changed (getMic), the kept
  // parts and the bus stay on air, and peers get a new track only when the stream changes (direct path <-> mix).
  async rebuildMic() {
    if (!this.holds.size) return null;
    const was = this.mic,
      next = await this.getMic();
    this.applyStrips(next.parts); // the new parts' sends come up here, in the same task the parts they replace close
    if (next.stream !== was) {
      const track = next.stream.getAudioTracks()[0];
      track.enabled = this.sending(next.direct); // before it goes on air: a muted user's new mix must not be heard while peers swap
      for (const peer of this.peers.values()) await peer.micSender?.replaceTrack(track);
    }
    // released meanwhile and stopped (stopMic closed the parts this build kept, or there was no mix yet): drop it. Released
    // into the grace (an all Low latency mix stays on air, rtc.mic still `was`): it goes on air below, the grace ends it
    if (this.mic !== was || (!this.holds.size && !was)) {
      next.parts.forEach((p) => p.close());
      next.pcm?.stop();
      if (next.stream !== this.mic) next.stream.getTracks().forEach((t) => t.stop());
      [next.bus, next.gbus].forEach((b) => b !== this.bus && b !== this.gbus && this.dropBus(b));
      return null;
    }
    this.mixParts.filter((p) => !next.parts.includes(p)).forEach((p) => p.close());
    if (next.stream !== was) was?.getTracks().forEach((t) => t.stop());
    if (this.nat !== next.pcm) this.nat?.stop();
    this.use(next);
    this.peers.forEach((p) => {
      if (this.guitar && !p.guitarSender) this.addGuitar(p);
      this.tune(p);
    }); // music mode's bitrate
    if (!this.holds.size) this.release(); // built during the grace: its timer again (or stopped now if it isn't all Low latency)
    return this.mic;
  },

  stopMic() {
    [this.mic, this.guitar].forEach((s) => s?.getTracks().forEach((t) => t.stop()));
    this.mixParts.forEach((p) => p.close());
    this.nat?.stop();
    [this.bus, this.gbus].forEach((b) => this.dropBus(b));
    this.mic = this.bus = this.nat = this.gbus = this.guitar = null;
    this.mixParts = [];
    // nothing holds the mix (voice, the mixer's Listen, a song, a riff; a clip buffer only runs in voice): the engine stops
    // too, else it renders silence all day and keeps the output device open; audio() wakes it
    if (this.actx) {
      this.asleep = true;
      this.actx.suspend();
    }
  },

  setMicOn(on) {
    this.micOn = on;
    this.applyMicOn();
  },
  applyMicOn() {
    this.mic?.getAudioTracks().forEach((t) => {
      t.enabled = this.sending(this.micDirect);
    });
    this.guitar?.getAudioTracks().forEach((t) => {
      t.enabled = this.guitarOn();
    });
    this.peers.forEach((p) => this.tune(p)); // a disabled track stops sending (tune: cbr would pad its silence to the full rate)
  },
  // The guitar track carries something only while pf-host's PCM feeds it (rtc.nat) and a strip on its bus is sent (Send on,
  // not muted; a vocal with amp None is on pf-host's voice bus: rack.voice, main's busOf) or the Song plays into the call.
  // Off (Mute, a jam take's, a vocal-only mix, every Send off, a direct mix, the last strip removed) it stays, silent, and
  // tune makes its sender inactive: no renegotiation, nothing sent (cbr would pad the silence to 510 kbps)
  guitarOn() {
    return this.micOn && !!this.nat && (this.trackSend || this.mixParts.some((p) => p.native && this.sends(p.input) && !p.native.rack?.voice));
  },
  // A Send, Mute, amp or Plays for change: re-tunes only when the guitar track goes on or off
  applyGuitar() {
    const t = this.guitar?.getAudioTracks()[0];
    if (!t || t.enabled === this.guitarOn()) return;
    t.enabled = !t.enabled;
    this.peers.forEach((p) => this.tune(p));
  },
  // a direct mix is the mic itself: its Send off must disable the track (a mix's Send is its own gain)
  sending(direct) {
    return this.micOn && !(direct && this.inputs[0]?.send === false);
  },

  // Make our peer connections match the set of people in voice.
  syncPeers(voiceIds) {
    if (!this.mic || !this.holds.has('voice')) return;
    // Only the lower id starts a call; the other side waits for the offer (handleSignal creates its end).
    // Both starting at once makes the polite side roll back its offer, and on a fresh launch that rolled-back
    // end sometimes never gathers network candidates (measured), so the call hangs.
    for (const id of voiceIds) if (id > this.myId && !this.peers.has(id)) this.createPeer(id);
    for (const id of [...this.peers.keys()]) if (!voiceIds.includes(id)) this.closePeer(id);
  },

  createPeer(id) {
    const pc = new RTCPeerConnection({ iceServers: this.iceServers });
    // "Perfect negotiation": both sides may offer; the polite one yields on collision.
    const peer = { id, pc, polite: this.myId > id, makingOffer: false, ignoreOffer: false, micSender: null, guitarSender: null, shareSenders: [], cameraSenders: [] };
    this.peers.set(id, peer);

    const micTrack = this.mic.getAudioTracks()[0];
    peer.micSender = pc.addTrack(micTrack, this.mic); // first: latency() takes the lowest mid as the voice
    if (this.guitar) this.addGuitar(peer);
    if (this.share) this.addShare(peer);
    if (this.camera) this.addCamera(peer);

    pc.onnegotiationneeded = async () => {
      try {
        peer.makingOffer = true;
        if (await this.setLocal(pc)) this.sendSignal(id, { description: pc.localDescription });
      } catch (e) {
        console.error('negotiation failed', e);
      } finally {
        peer.makingOffer = false;
      }
    };
    pc.onicecandidate = ({ candidate }) => candidate && this.sendSignal(id, { candidate });
    pc.ontrack = ({ streams: [stream] }) => {
      if (!stream) return;
      this.onRemoteStream(id, stream);
      stream.onremovetrack = () => {
        if (!stream.getTracks().length) this.onRemoteStreamEnded(id, stream);
      };
    };
    pc.onconnectionstatechange = () => {
      this.onPeerState(id, pc.connectionState);
      if (pc.connectionState === 'connected') {
        clearTimeout(peer.watchdog);
        this.tune(peer);
      }
      if (pc.connectionState === 'failed') pc.restartIce();
    };
    // Safety net: if a call hasn't connected in 10 s, the side that started it rebuilds both ends
    // (restartIce can't revive an end that never gathered candidates).
    if (!peer.polite) peer.watchdog = setTimeout(() => this.resetPeer(id), 10000);
    return peer;
  },

  addGuitar(peer) {
    this.sendSignal(peer.id, { label: { stream: this.guitar.id, kind: 'guitar' } }); // before the offer that carries it
    peer.guitarSender = peer.pc.addTrack(this.guitar.getAudioTracks()[0], this.guitar);
  },

  resetPeer(id) {
    this.sendSignal(id, { reset: true }); // the other side drops its end and waits for our new offer
    this.closePeer(id);
    this.createPeer(id);
  },

  closePeer(id) {
    clearTimeout(this.peers.get(id)?.watchdog);
    this.peers.get(id)?.pc.close();
    this.peers.delete(id);
    this.onPeerClosed(id);
  },

  // Our own offer/answer gets mungeOpus too: Chrome's Opus decoder takes its channel count from the local description's
  // stereo=1, so without it every friend heard us in mono. False when a remote offer came in meanwhile (handleSignal answers it).
  async setLocal(pc) {
    const want = pc.signalingState === 'stable' ? 'stable' : 'have-remote-offer';
    const d = await (want === 'stable' ? pc.createOffer() : pc.createAnswer());
    if (pc.signalingState !== want) return false;
    try {
      await pc.setLocalDescription({ type: d.type, sdp: mungeOpus(d.sdp) });
    } catch (e) {
      if (pc.signalingState !== want) return false; // glare: their offer landed while ours was set, not a refused edit
      console.warn('stereo SDP refused', e); // a browser that refuses an edited local SDP still gets a call (in mono)
      await pc.setLocalDescription();
    }
    return true;
  },

  async handleSignal(from, { description, candidate, reset, label, watch }) {
    if (reset) return this.closePeer(from);
    // a friend watching our share or not (voice.js's Watch): tune turns our share's senders on or off for them
    if (typeof watch === 'boolean') {
      const p = this.peers.get(from);
      if (p) {
        p.watching = watch;
        this.tune(p);
        this.onWatchers();
      }
      return;
    }
    // may arrive before we have a peer for them (they start the call): keep it by stream id
    if (label) return typeof label.stream === 'string' && ['camera', 'guitar'].includes(label.kind) && this.remoteKinds.set(label.stream, label.kind);
    let peer = this.peers.get(from);
    if (!peer) {
      if (!this.mic || !this.holds.has('voice') || description?.type !== 'offer') return; // not in voice (the mixer alone runs the mix), or a stale answer: only an offer starts our end
      peer = this.createPeer(from);
    }
    const { pc } = peer;
    try {
      if (description) {
        const collision = description.type === 'offer' && (peer.makingOffer || pc.signalingState !== 'stable');
        peer.ignoreOffer = !peer.polite && collision;
        if (peer.ignoreOffer) return;
        await pc.setRemoteDescription({ type: description.type, sdp: mungeOpus(description.sdp) });
        if (description.type === 'offer' && (await this.setLocal(pc))) this.sendSignal(from, { description: pc.localDescription });
        this.tune(peer);
      } else if (candidate) {
        await pc.addIceCandidate(candidate).catch((e) => {
          if (!peer.ignoreOffer) throw e;
        });
      }
    } catch (e) {
      console.error('signal from', from, e);
    }
  },

  // Bitrate / framerate caps per sender. Only works once negotiated (encodings exist), so it's called often.
  // a music mix on the voice track (a DAW or app strip, music mode by hand), not just a guitar's own track turning stereo on
  musicOnMic() {
    return this.stereo && (!this.guitarStereo || this.inputs.some((i) => i.music || i.app));
  },
  tune(peer) {
    const lv = peer.back?.level ?? 0; // upload strain's back-off (backOff): the instrument, share and camera; never the voice
    for (const sender of peer.pc.getSenders()) {
      if (!sender.track) continue;
      const params = sender.getParameters();
      if (!params.encodings?.length) continue;
      const enc = params.encodings[0];
      // Audio quality (QUALITY in sdp.js): only the rate; the track's channels and processing are the mixer's
      if (sender === peer.micSender) enc.maxBitrate = micRate(this.quality, this.musicOnMic(), this.maxAll);
      else if (sender === peer.guitarSender) enc.maxBitrate = cut(QUALITY[this.quality].instrument, lv, 64000);
      // muted (or Send off on a direct mic): send nothing, not cbr's full rate of silence (measured 510 kbps vs VBR's 2)
      if (sender === peer.micSender || sender === peer.guitarSender) enc.active = sender.track.enabled;
      else if (sender.track.kind === 'audio')
        enc.maxBitrate = cut(256000, lv, 64000); // shared app/system audio
      else if (peer.cameraSenders.includes(sender)) {
        if (!this.camera) continue;
        enc.maxBitrate = cut(this.camera.bitrate, lv, 500000);
        enc.maxFramerate = this.camera.fps;
      } else if (this.share) {
        enc.maxBitrate = cut(this.share.bitrate, lv, 500000);
        enc.maxFramerate = this.share.fps;
        // Measured: other modes start at ~417x269 from the low initial bandwidth estimate and climb back very slowly.
        params.degradationPreference = 'maintain-resolution';
      }
      // a friend not watching gets none of the share, its sound too (no renegotiation). Undefined (an older app that never
      // says, or before its {watch: false} arrives) still gets it.
      if (peer.shareSenders.includes(sender)) enc.active = peer.watching !== false;
      sender.setParameters(params).catch((e) => console.warn('setParameters', e));
    }
  },

  // One-way voice delay estimate (ms): half the network round trip + receive jitter buffer + one 10 ms packet.
  // Leaves out sound card buffers on each end (a few ms each), which the browser doesn't report.
  // Checked against the measured track-to-track delay (npm run latency): mean error +2 ms, usually within ±9.
  // Also every 2 s (#747): the back-off, the voice buffer, the tooltip's parts (peer.quality) and a debug log line.
  async latency(peer) {
    const { rtt, out, path, lost, mic } = statsOf(await peer.pc.getStats());
    // packets lost to this friend (struggling() in sdp.js): the last 5 polls; muted, nothing goes out (the last report's
    // loss is stale), so the poll is skipped, not cleared (push-to-talk mutes between presses)
    if (this.micOn) peer.up = [...(peer.up ?? []), { lost }].slice(-5);
    if (mic) {
      // their packets lost over the last ~4 s (3 polls) and their jitter: the connection bars (sdp.js qualityOf)
      peer.inbound = [...(peer.inbound ?? []), { lost: mic.packetsLost ?? 0, got: mic.packetsReceived ?? 0 }].slice(-3);
      peer.quality = { loss: lossOf(peer.inbound[0], peer.inbound.at(-1)), jitter: (mic.jitter ?? 0) * 1000 };
    }
    this.backOff(peer, rtt, out);
    for (const r of peer.pc.getReceivers()) if (r.track.kind === 'audio') this.holdFor(r);
    if (rtt == null || !mic?.jitterBufferEmittedCount) return null;
    const prev = peer.jb ?? { delay: 0, count: 0 };
    peer.jb = { delay: mic.jitterBufferDelay, count: mic.jitterBufferEmittedCount };
    const n = peer.jb.count - prev.count;
    if (n <= 0) return null;
    const half = Math.round(rtt * 500),
      buffer = Math.round(((peer.jb.delay - prev.delay) / n) * 1000);
    Object.assign(peer.quality, { path, half, buffer });
    // the debug log (DevTools' Verbose level): what a slow or spiking call report needs
    console.debug('voice stats', peer.id, JSON.stringify({ pair: path, rtt: Math.round(rtt * 1000), buffer, lost: mic.packetsLost ?? 0, out, back: peer.back.level }));
    return half + buffer + 10;
  },

  // Upload strain (#747, backoff in sdp.js): cut the instrument, share and camera to this friend; the voice keeps its rate
  backOff(peer, rtt, out) {
    const on = (s) => !!s?.track?.enabled;
    const need = (lv) => (on(peer.micSender) ? micRate(this.quality, this.musicOnMic(), this.maxAll) : 0) + (on(peer.guitarSender) ? cut(QUALITY[this.quality].instrument, lv, 64000) : 0);
    const was = peer.back?.level ?? 0;
    peer.back = backoff(peer.back, { out, need, rtt });
    if (peer.back.level !== was) this.tune(peer);
  },

  // Voice buffer (#747, User settings): what the receivers' jitter buffer holds at least, in ms. 'low' (the default)
  // asks for nothing extra, as before (0 is Chromium's own floor: measured no change, history.md); 'smooth' holds 60 ms
  // so a burst of late packets doesn't crackle. Browsers take it as a floor: the buffer still grows on a jittery line
  // (no API caps it); the back-off eases the strain that causes that.
  bufferMode() {
    return localStorage.voiceBuffer === 'smooth' ? 'smooth' : 'low';
  },
  holdFor(r) {
    const ms = this.bufferMode() === 'low' ? 0 : 60;
    if ('jitterBufferTarget' in r) {
      if (r.jitterBufferTarget !== ms) r.jitterBufferTarget = ms;
    } else if ('playoutDelayHint' in r) r.playoutDelayHint = ms / 1000; // older Chromium's name, in s
  },

  // source: { id, name } from the picker. height: null for source resolution.
  // sound: system audio. Windows: everything except Ping Floyd, so friends don't hear themselves. Elsewhere (no
  // app capture) the browser's loopback, which on mac may include friends' voices.
  async startShare(source, { height, fps, motion, sound = true }) {
    // In a browser (web app) there is no picker of ours or app capture: getDisplayMedia shows the browser's picker,
    // with its own "Share audio" checkbox.
    await window.pingFloyd?.pickSource(source);
    const own = sound && window.pingFloyd ? await this.openApp(null).catch(() => null) : null;
    // Computer sound is music or a game, not a voice: without these Chromium runs it through the voice processing (mono, echo-cancelled).
    const audio = sound && !own && { echoCancellation: false, noiseSuppression: false, autoGainControl: false };
    const stream = await navigator.mediaDevices.getDisplayMedia({ video: true, audio }).catch((e) => {
      own?.stop();
      throw e;
    });
    // macOS without System Audio Recording permission hands over the sound already ended (no prompt): don't send it
    stream
      .getAudioTracks()
      .filter((t) => t.readyState === 'ended')
      .forEach((t) => stream.removeTrack(t));
    if (own) {
      const dest = this.actx.createMediaStreamDestination();
      own.node.connect(dest);
      stream.addTrack(dest.stream.getAudioTracks()[0]);
    }
    const [video] = stream.getVideoTracks();
    const size = height ? { width: { max: Math.round((height * 16) / 9) }, height: { max: height } } : {};
    await video.applyConstraints({ ...size, frameRate: { ideal: fps, max: fps } }).catch((e) => console.warn('constraints', e));
    if (!this.holds.has('voice')) {
      // left voice while the picker or a permission prompt waited (a channel or song deleted): leave() found no share to stop
      stream.getTracks().forEach((t) => t.stop());
      own?.stop();
      throw new Error('you left the call.');
    }
    video.contentHint = motion ? 'motion' : 'detail';
    const { width = 1920, height: h = 1080 } = video.getSettings();
    // ~0.06 bits per pixel per frame: 720p30 ≈ 1.7 Mbps, 1080p60 ≈ 7.5 Mbps, 1440p60 ≈ 13 Mbps
    const bitrate = Math.min(15e6, Math.max(1e6, Math.round(width * h * fps * 0.06)));
    this.share = { stream, fps, bitrate, stopSound: own?.stop };
    video.onended = () => this.stopShare(); // stopped from the OS
    this.peers.forEach((p) => this.addShare(p));
    return stream;
  },

  addShare(peer) {
    peer.shareSenders = this.share.stream.getTracks().map((t) => peer.pc.addTrack(t, this.share.stream));
  },

  stopShare() {
    if (!this.share) return;
    for (const peer of this.peers.values()) {
      stopSenders(peer.pc, peer.shareSenders);
      peer.shareSenders = [];
      delete peer.watching; // the next share's tile says again (voice.js addTile)
    }
    this.share.stream.getTracks().forEach((t) => t.stop());
    this.share.stopSound?.();
    this.share = null;
    this.onShareEnded();
  },

  // ---------- camera (webcam, or a phone's front/back camera) ----------
  // opts: { deviceId } (computers) or { facing: 'user' | 'environment' } (phones), and height (480/720/1080).
  cameraConstraints({ deviceId, facing, height = 720 } = {}) {
    return {
      video: {
        deviceId: deviceId ? { exact: deviceId } : undefined,
        facingMode: !deviceId && facing ? { ideal: facing } : undefined,
        width: { ideal: Math.round((height * 16) / 9) },
        height: { ideal: height },
        frameRate: { ideal: 30, max: 30 }
      }
    };
  },

  async openCamera(opts = {}) {
    await window.pingFloyd?.cameraAccess(); // macOS asks once (Info.plist NSCameraUsageDescription); a no-op elsewhere
    try {
      return await navigator.mediaDevices.getUserMedia(this.cameraConstraints(opts));
    } catch (e) {
      if (e.name !== 'OverconstrainedError' || !opts.deviceId) throw e;
      return navigator.mediaDevices.getUserMedia(this.cameraConstraints({ ...opts, deviceId: '' })); // saved camera unplugged
    }
  },

  // Bitrate/fps for the track we send, and its end (unplugged, or the OS took it) stops the camera.
  cameraTrack(video) {
    video.contentHint = 'motion';
    video.onended = () => this.stopCamera();
    const { width = 1280, height = 720, frameRate = 30 } = video.getSettings();
    const fps = Math.min(30, Math.round(frameRate) || 30);
    // ~0.05 bits per pixel per frame: 480p ≈ 0.6 Mbps, 720p ≈ 1.4 Mbps, 1080p ≈ 3 Mbps (it's sent once per viewer)
    return { fps, bitrate: Math.min(3e6, Math.max(300e3, Math.round(width * height * fps * 0.05))) };
  },

  // stream: from openCamera (the dialog's preview, so the camera isn't opened twice).
  startCamera(stream) {
    this.camera = { stream, ...this.cameraTrack(stream.getVideoTracks()[0]) };
    this.peers.forEach((p) => this.addCamera(p));
    return stream;
  },

  addCamera(peer) {
    const { stream } = this.camera;
    this.sendSignal(peer.id, { label: { stream: stream.id, kind: 'camera' } }); // before the offer that carries it
    peer.cameraSenders = stream.getTracks().map((t) => peer.pc.addTrack(t, stream));
  },

  // Another camera without renegotiating (replaceTrack). The stream object stays, so friends keep the same tile.
  // Phones open one camera at a time, so the old one is released first; if the new one fails, `back` is reopened.
  async switchCamera(opts, back) {
    if (!this.camera) return null;
    const { stream } = this.camera;
    const old = stream.getVideoTracks()[0];
    old.onended = null;
    old.stop();
    let video = null,
      error = null;
    try {
      video = (await this.openCamera(opts)).getVideoTracks()[0];
    } catch (e) {
      error = e;
      video = back ? (await this.openCamera(back).catch(() => null))?.getVideoTracks()[0] : null;
    }
    if (this.camera?.stream !== stream) {
      video?.stop();
      return null;
    } // stopped (or restarted) meanwhile
    if (!video) {
      this.stopCamera();
      throw error;
    }
    stream.removeTrack(old);
    stream.addTrack(video);
    Object.assign(this.camera, this.cameraTrack(video));
    for (const peer of this.peers.values()) {
      for (const s of peer.cameraSenders) await s.replaceTrack(video);
      this.tune(peer);
    }
    if (error) throw error;
    return stream;
  },

  stopCamera() {
    if (!this.camera) return;
    for (const peer of this.peers.values()) {
      stopSenders(peer.pc, peer.cameraSenders);
      peer.cameraSenders = [];
    }
    this.camera.stream.getTracks().forEach((t) => {
      t.onended = null;
      t.stop();
    });
    this.camera = null;
    this.onCameraEnded();
  },

  leave() {
    this.stopShare();
    this.stopCamera();
    this.remoteKinds.clear();
    [...this.peers.keys()].forEach((id) => this.closePeer(id));
    this.release('voice'); // the mixer or jam room may still hold the mix: your monitoring goes on
  }
};

// ---------- noise suppression
// Per mic input (never app strips, never the mix). ns: 'off' | 'standard' (the browser's own) | 'strong' (RNNoise, ML
// noise removal in an AudioWorklet); gate: noise-gate.js. Strong or the gate puts even a lone input through Web Audio:
// that's the price. RNNoise adds 992 frames, 20.7 ms (measured: the worklet's 512-frame buffer plus RNNoise's own 10 ms
// frame), on top of the Web Audio hop the mixer pays too. With both off a lone input stays direct.
// vendor/noise/ is @sapphi-red/web-noise-suppressor's dist copied as is (devDependency; host.test.js checks the copy).
// Its version is pinned: a bump updates that copy and vendor/noise/LICENSE together.
Object.assign(rtc, {
  noiseError: null, // why the worklets couldn't load here; Strong then falls back to Standard and the gate to off

  // Music mode keeps its own choice, default off, so Strong only colors music when picked there.
  noise(input) {
    if (input.app || input.type === 'guitar') return { ns: 'off', gate: false }; // a guitar's sound is pf-host's
    const ns = (this.stereo ? input.nsMusic : input.ns) ?? (this.stereo ? 'off' : 'standard');
    if (this.noiseError) return { ns: ns === 'strong' ? 'standard' : ns, gate: false };
    return { ns, gate: !!input.gate };
  },
  processed(input) {
    const { ns, gate } = this.noise(input);
    return ns === 'strong' || gate;
  },

  // Loads the worklets and the wasm once. Never throws or hangs (joining voice waits for it): a failure (old browser,
  // no wasm SIMD, CSP, a stuck download) sets noiseError.
  loadNoise() {
    return (this.noiseLoad ??= this.within(
      (async () => {
        const actx = this.audio();
        if (actx.sampleRate !== 48000) throw new Error(`audio runs at ${actx.sampleRate} Hz; RNNoise needs 48 kHz`);
        const wasm = await (await fetch(workletUrl('vendor/noise/rnnoise_simd.wasm'))).arrayBuffer();
        await WebAssembly.compile(wasm); // fail here: in the worklet a bad wasm only means silence on air
        await Promise.all([actx.audioWorklet.addModule(workletUrl('vendor/noise/rnnoise.js')), actx.audioWorklet.addModule(workletUrl('noise-gate.js'))]);
        this.rnnoiseWasm = wasm;
      })()
    ).catch((e) => {
      this.noiseError = e.message;
      console.warn('noise suppression unavailable', e);
    }));
  },

  // src -> [RNNoise] -> [gate], returns the last node. The part keeps the nodes: its close() ends them, the mixer's gate
  // slider sets the threshold and its level reads `gateLevel` (what the gate hears).
  denoise(src, input, part) {
    const { ns, gate } = this.noise(input);
    if (ns === 'strong') {
      // one RNNoise per channel (only channels that arrive cost CPU): a stereo input stays stereo, even in voice mode
      const options = { processorOptions: { maxChannels: 2, wasmBinary: this.rnnoiseWasm } };
      src = src.connect((part.rnnoise = new AudioWorkletNode(this.actx, '@sapphi-red/web-noise-suppressor/rnnoise', options)));
    }
    if (gate) {
      src.connect((part.gateLevel = new AnalyserNode(this.actx, { fftSize: 512 })));
      src = src.connect((part.gate = new AudioWorkletNode(this.actx, 'noise-gate', { parameterData: { threshold: input.threshold ?? -50 } })));
    }
    return src;
  },

  within(promise, ms = 5000) {
    return Promise.race([promise, new Promise((_, fail) => setTimeout(() => fail(new Error(`took over ${ms / 1000} s`)), ms))]);
  },

  // live, no rebuild
  setThreshold(i, db) {
    this.change(i, { threshold: db });
  }
});

// ---------- native guitar engine
// Guitar ("interface") strips (desktop, when main.js found pf-host): the interface (ASIO, else WASAPI; CoreAudio) and up to 16 strips,
// each one input or stereo pair of it with its own rack (effects, the TONE3000 plug-in or none) and fader, run in
// pf-host, in the driver's callback. Hear yourself plays on the interface's outputs at the driver's latency (no browser in
// that path). What friends hear (the strips with Send on, after their faders, and the backing track or jam song) comes
// here once as PCM into the Add app worklet, straight onto the bus (rtc.nat), at unity: the faders, Send and Mute are
// pf-host's (its strip's set: rtc.strip). One interface at a time (one helper), plus one other input device beside it (the
// aux device: a strip on a device other than the interface's, e.g. a laptop's mic; pf-host drift-corrects it into the
// interface's clock, so its takes land in time). A vocal strip (input.vocal, the Vocal preset) with amp None is on pf-host's
// second call bus, which comes in as its own PCM node onto the voice bus (rtc.bus): friends' Mute guitars never mutes
// singing. main.js keeps each strip's rack per input.key.
Object.assign(rtc, {
  wasapiShared: () => false, // (native) -> open Windows audio shared, not exclusive; native-strip.js sets it (the same hint during a jam take)
  wasapiSharedSent: undefined, // the hint the open device got (undefined: none open)
  nativeOk: false, // pf-host is in this build (native-strip.js asks main.js)
  // pf-host PCM streams into a mix (two overlap while a rebuild moves to another device): the device closes when the last
  // one stops, i.e. when nothing holds the mix any more (rtc.hold: voice, the mixer, the jam room)
  nativeUsers: 0,

  // Opens the interface of the first strip with one and gives pf-host the strips on it (main answers a repeated open from
  // what's running, and a strips list incrementally: a strip added or removed leaves the others alone). `was` (rtc.nat), the
  // PCM on air, is kept while the device is the same. A strip on another interface (or none) is refused: it gets its own
  // error. -> { pcm: { node, vnode, stop }, node, vnode, open, strips: { key: { rack, missing, error } }, errors: Map }
  // The interface among the strips' devices: an ASIO driver's, else a guitar's (not a vocal's), else the first. Strip
  // order never decides it: a Vocal on the laptop mic added first stays the other input. Within each of those, the strip
  // that set the open device, else one on it (natOpen, from openNatives), so a reordered mixer keeps its buffer and output.
  mainNative(inputs) {
    const has = inputs.filter((i) => i.native?.device),
      { key, device } = this.natOpen ?? {};
    const pick = (ok) => has.find((i) => ok(i) && i.key === key) ?? has.find((i) => ok(i) && i.native.device === device) ?? has.find(ok);
    return (pick((i) => i.native.type === 'ASIO') ?? pick((i) => !i.vocal) ?? pick((i) => INTERFACE.test(i.native.device)) ?? pick(() => true))?.native; // INTERFACE: native-pick.js
  },
  async openNatives(inputs, was) {
    if (!this.nativeOk) throw new Error('Low latency runs in the Windows and Mac desktop apps.');
    const native = window.pingFloyd.native;
    const first = this.mainNative(inputs),
      { type = 'ASIO', device, buffer = 64, output } = first ?? {};
    if (!device) throw new Error('Pick your interface');
    // another device (not an ASIO driver: one at a time) is the aux device: the open one if a strip is still on it, else the
    // first one met, one at a time
    const others = inputs.filter((i) => i.native?.device && i.native.device !== device && i.native.type !== 'ASIO');
    const aux = (others.find((i) => i.native.device === this.natOpen?.aux) ?? others[0])?.native.device;
    const errors = new Map(),
      on = inputs.filter((i) => i.native?.device && [device, aux].includes(i.native.device));
    for (const i of inputs)
      if (!on.includes(i))
        errors.set(i, `One interface${aux ? ' and one other input' : ''} at a time: your other strips are on ${device}${aux ? ` and ${aux}` : ''}. Pick ${aux ? 'one' : 'it'} here too.`);
    const shared = type === 'WASAPI' ? this.wasapiShared(first) : undefined;
    const open = await native.call('open', { type, device, buffer, ...(output && { output }), ...(shared !== undefined && { shared }) }); // output: an input-only device's playback
    this.wasapiSharedSent = shared;
    this.natOpen = { key: inputs.find((i) => i.native === first)?.key, device, aux }; // mainNative and the aux keep to it
    const how = JSON.stringify([type, device, buffer, output, shared]);
    let pcm = was?.how === how && !was.closed ? was : null;
    if (!pcm) {
      this.nativeUsers++;
      pcm = {
        how,
        stop: () => {
          // 'close': the worklet closes its port, so main stops posting to it
          if (pcm.closed) return;
          pcm.closed = true;
          for (const n of [pcm.node, pcm.vnode]) {
            n?.port.postMessage('close');
            n?.disconnect();
          }
          if (--this.nativeUsers === 0) {
            this.wasapiSharedSent = undefined;
            native.call('close').catch(() => {});
          }
        }
      };
    }
    try {
      if (aux) await native.call('aux', { device: aux }).catch((e) => on.filter((i) => i.native.device === aux).forEach((i) => errors.set(i, `${aux}: ${e.message}`)));
      else await native.call('aux', { off: true }); // none any more: the mic is let go
      const live = on.filter((i) => !errors.has(i));
      const { strips } = await native.call('strips', { list: live.map((i) => ({ key: i.key, channel: i.channel, ...(i.native.device === aux && { aux: true }), ...(i.vocal && { vocal: true }) })) });
      pcm.node ??= (await this.pcmNode('native', (key) => native.pcm(key, 0), true)).node;
      if (!pcm.vnode && live.some((i) => i.vocal)) {
        // the voice bus, once a vocal strip needs it (silent while it's on the guitar track)
        pcm.vnode = (await this.pcmNode('native', (key) => native.pcm(key, 1), true)).node; // only once it's fed: a failure tries again next time
      }
      return { pcm, node: pcm.node, vnode: pcm.vnode, open, strips, errors };
    } catch (e) {
      if (pcm !== was) pcm.stop();
      throw e;
    }
  },
  // A strip's part: its rack (the first also points at the PCM node, `node`)
  nativePart(input, nat) {
    const s = nat.strips?.[input.key];
    if (nat.error || !s) return { error: nat.error ?? nat.errors?.get(input) ?? 'Pick your interface' };
    const part = { native: { ...nat.open, rack: s.rack, missing: s.missing }, error: s.error };
    if (!nat.used) {
      nat.used = true;
      part.node = nat.node;
    }
    return part;
  },
  // The Song (pf-host's track bus: the backing track and the jam song) plays for 'me', 'call' (into the call, delayed by
  // your interface's round trip (a few ms) so it lines up with your playing) or 'all' (every app in your voice channel plays its own copy, in
  // sync: together.js; so never through the call too). The Song strip's and the jam bar's Plays for; not saved: back to
  // 'me' on leaving or switching voice channel, so a private song never goes out by itself.
  playsFor: 'me',
  trackSend: false,
  trackDry: false, // the jam song in pf-host plays a dry take (Mix, #478; jam-play.js engineSync): only you hear it, so no Send
  setPlaysFor(v) {
    this.playsFor = v;
    this.trackSend = v === 'call';
    this.sendTrack();
    this.applyGuitar();
  },
  sendTrack(parts = this.mixParts) {
    if (parts.some((p) => p.native)) return window.pingFloyd.native.call('mix', { track: true, send: this.trackSend && !this.trackDry }).catch(() => {});
  }
});

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  rtc: { get: () => rtc },
  balance: { get: () => balance },
  eqNodes: { get: () => eqNodes },
  eqApply: { get: () => eqApply },
  stopSenders: { get: () => stopSenders },
  workletUrl: { get: () => workletUrl }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { rtc, panOf, trimOf, workletUrl, eqNodes, panNodes, balance, eqApply };
