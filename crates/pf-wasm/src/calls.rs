//! Calls in the browser (ADR-012, ADR-021): what pf-rtc's `Calls` and pf-desktop's bridge do on desktop, on the
//! browser's own `RTCPeerConnection`. pf-core's [`CallEvent`]s in, the calls' signalling back as `Command::Signal`,
//! with the same rules (voice-call.md): only the lower member id starts a call, the starter's 10 s watchdog, pf-rtc's
//! Opus munge on both descriptions, a muted track sending nothing. Friends play on an `<audio>` each, or on the
//! iPhone through Web Audio (web.md "iPhone speaker"), at the gains the core worked out.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use pf_core::{AudioQuality, CallEvent, Clock, Command, Gains, UpLoss, VoiceBuffer, loss_hint};
use pf_proto::{IceCandidate, IceServer, MemberId, SessionDescription, Signal, StreamKind, StreamLabel};
use pf_rtc::{munge_opus, share_bitrate};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AnalyserNode, AudioContext, GainNode, HtmlAudioElement, MediaStream, MediaStreamAudioSourceNode, MediaStreamTrack,
    RtcConfiguration, RtcIceCandidateInit, RtcOfferOptions, RtcPeerConnection, RtcPeerConnectionIceEvent,
    RtcPeerConnectionState, RtcRtpEncodingParameters, RtcRtpReceiver, RtcRtpSender, RtcRtpTransceiver,
    RtcRtpTransceiverDirection, RtcSdpType, RtcSessionDescriptionInit, RtcSignalingState, RtcTrackEvent,
};

use crate::browser::WebClock;

/// A call that isn't connected this long after the starter made it is rebuilt from scratch (pf-rtc's `WATCHDOG`).
const WATCHDOG: Duration = Duration::from_secs(10);
/// The voice buffer's Smoothest, in ms (pf-rtc's `Buffer::Smoothest`): `jitterBufferTarget` on every receiver.
const SMOOTHEST_MS: f64 = 60.0;
/// How often the tiles' state (connected, speaking) is read.
/// How often each call's `getStats` is read (pf-rtc's `POLL`).
const STATS: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_millis(200);
/// A friend's audio level (0 to 1, linear) over this (about -34 dBFS, desktop's threshold) lights their ring.
const SPEAKING: f64 = 0.02;
/// A share's sound bitrate, as today's and pf-rtc's.
const SHARE_SOUND_BPS: u32 = 256_000;
/// The ring stays this long after the last loud sample.
const RING_HOLD_MS: f64 = 1000.0;

/// What the page holds of the call's media: the mic it opened in a tap, and how friends play.
#[derive(Default)]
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
    /// The mic's level meter (its own context, resumed in taps), made the first time the mixer asks.
    meter: Option<(AudioContext, AnalyserNode)>,
    /// Settings: the input and output device ids (empty: the browser's default).
    mic_id: String,
    sink: String,
    /// Our screen share while it's on, with its caps (width, height, fps) for the senders; friends' shares we receive.
    share: Option<(MediaStream, (u32, u32, u32))>,
    shares: HashMap<u32, MediaStream>,
    /// The To call strip's Trim in dB. Not 0: the mic goes through `trimmed` (a gain), else it is sent direct.
    trim_db: f64,
    trimmed: Option<(AudioContext, GainNode, MediaStreamTrack)>,
    /// The friends watching our share now (they said so), for the sharer's chips.
    watchers: Vec<u32>,
    /// Each connected friend's `(round trip ms, the loss they report on our audio 0 to 1)`, from `getStats` every [`STATS`].
    links: Vec<(u32, u32, f64)>,
    /// A friend keeps losing our audio (pf-core's rule) and the Audio quality the hint is for.
    losing: bool,
    quality: AudioQuality,
}

/// `setSinkId` on an `<audio>` or an `AudioContext` where the browser has it (Chrome, Edge; not Safari or Firefox's
/// context): those keep playing from the default device.
fn set_sink(target: &JsValue, id: &str) {
    let f = js_sys::Reflect::get(target, &"setSinkId".into()).ok();
    if let Some(f) = f.as_ref().and_then(|f| f.dyn_ref::<js_sys::Function>()) {
        // a refused sink (a stale id) leaves the default device; the rejection is dropped, not left unhandled
        if let Ok(p) = f.call1(target, &id.into())
            && let Some(p) = p.dyn_ref::<js_sys::Promise>()
        {
            let nothing = Closure::once(|_: JsValue| ());
            let _ = p.catch(&nothing);
            nothing.forget(); // it runs after this returns
        }
    }
}

/// The page's end: the mic, the speaker path and the audio's resume (`App`'s methods).
#[derive(Clone)]
pub(crate) struct Handle {
    media: Rc<RefCell<Media>>,
    tx: UnboundedSender<In>,
}

impl Handle {
    /// Opens the mic with today's voice mode processing; the calls send it from their next peer on. One already open
    /// and live (a switch of voice channel) is kept: the calls still send it.
    pub(crate) async fn open_mic(self) -> Result<(), JsValue> {
        if self.media.borrow().mic.as_ref().is_some_and(live) {
            return Ok(());
        }
        let stream = self.get_mic().await?;
        let mut media = self.media.borrow_mut();
        match media.mic.take() {
            // two joins raced: the first one's mic may already be on the calls
            Some(first) if live(&first) => {
                stop(&stream);
                media.mic = Some(first);
            }
            dead => {
                media.trimmed = None; // it listened to the old mic: the page sets Trim again
                if let Some(dead) = dead {
                    stop(&dead);
                }
                media.mic = Some(stream);
            }
        }
        Ok(())
    }

    /// The browser's mic with today's voice mode processing, from the chosen device.
    async fn get_mic(&self) -> Result<MediaStream, JsValue> {
        let constraints = js_sys::JSON::parse(
            r#"{"audio":{"channelCount":1,"sampleRate":48000,"echoCancellation":true,"noiseSuppression":true,"autoGainControl":true}}"#,
        )?;
        let mic_id = self.media.borrow().mic_id.clone();
        if !mic_id.is_empty() {
            // ideal, not exact: a device that was unplugged falls back to the default instead of failing the join
            let audio = js_sys::Reflect::get(&constraints, &"audio".into())?;
            let ideal = js_sys::Object::new();
            js_sys::Reflect::set(&ideal, &"ideal".into(), &mic_id.into())?;
            js_sys::Reflect::set(&audio, &"deviceId".into(), &ideal)?;
        }
        let devices = web_sys::window().ok_or("no window")?.navigator().media_devices()?;
        Ok(
            JsFuture::from(devices.get_user_media_with_constraints(constraints.unchecked_ref())?)
                .await?
                .unchecked_into(),
        )
    }

    /// Settings: the chosen mic, now. In a call the new one replaces the old on every call (`replaceTrack`, no
    /// renegotiation), keeping Mute and Trim: the Trim gain and the meter listen to the new mic. A refusal keeps the old.
    pub(crate) async fn switch_mic(self) -> Result<(), JsValue> {
        let Some(old) = self.media.borrow().mic.clone().filter(live) else {
            return Ok(()); // no call: the next join opens it
        };
        let stream = self.get_mic().await?;
        let enabled = old
            .get_audio_tracks()
            .get(0)
            .dyn_into::<MediaStreamTrack>()
            .is_ok_and(|t| t.enabled());
        for t in stream.get_audio_tracks().iter() {
            t.unchecked_into::<MediaStreamTrack>().set_enabled(enabled);
        }
        let mut m = self.media.borrow_mut();
        if !m.mic.as_ref().is_some_and(live) {
            stop(&stream); // left the call while the browser asked
            return Ok(());
        }
        if let Some((c, _)) = m.meter.take() {
            let _ = c.close(); // it listened to the old mic: made again on the next ask
        }
        if let Some((ctx, ..)) = m.trimmed.take() {
            let _ = ctx.close();
        }
        let db = m.trim_db;
        if let Some(old) = m.mic.replace(stream) {
            stop(&old);
        }
        drop(m);
        self.set_trim(db); // the gain graph again, on the new mic
        let _ = self.tx.send(In::Trim);
        Ok(())
    }

    /// Sends this camera stream (the page opened it: the dialog's preview is the one sent, so the camera opens once).
    /// One already on is swapped on every call (`replaceTrack`: no renegotiation, friends keep the tile).
    pub(crate) fn set_camera(&self, stream: MediaStream) {
        let old = self.media.borrow_mut().cam.replace(stream);
        let swap = old.is_some();
        if let Some(old) = old {
            stop(&old);
        }
        let _ = self.tx.send(if swap { In::CameraSwap } else { In::Camera });
    }

    /// Turns the camera off: the browser's light goes out, friends see it stop.
    pub(crate) fn close_camera(&self) {
        if let Some(cam) = self.media.borrow_mut().cam.take() {
            stop(&cam);
        }
        let _ = self.tx.send(In::Camera);
    }

    /// The packet-loss hint (pf-core's rule on `getStats`), if a friend keeps losing our audio.
    pub(crate) fn loss_hint(&self) -> Option<String> {
        let m = self.media.borrow();
        loss_hint(m.quality, m.losing)
    }

    /// `(member id, round trip ms, loss on our audio)` per connected friend.
    pub(crate) fn links(&self) -> Vec<(u32, u32, f64)> {
        self.media.borrow().links.clone()
    }

    /// The mic's peak and RMS right now, 0 to 1 each (0 with no mic), after the Trim: the mixer's meter and the auto
    /// level. Made on the first ask, so it needs a tap.
    pub(crate) fn mic_levels(&self) -> (f64, f64) {
        let mut m = self.media.borrow_mut();
        let Some(mic) = m.mic.clone().filter(live) else {
            return (0.0, 0.0);
        };
        if m.meter.is_none() {
            m.meter = (|| {
                let ctx = AudioContext::new().ok()?;
                let an = ctx.create_analyser().ok()?;
                an.set_fft_size(256); // a peak needs no more
                ctx.create_media_stream_source(&mic)
                    .ok()?
                    .connect_with_audio_node(&an)
                    .ok()?;
                Some((ctx, an))
            })();
        }
        let trim = if m.trimmed.is_some() {
            10f64.powf(m.trim_db / 20.0)
        } else {
            1.0
        };
        let Some((ctx, an)) = &m.meter else { return (0.0, 0.0) };
        if ctx.state() != web_sys::AudioContextState::Running {
            let _ = ctx.resume();
        }
        let mut buf = vec![0.0f32; an.fft_size() as usize];
        an.get_float_time_domain_data(&mut buf);
        let peak = f64::from(buf.iter().fold(0.0f32, |p, s| p.max(s.abs())));
        let rms = (buf.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / buf.len().max(1) as f64).sqrt();
        ((peak * trim).min(1.0), (rms * trim).min(1.0)) // post-trim, as the strip's meter
    }

    /// Asks the browser for a screen (`getDisplayMedia`; its picker and permission are the browser's), capped at `size`
    /// (width, height; 0 for the source's own) and `fps`, with its sound if `sound` and the browser offers it. It is sent
    /// to every friend who watches. `ended` runs when the browser's own Stop sharing ends it. Gives back whether a sound
    /// track came.
    pub(crate) async fn open_share(
        self,
        size: (u32, u32),
        fps: u32,
        sound: bool,
        ended: js_sys::Function,
    ) -> Result<bool, JsValue> {
        let video = if size.0 == 0 {
            format!(r#"{{"frameRate":{{"max":{fps}}}}}"#)
        } else {
            format!(
                r#"{{"width":{{"max":{}}},"height":{{"max":{}}},"frameRate":{{"max":{fps}}}}}"#,
                size.0, size.1
            )
        };
        // without these Chromium runs the computer sound through voice processing (mono, as voice-call.md says)
        let audio = if sound {
            r#"{"echoCancellation":false,"noiseSuppression":false,"autoGainControl":false}"#
        } else {
            "false"
        };
        let constraints = js_sys::JSON::parse(&format!(r#"{{"video":{video},"audio":{audio}}}"#))?;
        let devices = web_sys::window().ok_or("no window")?.navigator().media_devices()?;
        let get = js_sys::Reflect::get(&devices, &"getDisplayMedia".into())?;
        let get = get
            .dyn_into::<js_sys::Function>()
            .map_err(|_| "This browser can't share its screen.")?;
        let stream: MediaStream = JsFuture::from(js_sys::Promise::from(get.call1(&devices, &constraints)?))
            .await?
            .unchecked_into();
        let Ok(track) = stream.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>() else {
            stop(&stream);
            return Err("The browser gave no picture.".into());
        };
        let (media, tx) = (Rc::clone(&self.media), self.tx.clone());
        track.set_onended(Some(
            Closure::once_into_js(move || {
                media.borrow_mut().share = None;
                let _ = tx.send(In::Share);
                let _ = ended.call0(&JsValue::NULL);
            })
            .unchecked_ref(),
        ));
        let has_sound = stream.get_audio_tracks().length() > 0;
        if let Some((old, _)) = self.media.borrow_mut().share.replace((stream, (size.0, size.1, fps))) {
            stop(&old);
        }
        let _ = self.tx.send(In::Share);
        Ok(has_sound)
    }

    /// Stops our share: friends see it end.
    pub(crate) fn close_share(&self) {
        if let Some((share, _)) = self.media.borrow_mut().share.take() {
            stop(&share);
        }
        let _ = self.tx.send(In::Share);
    }

    /// Our share, for our own preview.
    pub(crate) fn my_share(&self) -> Option<MediaStream> {
        self.media.borrow().share.as_ref().map(|(s, _)| s.clone())
    }

    /// A friend's share we receive (their id), playing only once we watch it.
    pub(crate) fn share(&self, id: u32) -> Option<MediaStream> {
        self.media.borrow().shares.get(&id).cloned()
    }

    /// Watch or stop watching a friend's share: they send it to us only while we do.
    pub(crate) fn watch(&self, id: u32, on: bool) {
        let _ = self.tx.send(In::Watch(MemberId(id), on));
    }

    /// The friends (ids) watching our share now.
    pub(crate) fn watchers(&self) -> Vec<u32> {
        self.media.borrow().watchers.clone()
    }

    /// Sets the To call strip's Trim (dB, ±24): 0 sends the mic direct (no added delay), else through a gain.
    pub(crate) fn set_trim(&self, db: f64) {
        let mut m = self.media.borrow_mut();
        let before = m.trim_db != 0.0;
        m.trim_db = db.clamp(-24.0, 24.0);
        let gain = 10f32.powf(m.trim_db as f32 / 20.0);
        if let Some((ctx, g, _)) = &m.trimmed {
            // a short ramp, so dragging the fader doesn't click
            let _ = g.gain().set_target_at_time(gain, ctx.current_time(), 0.015);
            let _ = ctx.resume();
        } else if m.trim_db != 0.0
            && let Some(mic) = m.mic.clone().filter(live)
        {
            m.trimmed = (|| {
                let ctx = AudioContext::new().ok()?;
                let g = ctx.create_gain().ok()?;
                g.gain().set_value(gain);
                let dest = ctx.create_media_stream_destination().ok()?;
                ctx.create_media_stream_source(&mic)
                    .ok()?
                    .connect_with_audio_node(&g)
                    .ok()?;
                g.connect_with_audio_node(&dest).ok()?;
                let track = dest
                    .stream()
                    .get_audio_tracks()
                    .get(0)
                    .dyn_into::<MediaStreamTrack>()
                    .ok()?;
                let _ = ctx.resume();
                Some((ctx, g, track))
            })();
        }
        let flipped = before != (m.trim_db != 0.0);
        drop(m);
        if flipped {
            let _ = self.tx.send(In::Trim); // the slider fires often: the calls swap tracks only when the path changes
        }
    }

    /// Our camera, for our own tile.
    pub(crate) fn my_camera(&self) -> Option<MediaStream> {
        self.media.borrow().cam.clone()
    }

    /// A friend's camera, while it's on.
    pub(crate) fn camera(&self, id: u32) -> Option<MediaStream> {
        self.media.borrow().cams.get(&id).cloned()
    }

    /// The mixer is closed: the level meter's audio context sleeps until the mixer asks again.
    pub(crate) fn sleep_meter(&self) {
        if let Some((c, _)) = self.media.borrow_mut().meter.take() {
            let _ = c.close();
        }
    }

    /// Closes the mic (left voice): the browser's recording light goes out.
    pub(crate) fn close_mic(&self) {
        self.close_camera(); // the camera and a share are only for a call
        self.close_share();
        let mut m = self.media.borrow_mut();
        if let Some((c, _)) = m.meter.take() {
            let _ = c.close(); // it listened to this mic
        }
        if let Some((ctx, ..)) = m.trimmed.take() {
            let _ = ctx.close();
        }
        drop(m);
        if let Some(mic) = self.media.borrow_mut().mic.take() {
            stop(&mic);
        }
    }

    /// Plays friends through Web Audio (`true`: the iPhone's loudspeaker) or an `<audio>` each.
    pub(crate) fn set_speaker(&self, on: bool) {
        let mut m = self.media.borrow_mut();
        m.speaker = on;
        if on && m.actx.is_none() {
            m.actx = AudioContext::new().ok();
        }
        drop(m);
        let _ = self.tx.send(In::Speaker);
    }

    /// The microphone to use (settings; empty: the default): the next join opens it, and a call in progress switches now.
    pub(crate) async fn set_input(self, id: &str) -> Result<(), JsValue> {
        id.clone_into(&mut self.media.borrow_mut().mic_id);
        self.switch_mic().await
    }

    /// Where friends are heard (settings; empty: the default): what plays now moves, and what comes later starts there.
    pub(crate) fn set_output(&self, id: &str) {
        let mut m = self.media.borrow_mut();
        id.clone_into(&mut m.sink);
        if let Some(actx) = &m.actx {
            set_sink(actx, id);
        }
        drop(m);
        let _ = self.tx.send(In::Speaker); // the streams start again on the new sink
    }

    /// Called in every tap: starts the speaker path's sound.
    pub(crate) fn resume_audio(&self) {
        if let Some(actx) = &self.media.borrow().actx {
            let _ = actx.resume();
        }
    }
}

/// A mic whose track still records (not unplugged, revoked or taken by a phone call).
fn live(stream: &MediaStream) -> bool {
    (stream.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>())
        .is_ok_and(|t| t.ready_state() == web_sys::MediaStreamTrackState::Live)
}

fn stop(stream: &MediaStream) {
    for t in stream.get_tracks().iter() {
        t.unchecked_into::<MediaStreamTrack>().stop();
    }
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
            In::Stats => self.poll_stats(),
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
                    if let (Some(sender), Some(track)) = (&peer.voice, &track) {
                        let swap = JsFuture::from(sender.replace_track(Some(track)));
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
                // calls, so working ones stay up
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

    /// The track the calls send as our voice: the mic, or its Trim gain's output.
    fn sent_track(&self) -> Option<MediaStreamTrack> {
        let m = self.media.borrow();
        if let Some((_, _, t)) = m.trimmed.as_ref().filter(|_| m.trim_db != 0.0) {
            return Some(t.clone());
        }
        m.mic.as_ref()?.get_audio_tracks().get(0).dyn_into().ok()
    }

    /// Makes our end of a call: as its starter (the lower id), or for a friend's offer.
    fn open(&mut self, id: &MemberId) {
        let Some(me) = &self.me else { return };
        self.generation += 1;
        let generation = self.generation;
        let polite = me > id;
        let config: RtcConfiguration = js_sys::Object::new().unchecked_into();
        if let Ok(Ok(ice)) = serde_json::to_string(&self.ice).map(|j| js_sys::JSON::parse(&j)) {
            config.set_ice_servers(&ice);
        }
        let pc = match RtcPeerConnection::new_with_configuration(&config) {
            Ok(pc) => pc,
            Err(e) => return warn(&format!("call to {}", id.0), &e),
        };
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_candidate = Handler::new(move |e: JsValue| {
            let Some(c) = e.unchecked_into::<RtcPeerConnectionIceEvent>().candidate() else {
                return; // gathering done
            };
            let json = js_sys::JSON::stringify(&c.to_json()).ok().and_then(|s| s.as_string());
            if let Some(c) = json.and_then(|j| serde_json::from_str(&j).ok()) {
                let _ = tx.send(In::Candidate(i.clone(), generation, c));
            }
        });
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_state = Handler::new(move |_| {
            let _ = tx.send(In::State(i.clone(), generation));
        });
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_track = Handler::new(move |e: JsValue| {
            let _ = tx.send(In::Track(i.clone(), generation, e.unchecked_into()));
        });
        pc.set_onicecandidate(Some(on_candidate.as_ref().unchecked_ref()));
        pc.set_onconnectionstatechange(Some(on_state.as_ref().unchecked_ref()));
        pc.set_ontrack(Some(on_track.as_ref().unchecked_ref()));
        let sent = self.sent_track();
        let voice = self.media.borrow().mic.as_ref().and_then(|mic| {
            let raw = mic.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>().ok()?;
            raw.set_enabled(!self.muted); // a mic opened after Mute (a reload's rejoin)
            Some(pc.add_track_0(sent.as_ref().unwrap_or(&raw), mic))
        });
        if !polite {
            let (tx, i) = (self.tx.clone(), id.clone());
            spawn_local(async move {
                WebClock.sleep(WATCHDOG).await;
                let _ = tx.send(In::Watchdog(i, generation));
            });
        }
        self.peers.insert(
            id.clone(),
            Peer {
                pc,
                generation,
                polite,
                ignore_offer: false,
                connected: false,
                voice,
                cam_out: None,
                pending: false,
                cam_in: None,
                share_out: Vec::new(),
                share_in: None,
                watched: None,
                kinds: Vec::new(),
                up: UpLoss::default(),
                rtt_ms: 0,
                _handlers: [on_candidate, on_state, on_track],
            },
        );
        let cam = self.media.borrow().cam.clone();
        if cam.is_some() {
            self.attach_camera(id, cam.as_ref());
        }
        let share = self.media.borrow().share.as_ref().map(|(s, _)| s.clone());
        if share.is_some() {
            self.attach_share(id, share.as_ref());
        }
    }

    /// Tells the core who is connected, speaking and sending a camera, an instrument or a share (sorted), when any changed.
    /// Reads each connected call's `getStats`: the round trip and the loss its receiver reports on our audio.
    /// What the page reads: the hint only while we send (a muted mic's last report is stale) and only for friends still here.
    fn refresh_links(&self) {
        let mut m = self.media.borrow_mut();
        m.losing = !self.muted && self.peers.values().any(|p| p.up.losing());
        m.links = self.peers.iter().map(|(id, p)| (id.0, p.rtt_ms, p.up.last())).collect();
    }

    fn poll_stats(&self) {
        self.refresh_links(); // friends who left, and a mute, show within a poll
        for (id, peer) in &self.peers {
            if peer.pc.connection_state() != RtcPeerConnectionState::Connected {
                continue;
            }
            let (tx, id, generation, report) = (self.tx.clone(), id.clone(), peer.generation, peer.pc.get_stats());
            spawn_local(async move {
                let Ok(report) = JsFuture::from(report).await else {
                    return;
                };
                let (mut rtt, mut lost) = (0.0f64, 0.0f64);
                // the report is map-like: `[key, stats]` entries; the receiver's view of our audio is `remote-inbound-rtp`
                if let Ok(Some(entries)) = js_sys::try_iter(&report) {
                    for entry in entries.flatten() {
                        let stats = js_sys::Reflect::get_u32(&entry, 1).unwrap_or(JsValue::UNDEFINED);
                        let field = |k: &str| js_sys::Reflect::get(&stats, &k.into()).ok();
                        let is = |k: &str, v: &str| field(k).and_then(|x| x.as_string()).as_deref() == Some(v);
                        if is("type", "remote-inbound-rtp") && is("kind", "audio") {
                            lost = lost.max(field("fractionLost").and_then(|x| x.as_f64()).unwrap_or(0.0));
                            rtt = rtt.max(field("roundTripTime").and_then(|x| x.as_f64()).unwrap_or(0.0));
                        }
                    }
                }
                let _ = tx.send(In::Link(id, generation, (rtt * 1000.0).round() as u32, lost));
            });
        }
    }

    fn report(&mut self) {
        let mut now: [Vec<MemberId>; 5] = Default::default();
        let at = js_sys::Date::now();
        let (mut cams, mut shares, mut ended) = (HashMap::new(), HashMap::new(), Vec::new());
        let receiving = |t: &RtcRtpTransceiver| {
            matches!(
                t.current_direction(),
                Some(RtcRtpTransceiverDirection::Recvonly | RtcRtpTransceiverDirection::Sendrecv)
            )
        };
        for (id, peer) in &self.peers {
            if peer.pc.connection_state() != RtcPeerConnectionState::Connected {
                continue;
            }
            now[0].push(id.clone());
            if peer.pc.get_receivers().iter().any(|r| speaking(&r.unchecked_into())) {
                self.loud.insert(id.clone(), at);
            }
            if peer.kinds.contains(&Kind::Instrument) {
                now[3].push(id.clone());
            }
            if self.loud.get(id).is_some_and(|t| at - t < RING_HOLD_MS) {
                now[1].push(id.clone());
            }
            // a camera or share whose sender stopped is renegotiated to a direction we no longer receive
            if let Some((stream, t)) = &peer.cam_in
                && receiving(t)
            {
                now[2].push(id.clone());
                cams.insert(id.0, stream.clone());
            }
            if let Some((stream, t)) = &peer.share_in {
                // no direction yet: the answer isn't applied, so it isn't over
                if receiving(t) {
                    now[4].push(id.clone());
                    shares.insert(id.0, stream.clone());
                } else if t.current_direction().is_some() {
                    ended.push(id.clone());
                }
            }
        }
        for id in ended {
            // the share's sound ends with it; the next share asks to be watched again
            self.watching.remove(&id);
            self.playing.retain(|p| !(p.from == id && p.kind == Kind::Share));
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.share_in = None;
                peer.kinds.retain(|k| *k != Kind::Share);
            }
        }
        for v in &mut now {
            v.sort();
        }
        let mut media = self.media.borrow_mut();
        (media.cams, media.shares) = (cams, shares);
        drop(media);
        if now != self.shown {
            self.shown.clone_from(&now);
            let [up, speaking, cameras, instruments, shares] = now;
            let _ = self.commands.send(Command::CallState {
                up,
                speaking,
                cameras,
                instruments,
                shares,
            });
        }
    }

    /// Our share started or ended: every call sends it (the watching ones carry it) or stops sending it.
    async fn send_share(&mut self) {
        let share = self.media.borrow().share.as_ref().map(|(s, _)| s.clone());
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.attach_share(&id, share.as_ref());
            self.offer(&id, false).await;
        }
    }

    /// Tells the page who watches our share (those who said so while we send one).
    fn publish_watchers(&self) {
        let mut on: Vec<u32> = (self.peers.iter())
            .filter(|(_, p)| p.watched == Some(true) && !p.share_out.is_empty())
            .map(|(id, _)| id.0)
            .collect();
        on.sort_unstable();
        self.media.borrow_mut().watchers = on;
    }

    fn attach_share(&mut self, id: &MemberId, share: Option<&MediaStream>) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        match (share, peer.share_out.is_empty()) {
            (Some(stream), true) => {
                peer.watched = None; // a new share: the last one's watchers say again
                peer.share_out = (stream.get_tracks().iter())
                    .map(|t| peer.pc.add_track_0(&t.unchecked_into(), stream))
                    .collect();
            }
            (None, false) => {
                for sender in peer.share_out.drain(..) {
                    peer.pc.remove_track(&sender);
                }
            }
            _ => {}
        }
        self.publish_watchers();
    }

    /// Our camera came on or went off: every call sends it (labelled first) or stops sending it.
    async fn send_camera(&mut self) {
        let cam = self.media.borrow().cam.clone();
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.attach_camera(&id, cam.as_ref());
            self.offer(&id, false).await;
        }
    }

    /// A new camera replaces the track on every sender, in place.
    fn swap_camera(&self) {
        let Some(track) = self
            .media
            .borrow()
            .cam
            .as_ref()
            .and_then(|s| s.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>().ok())
        else {
            return;
        };
        for peer in self.peers.values() {
            if let Some(sender) = &peer.cam_out {
                let swap = JsFuture::from(sender.replace_track(Some(&track)));
                spawn_local(async move {
                    let _ = swap.await;
                });
            }
        }
    }

    fn attach_camera(&mut self, id: &MemberId, cam: Option<&MediaStream>) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        match (cam, peer.cam_out.take()) {
            (Some(stream), None) => {
                let Ok(track) = stream.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>() else {
                    return;
                };
                peer.cam_out = Some(peer.pc.add_track_0(&track, stream));
                let label = StreamLabel {
                    stream: stream.id(),
                    kind: StreamKind::Camera,
                };
                self.send(id, Signal::Label { label });
            }
            (None, Some(sender)) => peer.pc.remove_track(&sender),
            (_, kept) => peer.cam_out = kept,
        }
    }

    fn close(&mut self, id: &MemberId) {
        self.peers.remove(id);
        self.publish_watchers();
        self.playing.retain(|p| p.from != *id);
        self.labels.remove(id); // a rebuilt call labels again before its offer
        self.cam_labels.remove(id);
        self.watching.remove(id);
        self.loud.remove(id);
    }

    fn current(&self, id: &MemberId, generation: u64) -> Option<&Peer> {
        self.peers.get(id).filter(|p| p.generation == generation)
    }

    fn send(&self, to: &MemberId, data: Signal) {
        let _ = self.commands.send(Command::Signal { to: to.clone(), data });
    }

    async fn signal(&mut self, from: MemberId, data: Signal) {
        match data {
            Signal::Reset { reset: true } => self.close(&from), // the starter rebuilds; we wait for its new offer
            // the wire's `guitar` is the instrument track (today's app's word); a camera's label waits for video
            Signal::Label { label } => {
                if self.members.contains(&from) {
                    match label.kind {
                        StreamKind::Guitar => self.labels.insert(from, label.stream),
                        StreamKind::Camera => self.cam_labels.insert(from, label.stream),
                    };
                }
            }
            Signal::Description { description } => self.description(from, description).await,
            Signal::Candidate { candidate } => {
                let Some(peer) = self.peers.get(&from) else { return };
                let Ok(Ok(init)) = serde_json::to_string(&candidate).map(|j| js_sys::JSON::parse(&j)) else {
                    return;
                };
                let added = peer.pc.add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(
                    init.unchecked_ref::<RtcIceCandidateInit>(),
                ));
                if let Err(e) = JsFuture::from(added).await
                    && let Some(peer) = self.peers.get(&from)
                    && !peer.ignore_offer
                {
                    warn(&format!("candidate from {}", from.0), &e);
                }
            }
            Signal::Watch { watch } => {
                if let Some(peer) = self.peers.get_mut(&from) {
                    peer.watched = Some(watch);
                }
                self.publish_watchers();
                if let Some(peer) = self.peers.get(&from) {
                    self.tune(peer);
                }
            }
            // a file transfer: not calls
            Signal::Reset { .. } | Signal::File { .. } => {}
        }
    }

    async fn description(&mut self, from: MemberId, description: SessionDescription) {
        let kind = match description.kind.as_str() {
            "offer" => RtcSdpType::Offer,
            "answer" => RtcSdpType::Answer,
            _ => return,
        };
        if !self.peers.contains_key(&from) {
            // only an offer from someone in our voice channel starts our end (anyone else could get our mic)
            if kind != RtcSdpType::Offer || !self.members.contains(&from) {
                return;
            }
            self.open(&from);
        }
        let Some(peer) = self.peers.get_mut(&from) else { return };
        let collision = kind == RtcSdpType::Offer && peer.pc.signaling_state() != RtcSignalingState::Stable;
        peer.ignore_offer = !peer.polite && collision;
        if peer.ignore_offer {
            return;
        }
        // the polite side's own offer is rolled back by the browser (implicit rollback)
        let pc = peer.pc.clone();
        let remote = RtcSessionDescriptionInit::new(kind);
        remote.set_sdp(&munge_opus(&description.sdp));
        if let Err(e) = JsFuture::from(pc.set_remote_description(&remote)).await {
            return warn(&format!("signal from {}", from.0), &e);
        }
        if kind == RtcSdpType::Offer {
            match answer(&pc).await {
                Ok(sdp) => self.send(&from, described("answer", sdp)),
                Err(e) => warn(&format!("answer to {}", from.0), &e),
            }
        }
        if let Some(peer) = self.peers.get(&from) {
            self.tune(peer);
        }
        self.negotiate(&from, false).await; // what was added while that exchange ran
        if self
            .peers
            .get_mut(&from)
            .is_some_and(|p| std::mem::take(&mut p.pending))
        {
            self.offer(&from, false).await;
        }
    }

    /// Offers what isn't negotiated yet (or new ICE credentials, for a restart). The answering side never starts the
    /// first offer: `open` only adds its track, and its answer carries it.
    async fn negotiate(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get(id) else { return };
        let pc = peer.pc.clone();
        let negotiated = pc
            .get_transceivers()
            .iter()
            .all(|t| t.unchecked_into::<RtcRtpTransceiver>().mid().is_some());
        if !restart && negotiated {
            return;
        }
        self.offer(id, restart).await;
    }

    /// Offers now, whatever is negotiated (a removed track changes a direction, not the transceivers).
    async fn offer(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        let pc = peer.pc.clone();
        if pc.signaling_state() != RtcSignalingState::Stable {
            peer.pending = true;
            return;
        }
        let options = RtcOfferOptions::new();
        options.set_ice_restart(restart);
        let made = async {
            let offer = JsFuture::from(pc.create_offer_with_rtc_offer_options(&options)).await?;
            set_local(&pc, RtcSdpType::Offer, &offer).await
        };
        match made.await {
            Ok(sdp) => self.send(id, described("offer", sdp)),
            Err(e) => warn(&format!("offer to {}", id.0), &e),
        }
    }

    async fn state(&mut self, id: MemberId, generation: u64) {
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        match peer.pc.connection_state() {
            RtcPeerConnectionState::Connected => {
                peer.connected = true;
                if let Some(peer) = self.peers.get(&id) {
                    self.tune(peer);
                }
            }
            // the starter restarts ICE (the polite side waits for its offer, as with any offer)
            RtcPeerConnectionState::Failed if !peer.polite => self.negotiate(&id, true).await,
            _ => {}
        }
    }

    fn track(&mut self, id: MemberId, generation: u64, event: &RtcTrackEvent) {
        let Some(stream) = event.streams().get(0).dyn_into::<MediaStream>().ok() else {
            return;
        };
        if event.track().kind() == "video" {
            // a labelled camera; any other video is a screen share, which the sharer sends once we say we watch
            let camera = self.cam_labels.get(&id) == Some(&stream.id());
            let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
                return;
            };
            if camera {
                peer.cam_in = Some((stream, event.transceiver()));
            } else {
                peer.share_in = Some((stream, event.transceiver()));
                let watch = self.watching.contains(&id);
                self.send(&id, Signal::Watch { watch });
            }
            return;
        }
        let kind = match self.labels.get(&id) {
            Some(l) if *l == stream.id() => Kind::Instrument,
            _ if stream.get_video_tracks().length() > 0 => Kind::Share,
            _ => Kind::Voice,
        };
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        // one voice and one instrument per friend
        if peer.kinds.contains(&kind) {
            return;
        }
        peer.kinds.push(kind);
        self.hold(&event.receiver());
        self.play(id, kind, stream);
    }

    /// Plays a friend's track: through Web Audio on the speaker path, else an `<audio>`, at their gain.
    fn play(&mut self, from: MemberId, kind: Kind, stream: MediaStream) {
        let graph = {
            let media = self.media.borrow();
            media.actx.as_ref().filter(|_| media.speaker).and_then(|actx| {
                let src = actx.create_media_stream_source(&stream).ok()?;
                let gain = actx.create_gain().ok()?;
                src.connect_with_audio_node(&gain).ok()?;
                gain.connect_with_audio_node(&actx.destination()).ok()?;
                Some(Out::Graph(src, gain))
            })
        };
        let out = graph.or_else(|| {
            let audio = HtmlAudioElement::new().ok()?;
            audio.set_autoplay(true);
            audio.set_src_object(Some(&stream));
            let sink = self.media.borrow().sink.clone();
            if !sink.is_empty() {
                set_sink(&audio, &sink);
            }
            web_sys::window()?.document()?.body()?.append_child(&audio).ok()?;
            Some(Out::Element(audio))
        });
        let Some(out) = out else {
            return warn("can't play a friend", &JsValue::NULL);
        };
        let playing = Playing {
            from,
            kind,
            stream,
            out,
        };
        self.apply(&playing);
        self.playing.push(playing);
    }

    fn apply(&self, p: &Playing) {
        let g = self.gains.get(&p.from).copied().unwrap_or(Gains::UNITY);
        let v = match p.kind {
            Kind::Voice => g.voice,
            Kind::Instrument => g.instrument,
            Kind::Share => g.share,
        };
        match &p.out {
            // shortcut: iOS ignores <audio>.volume, so the iPhone's earpiece path is mute-only; route it through a
            // GainNode too if iPhone users ask
            Out::Element(a) => {
                a.set_volume(f64::from(v));
                a.set_muted(v == 0.0);
            }
            Out::Graph(_, gain) => gain.gain().set_value(v),
        }
    }

    fn hold(&self, receiver: &RtcRtpReceiver) {
        let ms = match self.buffer {
            VoiceBuffer::Lowest => JsValue::NULL,
            VoiceBuffer::Smoothest => SMOOTHEST_MS.into(),
        };
        // an unstable web-sys API: set as a property (a browser without it ignores it)
        let _ = js_sys::Reflect::set(receiver, &"jitterBufferTarget".into(), &ms);
    }

    fn tune_all(&self) {
        for peer in self.peers.values() {
            self.tune(peer);
        }
    }

    /// Sets the voice track's rate, and turns it off while muted; only takes once negotiated, so it's called on every
    /// change. A share's senders get its rate, maintain-resolution (other modes started at ~417x269 and climbed back
    /// very slowly: voice-call.md) and are off for a friend who doesn't watch.
    fn tune(&self, peer: &Peer) {
        if let Some(sender) = &peer.voice {
            adjust(sender, |e, _| {
                e.set_max_bitrate(voice_bps(self.quality, self.max_all));
                e.set_active(!self.muted);
            });
        }
        let caps = self.media.borrow().share.as_ref().map(|(_, c)| *c);
        let watched = peer.watched != Some(false);
        for sender in &peer.share_out {
            let video = sender.track().is_some_and(|t| t.kind() == "video");
            adjust(sender, |e, params| {
                e.set_active(watched);
                if !video {
                    return e.set_max_bitrate(SHARE_SOUND_BPS);
                }
                let (w, h, fps) = caps.unwrap_or((1920, 1080, 60));
                let (w, h) = if w == 0 { (2560, 1440) } else { (w, h) };
                e.set_max_bitrate(share_bitrate(w, h, fps) as u32);
                let _ = js_sys::Reflect::set(params, &"degradationPreference".into(), &"maintain-resolution".into());
            });
        }
    }
}

/// Changes a sender's first encoding (and the parameters it sits in), when it has one.
fn adjust(sender: &RtcRtpSender, change: impl FnOnce(&RtcRtpEncodingParameters, &JsValue)) {
    let params = sender.get_parameters();
    // a dictionary: no class for dyn_into to check against
    let Some(encoding) = params
        .get_encodings()
        .map(|e| e.get(0))
        .filter(JsValue::is_object)
        .map(JsCast::unchecked_into::<RtcRtpEncodingParameters>)
    else {
        return;
    };
    change(&encoding, &params);
    let set = sender.set_parameters_with_parameters(&params);
    spawn_local(async move {
        let _ = JsFuture::from(set).await; // refused mid-negotiation: the next tune sets it
    });
}

/// Whether a receiver's newest audio source is loud enough (an unstable web-sys API: read as properties; a browser
/// without it never lights a ring).
fn speaking(receiver: &RtcRtpReceiver) -> bool {
    let get = |o: &JsValue, k: &str| js_sys::Reflect::get(o, &k.into()).ok();
    let Some(sources) = js_sys::Reflect::apply(
        &get(receiver, "getSynchronizationSources")
            .unwrap_or_default()
            .unchecked_into::<js_sys::Function>(),
        receiver,
        &js_sys::Array::new(),
    )
    .ok() else {
        return false;
    };
    let src = js_sys::Array::from(&sources).get(0);
    get(&src, "audioLevel")
        .and_then(|l| l.as_f64())
        .is_some_and(|l| l > SPEAKING)
}

/// pf-rtc's `Quality::voice_bps` in voice mode, or at the music rate with Max everything (`instrument_bps`).
fn voice_bps(q: AudioQuality, max_all: bool) -> u32 {
    match (q, max_all) {
        (AudioQuality::Max, false) | (AudioQuality::DataSaver, true) => 128_000,
        (AudioQuality::High, false) => 96_000,
        (AudioQuality::DataSaver, false) => 64_000,
        (AudioQuality::Max, true) => 510_000,
        (AudioQuality::High, true) => 320_000,
    }
}

async fn answer(pc: &RtcPeerConnection) -> Result<String, JsValue> {
    let answer = JsFuture::from(pc.create_answer()).await?;
    set_local(pc, RtcSdpType::Answer, &answer).await
}

/// Our own description goes munged too: a Chromium listener decodes stereo only when it says stereo=1.
async fn set_local(pc: &RtcPeerConnection, kind: RtcSdpType, made: &JsValue) -> Result<String, JsValue> {
    let plain = js_sys::Reflect::get(made, &"sdp".into())?
        .as_string()
        .unwrap_or_default();
    let sdp = munge_opus(&plain);
    let munged = RtcSessionDescriptionInit::new(kind);
    munged.set_sdp(&sdp);
    if let Err(e) = JsFuture::from(pc.set_local_description(&munged)).await {
        // as today: a refused edit still gets a call, in mono
        warn("stereo SDP refused", &e);
        let plain_init = RtcSessionDescriptionInit::new(kind);
        plain_init.set_sdp(&plain);
        JsFuture::from(pc.set_local_description(&plain_init)).await?;
        return Ok(plain);
    }
    Ok(sdp)
}

fn described(kind: &str, sdp: String) -> Signal {
    Signal::Description {
        description: SessionDescription {
            kind: kind.to_owned(),
            sdp,
        },
    }
}

fn warn(what: &str, e: &JsValue) {
    web_sys::console::warn_2(&what.into(), e);
}
