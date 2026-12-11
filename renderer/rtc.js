// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
/* global mungeOpus */

const ICE = [{ urls: 'stun:stun.l.google.com:19302' }]; // Tailscale IPs connect directly; STUN is a fallback

const rtc = {
  myId: null,
  sendSignal: () => {},        // (to, data) set by app.js
  onRemoteStream: () => {},    // (peerId, stream) called once per track; stream may gain tracks
  onRemoteStreamEnded: () => {}, // (peerId, stream)
  onPeerClosed: () => {},      // (peerId)
  onShareEnded: () => {},      // ()
  peers: new Map(),
  mic: null,
  stereo: false,
  inputs: [{ id: '', gain: 1, muted: false }], // devices summed into what we send; id '' = system default
  mixParts: [], // [{ stream, gain, meter }] while mixing 2+ inputs
  actx: null,
  micOn: true,
  share: null, // { stream, fps, bitrate }

  micConstraints(deviceId) {
    // Stereo/music mode turns off all voice processing (it would collapse audio to mono and eat music).
    const processing = !this.stereo;
    return {
      audio: {
        deviceId: deviceId ? { exact: deviceId } : undefined,
        channelCount: this.stereo ? 2 : 1,
        sampleRate: 48000,
        echoCancellation: processing,
        noiseSuppression: processing,
        autoGainControl: processing,
      },
    };
  },

  async openInput(input) {
    try {
      return await navigator.mediaDevices.getUserMedia(this.micConstraints(input.id));
    } catch (e) {
      if (e.name !== 'OverconstrainedError' || !input.id) throw e;
      input.id = ''; // saved device is unplugged: use the system default
      return navigator.mediaDevices.getUserMedia(this.micConstraints(''));
    }
  },

  // One input: send the device as-is (no added delay). Two or more: sum them in Web Audio into one stereo track.
  // the one Web Audio engine for the whole app: mixer, meters and speaking lights
  audio() {
    return (this.actx ??= new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 }));
  },

  async getMic() {
    if (this.inputs.length === 1) return { stream: await this.openInput(this.inputs[0]), parts: [] };
    await this.audio().resume();
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2; // mono inputs land in the center, stereo inputs stay stereo
    const parts = [];
    try {
      for (const input of this.inputs) {
        const stream = await this.openInput(input);
        const gain = new GainNode(this.actx, { gain: input.muted ? 0 : input.gain });
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        this.actx.createMediaStreamSource(stream).connect(gain);
        gain.connect(dest);
        gain.connect(meter);
        parts.push({ stream, gain, meter });
      }
    } catch (e) {
      this.stopParts(parts);
      throw e;
    }
    return { stream: dest.stream, parts };
  },

  stopParts(parts) {
    for (const { stream, gain } of parts) { stream.getTracks().forEach((t) => t.stop()); gain.disconnect(); }
  },

  async startMic() {
    ({ stream: this.mic, parts: this.mixParts } = await this.getMic());
    this.applyMicOn();
    return this.mic;
  },

  async setStereo(on) { this.stereo = on; return this.restartMic(); },

  setGain(i, value) { this.inputs[i].gain = value; this.applyGain(i); },
  setInputMuted(i, muted) { this.inputs[i].muted = muted; this.applyGain(i); },
  applyGain(i) {
    const part = this.mixParts[i];
    const target = this.inputs[i].muted ? 0 : this.inputs[i].gain;
    part?.gain.gain.setTargetAtTime(target, this.actx.currentTime, 0.01); // 10 ms glide, no zipper clicks
  },

  async restartMic() {
    if (!this.mic) return null;
    const next = await this.getMic();
    const track = next.stream.getAudioTracks()[0];
    for (const peer of this.peers.values()) await peer.micSender?.replaceTrack(track);
    this.stopMic();
    ({ stream: this.mic, parts: this.mixParts } = next);
    this.applyMicOn();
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
    const pc = new RTCPeerConnection({ iceServers: ICE });
    // "Perfect negotiation": both sides may offer; the polite one yields on collision.
    const peer = { id, pc, polite: this.myId > id, makingOffer: false, ignoreOffer: false, micSender: null, shareSenders: [] };
    this.peers.set(id, peer);

    const micTrack = this.mic.getAudioTracks()[0];
    peer.micSender = pc.addTrack(micTrack, this.mic);
    if (this.share) this.addShare(peer);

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

  async handleSignal(from, { description, candidate, reset }) {
    if (reset) return this.closePeer(from);
    let peer = this.peers.get(from);
    if (!peer) {
      if (!this.mic || !description) return; // not in voice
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
      else if (this.share) {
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
  // sound: system audio. On Windows it is the whole speaker mix, friends' voices included (they hear an echo).
  async startShare(source, { height, fps, motion, sound = true }) {
    await window.pingFloyd.pickSource(source);
    const stream = await navigator.mediaDevices.getDisplayMedia({ video: true, audio: sound });
    const [video] = stream.getVideoTracks();
    const size = height ? { width: { max: Math.round((height * 16) / 9) }, height: { max: height } } : {};
    await video.applyConstraints({ ...size, frameRate: { ideal: fps, max: fps } }).catch((e) => console.warn('constraints', e));
    video.contentHint = motion ? 'motion' : 'detail';
    const { width = 1920, height: h = 1080 } = video.getSettings();
    // ~0.06 bits per pixel per frame: 720p30 ≈ 1.7 Mbps, 1080p60 ≈ 7.5 Mbps, 1440p60 ≈ 13 Mbps
    const bitrate = Math.min(15e6, Math.max(1e6, Math.round(width * h * fps * 0.06)));
    this.share = { stream, fps, bitrate };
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
      peer.shareSenders.forEach((s) => peer.pc.removeTrack(s));
      peer.shareSenders = [];
    }
    this.share.stream.getTracks().forEach((t) => t.stop());
    this.share = null;
    this.onShareEnded();
  },

  leave() {
    this.stopShare();
    [...this.peers.keys()].forEach((id) => this.closePeer(id));
    this.stopMic();
  },
};
