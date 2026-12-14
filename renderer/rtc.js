// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
/* global mungeOpus, nativeState */

// Stop a share's or camera's slots, not just their tracks: removeTrack leaves an inactive slot in every later offer, so
// each toggle grew the connection's description for good (11 slots after 10 shares vs 2; the room relay caps a message).
const stopSenders = (pc, senders) => pc.getTransceivers().forEach((t) => senders.includes(t.sender) && t.stop());

// The mix bus's soft clip (WaveShaperNode, no oversampling: no added delay; a DynamicsCompressorNode has 6 ms of
// look-ahead). The bus gain 0.25 puts ±4 (+12 dBFS) at the curve's ends: bit-exact up to −6 dBFS, then a tanh knee to
// −1 dBFS (0.89). WebRTC sends 16-bit, so anything over full scale was a hard clip for friends (a hot guitar: 904 pinned
// samples), and Opus overshoots a clipped wave: a 1.0 ceiling still pinned 6,789 samples at the receiver.
const SOFT_CLIP = Float32Array.from({ length: 4097 }, (_, k) => {
  const u = 4 * (k / 2048 - 1), a = Math.abs(u);
  return a < 0.5 ? u : Math.sign(u) * (0.5 + 0.39 * Math.tanh((a - 0.5) / 0.39)); // slope 1 at the knee: no kink
});

// A block of samples' { peak, rms } in dBFS, −100 for silence: pf-host's levels scale, so every meter reads one way
const dbfs = (samples) => {
  let peak = 0, sum = 0;
  for (const v of samples) { peak = Math.max(peak, Math.abs(v)); sum += v * v; }
  return { peak: Math.max(-100, 20 * Math.log10(peak)) || -100, rms: Math.max(-100, 10 * Math.log10(sum / samples.length)) || -100 }; // a NaN sample would freeze the meter
};

const rtc = {
  myId: null,
  // Tailscale/LAN connect directly; STUN finds a direct path across the internet. The room server replaces this with
  // Cloudflare STUN + TURN when it has TURN set up, for networks that block direct paths.
  iceServers: [{ urls: 'stun:stun.l.google.com:19302' }, { urls: 'stun:stun.cloudflare.com:3478' }], // two providers, if one is down
  sendSignal: () => {},        // (to, data) set by app.js
  onRemoteStream: () => {},    // (peerId, stream) called once per track; stream may gain tracks
  onRemoteStreamEnded: () => {}, // (peerId, stream)
  onPeerClosed: () => {},      // (peerId)
  onShareEnded: () => {},      // ()
  onCameraEnded: () => {},     // ()
  peers: new Map(),
  mic: null,
  stereo: false,
  inputs: [{ id: '', gain: 1, muted: false }], // devices summed into what we send; id '' = system default
  mixParts: [], // the mix's strips (rtc.strip), one per input
  actx: null,
  micOn: true,
  share: null, // { stream, fps, bitrate }
  camera: null, // { stream, fps, bitrate }
  // streamId -> 'camera', from the sender's { label } signal (sent before its tracks are offered, on the same socket).
  // Unlabelled video is a screen share (also what older versions send).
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
        autoGainControl: processing,
      },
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
      const taken = new Set(this.inputs.filter((x) => x !== input).map((x) => mics.find((d) => d.deviceId === (x.id || 'default'))?.groupId).filter(Boolean));
      const named = mics.filter((d) => input.label && d.label === input.label && !taken.has(d.groupId));
      if (named.length === 1 && named[0].deviceId !== input.id) {
        return Object.assign(await this.openInput({ ...input, id: named[0].deviceId }), { movedTo: named[0].deviceId });
      }
      // a voice uses the system default, and keeps the saved id for when it's plugged back in (ondevicechange)
      return navigator.mediaDevices.getUserMedia(this.micConstraints({ ...input, id: '' }));
    }
  },

  // One input: send the device as-is (no added delay). Two or more, or one with Strong noise suppression or the gate:
  // through Web Audio into one stereo track.
  // the one Web Audio engine for the whole app: mixer, meters and speaking lights
  audio() {
    if (!this.actx) { this.actx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 }); this.setOutput(this.outputId); }
    return this.actx;
  },
  // The "Play friends through" device (app.js): Listen and Solo play there too. Moving the engine's sink doesn't touch
  // what we send (measured: the MediaStreamDestination's sine stays continuous across sink changes).
  outputId: '',
  setOutput(id) {
    this.outputId = id;
    if (this.actx && this.actx.sinkId !== id) this.actx.setSinkId?.(id).catch((e) => console.warn('setSinkId', e));
  },
  part(input) { return this.mixParts.find((p) => p.input === input); }, // by input: mixParts keeps the old order until a rebuild ends
  // one plain mic is sent as is: no Web Audio, so no bus soft clip and no added delay
  direct() {
    const [lone] = this.inputs;
    return this.inputs.length === 1 && !lone.app && !lone.type && lone.send !== false && !this.processed(lone) && !(this.stereo && [0, 1].includes(lone.channel));
  },

  async getMic() {
    const guitar = this.inputs.some((i) => i.type === 'guitar' || i.music); // a guitar or a DAW strip (Add input's preset): music mode, no voice processing
    if (guitar && !this.stereo) this.guitarStereo = this.stereo = true;
    else if (!guitar && this.guitarStereo) this.guitarStereo = this.stereo = false; // the guitar turned it on: voice mode is back
    const jam = this.onlyJam(), inputs = jam ? this.inputs.filter((i) => i.type === 'guitar') : this.inputs;
    if (inputs.some((i) => this.processed(i))) await this.loadNoise(); // on failure processed() turns false
    if (!jam && this.direct()) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const stream = await this.openInput(this.inputs[0]);
      const gain = new GainNode(this.audio());
      this.actx.createMediaStreamSource(stream).connect(gain);
      return { stream, parts: [this.strip({ input: this.inputs[0], stream, gain, pre: gain })], direct: true };
    }
    this.audio().resume(); // not awaited: outside a tap (a reconnect) a browser holds it until one; voice must not wait
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2; // mono inputs land in the center, stereo inputs stay stereo
    const bus = new GainNode(this.actx, { gain: 0.25 });
    bus.connect(new WaveShaperNode(this.actx, { curve: SOFT_CLIP })).connect(dest);
    const hasApp = inputs.some((i) => i.app);
    const parts = [];
    // the interface strips all run in pf-host, on one interface; its PCM (the strips with Send on, and the track) comes
    // in once, on the first of them
    const guitars = inputs.filter((i) => i.type === 'guitar');
    const nat = guitars.length ? await this.openNatives(guitars).catch((e) => ({ error: e.message })) : null;
    try {
      for (const input of inputs) {
        // an app that's closed (or Windows 10), or a guitar whose engine or interface failed, becomes a silent strip
        // showing why, instead of blocking voice
        const part = input.app ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : input.type === 'guitar' ? this.nativePart(input, nat)
            : { stream: await this.openInput(input) };
        const gain = new GainNode(this.actx, { gain: part.native ? 1 : input.gain }); // a native strip's fader is pf-host's
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        let src = part.node ?? (part.stream && this.actx.createMediaStreamSource(part.stream));
        if (part.stream) src = this.pick(part.source = src, input);
        if (part.stream && this.processed(input)) src = this.denoise(src, input, part);
        if (hasApp && part.stream) src = src.connect(new DelayNode(this.actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }));
        // Send and Mute gate the strip into what friends hear; Listen and the meter stay post-fader, so Send off is practising
        // privately. A native strip's are pf-host's (each strip's and the track's Send): its PCM arrives already mixed
        const send = new GainNode(this.actx, { gain: part.native || this.sends(input) ? 1 : 0 });
        src?.connect(gain);
        gain.connect(send).connect(bus);
        gain.connect(meter);
        parts.push(this.strip({ ...part, input, pre: src, gain, send, meter }));
      }
    } catch (e) {
      parts.forEach((p) => p.close());
      if (nat?.stop && !nat.used) nat.stop(); // the interface, not on a part yet
      throw e;
    }
    return { stream: dest.stream, parts, jam };
  },

  // Another app's sound (by process name) as a Web Audio node, fed by the main process. Windows 11 only.
  // name null: every sound except Ping Floyd's own.
  async openApp(name) {
    await (this.appWorklet ??= this.audio().audioWorklet.addModule('app-audio.js'));
    const node = new AudioWorkletNode(this.actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2] });
    const key = `app${++this.appKeys}`;
    const stop = await this.pcmInto(node, key, () => window.pingFloyd.startAppAudio(key, name));
    return { node, stop: () => { stop(); node.port.postMessage('close'); node.disconnect(); } }; // 'close': the worklet ends
  },
  appKeys: 0,
  // Main's PCM stream key straight into node's worklet (preload passes its MessagePort on by window.postMessage), so a
  // stall of this thread can't starve the worklet. start() makes main send it; resolves to what start resolves to.
  async pcmInto(node, key, start) {
    let got;
    const port = new Promise((resolve) => addEventListener('message', got = (e) => {
      if (e.source === window && e.data?.pcmPort === key) resolve(e.ports[0]);
    }));
    try {
      const out = await start();
      const pcm = await port;
      node.port.postMessage({ pcm }, [pcm]);
      return out;
    } finally { removeEventListener('message', got); }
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
  // native (pf-host's mix for its key; its nodes only carry the shared PCM, at unity). set(patch): the input's state onto
  // it, a live change gliding 10 ms; set() at once, routing Listen/Solo once on air. level(): post-fader dBFS. close().
  strip(part) {
    const { input, gain, send } = part;
    let tap; // a direct mic's meter, made when first read (it has no `meter`: that marks a Web Audio mix)
    const native = () => window.pingFloyd.native.call('mix', { key: input.key, gain: input.gain > 0 ? 20 * Math.log10(input.gain) : -100,
      send: this.sends(input), monitor: !!input.listen, solo: !!input.solo }).catch(() => {});
    const web = (patch) => {
      const to = (param, v) => (patch ? param.setTargetAtTime(v, this.actx.currentTime, 0.01) : (param.value = v)); // no zipper clicks
      to(gain.gain, input.gain); // a direct mic's gain is only its Listen tap
      if (send) to(send.gain, this.sends(input) ? 1 : 0);
      if (patch || !this.monitor || !this.mixParts.includes(part)) return;
      for (const node of [part.pre, gain]) try { node?.disconnect(this.monitor); } catch {} // wasn't connected
      // Listen: after the fader; while any strip is soloed, only soloed ones, before it (PFL)
      const soloing = this.inputs.some((x) => x.solo);
      (soloing ? (input.solo ? part.pre : null) : (input.listen ? gain : null))?.connect(this.monitor);
    };
    return Object.assign(part, {
      set: (patch) => { if (part.native) native(); else web(patch); },
      level: () => (part.native ? nativeState.levels?.[input.key] ?? { peak: -100, rms: -100 } // pf-host's: the PCM part carries every sent strip and the track
        : this.levelOf(part.meter ?? (tap ??= gain.connect(new AnalyserNode(this.actx, { fftSize: 512 }))))),
      close: () => {
        const { stream, stop, pre, source, rnnoise, gate } = part;
        stream?.getTracks().forEach((t) => t.stop()); stop?.(); pre?.disconnect(); gain.disconnect(); send?.disconnect();
        [source, rnnoise].forEach((n) => n?.disconnect()); // the gate's level analyser is rendered while anything feeds it
        [rnnoise, gate].forEach((n) => n?.port.postMessage('destroy')); // worklets run until told to stop
      },
    });
  },
  levelOf(analyser) { analyser.getFloatTimeDomainData(this.levelBuf ??= new Float32Array(512)); return dbfs(this.levelBuf); },

  // The mix (and a guitar's interface) runs while anything holds it: 'voice', 'mixer' (the dialog is open), 'jam' (the jam
  // room is open). Voice is one destination of it: joining uses the running mix, leaving keeps it while the others hold.
  // An open song alone builds only the Guitar strip (pf-host): the voice mics stay closed (no OS mic light); voice or
  // the mixer then rebuild it whole, and back to the guitar when only the song holds it again.
  holds: new Set(),
  onlyJam() { return this.holds.size === 1 && this.holds.has('jam'); },
  hold(why) {
    this.holds.add(why);
    const whole = () => (this.mic && this.mixJam && !this.onlyJam() ? this.restartMic() : this.mic); // the guitar-only mix: now the whole mix
    if (this.mic) return Promise.resolve(whole());
    return (this.starting ??= this.restartMic().finally(() => { this.starting = null; })).then(whole);
  },
  release(why) {
    this.holds.delete(why);
    if (!this.holds.size) this.stopMic();
    else if (this.onlyJam() && this.mic && !this.mixJam) this.restartMic().catch(() => {}); // close the voice mics
  },
  // What the mix's state says, applied to a mix's strips: a Send, Mute or fader change made while it was being built
  // reached only the old parts (rtc.part looks up the mix on air)
  applyStrips(parts) {
    parts.forEach((p) => p.set());
    this.sendTrack(parts);
  },

  // Puts a new mix on air.
  use({ stream, parts, direct, jam }) {
    this.mic = stream;
    this.mixParts = parts;
    this.micDirect = !!direct; // the mix on air (direct() reads the inputs, which may have changed since)
    this.mixJam = !!jam;
    parts.forEach((p) => { if (p.stream?.movedTo) p.input.id = p.stream.movedTo; }); // found by name (openInput)
    this.applyMicOn();
    this.applyMonitor();
    return stream;
  },

  setListen(i, on) { this.inputs[i].listen = on; this.applyMonitor(); },
  setSolo(i, on) { this.inputs[i].solo = on; this.applyMonitor(); },
  // What you hear yourself on the output you play friends through (setOutput); never sent. Listen = the strip after its
  // fader (Mute only affects friends). While any strip is soloed you hear only soloed strips, before the fader (PFL), so you
  // can check an input before bringing it up. Friends' mix is untouched. Deafen (deaf) silences it too. A native strip is
  // heard on the interface's own outputs, not here (the browser's output path is ~50 ms): its set() tells pf-host.
  applyMonitor() {
    this.monitor ??= new GainNode(this.audio());
    this.monitor.gain.value = this.deaf ? 0 : 1;
    this.monitor.connect(this.actx.destination);
    this.applyStrips(this.mixParts);
    // pf-host's master switch (the strips, the backing track, the click): on while any strip there is heard
    const soloing = this.inputs.some((x) => x.solo), natives = this.mixParts.filter((p) => p.native);
    const heard = natives.some(({ input }) => (soloing ? input.solo : input.listen));
    if (natives.length) window.pingFloyd.native.call('monitor', { on: heard && !this.deaf }).catch(() => {});
  },

  async setStereo(on) { this.stereo = on; return this.restartMic(); },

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
  // input has no strip Mute (app.js unmutes it; its Mute lamp is the master mute)
  sends(input) { return input.send !== false && !input.muted; },
  setGain(i, gain) { this.change(i, { gain }); },
  setInputMuted(i, muted) { this.change(i, { muted }); },
  // A live change to strip i (no part yet: the mix being built takes it from the input, applyStrips)
  change(i, patch) {
    Object.assign(this.inputs[i], patch);
    this.part(this.inputs[i])?.set(patch);
    if ('send' in patch || 'muted' in patch) this.sendTrack(); // the track's default follows the guitars' sends
  },

  // One rebuild at a time: an older rebuild finishing last would put a stale mix on air. One waiting is enough: it reads
  // this.inputs when it starts (rapid toggles would each reload a model, a stall of all our sound).
  restartMic() {
    const run = () => { this.queued = null; return this.rebuildMic(); };
    return (this.queued ??= this.rebuilding = (this.rebuilding ?? Promise.resolve()).then(run, run));
  },

  // Builds the mix, or a new one in place of the running one (no mic yet: the first, from hold)
  async rebuildMic() {
    if (!this.holds.size) return null;
    const next = await this.getMic();
    this.applyStrips(next.parts);
    if (!this.holds.size) { next.stream.getTracks().forEach((t) => t.stop()); next.parts.forEach((p) => p.close()); return null; } // released meanwhile
    const track = next.stream.getAudioTracks()[0];
    track.enabled = this.sending(next.direct); // before it goes on air: a muted user's new mix must not be heard while peers swap
    for (const peer of this.peers.values()) await peer.micSender?.replaceTrack(track);
    this.stopMic();
    this.use(next);
    this.peers.forEach((p) => this.tune(p));
    return this.mic;
  },

  stopMic() {
    this.mic?.getTracks().forEach((t) => t.stop());
    this.mixParts.forEach((p) => p.close());
    this.mic = null;
    this.mixParts = [];
  },

  setMicOn(on) { this.micOn = on; this.applyMicOn(); },
  applyMicOn() { this.mic?.getAudioTracks().forEach((t) => { t.enabled = this.sending(this.micDirect); }); },
  // a direct mix is the mic itself: its Send off must disable the track (a mix's Send is its own gain)
  sending(direct) { return this.micOn && !(direct && this.inputs[0]?.send === false); },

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
    const peer = { id, pc, polite: this.myId > id, makingOffer: false, ignoreOffer: false, micSender: null, shareSenders: [], cameraSenders: [] };
    this.peers.set(id, peer);

    const micTrack = this.mic.getAudioTracks()[0];
    peer.micSender = pc.addTrack(micTrack, this.mic);
    if (this.share) this.addShare(peer);
    if (this.camera) this.addCamera(peer);

    pc.onnegotiationneeded = async () => {
      try {
        peer.makingOffer = true;
        await pc.setLocalDescription();
        this.sendSignal(id, { description: pc.localDescription });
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
      stream.onremovetrack = () => { if (!stream.getTracks().length) this.onRemoteStreamEnded(id, stream); };
    };
    pc.onconnectionstatechange = () => {
      if (pc.connectionState === 'connected') { clearTimeout(peer.watchdog); this.tune(peer); }
      if (pc.connectionState === 'failed') pc.restartIce();
    };
    // Safety net: if a call hasn't connected in 10 s, the side that started it rebuilds both ends
    // (restartIce can't revive an end that never gathered candidates).
    if (!peer.polite) peer.watchdog = setTimeout(() => this.resetPeer(id), 10000);
    return peer;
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

  async handleSignal(from, { description, candidate, reset, label }) {
    if (reset) return this.closePeer(from);
    // may arrive before we have a peer for them (they start the call): keep it by stream id
    if (label) return typeof label.stream === 'string' && label.kind === 'camera' && this.remoteKinds.set(label.stream, 'camera');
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
        if (description.type === 'offer') {
          await pc.setLocalDescription();
          this.sendSignal(from, { description: pc.localDescription });
        }
        this.tune(peer);
      } else if (candidate) {
        await pc.addIceCandidate(candidate).catch((e) => { if (!peer.ignoreOffer) throw e; });
      }
    } catch (e) {
      console.error('signal from', from, e);
    }
  },

  // Bitrate / framerate caps per sender. Only works once negotiated (encodings exist), so it's called often.
  tune(peer) {
    for (const sender of peer.pc.getSenders()) {
      if (!sender.track) continue;
      const params = sender.getParameters();
      if (!params.encodings?.length) continue;
      const enc = params.encodings[0];
      if (sender === peer.micSender) enc.maxBitrate = this.stereo ? 510000 : 128000;
      else if (sender.track.kind === 'audio') enc.maxBitrate = 256000; // shared app/system audio
      else if (peer.cameraSenders.includes(sender)) {
        if (!this.camera) continue;
        enc.maxBitrate = this.camera.bitrate;
        enc.maxFramerate = this.camera.fps;
      } else if (this.share) {
        enc.maxBitrate = this.share.bitrate;
        enc.maxFramerate = this.share.fps;
        // Measured: other modes start at ~417x269 from the low initial bandwidth estimate and climb back very slowly.
        params.degradationPreference = 'maintain-resolution';
      }
      sender.setParameters(params).catch((e) => console.warn('setParameters', e));
    }
  },

  // One-way voice delay estimate (ms): half the network round trip + receive jitter buffer + one 10 ms packet.
  // Leaves out sound card buffers on each end (a few ms each), which the browser doesn't report.
  // Checked against the measured track-to-track delay (npm run latency): mean error +2 ms, usually within ±9.
  async latency(peer) {
    const stats = await peer.pc.getStats();
    let rtt = null, mic = null;
    stats.forEach((r) => {
      if (r.type === 'candidate-pair' && r.nominated && r.currentRoundTripTime != null) rtt = r.currentRoundTripTime;
      // the mic is always negotiated before any share audio, so it has the lowest mid
      if (r.type === 'inbound-rtp' && r.kind === 'audio' && (!mic || Number(r.mid) < Number(mic.mid))) mic = r;
    });
    if (rtt == null || !mic?.jitterBufferEmittedCount) return null;
    const prev = peer.jb ?? { delay: 0, count: 0 };
    peer.jb = { delay: mic.jitterBufferDelay, count: mic.jitterBufferEmittedCount };
    const n = peer.jb.count - prev.count;
    if (n <= 0) return null;
    const buffer = ((peer.jb.delay - prev.delay) / n) * 1000;
    return Math.round((rtt / 2) * 1000 + buffer + 10);
  },

  // source: { id, name } from the picker. height: null for source resolution.
  // sound: system audio. Windows: everything except Ping Floyd, so friends don't hear themselves. Elsewhere (no
  // app capture) the browser's loopback, which on mac may include friends' voices.
  async startShare(source, { height, fps, motion, sound = true }) {
    // In a browser (web app) there is no picker of ours or app capture: getDisplayMedia shows the browser's picker,
    // with its own "Share audio" checkbox.
    await window.pingFloyd?.pickSource(source);
    const own = sound && window.pingFloyd ? await this.openApp(null).catch(() => null) : null;
    const stream = await navigator.mediaDevices.getDisplayMedia({ video: true, audio: sound && !own })
      .catch((e) => { own?.stop(); throw e; });
    if (own) {
      const dest = this.actx.createMediaStreamDestination();
      own.node.connect(dest);
      stream.addTrack(dest.stream.getAudioTracks()[0]);
    }
    const [video] = stream.getVideoTracks();
    const size = height ? { width: { max: Math.round((height * 16) / 9) }, height: { max: height } } : {};
    await video.applyConstraints({ ...size, frameRate: { ideal: fps, max: fps } }).catch((e) => console.warn('constraints', e));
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
        frameRate: { ideal: 30, max: 30 },
      },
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
    let video = null, error = null;
    try { video = (await this.openCamera(opts)).getVideoTracks()[0]; } catch (e) {
      error = e;
      video = back ? (await this.openCamera(back).catch(() => null))?.getVideoTracks()[0] : null;
    }
    if (this.camera?.stream !== stream) { video?.stop(); return null; } // stopped (or restarted) meanwhile
    if (!video) { this.stopCamera(); throw error; }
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
    this.camera.stream.getTracks().forEach((t) => { t.onended = null; t.stop(); });
    this.camera = null;
    this.onCameraEnded();
  },

  leave() {
    this.stopShare();
    this.stopCamera();
    this.remoteKinds.clear();
    [...this.peers.keys()].forEach((id) => this.closePeer(id));
    this.release('voice'); // the mixer or jam room may still hold the mix: your monitoring goes on
  },
};

// ---------- noise suppression
// Per mic input (never app strips, never the mix). ns: 'off' | 'standard' (the browser's own) | 'strong' (RNNoise, ML
// noise removal in an AudioWorklet); gate: noise-gate.js. Strong or the gate puts even a lone input through Web Audio:
// that's the price. RNNoise adds 992 frames, 20.7 ms (measured: the worklet's 512-frame buffer plus RNNoise's own 10 ms
// frame), on top of the Web Audio hop the mixer pays too. With both off a lone input stays direct.
// vendor/noise/ is @sapphi-red/web-noise-suppressor's dist copied as is (devDependency; host.test.js checks the copy).
Object.assign(rtc, {
  noiseError: null, // why the worklets couldn't load here; Strong then falls back to Standard and the gate to off

  // Music mode keeps its own choice, default off, so Strong only colors music when picked there.
  noise(input) {
    if (input.app || input.type === 'guitar') return { ns: 'off', gate: false }; // a guitar's sound is pf-host's
    const ns = (this.stereo ? input.nsMusic : input.ns) ?? (this.stereo ? 'off' : 'standard');
    if (this.noiseError) return { ns: ns === 'strong' ? 'standard' : ns, gate: false };
    return { ns, gate: !!input.gate };
  },
  processed(input) { const { ns, gate } = this.noise(input); return ns === 'strong' || gate; },

  // Loads the worklets and the wasm once. Never throws or hangs (joining voice waits for it): a failure (old browser,
  // no wasm SIMD, CSP, a stuck download) sets noiseError.
  loadNoise() {
    return (this.noiseLoad ??= this.within((async () => {
      const actx = this.audio();
      if (actx.sampleRate !== 48000) throw new Error(`audio runs at ${actx.sampleRate} Hz; RNNoise needs 48 kHz`);
      const wasm = await (await fetch('vendor/noise/rnnoise_simd.wasm')).arrayBuffer();
      await WebAssembly.compile(wasm); // fail here: in the worklet a bad wasm only means silence on air
      await Promise.all([actx.audioWorklet.addModule('vendor/noise/rnnoise.js'), actx.audioWorklet.addModule('noise-gate.js')]);
      this.rnnoiseWasm = wasm;
    })()).catch((e) => { this.noiseError = e.message; console.warn('noise suppression unavailable', e); }));
  },

  // src -> [RNNoise] -> [gate], returns the last node. The part keeps the nodes: its close() ends them, the mixer's gate
  // slider sets the threshold and its level reads `gateLevel` (what the gate hears).
  denoise(src, input, part) {
    const { ns, gate } = this.noise(input);
    if (ns === 'strong') {
      // one RNNoise per channel (only channels that arrive cost CPU): a stereo input stays stereo, even in voice mode
      const options = { processorOptions: { maxChannels: 2, wasmBinary: this.rnnoiseWasm } };
      src = src.connect(part.rnnoise = new AudioWorkletNode(this.actx, '@sapphi-red/web-noise-suppressor/rnnoise', options));
    }
    if (gate) {
      src.connect(part.gateLevel = new AnalyserNode(this.actx, { fftSize: 512 }));
      src = src.connect(part.gate = new AudioWorkletNode(this.actx, 'noise-gate', { parameterData: { threshold: input.threshold ?? -50 } }));
    }
    return src;
  },

  within(promise, ms = 5000) {
    return Promise.race([promise, new Promise((_, fail) => setTimeout(() => fail(new Error(`took over ${ms / 1000} s`)), ms))]);
  },

  // live, no rebuild
  setThreshold(i, db) {
    this.inputs[i].threshold = db;
    const param = this.part(this.inputs[i])?.gate?.parameters.get('threshold');
    if (param) param.value = db;
  },
});

// ---------- native guitar engine
// Guitar ("interface") strips (desktop, when main.js found pf-host): the interface (ASIO, else WASAPI; CoreAudio) and up to 16 strips,
// each one input or stereo pair of it with its own rack (effects, the TONE3000 plug-in or none) and fader, run in
// pf-host, in the driver's callback. Hear yourself plays on the interface's outputs at the driver's latency (no browser in
// that path). What friends hear (the strips with Send on, after their faders, and the backing track or jam song) comes
// here once as PCM into the Add app worklet, on the first of those strips' parts, at unity: the faders, Send and Mute are
// pf-host's (its strip's set: rtc.strip). One interface at a time (one helper). main.js keeps each strip's rack per input.key.
Object.assign(rtc, {
  legacyState: async () => null, // (input) -> a state saved before main.js kept them; app.js sets it
  wasapiShared: () => false, // (native) -> open Windows audio shared, not exclusive; app.js sets it (the same hint during a jam take)
  wasapiSharedSent: undefined, // the hint the open device got (undefined: none open)
  nativeOk: false, // pf-host is in this build (app.js asks main.js)
  // mixes with a native strip (two overlap during a rebuild): the device closes when the last one stops, i.e. when nothing
  // holds the mix any more (rtc.hold: voice, the mixer, the jam room)
  nativeUsers: 0,

  // Opens the interface of the first strip with one and gives pf-host the strips on it. A strip on another interface (or
  // none) is refused: it gets its own error. -> { node, stop, open, strips: { key: { rack, missing, error } }, errors: Map }
  async openNatives(inputs) {
    if (!this.nativeOk) throw new Error('Low latency runs in the Windows and Mac desktop apps.');
    const native = window.pingFloyd.native;
    const first = inputs.find((i) => i.native?.device)?.native, { type = 'ASIO', device, buffer = 64, output } = first ?? {};
    if (!device) throw new Error('Pick your interface');
    const errors = new Map(), on = inputs.filter((i) => i.native?.device === device);
    for (const i of inputs) if (!on.includes(i)) errors.set(i, `One interface at a time: your other strips are on ${device}. Pick it here too.`);
    const shared = type === 'WASAPI' ? this.wasapiShared(first) : undefined;
    const open = await native.call('open', { type, device, buffer, ...(output && { output }), ...(shared !== undefined && { shared }) }); // output: an input-only device's playback
    this.wasapiSharedSent = shared;
    this.nativeUsers++;
    const release = () => { if (--this.nativeUsers === 0) { this.wasapiSharedSent = undefined; native.call('close').catch(() => {}); } };
    try {
      const { strips } = await native.call('strips', { list: on.map((i) => ({ key: i.key, channel: i.channel })) });
      for (const i of on) {
        const s = strips[i.key];
        const old = !s.restored && !s.missing && !s.error && await this.legacyState(i).catch(() => null);
        if (old) await native.call('setState', { key: i.key, state: old });
      }
      await (this.appWorklet ??= this.audio().audioWorklet.addModule('app-audio.js'));
      const node = new AudioWorkletNode(this.actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2], processorOptions: { float: true } });
      const key = `native${++this.appKeys}`;
      await this.pcmInto(node, key, () => native.pcm(key));
      // 'close': the worklet closes its port, so main stops posting to it
      return { node, open, strips, errors, stop: () => { node.port.postMessage('close'); node.disconnect(); release(); } };
    } catch (e) {
      release();
      throw e;
    }
  },
  // A strip's part: its rack; the first gets the PCM node (and stopping it releases the interface)
  nativePart(input, nat) {
    const s = nat.strips?.[input.key];
    if (nat.error || !s) return { error: nat.error ?? nat.errors?.get(input) ?? 'Pick your interface' };
    const part = { native: { ...nat.open, rack: s.rack, missing: s.missing }, error: s.error };
    if (!nat.used) { nat.used = true; Object.assign(part, { node: nat.node, stop: nat.stop }); }
    return part;
  },
  // pf-host's track bus (the backing track, the jam song) has its own Send: the first guitar strip's trackSend once
  // pressed, until then on while any guitar strip sends (as before it had one), so nobody's mix changed by itself
  trackSends() {
    const guitars = this.inputs.filter((i) => i.type === 'guitar');
    return guitars[0]?.trackSend ?? guitars.some((i) => this.sends(i));
  },
  setTrackSend(on) {
    const first = this.inputs.find((i) => i.type === 'guitar');
    if (first) { first.trackSend = on; this.sendTrack(); }
  },
  sendTrack(parts = this.mixParts) {
    if (parts.some((p) => p.native)) window.pingFloyd.native.call('mix', { track: true, send: this.trackSends() }).catch(() => {});
  },
});
