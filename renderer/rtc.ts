// Peer-to-peer voice + screen share. One RTCPeerConnection per other voice member (a mesh).
// shortcut: mesh upload scales per viewer, switch to a LiveKit SFU past ~4 viewers.
// `rtc`, the call engine, is one object: this file's part (the peers, signaling, send rates, stats, share and camera)
// plus mix.ts's (the audio graph and the mic chain, noise suppression) and native-mix.ts's (pf-host's strips). Its
// methods call each other through `this` across the parts. Loaded after them (the chain: sdp, mix, native-mix, rtc).
import './native-mix.js';
import { mungeOpus, micRate, QUALITY, lossOf, statsOf, cut, backoff } from './sdp.js';
import { mixPart, noisePart, panOf, trimOf, workletUrl, eqNodes, panNodes, balance, eqApply } from './mix.js';
import { nativePart } from './native-mix.js';

// Stop a share's or camera's slots, not just their tracks: removeTrack leaves an inactive slot in every later offer, so
// each toggle grew the connection's description for good (11 slots after 10 shares vs 2; the room relay caps a message).
const stopSenders = (pc: RTCPeerConnection, senders: RTCRtpSender[]) => pc.getTransceivers().forEach((t) => senders.includes(t.sender) && t.stop());

type Quality = keyof typeof QUALITY;
// A friend in voice: our connection to them, what we send them, and the latency poll's numbers
type Peer = {
  id: number;
  pc: RTCPeerConnection;
  polite: boolean;
  makingOffer: boolean;
  ignoreOffer: boolean;
  micSender: RTCRtpSender | null;
  guitarSender: RTCRtpSender | null;
  shareSenders: RTCRtpSender[];
  cameraSenders: RTCRtpSender[];
  watchdog?: ReturnType<typeof setTimeout>;
  watching?: boolean; // they watch our share (undefined: not said yet)
  up?: { lost: number }[];
  inbound?: { lost: number; got: number }[];
  quality?: { loss: number; jitter: number; path?: string | null; half?: number; buffer?: number };
  back?: ReturnType<typeof backoff>;
  jb?: { delay: number; count: number };
};
// our share or camera: its stream and send caps
type Media = { stream: MediaStream; fps: number; bitrate: number; stopSound?: () => void };
type CameraOpts = { deviceId?: string; facing?: string; height?: number };
// a friend's signal, through the room (connect.ts): checked here, it's theirs
type Signal = { description?: RTCSessionDescriptionInit; candidate?: RTCIceCandidateInit; reset?: boolean; label?: { stream?: unknown; kind?: unknown }; watch?: unknown };

const callPart = {
  myId: null as number | null, // ours in the room (connect.ts, on welcome)
  // Tailscale/LAN connect directly; STUN finds a direct path across the internet. The room server replaces this with
  // Cloudflare STUN + TURN when it has TURN set up, for networks that block direct paths.
  iceServers: [{ urls: 'stun:stun.l.google.com:19302' }, { urls: 'stun:stun.cloudflare.com:3478' }], // two providers, if one is down
  // the callbacks: connect.ts sets sendSignal, voice.ts and call-media.ts the others
  sendSignal: (_to: number, _data: object): unknown => undefined,
  onRemoteStream: (_peerId: number, _stream: MediaStream) => {}, // called once per track; stream may gain tracks
  onRemoteStreamEnded: (_peerId: number, _stream: MediaStream) => {},
  onPeerClosed: (_peerId: number) => {},
  onPeerState: (_peerId: number, _state: RTCPeerConnectionState) => {}, // the call tiles' Connecting…
  onShareEnded: () => {},
  onWatchers: () => {}, // a friend started or stopped watching our share (peer.watching)
  onCameraEnded: () => {},
  peers: new Map<number, Peer>(),
  quality: 'max' as Quality, // Audio quality: a key of QUALITY (sdp.js); voice.ts loads the device's saved choice
  maxAll: false, // Max everything: speech at the music rate too (micRate in sdp.js); saved per device
  share: null as Media | null,
  camera: null as Media | null,
  // streamId -> 'camera' | 'guitar', from the sender's { label } signal (sent before its tracks are offered, on the same
  // socket). Unlabelled video is a screen share, unlabelled audio a voice or share sound (also what older versions send).
  remoteKinds: new Map<string, 'camera' | 'guitar'>(),

  setQuality(q: Quality, maxAll?: boolean) {
    maxAll ??= this.maxAll;
    this.quality = localStorage.audioQuality = q;
    this.maxAll = maxAll;
    localStorage.audioMaxAll = maxAll ? 'on' : 'off';
    this.peers.forEach((p) => {
      p.up = [];
      this.tune(p);
    });
  },
  // Make our peer connections match the set of people in voice.
  syncPeers(voiceIds: number[]) {
    if (!this.mic || !this.holds.has('voice')) return;
    // Only the lower id starts a call; the other side waits for the offer (handleSignal creates its end).
    // Both starting at once makes the polite side roll back its offer, and on a fresh launch that rolled-back
    // end sometimes never gathers network candidates (measured), so the call hangs.
    for (const id of voiceIds) if (id > this.myId! && !this.peers.has(id)) this.createPeer(id);
    for (const id of [...this.peers.keys()]) if (!voiceIds.includes(id)) this.closePeer(id);
  },

  createPeer(id: number) {
    const pc = new RTCPeerConnection({ iceServers: this.iceServers });
    // "Perfect negotiation": both sides may offer; the polite one yields on collision.
    const peer: Peer = { id, pc, polite: this.myId! > id, makingOffer: false, ignoreOffer: false, micSender: null, guitarSender: null, shareSenders: [], cameraSenders: [] };
    this.peers.set(id, peer);

    const mic = this.mic!; // syncPeers and handleSignal start a call only with one
    peer.micSender = pc.addTrack(mic.getAudioTracks()[0], mic); // first: latency() takes the lowest mid as the voice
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
        window.pingFloyd?.benchLog?.('in-call'); // --bench-log (main.ts)
        this.tune(peer);
      }
      if (pc.connectionState === 'failed') pc.restartIce();
    };
    // Safety net: if a call hasn't connected in 10 s, the side that started it rebuilds both ends
    // (restartIce can't revive an end that never gathered candidates).
    if (!peer.polite) peer.watchdog = setTimeout(() => this.resetPeer(id), 10000);
    return peer;
  },

  addGuitar(peer: Peer) {
    const guitar = this.guitar!; // called only with one
    this.sendSignal(peer.id, { label: { stream: guitar.id, kind: 'guitar' } }); // before the offer that carries it
    peer.guitarSender = peer.pc.addTrack(guitar.getAudioTracks()[0], guitar);
  },

  resetPeer(id: number) {
    this.sendSignal(id, { reset: true }); // the other side drops its end and waits for our new offer
    this.closePeer(id);
    this.createPeer(id);
  },

  closePeer(id: number) {
    clearTimeout(this.peers.get(id)?.watchdog);
    this.peers.get(id)?.pc.close();
    this.peers.delete(id);
    this.onPeerClosed(id);
  },

  // Our own offer/answer gets mungeOpus too: Chrome's Opus decoder takes its channel count from the local description's
  // stereo=1, so without it every friend heard us in mono. False when a remote offer came in meanwhile (handleSignal answers it).
  async setLocal(pc: RTCPeerConnection) {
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

  async handleSignal(from: number, { description, candidate, reset, label, watch }: Signal) {
    if (reset) return this.closePeer(from);
    // a friend watching our share or not (call-media.ts's Watch): tune turns our share's senders on or off for them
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
    if (label) return typeof label.stream === 'string' && (label.kind === 'camera' || label.kind === 'guitar') && this.remoteKinds.set(label.stream, label.kind);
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
  tune(peer: Peer) {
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
  async latency(peer: Peer) {
    const { rtt, out, path, lost, mic } = statsOf(await peer.pc.getStats());
    // packets lost to this friend (struggling() in sdp.js): the last 5 polls; muted, nothing goes out (the last report's
    // loss is stale), so the poll is skipped, not cleared (push-to-talk mutes between presses)
    if (this.micOn) peer.up = [...(peer.up ?? []), { lost }].slice(-5);
    if (mic) {
      // their packets lost over the last ~4 s (3 polls) and their jitter: the connection bars (sdp.js qualityOf)
      peer.inbound = [...(peer.inbound ?? []), { lost: mic.packetsLost ?? 0, got: mic.packetsReceived ?? 0 }].slice(-3);
      peer.quality = { loss: lossOf(peer.inbound[0], peer.inbound.at(-1)!), jitter: (mic.jitter ?? 0) * 1000 };
    }
    this.backOff(peer, rtt, out);
    for (const r of peer.pc.getReceivers()) if (r.track.kind === 'audio') this.holdFor(r);
    if (rtt == null || !mic?.jitterBufferEmittedCount) return null;
    const prev = peer.jb ?? { delay: 0, count: 0 };
    peer.jb = { delay: mic.jitterBufferDelay ?? 0, count: mic.jitterBufferEmittedCount }; // both come together
    const n = peer.jb.count - prev.count;
    if (n <= 0) return null;
    const half = Math.round(rtt * 500),
      buffer = Math.round(((peer.jb.delay - prev.delay) / n) * 1000);
    Object.assign(peer.quality!, { path, half, buffer }); // set above: mic
    // the debug log (DevTools' Verbose level): what a slow or spiking call report needs
    console.debug('voice stats', peer.id, JSON.stringify({ pair: path, rtt: Math.round(rtt * 1000), buffer, lost: mic.packetsLost ?? 0, out, back: peer.back?.level }));
    return half + buffer + 10;
  },

  // Upload strain (#747, backoff in sdp.js): cut the instrument, share and camera to this friend; the voice keeps its rate
  backOff(peer: Peer, rtt: number | null, out: number | null) {
    const on = (s: RTCRtpSender | null) => !!s?.track?.enabled;
    const need = (lv: number) => (on(peer.micSender) ? micRate(this.quality, this.musicOnMic(), this.maxAll) : 0) + (on(peer.guitarSender) ? cut(QUALITY[this.quality].instrument, lv, 64000) : 0);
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
  holdFor(r: { jitterBufferTarget?: number | null; playoutDelayHint?: number }) {
    const ms = this.bufferMode() === 'low' ? 0 : 60;
    if ('jitterBufferTarget' in r) {
      if (r.jitterBufferTarget !== ms) r.jitterBufferTarget = ms;
    } else if ('playoutDelayHint' in r) r.playoutDelayHint = ms / 1000; // older Chromium's name, in s
  },

  // source: { id, name } from the picker. height: null for source resolution.
  // sound: system audio. Windows: everything except Ping Floyd, so friends don't hear themselves. Elsewhere (no
  // app capture) the browser's loopback, which on mac may include friends' voices.
  async startShare(source: unknown, { height, fps, motion, sound = true }: { height: number | null; fps: number; motion?: boolean; sound?: boolean }) {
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
      const dest = this.actx!.createMediaStreamDestination();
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

  addShare(peer: Peer) {
    const { stream } = this.share!; // called only with one
    peer.shareSenders = stream.getTracks().map((t) => peer.pc.addTrack(t, stream));
  },

  stopShare() {
    if (!this.share) return;
    for (const peer of this.peers.values()) {
      stopSenders(peer.pc, peer.shareSenders);
      peer.shareSenders = [];
      delete peer.watching; // the next share's tile says again (call-media.ts addTile)
    }
    this.share.stream.getTracks().forEach((t) => t.stop());
    this.share.stopSound?.();
    this.share = null;
    this.onShareEnded();
  },

  // ---------- camera (webcam, or a phone's front/back camera) ----------
  // opts: { deviceId } (computers) or { facing: 'user' | 'environment' } (phones), and height (480/720/1080).
  cameraConstraints({ deviceId, facing, height = 720 }: CameraOpts = {}) {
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

  async openCamera(opts: CameraOpts = {}) {
    await window.pingFloyd?.cameraAccess(); // macOS asks once (Info.plist NSCameraUsageDescription); a no-op elsewhere
    try {
      return await navigator.mediaDevices.getUserMedia(this.cameraConstraints(opts));
    } catch (e) {
      if ((e as DOMException).name !== 'OverconstrainedError' || !opts.deviceId) throw e;
      return navigator.mediaDevices.getUserMedia(this.cameraConstraints({ ...opts, deviceId: '' })); // saved camera unplugged
    }
  },

  // Bitrate/fps for the track we send, and its end (unplugged, or the OS took it) stops the camera.
  cameraTrack(video: MediaStreamTrack) {
    video.contentHint = 'motion';
    video.onended = () => this.stopCamera();
    const { width = 1280, height = 720, frameRate = 30 } = video.getSettings();
    const fps = Math.min(30, Math.round(frameRate) || 30);
    // ~0.05 bits per pixel per frame: 480p ≈ 0.6 Mbps, 720p ≈ 1.4 Mbps, 1080p ≈ 3 Mbps (it's sent once per viewer)
    return { fps, bitrate: Math.min(3e6, Math.max(300e3, Math.round(width * height * fps * 0.05))) };
  },

  // stream: from openCamera (the dialog's preview, so the camera isn't opened twice).
  startCamera(stream: MediaStream) {
    this.camera = { stream, ...this.cameraTrack(stream.getVideoTracks()[0]) };
    this.peers.forEach((p) => this.addCamera(p));
    return stream;
  },

  addCamera(peer: Peer) {
    const { stream } = this.camera!; // called only with one
    this.sendSignal(peer.id, { label: { stream: stream.id, kind: 'camera' } }); // before the offer that carries it
    peer.cameraSenders = stream.getTracks().map((t) => peer.pc.addTrack(t, stream));
  },

  // Another camera without renegotiating (replaceTrack). The stream object stays, so friends keep the same tile.
  // Phones open one camera at a time, so the old one is released first; if the new one fails, `back` is reopened.
  async switchCamera(opts: CameraOpts, back?: CameraOpts) {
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
} satisfies ThisType<Rtc>;

// An interface, not an intersection: each part's ThisType<Rtc> would otherwise need its own type while it is inferred
type CallPart = typeof callPart;
type MixPart = typeof mixPart;
type NoisePart = typeof noisePart;
type NativePart = typeof nativePart;
interface Rtc extends CallPart, MixPart, NoisePart, NativePart {}
const rtc: Rtc = Object.assign(callPart, mixPart, noisePart, nativePart);

export type { Rtc };
// mix.ts's helpers too, for the files that import them from here
export { rtc, stopSenders, panOf, trimOf, workletUrl, eqNodes, panNodes, balance, eqApply };
