// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
/* global mungeOpus */

const rtc = {
  myId: null,
  // Tailscale/LAN connect directly; STUN finds a direct path across the internet. The room server replaces this with
  // Cloudflare STUN + TURN when it has TURN set up, for networks that block direct paths.
  iceServers: [
    { urls: 'stun:stun.l.google.com:19302' },
    { urls: 'stun:stun1.l.google.com:19302' },
    { urls: 'stun:stun2.l.google.com:19302' },
    { urls: 'stun:stun.cloudflare.com:3478' },
  ],
  sendSignal: () => {},        // (to, data) set by app.js
  onRemoteStream: () => {},    // (peerId, stream) called once per track; stream may gain tracks
  onRemoteStreamEnded: () => {}, // (peerId, stream)
  onPeerClosed: () => {},      // (peerId)
  onShareEnded: () => {},      // ()
  // File sharing callbacks (set by app.js)
  onFileAnnounce: null,        // (peerId, fileId, { name, size, pieceCount, pieceHashes, rootHash })
  onFilePiece: null,           // (peerId, fileId, pieceIndex, data)
  onFileHave: null,            // (peerId, fileId, pieceIndex)
  onFileRequest: null,         // (peerId, fileId, pieceIndex)
  onFileBitfield: null,        // (peerId, fileId, bitfield)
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
    if (this.inputs.length === 1 && !this.inputs[0].app) {
      // sent direct; the Web Audio tap is only for listening to yourself
      const stream = await this.openInput(this.inputs[0]);
      const gain = new GainNode(this.audio());
      this.actx.createMediaStreamSource(stream).connect(gain);
      return { stream, parts: [{ gain, pre: gain }] };
    }
    await this.audio().resume();
    const dest = this.actx.createMediaStreamDestination();
    dest.channelCount = 2; // mono inputs land in the center, stereo inputs stay stereo
    const hasApp = this.inputs.some((i) => i.app);
    const parts = [];
    try {
      for (const input of this.inputs) {
        const gain = new GainNode(this.actx, { gain: input.muted ? 0 : input.gain });
        const meter = new AnalyserNode(this.actx, { fftSize: 512 }); // post-fader, for the mixer's meter
        // an app that's closed (or Windows 10) becomes a silent strip showing why, instead of blocking voice
        const part = input.app ? await this.openApp(input.app).catch((e) => ({ error: e.message }))
          : { stream: await this.openInput(input) };
        let src = part.node ?? (part.stream && this.actx.createMediaStreamSource(part.stream));
        if (hasApp && part.stream) src = src.connect(new DelayNode(this.actx, { maxDelayTime: 0.2, delayTime: this.liveDelay(part.stream) }));
        src?.connect(gain);
        gain.connect(dest);
        gain.connect(meter);
        parts.push({ ...part, pre: src, gain, meter });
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
    for (const { stream, stop, pre, gain } of parts) { stream?.getTracks().forEach((t) => t.stop()); stop?.(); pre?.disconnect(); gain.disconnect(); }
  },

  async startMic() {
    ({ stream: this.mic, parts: this.mixParts } = await this.getMic());
    this.applyMicOn();
    this.applyMonitor();
    return this.mic;
  },

  setListen(i, on) { this.inputs[i].listen = on; this.applyMonitor(); },
  setSolo(i, on) { this.inputs[i].solo = on; this.applyMonitor(); },
  // What you hear yourself on this computer's default output; never sent. Listen = the strip after its fader and
  // mute. While any strip is soloed you hear only soloed strips, before fader and mute (console PFL), so you can
  // check an input before bringing it up. Friends' mix is untouched.
  applyMonitor() {
    this.monitor ??= new GainNode(this.audio());
    this.monitor.connect(this.actx.destination);
    const soloing = this.inputs.some((x) => x.solo);
    this.mixParts.forEach(({ pre, gain }, i) => {
      for (const node of [pre, gain]) try { node?.disconnect(this.monitor); } catch {} // wasn't connected
      const tap = soloing ? (this.inputs[i].solo ? pre : null) : (this.inputs[i].listen ? gain : null);
      tap?.connect(this.monitor);
    });
  },

  async setStereo(on) { this.stereo = on; return this.restartMic(); },

  setGain(i, value) { this.inputs[i].gain = value; this.applyGain(i); },
  setInputMuted(i, muted) { this.inputs[i].muted = muted; this.applyGain(i); },
  applyGain(i) {
    const part = this.mixParts[i];
    const target = this.inputs[i].muted ? 0 : this.inputs[i].gain;
    part?.gain.gain.setTargetAtTime(target, this.actx.currentTime, 0.01); // 10 ms glide, no zipper clicks
  },

  // One rebuild at a time: an older rebuild finishing last would put a stale mix on air.
  restartMic() {
    const run = () => this.rebuildMic();
    return (this.rebuilding = (this.rebuilding ?? Promise.resolve()).then(run, run));
  },

  async rebuildMic() {
    if (!this.mic) return null;
    const next = await this.getMic();
    const track = next.stream.getAudioTracks()[0];
    for (const peer of this.peers.values()) await peer.micSender?.replaceTrack(track);
    this.stopMic();
    ({ stream: this.mic, parts: this.mixParts } = next);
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
    const pc = new RTCPeerConnection({ iceServers: this.iceServers, iceCandidatePoolSize: 10 });
    // "Perfect negotiation": both sides may offer; the polite one yields on collision.
    const peer = { id, pc, polite: this.myId > id, makingOffer: false, ignoreOffer: false, micSender: null, shareSenders: [] };
    this.peers.set(id, peer);

    const micTrack = this.mic.getAudioTracks()[0];
    peer.micSender = pc.addTrack(micTrack, this.mic);
    if (this.share) this.addShare(peer);

    // Minimize receive jitter buffer for low-latency music (default ~100-300 ms)
    pc.getReceivers().forEach(r => { if (r.track?.kind === 'audio') r.jitterBufferTarget = 0.015; });
    // Disable NACK on audio senders: lost packets = tiny glitch, not retransmit delay
    pc.getSenders().forEach(s => {
      if (s.track?.kind === 'audio') {
        const params = s.getParameters();
        params.rtcp = { ...params.rtcp, nack: false };
        s.setParameters(params).catch(() => {});
      }
    });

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
    pc.ontrack = ({ streams: [stream], receiver }) => {
      if (!stream) return;
      // Minimize jitter buffer on any new audio track (e.g. shared app audio added later)
      if (receiver?.track?.kind === 'audio') receiver.jitterBufferTarget = 0.015;
      this.onRemoteStream(id, stream);
      stream.onremovetrack = () => { if (!stream.getTracks().length) this.onRemoteStreamEnded(id, stream); };
    };

    // File sharing data channel (unordered, unreliable = lower latency, we handle reliability at app layer)
    const fileDC = pc.createDataChannel('file', { negotiated: true, id: 2, ordered: false, maxRetransmits: 0 });
    this.setupFileDC(fileDC, id);
    pc.ondatachannel = ({ channel }) => {
      if (channel.label === 'file') this.setupFileDC(channel, id);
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

  // ----- File sharing (WebRTC data channels, torrent-lite protocol) -----
  // Piece size: 256 KB. Protocol: { type: 'bitfield'|'have'|'request'|'piece'|'announce', ... }
  // Channels: one per peer (negotiated id=2), unordered/unreliable for speed; we ACK at app layer.

  fileState: new Map(), // peerId -> { dc, buffer, bitfield: Uint8Array, files: Map<fileId, { name, size, pieces, hash, seeders }> }

  setupFileDC(dc, peerId) {
    dc.binaryType = 'arraybuffer';
    dc.onopen = () => this.sendBitfield(peerId);
    dc.onmessage = (e) => this.handleFileMessage(peerId, e.data);
    dc.onerror = (e) => console.warn('file DC error', peerId, e);
    dc.onclose = () => this.fileState.delete(peerId);
    const peer = this.peers.get(peerId);
    if (peer) peer.fileDC = dc;
    this.fileState.set(peerId, { dc, bitfield: new Uint8Array(0), files: new Map() });
  },

  // Announce a file we're seeding to all peers
  announceFile(fileId, { name, size, pieceCount, pieceHashes, rootHash, channel = 'general' }) {
    const msg = { type: 'announce', fileId, name, size, pieceCount, pieceHashes, rootHash, channel };
    for (const [peerId, peer] of this.peers) {
      if (peer.fileDC?.readyState === 'open') peer.fileDC.send(JSON.stringify(msg));
    }
    // Track locally
    for (const state of this.fileState.values()) {
      state.files.set(fileId, { name, size, pieceCount, pieceHashes, rootHash, channel, seeders: new Set([this.myId]), have: new Uint8Array(pieceCount).fill(1) });
    }
  },

  // Request a piece from a specific peer
  requestPiece(peerId, fileId, pieceIndex) {
    const state = this.fileState.get(peerId);
    if (!state?.dc || state.dc.readyState !== 'open') return false;
    const file = state.files.get(fileId);
    if (!file || file.have[pieceIndex]) return false; // already have
    state.dc.send(JSON.stringify({ type: 'request', fileId, pieceIndex }));
    return true;
  },

  // Send a piece to a peer
  sendPiece(peerId, fileId, pieceIndex, data) {
    const peer = this.peers.get(peerId);
    if (!peer?.fileDC || peer.fileDC.readyState !== 'open') return;
    // Send as binary: 4 bytes fileId len + fileId + 4 bytes pieceIndex + data
    const fileIdBytes = new TextEncoder().encode(fileId);
    const buf = new ArrayBuffer(4 + fileIdBytes.length + 4 + data.byteLength);
    const view = new DataView(buf);
    view.setUint32(0, fileIdBytes.length, true);
    new Uint8Array(buf, 4, fileIdBytes.length).set(fileIdBytes);
    view.setUint32(4 + fileIdBytes.length, pieceIndex, true);
    new Uint8Array(buf, 4 + fileIdBytes.length + 4, data.byteLength).set(new Uint8Array(data));
    peer.fileDC.send(buf);
  },

  handleFileMessage(peerId, data) {
    const state = this.fileState.get(peerId);
    if (!state) return;

    if (typeof data === 'string') {
      // JSON control messages
      let msg;
      try { msg = JSON.parse(data); } catch { return; }
      switch (msg.type) {
        case 'bitfield':
          state.bitfield = new Uint8Array(msg.bitfield);
          this.onFileBitfield?.(peerId, msg.fileId, state.bitfield);
          break;
        case 'have':
          if (state.files.has(msg.fileId)) state.files.get(msg.fileId).have[msg.pieceIndex] = 1;
          this.onFileHave?.(peerId, msg.fileId, msg.pieceIndex);
          break;
        case 'request':
          this.onFileRequest?.(peerId, msg.fileId, msg.pieceIndex);
          break;
        case 'announce':
          state.files.set(msg.fileId, {
            name: msg.name, size: msg.size, pieceCount: msg.pieceCount,
            pieceHashes: msg.pieceHashes, rootHash: msg.rootHash,
            seeders: new Set([peerId]), have: new Uint8Array(msg.pieceCount).fill(0)
          });
          this.onFileAnnounce?.(peerId, msg.fileId, msg);
          break;
      }
      return;
    }

    // Binary piece data: fileIdLen(4) + fileId + pieceIndex(4) + pieceData
    const view = new DataView(data);
    const fileIdLen = view.getUint32(0, true);
    const fileId = new TextDecoder().decode(new Uint8Array(data, 4, fileIdLen));
    const pieceIndex = view.getUint32(4 + fileIdLen, true);
    const pieceData = data.slice(4 + fileIdLen + 4);
    this.onFilePiece?.(peerId, fileId, pieceIndex, pieceData);
  },

  sendBitfield(peerId) {
    // Called when DC opens - we have no files yet, so empty bitfield
    const state = this.fileState.get(peerId);
    if (state?.dc?.readyState === 'open') {
      state.dc.send(JSON.stringify({ type: 'bitfield', fileId: '', bitfield: [] }));
    }
  },

  // Called by downloader when a piece is verified
  markPieceHave(peerId, fileId, pieceIndex) {
    const state = this.fileState.get(peerId);
    if (state?.files.has(fileId)) state.files.get(fileId).have[pieceIndex] = 1;
    const peer = this.peers.get(peerId);
    if (peer?.fileDC?.readyState === 'open') {
      peer.fileDC.send(JSON.stringify({ type: 'have', fileId, pieceIndex }));
    }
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
  // sound: system audio. Windows: everything except Ping Floyd, so friends don't hear themselves. Elsewhere (no
  // app capture) the browser's loopback, which on mac may include friends' voices.
  async startShare(source, { height, fps, motion, sound = true }) {
    await window.pingFloyd.pickSource(source);
    const own = sound ? await this.openApp(null).catch(() => null) : null;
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
      peer.shareSenders.forEach((s) => peer.pc.removeTrack(s));
      peer.shareSenders = [];
    }
    this.share.stream.getTracks().forEach((t) => t.stop());
    this.share.stopSound?.();
    this.share = null;
    this.onShareEnded();
  },

  leave() {
    this.stopShare();
    [...this.peers.keys()].forEach((id) => this.closePeer(id));
    this.stopMic();
  },
};
