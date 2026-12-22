//! Calls over libwebrtc (ADR-014): one `PeerConnection` per friend in our voice channel, with today's rules
//! (voice-call.md): only the lower member id starts a call, the starter's 10 s watchdog, the SDP munge on both
//! descriptions, and the instrument track labelled before it's added.
//!
//! Signalling is plain pf-proto in and out: feed it the room's `signal` messages, send what it gives back on the
//! room socket. Audio crosses at [`Source`] (the engine's call buses in) and [`Sink`] (a received track out).

mod aec;
mod peer;
mod send;
mod stats;
mod video;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::audio_stream::native::NativeAudioStream;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::native::create_random_uuid;
use libwebrtc::peer_connection::TrackEvent;
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::prelude::{
    AudioSourceOptions, IceCandidate, IceServer, PeerConnectionFactory, PeerConnectionState, RtcConfiguration, SdpType,
};
use pf_proto::{ClientMsg, IceUrls, MemberId, ServerMsg, SessionDescription, Signal, StreamKind, StreamLabel};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_stream::StreamExt;

use self::peer::{Event, Peer, Sent};
pub use self::stats::{Link, Path};
use crate::frame::CHANNELS;
use crate::video::{Picture, VideoKind, VideoSend};
use crate::{Error, Inbound, Sink, Source};

/// Stats polls between a `rollback` and our offer after it (2 to 4 s): an offer of theirs still on its way arrives first,
/// so ours carries what's in it. Made before, theirs no longer fits what we took ("The order of m-lines").
const FOLLOW_UP: u8 = 2;
/// A call that isn't connected this long after the starter made it is rebuilt from scratch.
const WATCHDOG: Duration = Duration::from_secs(10);

/// Voice mode runs echo cancelling and sends speech's rate; music mode sends the music rate and cancels nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Speech: AEC3 on, the voice track at the speech rate.
    Voice,
    /// Music: AEC3 off, the voice track at the music rate.
    Music,
}

/// Today's Audio quality choices (sdp.ts `QUALITY`): each track's fixed rate (the munge asks `cbr=1`). Per device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// Speech 128 kbps, music and instruments 510 (the default).
    #[default]
    Max,
    /// Speech 96, music and instruments 320.
    High,
    /// Speech 64, music and instruments 128.
    DataSaver,
}

impl Quality {
    /// The voice track's rate in bits per second: speech's in voice mode, music's in music mode.
    pub fn voice_bps(self, mode: Mode) -> u64 {
        match (self, mode) {
            (Self::Max, Mode::Voice) => 128_000,
            (Self::High, Mode::Voice) => 96_000,
            (Self::DataSaver, Mode::Voice) => 64_000,
            (q, Mode::Music) => q.instrument_bps(),
        }
    }

    /// The instrument track's rate, music's.
    pub fn instrument_bps(self) -> u64 {
        match self {
            Self::Max => 510_000,
            Self::High => 320_000,
            Self::DataSaver => 128_000,
        }
    }
}

/// The voice buffer (today's User settings): how much the jitter buffer holds at least, on every received track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Buffer {
    /// WebRTC's own floor (the default): no minimum.
    #[default]
    Lowest,
    /// At least 60 ms, smoothing a spiky connection at the cost of delay.
    Smoothest,
}

impl Buffer {
    fn minimum(self) -> Option<Duration> {
        match self {
            Self::Lowest => None,
            Self::Smoothest => Some(Duration::from_millis(60)),
        }
    }
}

/// Field trials every call's factory starts with (the vendored `set_field_trials` patch), picked by the latency
/// test (`tests/latency.rs`, 2026-12-16, Windows, localhost): `NetEq` aiming at the median delay instead of a higher
/// quantile measured 61.7, 61.1 and 70.2 ms one-way against 69.5, 71.5 and 70.1 ms without, the ring never dry.
/// A spiky line has the voice buffer's Smoothest for that.
pub const FIELD_TRIALS: &str = "WebRTC-Audio-NetEqDelayManagerConfig/quantile:0.5/";
const STEREO: i32 = 2;
/// The upload back-off's floors (today's): audio (the instrument, a share's sound) and video (a share, a camera).
const AUDIO_FLOOR: u64 = 64_000;
const VIDEO_FLOOR: u64 = 500_000;

/// What a received track carries, from the sender's `label` (unlabelled audio is a voice, as today).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    /// Their voice track (or an older app's only track).
    Voice,
    /// Their instrument (instrument) track.
    Instrument,
    /// Their screen share's sound (an audio track in a stream with video).
    Share,
}

/// Makes a received track's [`Sink`], given whose it is and what it carries.
pub type Received = Box<dyn FnMut(&MemberId, TrackKind) -> Box<dyn Sink> + Send>;

/// What starting calls needs.
pub struct Config {
    /// Our member id in the room.
    pub me: MemberId,
    /// The room's TURN/STUN servers (`welcome.iceServers`).
    pub ice_servers: Vec<pf_proto::IceServer>,
    /// The engine's call bus.
    pub voice: Box<dyn Source>,
    /// What the engine plays, for voice mode's echo cancelling; `None` cancels nothing.
    pub reference: Option<Box<dyn Source>>,
    /// Makes the ring a friend's received track goes into (the engine reads its other end).
    pub received: Received,
    /// The starting mode.
    pub mode: Mode,
    /// WebRTC field trials, `"Name/Value/…"`; [`FIELD_TRIALS`] unless a test compares others.
    pub field_trials: String,
    /// ICE on loopback adapters alone: tests and test copies on one computer, which then never bind a public
    /// address (no Windows Firewall prompt). Off in a real call.
    pub loopback: bool,
}

/// What the calls task takes.
pub enum Input {
    /// Who else is in our voice channel while we are in it (empty when we're not): calls follow it.
    Members(Vec<MemberId>),
    /// The room's TURN/STUN servers with newer logins: for new calls and ICE restarts. The running calls stay up.
    IceServers(Vec<pf_proto::IceServer>),
    /// The room (or a friend) was away and everyone is back: signals sent meanwhile are lost, so offers still without
    /// their answer go out again.
    Resend,
    /// A message from the room; only `signal` is read.
    Server(ServerMsg),
    /// Voice or music mode.
    Mode(Mode),
    /// The instrument bus: its own track to every friend, kept from then on.
    Instrument(Box<dyn Source>),
    /// Which of our tracks carry something: a track that doesn't (muted, deafened, or no instrument strip sending)
    /// sends nothing at all, not even CBR's padded silence; it resumes at once on the same connection (today's
    /// `encodings[0].active`, voice-call.md "Muted sends nothing"). Both on at the start.
    Sending {
        /// The voice track: off while muted or deafened.
        voice: bool,
        /// The instrument track: off while muted or deafened, or while no instrument strip sends.
        instrument: bool,
    },
    /// The Audio quality choice.
    Quality(Quality),
    /// Max everything: our speech at the music rate too (today's `maxAll`, off by default).
    MaxAll(bool),
    /// The voice buffer.
    Buffer(Buffer),
    /// Start, change or (`None`) stop sending our screen share or camera (#1002).
    Video {
        /// Which.
        kind: VideoKind,
        /// Its frames and caps; `None` stops it.
        send: Option<VideoSend>,
    },
    /// The share's sound (only while sharing), or `None` to stop it.
    ShareSound(Option<Box<dyn Source>>),
}

/// What the calls task gives back.
#[allow(clippy::large_enum_variant)] // a few signals per call: not worth a box
pub enum Output {
    /// Send this on the room socket.
    Send(ClientMsg),
    /// A friend's track arrived; its audio goes into the [`Sink`] `received` made for it.
    Track {
        /// Whose.
        from: MemberId,
        /// Voice or instrument.
        kind: TrackKind,
    },
    /// The call with this friend connected.
    Connected(MemberId),
    /// The call with this friend ended (they left, or it's being rebuilt): drop their tracks.
    Closed(MemberId),
    /// A friend's link, every 2 s and as the call connects.
    Stats {
        /// Whose.
        from: MemberId,
        /// Its numbers.
        link: Link,
    },
    /// A friend's screen share or camera arrived; its pictures come on `frames` until it ends (the channel closes).
    Video {
        /// Whose.
        from: MemberId,
        /// A share or a camera.
        kind: VideoKind,
        /// Its pictures, at most ~30 a second, the newest only.
        frames: tokio::sync::mpsc::Receiver<Picture>,
    },
    /// A friend started or stopped watching our share.
    Watching {
        /// Who.
        from: MemberId,
        /// Watching now.
        watching: bool,
    },
}

/// The handle to the running calls; dropping it hangs up everyone and stops the call thread. [`Calls::close`] also
/// waits until all of it is gone.
pub struct Calls {
    inputs: UnboundedSender<Input>,
    stop: Arc<AtomicBool>,
    done: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Calls {
    fn drop(&mut self) {
        // also when the runtime goes first and cancels the task that would have set it
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Calls {
    /// Starts the calls task and the call thread. Call it inside the core's tokio runtime.
    pub fn start(config: Config) -> Result<(Self, UnboundedReceiver<Output>), Error> {
        // read when a factory is made, so set first (it applies to every factory in this process)
        webrtc_sys::peer_connection_factory::ffi::set_field_trials(&config.field_trials);
        webrtc_sys::peer_connection_factory::ffi::set_loopback_only(config.loopback);
        let factory = PeerConnectionFactory::default();
        let voice_source = source();
        let voice = Sent {
            track: factory.create_audio_track("voice", voice_source.clone()),
            stream: create_random_uuid(),
        };
        let aec = Arc::new(AtomicBool::new(config.mode == Mode::Voice));
        let stop = Arc::new(AtomicBool::new(false));
        let (instrument_tx, instrument) = std::sync::mpsc::channel();
        let (share_tx, share) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Handle::current();
        let thread = send::spawn(send::Send {
            voice: config.voice,
            voice_source,
            reference: config.reference,
            aec: Arc::clone(&aec),
            instrument,
            share,
            stop: Arc::clone(&stop),
            runtime,
        })
        .map_err(|e| Error::WebRtc(e.to_string()))?;
        let (inputs, inputs_rx) = unbounded_channel();
        let (out, out_rx) = unbounded_channel();
        let (events, events_rx) = unbounded_channel();
        let task = Task {
            me: config.me,
            factory,
            rtc: rtc_config(&config.ice_servers),
            voice,
            instrument: None,
            instrument_tx,
            received: config.received,
            aec,
            mode: config.mode,
            quality: Quality::default(),
            max_all: false,
            sending: (true, true),
            buffer: Buffer::default(),
            members: Vec::new(),
            peers: HashMap::new(),
            labels: HashMap::new(),
            cameras: HashMap::new(),
            media: video::Sending::default(),
            share_tx,
            generation: 0,
            out,
            events,
        };
        let stopped = Arc::clone(&stop);
        let done = tokio::spawn(async move {
            let mut task = task;
            task.run(inputs_rx, events_rx).await;
            stopped.store(true, Ordering::Relaxed);
            // the thread ends within a tick; joining it doesn't hold a runtime worker
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
            // the factory last: the call thread fed its sources until now (#1074)
            drop(task);
        });
        Ok((
            Self {
                inputs,
                stop,
                done: Some(done),
            },
            out_rx,
        ))
    }

    /// Hands the calls task something to act on.
    pub fn send(&self, input: Input) -> Result<(), Error> {
        self.inputs.send(input).map_err(|_| Error::Stopped)
    }

    /// Hangs up and waits until the peers, the call thread and the factory are gone, so a new `Calls` never comes up
    /// beside a factory still tearing down (#1074: overlapping factories crashed the Mac test binary).
    pub async fn close(mut self) {
        let done = self.done.take();
        drop(self); // closes the inputs: the task ends its loop
        if let Some(done) = done {
            let _ = done.await;
        }
    }
}

fn source() -> NativeAudioSource {
    let off = AudioSourceOptions {
        echo_cancellation: false, // does nothing for an app-fed source (M0a): the engine's AEC does it
        noise_suppression: false,
        auto_gain_control: false,
    };
    // queue_size_ms 0: direct mode, exactly 10 ms per capture_frame
    NativeAudioSource::new(off, 48_000, CHANNELS as u32, 0)
}

pub(crate) fn rtc_config(servers: &[pf_proto::IceServer]) -> RtcConfiguration {
    let mut config = RtcConfiguration::default();
    config.ice_servers = servers
        .iter()
        .map(|s| IceServer {
            urls: match &s.urls {
                IceUrls::One(u) => vec![u.clone()],
                IceUrls::Many(u) => u.clone(),
            },
            username: s.username.clone().unwrap_or_default(),
            password: s.credential.clone().unwrap_or_default(),
        })
        .collect();
    config
}

/// The calls task's state: it alone owns the peers (ADR-025).
struct Task {
    me: MemberId,
    rtc: RtcConfiguration,
    voice: Sent,
    instrument: Option<(Sent, NativeAudioSource)>,
    instrument_tx: std::sync::mpsc::Sender<(Box<dyn Source>, NativeAudioSource)>,
    received: Received,
    aec: Arc<AtomicBool>,
    mode: Mode,
    quality: Quality,
    max_all: bool,
    /// (voice, instrument): whether each sends.
    sending: (bool, bool),
    buffer: Buffer,
    members: Vec<MemberId>,
    peers: HashMap<MemberId, Peer>,
    /// Each member's instrument stream id, from their `label`; may arrive before their peer does. Only members of
    /// our voice channel, one each, dropped when their call closes: bounded by the channel.
    labels: HashMap<MemberId, String>,
    /// Each member's camera stream id, from their `label`, as `labels`.
    cameras: HashMap<MemberId, String>,
    /// Our share, its sound and our camera.
    media: video::Sending,
    /// The share's sound into the call thread.
    share_tx: std::sync::mpsc::Sender<Option<(Box<dyn Source>, NativeAudioSource)>>,
    generation: u64,
    out: UnboundedSender<Output>,
    events: UnboundedSender<Event>,
    /// Last, so it drops after the peers and tracks made from it, also when a runtime going away cancels the task
    /// mid-teardown (fields drop in order; first, a test binary segfaulted on the next test's factory, #1109).
    factory: PeerConnectionFactory,
}

impl Task {
    async fn run(&mut self, mut inputs: UnboundedReceiver<Input>, mut events: UnboundedReceiver<Event>) {
        let mut poll = tokio::time::interval(stats::POLL);
        loop {
            tokio::select! {
                input = inputs.recv() => match input {
                    Some(input) => self.input(input).await,
                    None => break,
                },
                Some(event) = events.recv() => self.event(event).await,
                _ = poll.tick() => {
                    for id in self.peers.keys().cloned().collect::<Vec<_>>() {
                        self.stats(&id).await;
                        let Some(peer) = self.peers.get_mut(&id) else { continue };
                        if peer.follow_up > 0 {
                            peer.follow_up -= 1;
                            if peer.follow_up == 0 {
                                self.follow_up(&id).await;
                            }
                        } else if peer.overdue() {
                            self.resend(&id);
                        }
                    }
                }
            }
        }
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            // their received tracks' tasks are gone before the factory goes
            for receiving in self.close(&id) {
                let _ = receiving.await;
            }
        }
    }

    async fn input(&mut self, input: Input) {
        match input {
            Input::Members(members) => {
                self.members = members;
                let members = &self.members;
                self.labels.retain(|id, _| members.contains(id));
                self.cameras.retain(|id, _| members.contains(id));
                for id in self.members.clone() {
                    // only the lower id starts a call: both starting at once left ends without candidates
                    if id > self.me && !self.peers.contains_key(&id) {
                        self.open(&id);
                        self.negotiate(&id, false).await;
                    }
                }
                let gone: Vec<MemberId> = self
                    .peers
                    .keys()
                    .filter(|id| !self.members.contains(id))
                    .cloned()
                    .collect();
                for id in gone {
                    self.close(&id);
                }
            }
            Input::IceServers(servers) => self.rtc = rtc_config(&servers),
            Input::Resend => {
                for id in self.peers.keys().cloned().collect::<Vec<_>>() {
                    self.resend(&id);
                }
            }
            Input::Server(ServerMsg::Signal { from, data }) => self.signal(from, data).await,
            Input::Server(_) => {}
            Input::Mode(mode) => {
                self.mode = mode;
                self.aec.store(mode == Mode::Voice, Ordering::Relaxed);
                self.tune_all();
            }
            Input::Instrument(ring) => self.instrument(ring).await,
            Input::Sending { voice, instrument } => {
                self.sending = (voice, instrument);
                self.tune_all();
            }
            Input::Quality(quality) => {
                self.quality = quality;
                self.tune_all();
            }
            Input::MaxAll(on) => {
                self.max_all = on;
                self.tune_all();
            }
            Input::Buffer(buffer) => {
                self.buffer = buffer;
                for receiver in self.peers.values().flat_map(|p| p.pc.receivers()) {
                    receiver.set_jitter_buffer_minimum_delay(buffer.minimum());
                }
            }
            Input::Video { kind, send } => self.video(kind, send).await,
            Input::ShareSound(ring) => self.share_sound(ring).await,
        }
    }

    /// Signals may have been lost: the room (or a friend) was away, our offer has no answer, or the call is down.
    ///
    /// Theirs may be among them. Today's app never sends an offer again, and as the call's starter takes none of ours
    /// while it waits for the answer. So on a call that has connected it's told to take its own back (`rollback`: one
    /// with none refuses it, harmlessly, and this app ignores it), and an offer of ours follows: having answered that,
    /// it makes its own again. Same call, nothing redialled (#1589).
    fn resend(&mut self, id: &MemberId) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        if !peer.connected {
            return self.send_again(id);
        }
        peer.follow_up = FOLLOW_UP;
        self.send(id, described("rollback", String::new()));
    }

    /// Ours after a `rollback`: the one still without its answer, else a new one.
    async fn follow_up(&mut self, id: &MemberId) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        if peer.unanswered().is_empty() {
            peer.anew = true;
            self.negotiate(id, false).await;
        } else {
            self.send_again(id);
        }
    }

    fn send_again(&self, id: &MemberId) {
        let signals = self.peers.get(id).map_or(&[][..], Peer::unanswered);
        if signals.is_empty() {
            return;
        }
        // what names its tracks went just before it, so may be lost too
        if let Some((sent, _)) = &self.instrument {
            self.label(id, sent);
        }
        self.label_camera(id);
        for s in signals {
            self.send(id, s.clone());
        }
    }

    async fn instrument(&mut self, ring: Box<dyn Source>) {
        if let Some((_, source)) = &self.instrument {
            let _ = self.instrument_tx.send((ring, source.clone())); // a new bus, same track: no renegotiation
            return;
        }
        let source = source();
        let sent = Sent {
            track: self.factory.create_audio_track("instrument", source.clone()),
            stream: create_random_uuid(),
        };
        let _ = self.instrument_tx.send((ring, source.clone()));
        self.instrument = Some((sent, source));
        for id in self.peers.keys().cloned().collect::<Vec<_>>() {
            self.add_instrument(&id);
            self.negotiate(&id, false).await;
        }
    }

    /// The instrument on a call, labelled first, in a slot of its own.
    fn add_instrument(&mut self, id: &MemberId) {
        let Some((sent, _)) = &self.instrument else { return };
        let sent = sent.clone();
        self.label(id, &sent);
        let Some(peer) = self.peers.get_mut(id) else { return };
        peer.instrument = peer
            .add_own(MediaStreamTrack::Audio(sent.track.clone()), &sent.stream)
            .map(|t| t.sender())
            .inspect_err(|e| tracing::warn!("instrument track: {e}"))
            .ok();
    }

    /// Makes our end of a call: as its starter (the lower id), or for a friend's offer.
    fn open(&mut self, id: &MemberId) {
        self.generation += 1;
        let polite = self.me > *id;
        let mut peer = match Peer::try_new(
            &self.factory,
            self.rtc.clone(),
            id,
            polite,
            self.generation,
            &self.events,
        ) {
            Ok(peer) => peer,
            Err(e) => return tracing::warn!("call to {}: {e}", id.0),
        };
        // the voice first: a friend's latency poll takes the lowest mid as the voice
        peer.voice = peer
            .add(&self.voice)
            .inspect_err(|e| tracing::warn!("voice track: {e}"))
            .ok();
        if !polite {
            let (events, id, generation) = (self.events.clone(), id.clone(), self.generation);
            tokio::spawn(async move {
                tokio::time::sleep(WATCHDOG).await;
                let _ = events.send(Event::Watchdog(id, generation));
            });
        }
        self.peers.insert(id.clone(), peer);
        self.add_instrument(id);
        self.video_to(id);
    }

    /// Tells a friend the stream is the instrument before the offer that carries it (same socket, so it lands first).
    fn label(&self, to: &MemberId, sent: &Sent) {
        self.send(
            to,
            Signal::Label {
                label: StreamLabel {
                    stream: sent.stream.clone(),
                    kind: StreamKind::Guitar,
                },
            },
        );
    }

    /// Hangs up on one friend; gives back the aborted tasks of their received tracks.
    fn close(&mut self, id: &MemberId) -> Vec<tokio::task::JoinHandle<()>> {
        self.labels.remove(id); // a rebuilt call labels again before its offer
        self.cameras.remove(id);
        let Some(mut peer) = self.peers.remove(id) else {
            return Vec::new();
        };
        let receiving = peer.close();
        let _ = self.out.send(Output::Closed(id.clone()));
        receiving
    }

    fn send(&self, to: &MemberId, data: Signal) {
        let _ = self.out.send(Output::Send(ClientMsg::Signal { to: to.clone(), data }));
    }

    async fn signal(&mut self, from: MemberId, data: Signal) {
        match data {
            // the starter rebuilds; we wait for its new offer
            Signal::Reset { reset: true } => drop(self.close(&from)),
            // the wire's `guitar` is the instrument track (today's app's word)
            Signal::Label { label } => {
                if self.members.contains(&from) {
                    match label.kind {
                        StreamKind::Guitar => self.labels.insert(from, label.stream),
                        StreamKind::Camera => self.cameras.insert(from, label.stream),
                    };
                }
            }
            Signal::Description { description } => self.description(from, description).await,
            Signal::Candidate { candidate: c } => {
                let Some(peer) = self.peers.get(&from) else { return };
                let parsed = IceCandidate::parse(
                    c.sdp_mid.as_deref().unwrap_or_default(),
                    c.sdp_m_line_index.map_or(0, |i| i32::try_from(i).unwrap_or(0)),
                    &c.candidate,
                );
                match parsed {
                    Ok(candidate) => {
                        if let Err(e) = peer.pc.add_ice_candidate(candidate).await
                            && !peer.ignore_offer
                        {
                            tracing::warn!("candidate from {}: {e}", from.0);
                        }
                    }
                    Err(e) => tracing::warn!("candidate from {}: {e:?}", from.0),
                }
            }
            Signal::Watch { watch } => self.watch(from, watch),
            // a file transfer: not calls
            Signal::Reset { .. } | Signal::File { .. } => {}
        }
    }

    async fn description(&mut self, from: MemberId, description: SessionDescription) {
        let kind = match description.kind.as_str() {
            "offer" => SdpType::Offer,
            "answer" => SdpType::Answer,
            _ => return,
        };
        if !self.peers.contains_key(&from) {
            // only an offer from someone in our voice channel starts our end (anyone else could get our mic)
            if kind != SdpType::Offer || !self.members.contains(&from) {
                return;
            }
            self.open(&from);
        }
        let Some(peer) = self.peers.get_mut(&from) else { return };
        let accepted = peer.accepted();
        match peer.take(kind, &description.sdp).await {
            Ok(Some(answer)) => self.send(&from, described("answer", answer)),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("signal from {}: {e}", from.0);
                let _ = self.events.send(Event::Refused(from.clone(), peer.generation));
            }
        }
        self.ended(&from);
        self.revive(&from, &accepted);
        if let Some(peer) = self.peers.get(&from) {
            self.tune(peer);
        }
        // what was added, or a restart asked for, while that exchange ran
        let restart = (self.peers.get_mut(&from)).is_some_and(|p| std::mem::take(&mut p.restart));
        self.negotiate(&from, restart).await;
    }

    /// Offers what isn't negotiated yet (or new ICE credentials, for a restart). The answering side never
    /// starts the first offer: `open` only adds its tracks, and its answer carries them.
    async fn negotiate(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        // the logins this call began with may have run out by now
        if restart && let Err(e) = peer.pc.set_configuration(self.rtc.clone()) {
            tracing::warn!("new ICE servers for {}: {e}", id.0);
        }
        match peer.offer(restart).await {
            Ok(Some(offer)) => {
                let offer = described("offer", offer);
                peer.sent(&offer);
                self.send(id, offer);
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("offer to {}: {e}", id.0);
                let _ = self.events.send(Event::Refused(id.clone(), peer.generation));
            }
        }
    }

    async fn event(&mut self, event: Event) {
        match event {
            Event::Candidate(id, generation, c) => {
                let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
                    return;
                };
                let candidate = pf_proto::IceCandidate {
                    candidate: c.candidate(),
                    sdp_mid: Some(c.sdp_mid()),
                    sdp_m_line_index: u32::try_from(c.sdp_mline_index()).ok(),
                    username_fragment: None,
                };
                let signal = Signal::Candidate { candidate };
                peer.sent(&signal);
                self.send(&id, signal);
            }
            Event::State(id, generation, state) => {
                let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
                    return;
                };
                match state {
                    PeerConnectionState::Connected => {
                        (peer.connected, peer.live) = (true, true);
                        let _ = self.out.send(Output::Connected(id.clone()));
                        if let Some(peer) = self.peers.get(&id) {
                            self.tune(peer);
                        }
                        self.stats(&id).await; // the tile shows connected now, not at the next poll
                    }
                    PeerConnectionState::Disconnected | PeerConnectionState::Failed => {
                        peer.live = false;
                        let restart = state == PeerConnectionState::Failed && !peer.polite;
                        self.stats(&id).await; // the tile dims now
                        // the starter restarts ICE (the polite side waits for its offer, as with any offer)
                        if restart {
                            self.negotiate(&id, true).await;
                        }
                    }
                    _ => {}
                }
            }
            Event::Track(id, generation, track) => self.track(id, generation, track),
            Event::Watchdog(id, generation) => {
                // restartIce can't revive an end that gathered no candidates
                if self.current(&id, generation).is_some_and(|p| !p.connected) {
                    self.rebuild(&id).await;
                }
            }
            Event::Refused(id, generation) => {
                // only once it has connected, so a call refused from its start isn't rebuilt over and over
                let Some(peer) = self.current(&id, generation).filter(|p| p.connected) else {
                    return;
                };
                if peer.lost().await {
                    tracing::warn!("the call to {} takes no more descriptions: rebuilt", id.0);
                    self.rebuild(&id).await;
                }
            }
        }
    }

    /// Both ends start over: the friend drops theirs and answers our new offer.
    async fn rebuild(&mut self, id: &MemberId) {
        self.send(id, Signal::Reset { reset: true });
        self.close(id);
        self.open(id);
        self.negotiate(id, false).await;
    }

    /// Reads a call's stats, steps its upload back-off and sends its link. A report that doesn't come within a poll
    /// is skipped.
    async fn stats(&mut self, id: &MemberId) {
        let (voice, instrument) = (self.voice_bps(), self.quality.instrument_bps());
        let (voice_on, instrument_on) = self.sending;
        let Some(peer) = self.peers.get_mut(id) else { return };
        let Ok(Ok(report)) = tokio::time::timeout(stats::POLL, peer.pc.get_stats()).await else {
            return;
        };
        let link = stats::link_of(&report, &mut peer.window, peer.live, voice_on);
        // what our audio to them must send at a level: the voice whole, the instrument cut (Opus is CBR here)
        let instrument_on = instrument_on && peer.instrument.is_some();
        let need =
            |level| u64::from(voice_on) * voice + u64::from(instrument_on) * stats::cut(instrument, level, AUDIO_FLOOR);
        let was = peer.window.back;
        let rtt = link.path.map(|_| link.rtt_ms); // none until a pair is picked
        peer.window.back = was.next((link.out_bps > 0).then_some(link.out_bps), need, rtt);
        if peer.window.back.level != was.level {
            tracing::info!("upload back-off to {}: level {}", id.0, peer.window.back.level);
            if let Some(peer) = self.peers.get(id) {
                self.tune(peer);
            }
        }
        let _ = self.out.send(Output::Stats { from: id.clone(), link });
    }

    fn current(&self, id: &MemberId, generation: u64) -> Option<&Peer> {
        self.peers.get(id).filter(|p| p.generation == generation)
    }

    fn track(&mut self, id: MemberId, generation: u64, event: TrackEvent) {
        let mid = event.transceiver.mid();
        let track = match event.track {
            MediaStreamTrack::Audio(track) => track,
            MediaStreamTrack::Video(track) => return self.video_track(id, generation, track, &event.streams, mid),
        };
        // the wire says `guitar` for the instrument track: today's app's word, which it still sends and reads
        let label = self.labels.get(&id);
        let kind = match event.streams.first() {
            Some(s) if label.is_some_and(|l| *l == s.id()) => TrackKind::Instrument,
            // shortcut: assumes libwebrtc ties the stream's video to it before the audio's track event fires
            Some(s) if !s.video_tracks().is_empty() => TrackKind::Share,
            _ => TrackKind::Voice,
        };
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        // an older app's second audio track has no label: it plays beside the voice, in the instrument's place
        let second = kind == TrackKind::Voice && peer.kinds.contains(&kind);
        let kind = if second { TrackKind::Instrument } else { kind };
        // one voice and one instrument per friend: every track is an engine ring and a task
        if peer.kinds.contains(&kind) {
            return tracing::warn!("{} sent a second {kind:?} track: ignored", id.0);
        }
        peer.kinds.push(kind);
        event.receiver.set_jitter_buffer_minimum_delay(self.buffer.minimum());
        let mut inbound = match Inbound::new((self.received)(&id, kind)) {
            Ok(inbound) => inbound,
            Err(e) => return tracing::warn!("track from {}: {e}", id.0),
        };
        // NativeAudioStream allocates a Vec per frame: it stays on this task, never the audio thread
        let mut stream = NativeAudioStream::new(track, 48_000, STEREO);
        let task = tokio::spawn(async move {
            while let Some(frame) = stream.next().await {
                inbound.push(&frame.data);
            }
        });
        if kind == TrackKind::Share {
            // a share's sound ends with the share
            peer.video.receiving.push((mid.unwrap_or_default(), Some(kind), task));
        } else {
            peer.receiving.push(task);
        }
        let _ = self.out.send(Output::Track { from: id, kind });
    }

    fn tune_all(&self) {
        // a settings change, Mute or the mode: rare, and what a "sounds worse" report needs
        tracing::info!(
            "audio rates: voice {} kbps ({:?}), instrument {} kbps, sending {:?}",
            self.voice_bps() / 1000,
            self.quality,
            self.quality.instrument_bps() / 1000,
            self.sending
        );
        for peer in self.peers.values() {
            self.tune(peer);
        }
    }

    /// Sets each sent track's rate, and turns it off while muted; only takes once negotiated, so it's called on
    /// every change.
    fn tune(&self, peer: &Peer) {
        let (voice_on, instrument_on) = self.sending;
        let level = peer.window.back.level; // the upload back-off: the instrument, never the voice
        for (sender, bps, on) in [
            (&peer.voice, self.voice_bps(), voice_on),
            (
                &peer.instrument,
                stats::cut(self.quality.instrument_bps(), level, AUDIO_FLOOR),
                instrument_on,
            ),
        ] {
            let Some(sender) = sender else { continue };
            let mut params = sender.parameters();
            let Some(encoding) = params.encodings.first_mut() else {
                continue;
            };
            encoding.max_bitrate = Some(bps);
            encoding.active = on;
            if let Err(e) = sender.set_parameters(params) {
                tracing::debug!("set_parameters: {e}");
            }
        }
        self.tune_video(peer);
    }

    /// The voice track's rate: music's in music mode or with Max everything, else speech's.
    fn voice_bps(&self) -> u64 {
        self.quality
            .voice_bps(if self.max_all { Mode::Music } else { self.mode })
    }
}

fn described(kind: &str, sdp: String) -> Signal {
    Signal::Description {
        description: SessionDescription {
            kind: kind.to_owned(),
            sdp,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Quality};

    /// Today's sdp.ts `QUALITY`: the instrument track follows Audio quality (510, 320, 128), as music on the voice.
    #[test]
    fn the_instrument_track_follows_audio_quality() {
        let rates = [Quality::Max, Quality::High, Quality::DataSaver].map(Quality::instrument_bps);
        assert_eq!(rates, [510_000, 320_000, 128_000]);
        assert_eq!(Quality::High.voice_bps(Mode::Music), 320_000);
        assert_eq!(Quality::High.voice_bps(Mode::Voice), 96_000);
    }
}
