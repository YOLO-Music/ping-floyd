# Locked stream: voice + instrument that can't drift apart (spike, 2026-12-14)

Owner's rule (2026-12-14): "I don't want drifts. If anything causes a drift that's a problem."

Today voice (`rtc.mic`, mid 0) and the guitar (`rtc.guitar`, its own m-line) are two WebRTC audio tracks. Each has
its own NetEq jitter buffer at the listener, so they sit a few ms apart, a different amount each call, and wander when
the network does. This spike asks whether one multichannel Opus stream ("multiopus") fixes that, and what else would.

Everything here was measured on Windows 11, Electron 45.7.0 (Chrome/156.0.8078.129), two muted app copies with fake
devices on one PC, own ports (`PF_PORT_OFFSET=640`), never the browser. Tool: `scripts/locked-spike.js` on the
`locked-stream-spike` branch (cases and switches in its header), with `renderer/locked-detect.js` (an AudioWorklet
onset detector) and `renderer/locked-split.js` (the receive split in a Worker). The page's own RTCPeerConnections are made
over CDP, with no host. A sends a looped buffer with a 20 ms burst on every channel at the same sample, a different
pitch per channel (1, 2, 3, 4 … kHz). B finds every channel's onset in one AudioContext. The offset is B's channel 3
minus channel 1, per burst (every 0.5 s). One-way delay is measured the same way on both ends (`npm run latency`'s method).

## Short answers

| # | Question | Answer |
|---|---|---|
| 1 | multiopus send + receive between two app copies (SDP munging)? | **Yes.** 4 (2 pairs), 6 (3 pairs) and 8 (4 pairs) channels all negotiate (`audio/multiopus/N` in both ends' stats), arrive as N channels, every channel keeps its own content (pitches 1…8 kHz back in order), and every pair is locked to the sample. Needs munging of **both ends' own (local) descriptions**: Chrome doesn't list multiopus in `getCapabilities`, so `createOffer`/`createAnswer` never include it. |
| 2 | How to feed it? Do 4 discrete channels survive? | **Yes, from Web Audio.** `new MediaStreamAudioDestinationNode(ctx, {channelCount: 4, channelCountMode: 'explicit', channelInterpretation: 'discrete'})` makes a real 4-channel track (`MediaStreamTrackProcessor` sees 4-channel f32-planar AudioData; `getSettings().channelCount` says 2 until audio flows, then 4). getUserMedia wasn't tried (a mic or interface isn't the source; the mix is). |
| 3 | Receiver: `MediaStreamSource` → `ChannelSplitter`? | **No.** `MediaStreamAudioSourceNode` always gives 2 channels, a speaker downmix (L = ch1 + ch3, R = ch2 + ch4), for local and remote tracks alike. `<audio>` also downmixes. What works: `MediaStreamTrackProcessor` (4-channel AudioData) → cut into stereo pairs → `MediaStreamTrackGenerator`s, **in a Worker**. iPhone/Safari: no audio `MediaStreamTrackProcessor` and multiopus untested, so receivers like that need a fallback. |
| 4 | Sync proof | **multiopus: locked.** −1 sample (the detector's pitch bias), the same on every burst, on a clean network and with 3% loss + 30 ms jitter. **Two tracks: they drift.** On a clean network each call has its own fixed offset (+0.8, +0.9, −5.6, −6.7 ms, and **17 ms with today's exact SDP**). With 3% loss and 30 ms jitter it wanders between **−29.5 and +27.6 ms** (60 different values in 120 bursts). Numbers below. |
| 5 | Bitrate, FEC, ptime, latency | **The whole multiopus stream is capped at ~510 kbps** (2 or 3 pairs alike: about 255 kbps a pair with 2, 170 with 3; `maxaveragebitrate`, `maxBitrate` up to 2.04 Mbps or none didn't change it). Today's two tracks allow 2 × 510. ptime 10 works (100 packets/s). `useinbandfec=1` is accepted; at these bitrates Opus runs CELT, where in-band FEC does nothing (the same is true today). Latency is in the same range as today's (details below). |
| 6 | Negotiation that keeps older apps working | **Yes, but not by switching codecs live.** `encodings[0].codec = multiopus` is refused ("unsupported codec", because getCapabilities lacks it). What works: put the 4-channel track on a **new m-line** whose codec list starts with multiopus (as `addGuitar` adds one today), munged on both ends, and null the voice sender. A later renegotiation with a video m-line went through: Chrome gave video no payload type that was already ours, so there was no BUNDLE collision. An older app that doesn't munge just answers opus: it still works but hears a downmix. Gate it on a capability signal. |

**Side finding (worth fixing first):** **today's listeners hear every friend in mono.** In a real music-mode call
between two app copies (`app-stereo` case: A's mic swapped for L = 1 kHz, R = 2 kHz), B got 1970 / 1970 Hz on both
channels: L and R summed. `mungeOpus` puts `stereo=1` only in the *remote* description, so the *sender* encodes stereo
(e2e's "stereo Opus at 510 kbps" checks the sender's codec line). But each receiver's decoder takes its channel count
from **its own** description, which never says `stereo=1`, so it decodes mono. Measured fixes: `stereo=1` in B's own
answer (`two-stereo`: 1000/2000/3000/4000 Hz back), or the field trial
`--force-fieldtrials=WebRTC-Audio-OpusDecodeStereoByDefault/Enabled/` (985 / 1970 Hz; desktop only).

## Measurements

### Sync (B's channel 3 vs channel 1, per burst)

AudioWorklet detector (`WORKLET=1`), 20 s calls unless said:

| Case | Offset | One-way ch 1 | Jitter buffer (mid 0 / mid 1) |
|---|---|---|---|
| multi4, clean (3 calls) | −1 sample every burst (all 3) | 53.7 / 45.0 / 52.2 ms | 37.5 / 32.5 / 35 ms |
| two-stereo, clean (3 calls) | +0.8 / −6.7 / +0.9 ms, fixed within each call | 41.7 / 38.2 / 52.5 ms | 27.5+27.5 / 30+30 / 35+35 ms |
| two (today's SDP: mono decode), clean | **+17.0 ms** fixed | 52.8 ms | 32.5 / **52.5** ms |
| two-stereo, clean, ScriptProcessor detector (earlier runs) | +2.0, +4.0, −2.4, +8.5 ms per call; ±128-sample steps are that detector's noise | 28.5–57 ms | 20–35 ms |
| multi4, 3% loss + 30 ms jitter, 60 s | −1 sample (5 bursts −6…−14 samples, onsets in concealed frames: ≤ 0.3 ms) | 58 ms (27.9–77) | 39.3 ms, 1.2% concealed |
| two-stereo, 3% loss + 30 ms jitter, 60 s | **−29.5 … +27.6 ms**, 60 distinct values in 120 bursts | 65.3 ms (55.3–89) | 35.3 / 33.7 ms, 1.1–1.2% concealed |
| two-stereo, 10% loss, 15 s | −14.3 … +16.6 ms | 26 ms | 14.8 / 14.9 ms |
| multi6 / multi8, clean, 15 s | every pair −1 sample; all 6 / 8 pitches right | 42.6 / 45.2 ms | 30 / 37.5 ms |

The loss/jitter model is one queue shared by both tracks (`LOSS`/`JITTER` act on encoded frames, like `npm run latency`):
the tracks see the same path, as they do over the internet (BUNDLE). Two NetEqs still adapt on their own. This is the
evidence for the owner: **with two tracks the guitar sits a different few ms from the voice in every call (17 ms in one),
and on a real network it moves by up to ±30 ms from one beat to the next. In one multichannel stream it can't move.**

### The receive split (multiopus only)

- Measured in the same AudioContext as the downmixed `MediaStreamSource` of the same track: in a Worker, the split arrives
  0, 0, 2.7, 6 ms later (4 calls). On the page's main thread it was 0 ms until the page stalled. **With 5 × 200 ms
  page stalls on the main thread it fell behind and stayed behind: +49 ms median, up to +99 ms (one-way 83.5 ms,
  up to 133).** In a Worker under the same stalls: +0 ms, one-way 44.6 ms flat. So it must run in a Worker (the readable
  and writables transferred; Chromium then runs them off the main thread). The pairs stayed locked in both cases, since
  they are cut from the same AudioData.
- Not measured: the extra output buffer of a `MediaStreamTrackGenerator` track played by an `<audio>` (`--mute-audio`
  leaves nothing to measure). Needs the owner's loopback cable or ears. Two generator tracks in two `<audio>`s may each
  get their own output buffer, so for sync the Worker should **mix** the pairs (at the listener's volumes) into one
  generator, played by one `<audio>`.
- The original received track still needs an element playing it (muted) or NetEq is never pulled (Chromium's
  remote-audio rule; the iPhone path already lives with it).

### Bitrate (white noise on every channel, 15 s)

| Case | Payload |
|---|---|
| two-stereo, maxBitrate 510 k each | 510 + 510 = 1020 kbps |
| multi4, maxaveragebitrate 1020000 + maxBitrate 1020000 | 512 kbps (`targetBitrate` 510000) |
| multi4, no maxBitrate | 512 kbps |
| multi4 / multi6, maxBitrate 2040000 | 512 / 513 kbps |
| tones (normal content), multi4 | ~197 kbps |

Packets: 100–101/s in every case (ptime 10 holds).

### Fallback and negotiation (`old`, `switch`)

- `old`: A offers multiopus first, B never munges: B answers opus only, and the call works. A's 4-channel track goes
  out as opus stereo (downmixed), and B (today's SDP) decodes it in mono. Nothing breaks, but B can't control the
  guitar on its own. So gate it on a capability, as below.
- `switch`: the call starts voice only (mid 0, opus). "The guitar appears": A adds the 4-channel track (mid 1, multiopus
  first on that m-line only, payload type 96, munged on A's offer and B's answer) and `replaceTrack(null)` on the
  voice sender (mid 0's bytes stop). B gets `mid 1 audio/multiopus/4` with 4 channels, pitches right, offset −1 sample.
  Then A adds a video track and renegotiates (96 re-added on mid 1): OK, video's payload types were
  `127 97 102 … 124` (Chrome skipped 96), still connected and still multiopus.
- `encodings[0].codec` with multiopus: `InvalidModificationError: Attempted to use an unsupported codec for layer 0`.
- **Risk:** this all rests on munging the local description, which the WebRTC standard forbids and Chromium is phasing
  out (field trial `WebRTC-NoSdpMangleReject`: warnings first, then specific kinds of munging blocked). A future Electron
  could refuse it. The e2e would catch that, and the fallback (two tracks) would still connect.

## Two ways to lock them

### A. One multiopus stream per person (what this spike measured)

Sender: a 4-channel bus (`ChannelMergerNode`: `rtc.bus.out` → ch 1–2, `rtc.gbus.out` → ch 3–4, more buses → 6/8 later)
→ a 4-channel discrete `MediaStreamDestination`, on its own m-line with multiopus first, for peers that said they can
take it. Receiver (desktop only): muted `<audio>` on the track, `MediaStreamTrackProcessor` → Worker → one generator
with voice × their volume + guitar × their guitar volume → one `<audio>`. Plus raw voice for the speaking ring and the
clip ring. Web app, iPhone and older apps: two tracks as today, so they still drift.
Costs: local SDP munging (on its way out), two non-standard Chromium APIs (`MediaStreamTrackProcessor`/`Generator`
on window), a hop whose output latency isn't measured, all pairs sharing 510 kbps, and roughly 200 lines plus tests.

### B. Mix at the sender, per listener (recommended)

The guitar's own track exists so each listener can set the guitar apart from the voice. The sender can do that mix for
them instead: **one stereo track per friend** = voice bus × 1 + guitar bus × *that friend's* guitar volume (0 when
they muted it or turned friends' guitars off) → soft clip → that peer's own `MediaStreamDestination`. One track means
one encoder and one jitter buffer, so it is **sample-locked by construction, for every listener: desktop, web,
iPhone and older apps alike**. It needs no SDP munging, no Worker and no new APIs. The latency is today's voice path
exactly (bus → destination → Opus → NetEq: no extra hop). It sends **less** than today: one 510 kbps track per friend
instead of 510 + 128 (or 2 × 510), and one encoder per friend instead of two (every sender encodes on its own today).
More buses later are just more gains.
Costs: a listener's guitar-volume change reaches them after a network trip (a fader, not a beat: fine). A listener
can't pull a friend's guitar apart from their voice (Clip that records each person as one sum anyway; jam takes are
recorded at their source). The speaking ring would light up when they play (the sender can send its own voice level,
or the ring stays as is). An older listener gets the default mix (guitar at 100%) and its Guitar slider does nothing
until it updates.

**Recommendation: B.** It meets the owner's rule for everyone and can't break when Chromium tightens munging. It also
deletes more code than it adds: the guitar track, `guitarSender` and the receive-side guitar volume. Keep A as the
measured fallback if per-listener stems are ever needed (for example, recording a friend's guitar alone from the call).

## PR breakdown (B)

1. **Stereo really reaches listeners** (independent, do first). Each side's own description gets `stereo=1`:
   `setLocalDescription({type, sdp: mungeOpus((await pc.createOffer() / createAnswer()).sdp)})` in `createPeer`/
   `handleSignal` (the remote munge stays). This is fmtp munging; alternatively the field trial (desktop only, no munge).
   e2e: B's received L/R pitches differ (the spike's `app-stereo` check) instead of only the sender's codec line.
   Measure `npm run latency` before and after.
2. **Per-listener mix at the sender.** `rtc.peerMix(peer)`: two `GainNode`s (bus.out, gbus.out) → `WaveShaperNode`
   (`SOFT_CLIP`) → a stereo `MediaStreamDestination`, made when a guitar exists and the peer said `{caps: ['mix']}`
   (a signal sent before the first offer, like `label`: both servers relay `signal.data` opaquely, older apps ignore
   unknown keys). That peer's `micSender` carries the peer's mix (`replaceTrack`: no renegotiation); its
   `guitarSender` stays negotiated with `replaceTrack(null)`. Peers without the cap keep today's two tracks. `stopMic`
   and the direct path tear it down. Gains glide 10 ms. Watch the sum's headroom (two buses at −1 dBFS sum hotter than
   today's playout did).
3. **Listener side.** `applyVolume` for a friend's guitar becomes a signal `{mix: {guitar: v}}` to that friend (sent
   on change, on connect and after a reconnect; `guitarsOff` sends 0 to all), still local for old senders' guitar
   tracks. The person dialog's Guitar row and Mute friends' guitars stay where they are. The speaking ring: decide
   (sender's voice level in a signal, or accept).
4. **Tests.** e2e: B's guitar volume moves only the guitar's energy in A's mixed track; old-peer fallback (no caps:
   two tracks); a sync check with the spike's burst method (offset exactly 0). Web e2e: the iPhone gets the mix.
   Docs: CLAUDE.md's Guitar track rule.

## PR breakdown (A), only if stems at the listener are wanted

1. The stereo fix (as above).
2. Sender: the 4-channel bus; the `locked` capability signal; the locked m-line with multiopus first (its payload type
   chosen once per peer from the session's unused ones and reused on every renegotiation); the voice sender nulled for
   locked peers; `latency()` reads that mid.
3. Receiver: `renderer/locked-split.js` grown into the Worker mix (gains from `applyVolume`, raw voice for the ring and
   Clip that), feature-checked (`MediaStreamTrackProcessor`, `MediaStreamTrackGenerator`), desktop only.
4. e2e: the sync check (AudioWorklet detector), a video renegotiation, an older peer, the web app's fallback. Measure the
   generator's `<audio>` playout delay on real hardware before shipping.

## Not checked

The `<audio>` output delay of generator tracks; Safari/iPhone multiopus; a real network (one PC only); getUserMedia
with more than 2 channels; CPU of per-peer mixes (5 friends × one Opus encoder at 510 kbps: today it's 2 per friend).
