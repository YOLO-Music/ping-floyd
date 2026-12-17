//! Calls end to end (#978): pf-core's call events drive pf-rtc's `Calls`, whose audio crosses pf-engine's shared
//! memory. The engine's call bus is what we send; each friend's received track gets one of the engine's friend
//! slots, played on its output (ASIO and exclusive mode too) at the gain pf-core worked out. Every slot's peak
//! makes the speaking ring.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pf_core::{AudioQuality, CallEvent, Command, Gains, VoiceBuffer};
use pf_engine::{
    BackendKind, CallReader, Client, Config as EngineConfig, DeviceSpec, EngineEvent, FRIENDS, FriendWriter, Friends,
    InputSpec, MixSpec, Notice, Request, StripSpec,
};
use pf_proto::{ClientMsg, MemberId};
use pf_rtc::{Buffer, Calls, Config, Input, Mode, Output, Quality, SAMPLES, Sink, Source, TrackKind};
use tokio::sync::{mpsc, watch};

// the engine reads friends' rings as pf-rtc's `Incoming` does, which the call's steering assumes
const _: () = {
    assert!(pf_engine::PRIME_FRAMES == pf_rtc::TARGET);
    assert!(pf_engine::STALL_FRAMES == pf_rtc::STALL);
    assert!(pf_engine::FRIEND_RING >= pf_rtc::RING);
};

/// A peak over this (about −34 dBFS) lights someone's speaking ring.
const SPEAKING: f32 = 0.02;
/// How long the ring stays lit after the last loud peak.
const HOLD: Duration = Duration::from_millis(300);
/// How often the peaks are read.
const METER: Duration = Duration::from_millis(50);

/// The engine binary beside ours (`pf-engine.exe` on Windows).
#[must_use]
pub fn engine_exe() -> PathBuf {
    let name = if cfg!(windows) { "pf-engine.exe" } else { "pf-engine" };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Starts the engine and opens its device: the null device for a test copy (`--mute-audio`: no hardware, no
/// sound), else the system's. One strip: input 1, mono, onto the call bus.
pub fn start_engine(exe: PathBuf, state_dir: &Path, mute_audio: bool) -> Result<Client, pf_engine::Error> {
    let (client, notices) = Client::start(EngineConfig {
        exe,
        state_dir: state_dir.to_path_buf(),
        args: Vec::new(),
    })?;
    client.send(&Request::Strips {
        strips: vec![StripSpec {
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots: Vec::new(),
            instrument: false, // the voice: the call bus
            gate: None,
        }],
    });
    let device = if mute_audio {
        Some(null_device())
    } else {
        system_device(&client, &notices)
    };
    if let Some(device) = device {
        client.send(&Request::Open { device });
    } else {
        tracing::warn!("no audio device with an output pair: calls stay silent");
    }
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

/// The system's first device with an output pair, preferring one with an input too.
/// shortcut: picked, not chosen; the mixer's device picker replaces this.
fn system_device(client: &Client, notices: &std::sync::mpsc::Receiver<Notice>) -> Option<DeviceSpec> {
    let backend = if cfg!(windows) {
        BackendKind::Wasapi
    } else {
        BackendKind::CoreAudio
    };
    client.send(&Request::Devices { backend });
    let end = Instant::now() + Duration::from_secs(10);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match notices.recv_timeout(left).ok()? {
            Notice::Engine(EngineEvent::Devices { devices, .. }) => {
                let pick = devices
                    .iter()
                    .filter(|d| d.outputs >= 2)
                    .max_by_key(|d| d.inputs.min(1))?;
                return Some(DeviceSpec {
                    backend,
                    id: pick.id.clone(),
                    sample_rate: 48_000,
                    buffer: 128,
                    inputs: pick.inputs.min(2),
                    outputs: 2,
                });
            }
            Notice::SpawnFailed(e) => {
                tracing::warn!("the engine didn't start: {e}");
                return None;
            }
            _ => {}
        }
    }
    None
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

/// The engine's call bus as what a call sends. Shared, so calls restarted for another room read the same ring
/// (the lock is the call thread's alone; the engine's callback never sees it).
#[derive(Clone)]
struct Bus(Arc<Mutex<CallReader>>);

impl Source for Bus {
    fn read_frame(&mut self, out: &mut [f32; SAMPLES]) -> bool {
        let mut reader = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        reader.available() >= SAMPLES && reader.read(out) == SAMPLES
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

/// What the UI reads of the calls.
#[derive(Clone)]
pub struct CallView {
    /// Who is talking now (us too).
    pub speaking: watch::Receiver<BTreeSet<MemberId>>,
    /// Whose call is up (the rest of our voice channel shows "Connecting…").
    pub connected: watch::Receiver<BTreeSet<MemberId>>,
}

/// Runs the calls on `runtime` until `events` ends: pf-core's events in, signalling back as commands.
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    events: mpsc::UnboundedReceiver<CallEvent>,
    commands: mpsc::UnboundedSender<Command>,
    mut engine: Client,
    mode: Mode,
) -> CallView {
    let (speaking_tx, speaking) = watch::channel(BTreeSet::new());
    let (connected_tx, connected) = watch::channel(BTreeSet::new());
    let bus = engine.call_reader().map(|r| Bus(Arc::new(Mutex::new(r))));
    let reference = engine.played_reader().map(|r| Bus(Arc::new(Mutex::new(r))));
    let bridge = Bridge {
        friends: engine.friends(),
        engine,
        bus,
        reference,
        owners: Arc::new(Mutex::new(Default::default())),
        mode,
        calls: None,
        me: None,
        muted: false,
        gains: BTreeMap::new(),
        quality: Quality::Max,
        buffer: Buffer::Lowest,
        loud: BTreeMap::new(),
        speaking: speaking_tx,
        connected: connected_tx,
        commands,
    };
    let guard = runtime.enter();
    tokio::spawn(bridge.run(events));
    drop(guard);
    CallView { speaking, connected }
}

struct Bridge {
    engine: Client,
    friends: Friends,
    bus: Option<Bus>,
    reference: Option<Bus>,
    owners: Owners,
    mode: Mode,
    calls: Option<(
        Calls,
        mpsc::UnboundedReceiver<Output>,
        MemberId,
        Vec<pf_proto::IceServer>,
    )>,
    me: Option<MemberId>,
    muted: bool,
    gains: BTreeMap<MemberId, Gains>,
    quality: Quality,
    buffer: Buffer,
    /// When each one's peak was last loud.
    loud: BTreeMap<MemberId, Instant>,
    speaking: watch::Sender<BTreeSet<MemberId>>,
    connected: watch::Sender<BTreeSet<MemberId>>,
    commands: mpsc::UnboundedSender<Command>,
}

impl Bridge {
    async fn run(mut self, mut events: mpsc::UnboundedReceiver<CallEvent>) {
        let mut meter = tokio::time::interval(METER);
        loop {
            let output = async {
                match &mut self.calls {
                    Some((_, out, ..)) => out.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                e = events.recv() => match e {
                    Some(e) => self.event(e),
                    None => break,
                },
                Some(o) = output => self.output(o),
                _ = meter.tick() => self.meter(),
            }
        }
    }

    fn event(&mut self, e: CallEvent) {
        match e {
            CallEvent::Peers {
                me,
                members,
                ice_servers,
            } => {
                self.me = Some(me.clone());
                let stale = self
                    .calls
                    .as_ref()
                    .is_some_and(|(_, _, m, ice)| *m != me || *ice != ice_servers);
                if stale || members.is_empty() {
                    self.calls = None; // hangs up everyone and stops the call thread
                    self.connected.send_if_modified(|c| !std::mem::take(c).is_empty());
                }
                if !members.is_empty() && self.calls.is_none() {
                    self.start(me, ice_servers);
                }
                self.input(Input::Members(members));
            }
            CallEvent::Signal { from, data } => {
                self.input(Input::Server(pf_proto::ServerMsg::Signal { from, data }));
            }
            CallEvent::Muted(muted) => {
                self.muted = muted;
                self.sending();
            }
            CallEvent::Gains(gains) => {
                self.gains = gains;
                self.apply_gains();
            }
            CallEvent::Quality(q) => {
                self.quality = match q {
                    AudioQuality::Max => Quality::Max,
                    AudioQuality::High => Quality::High,
                    AudioQuality::DataSaver => Quality::DataSaver,
                };
                self.input(Input::Quality(self.quality));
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
            ice_servers: ice_servers.clone(),
            voice: Box::new(bus),
            reference: self.reference.clone().map(|r| Box::new(r) as Box<dyn Source>),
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
        };
        match Calls::start(config) {
            Ok((calls, out)) => {
                self.calls = Some((calls, out, me, ice_servers));
                self.sending();
                self.input(Input::Quality(self.quality));
                self.input(Input::Buffer(self.buffer));
            }
            Err(e) => tracing::warn!("calls: {e}"),
        }
    }

    fn input(&self, input: Input) {
        if let Some((calls, ..)) = &self.calls {
            let _ = calls.send(input);
        }
    }

    /// Muted or deafened, nothing is sent. shortcut: the engine has the instrument track (#979), but Next makes no
    /// instrument strip yet, so the call adds none; once the mixer can, add it (`Input::Instrument` with
    /// `instrument_reader`) and send it only while an instrument strip does.
    fn sending(&self) {
        self.input(Input::Sending {
            voice: !self.muted,
            instrument: !self.muted,
        });
    }

    fn output(&mut self, o: Output) {
        match o {
            Output::Send(ClientMsg::Signal { to, data }) => {
                let _ = self.commands.send(Command::Signal { to, data });
            }
            Output::Connected(id) => {
                tracing::info!("call: connected to {}", id.0);
                self.connected.send_if_modified(|c| c.insert(id));
            }
            Output::Closed(id) => {
                tracing::info!("call: closed with {}", id.0);
                self.connected.send_if_modified(|c| c.remove(&id));
            }
            Output::Send(_) => {}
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
                let g = self.gains.get(id).copied().unwrap_or(Gains {
                    voice: 1.0,
                    instrument: 1.0,
                });
                let gain = if *kind == TrackKind::Instrument {
                    g.instrument
                } else {
                    g.voice
                };
                self.friends.set_gain(slot, gain);
            }
        }
    }

    /// Lights the rings: each friend's voice slot's peak (before their gain: their ring shows they talk even
    /// when you turned them down), and our own call bus while we send.
    fn meter(&mut self) {
        let now = Instant::now();
        let owners = lock(&self.owners).clone();
        for (slot, owner) in owners.iter().enumerate() {
            let peak = self.friends.take_peak(slot);
            if let Some((id, TrackKind::Voice)) = owner
                && peak > SPEAKING
            {
                self.loud.insert(id.clone(), now);
            }
        }
        let ours = self.engine.call_peak();
        if let Some(me) = &self.me
            && ours > SPEAKING
            && !self.muted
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
