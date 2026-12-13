// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
/* global mungeOpus */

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
  mixParts: [], // [{ stream, gain, meter }] while mixing 2+ inputs
  actx: null,
  micOn: true,
  share: null, // { stream, fps, bitrate }
  camera: null, // { stream, fps, bitrate }
  // streamId -> 'camera', from the sender's { label } signal (sent before its tracks are offered, on the same socket).
  // Unlabelled video is a screen share (also what older versions send).
  remoteKinds: new Map(),

  micConstraints(input) {
    // Stereo/music mode turns off all voice processing (it would collapse audio to mono and eat music).
    // A guitar never gets any, and opens both interface channels (pick() takes the guitar's).
    const guitar = input.type === 'guitar';
    const processing = !this.stereo && !guitar;
    return {
      audio: {
        deviceId: input.id ? { exact: input.id } : undefined,
        channelCount: this.stereo || guitar ? 2 : 1,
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
      // A guitar never falls back: the laptop mic through an amp sends the room, distorted
      if (input.type === 'guitar') throw new Error('Interface not connected');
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
    return this.inputs.length === 1 && !lone.app && !lone.type && !this.processed(lone) && !(this.stereo && [0, 1].includes(lone.channel));
  },

  async getMic() {
    this.rebuiltAt = performance.now(); // a model load stalls the audio thread: the CPU warning waits (app.js drawMeters)
    const guitar = this.inputs.some((i) => i.type === 'guitar'); // a guitar in the call: music mode, no voice processing
    if (guitar && !this.stereo) this.guitarStereo = this.stereo = true;
    else if (!guitar && this.guitarStereo) this.guitarStereo = this.stereo = false; // the guitar turned it on: voice mode is back
    if (this.inputs.some((i) => this.processed(i))) await this.loadNoise(); // on failure processed() turns false
    if (this.direct()) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const stream = await this.openInput(this.inputs[0]);
      const gain = new GainNode(this.audio());
      this.actx.createMediaStreamSource(stream).connect(gain);
      return { stream, parts: [{ input: this.inputs[0], stream, gain, pre: gain }] };
    }
    this.audio().resume(); // not awaited: outside a tap (a reconnect) a browser holds it until one; voice must not wait
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2; // mono inputs land in the center, stereo inputs stay stereo
    const bus = new GainNode(this.actx, { gain: 0.25 });
    bus.connect(new WaveShaperNode(this.actx, { curve: SOFT_CLIP })).connect(dest);
    const hasApp = this.inputs.some((i) => i.app);
    const parts = [];
    try {
      for (const input of this.inputs) {
        const gain = new GainNode(this.actx, { gain: input.muted ? 0 : input.gain });
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        // an app that's closed (or Windows 10), or a guitar's missing interface, becomes a silent strip showing why,
        // instead of blocking voice
        const part = input.app ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : input.type === 'guitar' && input.engine === 'native' && this.nativeOk ? await this.openNative(input).catch((e) => ({ error: e.message }))
          : input.type === 'guitar' ? await this.openInput(input).then((stream) => ({ stream }), (e) => ({ error: e.message }))
            : { stream: await this.openInput(input) };
        let src = part.node ?? (part.stream && this.actx.createMediaStreamSource(part.stream));
        if (part.stream) src = this.pick(part.source = src, input, part);
        if (part.stream && this.processed(input)) src = this.denoise(src, input, part);
        if (part.stream && input.type === 'guitar') src = await this.amp(src, input, part);
        if (hasApp && part.stream) src = src.connect(new DelayNode(this.actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }));
        src?.connect(gain);
        gain.connect(bus);
        gain.connect(meter);
        parts.push({ ...part, input, pre: src, gain, meter });
      }
    } catch (e) {
      this.stopParts(parts);
      throw e;
    }
    return { stream: dest.stream, parts };
  },

  // Another app's sound (by process name) as a Web Audio node, fed by the main process. Windows 11 only.
  // name null: every sound except Ping Floyd's own.
  async openApp(name) {
    await (this.appWorklet ??= this.audio().audioWorklet.addModule('app-audio.js'));
    const node = new AudioWorkletNode(this.actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2] });
    const stop = await window.pingFloyd.startAppAudio(`app${++this.appKeys}`, name, (chunk) => node.port.postMessage(chunk));
    return { node, stop: () => { stop(); node.disconnect(); } };
  },
  appKeys: 0,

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

  // Which input of a 2-channel device: channel 0 = In 1, 1 = In 2 (mono). null: a guitar sums both to mono (centred, each
  // at full level: a dry guitar on In 1 was hard left), any other input stays as it is (stereo in music mode). A voice
  // input opens 2 channels only in music mode, so it picks only then: a vocal mic on In 2 no longer carries the guitar on In 1.
  pick(src, input, part) {
    const guitar = input.type === 'guitar';
    const channels = [0, 1].includes(input.channel) ? [input.channel] : guitar ? [0, 1] : null;
    if (!channels || !(guitar || this.stereo)) return src;
    const pick = new GainNode(this.actx, { channelCount: 1, channelCountMode: 'explicit' });
    const split = src.connect(new ChannelSplitterNode(this.actx, { numberOfOutputs: 2 }));
    for (const ch of channels) split.connect(pick, ch); // two connections into one input add up
    if (guitar) pick.connect(part.inMeter = new AnalyserNode(this.actx, { fftSize: 512 })); // the level before gate and amp
    return pick; // a mono device has no In 2: that strip is silent
  },

  stopParts(parts) {
    for (const { stream, stop, pre, gain, source, feed, rnnoise, gate, nam, namOut } of parts) {
      stream?.getTracks().forEach((t) => t.stop()); stop?.(); pre?.disconnect(); gain.disconnect();
      if (namOut) nam.disconnect(namOut);
      if (nam && --nam.users === 0) { nam.model = null; nam.dispose().catch(() => {}); } // frees its wasm model and stops its worklet
      [source, feed, rnnoise].forEach((n) => n?.disconnect()); // the gate's level analyser is rendered while anything feeds it; feed: a kept amp's
      [rnnoise, gate].forEach((n) => n?.port.postMessage('destroy')); // worklets run until told to stop
    }
  },

  async startMic() { return this.use(await this.getMic()); },

  // Puts a new mix on air. A kept amp's new feed (amp()) is plugged in only here, once the old mix is out: both at
  // once drive it 6 dB hot.
  use({ stream, parts }) {
    this.mic = stream;
    this.mixParts = parts;
    parts.forEach((p) => {
      if (p.stream?.movedTo) p.input.id = p.stream.movedTo; // found by name (openInput)
      p.attach?.();
    });
    this.applyMicOn();
    this.applyMonitor();
    this.rebuiltAt = performance.now();
    return stream;
  },

  setListen(i, on) { this.inputs[i].listen = on; this.applyMonitor(); },
  setSolo(i, on) { this.inputs[i].solo = on; this.applyMonitor(); },
  // What you hear yourself on the output you play friends through (setOutput); never sent. Listen = the strip after its
  // fader and mute. While any strip is soloed you hear only soloed strips, before fader and mute (console PFL), so you
  // can check an input before bringing it up. Friends' mix is untouched. Deafen (deaf) silences it too.
  applyMonitor() {
    this.monitor ??= new GainNode(this.audio());
    this.monitor.gain.value = this.deaf ? 0 : 1;
    this.monitor.connect(this.actx.destination);
    const soloing = this.inputs.some((x) => x.solo);
    this.mixParts.forEach(({ input, pre, gain, native }) => {
      for (const node of [pre, gain]) try { node?.disconnect(this.monitor); } catch {} // wasn't connected
      const tap = soloing ? (input.solo ? pre : null) : (input.listen ? gain : null);
      // a native strip is heard on the interface's own outputs, not here (the browser's output path is ~50 ms)
      if (native) window.pingFloyd.native.call('monitor', { on: !!tap && !this.deaf }).catch(() => {});
      else tap?.connect(this.monitor);
    });
  },

  async setStereo(on) { this.stereo = on; return this.restartMic(); },

  setGain(i, value) { this.inputs[i].gain = value; this.applyGain(i); },
  setInputMuted(i, muted) { this.inputs[i].muted = muted; this.applyGain(i); },
  applyGain(i) {
    const part = this.part(this.inputs[i]);
    const target = this.inputs[i].muted ? 0 : this.inputs[i].gain;
    part?.gain.gain.setTargetAtTime(target, this.actx.currentTime, 0.01); // 10 ms glide, no zipper clicks
  },

  // One rebuild at a time: an older rebuild finishing last would put a stale mix on air. One waiting is enough: it reads
  // this.inputs when it starts (rapid toggles would each reload a model, a stall of all our sound).
  restartMic() {
    const run = () => { this.queued = null; return this.rebuildMic(); };
    return (this.queued ??= this.rebuilding = (this.rebuilding ?? Promise.resolve()).then(run, run));
  },

  async rebuildMic() {
    if (!this.mic) return null;
    const next = await this.getMic();
    if (!this.mic) { next.stream.getTracks().forEach((t) => t.stop()); this.stopParts(next.parts); return null; } // left meanwhile
    const track = next.stream.getAudioTracks()[0];
    track.enabled = this.micOn; // before it goes on air: a muted user's new mix must not be heard while peers swap
    for (const peer of this.peers.values()) await peer.micSender?.replaceTrack(track);
    this.stopMic();
    this.use(next);
    this.peers.forEach((p) => this.tune(p));
    return this.mic;
  },

  stopMic() {
    this.mic?.getTracks().forEach((t) => t.stop());
    this.stopParts(this.mixParts);
    this.mic = null;
    this.mixParts = [];
  },

  setMicOn(on) { this.micOn = on; this.applyMicOn(); },
  applyMicOn() { this.mic?.getAudioTracks().forEach((t) => { t.enabled = this.micOn; }); },

  // Make our peer connections match the set of people in voice.
  syncPeers(voiceIds) {
    if (!this.mic) return;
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
      if (!this.mic || description?.type !== 'offer') return; // not in voice, or a stale answer: only an offer starts our end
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
    this.stopMic();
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
    if (input.app) return { ns: 'off', gate: false };
    if (input.type === 'guitar') return { ns: 'off', gate: !!input.gate && !this.noiseError }; // the gate sits before the amp: hum and pickup noise between phrases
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

  // src -> [RNNoise] -> [gate], returns the last node. The part keeps the nodes: stopParts ends them, the mixer's gate
  // slider sets the threshold and its level reads `level` (what the gate hears).
  denoise(src, input, part) {
    const { ns, gate } = this.noise(input);
    if (ns === 'strong') {
      // one RNNoise per channel (only channels that arrive cost CPU): a stereo input stays stereo, even in voice mode
      const options = { processorOptions: { maxChannels: 2, wasmBinary: this.rnnoiseWasm } };
      src = src.connect(part.rnnoise = new AudioWorkletNode(this.actx, '@sapphi-red/web-noise-suppressor/rnnoise', options));
    }
    if (gate) {
      src.connect(part.level = new AnalyserNode(this.actx, { fftSize: 512 }));
      src = src.connect(part.gate = new AudioWorkletNode(this.actx, 'noise-gate', { parameterData: { threshold: input.threshold ?? -50 } }));
    }
    return src;
  },

  // live, no rebuild
  setThreshold(i, db) {
    this.inputs[i].threshold = db;
    const param = this.part(this.inputs[i])?.gate?.parameters.get('threshold');
    if (param) param.value = db;
  },
});

// ---------- guitar input
// A strip of type 'guitar' (desktop app): its interface channel (pick()), the optional gate (denoise()), a
// Neural Amp Modeler amp (NamNode; vendor/nam/ is neural-amp-modeler-wasm's dist, host.test.js checks the copy), then a
// cab IR (IrNode). Always through Web Audio, even alone: one more 128-frame hop (~3 ms). input.tone is
// { model: .nam text | null, ir: WAV bytes | null, meta }, null for none (dry), undefined until loadTone (app.js,
// IndexedDB) has read it. If the engine or the tone can't load, the strip sends the dry guitar and shows why; joining
// voice never waits more than 5 s on it.
Object.assign(rtc, {
  namError: null,
  loadTone: async () => null, // (input) -> its saved tone; app.js sets it
  irs: new WeakMap(), // IR bytes -> decoded AudioBuffer
  nams: new WeakMap(), // input -> its NamNode (.model; .users: the mixes using it), kept across rebuilds

  within(promise, ms = 5000) {
    return Promise.race([promise, new Promise((_, fail) => setTimeout(() => fail(new Error(`took over ${ms / 1000} s`)), ms))]);
  },

  // { NamEngine, IrNode, …, engine } once; null (and namError) if it can't load here
  loadNam() {
    return (this.namLoad ??= this.within((async () => {
      const lib = await import('./vendor/nam/index.js');
      return { ...lib, engine: await lib.NamEngine.attach(this.audio(), { assetBaseUrl: 'vendor/nam/' }) }; // our 48 kHz: A2 models need it
    })()).catch((e) => { this.namError = e.message; this.namLoad = null; console.warn('amp engine unavailable', e); return null; })); // the next rebuild tries again (a slow first load: cold disk, antivirus)
  },

  async amp(src, input, part) {
    part.feed = src; // the amp's feed: stopParts unplugs it, since the next mix may keep the amp
    if (input.tone === undefined) input.tone = (await this.loadTone(input).catch(() => null)) ?? null;
    const { model, ir } = input.tone ?? {};
    if (!model && !ir) return src;
    try {
      const nam = await this.loadNam();
      if (!nam) throw new Error(`the amp engine couldn't load (${this.namError})`);
      if (model) {
        // A rebuild keeps the amp of the mix on air: a model loads on the audio thread and stalls all our sound
        // (100-300 ms, the library says). The new feed is plugged in (attach) once the old mix is stopped.
        const kept = this.nams.get(input);
        const amp = part.nam = kept?.model === model ? kept : await this.within(nam.engine.createNode());
        amp.users = (amp.users ?? 0) + 1;
        this.ampGains(amp, input);
        if (amp === kept) part.attach = () => part.feed.connect(amp);
        else {
          await this.within(amp.loadModel(model));
          this.nams.set(input, Object.assign(amp, { model }));
          src.connect(amp);
        }
        src = part.namOut = amp.connect(new GainNode(this.actx)); // this mix's own: stopping the old mix leaves the new one's
      }
      if (ir) {
        if (!this.irs.has(ir)) this.irs.set(ir, await this.actx.decodeAudioData(ir.slice(0))); // decoding detaches its input
        const cab = new nam.IrNode(this.actx);
        cab.load(this.irs.get(ir));
        src.connect(cab.input);
        src = cab.output;
      }
    } catch (e) {
      part.error = `${src === part.namOut ? 'No cab' : 'Sending your dry guitar'}: ${e.message}`;
    }
    return src;
  },

  // Drive (the amp's inputGain: how hard the model is hit) and Level (its outputGain), dB saved on the input; live.
  ampGains(amp, input) {
    amp.inputGain.setTargetAtTime(10 ** ((input.drive ?? 0) / 20), this.actx.currentTime, 0.01);
    amp.outputGain.setTargetAtTime(10 ** ((input.level ?? 0) / 20), this.actx.currentTime, 0.01);
  },
  setAmpGain(i, key, db) {
    this.inputs[i][key] = db;
    const amp = this.part(this.inputs[i])?.nam;
    if (amp) this.ampGains(amp, this.inputs[i]);
  },
});

// ---------- native guitar engine
// A Guitar strip with engine 'native' (desktop, when main.js found pf-host): the interface (ASIO) and the TONE3000
// plug-in run in pf-host, in the driver's callback. Hear yourself plays on the interface's outputs at the driver's
// latency (no browser in that path); what friends hear comes here as PCM into the Add app worklet. One interface at a
// time (one helper): the strip that opens it owns it. The plug-in's state (the tone) is saved per strip in IndexedDB.
Object.assign(rtc, {
  loadNativeState: async () => null, // (input) -> its saved plug-in state (base64); app.js sets it
  nativeOk: false, // pf-host is in this build (app.js asks main.js)
  nativeUsers: 0, // mixes with a native strip: the device closes when the last one stops (leaving voice)

  async openNative(input) {
    const native = window.pingFloyd.native;
    const { type = 'ASIO', device, buffer = 64 } = input.native ?? {};
    if (!device) throw new Error('Pick your interface');
    const open = await native.call('open', { type, device, buffer, inputs: [0, 1].includes(input.channel) ? [input.channel] : [0, 1] });
    this.nativeUsers++;
    const release = () => { if (--this.nativeUsers === 0) native.call('close').catch(() => {}); };
    try {
      const plugin = await native.call('load').catch((e) => ({ error: `Sending your dry guitar: ${e.message}` }));
      if (!plugin.missing && !plugin.error) {
        const state = await this.loadNativeState(input).catch(() => null);
        if (state) await native.call('setState', { state });
      }
      await (this.appWorklet ??= this.audio().audioWorklet.addModule('app-audio.js'));
      const node = new AudioWorkletNode(this.actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2] });
      const stop = native.onPcm((chunk) => node.port.postMessage(chunk));
      return { node, native: { ...open, missing: !!plugin.missing }, error: plugin.error, stop: () => { stop(); node.disconnect(); release(); } };
    } catch (e) {
      release();
      throw e;
    }
  },
});
