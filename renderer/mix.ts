// The mix: the one Web Audio engine (audio()), the mic chain (each input's strip: trim, noise suppression, EQ, fader,
// pan, Send) into the bus that friends hear, Listen and Solo, and the rebuilds as the mixer changes. rtc.ts puts these
// methods on `rtc` (their `this`). Loaded before it (the chain: sdp, mix, native-mix, rtc).
import './sdp.js';
import type { Rtc } from './rtc.js';
import type { Nat, Pcm } from './native-mix.js';
import { nativeState } from './native-strip.js';
import { eqOf, eqOn } from './presets.js';
import { room } from './jam.js';

// A mixer strip's settings (rtc.inputs, saved per device): the fields the mix reads. Loose past them: mixer.js,
// native-strip.js, scenes.js and the jam room keep their own fields on it
type Input = {
  id?: string;
  label?: string;
  gain: number;
  muted?: boolean;
  send?: boolean;
  listen?: boolean;
  solo?: boolean;
  type?: string;
  key?: string;
  app?: string | null;
  music?: boolean;
  vocal?: boolean;
  channel?: number | null;
  ns?: string;
  nsMusic?: string;
  gate?: boolean;
  threshold?: number;
  agc?: boolean;
  trim?: number;
  pan?: number;
  eq?: unknown;
  native?: { type?: string; device?: string; buffer?: number; output?: string };
  jamPart?: Part;
  [more: string]: any;
};
type Level = { peak: number; rms: number };
// A mix part (getMic): an input's nodes, an app's or pf-host's PCM node, or why it has none (error); strip() makes it a Strip
type Part = {
  input: Input;
  stream?: MediaStream & { movedTo?: string };
  streamSig?: string;
  sig?: string;
  source?: AudioNode;
  node?: AudioWorkletNode;
  stop?: () => void;
  error?: string;
  closed?: boolean;
  pre?: AudioNode;
  gain?: GainNode;
  send?: GainNode;
  meter?: AnalyserNode;
  sent?: AnalyserNode;
  raw?: AnalyserNode;
  rawBuf?: Float32Array<ArrayBuffer>;
  trim?: GainNode;
  eq?: BiquadFilterNode[];
  delay?: DelayNode;
  pan?: ReturnType<typeof panNodes>;
  rnnoise?: AudioWorkletNode;
  gate?: AudioWorkletNode;
  gateLevel?: AnalyserNode;
  native?: Record<string, any>; // pf-host's open answer, the strip's rack and missing
  level?: () => Level;
  // a Strip's; not a jam track's rack (jamPart)
  set?: (patch?: Partial<Input>) => void;
  inLevel?: () => { raw: number; peak: number } | null;
  clipAt?: number; // the input lamp's (mixer.js)
  hotAt?: number;
};
type Strip = Part & { set(patch?: Partial<Input>): void; level(): Level; inLevel(): { raw: number; peak: number } | null; close(): void };
// what getMic built: the stream to send and its parts; a Web Audio mix's buses, pf-host's PCM into them
type Mix = { stream: MediaStream; parts: Strip[]; direct?: boolean; jam?: boolean; bus?: Bus; gbus?: Bus | null; pcm?: Pcm };
type Bus = { dest: MediaStreamAudioDestinationNode; gain: GainNode; out: WaveShaperNode; meter: AnalyserNode; limit: AudioWorkletNode | null; gr: number };

// pf-host's meters, key -> { peak, rms, in } dBFS (native-strip.js's nativeState, not typed yet)
const nativeLevels = (): Record<string, Level & { in?: number }> | null => nativeState.levels;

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
const workletUrl = (file: string, build = document.querySelector<HTMLMetaElement>('meta[name="build"]')?.content) => (build && build !== 'dev' ? `${file}?v=${build}` : file);
// A block of samples' { peak, rms } in dBFS, −100 for silence: pf-host's levels scale, so every meter reads one way
const dbfs = (samples: Float32Array): Level => {
  let peak = 0,
    sum = 0;
  for (const v of samples) {
    peak = Math.max(peak, Math.abs(v));
    sum += v * v;
  }
  return { peak: Math.max(-100, 20 * Math.log10(peak)) || -100, rms: Math.max(-100, 10 * Math.log10(sum / samples.length)) || -100 }; // a NaN sample would freeze the meter
};
// A strip's input trim in dB (saved and sent): half-dB steps, −24 to +24; unset or junk is 0
const trimOf = (v: unknown) => (v != null && Number.isFinite(+v) ? Math.min(24, Math.max(-24, Math.round(+v * 2) / 2)) : 0);
// The input before its trim (raw: the converter, ≥ −0.1 dBFS is a clip there) and after it (peak), from the raw peak
const inLevelOf = (raw: number, trim: unknown) => ({ raw, peak: raw > -100 ? raw + trimOf(trim) : -100 });
// A strip's pan (saved and sent): -1 (left) to 1 (right) in hundredths; unset or junk is 0 (centre)
const panOf = (v: unknown) => (v != null && Number.isFinite(+v) ? Math.min(1, Math.max(-1, Math.round(+v * 100) / 100)) : 0);
// Pan as a balance, pf-host's law (its strips, the jam's tracks): [left, right] gains, unity on both sides at centre (so
// centre changes nothing), hard left the left at unity and the right silent. A mono source goes on both sides first, so it
// pans as a mono source; a stereo one keeps its image. Not a StereoPannerNode: equal-power, a mono source 3 dB down at centre
const balance = (pan: number) => [Math.min(1, 1 - pan), Math.min(1, 1 + pan)];
// The balance on a context: `wide` (a mono source on both sides) -> a splitter -> a gain per side (l, r) -> `merge`
function panNodes(ctx: BaseAudioContext) {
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
function eqNodes(ctx: BaseAudioContext, src: AudioNode) {
  const f = (type: BiquadFilterType, frequency: number, Q = 1) => new BiquadFilterNode(ctx, { type, frequency, Q }); // a shelf ignores Q (its slope is 1)
  const nodes = [f('lowshelf', 80, -3.0103), f('lowshelf', 120), f('peaking', 1000), f('highshelf', 6000)]; // the high-pass's Q is in dB: Butterworth's 0.707
  nodes.reduce<AudioNode>((a, b) => a.connect(b), src);
  return nodes;
}
// to(param, value): set it, or glide (rtc.strip's)
function eqApply(nodes: BiquadFilterNode[], eq: unknown, to: (param: AudioParam, value: number) => unknown) {
  const [hp, low, mid, high] = nodes,
    e = eqOf(eq) ?? eqOf({})!; // {} is an object: flat, never undefined
  const type = e.hp ? 'highpass' : 'lowshelf'; // off: a 0 dB shelf passes it as is
  if (hp.type !== type) hp.type = type;
  if (e.hp) hp.frequency.value = e.hp;
  to(low.gain, e.low);
  to(mid.gain, e.mid);
  to(mid.frequency, e.freq);
  to(high.gain, e.high);
}

const mixPart = {
  mic: null as MediaStream | null,
  // the guitar track (rtc.gbus's stream): pf-host's call PCM (Low latency strips, the backing track, the jam song) on its
  // own sender per peer, so each friend sets its volume apart from the voice. Made with the first Low latency strip and
  // kept until the mix stops (its sender too: renegotiated once per peer, never per rebuild)
  guitar: null as MediaStream | null,
  stereo: false,
  guitarStereo: false, // a guitar strip turned stereo on (getMic), so voice mode comes back without it
  inputs: [{ id: '', gain: 1, muted: false }] as Input[], // devices summed into what we send; id '' = system default
  mixParts: [] as Strip[], // the mix's strips (rtc.strip), one per input
  actx: null as AudioContext | null,
  asleep: false, // stopMic suspended the engine
  micOn: true,
  micDirect: false, // the mix on air is a lone mic sent as is (use)
  mixJam: false, // the mix on air is the song's alone (Low latency strips only)
  bus: null as Bus | null, // a Web Audio mix's bus (the voice track), kept across rebuilds
  gbus: null as Bus | null, // the guitar track's bus
  nat: null as Pcm | null, // pf-host's PCM into the buses (openNatives)
  monitor: null as GainNode | null, // Listen and Solo: what you hear yourself (applyMonitor)
  deaf: false, // Deafen (voice.js): the monitor too
  levelBuf: null as Float32Array<ArrayBuffer> | null,
  // the rebuild queue (restartMic) and the first hold's build
  rebuilding: null as Promise<MediaStream | null> | null,
  queued: null as Promise<MediaStream | null> | null,
  starting: null as Promise<MediaStream | null> | null,
  graceTimer: undefined as ReturnType<typeof setTimeout> | undefined,

  micConstraints(input: Input) {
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

  async openInput(input: Input): Promise<MediaStream & { movedTo?: string }> {
    try {
      return await navigator.mediaDevices.getUserMedia(this.micConstraints(input));
    } catch (e) {
      if ((e as DOMException).name !== 'OverconstrainedError' || !input.id) throw e;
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
      let was: number | undefined; // the count a minute ago (none in the first minute: the first callbacks underrun everywhere)
      const watch =
        low &&
        setInterval(() => {
          const n = (this.actx as AudioContext & { playbackStats?: { underrunEvents: number } }).playbackStats?.underrunEvents ?? 0; // Chrome's, not in the DOM types yet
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
  setOutput(id: string) {
    this.outputId = id;
    if (this.actx && this.actx.sinkId !== id) this.actx.setSinkId?.(id).catch((e) => console.warn('setSinkId', e));
  },
  part(input: Input | undefined): Part | undefined {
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
      !(this.stereo && (lone.channel === 0 || lone.channel === 1))
    );
  },

  // Builds the mix from rtc.inputs, keeping what the mix on air already has (the persistent bus): a web strip whose `sig`
  // (what its nodes were built from) is unchanged and whose track still runs on its device is reused as is; a changed one
  // keeps its device, as a clone of its track, when its constraints are the same (`streamSig`: e.g. the lone mic joining a
  // mix; not the track itself: a second MediaStreamSource on one track starved both, a third of the energy at the
  // receiver, measured). So adding, removing or changing one strip opens or closes only that input. While the mix stays
  // mixed the bus (and so rtc.mic, the track peers have) stays: only the direct path <-> mix switch swaps the track.
  // rebuildMic closes what wasn't kept.
  async getMic(): Promise<Mix> {
    const guitar = this.inputs.some((i) => i.type === 'guitar' || i.music); // a guitar or a DAW strip (Add input's preset): music mode, no voice processing
    if (guitar && !this.stereo) this.guitarStereo = this.stereo = true;
    else if (!guitar && this.guitarStereo) this.guitarStereo = this.stereo = false; // the guitar turned it on: voice mode is back
    const jam = this.onlyJam(),
      inputs = jam ? this.inputs.filter((i) => i.type === 'guitar') : this.inputs;
    if (inputs.some((i) => this.processed(i))) await this.loadNoise(); // on failure processed() turns false
    const was = this.mixParts,
      direct = !jam && this.direct(),
      hasApp = inputs.some((i) => i.app);
    const streamSig = (input: Input) => JSON.stringify(this.micConstraints(input));
    const sig = (input: Input) => JSON.stringify(input.app ? [input.app] : [streamSig(input), this.noise(input), this.stereo && input.channel, direct ? 'direct' : hasApp]); // a direct part never serves a mix: it has no send
    const live = (p: Strip) => {
      const t = p.stream?.getAudioTracks()[0];
      return !p.error && !p.closed && (!t || (t.readyState === 'live' && (!p.input.id || t.getSettings().deviceId === p.input.id)));
    };
    const old = (input: Input) => was.find((p) => p.input === input && !p.native && live(p));
    const open = async (input: Input) => {
      const p = old(input);
      return p?.stream && p.streamSig === streamSig(input) ? new MediaStream(p.stream.getAudioTracks().map((t) => Object.assign(t.clone(), { enabled: true }))) : this.openInput(input);
    }; // enabled: a direct mic's Send off or Mute disabled it
    if (direct) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const [input] = this.inputs,
        keep = old(input);
      if (keep?.stream && keep.sig === sig(input)) return { stream: keep.stream, parts: [keep], direct: true };
      const stream = await open(input),
        gain = new GainNode(this.audio()),
        source = this.actx!.createMediaStreamSource(stream);
      source.connect(gain);
      const raw = source.connect(new AnalyserNode(this.actx!, { fftSize: 2048 })); // the converter clip warning (no trim: it isn't direct with one)
      return { stream, parts: [this.strip({ input, stream, source, gain, pre: gain, raw, sig: sig(input), streamSig: streamSig(input) })], direct: true };
    }
    const actx = this.audio();
    actx.resume(); // not awaited: outside a tap (a reconnect) a browser holds it until one; voice must not wait
    if (!this.bus || !this.gbus) await this.loadProtect(); // before a bus is made
    const bus = this.bus ?? this.makeBus();
    const parts: Strip[] = [],
      made: Strip[] = [];
    // the interface strips all run in pf-host, on one interface; its PCM (the strips with Send on, and the track, mixed
    // there) comes in once, straight onto the guitar bus (its own track: rtc.guitar), and stays while the device does
    const guitars = inputs.filter((i) => i.type === 'guitar');
    const gbus = this.gbus ?? (guitars.length ? this.makeBus() : null);
    const nat: Nat | null = guitars.length ? await this.openNatives(guitars, this.nat).catch((e) => ({ error: e.message })) : null;
    try {
      for (const input of inputs) {
        if (input.type === 'guitar') {
          parts.push(this.strip({ ...this.nativePart(input, nat!), input })); // nat: a guitar strip opened it
          continue;
        } // pf-host's: no nodes here
        const keep = input.app ? undefined : old(input); // an app is captured again: its process may have gone (no event says so) or come back
        if (keep?.sig === sig(input)) {
          parts.push(keep);
          continue;
        }
        // an app that's closed (or Windows 10) becomes a silent strip showing why, instead of blocking voice
        const part: Omit<Part, 'input'> = input.app
          ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : await open(input).then(
              (stream) => ({ stream, streamSig: streamSig(input) }),
              (e) => {
                if (e.name !== 'OverconstrainedError') throw e; // a missing device fails its strip; anything else the build
                return { error: e.message };
              }
            );
        const gain = new GainNode(actx, { gain: input.gain });
        const meter = new AnalyserNode(actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        let src: AudioNode | undefined = part.node; // an app's (no stream then)
        if (part.stream) {
          const picked = this.pick((part.source = actx.createMediaStreamSource(part.stream)), input);
          // the trim, before everything else (meters, Solo, a take, the gate, the fader); raw: what the converter gave
          picked.connect((part.raw = new AnalyserNode(actx, { fftSize: 2048 }))); // 43 ms: the 30 fps meters miss no peak
          src = picked.connect((part.trim = new GainNode(actx, { gain: 10 ** (trimOf(input.trim) / 20), channelCount: picked.channelCount, channelCountMode: picked.channelCountMode }))); // a picked In 1/2 stays mono (jam.js reads it)
          if (this.processed(input)) src = this.denoise(src, input, part);
          src = (part.eq = eqNodes(actx, src))[3]; // always (flat passes it as is): a band moved never rebuilds
          if (hasApp) src = src.connect((part.delay = new DelayNode(actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }))); // a jam take counts it (jam.js selfOf)
        }
        // Send and Mute gate the strip into what friends hear; Listen and the meter stay post-fader, so Send off is practising
        // privately. Silent until applyStrips: on a bus already on air, a replaced strip's new part comes in as the old one goes.
        // The pan after the fader, before the send and Listen (as in a DAW); the meter before it (the fader's level)
        const send = new GainNode(actx, { gain: 0 }),
          pan = panNodes(actx);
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
    nat?.node?.connect(gbus!.gain); // only now: a changed device's old PCM goes in rebuildMic's same task, never both on the bus
    nat?.vnode?.connect(bus.gain); // pf-host's voice bus (vocal strips) is a voice: on the voice track, not the guitar's
    return { stream: bus.dest.stream, parts, jam, bus, gbus, pcm: nat?.pcm };
  },
  // gain 0.25 -> Protect (`limit`, once its module loaded) -> soft clip (`out`) -> a stereo destination (mono inputs land in
  // the center, stereo inputs stay stereo); `meter` reads what's sent (the master meter: no second source on a sent track)
  makeBus() {
    const dest = this.actx!.createMediaStreamDestination();
    dest.channelCount = 2;
    const gain = new GainNode(this.actx!, { gain: 0.25 }),
      out = new WaveShaperNode(this.actx!, { curve: SOFT_CLIP }),
      meter = new AnalyserNode(this.actx!, { fftSize: 512 });
    // its ceiling 0.25 here is the strips' sum at 0 dBFS: only peaks past full scale are turned down, and the soft clip
    // shapes −6..0 dBFS as without it; off, or without the module, the soft clip alone still keeps it under −1 dBFS
    const limit = this.protectOk ? new AudioWorkletNode(this.actx!, 'protect', { processorOptions: { ceiling: 0.25 } }) : null,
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
  dropBus(b: Bus | null | undefined) {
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
    const p = this.micDirect ? this.mixParts[0] : undefined;
    return p?.source ? (p.sent ??= p.source.connect(new AnalyserNode(this.actx!, { fftSize: 512 }))) : null;
  },
  // Protect from clipping (protect.js): saved (mixer.js), on by default; live on both buses
  protect: true,
  protectLoad: null as Promise<void> | null,
  protectOk: false, // its module loaded
  protectError: null as string | null,
  setProtect(on: boolean) {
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
  async openApp(name: string | null) {
    const { node, out: stop } = await this.pcmNode('app', (key): Promise<() => void> => window.pingFloyd.startAppAudio(key, name));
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
  async pcmNode<T>(kind: string, start: (key: string) => Promise<T>, float?: boolean) {
    await this.module('app-audio.js');
    const node = new AudioWorkletNode(this.actx!, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2], ...(float && { processorOptions: { float: true } }) });
    const key = `${kind}${++this.appKeys}`;
    const out = await this.pcmInto(node, key, () => start(key)).catch((e) => {
      node.port.postMessage('close');
      throw e;
    }); // its worklet ends
    return { node, out };
  },
  // An AudioWorklet module on ctx, loaded once per context; a failed load is tried again next time (a cached rejection
  // failed every later Add app or Low latency open until a reload)
  modules: new WeakMap<BaseAudioContext, Map<string, Promise<void>>>(),
  module(this: Rtc, file: string, ctx: BaseAudioContext = this.audio()) {
    const has = this.modules.get(ctx) ?? new Map<string, Promise<void>>();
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
  async pcmInto<T>(node: AudioWorkletNode, key: string, start: () => Promise<T>) {
    let got: ((e: MessageEvent) => void) | undefined;
    const port = new Promise<MessagePort>((resolve) =>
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
      removeEventListener('message', got!);
    }
  },

  // Keeps your playing in time with an app's sound for friends. The app's sound is grabbed before it reaches your
  // speakers, then waits ~30 ms (10 ms capture period + 20 ms worklet buffer). What you play along to is late by your
  // speaker latency, and your mic adds its input latency, so live inputs are delayed only by what's left over.
  // shortcut: estimated from reported latencies, not measured; measure with a headphone-out -> interface-in cable.
  liveDelay(stream: MediaStream) {
    return Math.max(0, 0.03 - (this.selfLatency(stream.getAudioTracks()[0]) ?? this.actx!.baseLatency + 0.02));
  },
  // How late you hear an input yourself, in s: its capture latency (track.stats; getSettings().latency is a constant
  // 10 ms) + the engine's base + output latency (they add up). null while outputLatency reads 0: nothing played yet.
  selfLatency(track?: MediaStreamTrack & { stats?: { averageLatency?: number } }) {
    const out = this.actx?.outputLatency;
    return out ? (track?.stats?.averageLatency || 10) / 1000 + this.actx!.baseLatency + out : null;
  },

  // Which input of a 2-channel device: channel 0 = In 1, 1 = In 2 (mono, centred). null: as it is (stereo in music
  // mode). A voice input opens 2 channels only in music mode, so it picks only then: a vocal mic on In 2 no longer
  // carries the guitar on In 1.
  pick(src: AudioNode, input: Input) {
    if ((input.channel !== 0 && input.channel !== 1) || !this.stereo) return src;
    const pick = new GainNode(this.actx!, { channelCount: 1, channelCountMode: 'explicit' });
    src.connect(new ChannelSplitterNode(this.actx!, { numberOfOutputs: 2 })).connect(pick, input.channel);
    return pick; // a mono device has no In 2: that strip is silent
  },

  // A mix part as a strip, backend web (its fader `gain`, Send/Mute gate `send`, analyser `meter`, Listen/Solo taps) or
  // native (pf-host's mix for its key; no Web Audio nodes: the shared PCM goes straight onto the bus). set(patch): the
  // input's state onto it, a live change gliding 10 ms; set() at once, routing Listen/Solo once on air. level(): post-fader
  // dBFS. close() (once).
  strip(part: Part): Strip {
    const { input, gain, send } = part; // a native strip has none: pf-host mixes it
    let tap: AnalyserNode | undefined; // a direct mic's meter, made when first read (it has no `meter`: that marks a Web Audio mix)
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
    const web = (patch?: Partial<Input>) => {
      const to = (param: AudioParam, v: number) => (patch ? param.setTargetAtTime(v, this.actx!.currentTime, 0.01) : (param.value = v)); // no zipper clicks
      to(gain!.gain, input.gain); // a direct mic's gain is only its Listen tap
      if (part.trim) to(part.trim.gain, 10 ** (trimOf(input.trim) / 20));
      if (part.pan) balance(panOf(input.pan)).forEach((v, k) => to([part.pan!.l, part.pan!.r][k].gain, v));
      if (part.eq && (!patch || 'eq' in patch)) eqApply(part.eq, input.eq, to);
      if (part.gate) part.gate.parameters.get('threshold')!.value = input.threshold ?? -50; // at once (the gate's attack and release smooth it); a part made during a rebuild takes a moved slider
      if (send) to(send.gain, this.sends(input) ? 1 : 0);
      if (patch || !this.monitor || !(this.mixParts as Part[]).includes(part)) return;
      const post = part.pan?.merge ?? gain; // a direct mic has no pan (it isn't direct with one)
      for (const node of [part.pre, gain, part.pan?.merge])
        try {
          node?.disconnect(this.monitor!);
        } catch {} // wasn't connected
      // Listen: after the fader and pan; while any strip is soloed, only soloed ones, before them (PFL)
      const soloing = this.inputs.some((x) => x.solo);
      (soloing ? (input.solo ? part.pre : null) : input.listen ? post : null)?.connect(this.monitor!);
    };
    return Object.assign(part, {
      set: (patch?: Partial<Input>) => {
        if (part.native) native();
        else if (gain) web(patch);
      }, // neither: a guitar strip in error, silent
      level: () =>
        part.native || !gain
          ? (nativeLevels()?.[input.key!] ?? { peak: -100, rms: -100 }) // pf-host's: the PCM part carries every sent strip and the track
          : this.levelOf(part.meter ?? (tap ??= gain.connect(new AnalyserNode(this.actx!, { fftSize: 512 })))),
      // its input's peak before the trim (raw) and after it, dBFS; null: none (an app, a strip in error)
      inLevel: () => {
        if (part.native) return inLevelOf(nativeLevels()?.[input.key!]?.in ?? -100, input.trim); // pf-host's raw input peak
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
  levelOf(analyser: AnalyserNode) {
    analyser.getFloatTimeDomainData((this.levelBuf ??= new Float32Array(512)));
    return dbfs(this.levelBuf);
  },

  // The mix (and a guitar's interface) runs while anything holds it: 'voice', 'mixer' (the dialog is open), 'jam' (the jam
  // room is open). Voice is one destination of it: joining uses the running mix, leaving keeps it while the others hold.
  // An open song alone builds only the Guitar strip (pf-host): the voice mics stay closed (no OS mic light); voice or
  // the mixer then rebuild it whole, and back to the guitar when only the song holds it again.
  holds: new Set<string>(),
  // a mix of only Low latency strips (no mic open: no OS mic light) outlives its last hold this long, so closing the song
  // and opening the mixer (or the other way round) doesn't close and reopen the interface (its plug-ins, a pop)
  grace: 30000,
  trackPlaying: false, // pf-host's backing track (native-strip.js keeps it from its track events)
  onlyJam() {
    return this.holds.size === 1 && this.holds.has('jam');
  },
  hold(why: string) {
    clearTimeout(this.graceTimer);
    this.holds.add(why);
    const whole = () => (this.mic && this.mixJam && !this.onlyJam() ? this.restartMic() : this.mic); // the guitar-only mix: now the whole mix
    if (this.mic) return Promise.resolve(whole());
    return (this.starting ??= this.restartMic().finally(() => {
      this.starting = null;
    })).then(whole);
  },
  release(why = '') {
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
  applyStrips(parts: Strip[]) {
    parts.forEach((p) => p.set());
    this.sendTrack(parts);
  },

  // Puts a new mix on air.
  use({ stream, parts, direct, jam, bus, gbus, pcm }: Mix) {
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
    room?.retapRec(); // a jam take's browser strips follow their new parts (jam-take.js)
    return stream;
  },

  setListen(i: number, on: boolean) {
    this.inputs[i].listen = on;
    this.applyMonitor();
  },
  setSolo(i: number, on: boolean) {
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
    this.monitor.connect(this.actx!.destination);
    this.applyStrips(this.mixParts);
    // pf-host's master switch (the strips, the backing track, the song, the click): on, so the song and the click play with
    // every Hear off (each strip's own monitor is its Hear); off while deafened, or while only a browser strip is soloed
    const soloing = this.inputs.some((x) => x.solo),
      natives = this.mixParts.filter((p) => p.native);
    if (natives.length) window.pingFloyd.native.call('monitor', { on: !this.deaf && (!soloing || natives.some(({ input }) => input.solo)) }).catch(() => {});
  },

  async setStereo(on: boolean) {
    this.stereo = on;
    return this.restartMic();
  },

  // Send: is the strip in what friends hear. Live, unless it moves a lone input on or off the direct path (a rebuild).
  setSend(i: number, on: boolean) {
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
  sends(input: Input) {
    return input.send !== false && !input.muted;
  },
  setGain(i: number, gain: number) {
    this.change(i, { gain });
  },
  // Live; a lone mic's trim moving off or back to 0 also moves it off or onto the direct path: the caller rebuilds then
  // (rtc.direct() !== rtc.micDirect), once the slider is let go
  setTrim(i: number, db: number) {
    this.change(i, { trim: trimOf(db) || undefined });
  },
  setEq(i: number, eq: unknown) {
    this.change(i, { eq: eqOf(eq) });
  }, // live; any band off flat takes a lone mic off Direct (mixer.js rebuilds once it's let go)
  setPan(i: number, pan: number) {
    this.change(i, { pan: panOf(pan) || undefined });
  }, // the same: unset at centre; off it a lone mic isn't direct
  setInputMuted(i: number, muted: boolean) {
    this.change(i, { muted });
  },
  // A live change to strip i (no part yet: the mix being built takes it from the input, applyStrips)
  change(i: number, patch: Partial<Input>) {
    Object.assign(this.inputs[i], patch);
    this.part(this.inputs[i])?.set?.(patch);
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

  setMicOn(on: boolean) {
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
  sending(direct?: boolean) {
    return this.micOn && !(direct && this.inputs[0]?.send === false);
  }
} satisfies ThisType<Rtc>;

// ---------- noise suppression
// Per mic input (never app strips, never the mix). ns: 'off' | 'standard' (the browser's own) | 'strong' (RNNoise, ML
// noise removal in an AudioWorklet); gate: noise-gate.js. Strong or the gate puts even a lone input through Web Audio:
// that's the price. RNNoise adds 992 frames, 20.7 ms (measured: the worklet's 512-frame buffer plus RNNoise's own 10 ms
// frame), on top of the Web Audio hop the mixer pays too. With both off a lone input stays direct.
// vendor/noise/ is @sapphi-red/web-noise-suppressor's dist copied as is (devDependency; host.test.js checks the copy).
// Its version is pinned: a bump updates that copy and vendor/noise/LICENSE together.
const noisePart = {
  noiseError: null as string | null, // why the worklets couldn't load here; Strong then falls back to Standard and the gate to off

  // Music mode keeps its own choice, default off, so Strong only colors music when picked there.
  noise(input: Input) {
    if (input.app || input.type === 'guitar') return { ns: 'off', gate: false }; // a guitar's sound is pf-host's
    const ns = (this.stereo ? input.nsMusic : input.ns) ?? (this.stereo ? 'off' : 'standard');
    if (this.noiseError) return { ns: ns === 'strong' ? 'standard' : ns, gate: false };
    return { ns, gate: !!input.gate };
  },
  processed(input: Input) {
    const { ns, gate } = this.noise(input);
    return ns === 'strong' || gate;
  },

  // Loads the worklets and the wasm once. Never throws or hangs (joining voice waits for it): a failure (old browser,
  // no wasm SIMD, CSP, a stuck download) sets noiseError.
  noiseLoad: null as Promise<void> | null,
  rnnoiseWasm: null as ArrayBuffer | null,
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
  denoise(src: AudioNode, input: Input, part: Omit<Part, 'input'>) {
    const { ns, gate } = this.noise(input);
    if (ns === 'strong') {
      // one RNNoise per channel (only channels that arrive cost CPU): a stereo input stays stereo, even in voice mode
      const options = { processorOptions: { maxChannels: 2, wasmBinary: this.rnnoiseWasm } };
      src = src.connect((part.rnnoise = new AudioWorkletNode(this.actx!, '@sapphi-red/web-noise-suppressor/rnnoise', options)));
    }
    if (gate) {
      src.connect((part.gateLevel = new AnalyserNode(this.actx!, { fftSize: 512 })));
      src = src.connect((part.gate = new AudioWorkletNode(this.actx!, 'noise-gate', { parameterData: { threshold: input.threshold ?? -50 } })));
    }
    return src;
  },

  within<T>(promise: Promise<T>, ms = 5000) {
    return Promise.race([promise, new Promise<never>((_, fail) => setTimeout(() => fail(new Error(`took over ${ms / 1000} s`)), ms))]);
  },

  // live, no rebuild
  setThreshold(i: number, db: number) {
    this.change(i, { threshold: db });
  }
} satisfies ThisType<Rtc>;

export type { Input, Part, Strip, Level };
export { mixPart, noisePart, panOf, trimOf, workletUrl, eqNodes, panNodes, balance, eqApply };
