//! Calls end to end (#978): pf-core's call events drive pf-rtc's `Calls`, whose audio crosses pf-engine's shared
//! memory. The engine's call bus is what we send; each friend's received track gets one of the engine's friend
//! slots, played on its output (ASIO and exclusive mode too) at the gain pf-core worked out. Every slot's peak
//! makes the speaking ring.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::views::ears::{FLOOR_DB, Track};
use pf_core::{AudioQuality, CallEvent, Command, Gains, VoiceBuffer};
use pf_engine::{
    BackendKind, CallReader, Client, Config as EngineConfig, DeviceSpec, EngineEvent, FRIENDS, FriendWriter, Friends,
    InputSpec, Kind, MixSpec, Notice, Request, Sound, StripSpec, Voices,
};
use pf_proto::{ClientMsg, MemberId};
use pf_rtc::{Buffer, Calls, Config, Input, Link, Mode, Output, Quality, SAMPLES, Sink, Source, TrackKind};
use tokio::sync::{mpsc, watch};

// the engine reads friends' rings as pf-rtc's `Incoming` does, which the call's steering assumes
const _: () = {
    assert!(pf_engine::PRIME_FRAMES == pf_rtc::TARGET);
    assert!(pf_engine::STALL_FRAMES == pf_rtc::STALL);
    assert!(pf_engine::FRIEND_RING >= pf_rtc::RING);
};

/// A peak over this (8 of 128, about −24 dBFS, as today) lights someone's speaking ring.
const SPEAKING: f32 = 8.0 / 128.0;
/// How long the ring stays lit after the last loud peak.
const HOLD: Duration = Duration::from_millis(300);
/// How often the peaks are read: the meters' 30 Hz (ADR-026).
const METER: Duration = Duration::from_millis(33);

/// The level of each friend's voice and instrument as they send it (before our fader), in dB down to the meters'
/// floor. An Instrument key: that friend sends an instrument track, silent or not.
pub type FriendLevels = BTreeMap<(MemberId, Track), f32>;

/// The engine binary beside ours (`pf-engine.exe` on Windows).
#[must_use]
pub fn engine_exe() -> PathBuf {
    let name = if cfg!(windows) { "pf-engine.exe" } else { "pf-engine" };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// An engine of its own on the null device (no hardware, no sound), one strip (input 1, mono, onto the call bus):
/// for tests. The app runs calls on its one engine (`mixer::engine::Engine::start`), whose device the mixer opens.
pub fn start_engine(exe: PathBuf, state_dir: &Path) -> Result<Client, pf_engine::Error> {
    let (client, notices) = Client::start(EngineConfig {
        exe,
        state_dir: state_dir.to_path_buf(),
        args: Vec::new(),
    })?;
    client.send(&Request::Strips {
        strips: vec![StripSpec {
            id: 0,
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots: Vec::new(),
            instrument: false, // the voice: the call bus
            gate: None,
        }],
    });
    client.send(&Request::Open { device: null_device() });
    std::thread::Builder::new()
        .name("pf-engine-notices".into())
        .spawn(move || {
            for notice in notices {
                match notice {
                    Notice::Engine(EngineEvent::Failed { what, reason, .. }) => {
                        tracing::warn!("engine: {what} failed: {reason}");
                    }
                    other => tracing::debug!("engine: {other:?}"),
                }
            }
        })?;
    Ok(client)
}

/// The null device the tests and test copies run on: its input 1 is a 440 Hz tone.
#[must_use]
pub fn null_device() -> DeviceSpec {
    DeviceSpec {
        backend: BackendKind::Null,
        id: "null".into(),
        sample_rate: 48_000,
        buffer: 128,
        inputs: 2,
        outputs: 2,
    }
}

/// One of the engine's rings (a fake one in tests).
trait Ring: Send {
    fn available(&self) -> usize;
    fn read(&mut self, out: &mut [f32]) -> usize;
}

impl Ring for CallReader {
    fn available(&self) -> usize {
        Self::available(self)
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        Self::read(self, out)
    }
}

/// The engine's call bus as what a call sends. Shared, so calls restarted for another room read the same ring, and
/// a riff recording copies it (the engine's callback never sees the lock).
#[derive(Clone)]
struct Bus {
    tap: Arc<Mutex<Tap>>,
    /// Muted or deafened, as the calls are told: a riff's copy is silent from then on.
    muted: Arc<AtomicBool>,
}

struct Tap {
    reader: Box<dyn Ring>,
    /// What went out while a riff records.
    copy: Option<Vec<f32>>,
    /// Calls that read this ring now ([`InCall`]); with none, a recording reads it itself.
    calls: usize,
    /// When the last one let go.
    left: Option<Instant>,
}

/// After a call, the mic may still hold a friend's last words with nothing to cancel them: a riff is silent this
/// long (a Bluetooth speaker plays a good part of a second late).
const ECHO_TAIL: Duration = Duration::from_secs(1);

impl Bus {
    fn new(reader: impl Ring + 'static, muted: Arc<AtomicBool>) -> Self {
        Self {
            tap: Arc::new(Mutex::new(Tap {
                reader: Box::new(reader),
                copy: None,
                calls: 0,
                left: None,
            })),
            muted,
        }
    }

    /// Drops what waited in the ring while nobody read it.
    fn flush(&self) {
        let mut t = lock(&self.tap);
        let mut stale = [0.0; SAMPLES];
        while t.reader.read(&mut stale) > 0 {}
    }

    /// Starts copying (`true`) or stops.
    fn record(&self, on: bool) {
        let idle = lock(&self.tap).calls == 0;
        if on && idle {
            self.flush();
        }
        lock(&self.tap).copy = on.then(Vec::new);
    }

    /// What came since the last take, reading the ring when no call does.
    fn take(&self) -> Vec<f32> {
        let mut t = lock(&self.tap);
        let Tap {
            reader,
            copy,
            calls,
            left,
        } = &mut *t;
        let Some(copy) = copy else { return Vec::new() };
        if *calls == 0 {
            let silent = self.muted.load(Ordering::Relaxed) || left.is_some_and(|at| at.elapsed() < ECHO_TAIL);
            let mut chunk = [0.0; SAMPLES];
            loop {
                let n = reader.read(&mut chunk);
                if n == 0 {
                    break;
                }
                copy.extend(chunk[..n].iter().map(|s| if silent { 0.0 } else { *s }));
            }
        }
        std::mem::take(copy)
    }
}

/// A bus while a call reads it: a recording then gets only what the call sent, never the ring (which can hold
/// friends' voices from the speakers, not yet cancelled).
struct InCall(Bus);

impl InCall {
    fn new(bus: Bus) -> Self {
        lock(&bus.tap).calls += 1;
        Self(bus)
    }
}

impl Drop for InCall {
    fn drop(&mut self) {
        let mut t = lock(&self.0.tap);
        t.calls -= 1;
        t.left = Some(Instant::now());
    }
}

impl Source for InCall {
    fn read_frame(&mut self, out: &mut [f32; SAMPLES]) -> bool {
        let mut t = lock(&self.0.tap);
        t.reader.available() >= SAMPLES && t.reader.read(out) == SAMPLES
    }

    fn sent(&mut self, frame: &[i16; SAMPLES]) {
        let muted = self.0.muted.load(Ordering::Relaxed);
        if let Some(copy) = &mut lock(&self.0.tap).copy {
            copy.extend(frame.iter().map(|s| if muted { 0.0 } else { f32::from(*s) / 32_767.0 }));
        }
    }
}

/// What a riff records from: the voice track, and the instrument track while it sends.
#[derive(Clone)]
struct OurMix {
    voice: Bus,
    instrument: Option<Bus>,
    mixer: watch::Receiver<pf_core::MixerVm>,
}

/// Our mix as friends hear it, being recorded: 48 kHz interleaved stereo. Dropping it stops.
pub struct Recording {
    samples: Arc<Mutex<Vec<f32>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    hold: Hold,
}

impl Recording {
    /// Frames so far.
    #[must_use]
    pub fn frames(&self) -> usize {
        lock(&self.samples).len() / 2
    }

    /// The last 50 ms' peak, for the meter.
    #[must_use]
    pub fn level(&self) -> f32 {
        let s = lock(&self.samples);
        s[s.len().saturating_sub(4800)..]
            .iter()
            .fold(0.0, |p, v| p.max(v.abs()))
    }

    /// No more is recorded; [`Self::finish`] then waits for the thread.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Stops and hands the samples over.
    #[must_use]
    pub fn finish(mut self) -> Vec<f32> {
        self.end();
        std::mem::take(&mut *lock(&self.samples))
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
            self.hold.change(|h| h.cues = h.cues.saturating_sub(1));
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.end();
    }
}

/// Copies the mix until `stop`, on its own thread: the rings hold 170 ms, which a busy UI thread could miss.
fn record_mix(mix: &OurMix, samples: &Mutex<Vec<f32>>, stop: &AtomicBool) {
    mix.voice.record(true);
    if let Some(i) = &mix.instrument {
        i.record(true);
    }
    let mut instrument = VecDeque::<f32>::new();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        let mut voice = mix.voice.take();
        // taken after the voice, so it has at least as much
        if let Some(i) = &mix.instrument {
            let got = i.take();
            if mix.mixer.borrow().instrument_sends {
                instrument.extend(got);
            }
        }
        for v in &mut voice {
            *v = (*v + instrument.pop_front().unwrap_or(0.0)).clamp(-1.0, 1.0);
        }
        // shortcut: the two tracks line up to within a poll; 100 ms of slack, then the oldest goes
        instrument.drain(..instrument.len().saturating_sub(9600));
        lock(samples).extend(voice);
    }
    mix.voice.record(false);
    if let Some(i) = &mix.instrument {
        i.record(false);
    }
}

/// Who each friend slot plays: (member, track), set while its track runs.
type Owners = Arc<Mutex<[Option<(MemberId, TrackKind)>; FRIENDS]>>;

/// A friend's received track into its engine slot.
struct Slot {
    writer: FriendWriter,
    owners: Owners,
}

impl Sink for Slot {
    fn filled(&self) -> usize {
        self.writer.queued()
    }

    fn write(&mut self, samples: &[f32]) -> bool {
        self.writer.write(samples)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // before the writer frees the slot, so a new claim's owner is never cleared
        lock(&self.owners)[self.writer.slot()] = None;
    }
}

/// Past [`FRIENDS`] tracks: heard by nobody.
struct Nowhere;

impl Sink for Nowhere {
    fn filled(&self) -> usize {
        0
    }

    fn write(&mut self, _: &[f32]) -> bool {
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What calls read of the engine, taken once from its client before it's shared.
pub struct Taps {
    bus: Option<CallReader>,
    /// The instrument track: the Low latency strips and the track bus (the backing track, the jam song).
    instrument: Option<CallReader>,
    reference: Option<CallReader>,
    friends: Friends,
    speakers: bool,
}

impl Taps {
    /// The call bus, what the output played (voice mode's echo reference) and the friends' slots. `speakers`: the
    /// engine plays out loud. Off (the null device: tests, `--mute-audio`) nothing can echo, so nothing is cancelled:
    /// with a reference, each copy's 440 Hz tone was the friend's tone's "echo" and the first to hear the other
    /// cancelled its own, leaving that direction silent (#1068). Its calls also stay on loopback (no firewall prompt).
    pub fn take(client: &mut Client, speakers: bool) -> Self {
        Self {
            bus: client.call_reader(),
            instrument: client.instrument_reader(),
            reference: if speakers { client.played_reader() } else { None },
            friends: client.friends(),
            speakers,
        }
    }

    /// Voice mode's echo cancelling on the null device too, its calls still on loopback: for tests.
    #[must_use]
    pub fn cancelling(mut self, client: &mut Client) -> Self {
        self.reference = client.played_reader();
        self
    }
}

/// What the UI reads of the calls.
#[derive(Clone)]
pub struct CallView {
    /// Who is talking now (us too).
    pub speaking: watch::Receiver<BTreeSet<MemberId>>,
    /// The friends' meters, at 30 Hz while anything sounds. Clone it for another window: the engine's peaks have this
    /// one reader.
    pub levels: watch::Receiver<FriendLevels>,
    /// Each friend's link, from the calls' stats; a friend without one has no call yet.
    pub links: watch::Receiver<BTreeMap<MemberId, Link>>,
    /// Sounds on the monitor pair: cues, the chat's sounds, riffs, the soundboard, file audio.
    pub cues: Cues,
}

/// How long the device stays held after a sound: a ring's next trill (every 3 s) or a quick second blip finds it open.
const CUE_LINGER: Duration = Duration::from_secs(5);

/// Holds the engine's device open (the mixer's `InCall`) while a call runs, a cue plays or a riff records, and
/// keeps macOS from napping the app for as long (`holding`).
#[derive(Clone)]
struct Hold(Arc<Mutex<Held>>);

struct Held {
    call: bool,
    cues: usize,
    tell: Box<dyn FnMut(bool) + Send>,
}

/// What `Hold` tells on each change: `begin`'s token lives while it holds.
fn holding<T: Send + 'static>(
    begin: impl Fn() -> T + Send + 'static,
    in_call: impl Fn(bool) + Send + 'static,
) -> Box<dyn FnMut(bool) + Send> {
    let mut awake = None;
    Box::new(move |on| {
        drop(std::mem::replace(&mut awake, on.then(&begin)));
        in_call(on);
    })
}

impl Hold {
    fn change(&self, f: impl FnOnce(&mut Held)) {
        let mut h = lock(&self.0);
        let was = h.call || h.cues > 0;
        f(&mut h);
        let now = h.call || h.cues > 0;
        if now != was {
            (h.tell)(now);
        }
    }
}

/// Sounds on the engine's monitor pair beside friends (pf-engine's `Voices`: cues, the chat's sounds, riffs, the
/// soundboard, file audio). Everything but `play` is the voices' own (stop, stop by kind, pause, seek, state).
#[derive(Clone)]
pub struct Cues {
    voices: Voices,
    hold: Hold,
    /// Sounds paused by `pause`: they let the device go until they play on.
    paused: Arc<Mutex<HashSet<Sound>>>,
    /// What a riff records; `None` when the call bus was taken.
    mix: Option<OurMix>,
}

impl Cues {
    /// Records our mix as friends hear it, in a call or not, holding the device open. `None` without a call bus.
    #[must_use]
    pub fn record(&self) -> Option<Recording> {
        let mix = self.mix.clone()?;
        let (samples, stop) = (Arc::<Mutex<Vec<f32>>>::default(), Arc::default());
        let (s, st) = (Arc::clone(&samples), Arc::clone(&stop));
        self.hold.change(|h| h.cues += 1);
        let thread = std::thread::Builder::new()
            .name("pf-riff-record".into())
            .spawn(move || record_mix(&mix, &s, &st));
        match thread {
            Ok(t) => Some(Recording {
                samples,
                stop,
                thread: Some(t),
                hold: self.hold.clone(),
            }),
            Err(e) => {
                tracing::warn!("riff: {e}");
                self.hold.change(|h| h.cues = h.cues.saturating_sub(1));
                None
            }
        }
    }

    /// The soundboard's volume (a gain), for what plays now and next.
    pub fn set_board_gain(&self, gain: f32) {
        self.voices.set_board_gain(gain);
    }

    /// Plays mono or stereo samples at 48 kHz once, opening the device for it out of a call until a while after it
    /// ends. `None` when no voice is free for it.
    pub fn play(&self, kind: Kind, channels: &[impl AsRef<[f32]>]) -> Option<Sound> {
        let sound = self.voices.play(kind, channels);
        if sound.is_some() {
            // its end lets go CUE_LINGER later, so this lands first even for a sound that ended at once
            self.hold.change(|h| h.cues += 1);
        } else {
            tracing::debug!("no voice free for a {kind:?}: skipped");
        }
        sound
    }

    /// Pauses a sound where it is, or plays it on; paused, it doesn't hold the device open.
    pub fn pause(&self, sound: Sound, paused: bool) {
        let mut set = lock(&self.paused);
        let changed = if paused {
            self.voices.state(sound).is_some() && set.insert(sound)
        } else {
            set.remove(&sound)
        };
        if changed {
            self.hold
                .change(|h| h.cues = if paused { h.cues.saturating_sub(1) } else { h.cues + 1 });
        }
        self.voices.pause(sound, paused);
    }
}

impl std::ops::Deref for Cues {
    type Target = Voices;

    fn deref(&self) -> &Voices {
        &self.voices
    }
}

/// Lets the device go `linger` after each sound ends (every play is held once, and ends once; a paused one let go
/// when it paused).
fn release_after(ended: &Receiver<Sound>, hold: &Hold, paused: &Mutex<HashSet<Sound>>, linger: Duration) {
    let mut due = VecDeque::<Instant>::new();
    loop {
        let next = match due.front() {
            None => ended.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(&at) => ended.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match next {
            Ok(sound) => {
                if !lock(paused).remove(&sound) {
                    due.push_back(Instant::now() + linger);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                due.pop_front();
                hold.change(|h| h.cues = h.cues.saturating_sub(1)); // a sound not played through this view
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Runs the calls on `runtime` until `events` ends: pf-core's events in, signalling back as commands. `in_call`
/// hears when a call starts and ends (it holds the engine's device open); `mixer` says when the instrument track
/// carries something.
#[allow(clippy::too_many_arguments, reason = "the calls' wiring, once, from main")]
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    events: mpsc::UnboundedReceiver<CallEvent>,
    commands: mpsc::UnboundedSender<Command>,
    (engine, taps): (Arc<Client>, Taps),
    in_call: impl Fn(bool) + Send + 'static,
    mode: Mode,
    media: crate::media::CallMedia,
    mixer: watch::Receiver<pf_core::MixerVm>,
) -> CallView {
    let (speaking_tx, speaking) = watch::channel(BTreeSet::new());
    let (levels_tx, levels) = watch::channel(FriendLevels::new());
    let (links_tx, links) = watch::channel(BTreeMap::new());
    let hold = Hold(Arc::new(Mutex::new(Held {
        call: false,
        cues: 0,
        tell: holding(|| pf_mac::Activity::begin("In a call"), in_call),
    })));
    let muted = Arc::<AtomicBool>::default();
    let bus = taps.bus.map(|r| Bus::new(r, Arc::clone(&muted)));
    let instrument = taps.instrument.map(|r| Bus::new(r, Arc::clone(&muted)));
    let cues = Cues {
        voices: engine.voices(),
        hold: hold.clone(),
        paused: Arc::default(),
        mix: bus.clone().map(|voice| OurMix {
            voice,
            instrument: instrument.clone(),
            mixer: mixer.clone(),
        }),
    };
    let (ended, lets_go, paused) = (cues.ended(), hold.clone(), Arc::clone(&cues.paused));
    if let Err(e) = std::thread::Builder::new()
        .name("pf-cues-hold".into())
        .spawn(move || release_after(&ended, &lets_go, &paused, CUE_LINGER))
    {
        tracing::warn!("cues: {e}"); // shortcut: without it, a sound keeps the device open until the app quits
    }
    let bridge = Bridge {
        friends: taps.friends,
        engine,
        bus,
        instrument,
        instrument_sends: false,
        instrument_added: false,
        reference: taps.reference.map(|r| Bus::new(r, Arc::default())),
        speakers: taps.speakers,
        hold,
        owners: Arc::new(Mutex::new(Default::default())),
        mode,
        calls: None,
        me: None,
        muted,
        gains: BTreeMap::new(),
        quality: Quality::Max,
        max_all: false,
        buffer: Buffer::Lowest,
        loud: BTreeMap::new(),
        speaking: speaking_tx,
        levels: levels_tx,
        links: links_tx,
        commands,
        media,
    };
    let guard = runtime.enter();
    tokio::spawn(bridge.run(events, mixer));
    drop(guard);
    CallView {
        speaking,
        levels,
        links,
        cues,
    }
}

/// Which of a friend's faders a track's level belongs to; a share has its own volume and no meter.
fn metered(kind: TrackKind) -> Option<Track> {
    match kind {
        TrackKind::Voice => Some(Track::Voice),
        TrackKind::Instrument => Some(Track::Instrument),
        TrackKind::Share => None,
    }
}

/// A peak in dB, from the meters' floor to 0.
fn db(peak: f32) -> f32 {
    (20.0 * peak.log10()).clamp(FLOOR_DB, 0.0) // log10(0) is −∞: the floor
}

#[allow(clippy::struct_excessive_bools, reason = "independent switches")]
struct Bridge {
    engine: Arc<Client>,
    hold: Hold,
    friends: Friends,
    bus: Option<Bus>,
    instrument: Option<Bus>,
    /// The instrument track carries something (the mixer's word), and the calls have it.
    instrument_sends: bool,
    instrument_added: bool,
    reference: Option<Bus>,
    /// A real device: off, a test copy on one computer, whose calls stay on loopback.
    speakers: bool,
    owners: Owners,
    mode: Mode,
    calls: Option<(Calls, mpsc::UnboundedReceiver<Output>, MemberId)>,
    me: Option<MemberId>,
    /// Muted or deafened; the buses share it, so a riff goes silent with the calls.
    muted: Arc<AtomicBool>,
    gains: BTreeMap<MemberId, Gains>,
    quality: Quality,
    max_all: bool,
    buffer: Buffer,
    /// When each one's peak was last loud.
    loud: BTreeMap<MemberId, Instant>,
    speaking: watch::Sender<BTreeSet<MemberId>>,
    levels: watch::Sender<FriendLevels>,
    links: watch::Sender<BTreeMap<MemberId, Link>>,
    commands: mpsc::UnboundedSender<Command>,
    /// Our share and camera in, friends' out (#1002).
    media: crate::media::CallMedia,
}

impl Bridge {
    async fn run(
        mut self,
        mut events: mpsc::UnboundedReceiver<CallEvent>,
        mut mixer: watch::Receiver<pf_core::MixerVm>,
    ) {
        let mut meter = tokio::time::interval(METER);
        let mut sending = self.media.sending();
        self.instrument_sends = mixer.borrow_and_update().instrument_sends;
        loop {
            let output = async {
                match &mut self.calls {
                    Some((_, out, ..)) => out.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                e = events.recv() => match e {
                    Some(e) => self.event(e).await,
                    None => break,
                },
                Some(o) = output => self.output(o),
                _ = meter.tick() => self.meter(),
                Ok(()) = sending.changed() => self.send_media(),
                Ok(()) = mixer.changed() => {
                    let on = mixer.borrow_and_update().instrument_sends;
                    if on != self.instrument_sends {
                        self.instrument_sends = on;
                        self.sending();
                    }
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
                self.me = Some(me.clone());
                let was = self.calls.is_some();
                // a new id is a new session; new ICE servers alone (each reconnect has new logins) end nothing
                let stale = self.calls.as_ref().is_some_and(|(_, _, m)| *m != me);
                if (stale || members.is_empty())
                    && let Some((calls, ..)) = self.calls.take()
                {
                    calls.close().await; // all gone before a new one starts (#1074)
                    self.links.send_replace(BTreeMap::new());
                }
                if !members.is_empty() && self.calls.is_none() {
                    self.start(me, ice_servers);
                } else {
                    self.input(Input::IceServers(ice_servers));
                }
                if self.calls.is_some() != was {
                    let on = self.calls.is_some();
                    self.hold.change(|h| h.call = on);
                }
                self.input(Input::Members(members));
            }
            CallEvent::Signal { from, data } => {
                self.input(Input::Server(pf_proto::ServerMsg::Signal { from, data }));
            }
            CallEvent::Back => self.input(Input::Resend),
            CallEvent::Muted(muted) => {
                self.muted.store(muted, Ordering::Relaxed);
                self.sending();
            }
            CallEvent::Gains(gains) => {
                self.gains = gains;
                self.apply_gains();
            }
            CallEvent::HandOver => {
                let _ = self.commands.send(Command::HandedOver);
            }
            CallEvent::Quality(q) => {
                self.quality = match q {
                    AudioQuality::Max => Quality::Max,
                    AudioQuality::High => Quality::High,
                    AudioQuality::DataSaver => Quality::DataSaver,
                };
                self.input(Input::Quality(self.quality));
            }
            CallEvent::MaxAll(on) => {
                self.max_all = on;
                self.input(Input::MaxAll(on));
            }
            CallEvent::Buffer(b) => {
                self.buffer = match b {
                    VoiceBuffer::Lowest => Buffer::Lowest,
                    VoiceBuffer::Smoothest => Buffer::Smoothest,
                };
                self.input(Input::Buffer(self.buffer));
            }
        }
    }

    fn start(&mut self, me: MemberId, ice_servers: Vec<pf_proto::IceServer>) {
        let Some(bus) = self.bus.clone() else {
            return tracing::warn!("calls: the engine's call bus is taken");
        };
        let (friends, owners) = (self.friends.clone(), Arc::clone(&self.owners));
        let config = Config {
            me: me.clone(),
            ice_servers,
            voice: Box::new(InCall::new(bus)),
            reference: (self.reference.clone()).map(|r| Box::new(InCall::new(r)) as Box<dyn Source>),
            received: Box::new(move |from, kind| {
                let Some(writer) = friends.claim() else {
                    tracing::warn!("no engine slot left for {}'s {kind:?}", from.0);
                    return Box::new(Nowhere);
                };
                lock(&owners)[writer.slot()] = Some((from.clone(), kind));
                Box::new(Slot {
                    writer,
                    owners: Arc::clone(&owners),
                })
            }),
            mode: self.mode,
            field_trials: pf_rtc::FIELD_TRIALS.into(),
            loopback: !self.speakers,
        };
        match Calls::start(config) {
            Ok((calls, out)) => {
                self.calls = Some((calls, out, me));
                self.instrument_added = false;
                self.sending();
                self.input(Input::Quality(self.quality));
                self.input(Input::MaxAll(self.max_all));
                self.input(Input::Buffer(self.buffer));
                self.send_media();
            }
            Err(e) => tracing::warn!("calls: {e}"),
        }
    }

    fn input(&self, input: Input) {
        if let Some((calls, ..)) = &self.calls {
            let _ = calls.send(input);
        }
    }

    /// Muted or deafened, nothing is sent; the instrument track only while it carries something (a Low latency
    /// strip or the track bus sends). It joins the calls the first time it does and stays (as today's: one
    /// renegotiation, never one per change).
    fn sending(&mut self) {
        if self.instrument_sends
            && !self.instrument_added
            && self.calls.is_some()
            && let Some(bus) = self.instrument.clone()
        {
            // what waited in the ring while nobody read it is stale: friends start from now
            bus.flush();
            self.input(Input::Instrument(Box::new(InCall::new(bus))));
            self.instrument_added = true;
        }
        let muted = self.muted.load(Ordering::Relaxed);
        self.input(Input::Sending {
            voice: !muted,
            instrument: !muted && self.instrument_sends,
        });
    }

    /// Our share, its sound and our camera as they are now (#1002).
    fn send_media(&self) {
        for i in self.media.inputs() {
            self.input(i);
        }
    }

    fn output(&mut self, o: Output) {
        // friends' video and who watches ours go to the views
        let Some(o) = self.media.take(o) else { return };
        match o {
            Output::Send(ClientMsg::Signal { to, data }) => {
                let _ = self.commands.send(Command::Signal { to, data });
            }
            Output::Send(_) | Output::Video { .. } | Output::Watching { .. } => {}
            Output::Connected(id) => tracing::info!("call: connected to {}", id.0),
            Output::Closed(id) => {
                tracing::info!("call: closed with {}", id.0);
                self.links.send_if_modified(|l| l.remove(&id).is_some());
            }
            Output::Stats { from, link } => {
                self.links.send_modify(|l| {
                    l.insert(from, link);
                });
            }
            Output::Track { from, kind } => {
                tracing::info!("call: {}'s {kind:?} track arrived", from.0);
                self.apply_gains();
            }
        }
    }

    fn apply_gains(&self) {
        let owners = lock(&self.owners).clone();
        for (slot, owner) in owners.iter().enumerate() {
            if let Some((id, kind)) = owner {
                let g = self.gains.get(id).copied().unwrap_or(Gains::UNITY);
                let gain = if *kind == TrackKind::Instrument {
                    g.instrument
                } else if *kind == TrackKind::Share {
                    g.share
                } else {
                    g.voice
                };
                self.friends.set_gain(slot, gain);
            }
        }
    }

    /// Feeds the friends' meters and lights the rings: each friend's voice slot's peak (before their gain: their ring shows they talk even
    /// when you turned them down), and our own call bus while we send.
    fn meter(&mut self) {
        let now = Instant::now();
        let owners = lock(&self.owners).clone();
        let mut levels = FriendLevels::new();
        for (slot, owner) in owners.iter().enumerate() {
            let peak = self.friends.take_peak(slot);
            let Some((id, kind)) = owner else { continue };
            if *kind == TrackKind::Voice && peak > SPEAKING {
                self.loud.insert(id.clone(), now);
            }
            if let Some(track) = metered(*kind) {
                levels.insert((id.clone(), track), db(peak));
            }
        }
        self.levels.send_if_modified(|l| {
            let changed = *l != levels;
            *l = levels;
            changed
        });
        let ours = self.engine.call_peak();
        if let Some(me) = &self.me
            && ours > SPEAKING
            && !self.muted.load(Ordering::Relaxed)
        {
            self.loud.insert(me.clone(), now);
        }
        self.loud.retain(|_, at| now - *at < HOLD);
        let set: BTreeSet<MemberId> = self.loud.keys().cloned().collect();
        self.speaking.send_if_modified(|s| {
            let changed = *s != set;
            *s = set;
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_friends_meter_reads_their_voice_or_instrument_from_the_floor_up() {
        assert_eq!([0.0, 1e-9, 1.0, 3.0].map(db), [FLOOR_DB, FLOOR_DB, 0.0, 0.0]);
        assert!((db(0.5) + 6.02).abs() < 0.01);
        assert_eq!(metered(TrackKind::Instrument), Some(Track::Instrument));
        assert_eq!(metered(TrackKind::Voice), Some(Track::Voice));
        assert_eq!(metered(TrackKind::Share), None);
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<VecDeque<f32>>>);

    impl Ring for Fake {
        fn available(&self) -> usize {
            lock(&self.0).len()
        }

        fn read(&mut self, out: &mut [f32]) -> usize {
            let mut q = lock(&self.0);
            let n = out.len().min(q.len());
            for (o, s) in out.iter_mut().zip(q.drain(..n)) {
                *o = s;
            }
            n
        }
    }

    /// #1357's review: on speakers the mic hears the friends too, and a riff kept them. Speech-band noise played and
    /// heard back 30 ms later at −6 dB, through a real call thread in voice mode.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_riff_in_a_call_holds_the_mic_after_echo_cancelling() {
        let (mic, speakers) = (Fake::default(), Fake::default());
        let bus = Bus::new(mic.clone(), Arc::default());
        let (calls, _out) = Calls::start(Config {
            me: MemberId(1),
            ice_servers: Vec::new(),
            voice: Box::new(InCall::new(bus.clone())),
            reference: Some(Box::new(InCall::new(Bus::new(speakers.clone(), Arc::default())))),
            received: Box::new(|_, _| Box::new(Nowhere)),
            mode: Mode::Voice,
            field_trials: pf_rtc::FIELD_TRIALS.into(),
            loopback: true,
        })
        .unwrap();
        bus.record(true);
        let mut echo = VecDeque::from(vec![0f32; 2 * 1440]);
        let (mut seed, mut lp, mut raw) = (1u32, 0f32, Vec::new());
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        for _ in 0..500 {
            tick.tick().await;
            for _ in 0..SAMPLES / 2 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                lp += 0.3 * ((seed >> 9) as f32 / (1 << 23) as f32 * 2.0 - 1.0 - lp);
                echo.extend([lp * 0.25; 2]);
                lock(&speakers.0).extend([lp * 0.5; 2]);
            }
            let heard: Vec<f32> = echo.drain(..SAMPLES).collect();
            lock(&mic.0).extend(&heard);
            raw.extend(heard);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let riff = bus.take();
        calls.close().await;
        assert!(
            riff.len() >= raw.len() - 10 * SAMPLES,
            "{} of {}",
            riff.len(),
            raw.len()
        );
        // the best of the last three seconds: a slow machine's stall can misalign the mic and the speakers for one of them
        // (CI's Mac). The canceller runs in real time on the call's own threads, so how much it removes depends on how
        // busy the computer is: over 15 dB as a rule, 12 at best in one run on CI's Mac. A riff taken before the canceller is
        // the raw mic, 0 dB in every second, so 6 still tells them apart.
        let second = |x: &[f32], back: usize| {
            let end = x.len() - back * 100 * SAMPLES;
            x[end - 100 * SAMPLES..end].iter().map(|s| s * s).sum::<f32>()
        };
        let less: Vec<f32> = [2, 1, 0]
            .map(|back| 10.0 * (second(&raw, back) / second(&riff, back).max(1e-9)).log10())
            .to_vec();
        assert!(
            less.iter().any(|db| *db > 6.0),
            "dB of the friend's voice removed in each of the last three seconds: {less:.1?}"
        );
    }

    /// The call reads the ring in between: nothing raw reaches the riff then, nor just after the call.
    #[test]
    fn a_riff_never_reads_the_ring_itself_while_a_call_does_or_just_after() {
        let ring = Fake::default();
        let bus = Bus::new(ring.clone(), Arc::default());
        bus.record(true);
        lock(&ring.0).extend([0.5; 4]);
        assert_eq!(bus.take(), [0.5; 4], "no call: the ring itself");
        let call = InCall::new(bus.clone());
        lock(&ring.0).extend([0.5; 4]);
        assert!(bus.take().is_empty(), "the call thread is late, not gone");
        drop(call);
        assert_eq!(bus.take(), [0.0; 4]);
        lock(&bus.tap).left = Instant::now().checked_sub(ECHO_TAIL);
        lock(&ring.0).extend([0.5; 4]);
        assert_eq!(bus.take(), [0.5; 4]);
    }

    /// #1357's review: Mute came by a UI timer, up to 100 ms late, and a quick Stop kept that tail.
    #[test]
    fn mute_silences_a_riff_from_the_very_next_frame() {
        let (ring, muted) = (Fake::default(), Arc::<AtomicBool>::default());
        let bus = Bus::new(ring.clone(), Arc::clone(&muted));
        bus.record(true);
        let mut call = InCall::new(bus.clone());
        call.sent(&[i16::MAX; SAMPLES]);
        muted.store(true, Ordering::Relaxed);
        call.sent(&[i16::MAX; SAMPLES]);
        muted.store(false, Ordering::Relaxed);
        call.sent(&[i16::MAX; SAMPLES]);
        let riff = bus.take();
        assert!(riff[..SAMPLES].iter().all(|s| *s > 0.99), "before Mute");
        assert!(riff[SAMPLES..2 * SAMPLES].iter().all(|s| *s == 0.0), "muted");
        assert!(riff[2 * SAMPLES..].iter().all(|s| *s > 0.99), "after Unmute");

        // out of a call too, where it reads the ring
        drop(call);
        lock(&bus.tap).left = None;
        muted.store(true, Ordering::Relaxed);
        lock(&ring.0).extend([0.5; 4]);
        assert_eq!(bus.take(), [0.0; 4]);
    }

    #[test]
    fn the_device_is_let_go_once_after_the_last_sounds_linger_and_a_paused_one_lets_go_at_once() {
        let (told_tx, told) = mpsc::channel();
        let hold = Hold(Arc::new(Mutex::new(Held {
            call: false,
            cues: 0,
            tell: Box::new(move |on| told_tx.send(on).unwrap()),
        })));
        let paused = Arc::new(Mutex::new(HashSet::new()));
        let (ended_tx, ended) = mpsc::channel();
        let (h, p) = (hold.clone(), Arc::clone(&paused));
        let thread = std::thread::spawn(move || release_after(&ended, &h, &p, Duration::from_millis(20)));

        hold.change(|h| h.cues += 2); // two sounds play
        assert!(told.recv().unwrap());
        ended_tx.send(Sound::default()).unwrap();
        ended_tx.send(Sound::default()).unwrap();
        let start = Instant::now();
        assert!(!told.recv().unwrap(), "let go once both lingered");
        assert!(start.elapsed() >= Duration::from_millis(15));
        assert!(told.try_recv().is_err(), "once");

        // a paused sound already let go: its end changes nothing
        lock(&paused).insert(Sound::default());
        ended_tx.send(Sound::default()).unwrap();
        drop(ended_tx);
        thread.join().unwrap();
        assert!(told.try_recv().is_err());
        assert!(lock(&paused).is_empty());
        assert_eq!(lock(&hold.0).cues, 0);
    }

    /// #1613: awake in a call, let go out of it, and never two activities at once.
    #[test]
    fn the_app_is_kept_awake_in_a_call_and_only_once() {
        struct Token(Arc<Mutex<(u32, u32)>>);
        impl Drop for Token {
            fn drop(&mut self) {
                lock(&self.0).1 += 1;
            }
        }
        let seen = Arc::<Mutex<(u32, u32)>>::default(); // begun, ended
        let s = Arc::clone(&seen);
        let begin = move || {
            lock(&s).0 += 1;
            Token(Arc::clone(&s))
        };
        let hold = Hold(Arc::new(Mutex::new(Held {
            call: false,
            cues: 0,
            tell: holding(begin, |_| {}),
        })));
        let now = || *lock(&seen);

        hold.change(|h| h.call = true);
        hold.change(|h| h.call = true); // another roster change
        hold.change(|h| h.cues += 1); // a knock in the call
        hold.change(|h| h.cues -= 1);
        assert_eq!(now(), (1, 0), "held, once");
        hold.change(|h| h.call = false);
        assert_eq!(now(), (1, 1), "released");
        hold.change(|h| h.call = false);
        assert_eq!(now(), (1, 1));
    }
}
