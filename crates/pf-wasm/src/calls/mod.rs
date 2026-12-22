//! Calls in the browser (ADR-012, ADR-021): what pf-rtc's `Calls` and pf-desktop's bridge do on desktop, on the
//! browser's own `RTCPeerConnection`. pf-core's [`CallEvent`]s in, the calls' signalling back as `Command::Signal`,
//! with the same rules (voice-call.md): only the lower member id starts a call, the starter's 10 s watchdog, pf-rtc's
//! Opus munge on both descriptions, a muted track sending nothing. Friends play on an `<audio>` each, or on the
//! iPhone through Web Audio (web.md "iPhone speaker"), at the gains the core worked out.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use pf_core::{AudioQuality, CallEvent, Clock, Command, Gains, UpLoss, VoiceBuffer};
use pf_proto::{IceCandidate, IceServer, MemberId, Signal};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AudioContext, GainNode, HtmlAudioElement, MediaStream, MediaStreamAudioSourceNode, MediaStreamTrack,
    RtcPeerConnection, RtcRtpSender, RtcRtpTransceiver, RtcTrackEvent,
};

use crate::browser::WebClock;

mod handle;
mod peers;
mod quality;
mod tracks;
use handle::set_sink;

/// A call that isn't connected this long after the starter made it is rebuilt from scratch (pf-rtc's `WATCHDOG`).
const WATCHDOG: Duration = Duration::from_secs(10);
/// The voice buffer's Smoothest, in ms (pf-rtc's `Buffer::Smoothest`): `jitterBufferTarget` on every receiver.
const SMOOTHEST_MS: f64 = 60.0;
/// How often each call's `getStats` is read (pf-rtc's `POLL`).
const STATS: Duration = Duration::from_secs(2);
/// Stats polls before an offer without its answer goes again, about 10 s (pf-rtc's `RESEND_POLLS`).
const RESEND_POLLS: u32 = 5;
/// Stats polls between a `rollback` and our offer after it, 2 to 4 s (pf-rtc's `FOLLOW_UP`).
const FOLLOW_UP: u8 = 2;
/// How often the tiles' state (connected, speaking) is read. A level read is one packet's, so a sound shorter than this
/// can slip between two reads and never light the ring.
const TICK: Duration = Duration::from_millis(50);
/// A friend's audio level (0 to 1, linear) over this (about -34 dBFS, desktop's threshold) lights their ring.
const SPEAKING: f64 = 0.02;
/// A share's sound bitrate, as today's and pf-rtc's.
const SHARE_SOUND_BPS: u32 = 256_000;
/// The ring stays this long after the last loud sample.
const RING_HOLD_MS: f64 = 1000.0;
/// A level older than this is from a sender that stopped.
const STALE_MS: f64 = 1000.0;

/// What the page holds of the call's media: the mic it opened in a tap, and how friends play.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // switches of their own, not one state
pub(crate) struct Media {
    mic: Option<MediaStream>,
    /// Friends through Web Audio (the iPhone's loudspeaker) instead of an `<audio>` each (its earpiece).
    speaker: bool,
    /// Made with the speaker path, resumed in a tap (browsers keep sound started outside one silent).
    actx: Option<AudioContext>,
    /// Our camera, while it's on.
    cam: Option<MediaStream>,
    /// Friends' cameras we receive, by member id (the page plays them).
    cams: HashMap<u32, MediaStream>,
    /// Settings: the input and output device ids (empty: the browser's default).
    mic_id: String,
    /// Counts mic switches and hang-ups: a switch that opens after a newer one is dropped.
    mic_take: u32,
    /// The browser's noise suppression is turned off (it eats an instrument).
    raw_noise: bool,
    sink: String,
    /// Our screen share while it's on, with its caps (width, height, fps) for the senders; friends' shares we receive.
    share: Option<(MediaStream, (u32, u32, u32))>,
    shares: HashMap<u32, MediaStream>,
    /// What the mixer's graph (the page's `mic-chain.js`) sends in place of the mic itself, while Trim, the gate or pan need it.
    sent: Option<MediaStreamTrack>,
    /// Send is off: with no graph track the calls send nothing, never the mic itself.
    hold: bool,
    /// The friends watching our share now (they said so), for the sharer's chips.
    watchers: Vec<u32>,
    /// Each connected friend's `(round trip ms, the loss they report on our audio 0 to 1)`, from `getStats` every [`STATS`].
    links: Vec<(u32, u32, f64)>,
    /// Each connected friend's `(id, voice, instrument)` audio level now (0 to 1, before your fader), for the meters.
    levels: Vec<(u32, f64, f64)>,
    /// A friend keeps losing our audio (pf-core's rule) and the Audio quality the hint is for.
    losing: bool,
    quality: AudioQuality,
}

/// The page's end: the mic, the speaker path and the audio's resume (`App`'s methods).
#[derive(Clone)]
pub(crate) struct Handle {
    media: Rc<RefCell<Media>>,
    tx: UnboundedSender<In>,
}

/// Starts the calls on the page's task; they end when `events` does.
pub(crate) fn spawn(mut events: UnboundedReceiver<CallEvent>, commands: UnboundedSender<Command>) -> Handle {
    let (tx, mut rx) = unbounded_channel();
    let handle = Handle {
        media: Rc::default(),
        tx: tx.clone(),
    };
    let ticks = tx.clone();
    spawn_local(async move {
        while ticks.send(In::Tick).is_ok() {
            WebClock.sleep(TICK).await;
        }
    });
    let polls = tx.clone();
    spawn_local(async move {
        while polls.send(In::Stats).is_ok() {
            WebClock.sleep(STATS).await;
        }
    });
    let core = tx.clone();
    spawn_local(async move {
        while let Some(e) = events.recv().await {
            if core.send(In::Core(e)).is_err() {
                break;
            }
        }
    });
    let mut calls = Calls {
        media: Rc::clone(&handle.media),
        tx,
        commands,
        me: None,
        ice: Vec::new(),
        members: Vec::new(),
        peers: HashMap::new(),
        labels: HashMap::new(),
        playing: Vec::new(),
        generation: 0,
        muted: false,
        gains: BTreeMap::new(),
        quality: AudioQuality::default(),
        max_all: false,
        buffer: VoiceBuffer::default(),
        shown: Default::default(),
        watching: HashSet::new(),
        cam_labels: HashMap::new(),
        loud: HashMap::new(),
    };
    spawn_local(async move {
        while let Some(input) = rx.recv().await {
            calls.input(input).await;
        }
    });
    handle
}

/// What the calls act on, one at a time (as pf-rtc's task: an exchange is never interleaved with another's signal).
enum In {
    Core(CallEvent),
    /// The browser's callbacks, tagged with the peer's generation: a rebuilt peer ignores its predecessor's.
    Candidate(MemberId, u64, IceCandidate),
    State(MemberId, u64),
    Track(MemberId, u64, RtcTrackEvent),
    Watchdog(MemberId, u64),
    /// The page switched the speaker path.
    Speaker,
    /// Time to read who is connected and speaking.
    Tick,
    /// Time to read each call's `getStats`.
    Stats,
    /// One friend's report: `(round trip ms, loss on our audio)`, tagged with the peer's generation.
    Link(MemberId, u64, u32, f64),
    /// Our camera came on or went off.
    Camera,
    /// Our camera was swapped for another one.
    CameraSwap,
    /// Our share started or ended.
    Share,
    /// The Trim changed: each call sends the mic direct or through the gain.
    Trim,
    /// The page watches (or stops watching) a friend's share.
    Watch(MemberId, bool),
}

/// What a received track carries, from the sender's `label` (unlabelled audio is a voice, as today).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Voice,
    Instrument,
    /// A share's sound (an audio track in a stream with video).
    Share,
}

type Handler = Closure<dyn FnMut(JsValue)>;

#[allow(clippy::struct_excessive_bools)] // independent flags of one call
struct Peer {
    pc: RtcPeerConnection,
    generation: u64,
    /// The higher id yields on an offer collision; the lower id started the call.
    polite: bool,
    ignore_offer: bool,
    connected: bool,
    voice: Option<RtcRtpSender>,
    /// Our camera's sender while it's on, and the friend's camera we receive.
    cam_out: Option<RtcRtpSender>,
    /// An offer wanted while an exchange ran: made when it ends.
    pending: bool,
    /// That offer is to restart ICE.
    restart: bool,
    /// Our last offer was an ICE restart (pf-rtc's `Peer`, as `waited`).
    restarting: bool,
    /// Stats polls our offer has waited for its answer, or the call has been down.
    waited: u32,
    /// Stats polls until our offer follows a `rollback`; 0: none sent.
    follow_up: u8,
    /// Our offer went again, so it may be answered twice.
    resent: Cell<bool>,
    /// The offer before this one did: the answer this one took may have been that one's second.
    doubtful: bool,
    cam_in: Option<(MediaStream, RtcRtpTransceiver)>,
    /// Our share's senders (its picture and sound), and the friend's share we receive.
    share_out: Vec<RtcRtpSender>,
    share_in: Option<(MediaStream, RtcRtpTransceiver)>,
    /// They said whether they watch our share; `None` (an older app never says) still sends.
    watched: Option<bool>,
    /// The kinds of track received so far: one of each is taken.
    kinds: Vec<Kind>,
    /// The loss they report on our audio, the last polls (the packet-loss hint's window).
    up: UpLoss,
    rtt_ms: u32,
    _handlers: [Handler; 3],
}

impl Drop for Peer {
    fn drop(&mut self) {
        // a late callback would call a dropped closure
        self.pc.set_onicecandidate(None);
        self.pc.set_onconnectionstatechange(None);
        self.pc.set_ontrack(None);
        self.pc.close();
    }
}

/// A friend's received track, playing.
struct Playing {
    from: MemberId,
    kind: Kind,
    stream: MediaStream,
    out: Out,
}

enum Out {
    Element(HtmlAudioElement),
    Graph(MediaStreamAudioSourceNode, GainNode),
}

impl Drop for Out {
    fn drop(&mut self) {
        match self {
            Self::Element(a) => {
                a.set_src_object(None);
                a.remove();
            }
            Self::Graph(src, gain) => {
                let _ = src.disconnect();
                let _ = gain.disconnect();
            }
        }
    }
}

/// The calls' state: it alone owns the peers.
struct Calls {
    media: Rc<RefCell<Media>>,
    tx: UnboundedSender<In>,
    commands: UnboundedSender<Command>,
    me: Option<MemberId>,
    ice: Vec<IceServer>,
    members: Vec<MemberId>,
    peers: HashMap<MemberId, Peer>,
    /// Each member's instrument stream id, from their `label`; may arrive before their peer. Only our voice
    /// channel's members, dropped when their call closes.
    labels: HashMap<MemberId, String>,
    playing: Vec<Playing>,
    generation: u64,
    muted: bool,
    gains: BTreeMap<MemberId, Gains>,
    quality: AudioQuality,
    /// Max everything: speech at the music rate too.
    max_all: bool,
    buffer: VoiceBuffer,
    /// The (connected, speaking, camera, instrument, share) friends the core was last told.
    shown: [Vec<MemberId>; 5],
    /// The friends whose share the page watches.
    watching: HashSet<MemberId>,
    /// Each friend's camera stream id, from their `label`.
    cam_labels: HashMap<MemberId, String>,
    /// When each friend was last loud (ms): the ring holds a second, as speech has gaps.
    loud: HashMap<MemberId, f64>,
}

impl Calls {
    async fn input(&mut self, input: In) {
        match input {
            In::Core(e) => self.event(e).await,
            In::Candidate(id, generation, candidate) => {
                if self.current(&id, generation).is_some() {
                    self.send(&id, Signal::Candidate { candidate });
                }
            }
            In::State(id, generation) => self.state(id, generation).await,
            In::Track(id, generation, event) => self.track(id, generation, &event),
            In::Watchdog(id, generation) => {
                if self.current(&id, generation).is_some_and(|p| !p.connected) {
                    // restartIce can't revive an end that gathered no candidates: both ends start over
                    self.send(&id, Signal::Reset { reset: true });
                    self.close(&id);
                    self.open(&id);
                    self.negotiate(&id, false).await;
                }
            }
            In::Tick => self.report(),
            In::Stats => {
                self.poll_stats();
                self.resend_overdue().await;
            }
            In::Link(id, generation, rtt_ms, lost) => {
                if let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) {
                    peer.rtt_ms = rtt_ms;
                    if !self.muted {
                        peer.up.push(lost); // muted, the last report is stale: skipped, not cleared
                    }
                }
                self.refresh_links();
            }
            In::Camera => self.send_camera().await,
            In::CameraSwap => self.swap_camera(),
            In::Share => self.send_share().await,
            In::Trim => {
                let track = self.sent_track();
                for peer in self.peers.values() {
                    if let Some(sender) = &peer.voice {
                        let swap = JsFuture::from(sender.replace_track(track.as_ref()));
                        spawn_local(async move {
                            let _ = swap.await;
                        });
                    }
                }
            }
            In::Watch(id, on) => {
                if on {
                    self.watching.insert(id.clone());
                } else {
                    self.watching.remove(&id);
                }
                self.send(&id, Signal::Watch { watch: on });
            }
            In::Speaker => {
                // the same streams through the other path
                let streams: Vec<(MemberId, Kind, MediaStream)> = self
                    .playing
                    .drain(..)
                    .map(|p| (p.from.clone(), p.kind, p.stream.clone()))
                    .collect();
                for (from, kind, stream) in streams {
                    self.play(from, kind, stream);
                }
            }
        }
    }

    async fn event(&mut self, e: CallEvent) {
        match e {
            CallEvent::Peers {
                me,
                members,
                ice_servers,
            } => {
                // a new id is a new session; new ICE servers (a reconnect's fresh TURN credentials) only go to new
                // calls and ICE restarts, so working ones stay up
                if self.me.as_ref() != Some(&me) {
                    let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
                    for id in ids {
                        self.close(&id);
                    }
                }
                (self.me, self.ice, self.members) = (Some(me.clone()), ice_servers, members);
                let members = &self.members;
                self.labels.retain(|id, _| members.contains(id));
                for id in self.members.clone() {
                    // only the lower id starts a call: both starting at once left ends without candidates
                    if id > me && !self.peers.contains_key(&id) {
                        self.open(&id);
                        self.negotiate(&id, false).await;
                    }
                }
                let gone: Vec<MemberId> = (self.peers.keys())
                    .filter(|id| !self.members.contains(id))
                    .cloned()
                    .collect();
                for id in gone {
                    self.close(&id);
                }
            }
            CallEvent::Back => {
                for id in self.peers.keys().cloned().collect::<Vec<_>>() {
                    self.resend(&id);
                }
            }
            CallEvent::Signal { from, data } => self.signal(from, data).await,
            CallEvent::Muted(muted) => {
                self.muted = muted;
                if let Some(mic) = &self.media.borrow().mic {
                    for t in mic.get_audio_tracks().iter() {
                        t.unchecked_into::<MediaStreamTrack>().set_enabled(!muted);
                    }
                }
                self.tune_all();
            }
            CallEvent::Gains(gains) => {
                self.gains = gains;
                for p in &self.playing {
                    self.apply(p);
                }
            }
            CallEvent::Quality(q) => {
                self.quality = q;
                self.media.borrow_mut().quality = q;
                self.tune_all();
            }
            CallEvent::MaxAll(on) => {
                self.max_all = on;
                self.tune_all();
            }
            CallEvent::HandOver => {} // one room at a time on the web
            CallEvent::Buffer(b) => {
                self.buffer = b;
                for peer in self.peers.values() {
                    for r in peer.pc.get_receivers().iter() {
                        self.hold(&r.unchecked_into());
                    }
                }
            }
        }
    }
}

fn warn(what: &str, e: &JsValue) {
    web_sys::console::warn_2(&what.into(), e);
}
