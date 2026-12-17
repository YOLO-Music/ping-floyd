//! Calls over libwebrtc (ADR-014): one `PeerConnection` per friend in our voice channel, with today's rules
//! (voice-call.md): only the lower member id starts a call, the starter's 10 s watchdog, the SDP munge on both
//! descriptions, and the guitar track labelled before it's added.
//!
//! Signalling is plain pf-proto in and out: feed it the room's `signal` messages, send what it gives back on the
//! room socket. Audio is rings: the engine's call buses in, a [`Incoming`] per received track out.

mod aec;
mod peer;
mod send;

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
use rtrb::Consumer;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_stream::StreamExt;

use self::peer::{Event, Peer, Sent};
use crate::frame::CHANNELS;
use crate::{Error, Incoming, inbound};

/// A call that isn't connected this long after the starter made it is rebuilt from scratch.
const WATCHDOG: Duration = Duration::from_secs(10);

/// Voice mode runs echo cancelling and sends speech's rate; music mode neither (today's Max quality).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Speech: AEC3 on, the voice track at 128 kbps.
    Voice,
    /// Music: AEC3 off, the voice track at 510 kbps.
    Music,
}

impl Mode {
    fn voice_bps(self) -> u64 {
        match self {
            Self::Voice => 128_000,
            Self::Music => 510_000,
        }
    }
}

/// The instrument track's rate (today's Max).
const GUITAR_BPS: u64 = 510_000;
const STEREO: i32 = 2;

/// What a received track carries, from the sender's `label` (unlabelled audio is a voice, as today).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    /// Their voice track (or an older app's only track).
    Voice,
    /// Their guitar (instrument) track.
    Guitar,
}

/// What starting calls needs.
pub struct Config {
    /// Our member id in the room.
    pub me: MemberId,
    /// The room's TURN/STUN servers (`welcome.iceServers`).
    pub ice_servers: Vec<pf_proto::IceServer>,
    /// The engine's call bus: 48 kHz interleaved stereo.
    pub voice: Consumer<f32>,
    /// What the engine plays, for voice mode's echo cancelling; `None` cancels nothing.
    pub reference: Option<Consumer<f32>>,
    /// The starting mode.
    pub mode: Mode,
}

/// What the calls task takes.
pub enum Input {
    /// Who else is in our voice channel while we are in it (empty when we're not): calls follow it.
    Members(Vec<MemberId>),
    /// A message from the room; only `signal` is read.
    Server(ServerMsg),
    /// Voice or music mode.
    Mode(Mode),
    /// The guitar bus (48 kHz interleaved stereo): its own track to every friend, kept from then on.
    Guitar(Consumer<f32>),
}

/// What the calls task gives back.
#[allow(clippy::large_enum_variant)] // a few signals per call: not worth a box
pub enum Output {
    /// Send this on the room socket.
    Send(ClientMsg),
    /// A friend's track, ready for the engine to pull.
    Track {
        /// Whose.
        from: MemberId,
        /// Voice or guitar.
        kind: TrackKind,
        /// Its audio on the engine's clock.
        incoming: Incoming,
    },
    /// The call with this friend connected.
    Connected(MemberId),
    /// The call with this friend ended (they left, or it's being rebuilt): drop their tracks.
    Closed(MemberId),
}

/// The handle to the running calls; dropping it hangs up everyone.
pub struct Calls {
    inputs: UnboundedSender<Input>,
}

impl Calls {
    /// Starts the calls task and the call thread. Call it inside the core's tokio runtime.
    pub fn start(config: Config) -> Result<(Self, UnboundedReceiver<Output>), Error> {
        let factory = PeerConnectionFactory::default();
        let voice_source = source();
        let voice = Sent {
            track: factory.create_audio_track("voice", voice_source.clone()),
            stream: create_random_uuid(),
        };
        let aec = Arc::new(AtomicBool::new(config.mode == Mode::Voice));
        let stop = Arc::new(AtomicBool::new(false));
        let (guitar_tx, guitar) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Handle::current();
        let thread = send::spawn(send::Send {
            voice: config.voice,
            voice_source,
            reference: config.reference,
            aec: Arc::clone(&aec),
            guitar,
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
            guitar: None,
            guitar_tx,
            aec,
            mode: config.mode,
            members: Vec::new(),
            peers: HashMap::new(),
            labels: HashMap::new(),
            generation: 0,
            out,
            events,
        };
        tokio::spawn(async move {
            task.run(inputs_rx, events_rx).await;
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        });
        Ok((Self { inputs }, out_rx))
    }

    /// Hands the calls task something to act on.
    pub fn send(&self, input: Input) -> Result<(), Error> {
        self.inputs.send(input).map_err(|_| Error::Stopped)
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

fn rtc_config(servers: &[pf_proto::IceServer]) -> RtcConfiguration {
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
    factory: PeerConnectionFactory,
    rtc: RtcConfiguration,
    voice: Sent,
    guitar: Option<(Sent, NativeAudioSource)>,
    guitar_tx: std::sync::mpsc::Sender<(Consumer<f32>, NativeAudioSource)>,
    aec: Arc<AtomicBool>,
    mode: Mode,
    members: Vec<MemberId>,
    peers: HashMap<MemberId, Peer>,
    /// (friend, stream id) → kind, from their `label`s; may arrive before their peer does.
    labels: HashMap<(MemberId, String), StreamKind>,
    generation: u64,
    out: UnboundedSender<Output>,
    events: UnboundedSender<Event>,
}

impl Task {
    async fn run(mut self, mut inputs: UnboundedReceiver<Input>, mut events: UnboundedReceiver<Event>) {
        loop {
            tokio::select! {
                input = inputs.recv() => match input {
                    Some(input) => self.input(input).await,
                    None => break,
                },
                Some(event) = events.recv() => self.event(event).await,
            }
        }
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.close(&id);
        }
    }

    async fn input(&mut self, input: Input) {
        match input {
            Input::Members(members) => {
                self.members = members;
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
            Input::Server(ServerMsg::Signal { from, data }) => self.signal(from, data).await,
            Input::Server(_) => {}
            Input::Mode(mode) => {
                self.mode = mode;
                self.aec.store(mode == Mode::Voice, Ordering::Relaxed);
                for peer in self.peers.values() {
                    self.tune(peer);
                }
            }
            Input::Guitar(ring) => self.guitar(ring).await,
        }
    }

    async fn guitar(&mut self, ring: Consumer<f32>) {
        if let Some((_, source)) = &self.guitar {
            let _ = self.guitar_tx.send((ring, source.clone())); // a new bus, same track: no renegotiation
            return;
        }
        let source = source();
        let sent = Sent {
            track: self.factory.create_audio_track("guitar", source.clone()),
            stream: create_random_uuid(),
        };
        let _ = self.guitar_tx.send((ring, source.clone()));
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.label(&id, &sent);
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.guitar = peer
                    .add(&sent)
                    .inspect_err(|e| tracing::warn!("guitar track: {e}"))
                    .ok();
            }
            self.negotiate(&id, false).await;
        }
        self.guitar = Some((sent, source));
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
        if let Some((sent, _)) = &self.guitar {
            let sent = sent.clone();
            self.label(id, &sent);
            peer.guitar = peer
                .add(&sent)
                .inspect_err(|e| tracing::warn!("guitar track: {e}"))
                .ok();
        }
        if !polite {
            let (events, id, generation) = (self.events.clone(), id.clone(), self.generation);
            tokio::spawn(async move {
                tokio::time::sleep(WATCHDOG).await;
                let _ = events.send(Event::Watchdog(id, generation));
            });
        }
        self.peers.insert(id.clone(), peer);
    }

    /// Tells a friend the stream is the guitar before the offer that carries it (same socket, so it lands first).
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

    fn close(&mut self, id: &MemberId) {
        if let Some(mut peer) = self.peers.remove(id) {
            peer.close();
            let _ = self.out.send(Output::Closed(id.clone()));
        }
    }

    fn send(&self, to: &MemberId, data: Signal) {
        let _ = self.out.send(Output::Send(ClientMsg::Signal { to: to.clone(), data }));
    }

    async fn signal(&mut self, from: MemberId, data: Signal) {
        match data {
            Signal::Reset { reset: true } => self.close(&from), // the starter rebuilds; we wait for its new offer
            Signal::Label { label } => {
                self.labels.insert((from, label.stream), label.kind);
            }
            Signal::Description { description } => self.description(from, description).await,
            Signal::Candidate { candidate: Some(c) } => {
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
            // end of candidates, a share's watch, a file transfer: not calls
            Signal::Candidate { candidate: None }
            | Signal::Reset { .. }
            | Signal::Watch { .. }
            | Signal::File { .. } => {}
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
        match peer.take(kind, &description.sdp).await {
            Ok(Some(answer)) => self.send(&from, described("answer", answer)),
            Ok(None) => {}
            Err(e) => tracing::warn!("signal from {}: {e}", from.0),
        }
        if let Some(peer) = self.peers.get(&from) {
            self.tune(peer);
        }
        self.negotiate(&from, false).await; // what was added while that exchange ran
    }

    /// Offers what isn't negotiated yet (or new ICE credentials, for a restart). The answering side never
    /// starts the first offer: `open` only adds its tracks, and its answer carries them.
    async fn negotiate(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get(id) else { return };
        match peer.offer(restart).await {
            Ok(Some(offer)) => self.send(id, described("offer", offer)),
            Ok(None) => {}
            Err(e) => tracing::warn!("offer to {}: {e}", id.0),
        }
    }

    async fn event(&mut self, event: Event) {
        match event {
            Event::Candidate(id, generation, c) => {
                if self.current(&id, generation).is_none() {
                    return;
                }
                let candidate = pf_proto::IceCandidate {
                    candidate: c.candidate(),
                    sdp_mid: Some(c.sdp_mid()),
                    sdp_m_line_index: u32::try_from(c.sdp_mline_index()).ok(),
                    username_fragment: None,
                };
                self.send(
                    &id,
                    Signal::Candidate {
                        candidate: Some(candidate),
                    },
                );
            }
            Event::State(id, generation, state) => {
                let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
                    return;
                };
                match state {
                    PeerConnectionState::Connected => {
                        peer.connected = true;
                        let _ = self.out.send(Output::Connected(id.clone()));
                        if let Some(peer) = self.peers.get(&id) {
                            self.tune(peer);
                        }
                    }
                    // the starter restarts ICE (the polite side waits for its offer, as with any offer)
                    PeerConnectionState::Failed if !peer.polite => self.negotiate(&id, true).await,
                    _ => {}
                }
            }
            Event::Track(id, generation, track) => self.track(id, generation, track),
            Event::Watchdog(id, generation) => {
                if self.current(&id, generation).is_some_and(|p| !p.connected) {
                    // restartIce can't revive an end that gathered no candidates: both ends start over
                    self.send(&id, Signal::Reset { reset: true });
                    self.close(&id);
                    self.open(&id);
                    self.negotiate(&id, false).await;
                }
            }
        }
    }

    fn current(&self, id: &MemberId, generation: u64) -> Option<&Peer> {
        self.peers.get(id).filter(|p| p.generation == generation)
    }

    fn track(&mut self, id: MemberId, generation: u64, event: TrackEvent) {
        let MediaStreamTrack::Audio(track) = event.track else {
            return;
        };
        let kind = match event.streams.first().map(|s| self.labels.get(&(id.clone(), s.id()))) {
            Some(Some(StreamKind::Guitar)) => TrackKind::Guitar,
            _ => TrackKind::Voice,
        };
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        let (mut inbound, incoming) = match inbound::channel() {
            Ok(pair) => pair,
            Err(e) => return tracing::warn!("track from {}: {e}", id.0),
        };
        // NativeAudioStream allocates a Vec per frame: it stays on this task, never the audio thread
        let mut stream = NativeAudioStream::new(track, 48_000, STEREO);
        peer.receiving.push(tokio::spawn(async move {
            while let Some(frame) = stream.next().await {
                inbound.push(&frame.data);
            }
        }));
        let _ = self.out.send(Output::Track {
            from: id,
            kind,
            incoming,
        });
    }

    /// Sets each sent track's rate; only takes once negotiated, so it's called on every change.
    fn tune(&self, peer: &Peer) {
        for (sender, bps) in [(&peer.voice, self.mode.voice_bps()), (&peer.guitar, GUITAR_BPS)] {
            let Some(sender) = sender else { continue };
            let mut params = sender.parameters();
            let Some(encoding) = params.encodings.first_mut() else {
                continue;
            };
            encoding.max_bitrate = Some(bps);
            if let Err(e) = sender.set_parameters(params) {
                tracing::debug!("set_parameters: {e}");
            }
        }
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
