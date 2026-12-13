// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
/* global mungeOpus */

// Stop a share's or camera's slots, not just their tracks: removeTrack leaves an inactive slot in every later offer, so
// each toggle grew the connection's description for good (11 slots after 10 shares vs 2; the room relay caps a message).
const stopSenders = (pc, senders) => pc.getTransceivers().forEach((t) => senders.includes(t.sender) && t.stop());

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
    // A guitar never gets any, and opens both interface channels (amp() picks the guitar's).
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
    for (const ctx of [this.actx, this.jamCtx]) if (ctx && ctx.sinkId !== id) ctx.setSinkId?.(id).catch((e) => console.warn('setSinkId', e));
  },
  part(input) { return this.mixParts.find((p) => p.input === input); }, // by input: mixParts keeps the old order until a rebuild ends

  async getMic() {
    const guitar = this.inputs.some((i) => i.type === 'guitar'); // a guitar in the call: music mode, no voice processing
    if (guitar && !this.stereo) this.guitarStereo = this.stereo = true;
    else if (!guitar && this.guitarStereo) this.guitarStereo = this.stereo = false; // the guitar turned it on: voice mode is back
    if (this.inputs.some((i) => this.processed(i))) await this.loadNoise(); // on failure processed() turns false
    if (this.inputs.length === 1 && !this.inputs[0].app && !this.inputs[0].type && !this.processed(this.inputs[0])) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const stream = await this.openInput(this.inputs[0]);
      const gain = new GainNode(this.audio());
      this.actx.createMediaStreamSource(stream).connect(gain);
      return { stream, parts: [{ input: this.inputs[0], stream, gain, pre: gain }] };
    }
    this.audio().resume(); // not awaited: outside a tap (a reconnect) a browser holds it until one; voice must not wait
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2; // mono inputs land in the center, stereo inputs stay stereo
    const hasApp = this.inputs.some((i) => i.app);
    const parts = [];
    try {
      for (const input of this.inputs) {
        const gain = new GainNode(this.actx, { gain: input.muted ? 0 : input.gain });
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        // an app that's closed (or Windows 10), or a guitar's missing interface, becomes a silent strip showing why,
        // instead of blocking voice
        const part = input.app ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : input.type === 'guitar' ? await this.openInput(input).then((stream) => ({ stream }), (e) => ({ error: e.message }))
            : { stream: await this.openInput(input) };
        let src = part.node ?? (part.stream && this.actx.createMediaStreamSource(part.stream));
        if (part.stream && this.processed(input)) src = this.denoise(src, input, part);
        if (part.stream && input.type === 'guitar') src = await this.amp(src, input, part);
        if (hasApp && part.stream) src = src.connect(new DelayNode(this.actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }));
        src?.connect(gain);
        gain.connect(dest);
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
    const input = stream.getAudioTracks()[0]?.getSettings().latency ?? 0.01;
    const output = this.actx.outputLatency || this.actx.baseLatency + 0.01; // reads 0 until audio has played
    return Math.max(0, 0.03 - output - input);
  },

  stopParts(parts) {
    for (const { stream, stop, pre, gain, source, rnnoise, gate, nam, namOut } of parts) {
      stream?.getTracks().forEach((t) => t.stop()); stop?.(); pre?.disconnect(); gain.disconnect();
      if (namOut) nam.disconnect(namOut);
      if (nam && --nam.users === 0) { nam.model = null; nam.dispose().catch(() => {}); } // frees its wasm model and stops its worklet
      [source, rnnoise].forEach((n) => n?.disconnect()); // the gate's level analyser is rendered while anything feeds it
      [rnnoise, gate].forEach((n) => n?.port.postMessage('destroy')); // worklets run until told to stop
    }
  },

  async startMic() {
    ({ stream: this.mic, parts: this.mixParts } = await this.getMic());
    this.mixParts.forEach((p) => p.attach?.());
    this.applyMicOn();
    this.applyMonitor();
    return this.mic;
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
    this.mixParts.forEach(({ input, pre, gain }) => {
      for (const node of [pre, gain]) try { node?.disconnect(this.monitor); } catch {} // wasn't connected
      const tap = soloing ? (input.solo ? pre : null) : (input.listen ? gain : null);
      tap?.connect(this.monitor);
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
    ({ stream: this.mic, parts: this.mixParts } = next);
    // a kept amp's new feed (amp()), plugged in only once the old one is out: both at once drive it 6 dB hot
    this.mixParts.forEach((p) => p.attach?.());
    this.applyMicOn();
    this.applyMonitor();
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
  applyMicOn() { this.mic?.getAudioTracks().forEach((t) => { t.enabled = this.micOn; }); this.jamTap(); }, // runs after every mix build too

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
    if (this.jamOn()) this.jamChannel(peer);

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
    this.jamClose(this.peers.get(id));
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
    if (input.app || input.type === 'guitar') return { ns: 'off', gate: false };
    const ns = (this.stereo ? input.nsMusic : input.ns) ?? (this.stereo ? 'off' : 'standard');
    if (this.noiseError) return { ns: ns === 'strong' ? 'standard' : ns, gate: false };
    return { ns, gate: !!input.gate };
  },
  processed(input) { const { ns, gate } = this.noise(input); return ns === 'strong' || gate; },

  // Loads the worklets and the wasm once. Never throws or hangs (joining voice waits for it): a failure (old browser,
  // no wasm SIMD, CSP, a stuck download) sets noiseError.
  loadNoise() {
    const late = (fail) => setTimeout(() => fail(new Error('loading took over 5 s')), 5000);
    return (this.noiseLoad ??= Promise.race([new Promise((_, fail) => late(fail)), (async () => {
      const actx = this.audio();
      if (actx.sampleRate !== 48000) throw new Error(`audio runs at ${actx.sampleRate} Hz; RNNoise needs 48 kHz`);
      const wasm = await (await fetch('vendor/noise/rnnoise_simd.wasm')).arrayBuffer();
      await WebAssembly.compile(wasm); // fail here: in the worklet a bad wasm only means silence on air
      await Promise.all([actx.audioWorklet.addModule('vendor/noise/rnnoise.js'), actx.audioWorklet.addModule('noise-gate.js')]);
      this.rnnoiseWasm = wasm;
    })()]).catch((e) => { this.noiseError = e.message; console.warn('noise suppression unavailable', e); }));
  },

  // src -> [RNNoise] -> [gate], returns the last node. The part keeps the nodes: stopParts ends them, the mixer's gate
  // slider sets the threshold and its level reads `level` (what the gate hears).
  denoise(src, input, part) {
    const { ns, gate } = this.noise(input);
    part.source = src;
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

// ---------- jam audio (desktop, music mode, experimental)
// WebRTC audio can't go under ~40 ms one-way (NetEq's jitter buffer, history.md 2026-12-13). Jam audio sends the mix
// as raw 16-bit stereo PCM, a packet per `jamFrames` frames (128 = 2.7 ms, ~1.6 Mbps), over an unordered data
// channel that never retransmits (like UDP) on each call, and plays it with our own small jitter buffer
// (jam-audio.js). Only between two people who both turned it on (each only sends to a friend it hears jam audio
// from, plus a probe a second). Their WebRTC audio keeps flowing as the fallback; app.js mutes it while jam audio
// arrives (applyVolume via jamGain). Playback has its own AudioContext (on the chosen output, setOutput).
Object.assign(rtc, {
  jam: false,
  jamFrames: 128,
  onJam: () => {}, // (peerId) jam audio from them started or stopped
  jamOn() { return this.jam && this.stereo && !!this.mic; },

  async setJam(on) {
    this.jam = on;
    if (on && !this.jamSend) {
      const actx = this.audio();
      this.jamCtx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
      this.setOutput(this.outputId);
      await Promise.all([actx.audioWorklet.addModule('jam-audio.js'), this.jamCtx.audioWorklet.addModule('jam-audio.js')]);
      this.jamIn = new GainNode(actx);
      this.jamSend = new AudioWorkletNode(actx, 'jam-send', { numberOfOutputs: 0, channelCount: 2, channelCountMode: 'explicit', processorOptions: { frames: this.jamFrames } });
      this.jamIn.connect(this.jamSend);
      this.jamSend.port.onmessage = ({ data }) => this.jamOut(data);
      setInterval(() => this.peers.forEach((p) => p.jamLive && performance.now() - p.jamHeard > 300 && this.jamLost(p)), 250);
    }
    this.jamTap();
    this.jamCtx?.resume();
  },

  // After each mix (re)build: the mix's faders feed the jam sender too (the one tap into the mixer)
  jamTap() {
    if (!this.jamSend) return;
    this.mixParts.forEach((p) => p.gain.connect(this.jamIn));
    this.jamIn.gain.value = this.micOn ? 1 : 0; // a lone input goes quiet with its track; a mix's faders don't
    this.jamSend.port.postMessage(this.jamOn());
    if (this.jamOn()) this.peers.forEach((p) => this.jamChannel(p));
    else this.peers.forEach((p) => p.jamLive && this.jamLost(p));
  },

  // negotiated: both ends make the same channel, no in-band handshake. Adding it renegotiates once (the data section).
  jamChannel(peer) {
    peer.jamDc ??= Object.assign(peer.pc.createDataChannel('jam', { negotiated: true, id: 7, ordered: false, maxRetransmits: 0 }),
      { binaryType: 'arraybuffer', onmessage: ({ data }) => this.jamHear(peer, data) });
  },

  jamOut(packet) {
    const now = performance.now(), probe = new Uint32Array(packet, 0, 1)[0] % 375 === 0;
    for (const p of this.peers.values()) {
      // a backlog means the path can't carry it: drop, as a network would, rather than queue delay
      if (p.jamDc?.readyState === 'open' && (now - p.jamHeard < 1000 || probe) && p.jamDc.bufferedAmount < 16384) p.jamDc.send(packet);
    }
  },

  jamHear(peer, packet) {
    if (!this.jamOn() || this.peers.get(peer.id) !== peer) return;
    peer.jamHeard = performance.now();
    if (!peer.jamPlay) {
      peer.jamPlay = new AudioWorkletNode(this.jamCtx, 'jam-play', { numberOfInputs: 0, outputChannelCount: [2] });
      peer.jamPlay.port.onmessage = ({ data }) => { peer.jamStats = data; };
      peer.jamPlay.connect(peer.jamVol = new GainNode(this.jamCtx)).connect(this.jamCtx.destination);
    }
    peer.jamPlay.port.postMessage(packet, [packet]);
    if (!peer.jamLive) { peer.jamLive = true; this.onJam(peer.id); }
  },

  jamLost(peer) { peer.jamLive = false; this.onJam(peer.id); },

  // app.js: what you hear of them. True while their jam audio plays (so their WebRTC audio should be muted).
  jamGain(peerId, volume) {
    const p = this.peers.get(peerId);
    if (p?.jamVol) p.jamVol.gain.value = volume;
    return !!p?.jamLive;
  },

  jamClose(peer) {
    peer?.jamPlay?.port.postMessage('stop');
    peer?.jamVol?.disconnect();
  },
});

// ---------- guitar input
// A strip of type 'guitar' (desktop app): its interface channel (channel 0 = In 1, 1 = In 2, null = both summed), a
// Neural Amp Modeler amp (NamNode; vendor/nam/ is neural-amp-modeler-wasm's dist, host.test.js checks the copy), then a
// cab IR (IrNode). Always through Web Audio, even alone: one more 128-frame hop (~3 ms). input.tone is
// { model: .nam text | null, ir: WAV bytes | null, meta }, null for none (dry), undefined until loadTone (app.js,
// IndexedDB) has read it. If the engine or the tone can't load, the strip sends the dry guitar and shows why; joining
// voice never waits more than 5 s on it.
Object.assign(rtc, {
  namModule: './vendor/nam/index.js',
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
      const lib = await import(this.namModule);
      return { ...lib, engine: await lib.NamEngine.attach(this.audio(), { assetBaseUrl: 'vendor/nam/' }) }; // our 48 kHz: A2 models need it
    })()).catch((e) => { this.namError = e.message; this.namLoad = null; console.warn('amp engine unavailable', e); return null; })); // the next rebuild tries again (a slow first load: cold disk, antivirus)
  },

  async amp(src, input, part) {
    if (input.channel === 0 || input.channel === 1) {
      const pick = new GainNode(this.actx, { channelCount: 1, channelCountMode: 'explicit' });
      src.connect(new ChannelSplitterNode(this.actx, { numberOfOutputs: 2 })).connect(pick, input.channel);
      src = pick; // a mono device has no In 2: that strip is silent
    }
    part.source = src; // the amp's feed: stopParts unplugs it, since the next mix may keep the amp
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
        if (amp === kept) part.attach = () => part.source.connect(amp);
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
});
