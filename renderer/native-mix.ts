// pf-host's part of the mix (Low latency strips): rtc.ts puts these methods on `rtc` (their `this`). Loaded after
// mix.ts, before rtc.ts.
import './mix.js';
import type { Rtc } from './rtc.js';
import type { Input, Part } from './mix.js';
import { INTERFACE } from './native-pick.js';

type Device = NonNullable<Input['native']>;
type OnDevice = Input & { native: Device & { device: string } }; // a strip with its device picked
const onDevice = (i: Input): i is OnDevice => !!i.native?.device;
// pf-host's PCM into the mix (rtc.nat), one per device opened: its worklet nodes on the guitar bus and the voice bus
type Pcm = { how: string; closed?: boolean; stop(): void; node?: AudioWorkletNode; vnode?: AudioWorkletNode };
// openNatives' answer, or why it failed (error): the PCM, main's open answer, each strip's rack and refused strips
type Nat = {
  pcm?: Pcm;
  node?: AudioWorkletNode;
  vnode?: AudioWorkletNode;
  open?: any; // main's answer to open: the device's own fields, spread onto each strip's `native`
  strips?: Record<string, { rack?: any; missing?: boolean; error?: string }>;
  errors?: Map<Input, string>;
  error?: string;
  used?: boolean; // a strip's part points at the PCM node (nativePart)
};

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
const nativePart = {
  wasapiShared: ((_native: Device | undefined) => false) as (native: Device | undefined) => boolean | undefined, // (native) -> open Windows audio shared, not exclusive; native-strip.js sets it (the same hint during a jam take)
  wasapiSharedSent: undefined as boolean | undefined, // the hint the open device got (undefined: none open)
  nativeOk: false, // pf-host is in this build (native-strip.js asks main.js)
  hintWaiting: false, // native-strip.js's: a Windows audio hint waits for the jam take to end
  // pf-host PCM streams into a mix (two overlap while a rebuild moves to another device): the device closes when the last
  // one stops, i.e. when nothing holds the mix any more (rtc.hold: voice, the mixer, the jam room)
  nativeUsers: 0,
  natOpen: null as { key?: string; device: string; aux?: string } | null, // the strip that opened the device, it, and the aux device

  // Opens the interface of the first strip with one and gives pf-host the strips on it (main answers a repeated open from
  // what's running, and a strips list incrementally: a strip added or removed leaves the others alone). `was` (rtc.nat), the
  // PCM on air, is kept while the device is the same. A strip on another interface (or none) is refused: it gets its own
  // error. -> { pcm: { node, vnode, stop }, node, vnode, open, strips: { key: { rack, missing, error } }, errors: Map }
  // The interface among the strips' devices: an ASIO driver's, else a guitar's (not a vocal's), else the first. Strip
  // order never decides it: a Vocal on the laptop mic added first stays the other input. Within each of those, the strip
  // that set the open device, else one on it (natOpen, from openNatives), so a reordered mixer keeps its buffer and output.
  mainNative(inputs: Input[]): Device | undefined {
    const has = inputs.filter(onDevice),
      { key, device } = this.natOpen ?? {};
    const pick = (ok: (i: OnDevice) => boolean) => has.find((i) => ok(i) && i.key === key) ?? has.find((i) => ok(i) && i.native.device === device) ?? has.find(ok);
    return (pick((i) => i.native.type === 'ASIO') ?? pick((i) => !i.vocal) ?? pick((i) => INTERFACE.test(i.native.device)) ?? pick(() => true))?.native; // INTERFACE: native-pick.js
  },
  async openNatives(inputs: Input[], was: Pcm | null): Promise<Nat> {
    if (!this.nativeOk) throw new Error('Low latency runs in the Windows and Mac desktop apps.');
    const native = window.pingFloyd.native;
    const first = this.mainNative(inputs),
      { type = 'ASIO', device, buffer = 64, output }: Device = first ?? {};
    if (!device) throw new Error('Pick your interface');
    // another device (not an ASIO driver: one at a time) is the aux device: the open one if a strip is still on it, else the
    // first one met, one at a time
    const others = inputs.filter(onDevice).filter((i) => i.native.device !== device && i.native.type !== 'ASIO');
    const aux = (others.find((i) => i.native.device === this.natOpen?.aux) ?? others[0])?.native.device;
    const errors = new Map<Input, string>(),
      on = inputs.filter(onDevice).filter((i) => [device, aux].includes(i.native.device));
    for (const i of inputs)
      if (!(on as Input[]).includes(i))
        errors.set(i, `One interface${aux ? ' and one other input' : ''} at a time: your other strips are on ${device}${aux ? ` and ${aux}` : ''}. Pick ${aux ? 'one' : 'it'} here too.`);
    const shared = type === 'WASAPI' ? this.wasapiShared(first) : undefined;
    const open = await native.call('open', { type, device, buffer, ...(output && { output }), ...(shared !== undefined && { shared }) }); // output: an input-only device's playback
    this.wasapiSharedSent = shared;
    this.natOpen = { key: inputs.find((i) => i.native === first)?.key, device, aux }; // mainNative and the aux keep to it
    const how = JSON.stringify([type, device, buffer, output, shared]);
    let pcm = was?.how === how && !was.closed ? was : null;
    if (!pcm) {
      this.nativeUsers++;
      const made: Pcm = {
        how,
        stop: () => {
          // 'close': the worklet closes its port, so main stops posting to it
          if (made.closed) return;
          made.closed = true;
          for (const n of [made.node, made.vnode]) {
            n?.port.postMessage('close');
            n?.disconnect();
          }
          if (--this.nativeUsers === 0) {
            this.wasapiSharedSent = undefined;
            native.call('close').catch(() => {});
          }
        }
      };
      pcm = made;
    }
    try {
      if (aux) await native.call('aux', { device: aux }).catch((e: Error) => on.filter((i) => i.native.device === aux).forEach((i) => errors.set(i, `${aux}: ${e.message}`)));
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
  nativePart(input: Input, nat: Nat) {
    const s = nat.strips?.[input.key!];
    if (nat.error || !s) return { error: nat.error ?? nat.errors?.get(input) ?? 'Pick your interface' };
    const part: Omit<Part, 'input'> = { native: { ...nat.open, rack: s.rack, missing: s.missing }, error: s.error };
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
  setPlaysFor(v: string) {
    this.playsFor = v;
    this.trackSend = v === 'call';
    this.sendTrack();
    this.applyGuitar();
  },
  sendTrack(parts?: Part[]) {
    if ((parts ?? this.mixParts).some((p) => p.native)) return window.pingFloyd.native.call('mix', { track: true, send: this.trackSend && !this.trackDry }).catch(() => {});
  }
} satisfies ThisType<Rtc>;

export type { Nat, Pcm };
export { nativePart };
